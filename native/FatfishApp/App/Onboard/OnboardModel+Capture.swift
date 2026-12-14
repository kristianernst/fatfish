import AppKit
import ApplicationServices
import CoreGraphics
import Darwin
import FatfishAppKit
import FatfishCore
import FatfishOnboard
import ImageIO
import SwiftUI
import UniformTypeIdentifiers

/// Screen, pointer/focus monitor, speech capture, and ordered FIFO recorder pipe wiring for `OnboardModel`.
extension OnboardModel {
    // MARK: Sharing

    /// Return, or a click on "Share <App>?": the one window in front, and only that window.
    func shareFrontWindow() async {
        guard let target = shareTarget else { return }
        await startShare { slug, generation in
            guard let pid = sharePID else { return }
            let capture = makeScreenCapture(generation: generation)
            activePickerCapture = capture
            defer {
                if activePickerCapture === capture { activePickerCapture = nil }
            }
            let result = await capture.shareFrontWindow(of: target, pid: pid)
            guard isActive(generation, forSharing: true) else {
                capture.stop()
                return
            }
            switch result {
            case .success:
                guard capture.isStreaming else {
                    capture.stop()
                    notice = capture.lastStopWasPermissionDenied
                        ? .screenRecordingMissing
                        : .failed("That window closed before capture could start.")
                    return
                }
                let hadRecorder = recorder != nil
                guard await openRecorderAndPoll(slug: slug, generation: generation) else {
                    capture.stop()
                    return
                }
                guard isActive(generation, forSharing: true), capture.isStreaming, desktopSession?.check() != false else {
                    capture.stop()
                    if !hadRecorder && !isMicOn && sharing == nil { teardownUnusedRecorder() }
                    if isActive(generation) && !capture.isStreaming {
                        notice = capture.lastStopWasPermissionDenied
                            ? .screenRecordingMissing
                            : .failed("That window closed before capture could start.")
                    }
                    return
                }
                clearStaleCaptureNotice()
                screen = capture
                began(sharing: target.name, apps: capture.sharedBundleIDs, targetPID: pid, whole: false)
            case .failure(.screenRecordingMissing):
                // Clicks and focus are still worth having: carry on without pixels (AX pre-check already passed).
                let hadRecorder = recorder != nil
                guard await openRecorderAndPoll(slug: slug, generation: generation) else { return }
                guard isActive(generation, forSharing: true), desktopSession?.check() != false else {
                    if !hadRecorder && !isMicOn && sharing == nil { teardownUnusedRecorder() }
                    return
                }
                notice = .screenRecordingMissing
                began(sharing: target.name, apps: Set([target.bundleID].compactMap { $0 }), targetPID: pid, whole: false)
            case .failure(.cancelled):
                break
            case .failure(.notShareable(let app)):
                notice = PermissionProbe.read().accessibility ? .notShareable(app: app) : .accessibilityMissing
            case .failure:
                notice = .failed("That window couldn't be shared")
            }
        }
    }

    /// "Choose apps…": the system's picker, for this capture only.
    func chooseApps() async {
        await startShare { slug, generation in
            let excluded = NSWorkspace.shared.runningApplications
                .filter { WindowExclusion.isExcludedApp(bundleID: $0.bundleIdentifier, appName: $0.localizedName ?? "") }
                .compactMap(\.bundleIdentifier) + [Bundle.main.bundleIdentifier].compactMap { $0 }
            let capture = makeScreenCapture(generation: generation)
            activePickerCapture = capture
            defer {
                if activePickerCapture === capture { activePickerCapture = nil }
            }
            let result = await capture.chooseApps(excluding: excluded)
            guard isActive(generation, forSharing: true) else {
                capture.stop()
                return
            }
            switch result {
            case .success:
                guard capture.isStreaming else {
                    capture.stop()
                    notice = capture.lastStopWasPermissionDenied
                        ? .screenRecordingMissing
                        : .failed("Those apps closed before capture could start.")
                    return
                }
                let hadRecorder = recorder != nil
                guard await openRecorderAndPoll(slug: slug, generation: generation) else {
                    capture.stop()
                    return
                }
                guard isActive(generation, forSharing: true), capture.isStreaming, desktopSession?.check() != false else {
                    capture.stop()
                    if !hadRecorder && !isMicOn && sharing == nil { teardownUnusedRecorder() }
                    if isActive(generation) && !capture.isStreaming {
                        notice = capture.lastStopWasPermissionDenied
                            ? .screenRecordingMissing
                            : .failed("Those apps closed before capture could start.")
                    }
                    return
                }
                clearStaleCaptureNotice()
                screen = capture
                began(sharing: "The apps you chose", apps: capture.sharedBundleIDs, targetPID: nil, whole: true)
            case .failure(.screenRecordingMissing):
                notice = .screenRecordingMissing
            case .failure(.cancelled):
                break
            case .failure(.notShareable(let app)):
                notice = .notShareable(app: app)
            case .failure:
                notice = .failed("Those apps couldn't be shared")
            }
        }
    }

    private func clearStaleCaptureNotice(keepScreenRecordingMissing: Bool = false) {
        switch notice {
        case .accessibilityMissing, .notShareable, .failed:
            notice = nil
        case .screenRecordingMissing where !keepScreenRecordingMissing:
            notice = nil
        default:
            break
        }
    }

    private func teardownUnusedRecorder() {
        expiryTask?.cancel()
        expiryTask = nil
        terminalSession = nil
        isSendingFrame = false
        cancelSendQueue()
        if let oldRecorder = recorder {
            recorder = nil
            Task.detached(priority: .utility) { _ = try? await oldRecorder.finish() }
        }
    }

    private func startShare(_ body: (String, UInt64) async -> Void) async {
        guard isActive(sessionGeneration, forSharing: true), !isStartingShare, !isStartingMic,
              !hasChatGPTPanel, canWatchFocus() else { return }
        isStartingShare = true
        let generation = sessionGeneration
        defer {
            if isActive(generation) {
                isStartingShare = false
                if !flow.showsHUD { desktopSession = nil }
            }
        }

        guard prepareDesktop(), let slug = await session(generation: generation),
            isActive(generation, forSharing: true), desktopSession?.check() != false
        else { return }
        guard !isSynthetic else {
            if await openRecorderAndPoll(slug: slug, generation: generation) { await playWalkthrough() }
            return
        }
        await body(slug, generation)
    }

    private func prepareDesktop() -> Bool {
        guard !isSynthetic else { return true }
        if desktopSession == nil {
            desktopSession = OnboardDesktopSession { [weak self] in self?.desktopInterrupted() }
        }
        guard desktopSession?.check() == true else {
            notice = flow.showsHUD ? .paused : .failed("Unlock your Mac to start capture.")
            return false
        }
        return true
    }

    /// A desktop interruption outlives wake and unlock. A fresh focus check on
    /// Resume must approve the newly visible window before either input reopens.
    func desktopInterrupted() {
        activePickerCapture?.stop()
        activePickerCapture = nil
        screen?.isOpen = false
        speech?.setPaused(true)
        if monitor?.isGatePending == true { discardPrivateInterval(reason: .secureField) }
        monitor?.stop()
        if flow.isCaptureActive {
            togglePause()
        } else if !flow.showsHUD && (isStartingShare || isStartingMic) {
            notice = .failed("Capture was interrupted. Try again when your Mac is unlocked.")
        }
    }

    /// Background notifications close the gate before the main actor can
    /// update the orb. Reject late frame, input and speech callbacks too.
    private var desktopCaptureActive: Bool {
        flow.isCaptureActive && desktopSession?.interrupted != true
    }

    func togglePause() {
        // A pause is always available. The floating panel must not be able
        // to resume recording over an open browser authorization flow.
        if flow.capture == .paused, hasChatGPTPanel { return }
        var resumedFromInterrupt = false
        if flow.capture == .paused, let desktopSession {
            resumedFromInterrupt = desktopSession.interrupted
            guard desktopSession.resume() else { return }
        }
        guard let message = flow.togglePause() else { return }
        send(message)
        let paused = flow.capture == .paused
        let generation = sessionGeneration
        if paused {
            resetLiveQuestions()
            if monitor?.isGatePending == true {
                discardPrivateInterval(reason: .secureField)
            } else {
                let now = Self.nowMs()
                lastGateClosedAtMs = max(lastGateClosedAtMs, now)
                pending = nil
                captureRuntime.purgeForHardGateClose(atMs: now)
            }
            if captureRuntime.speechDraft.nextReleaseMs == nil {
                monitor?.setPaused(true)
            } else {
                // Keep lightweight AX privacy watch only through the remaining <= 2.5s speech
                // lookback window, then release safe pre-pause speech and suspend AX polling.
                monitor?.setPointerPaused(true)
                schedulePauseSpeechDrainAndSuspend(generation: generation)
            }
        } else {
            if resumedFromInterrupt {
                monitor?.start()
            } else {
                monitor?.setPointerPaused(false)
                monitor?.setPaused(false)
            }
        }
        syncGate()
        if paused {
            notice = .paused
        } else {
            if notice == .paused { notice = gateNotice }
            if desktopCaptureActive, monitor?.isCaptureAllowed == true {
                releaseSpeech()
                let opened = captureRuntime.coordinator.noteGateOpened(nowMs: Self.nowMs())
                if opened.needsInitialStillCheck {
                    scheduleInitialStillCapture(generation: generation)
                }
            }
        }
    }

    private func schedulePauseSpeechDrainAndSuspend(generation: UInt64) {
        let runtime = captureRuntime
        guard let next = runtime.speechDraft.nextReleaseMs else {
            monitor?.setPaused(true)
            return
        }
        let delayMs = max(1, next - Self.nowMs())
        runtime.releaseSpeechTask?.cancel()
        runtime.releaseSpeechTask = Task { [weak self, weak runtime] in
            try? await Task.sleep(for: .milliseconds(delayMs))
            guard !Task.isCancelled, let self, let runtime,
                self.isActive(generation), self.captureRuntime === runtime
            else { return }
            runtime.releaseSpeechTask = nil
            guard self.flow.capture == .paused else { return }
            if self.desktopSession?.interrupted != true, self.monitor?.isCaptureAllowed == true {
                self.releaseSpeech()
            }
            if runtime.speechDraft.nextReleaseMs == nil {
                self.monitor?.setPaused(true)
            } else {
                self.schedulePauseSpeechDrainAndSuspend(generation: generation)
            }
        }
    }

    /// Asks macOS for the microphone the first time, and only from here: the person's own click.
    func toggleMic() async {
        if isMicOn {
            speech?.stop()
            speech = nil
            isMicOn = false
            flow.isListening = false
            if sharing == nil, flow.showsHUD { await stopAndReview() }
            return
        }
        guard !isBusy, !isStartingMic, !isStartingShare, isOpen, !isEnded, !hasChatGPTPanel,
              flow.capture != .stopped, canWatchFocus() else { return }
        isStartingMic = true
        let generation = sessionGeneration
        defer {
            if isActive(generation) {
                isStartingMic = false
                if !isMicOn && sharing == nil {
                    monitor?.stop()
                    monitor = nil
                }
                if !flow.showsHUD { desktopSession = nil }
            }
        }
        let wasPaused = flow.capture == .paused
        let hadRecorder = recorder != nil

        if !isSynthetic {
            guard prepareDesktop() else { return }
            // Ensure focus/password-field monitoring is active even for mic-only sessions (fail closed).
            if monitor == nil {
                let interactionMonitor = OnboardInteractionMonitor { [weak self] in self?.signal($0) }
                self.monitor = interactionMonitor
                interactionMonitor.start()
            }
            let speech = speech ?? OnboardSpeechCapture(
                onWord: { [weak self] in self?.heard($0) },
                onSettledWords: { [weak self] in self?.heard(settled: $0) },
                onEnd: { [weak self] in self?.speechEnded() })
            self.speech = speech
            // The mic feed is closed until this walkthrough has an approved recorder.
            let availability = await speech.start(startPaused: true)
            guard isActive(generation), !isEnded, !isBusy, flow.capture != .stopped else {
                speech.stop()
                if self.speech === speech { self.speech = nil }
                return
            }
            guard availability == .listening, self.speech === speech, speech.isListening else {
                speech.stop()
                if self.speech === speech { self.speech = nil }
                notice = .textOnly
                return
            }
            guard let slug = await session(generation: generation), canContinueMic(generation, speech: speech),
                await openRecorderAndPoll(slug: slug, generation: generation), canContinueMic(generation, speech: speech)
            else {
                speech.stop()
                if self.speech === speech { self.speech = nil }
                if !hadRecorder && sharing == nil && !isMicOn { teardownUnusedRecorder() }
                return
            }
        }
        if isSynthetic && recorder == nil {
            guard let slug = await session(generation: generation), await openRecorderAndPoll(slug: slug, generation: generation) else { return }
        }
        // If capture was paused when the user clicked Mic, resume honestly so DreamyEdgeHue and UI
        // match the live microphone. If they clicked Pause while awaiting the permission prompt, keep paused.
        if wasPaused, flow.capture == .paused, desktopSession?.interrupted != true {
            togglePause()
        }
        if notice == .textOnly || notice == .accessibilityMissing {
            notice = nil
        }
        listeningSinceMs = Self.nowMs()
        isMicOn = true
        flow.isListening = true
        // A live microphone always shows as capture: the orb and the edge come on with it.
        flow.begin()
        guard desktopSession?.check() != false else {
            desktopInterrupted()
            return
        }
        syncGate()
    }

    private func canContinueMic(_ generation: UInt64, speech: OnboardSpeechCapture) -> Bool {
        isActive(generation) && !isEnded && !isBusy && flow.capture != .stopped && self.speech === speech && speech.isListening
    }

    private func speechEnded() {
        let wasListening = isMicOn || flow.isListening
        speech = nil
        isMicOn = false
        flow.isListening = false
        if wasListening {
            if sharing == nil, flow.showsHUD {
                let generation = sessionGeneration
                Task { [weak self] in
                    guard let self, self.isActive(generation) else { return }
                    await self.stopAndReview()
                    if self.isActive(generation), self.notice == nil {
                        self.notice = .textOnly
                    }
                }
            } else {
                notice = .textOnly
            }
        }
    }

    private func makeScreenCapture(generation: UInt64) -> OnboardScreenCapture {
        OnboardScreenCapture(
            onFrame: { [weak self] frame in
                guard let self else {
                    frame.scrubBitmap()
                    return
                }
                self.captured(frame, generation: generation)
            },
            onEnd: { [weak self] in
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        self?.sharingEnded(generation: generation)
                    }
                }
            })
    }

    /// Sharing anything on screen needs Accessibility: without it a password field cannot be seen coming.
    private func canWatchFocus() -> Bool {
        guard isSynthetic || PermissionProbe.read().accessibility else {
            notice = .accessibilityMissing
            return false
        }
        return true
    }

    /// Share and Mic are the only entry points. Keep screen and speech gates closed
    /// until the recorder acknowledges this exact draft, off the main thread.
    private func openRecorderAndPoll(slug: String, generation: UInt64) async -> Bool {
        guard let draft, draft.slug == slug, isActive(generation), !isEnded, !isBusy,
            desktopSession?.check() != false
        else { return false }
        if recorder != nil { return desktopCaptureActive || flow.capture == .paused }
        do {
            let (newRecorder, remaining, terminal) = try await openRecorder(draft)
            guard isActive(generation), !isEnded, !isBusy, flow.capture != .stopped, !Task.isCancelled else {
                _ = try? await newRecorder.finish()
                return false
            }
            expiryTask = Task { [weak self] in
                try? await Task.sleep(for: .seconds(remaining))
                guard !Task.isCancelled, let self, self.isActive(generation) else { return }
                self.expiryTask = nil
                await self.stopAndReview()
            }
            terminalSession = terminal
            recorder = newRecorder
            let (stream, continuation) = AsyncStream<QueuedWire>.makeStream()
            sendQueue = continuation
            sendDrainTask = Task { [weak self] in
                for await item in stream {
                    let message = await item.resolved()
                    let result = await newRecorder.send(message)
                    if result == .sent {
                        self?.observeForQuestion(message, generation: generation)
                    }
                    if item.isFrame {
                        self?.frameSendCompleted(generation: generation)
                    }
                    if result == .broken {
                        await self?.recorderLeft(for: newRecorder, generation: generation)
                        break
                    }
                }
            }
            // An agent may ask something while the recorder runs.
            ensurePollTask(generation: generation)
            return true
        } catch {
            guard isActive(generation), !isEnded else { return false }
            if case .refused(code: "confirmation_declined") = error { return false }
            notice = .failed("Couldn’t start the walkthrough. Check capture access and try again.")
            return false
        }
    }

    func ensurePollTask(generation: UInt64) {
        guard pollTask == nil, !isLocalCopy else { return }
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                await self?.poll(generation: generation)
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }

    private func frameSendCompleted(generation: UInt64) {
        guard generation == sessionGeneration else { return }
        isSendingFrame = false
        deliverNextKeyframe()
        updateScreenBackpressure()
    }

    /// `whole`: the apps are shared with every window they have, not one window.
    private func began(sharing what: String, apps: Set<String>, targetPID: pid_t?, whole: Bool) {
        sharing = what
        sharedBundles = apps
        sharesWhole = whole
        if isMicOn {
            // Preserve buffered speech waiting in the retrospective privacy lookback when
            // adding screen sharing to an already-live microphone walkthrough.
            let savedSpeechDraft = captureRuntime.speechDraft
            let savedPrivacyInterval = captureRuntime.privacyInterval
            captureRuntime.resetAll()
            captureRuntime.speechDraft = savedSpeechDraft
            captureRuntime.privacyInterval = savedPrivacyInterval
        } else {
            captureRuntime.resetAll()
        }
        flow.begin()
        monitor?.stop()
        let monitor = OnboardInteractionMonitor { [weak self] in self?.signal($0) }
        monitor.sharedBundleIDs = apps
        monitor.sharedTargetPID = targetPID
        if whole { monitor.sharedBrowsers = apps.filter { WindowExclusion.isBrowserBundle($0) } }
        self.monitor = monitor
        guard desktopSession?.check() == true else {
            desktopInterrupted()
            return
        }
        // Hold screen closed until monitor finishes its first AX evaluation.
        syncGate()
        monitor.start()
        if let targetPID, let app = NSRunningApplication(processIdentifier: targetPID),
            let bundle = app.bundleIdentifier, apps.contains(bundle) {
            app.activate()
        }
    }

    /// The made-up walkthrough: its lines go to the made-up recorder, and its brief appears.
    private func playWalkthrough() async {
        for message in SyntheticOnboardData.walkthrough { send(message) }
        sharing = SyntheticOnboardData.shareTarget.name
        flow.begin()
        brief = SyntheticOnboardData.brief
        prompts = SyntheticOnboardData.prompts
    }

    func stopCapturing() {
        resetLiveQuestions()
        workspace.recoverOrbNote()
        desktopSession = nil
        if notice == gateNotice { notice = nil }
        gateNotice = nil
        terminalSession = nil
        expiryTask?.cancel()
        expiryTask = nil
        captureRuntime.resetAll()
        captureRuntime = OnboardCaptureRuntime()
        activePickerCapture?.stop()
        activePickerCapture = nil
        screen?.stop()
        screen = nil
        monitor?.stop()
        monitor = nil
        speech?.stop()
        speech = nil
        isMicOn = false
        isSendingFrame = false
        pending = nil
        pollTask?.cancel()
        pollTask = nil
        writingTask?.cancel()
        writingTask = nil
        flow.stop()
    }

    func cancelSendQueue() {
        sendQueue?.finish()
        sendQueue = nil
        sendDrainTask?.cancel()
        sendDrainTask = nil
    }

    @discardableResult
    func finishRecording() async -> Bool {
        let generation = sessionGeneration
        await flushFinalKeyframeBeforeStop(generation: generation)
        guard isActive(generation) else { return false }
        releaseSpeech(finishing: true)
        stopCapturing()
        // Drain every queued control/taint/pin message in strict FIFO order before writing `stop`.
        sendQueue?.finish()
        sendQueue = nil
        let drain = sendDrainTask
        sendDrainTask = nil
        await drain?.value
        guard isActive(generation) else { return false }
        guard let recorder else { return true }
        self.recorder = nil
        do {
            _ = try await recorder.finish()
            return true
        } catch {
            return false
        }
    }

    /// Stop sensor input synchronously. A click can only use a frame that arrived
    /// before Stop. Keep privacy checks alive while the bounded OCR queue drains.
    private func flushFinalKeyframeBeforeStop(generation: UInt64) async {
        let runtime = captureRuntime
        runtime.finishing = true
        runtime.cancelTimers()
        activePickerCapture?.stop()
        activePickerCapture = nil
        screen?.stop()
        screen = nil
        speech?.stop()
        speech = nil
        isMicOn = false
        flow.isListening = false

        guard !isSynthetic, isActive(generation), !isEnded, recorder != nil else { return }
        let deadline = ContinuousClock.now + .milliseconds(900)
        while isActive(generation), captureRuntime === runtime, recorder != nil, let monitor {
            let canDeliver = monitor.isCaptureAllowed && desktopCaptureActive
            if canDeliver {
                if case .promoteHeldCandidate(let click) = runtime.coordinator.flushPendingClickForStop() {
                    promoteHeldPostClick(click, runtime: runtime, generation: generation)
                }
                pumpOCRWorkerIfIdle()
                deliverNextKeyframe()
            }
            // Exit immediately when no gate check is pending and either nothing remains to deliver
            // or capture is paused/blocked/interrupted so nothing more can legally be delivered.
            if !monitor.isGatePending && (!canDeliver || !runtime.hasUndeliveredKeyframes) { break }
            if Task.isCancelled || ContinuousClock.now >= deadline {
                if monitor.isGatePending { discardPrivateInterval(reason: .secureField) }
                break
            }
            // Do not await a potentially blocked AX call on Stop. The main actor must also
            // be free to process a late gate decision and pipe acknowledgements.
            try? await Task.sleep(for: .milliseconds(12))
        }
    }

    private func discardPrivateInterval(reason: TaintReason) {
        resetLiveQuestions()
        let now = Self.nowMs()
        let cutoff = captureRuntime.privacyInterval.cutoff(at: now)
        captureRuntime.privacyInterval.resolve()
        lastGateClosedAtMs = max(lastGateClosedAtMs, now)
        pending = nil
        captureRuntime.purgeForHardGateClose(atMs: now)
        captureRuntime.speechDraft.discard(since: cutoff)
        send(.taint(tsMs: now, windowMs: now - cutoff, reason: reason))
        purgeTaintedEvidence(since: cutoff)
    }

    /// macOS has ended this stream. A stopped stream cannot be resumed with Pause.
    private func sharingEnded(generation: UInt64) {
        guard generation == sessionGeneration, screen != nil else { return }
        screen?.stop()
        screen = nil
        Task { [weak self] in
            guard let self, self.isActive(generation) else { return }
            await self.stopAndReview()
        }
    }

    // MARK: What capture sees

    private func signal(_ signal: OnboardInteractionMonitor.Signal) {
        let generation = sessionGeneration
        let runtime = captureRuntime

        if case .gatePending = signal {
            // Fail closed immediately on screen & speech while AX resolves, WITHOUT destroying
            // an in-progress click or pre-pending OCR unless AX actually resolves `.blocked`.
            runtime.privacyInterval.begin(at: Self.nowMs())
            runtime.delivery.invalidateCheck()
            runtime.coordinator.noteGatePending()
            syncGate()
            return
        }
        if case .gate(let gate) = signal {
            if case .blocked(let reason, _) = gate {
                // What was captured just before the password field, or the app, is thrown away
                // both in the recorder's holdback buffer AND in this app's in-memory filmstrip/thumbnails.
                discardPrivateInterval(reason: reason)
                if flow.capture == .paused && runtime.speechDraft.nextReleaseMs == nil {
                    monitor?.setPaused(true)
                }
                syncGate()
                gateNotice = (monitor?.isAccessibilityTrusted == false) ? .accessibilityMissing : gate.notice
                if flow.capture != .paused { notice = gateNotice }
            } else {
                runtime.privacyInterval.resolve()
                if notice == gateNotice || notice == .accessibilityMissing {
                    notice = nil
                }
                gateNotice = nil
                let opened = runtime.coordinator.noteGateOpened(nowMs: Self.nowMs())
                syncGate()
                if desktopCaptureActive {
                    if !runtime.finishing { releaseSpeech() }
                    resumePendingWorkAfterGateOpen(opened: opened, runtime: runtime, generation: generation)
                }
            }
            return
        }

        // What happens in an app that was not shared is not recorded at all.
        guard !runtime.finishing, desktopCaptureActive, monitor?.isCaptureAllowed == true else { return }
        let resolvedFront: (app: AppIdentity, windowTitle: String?)
        if let front = sharedFront {
            resolvedFront = front
        } else if case .click(_, _, _, _, _, let windowNumber) = signal,
            !sharesWhole,
            let activeScreen = screen,
            let sharedWindowID = activeScreen.sharedWindowID,
            let windowNumber, windowNumber == Int(sharedWindowID),
            sharedBundles.count == 1,
            let singleBundle = sharedBundles.first,
            let appName = sharing, !appName.isEmpty
        {
            // Direct click into the shared single window while fatfish was frontmost
            // (arriving one turn ahead of NSWorkspace.didActivateApplicationNotification).
            resolvedFront = (AppIdentity(name: appName, bundleID: singleBundle), runtime.lastSharedWindowTitle)
        } else {
            return
        }
        let front = resolvedFront
        let now = Self.nowMs()
        let windowTitle = front.windowTitle ?? ""
        if !windowTitle.isEmpty {
            runtime.lastSharedWindowTitle = windowTitle
        }

        var event = OnboardWireMessage.Event(tsMs: now, kind: "focus")
        event.app = front.app.name
        event.bundle = front.app.bundleID ?? ""
        event.windowTitle = windowTitle

        switch signal {
        case .click(let at, let right, let count, let clickMs, let title, let windowNumber):
            guard clickMs > lastGateClosedAtMs else { return }
            event.tsMs = clickMs
            event.windowTitle = title ?? event.windowTitle
            if count > 1 { event.detail["click_count"] = String(count) }
            if !sharesWhole, screen != nil, monitor?.sharedTargetPID != nil {
                event.detail["share"] = "window"
            }
            let framePt: (x: Int, y: Int)?
            if let activeScreen = screen, !activeScreen.sharedContentRect.isEmpty {
                if let id = activeScreen.sharedWindowID, let windowNumber, windowNumber > 0,
                    windowNumber != Int(id) { return }
                // Ignore clicks outside the shared window/display so interacting with other regions
                // never emits phantom clicks or keyframes for the shared app.
                guard let mapped = activeScreen.framePoint(forScreenPoint: at) else { return }
                framePt = mapped
            } else {
                framePt = nil
            }
            event.kind = "click"
            if right { event.detail["button"] = "right" }
            event.x = framePt?.x
            event.y = framePt?.y
            pending = ("click", at)
            let control = screen.flatMap { monitor?.clickedControl(at: at, windowNumber: windowNumber, screen: $0) }
            sendQueue?.yield(QueuedWire(message: .event(event), isFrame: false, control: control))

            guard screen != nil else { return }
            let outcome = runtime.coordinator.beginClick(
                tsMs: clickMs,
                right: right,
                screenPoint: at,
                framePoint: framePt,
                app: event.app,
                bundle: event.bundle,
                windowTitle: event.windowTitle
            )
            if let prior = outcome.flushPriorClickCandidate {
                promoteHeldPostClick(prior, runtime: runtime, generation: generation)
            } else {
                runtime.clearHeldPostClick()
            }
            if let beforePlan = outcome.beforeClick, let prePNG = runtime.preClickPNG {
                enqueueBeforeClickOCR(beforePlan, png: prePNG, bitmap: nil, runtime: runtime, generation: generation)
            }
            updateScreenBackpressure()
            screen?.requestNextFrame()
            scheduleClickSettle(
                forClickTsMs: clickMs, delayMs: max(1, outcome.settleAfterMs - (now - clickMs)), generation: generation
            )

        case .dwell(let at):
            let framePt: (x: Int, y: Int)?
            if let activeScreen = screen, !activeScreen.sharedContentRect.isEmpty {
                guard let mapped = activeScreen.framePoint(forScreenPoint: at) else { return }
                framePt = mapped
            } else {
                framePt = nil
            }
            event.kind = "dwell"
            event.x = framePt?.x
            event.y = framePt?.y
            pending = ("dwell", at)
            send(.event(event))

            guard screen != nil else { return }
            runtime.coordinator.beginDwell(
                tsMs: now,
                screenPoint: at,
                framePoint: framePt,
                app: event.app,
                bundle: event.bundle,
                windowTitle: event.windowTitle
            )
            updateScreenBackpressure()
            screen?.requestNextFrame()
            scheduleStillFallbackForDwell(generation: generation)

        case .focus:
            send(.event(event))
            if screen != nil,
                runtime.coordinator.noteSharedFocusChanged(app: event.app, bundle: event.bundle, windowTitle: event.windowTitle)
            {
                updateScreenBackpressure()
                screen?.requestNextFrame()
                scheduleInitialStillCapture(generation: generation)
            }

        case .gate, .gatePending:
            break
        }
    }

    private func resumePendingWorkAfterGateOpen(
        opened: OnboardInteractionCoordinator.GateOpenedOutcome,
        runtime: OnboardCaptureRuntime,
        generation: UInt64
    ) {
        deliverNextKeyframe()
        if runtime.finishing {
            if case .promoteHeldCandidate(let click) = opened.pendingClickSettle {
                promoteHeldPostClick(click, runtime: runtime, generation: generation)
            }
            return
        }

        switch opened.pendingClickSettle {
        case .promoteHeldCandidate(let click):
            promoteHeldPostClick(click, runtime: runtime, generation: generation)
        case .requestStillFrame:
            screen?.captureStillFrame()
            if let click = runtime.coordinator.pendingClick {
                schedulePendingClickExpiry(forClickTsMs: click.tsMs, generation: generation)
            }
        case .none:
            if let remaining = opened.remainingClickSettleMs,
                let click = runtime.coordinator.pendingClick,
                runtime.clickSettleTask == nil
            {
                scheduleClickSettle(forClickTsMs: click.tsMs, delayMs: remaining, generation: generation)
            }
        }

        if opened.needsInitialStillCheck {
            scheduleInitialStillCapture(generation: generation)
        }
        pumpOCRWorkerIfIdle()
        updateScreenBackpressure()
    }

    private func scheduleClickSettle(forClickTsMs clickTsMs: Int64, delayMs: Int64, generation: UInt64) {
        let runtime = captureRuntime
        runtime.clickSettleTask?.cancel()
        runtime.clickSettleTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(max(1, delayMs)))
            guard !Task.isCancelled, let self, self.isActive(generation) else { return }
            let rt = self.captureRuntime
            rt.clickSettleTask = nil
            guard self.desktopCaptureActive else { return }
            switch rt.coordinator.handleClickSettleTimeout(forClickTsMs: clickTsMs) {
            case .promoteHeldCandidate(let click):
                self.promoteHeldPostClick(click, runtime: rt, generation: generation)
            case .requestStillFrame:
                self.screen?.captureStillFrame()
                self.schedulePendingClickExpiry(forClickTsMs: clickTsMs, generation: generation)
            case .none:
                break
            }
        }
    }

    private func schedulePendingClickExpiry(forClickTsMs clickTsMs: Int64, generation: UInt64) {
        let runtime = captureRuntime
        let remaining = max(1, OnboardInteractionCoordinator.maxPendingClickAgeMs - (Self.nowMs() - clickTsMs) + 1)
        runtime.clickSettleTask?.cancel()
        runtime.clickSettleTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(remaining))
            guard !Task.isCancelled, let self, self.isActive(generation) else { return }
            let rt = self.captureRuntime
            rt.clickSettleTask = nil
            if rt.coordinator.expirePendingClickIfNeeded(nowMs: Self.nowMs()) {
                self.pending = nil
                self.updateScreenBackpressure()
            }
        }
    }

    private func scheduleInitialStillCapture(generation: UInt64) {
        let runtime = captureRuntime
        runtime.stillFrameTask?.cancel()
        runtime.stillFrameTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled, let self, self.isActive(generation) else { return }
            let rt = self.captureRuntime
            rt.stillFrameTask = nil
            guard self.desktopCaptureActive,
                self.monitor?.isCaptureAllowed == true,
                rt.coordinator.needsInitialFrame
            else { return }
            self.screen?.captureStillFrame()
        }
    }

    private func scheduleStillFallbackForDwell(generation: UInt64) {
        let runtime = captureRuntime
        runtime.stillFrameTask?.cancel()
        runtime.stillFrameTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled, let self, self.isActive(generation) else { return }
            let rt = self.captureRuntime
            rt.stillFrameTask = nil
            guard self.desktopCaptureActive,
                self.monitor?.isCaptureAllowed == true,
                rt.coordinator.pendingDwell != nil
            else { return }
            self.screen?.captureStillFrame()
        }
    }

    private func enqueueBeforeClickOCR(
        _ plan: OnboardInteractionCoordinator.BeforeClickPlan,
        png: Data,
        bitmap: RedactedBitmap?,
        runtime: OnboardCaptureRuntime,
        generation: UInt64
    ) {
        var frame = OnboardWireMessage.Frame(tsMs: plan.tsMs, png: png)
        frame.trigger = "before_click"
        frame.app = plan.app
        frame.bundle = plan.bundle
        frame.windowTitle = plan.windowTitle
        frame.cursorX = plan.cursorX
        frame.cursorY = plan.cursorY
        frame.forceKeep = true
        runtime.enqueueOCR(OnboardCaptureRuntime.QueuedOCRJob(
            frame: frame,
            bitmap: bitmap,
            signature: runtime.coordinator.preClick?.signature,
            isClickRelated: true,
            addToFilmstrip: false,
            generation: generation
        ))
        pumpOCRWorkerIfIdle()
        updateScreenBackpressure()
    }

    private func promoteHeldPostClick(
        _ click: OnboardInteractionCoordinator.PendingClick,
        runtime: OnboardCaptureRuntime,
        generation: UInt64
    ) {
        guard let held = runtime.takeHeldPostClick() else { return }
        guard held.tsMs > lastGateClosedAtMs else {
            var png = held.png
            held.bitmap?.scrub()
            Self.scrubLocalData(&png)
            return
        }
        pending = nil
        var frame = OnboardWireMessage.Frame(tsMs: held.tsMs, png: held.png)
        frame.trigger = "after_click"
        frame.app = held.app.isEmpty ? click.app : held.app
        frame.bundle = held.bundle.isEmpty ? click.bundle : held.bundle
        frame.windowTitle = held.windowTitle.isEmpty ? click.windowTitle : held.windowTitle
        frame.dirtyRect = held.dirtyRect
        let pt = held.geometry?.framePoint(forScreenPoint: click.screenPoint) ?? click.framePoint
        frame.cursorX = pt?.x
        frame.cursorY = pt?.y
        frame.forceKeep = true
        runtime.enqueueOCR(OnboardCaptureRuntime.QueuedOCRJob(
            frame: frame,
            bitmap: held.bitmap,
            signature: held.signature,
            isClickRelated: true,
            addToFilmstrip: true,
            generation: generation
        ))
        pumpOCRWorkerIfIdle()
        updateScreenBackpressure()
    }

    private func purgeTaintedEvidence(since cutoffMs: Int64) {
        let taintedIDs = brief.evidence.filter { $0.tsMs >= cutoffMs }.map(\.id)
        guard !taintedIDs.isEmpty else { return }
        withAnimation(Motion.adaptive(Motion.unfold)) {
            for id in taintedIDs { brief.remove(id) }
        }
        for id in taintedIDs { thumbnails[id] = nil }
    }

    /// The app in front and its window's title, if that app is one the person shared.
    private var sharedFront: (app: AppIdentity, windowTitle: String?)? {
        guard let front = monitor?.front, let bundle = front.app.bundleID, sharedBundles.contains(bundle) else { return nil }
        return front
    }

    /// Remember the moment at the first keystroke. A slow typist can still
    /// refer to that picture after the person moves on to a different window.
    var nearbyPicture: EvidenceFrame.ID? {
        guard desktopCaptureActive, !captureRuntime.finishing, monitor?.isCaptureAllowed == true,
            let frame = brief.evidence.last, frame.tsMs > lastGateClosedAtMs,
            (0...3_000).contains(Self.nowMs() - frame.tsMs) else { return nil }
        let context = resolvedFrameMetadata()
        guard !context.app.isEmpty, frame.app == context.app,
            frame.windowTitle == context.windowTitle else { return nil }
        return frame.id
    }

    private func resolvedFrameMetadata() -> (app: String, bundle: String, windowTitle: String) {
        let runtime = captureRuntime
        if let front = sharedFront {
            let title = front.windowTitle ?? ""
            if !title.isEmpty { runtime.lastSharedWindowTitle = title }
            return (front.app.name, front.app.bundleID ?? "", title)
        }
        // A shared single window is still in the frame while another app (or fatfish) is in front:
        // preserve that shared window's app/bundle/title without ever naming the unshared front app.
        if !sharesWhole {
            let singleBundle = sharedBundles.count == 1 ? (sharedBundles.first ?? "") : ""
            return (sharing ?? "", singleBundle, runtime.lastSharedWindowTitle)
        }
        return ("", "", "")
    }

    /// Frames and speech are dropped/paused at the source while capture is paused or the gate is
    /// shut/pending. Fails closed whenever no interaction monitor is active.
    private func syncGate() {
        let monitorAllowed = monitor?.isCaptureAllowed ?? false
        let active = desktopCaptureActive
        let allowed = active && monitorAllowed
        screen?.isOpen = allowed
        guard let speech else { return }
        if !active || !isMicOn {
            speech.setPaused(true)
        } else if let monitor, monitor.isGatePending && monitor.hasEvaluatedGate && monitor.gate.isOpen {
            speech.setGatePending(true)
        } else if allowed {
            let isFirstUnpause = !speech.hasUnpausedOnce
            speech.setGatePending(false)
            speech.setPaused(false)
            if isFirstUnpause && speech.hasUnpausedOnce {
                listeningSinceMs = Self.nowMs()
            }
        } else {
            speech.setPaused(true)
        }
    }

    private func updateScreenBackpressure() {
        let runtime = captureRuntime
        let urgent = runtime.coordinator.pendingClick != nil || runtime.coordinator.pendingDwell != nil
            || runtime.coordinator.needsInitialFrame
        screen?.isUrgentFrameRequested = urgent
        screen?.isAcceptingFrames = urgent || (!isSendingFrame && runtime.delivery.isEmpty)
    }

    private nonisolated static let keyframeOCRTimeout: Duration = .milliseconds(800)
    private nonisolated static let maxKeyframeOCRUTF8Bytes = 8 * 1024

    private struct KeyframeOCROutcome: Sendable {
        var png: Data?
        var ocrText: String?
    }

    private struct PrivacyTargetSnapshot: Sendable {
        let pid: pid_t
        let identity: AppIdentity
        let checkNonMinimizedWindows: Bool
    }

    private struct PostOCRPrivacySnapshot: Sendable {
        let frameApp: String
        let frameBundle: String
        let frameWindowTitle: String
        let frontTarget: PrivacyTargetSnapshot?
        let sharedTargets: [PrivacyTargetSnapshot]
    }

    private func captured(_ captured: OnboardScreenCapture.Frame, generation: UInt64) {
        // Drop any frame stamped at or before the most recent gate closure/pause boundary.
        guard generation == sessionGeneration, !captureRuntime.finishing, desktopCaptureActive, let monitor, monitor.isCaptureAllowed,
            captured.tsMs > lastGateClosedAtMs, recorder != nil
        else {
            captured.scrubBitmap()
            return
        }

        let runtime = captureRuntime
        let meta = resolvedFrameMetadata()
        let decision = runtime.coordinator.receiveFrame(
            tsMs: captured.tsMs,
            gateEpoch: captured.gateEpoch,
            app: meta.app,
            bundle: meta.bundle,
            windowTitle: meta.windowTitle,
            signature: captured.signature,
            geometry: captured.geometry,
            isStillSnapshot: captured.isStillSnapshot
        )

        switch decision {
        case .drop:
            captured.scrubBitmap()
            return

        case .preClickOnly(let lateBefore):
            runtime.setPreClickPNG(captured.png)
            if let lateBefore {
                enqueueBeforeClickOCR(lateBefore, png: captured.png, bitmap: captured.bitmap, runtime: runtime, generation: generation)
            } else {
                captured.scrubBitmap()
            }
            return

        case .holdPostClickCandidate:
            runtime.setPreClickPNG(captured.png)
            runtime.setHeldPostClick(OnboardCaptureRuntime.HeldPostClickFrame(
                tsMs: captured.tsMs,
                png: captured.png,
                dirtyRect: captured.dirtyRect,
                app: meta.app,
                bundle: meta.bundle,
                windowTitle: meta.windowTitle,
                geometry: captured.geometry,
                signature: captured.signature,
                bitmap: captured.bitmap
            ))
            return

        case .emit(let trigger, let cursorX, let cursorY, let isKeyframe, let needsOCR, let addToFilmstrip):
            runtime.setPreClickPNG(captured.png)
            if trigger == "after_click" || trigger == "dwell" {
                pending = nil
                runtime.clickSettleTask?.cancel()
                runtime.clickSettleTask = nil
                runtime.clearHeldPostClick()
            }
            runtime.stillFrameTask?.cancel()
            runtime.stillFrameTask = nil

            var frame = OnboardWireMessage.Frame(tsMs: captured.tsMs, png: captured.png)
            frame.trigger = trigger
            frame.app = meta.app
            frame.bundle = meta.bundle
            frame.windowTitle = meta.windowTitle
            frame.dirtyRect = captured.dirtyRect
            frame.cursorX = cursorX
            frame.cursorY = cursorY
            frame.forceKeep = isKeyframe

            if needsOCR {
                let isClickRelated = trigger == "after_click" || trigger == "before_click" || trigger == "click"
                runtime.enqueueOCR(OnboardCaptureRuntime.QueuedOCRJob(
                    frame: frame,
                    bitmap: captured.bitmap,
                    signature: captured.signature,
                    isClickRelated: isClickRelated,
                    addToFilmstrip: addToFilmstrip,
                    generation: generation
                ))
                pumpOCRWorkerIfIdle()
                updateScreenBackpressure()
                return
            }

            captured.scrubBitmap()
            if isKeyframe {
                dispatchReadyFrame(OnboardCaptureRuntime.PendingReadyFrame(
                    frame: frame,
                    isKeyframe: true,
                    addToFilmstrip: addToFilmstrip,
                    signature: captured.signature,
                    isClickRelated: false,
                    generation: generation
                ))
            } else if !isSendingFrame && runtime.delivery.isEmpty {
                // One visual frame on the pipe at a time: a slow recorder drops visual frames, not memory.
                emitFrameNow(OnboardCaptureRuntime.PendingReadyFrame(
                    frame: frame,
                    isKeyframe: false,
                    addToFilmstrip: false,
                    signature: captured.signature,
                    isClickRelated: false,
                    generation: generation
                ))
            }
            updateScreenBackpressure()
        }
    }

    private func pumpOCRWorkerIfIdle() {
        let runtime = captureRuntime
        guard runtime.ocrTask == nil, let job = runtime.ocrQueue.dequeue() else { return }
        let generation = job.generation

        guard generation == sessionGeneration,
            desktopCaptureActive,
            recorder != nil,
            job.frame.tsMs > lastGateClosedAtMs
        else {
            job.bitmap?.scrub()
            var png = job.frame.png
            Self.scrubLocalData(&png)
            runtime.coordinator.noteOCRDropped(tsMs: job.frame.tsMs)
            pumpOCRWorkerIfIdle()
            return
        }

        runtime.activeOCRJobID &+= 1
        let jobID = runtime.activeOCRJobID
        runtime.activeOCRFrameTsMs = job.frame.tsMs
        let capturedPNG = job.frame.png
        let capturedBitmap = job.bitmap
        let baseFrame = job.frame
        let signature = job.signature
        let isClickRelated = job.isClickRelated
        let addToFilmstrip = job.addToFilmstrip
        let capturedRuntime = runtime

        runtime.ocrTask = Task { [weak self] in
            var outcome = await Self.recognizeKeyframeOCR(pngData: capturedPNG, bitmap: capturedBitmap)
            guard let self else {
                if var png = outcome.png {
                    outcome.png = nil
                    Self.scrubLocalData(&png)
                }
                return
            }
            defer {
                if capturedRuntime.activeOCRJobID == jobID {
                    capturedRuntime.ocrTask = nil
                    capturedRuntime.activeOCRFrameTsMs = nil
                    self.pumpOCRWorkerIfIdle()
                    self.updateScreenBackpressure()
                }
            }

            @MainActor func dropAndScrub() {
                if var png = outcome.png {
                    outcome.png = nil
                    Self.scrubLocalData(&png)
                }
                capturedRuntime.coordinator.noteOCRDropped(tsMs: baseFrame.tsMs)
            }

            guard !Task.isCancelled,
                capturedRuntime.activeOCRJobID == jobID,
                self.captureRuntime === capturedRuntime
            else {
                dropAndScrub()
                return
            }

            // Fail closed on attempted keyframe OCR/redaction: if RedactedBitmap, stripped PNG
            // encoding, or Vision OCR failed/timed out, drop the keyframe rather than emitting
            // raw un-OCR'd pixels.
            guard let redactedPNG = outcome.png else {
                dropAndScrub()
                return
            }
            var readyFrame = baseFrame
            readyFrame.png = redactedPNG
            outcome.png = nil
            readyFrame.ocrText = outcome.ocrText

            let ready = OnboardCaptureRuntime.PendingReadyFrame(
                frame: readyFrame,
                isKeyframe: true,
                addToFilmstrip: addToFilmstrip,
                signature: signature,
                isClickRelated: isClickRelated,
                generation: generation
            )

            self.dispatchReadyFrame(ready)
        }
    }

    private func dispatchReadyFrame(_ ready: OnboardCaptureRuntime.PendingReadyFrame) {
        let runtime = captureRuntime
        if var dropped = runtime.delivery.enqueue(ready, click: ready.isClickRelated) {
            runtime.drop(&dropped)
        }
        deliverNextKeyframe()
        updateScreenBackpressure()
    }

    /// Keep a frame in its original FIFO slot through both a busy pipe and transient AX checks.
    /// No pixels are captured by the async closure. A gate transition, eviction or cancellation
    /// makes a stale privacy result unusable, independently of subsequent OCR jobs.
    private func deliverNextKeyframe() {
        let runtime = captureRuntime
        guard runtime.privacyCheck == nil, !isSendingFrame, let ready = runtime.delivery.first else { return }
        if monitor?.isGatePending == true { return }
        guard isKeyframeGateStillOpen(generation: ready.generation, frameTsMs: ready.frame.tsMs, frame: ready.frame) else {
            if var stale = runtime.delivery.dequeue() { runtime.drop(&stale) }
            deliverNextKeyframe()
            return
        }
        let snapshot = makePostOCRPrivacySnapshot(frame: ready.frame)
        let revision = runtime.delivery.revision
        runtime.privacyCheck = Task { [weak self] in
            let privacyOpen = await Self.recheckPostOCRPrivacy(snapshot)
            guard !Task.isCancelled, let self, self.captureRuntime === runtime else { return }
            runtime.privacyCheck = nil
            if runtime.delivery.revision == revision, self.monitor?.isGatePending != true,
                var checked = runtime.delivery.dequeue()
            {
                if privacyOpen && self.isKeyframeGateStillOpen(
                    generation: checked.generation, frameTsMs: checked.frame.tsMs, frame: checked.frame)
                {
                    self.emitFrameNow(checked)
                } else {
                    runtime.drop(&checked)
                    if !privacyOpen && !AXIsProcessTrusted() {
                        self.monitor?.recheckAccessibility()
                    }
                }
            }
            self.deliverNextKeyframe()
            self.updateScreenBackpressure()
        }
    }

    private func emitFrameNow(_ ready: OnboardCaptureRuntime.PendingReadyFrame) {
        let frame = ready.frame
        let generation = ready.generation
        let runtime = captureRuntime

        isSendingFrame = true
        guard let sendQueue, case .enqueued = sendQueue.yield(QueuedWire(message: .frame(frame), isFrame: true)) else {
            isSendingFrame = false
            runtime.coordinator.noteOCRDropped(tsMs: frame.tsMs)
            updateScreenBackpressure()
            return
        }
        if frame.ocrText != nil {
            runtime.coordinator.noteOCREmitted(
                tsMs: frame.tsMs,
                app: frame.app,
                bundle: frame.bundle,
                windowTitle: frame.windowTitle,
                signature: ready.signature,
                isClickRelated: ready.isClickRelated
            )
        }
        guard ready.isKeyframe, ready.addToFilmstrip else { return }
        if !frame.app.isEmpty { lastKeyframeApp = frame.app }
        let evidence = EvidenceFrame(tsMs: frame.tsMs, app: frame.app, windowTitle: frame.windowTitle)
        withAnimation(Motion.adaptive(Motion.unfold)) { brief.capture(evidence) }
        thumbnails = thumbnails.filter { brief.frame($0.key) != nil }
        let thumbnailPNG = frame.png
        Task {
            let picture = await Self.thumbnail(of: thumbnailPNG)
            if generation == sessionGeneration, brief.frame(evidence.id) != nil { thumbnails[evidence.id] = picture }
        }
    }

    private func isKeyframeGateStillOpen(generation: UInt64, frameTsMs: Int64, frame: OnboardWireMessage.Frame) -> Bool {
        guard generation == sessionGeneration,
            desktopCaptureActive,
            let monitor,
            monitor.isCaptureAllowed,
            frameTsMs > lastGateClosedAtMs,
            recorder != nil,
            screen?.isOpen != false
        else { return false }
        if WindowExclusion.isExcludedApp(bundleID: frame.bundle.isEmpty ? nil : frame.bundle, appName: frame.app) {
            return false
        }
        if !frame.windowTitle.isEmpty,
            WindowExclusion.checkWindowTitle(
                frame.windowTitle,
                bundleID: frame.bundle.isEmpty ? nil : frame.bundle,
                appName: frame.app
            ) != nil
        {
            return false
        }
        return true
    }

    private func makePostOCRPrivacySnapshot(frame: OnboardWireMessage.Frame) -> PostOCRPrivacySnapshot {
        let selfPID = getpid()
        let frontTarget: PrivacyTargetSnapshot? = if let front = NSWorkspace.shared.frontmostApplication,
            front.processIdentifier != selfPID
        {
            PrivacyTargetSnapshot(
                pid: front.processIdentifier,
                identity: AppIdentity(name: front.localizedName ?? "", bundleID: front.bundleIdentifier),
                checkNonMinimizedWindows: false
            )
        } else {
            nil
        }

        var seen: Set<pid_t> = []
        var sharedTargets: [PrivacyTargetSnapshot] = []
        if let targetPID = monitor?.sharedTargetPID, targetPID != selfPID,
            let app = NSRunningApplication(processIdentifier: targetPID),
            seen.insert(targetPID).inserted
        {
            sharedTargets.append(PrivacyTargetSnapshot(
                pid: targetPID,
                identity: AppIdentity(name: app.localizedName ?? "", bundleID: app.bundleIdentifier),
                checkNonMinimizedWindows: true
            ))
        }
        let bundles = sharedBundles.union(monitor?.sharedBrowsers ?? [])
        if !bundles.isEmpty {
            for app in NSWorkspace.shared.runningApplications {
                guard let bundleID = app.bundleIdentifier, bundles.contains(bundleID) else { continue }
                let pid = app.processIdentifier
                guard pid != selfPID, seen.insert(pid).inserted else { continue }
                sharedTargets.append(PrivacyTargetSnapshot(
                    pid: pid,
                    identity: AppIdentity(name: app.localizedName ?? "", bundleID: bundleID),
                    checkNonMinimizedWindows: true
                ))
            }
        }
        return PostOCRPrivacySnapshot(
            frameApp: frame.app,
            frameBundle: frame.bundle,
            frameWindowTitle: frame.windowTitle,
            frontTarget: frontTarget,
            sharedTargets: sharedTargets
        )
    }

    @concurrent
    private nonisolated static func recognizeKeyframeOCR(
        pngData: Data,
        bitmap liveBitmap: RedactedBitmap?
    ) async -> KeyframeOCROutcome {
        // Security Invariant #2: Vision OCR and stripped PNG encoding read the exact same
        // canonical RedactedBitmap pixels, which are zeroized in place via memset_s on exit.
        // When `liveBitmap` is provided, `pngData` was already stripped directly from that exact
        // `RedactedBitmap`, eliminating redundant PNG decode + re-encode on live keyframes.
        let canonical: RedactedBitmap
        let needsReencode: Bool
        if let liveBitmap {
            canonical = liveBitmap
            needsReencode = false
        } else if let decoded = makeRedactedBitmap(from: pngData) {
            canonical = decoded
            needsReencode = true
        } else {
            return KeyframeOCROutcome(png: nil, ocrText: nil)
        }
        defer { canonical.scrub() }

        // Fail closed if Vision OCR does not succeed so unscreened pixels are never emitted.
        let result = await VisionOCR.recognizeAsync(bitmap: canonical, timeout: keyframeOCRTimeout)
        guard result.status == .ok else {
            return KeyframeOCROutcome(png: nil, ocrText: nil)
        }
        let verifiedPNG: Data
        if needsReencode {
            guard let encodedPNG = StrippedPNGEncoder.png(canonical)?.data else {
                return KeyframeOCROutcome(png: nil, ocrText: nil)
            }
            verifiedPNG = encodedPNG
        } else {
            verifiedPNG = pngData
        }
        let ocrText = formatOCRText(result.lines, maxUTF8Bytes: maxKeyframeOCRUTF8Bytes)
        return KeyframeOCROutcome(png: verifiedPNG, ocrText: ocrText)
    }

    private nonisolated static func makeRedactedBitmap(from pngData: Data) -> RedactedBitmap? {
        guard !pngData.isEmpty, pngData.count <= StrippedPNGEncoder.maxPngBytes else { return nil }
        return autoreleasepool {
            let sourceOptions: [CFString: Any] = [
                kCGImageSourceShouldCache: false,
                kCGImageSourceTypeIdentifierHint: UTType.png.identifier as CFString,
            ]
            guard let source = CGImageSourceCreateWithData(pngData as CFData, sourceOptions as CFDictionary),
                CGImageSourceGetCount(source) >= 1,
                let sourceType = CGImageSourceGetType(source) as String?,
                sourceType == UTType.png.identifier,
                let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                let width = props[kCGImagePropertyPixelWidth] as? Int,
                let height = props[kCGImagePropertyPixelHeight] as? Int,
                width > 0, height > 0
            else { return nil }
            let (pixels, overflow) = Int64(width).multipliedReportingOverflow(by: Int64(height))
            guard !overflow, pixels <= VisionOCR.maxInputPixels else { return nil }

            let decodeOptions: [CFString: Any] = [
                kCGImageSourceShouldCache: false,
                kCGImageSourceShouldCacheImmediately: false,
            ]
            guard let cgImage = CGImageSourceCreateImageAtIndex(source, 0, decodeOptions as CFDictionary) else {
                return nil
            }
            return RedactedBitmap(cgImage)
        }
    }

    private nonisolated static func formatOCRText(_ lines: [OCRLine], maxUTF8Bytes: Int) -> String? {
        guard !lines.isEmpty, maxUTF8Bytes > 0 else { return nil }
        var out = ""
        var usedBytes = 0
        for line in lines {
            let text = String(decoding: line.t.utf8, as: UTF8.self).replacingOccurrences(of: "\0", with: "")
            guard !text.isEmpty else { continue }
            let lineBytes = text.utf8.count
            let sepBytes = usedBytes > 0 ? 1 : 0
            if usedBytes + sepBytes + lineBytes <= maxUTF8Bytes {
                if sepBytes == 1 { out.append("\n") }
                out.append(text)
                usedBytes += sepBytes + lineBytes
            } else if usedBytes == 0 {
                let truncated = truncateUTF8(text, maxBytes: maxUTF8Bytes)
                if !truncated.isEmpty {
                    out.append(truncated)
                    usedBytes = truncated.utf8.count
                }
                break
            } else {
                break
            }
        }
        return out.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : out
    }

    private nonisolated static func truncateUTF8(_ text: String, maxBytes: Int) -> String {
        guard maxBytes > 0 else { return "" }
        if text.utf8.count <= maxBytes { return text }
        var used = 0
        var end = text.startIndex
        for idx in text.indices {
            let charBytes = text[idx].utf8.count
            if used + charBytes > maxBytes { break }
            used += charBytes
            end = text.index(after: idx)
        }
        return String(text[..<end])
    }

    nonisolated static func scrubLocalData(_ data: inout Data) {
        data.withUnsafeMutableBytes { raw in
            guard let base = raw.baseAddress, raw.count > 0 else { return }
            _ = Darwin.memset_s(base, raw.count, 0, raw.count)
        }
        data = Data()
    }

    private nonisolated static func recheckPostOCRPrivacy(_ snapshot: PostOCRPrivacySnapshot) async -> Bool {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: evaluatePostOCRPrivacy(snapshot))
            }
        }
    }

    private nonisolated static func evaluatePostOCRPrivacy(_ snapshot: PostOCRPrivacySnapshot) -> Bool {
        if WindowExclusion.isExcludedApp(
            bundleID: snapshot.frameBundle.isEmpty ? nil : snapshot.frameBundle,
            appName: snapshot.frameApp
        ) {
            return false
        }
        if !snapshot.frameWindowTitle.isEmpty,
            WindowExclusion.checkWindowTitle(
                snapshot.frameWindowTitle,
                bundleID: snapshot.frameBundle.isEmpty ? nil : snapshot.frameBundle,
                appName: snapshot.frameApp
            ) != nil
        {
            return false
        }
        guard AXIsProcessTrusted() else { return false }

        if let front = snapshot.frontTarget,
            !snapshot.sharedTargets.contains(where: { $0.pid == front.pid })
        {
            guard isApplicationPrivacyOpen(front) else { return false }
        }
        for target in snapshot.sharedTargets {
            guard isApplicationPrivacyOpen(target) else { return false }
        }
        return true
    }

    private nonisolated static func isApplicationPrivacyOpen(_ target: PrivacyTargetSnapshot) -> Bool {
        if WindowExclusion.isExcludedApp(bundleID: target.identity.bundleID, appName: target.identity.name) {
            return false
        }
        let application = AXUIElementCreateApplication(target.pid)
        AXUIElementSetMessagingTimeout(application, 0.5)
        var focused = axElement(axAttribute(application, kAXFocusedUIElementAttribute))
        if focused == nil {
            AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, true as CFTypeRef)
            focused = axElement(axAttribute(application, kAXFocusedUIElementAttribute))
        }
        if let focused, isSecureAXElement(focused) {
            return false
        }
        let window = axElement(axAttribute(application, kAXFocusedWindowAttribute))
            ?? axElement(axAttribute(application, kAXMainWindowAttribute))
        var windowTitle: String?
        if let window {
            if let focusedInWindow = axElement(axAttribute(window, kAXFocusedUIElementAttribute)),
                isSecureAXElement(focusedInWindow)
            {
                return false
            }
            windowTitle = axAttribute(window, kAXTitleAttribute) as? String
            if let children = axAttribute(window, kAXChildrenAttribute) as? [AnyObject] {
                for child in children.prefix(64).compactMap(axElement) {
                    if axAttribute(child, kAXRoleAttribute) as? String == "AXSheet" {
                        if let focusedInSheet = axElement(axAttribute(child, kAXFocusedUIElementAttribute)),
                            isSecureAXElement(focusedInSheet)
                        {
                            return false
                        }
                        if let sheetTitle = axAttribute(child, kAXTitleAttribute) as? String,
                            WindowExclusion.checkWindowTitle(
                                sheetTitle,
                                bundleID: target.identity.bundleID,
                                appName: target.identity.name
                            ) != nil
                        {
                            return false
                        }
                    }
                }
            }
        }
        guard ShareGate(app: target.identity, windowTitle: windowTitle, secureFieldFocused: false).isOpen else {
            return false
        }
        if target.checkNonMinimizedWindows {
            let isBrowser = WindowExclusion.isBrowser(bundleID: target.identity.bundleID, appName: target.identity.name)
            guard let rawWindows = axAttribute(application, kAXWindowsAttribute) as? [AnyObject] else {
                return false
            }
            for win in rawWindows.compactMap(axElement) {
                if axAttribute(win, kAXMinimizedAttribute) as? Bool == true { continue }
                let title = (axAttribute(win, kAXTitleAttribute) as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                if isBrowser {
                    if title.isEmpty || WindowExclusion.checkWindowTitle(
                        title,
                        bundleID: target.identity.bundleID,
                        appName: target.identity.name
                    ) != nil {
                        return false
                    }
                } else if !title.isEmpty, WindowExclusion.checkWindowTitle(
                    title,
                    bundleID: target.identity.bundleID,
                    appName: target.identity.name
                ) != nil {
                    return false
                }
            }
        }
        return true
    }

    private nonisolated static func axAttribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
        var value: AnyObject?
        return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
    }

    private nonisolated static func axElement(_ object: AnyObject?) -> AXUIElement? {
        guard let object, CFGetTypeID(object) == AXUIElementGetTypeID() else { return nil }
        return unsafeDowncast(object, to: AXUIElement.self)
    }

    private nonisolated static func isSecureAXElement(_ element: AXUIElement) -> Bool {
        let subrole = axAttribute(element, kAXSubroleAttribute) as? String
        let role = axAttribute(element, kAXRoleAttribute) as? String
        return subrole == kAXSecureTextFieldSubrole || role == "AXSecureTextField"
    }

    @concurrent
    private nonisolated static func thumbnail(of png: Data) async -> NSImage? {
        SecureImageLoader.decodeThumbnail(from: png, maxPixelSize: 360)
    }

    private func heard(_ word: OnboardSpeechCapture.Word) {
        let anchorMs = speech?.firstAudioWallMs ?? listeningSinceMs
        guard !captureRuntime.finishing, desktopCaptureActive, monitor?.isCaptureAllowed == true,
            anchorMs + word.startMs > lastGateClosedAtMs else { return }
        send(.transcriptWord(
            startMs: anchorMs + word.startMs, endMs: anchorMs + word.endMs, word: word.text, confidence: word.confidence,
            pass: word.pass))
    }

    private func heard(settled words: [OnboardSpeechCapture.Word]) {
        let anchorMs = speech?.firstAudioWallMs ?? listeningSinceMs
        guard !captureRuntime.finishing, desktopCaptureActive, monitor?.isCaptureAllowed == true else { return }
        captureRuntime.speechDraft.receive(
            words, listeningSince: anchorMs, closedThrough: lastGateClosedAtMs,
            section: orbPrompt?.section ?? .notes, evidence: brief.evidence.last?.id)
        releaseSpeech()
    }

    /// Keep the original question and evidence while the privacy lookback runs.
    private func releaseSpeech(finishing: Bool = false) {
        let runtime = captureRuntime
        guard desktopSession?.interrupted != true, monitor?.isCaptureAllowed == true,
            runtime.speechDraft.nextReleaseMs != nil else { return }
        let now = Self.nowMs()
        for guess in runtime.speechDraft.release(at: now, gateOpen: true, finishing: finishing) {
            write { $0.add(guess.text, to: guess.section, state: .inferred, evidence: $0.frame(guess.evidence)?.id) }
            if !finishing, let frame = guess.evidence {
                offerPointingQuestion(guess.text, frame: frame, now: now)
            }
        }
        guard !finishing, runtime.releaseSpeechTask == nil, let next = runtime.speechDraft.nextReleaseMs else { return }
        runtime.releaseSpeechTask = Task { [weak self, weak runtime] in
            try? await Task.sleep(for: .milliseconds(max(1, next - now)))
            guard !Task.isCancelled, let self, let runtime, self.captureRuntime === runtime else { return }
            runtime.releaseSpeechTask = nil
            self.releaseSpeech()
        }
    }

    func send(_ message: OnboardWireMessage) {
        guard recorder != nil else { return }
        sendQueue?.yield(QueuedWire(message: message, isFrame: false))
    }

    /// The recorder stopped taking lines: capture ends, and fatfish's own reason is shown.
    private func recorderLeft(for brokenRecorder: any OnboardRecorder, generation: UInt64) async {
        guard isActive(generation), recorder != nil else { return }
        self.recorder = nil
        sendQueue?.finish()
        sendQueue = nil
        // Invoked from inside sendDrainTask right before `break`: clear without self-cancelling
        // so `brokenRecorder.finish()` does not execute inside a cancelled task context.
        sendDrainTask = nil
        stopCapturing()
        do {
            _ = try await brokenRecorder.finish()
            guard isActive(generation) else { return }
            notice = .failed("fatfish stopped recording")
        } catch {
            guard isActive(generation) else { return }
            notice = .failed("The recording stopped. Check the draft before sharing it.")
        }
    }

    /// Put incoming questions before the default prompts and watch for an external stop or confirmation.
    func poll(generation: UInt64, checkingClosure: Bool = false) async {
        guard !Task.isCancelled, isActive(generation), checkingClosure || !isBusy,
            let slug = await starting?.value,
            !Task.isCancelled, isActive(generation)
        else { return }
        do throws(FatfishError) {
            let priorSession = terminalSession
            let revision = answerRevision
            let poll = try await client.poll(slug: slug, after: cursor)
            guard !Task.isCancelled, isActive(generation), checkingClosure || !isBusy else { return }
            if poll.status == "committed" {
                stopCapturing()
                markFinishedFromTerminal()
                return
            }
            guard !checkingClosure else { return }
            cursor = poll.cursor
            // Never revive an old proposal after a correction or redaction.
            if answerRevision == revision, answerQueue.isEmpty, !isBusy {
                let previous = proposal
                if poll.status == "ready_for_confirm", let text = poll.proposal, TaskBrief.validateV1(text) == nil {
                    proposal = text
                } else if poll.status == "stopped" {
                    proposal = nil
                }
                if proposal != previous, case .terminalNeeded = notice { notice = nil }
            }
            let questions = OnboardPrompt.unanswered(in: poll.turns)
            if !questions.isEmpty {
                let index = prompts.prefix { $0.id.hasPrefix("turn-") }.count
                prompts.insert(contentsOf: questions, at: index)
            }
            let terminalStopped = priorSession != nil && priorSession == terminalSession && priorSession != poll.terminalSession
            if poll.shouldEndCapture(hasRecorder: recorder != nil) || terminalStopped, flow.capture != .stopped, !isBusy {
                // Finishing cancels the polling task. Drain the pipe in a separate task.
                Task { [weak self] in
                    guard let self, self.isActive(generation) else { return }
                    await self.stopAndReview()
                }
            }
        } catch .busy {
            return
        } catch .notFound {
            guard !Task.isCancelled, isActive(generation), checkingClosure || !isBusy else { return }
            await finishRecording()
            guard isActive(generation) else { return }
            keepLocalCopy()
        } catch {
            guard !Task.isCancelled, isActive(generation) else { return }
            if notice == nil {
                notice = OnboardNotice(error: error, command: "fatfish onboard start")
            }
        }
    }

    private static func nowMs() -> Int64 { Int64(Date.now.timeIntervalSince1970 * 1000) }

    /// The app whose window is in front, fatfish's own aside. Who owns a window is not private:
    /// this needs no permission, and reads no title.
    static func frontApp() -> NSRunningApplication? {
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[CFString: Any]] ?? []
        var fallback: NSRunningApplication?
        for window in windows where window[kCGWindowLayer] as? Int == 0 {
            guard let pid = window[kCGWindowOwnerPID] as? pid_t, pid != getpid() else { continue }
            if let alpha = window[kCGWindowAlpha] as? Double, alpha <= 0 { continue }
            if let boundsDict = window[kCGWindowBounds] as? NSDictionary,
                let bounds = CGRect(dictionaryRepresentation: boundsDict),
                bounds.width < OnboardWindowSelection.minimumSubstantialEdge
                    || bounds.height < OnboardWindowSelection.minimumSubstantialEdge
            {
                continue
            }
            guard let app = NSRunningApplication(processIdentifier: pid) else { continue }
            if app.activationPolicy == .regular {
                return app
            }
            if fallback == nil {
                fallback = app
            }
        }
        return fallback
    }
}
