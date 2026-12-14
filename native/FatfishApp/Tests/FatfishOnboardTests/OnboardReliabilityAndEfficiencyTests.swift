@preconcurrency import AVFoundation
import CoreGraphics
import FatfishAppKit
import FatfishCore
import Foundation
import ScreenCaptureKit
import Speech
import Testing

@testable import FatfishOnboard

// MARK: - Share Startup & Picker Lifecycle

@Suite struct OnboardShareStartupAndPickerTests {
    @Test func classifiesScreenRecordingDenialAndUserStopErrorsAccurately() {
        let denied = NSError(domain: SCStreamErrorDomain, code: SCStreamError.userDeclined.rawValue)
        let stopped = NSError(domain: SCStreamErrorDomain, code: SCStreamError.userStopped.rawValue)
        let internalErr = NSError(domain: SCStreamErrorDomain, code: SCStreamError.internalError.rawValue)
        let other = NSError(domain: NSPOSIXErrorDomain, code: Int(EPERM))

        #expect(OnboardScreenCapture.classifyStartError(denied) == .screenRecordingMissing)
        #expect(OnboardScreenCapture.isPermissionDeniedError(denied))
        #expect(OnboardScreenCapture.classifyStartError(stopped) == .cancelled)
        #expect(!OnboardScreenCapture.isPermissionDeniedError(stopped))
        #expect(OnboardScreenCapture.classifyStartError(internalErr) == .failed)
        #expect(OnboardScreenCapture.classifyStartError(other) == .failed)
    }

    @Test func shareFrontWindowRejectsDeadPIDWithoutMisreportingNotShareable() async {
        let capture = OnboardScreenCapture(onFrame: { _ in }, onEnd: {})
        let result = await capture.shareFrontWindow(of: AppIdentity(name: "Gone", bundleID: "example.gone"), pid: -1)
        if case .failure(.failed) = result {
            // Expected: terminated/invalid PID reports `.failed`, never `.notShareable`.
        } else {
            Issue.record("expected .failure(.failed), got \(result)")
        }
        #expect(!capture.isStreaming)
    }

    @Test func pickerLifecyclePreventsDuplicateStartOrphanedStreamAndSpuriousOnEnd() {
        var lifecycle = OnboardPickerLifecycle()
        #expect(lifecycle.phase == .idle)
        // Post-stop delayed picker callback when no stream is active must NOT trigger teardown/onEnd.
        #expect(lifecycle.receivePickerUpdate(hasActiveStream: false) == .ignore)
        // Unsolicited picker update while an active stream exists MUST tear down.
        #expect(lifecycle.receivePickerUpdate(hasActiveStream: true) == .teardownActiveStream)

        let began1 = lifecycle.beginPresenting()
        #expect(began1)
        let began2 = lifecycle.beginPresenting()
        #expect(!began2)
        #expect(lifecycle.receivePickerUpdate(hasActiveStream: false) == .startStream)
        #expect(lifecycle.phase == .startingStream)
        // Duplicate update while startCapture is in flight must be ignored.
        #expect(lifecycle.receivePickerUpdate(hasActiveStream: false) == .ignore)
        // Cancel arriving mid-startCapture must stop the in-flight stream so it cannot orphan.
        #expect(lifecycle.receivePickerCancelOrFailure() == .finishCancelled(stopInFlightStream: true))
        #expect(lifecycle.phase == .idle)
        #expect(lifecycle.receivePickerCancelOrFailure() == .ignore)

        // Normal cancel while presenting needs no stream teardown.
        let began3 = lifecycle.beginPresenting()
        #expect(began3)
        #expect(lifecycle.receivePickerCancelOrFailure() == .finishCancelled(stopInFlightStream: false))
        #expect(lifecycle.phase == .idle)
    }

    @Test func openGateEpochStaysOpenAcrossPipeBackpressureWhileCaptureEpochCloses() {
        let capture = OnboardScreenCapture(onFrame: { _ in }, onEnd: {})
        #expect(capture.openGateEpoch() == nil)
        capture.isOpen = true
        capture.isAcceptingFrames = false

        // Video backpressure suppresses capture epoch, NOT privacy-gate epoch used by clickedControl.
        #expect(capture.beginCaptureGateEpoch() == nil)
        guard let epoch = capture.openGateEpoch() else {
            Issue.record("expected openGateEpoch while gate is open under backpressure")
            return
        }
        #expect(capture.isGateEpochStillOpen(epoch))
        #expect(!capture.isCaptureGateEpochStillOpen(epoch))

        // Privacy gate close + reopen MUST invalidate the prior epoch.
        capture.isOpen = false
        #expect(!capture.isGateEpochStillOpen(epoch))
        capture.isOpen = true
        #expect(!capture.isGateEpochStillOpen(epoch))
        #expect(capture.openGateEpoch() != epoch)
    }
}

@MainActor
private func waitUntil(
    timeout: Duration = .seconds(2),
    poll: Duration = .milliseconds(5),
    _ condition: @MainActor () -> Bool
) async -> Bool {
    if condition() { return true }
    let deadline = ContinuousClock.now.advanced(by: timeout)
    while ContinuousClock.now < deadline {
        try? await Task.sleep(for: poll)
        if condition() { return true }
    }
    return condition()
}

// MARK: - Accessibility Permissions, Coalescing, Pause/Resume & Deferred Clicks

@MainActor
@Suite struct OnboardPermissionAndMonitorTests {
    @MainActor private final class Harness {
        let workspace = NotificationCenter()
        let distributed = NotificationCenter()
        var trusted = true
        var evaluations: [Bool] = []
        var signals: [OnboardInteractionMonitor.Signal] = []
        let monitor: OnboardInteractionMonitor

        init(delays: [Duration] = [.milliseconds(15), .milliseconds(45)]) {
            weak var ref: Harness?
            monitor = OnboardInteractionMonitor(
                workspace: workspace,
                distributed: distributed,
                isAccessibilityTrusted: { ref?.trusted ?? false },
                trustRecheckDelays: delays,
                evaluateOverride: { reobserve in
                    ref?.evaluations.append(reobserve)
                },
                emit: { signal in
                    ref?.signals.append(signal)
                }
            )
            ref = self
        }

        func drainMainTurn() async {
            await withCheckedContinuation { done in
                DispatchQueue.main.async { done.resume() }
            }
        }

        /// Reproduce a system service posting while the main thread is waiting on that service.
        func postFromWorker(_ name: Notification.Name, in center: NotificationCenter) -> Bool {
            let returned = DispatchSemaphore(value: 0)
            DispatchQueue.global(qos: .userInitiated).async {
                center.post(name: name, object: nil)
                returned.signal()
            }
            return returned.wait(timeout: .now() + 1) == .success
        }
    }

    @Test func backgroundRevocationClosesCaptureWithoutWaitingForTheMainThread() async {
        let h = Harness()
        h.monitor.start()
        defer { h.monitor.stop() }
        h.monitor.finishSyntheticDecision(app: AppIdentity(name: "Safari"), windowTitle: "Docs")
        #expect(h.monitor.isCaptureAllowed)
        h.trusted = false
        #expect(h.postFromWorker(PermissionProbe.accessibilityNotificationName, in: h.distributed))
        #expect(!h.monitor.isCaptureAllowed)
        #expect(h.monitor.isGatePending)
        await h.drainMainTurn()
        #expect(!h.monitor.isAccessibilityTrusted)
        #expect(!h.monitor.isGatePending)
        #expect(!h.monitor.isCaptureAllowed)
    }

    @Test func pendingTrustNotificationsHoldAnOverlappingFocusDecisionUntilAllAreHandled() async {
        let h = Harness()
        h.monitor.start()
        defer { h.monitor.stop() }
        for _ in 0..<2 {
            #expect(h.postFromWorker(PermissionProbe.accessibilityNotificationName, in: h.distributed))
        }
        h.monitor.finishSyntheticDecision(app: AppIdentity(name: "Safari"), windowTitle: "Docs")
        #expect(h.monitor.isGatePending)
        #expect(!h.monitor.isCaptureAllowed)
        #expect(!h.signals.contains(.gate(.open)))
        await h.drainMainTurn()
        #expect(h.monitor.isCaptureAllowed)
        #expect(h.signals.filter { $0 == .gate(.open) }.count == 1)
    }

    @Test func backgroundActivationCannotReenterARestartedMonitor() async {
        let h = Harness()
        let app = AppIdentity(name: "Safari")
        h.monitor.start()
        h.monitor.finishSyntheticDecision(app: app, windowTitle: "Docs")
        #expect(h.postFromWorker(NSWorkspace.didActivateApplicationNotification, in: h.workspace))
        #expect(!h.monitor.isCaptureAllowed)
        h.monitor.stop()
        h.monitor.start()
        defer { h.monitor.stop() }
        h.monitor.finishSyntheticDecision(app: app, windowTitle: "New session")
        #expect(h.monitor.isCaptureAllowed)
        await h.drainMainTurn()
        #expect(h.monitor.isCaptureAllowed)
        #expect(h.evaluations == [true, true])
    }

    @Test func accessibilityRevocationFailsClosedImmediatelyAndRegrantAutoRecovers() async {
        let h = Harness()
        let safari = AppIdentity(name: "Safari", bundleID: "com.apple.Safari")
        h.monitor.start()
        #expect(h.evaluations == [true])
        h.monitor.finishSyntheticDecision(app: safari, windowTitle: "Docs")
        #expect(h.monitor.isCaptureAllowed)
        #expect(h.monitor.isAccessibilityTrusted)

        // Revoke Accessibility -> distributed notification fires -> immediate fail-closed!
        h.trusted = false
        h.distributed.post(name: PermissionProbe.accessibilityNotificationName, object: nil)
        #expect(!h.monitor.isAccessibilityTrusted)
        #expect(!h.monitor.isCaptureAllowed)
        #expect(h.monitor.gate == .blocked(.secureField, app: "Safari"))
        #expect(h.signals.last == .gate(.blocked(.secureField, app: "Safari")))

        // Regrant Accessibility -> distributed notification fires -> reobserves and recovers!
        h.trusted = true
        h.distributed.post(name: PermissionProbe.accessibilityNotificationName, object: nil)
        #expect(h.monitor.isAccessibilityTrusted)
        #expect(h.monitor.isGatePending)
        #expect(h.evaluations == [true, true])
        h.monitor.finishSyntheticDecision(app: safari, windowTitle: "Docs")
        #expect(h.monitor.isCaptureAllowed)
        h.monitor.stop()
    }

    @Test func accessibilityNotificationWithDelayedTCCPropagationCatchesRevocationWithoutSpuriousDisruption() async {
        let h = Harness(delays: [.milliseconds(20), .milliseconds(50)])
        let safari = AppIdentity(name: "Safari", bundleID: "com.apple.Safari")
        h.monitor.start()
        h.monitor.finishSyntheticDecision(app: safari, windowTitle: "Docs")
        let signalCountBefore = h.signals.count

        // Unrelated app toggled AX while our trust stays true -> zero disruption!
        h.distributed.post(name: PermissionProbe.accessibilityNotificationName, object: nil)
        try? await Task.sleep(for: .milliseconds(85))
        #expect(h.monitor.isCaptureAllowed)
        #expect(h.signals.count == signalCountBefore)

        // Our trust flips to false 10ms AFTER macOS broadcasts the notification -> delayed recheck catches it!
        h.distributed.post(name: PermissionProbe.accessibilityNotificationName, object: nil)
        #expect(h.monitor.isCaptureAllowed)
        h.trusted = false
        let revoked = await waitUntil { !h.monitor.isAccessibilityTrusted && !h.monitor.isCaptureAllowed }
        #expect(revoked)
        #expect(!h.monitor.isAccessibilityTrusted)
        #expect(!h.monitor.isCaptureAllowed)
        #expect(h.monitor.gate == .blocked(.secureField, app: "Safari"))
        h.monitor.stop()
    }

    @Test func rapidAXBurstCoalescesIntoSingleEvaluationWhileFailingClosedImmediately() async {
        let h = Harness()
        let code = AppIdentity(name: "Code", bundleID: "com.microsoft.VSCode")
        h.monitor.start()
        h.monitor.finishSyntheticDecision(app: code, windowTitle: "main.swift")
        h.evaluations.removeAll()
        h.signals.removeAll()

        for _ in 0..<25 {
            h.monitor.handleAXNotification()
        }
        // Fail-closed synchronously on first callback, emitting gatePending once.
        #expect(h.monitor.isGatePending)
        #expect(!h.monitor.isCaptureAllowed)
        #expect(h.signals == [.gatePending])
        #expect(h.evaluations.isEmpty)

        // End of main turn runs ONE coalesced AX evaluation instead of 25.
        await h.drainMainTurn()
        #expect(h.evaluations == [false])
        h.monitor.finishSyntheticDecision(app: code, windowTitle: "main.swift")
        #expect(h.monitor.isCaptureAllowed)
        h.monitor.stop()
    }

    @Test func deferredClicksPreserveCrossAppActivationToSharedWindowAndDropOnBlock() {
        let h = Harness()
        let fatfishEmpty = AppIdentity(name: "", bundleID: nil)
        let safari = AppIdentity(name: "Safari", bundleID: "com.apple.Safari")

        // Verify pure helper directly for both same-app and cross-app cases.
        let cross = OnboardInteractionMonitor.resolveDeferredClickContext(
            frontApp: fatfishEmpty, frontWindowTitle: nil, activeApp: safari
        )
        #expect(cross.source == safari && cross.windowTitle == nil)

        let same = OnboardInteractionMonitor.resolveDeferredClickContext(
            frontApp: safari, frontWindowTitle: "Cart", activeApp: safari
        )
        #expect(same.source == safari && same.windowTitle == "Cart")

        // End-to-end: start with empty front (fatfish active), gate open.
        h.monitor.start()
        h.monitor.finishSyntheticDecision(app: fatfishEmpty, windowTitle: nil)
        #expect(h.monitor.isCaptureAllowed)

        // User clicks Safari: activation puts monitor into gatePending, then click arrives for Safari.
        h.workspace.post(name: NSWorkspace.didActivateApplicationNotification, object: nil)
        #expect(h.monitor.isGatePending)
        let click = OnboardInteractionMonitor.Signal.click(
            at: CGPoint(x: 240, y: 180), right: false, count: 1, tsMs: 5_000, windowTitle: "Stale", windowNumber: 77
        )
        h.monitor.recordDeferredClickForTesting(signal: click, activeApp: safari)
        h.signals.removeAll()

        // AX approves Safari -> click replays cleanly with nil stale title (so model uses fresh "Checkout").
        h.monitor.finishSyntheticDecision(app: safari, windowTitle: "Checkout")
        let replayed = h.signals.compactMap { signal -> (CGPoint, String?)? in
            if case .click(let at, _, _, _, let title, _) = signal { return (at, title) }
            return nil
        }
        #expect(replayed.count == 1)
        #expect(replayed.first?.0 == CGPoint(x: 240, y: 180))
        #expect(replayed.first?.1 == nil)

        // Now click arrives while pending, and AX resolves BLOCKED (Private Browsing) -> MUST drop!
        h.workspace.post(name: NSWorkspace.didActivateApplicationNotification, object: nil)
        h.monitor.recordDeferredClickForTesting(signal: click, activeApp: safari)
        h.signals.removeAll()
        h.monitor.finishSyntheticDecision(app: safari, windowTitle: "Private Browsing")
        #expect(!h.monitor.isCaptureAllowed)
        let leakedClicks = h.signals.filter {
            if case .click = $0 { return true }
            return false
        }
        #expect(leakedClicks.isEmpty)
        h.monitor.stop()
    }

    @Test func pauseSuspendsMonitorEvaluationsAndResumeEnforcesFreshFailClosedCheck() async {
        let h = Harness()
        let app = AppIdentity(name: "Design", bundleID: "example.design")
        h.monitor.start()
        h.monitor.finishSyntheticDecision(app: app, windowTitle: "Canvas")
        #expect(h.monitor.isCaptureAllowed)

        h.monitor.setPaused(true)
        #expect(h.monitor.isPaused)
        #expect(!h.monitor.isCaptureAllowed)
        h.evaluations.removeAll()
        h.signals.removeAll()

        // App switches and AX bursts while paused do zero work and emit nothing.
        h.workspace.post(name: NSWorkspace.didActivateApplicationNotification, object: nil)
        for _ in 0..<10 { h.monitor.handleAXNotification() }
        await h.drainMainTurn()
        #expect(h.evaluations.isEmpty)
        #expect(h.signals.isEmpty)

        // Resume triggers fresh fail-closed AX recheck before capture reopens.
        h.monitor.setPaused(false)
        #expect(!h.monitor.isPaused)
        #expect(h.monitor.isGatePending)
        #expect(!h.monitor.isCaptureAllowed)
        #expect(h.evaluations == [true])
        h.monitor.finishSyntheticDecision(app: app, windowTitle: "Canvas")
        #expect(h.monitor.isCaptureAllowed)
        h.monitor.stop()
    }

    @Test func stressRapidPauseResumeAndPermissionFlappingLeavesCleanState() async {
        weak var releasedMonitor: OnboardInteractionMonitor?
        let workspace = NotificationCenter()
        let distributed = NotificationCenter()
        do {
            let h = Harness(delays: [.milliseconds(5)])
            releasedMonitor = h.monitor
            let app = AppIdentity(name: "Notes", bundleID: "com.apple.Notes")
            h.monitor.start()
            h.monitor.finishSyntheticDecision(app: app, windowTitle: "Draft")

            for step in 0..<40 {
                switch step % 5 {
                case 0:
                    h.monitor.setPaused(true)
                    #expect(!h.monitor.isCaptureAllowed)
                case 1:
                    h.monitor.handleAXNotification()
                    #expect(!h.monitor.isCaptureAllowed)
                case 2:
                    h.monitor.setPaused(false)
                    #expect(!h.monitor.isCaptureAllowed)
                    h.monitor.finishSyntheticDecision(app: app, windowTitle: "Draft")
                case 3:
                    h.trusted.toggle()
                    h.distributed.post(name: PermissionProbe.accessibilityNotificationName, object: nil)
                    if !h.trusted { #expect(!h.monitor.isCaptureAllowed) }
                default:
                    h.trusted = true
                    h.distributed.post(name: PermissionProbe.accessibilityNotificationName, object: nil)
                    h.monitor.finishSyntheticDecision(app: app, windowTitle: "Draft")
                }
            }
            await h.drainMainTurn()
            h.monitor.stop()
            #expect(!h.monitor.isCaptureAllowed)
        }
        await Task.yield()
        #expect(releasedMonitor == nil)
        workspace.post(name: NSWorkspace.didActivateApplicationNotification, object: nil)
        distributed.post(name: PermissionProbe.accessibilityNotificationName, object: nil)
    }
}

// MARK: - Speech Route Recovery, Interruption & Pending Buffer

@MainActor
@Suite struct OnboardSpeechRouteRecoveryTests {
    @MainActor private final class MockAudioEngineDriver: OnboardAudioEngineDriver {
        let token = NSObject()
        var isRunning = false
        var currentFormat: AVAudioFormat
        var queuedFormats: [AVAudioFormat] = []
        var inputFormatReadCount = 0
        var failStartRemaining = 0
        var installCount = 0
        var removeCount = 0
        var startCount = 0
        var pauseCount = 0
        var stopAndResetCount = 0
        var tapFormat: AVAudioFormat?
        var tapHandler: (@Sendable (AVAudioPCMBuffer, AVAudioTime) -> Void)?

        init(sampleRate: Double = 48_000, channels: AVAudioChannelCount = 1) {
            self.currentFormat = AVAudioFormat(standardFormatWithSampleRate: sampleRate, channels: channels)!
        }

        var notificationObject: AnyObject? { token }

        func inputFormat() -> AVAudioFormat {
            inputFormatReadCount += 1
            if !queuedFormats.isEmpty {
                currentFormat = queuedFormats.removeFirst()
            }
            return currentFormat
        }

        func installInputTap(
            bufferSize _: AVAudioFrameCount,
            format: AVAudioFormat,
            handler: @escaping @Sendable (AVAudioPCMBuffer, AVAudioTime) -> Void
        ) {
            installCount += 1
            tapFormat = format
            tapHandler = handler
        }

        func removeInputTap() {
            removeCount += 1
            tapFormat = nil
            tapHandler = nil
        }

        func start() throws {
            startCount += 1
            if failStartRemaining > 0 {
                failStartRemaining -= 1
                throw NSError(domain: NSOSStatusErrorDomain, code: -10851)
            }
            isRunning = true
        }

        func pause() {
            pauseCount += 1
            isRunning = false
        }

        func stopAndReset() {
            stopAndResetCount += 1
            isRunning = false
        }

        func makeZeroFormat() -> AVAudioFormat {
            var asbd = AudioStreamBasicDescription()
            asbd.mSampleRate = 0
            asbd.mChannelsPerFrame = 0
            return AVAudioFormat(streamDescription: &asbd)!
        }

        func pushBuffer(durationMs: Int = 100, hostOffsetMs: Int, format overrideFormat: AVAudioFormat? = nil) throws {
            let fmt = overrideFormat ?? tapFormat ?? currentFormat
            let frames = AVAudioFrameCount(max(1, Int((fmt.sampleRate * Double(durationMs) / 1000.0).rounded())))
            let buffer = try #require(AVAudioPCMBuffer(pcmFormat: fmt, frameCapacity: frames))
            buffer.frameLength = frames
            if let ch = buffer.floatChannelData?[0] {
                for i in 0..<Int(frames) {
                    ch[i] = 0.08 * sin(Float(i) * 2 * .pi * 440 / Float(fmt.sampleRate))
                }
            }
            let nowHost = mach_absolute_time()
            let delta = AVAudioTime.hostTime(forSeconds: Double(hostOffsetMs) / 1000.0)
            let time = AVAudioTime(hostTime: nowHost &+ delta)
            tapHandler?(buffer, time)
        }
    }

    private func makeAnalyzerFeed(inputFormat: AVAudioFormat) throws -> (OnboardAudioFeed, AsyncStream<AnalyzerInput>) {
        let to = try #require(AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: true))
        let converter = try #require(AVAudioConverter(from: inputFormat, to: to))
        let (stream, continuation) = OnboardAudioFeed.inputStream()
        let feed = OnboardAudioFeed(target: .analyzer(continuation, converter, to))
        return (feed, stream)
    }

    @Test func routeSwitchRebindsConverterReinstallsTapAndPreservesClockAlignment() async throws {
        let driver = MockAudioEngineDriver(sampleRate: 48_000, channels: 1)
        let center = NotificationCenter()
        var endedCount = 0
        let speech = OnboardSpeechCapture(
            engine: driver,
            notificationCenter: center,
            pendingPauseGrace: .milliseconds(40),
            routeSettleDelay: .milliseconds(15),
            routeLossGraceDelay: .milliseconds(30),
            onWord: { _ in },
            onEnd: { endedCount += 1 }
        )
        let (feed, stream) = try makeAnalyzerFeed(inputFormat: driver.currentFormat)
        #expect(speech.startSynthetic(feed: feed, startPaused: false) == .listening)
        #expect(driver.isRunning)
        try driver.pushBuffer(durationMs: 100, hostOffsetMs: 10)
        let beforeSwitchMs = feed.currentAudioMs
        #expect(beforeSwitchMs > 0)

        // Simulate Bluetooth AirPods connecting: 48 kHz mono -> 16 kHz mono + config change notification.
        let btFormat = try #require(AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1))
        driver.currentFormat = btFormat
        center.post(name: .AVAudioEngineConfigurationChange, object: driver.token)
        #expect(!driver.isRunning)

        let recovered = await waitUntil { driver.isRunning && driver.tapFormat?.sampleRate == 16_000 }
        #expect(recovered)
        #expect(speech.isListening)
        #expect(endedCount == 0)
        #expect(driver.isRunning)
        #expect(driver.tapFormat?.sampleRate == 16_000)

        // A racing stale-format 48 kHz buffer is dropped harmlessly without failing speech.
        let staleFormat = try #require(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1))
        try driver.pushBuffer(durationMs: 100, hostOffsetMs: 20, format: staleFormat)
        #expect(speech.isListening)
        #expect(endedCount == 0)

        // Valid 16 kHz buffer flows through the rebound converter seamlessly.
        try driver.pushBuffer(durationMs: 100, hostOffsetMs: 40)
        #expect(feed.currentAudioMs > beforeSwitchMs)
        #expect(speech.firstAudioWallMs != nil)

        speech.stop()
        var received = 0
        for await _ in stream { received += 1 }
        #expect(received == 2)
    }

    @Test func routeSwitchWhilePausedRebindsWithoutUnpausingEngine() async throws {
        let driver = MockAudioEngineDriver(sampleRate: 48_000, channels: 1)
        let center = NotificationCenter()
        var endedCount = 0
        let speech = OnboardSpeechCapture(
            engine: driver,
            notificationCenter: center,
            routeSettleDelay: .milliseconds(15),
            routeLossGraceDelay: .milliseconds(30),
            onWord: { _ in },
            onEnd: { endedCount += 1 }
        )
        let (feed, stream) = try makeAnalyzerFeed(inputFormat: driver.currentFormat)
        #expect(speech.startSynthetic(feed: feed, startPaused: true) == .listening)
        #expect(!driver.isRunning)

        // Route switches while paused (48 kHz 1ch -> 24 kHz 2ch).
        driver.currentFormat = try #require(AVAudioFormat(standardFormatWithSampleRate: 24_000, channels: 2))
        center.post(name: .AVAudioEngineConfigurationChange, object: driver.token)
        let rebound = await waitUntil { driver.tapFormat?.sampleRate == 24_000 }
        #expect(rebound)

        // Tap rebound cleanly, but engine MUST stay paused!
        #expect(speech.isListening)
        #expect(endedCount == 0)
        #expect(!driver.isRunning)
        #expect(driver.tapFormat?.sampleRate == 24_000)
        #expect(driver.tapFormat?.channelCount == 2)

        // Unpausing now starts engine cleanly with the new format.
        speech.setPaused(false)
        #expect(driver.isRunning)
        try driver.pushBuffer(durationMs: 100, hostOffsetMs: 10)
        #expect(feed.currentAudioMs > 0)
        speech.stop()
        var received = 0
        for await _ in stream { received += 1 }
        #expect(received == 1)
    }

    @Test func transientRouteLossRecoversWhenFallbackDeviceAppears() async throws {
        let driver = MockAudioEngineDriver(sampleRate: 48_000, channels: 1)
        let center = NotificationCenter()
        var endedCount = 0
        let speech = OnboardSpeechCapture(
            engine: driver,
            notificationCenter: center,
            routeSettleDelay: .milliseconds(15),
            routeLossGraceDelay: .milliseconds(40),
            onWord: { _ in },
            onEnd: { endedCount += 1 }
        )
        let (feed, stream) = try makeAnalyzerFeed(inputFormat: driver.currentFormat)
        #expect(speech.startSynthetic(feed: feed, startPaused: false) == .listening)

        // Unplug USB mic -> CoreAudio reports 0 Hz on the first recovery probe, then falls back to built-in 48 kHz.
        let fallback48k = try #require(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1))
        driver.queuedFormats = [driver.makeZeroFormat(), fallback48k]
        let readsBefore = driver.inputFormatReadCount
        center.post(name: .AVAudioEngineConfigurationChange, object: driver.token)
        let recovered = await waitUntil {
            driver.inputFormatReadCount >= readsBefore + 2 && driver.isRunning && driver.tapFormat?.sampleRate == 48_000
        }

        #expect(recovered)
        #expect(speech.isListening)
        #expect(endedCount == 0)
        #expect(driver.isRunning)
        speech.stop()
        _ = stream
    }

    @Test func permanentRouteLossFailsCleanlyAndNotifiesOnEndOnce() async throws {
        let driver = MockAudioEngineDriver(sampleRate: 48_000, channels: 1)
        let center = NotificationCenter()
        var endedCount = 0
        let speech = OnboardSpeechCapture(
            engine: driver,
            notificationCenter: center,
            routeSettleDelay: .milliseconds(10),
            routeLossGraceDelay: .milliseconds(15),
            onWord: { _ in },
            onEnd: { endedCount += 1 }
        )
        let (feed, stream) = try makeAnalyzerFeed(inputFormat: driver.currentFormat)
        #expect(speech.startSynthetic(feed: feed, startPaused: false) == .listening)

        driver.currentFormat = driver.makeZeroFormat()
        center.post(name: .AVAudioEngineConfigurationChange, object: driver.token)
        let failedCleanly = await waitUntil { !speech.isListening && endedCount == 1 }

        #expect(failedCleanly)
        #expect(!speech.isListening)
        #expect(!driver.isRunning)
        #expect(endedCount == 1)
        _ = stream
    }

    @Test func stoppingBeforeRecoveryCannotReinstallAnOldMicrophoneTap() async throws {
        let driver = MockAudioEngineDriver()
        let center = NotificationCenter()
        let speech = OnboardSpeechCapture(
            engine: driver, notificationCenter: center, routeSettleDelay: .milliseconds(1), onWord: { _ in }
        )
        let (feed, stream) = try makeAnalyzerFeed(inputFormat: driver.currentFormat)
        #expect(speech.startSynthetic(feed: feed) == .listening)
        center.post(name: .AVAudioEngineConfigurationChange, object: driver.token)
        speech.stop()
        let installs = driver.installCount
        let starts = driver.startCount
        await withCheckedContinuation { done in
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(20)) { done.resume() }
        }
        #expect(driver.installCount == installs)
        #expect(driver.startCount == starts)
        #expect(driver.tapHandler == nil)
        #expect(!driver.isRunning)
        _ = stream
    }

    @Test func rapidRouteChangeBurstAndPauseStopStressLeavesZeroLeaks() async throws {
        weak var releasedSpeech: OnboardSpeechCapture?
        let center = NotificationCenter()
        do {
            let driver = MockAudioEngineDriver(sampleRate: 48_000, channels: 1)
            var endedCount = 0
            let speech = OnboardSpeechCapture(
                engine: driver,
                notificationCenter: center,
                pendingPauseGrace: .milliseconds(15),
                routeSettleDelay: .milliseconds(10),
                routeLossGraceDelay: .milliseconds(15),
                onWord: { _ in },
                onEnd: { endedCount += 1 }
            )
            releasedSpeech = speech
            let (feed, stream) = try makeAnalyzerFeed(inputFormat: driver.currentFormat)
            #expect(speech.startSynthetic(feed: feed, startPaused: false) == .listening)

            let rates: [Double] = [16_000, 24_000, 44_100, 48_000]
            for i in 0..<20 {
                driver.currentFormat = try #require(AVAudioFormat(standardFormatWithSampleRate: rates[i % rates.count], channels: 1))
                if i % 3 == 0 {
                    // Post from background thread as CoreAudio does on real hardware.
                    let token = driver.token
                    await withCheckedContinuation { done in
                        DispatchQueue.global(qos: .userInitiated).async {
                            center.post(name: .AVAudioEngineConfigurationChange, object: token)
                            done.resume()
                        }
                    }
                } else {
                    center.post(name: .AVAudioEngineConfigurationChange, object: driver.token)
                }
                speech.setGatePending(i % 2 == 0)
                if i % 4 == 0 { speech.setPaused(true); speech.setPaused(false) }
            }
            speech.setGatePending(false)
            let settled = await waitUntil { driver.isRunning }
            #expect(settled)
            #expect(speech.isListening)
            #expect(endedCount == 0)
            speech.stop()
            #expect(!speech.isListening)
            _ = stream
        }
        await Task.yield()
        #expect(releasedSpeech == nil)
    }

    @Test func pendingSpeechBufferCoalescesVolatilesAndPreservesSettledSentences() {
        var buf = OnboardPendingSpeechBuffer(capacity: 8)
        func word(_ text: String, pass: Int) -> OnboardSpeechCapture.Word {
            .init(startMs: 0, endMs: 50, text: text, confidence: 1, pass: pass)
        }
        for i in 0..<50 {
            buf.append(words: [word("partial-\(i)", pass: 1)], settled: nil)
        }
        // Consecutive volatile updates coalesce into a single slot.
        #expect(buf.count == 1)

        for i in 0..<5 {
            buf.append(words: [word("settled-\(i)", pass: 2)], settled: "settled-\(i)")
            for j in 0..<10 {
                buf.append(words: [word("v-\(i)-\(j)", pass: 1)], settled: nil)
            }
        }
        let drained = buf.drain()
        let settledTexts = drained.compactMap(\.settled)
        #expect(settledTexts == ["settled-0", "settled-1", "settled-2", "settled-3", "settled-4"])
        #expect(buf.isEmpty)
    }

    @Test func gatePendingBuffersSettledWordsAndPauseDiscardsThem() throws {
        let driver = MockAudioEngineDriver()
        let center = NotificationCenter()
        var settledBatches: [[OnboardSpeechCapture.Word]] = []
        let speech = OnboardSpeechCapture(
            engine: driver,
            notificationCenter: center,
            onWord: { _ in },
            onSettledWords: { settledBatches.append($0) }
        )
        let (feed, stream) = try makeAnalyzerFeed(inputFormat: driver.currentFormat)
        #expect(speech.startSynthetic(feed: feed, startPaused: false) == .listening)

        let w1 = OnboardSpeechCapture.Word(startMs: 100, endMs: 200, text: "keep", confidence: 1, pass: 2)
        speech.setGatePending(true)
        speech.deliverSyntheticWords([w1], settled: "keep")
        #expect(settledBatches.isEmpty)
        speech.setGatePending(false)
        #expect(settledBatches.count == 1)
        #expect(settledBatches.first?.map(\.text) == ["keep"])

        // When gatePending turns into a pause/block, buffered words MUST be discarded.
        let w2 = OnboardSpeechCapture.Word(startMs: 300, endMs: 400, text: "secret", confidence: 1, pass: 2)
        speech.setGatePending(true)
        speech.deliverSyntheticWords([w2], settled: "secret")
        speech.setPaused(true)
        speech.setPaused(false)
        #expect(settledBatches.count == 1)
        speech.stop()
        _ = stream
    }
}

// MARK: - Click Evidence & Idle/Cost Efficiency

@Suite struct OnboardClickEvidenceAndIdleCostTests {
    private static func sig(_ fill: UInt8) -> OnboardFrameSignature {
        let dhash = TiledDhash(tiles: Array(repeating: UInt64(fill) &* 0x0101_0101_0101_0101, count: TiledDhash.tileCount))!
        return OnboardFrameSignature(dhash: dhash, lumaCells: Array(repeating: fill, count: OnboardFrameSignature.lumaCellCount))!
    }

    @Test func bgraSignatureMatchesRGBASignatureBitForBitWithAndWithoutRowPadding() throws {
        let width = 173
        let height = 119
        var rgba = [UInt8](repeating: 0, count: width * height * 4)
        let padBytes = 36
        let bytesPerRow = width * 4 + padBytes
        var bgraPadded = [UInt8](repeating: 0xAA, count: height * bytesPerRow)
        var bgraTight = [UInt8](repeating: 0, count: width * height * 4)

        for y in 0..<height {
            for x in 0..<width {
                let r = UInt8((x * 5 + y * 3) & 0xFF)
                let g = UInt8((x * 2 + y * 7 + 41) & 0xFF)
                let b = UInt8((x * 11 + y + 99) & 0xFF)
                let rgbaOff = (y * width + x) * 4
                rgba[rgbaOff] = r
                rgba[rgbaOff + 1] = g
                rgba[rgbaOff + 2] = b
                rgba[rgbaOff + 3] = 0xFF

                bgraTight[rgbaOff] = b
                bgraTight[rgbaOff + 1] = g
                bgraTight[rgbaOff + 2] = r
                bgraTight[rgbaOff + 3] = 0xFF

                let padOff = y * bytesPerRow + x * 4
                bgraPadded[padOff] = b
                bgraPadded[padOff + 1] = g
                bgraPadded[padOff + 2] = r
                bgraPadded[padOff + 3] = 0xFF
            }
        }

        let fromRGBA = try #require(rgba.withUnsafeBufferPointer { OnboardFrameSignature.fromRGBA($0, width: width, height: height) })
        let fromTight = try #require(bgraTight.withUnsafeBytes {
            OnboardFrameSignature.fromBGRA($0, width: width, height: height, bytesPerRow: width * 4)
        })
        let fromPadded = try #require(bgraPadded.withUnsafeBytes {
            OnboardFrameSignature.fromBGRA($0, width: width, height: height, bytesPerRow: bytesPerRow)
        })

        #expect(fromTight == fromRGBA)
        #expect(fromPadded == fromRGBA)

        // Bounds checks safely reject malformed inputs.
        #expect(bgraTight.withUnsafeBytes { OnboardFrameSignature.fromBGRA($0, width: 0, height: height, bytesPerRow: 0) } == nil)
        #expect(bgraTight.withUnsafeBytes { OnboardFrameSignature.fromBGRA($0, width: width, height: height, bytesPerRow: width * 4 - 4) } == nil)
        #expect(bgraTight.prefix(16).withUnsafeBytes { OnboardFrameSignature.fromBGRA($0, width: width, height: height, bytesPerRow: width * 4) } == nil)
    }

    @Test func streamConfigPolicyCoalescesResizesAppliesFinalSizeAndPrioritizesUnthrottle() {
        var policy = OnboardStreamConfigPolicy()
        policy.reset(width: 1568, height: 980)

        // Start a window resize drag.
        let u1 = policy.requestResize(screenRect: CGRect(x: 0, y: 0, width: 600, height: 400), scaleFactor: 2.0, nowMs: 1_000)
        #expect(u1 == OnboardStreamConfigPolicy.Update(width: 1200, height: 800, throttled: false))
        #expect(policy.isUpdating)

        // Intermediate and final sizes arrive while u1 is still in flight -> coalesced without launching parallel updates.
        #expect(policy.requestResize(screenRect: CGRect(x: 0, y: 0, width: 500, height: 400), scaleFactor: 2.0, nowMs: 1_050) == nil)
        #expect(policy.requestResize(screenRect: CGRect(x: 0, y: 0, width: 400, height: 350), scaleFactor: 2.0, nowMs: 1_100) == nil)

        // Once u1 finishes after cooldown, final size (800x700) is applied immediately.
        let u2 = policy.completeUpdate(u1!, succeeded: true, nowMs: 1_350)
        #expect(u2 == OnboardStreamConfigPolicy.Update(width: 800, height: 700, throttled: false))
        #expect(policy.completeUpdate(u2!, succeeded: true, nowMs: 1_400) == nil)

        // Pause throttle starts, and user immediately resumes while throttle update is still in flight!
        let throttle = policy.requestThrottle(true, nowMs: 2_000)
        #expect(throttle == OnboardStreamConfigPolicy.Update(width: 800, height: 700, throttled: true))
        #expect(policy.requestThrottle(false, nowMs: 2_020) == nil)
        let unthrottle = policy.completeUpdate(throttle!, succeeded: true, nowMs: 2_050)
        #expect(unthrottle == OnboardStreamConfigPolicy.Update(width: 800, height: 700, throttled: false))
        #expect(policy.completeUpdate(unthrottle!, succeeded: true, nowMs: 2_080) == nil)
        #expect(!policy.appliedThrottled)

        // Persistent SCK error backs off instead of tight-looping.
        let retryResize = policy.requestResize(screenRect: CGRect(x: 0, y: 0, width: 500, height: 500), scaleFactor: 2.0, nowMs: 3_000)
        #expect(retryResize != nil)
        #expect(policy.completeUpdate(retryResize!, succeeded: false, nowMs: 3_050) == nil)
        #expect(policy.requestResize(screenRect: CGRect(x: 0, y: 0, width: 500, height: 500), scaleFactor: 2.0, nowMs: 3_500) == nil)
        #expect(policy.requestResize(screenRect: CGRect(x: 0, y: 0, width: 500, height: 500), scaleFactor: 2.0, nowMs: 4_100) != nil)
    }

    @Test func pendingClickExpiresAfterMaxAgeSoLaterFramesAndDwellsAreNeverCorrupted() {
        var coord = OnboardInteractionCoordinator()
        _ = coord.noteGateOpened(nowMs: 1_000)
        _ = coord.receiveFrame(
            tsMs: 1_100, gateEpoch: 1, app: "App", bundle: "ex.app", windowTitle: "Home",
            signature: Self.sig(10), geometry: nil, isStillSnapshot: false
        )

        // Click at t=2000 on a static screen; settle timer asks for still frame, which fails to arrive.
        _ = coord.beginClick(
            tsMs: 2_000, right: false, screenPoint: CGPoint(x: 40, y: 40), framePoint: (40, 40),
            app: "App", bundle: "ex.app", windowTitle: "Home"
        )
        #expect(coord.handleClickSettleTimeout(forClickTsMs: 2_000) == .requestStillFrame)

        // 3 seconds later an unrelated frame arrives -> MUST NOT emit bogus after_click for the expired click!
        let later = coord.receiveFrame(
            tsMs: 5_000, gateEpoch: 1, app: "App", bundle: "ex.app", windowTitle: "Home",
            signature: Self.sig(90), geometry: nil, isStillSnapshot: false
        )
        #expect(later == .emit(trigger: "visual", cursorX: nil, cursorY: nil, isKeyframe: false, needsOCR: false, addToFilmstrip: false))
        #expect(coord.pendingClick == nil)

        // Another click whose still capture fails -> beginDwell after maxPendingClickAgeMs MUST clear it and work!
        _ = coord.beginClick(
            tsMs: 6_000, right: false, screenPoint: CGPoint(x: 10, y: 10), framePoint: (10, 10),
            app: "App", bundle: "ex.app", windowTitle: "Home"
        )
        coord.beginDwell(
            tsMs: 9_000, screenPoint: CGPoint(x: 80, y: 80), framePoint: (80, 80),
            app: "App", bundle: "ex.app", windowTitle: "Home"
        )
        #expect(coord.pendingClick == nil)
        #expect(coord.pendingDwell?.tsMs == 9_000)

        // Gate reopening past maxPendingClickAgeMs with no held candidate must NOT request a stale still frame!
        _ = coord.beginClick(
            tsMs: 10_000, right: false, screenPoint: CGPoint(x: 20, y: 20), framePoint: (20, 20),
            app: "App", bundle: "ex.app", windowTitle: "Home"
        )
        coord.noteGatePending()
        let opened = coord.noteGateOpened(nowMs: 13_000)
        #expect(opened.pendingClickSettle == .none)
        #expect(coord.pendingClick == nil)
    }

    @Test func crossWindowPreClickNeverRelabelsWindowAWithWindowBTitle() {
        var coord = OnboardInteractionCoordinator()
        _ = coord.noteGateOpened(nowMs: 1_000)
        _ = coord.receiveFrame(
            tsMs: 4_000, gateEpoch: 1, app: "Chrome", bundle: "com.google.Chrome", windowTitle: "Window A",
            signature: Self.sig(20), geometry: nil, isStillSnapshot: false
        )

        // Switching to Window B in the same browser requests a fresh initial frame and clears stale dwells.
        coord.beginDwell(
            tsMs: 4_100, screenPoint: CGPoint(x: 10, y: 10), framePoint: (10, 10),
            app: "Chrome", bundle: "com.google.Chrome", windowTitle: "Window A"
        )
        let needsFocusFrame = coord.noteSharedFocusChanged(app: "Chrome", bundle: "com.google.Chrome", windowTitle: "Window B")
        #expect(needsFocusFrame)
        #expect(coord.pendingDwell == nil)

        // Clicking in Window B before Window B's frame arrives must NOT emit Window A's PNG labeled "Window B"!
        let click = coord.beginClick(
            tsMs: 4_500, right: false, screenPoint: CGPoint(x: 100, y: 100), framePoint: (100, 100),
            app: "Chrome", bundle: "com.google.Chrome", windowTitle: "Window B"
        )
        #expect(click.beforeClick == nil)
    }

    @Test func steadyStateVisualFramesPaceWithoutDroppingPreClickFreshnessOrUrgentClicks() {
        var coord = OnboardInteractionCoordinator()
        _ = coord.noteGateOpened(nowMs: 1_000)
        let first = coord.receiveFrame(
            tsMs: 1_000, gateEpoch: 1, app: "Terminal", bundle: "com.apple.Terminal", windowTitle: "build",
            signature: Self.sig(10), geometry: nil, isStillSnapshot: false
        )
        #expect(first == .emit(trigger: "visual", cursorX: nil, cursorY: nil, isKeyframe: true, needsOCR: true, addToFilmstrip: true))

        // Rapid continuous build-log updates < 500ms after emit refresh preClick without spamming the pipe.
        let fast1 = coord.receiveFrame(
            tsMs: 1_250, gateEpoch: 1, app: "Terminal", bundle: "com.apple.Terminal", windowTitle: "build",
            signature: Self.sig(30), geometry: nil, isStillSnapshot: false
        )
        #expect(fast1 == .preClickOnly(emitBeforeClick: nil))
        #expect(coord.preClick?.tsMs == 1_250)

        let paced = coord.receiveFrame(
            tsMs: 1_500, gateEpoch: 1, app: "Terminal", bundle: "com.apple.Terminal", windowTitle: "build",
            signature: Self.sig(50), geometry: nil, isStillSnapshot: false
        )
        #expect(paced == .emit(trigger: "visual", cursorX: nil, cursorY: nil, isKeyframe: false, needsOCR: false, addToFilmstrip: false))

        // Urgent click right after uses fresh preClick and settles at 200ms with zero pacing delay.
        let click = coord.beginClick(
            tsMs: 1_600, right: false, screenPoint: CGPoint(x: 50, y: 50), framePoint: (50, 50),
            app: "Terminal", bundle: "com.apple.Terminal", windowTitle: "build"
        )
        #expect(click.beforeClick?.tsMs == 1_500)
        let after = coord.receiveFrame(
            tsMs: 1_800, gateEpoch: 1, app: "Terminal", bundle: "com.apple.Terminal", windowTitle: "build",
            signature: Self.sig(90), geometry: nil, isStillSnapshot: false
        )
        #expect(after == .emit(trigger: "after_click", cursorX: 50, cursorY: 50, isKeyframe: true, needsOCR: true, addToFilmstrip: true))
    }

    @Test func stressCoordinatorRapidClickPauseBlockAndStopCyclesPreserveAllInvariants() {
        var coord = OnboardInteractionCoordinator()
        var nowMs: Int64 = 1_000
        var gateEpoch: UInt64 = 1
        _ = coord.noteGateOpened(nowMs: nowMs)

        for step in 0..<200 {
            nowMs += Int64(40 + (step % 7) * 60)
            let fill = UInt8((step * 37) & 0xFF)
            switch step % 9 {
            case 0:
                _ = coord.beginClick(
                    tsMs: nowMs, right: step % 2 == 0,
                    screenPoint: CGPoint(x: 100, y: 100), framePoint: (100, 100),
                    app: "App", bundle: "ex.app", windowTitle: "Main"
                )
            case 1, 2:
                // Late pre-click frame (tsMs < pendingClick) must never emit after_click.
                let frameTs = nowMs - 20
                let decision = coord.receiveFrame(
                    tsMs: frameTs, gateEpoch: gateEpoch, app: "App", bundle: "ex.app", windowTitle: "Main",
                    signature: Self.sig(fill), geometry: nil, isStillSnapshot: false
                )
                if !coord.isGateOpen || coord.isGatePending || frameTs <= coord.lastHardGateClosedAtMs {
                    #expect(decision == .drop)
                }
            case 3:
                coord.noteGatePending()
                let whilePending = coord.receiveFrame(
                    tsMs: nowMs, gateEpoch: gateEpoch, app: "App", bundle: "ex.app", windowTitle: "Main",
                    signature: Self.sig(fill), geometry: nil, isStillSnapshot: false
                )
                #expect(whilePending == .drop)
            case 4:
                gateEpoch += 1
                _ = coord.noteGateOpened(nowMs: nowMs)
            case 5:
                gateEpoch += 1
                coord.noteGateBlockedOrPaused(atMs: nowMs)
                #expect(coord.pendingClick == nil)
                #expect(coord.preClick == nil)
                #expect(coord.pendingDwell == nil)
                #expect(coord.flushPendingClickForStop() == .none)
            case 6:
                gateEpoch += 1
                _ = coord.noteGateOpened(nowMs: nowMs)
                // Stale frame from at/before lastHardGateClosedAtMs must always drop.
                let stale = coord.receiveFrame(
                    tsMs: coord.lastHardGateClosedAtMs, gateEpoch: gateEpoch, app: "App", bundle: "ex.app", windowTitle: "Main",
                    signature: Self.sig(fill), geometry: nil, isStillSnapshot: false
                )
                #expect(stale == .drop)
            case 7:
                let decision = coord.receiveFrame(
                    tsMs: nowMs, gateEpoch: gateEpoch, app: "App", bundle: "ex.app", windowTitle: "Main",
                    signature: Self.sig(fill), geometry: nil, isStillSnapshot: step % 14 == 0
                )
                if case .emit(let trigger, _, _, _, _, _) = decision, trigger == "after_click" {
                    #expect(coord.pendingClick == nil)
                }
            default:
                _ = coord.flushPendingClickForStop()
                #expect(coord.pendingClick == nil)
            }
        }
    }
}
