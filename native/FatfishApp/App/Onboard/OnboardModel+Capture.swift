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

private final class OnboardKeyframeOCRState {
    var lastOCRAt: ContinuousClock.Instant?
    var task: Task<Void, Never>?
    var activeTaskID: UInt64 = 0
}

/// Screen, pointer/focus monitor, speech capture, and ordered FIFO recorder pipe wiring for `OnboardModel`.
extension OnboardModel {
    // MARK: Sharing

    /// Return, or a click on "Share <App>?": the one window in front, and only that window.
    func shareFrontWindow() async {
        guard let target = shareTarget else { return }
        await startShare { slug, generation in
            guard let pid = sharePID else { return }
            let capture = makeScreenCapture(generation: generation)
            let result = await capture.shareFrontWindow(of: target, pid: pid)
            guard isActive(generation, waitingOnly: true) else {
                capture.stop()
                return
            }
            switch result {
            case .success:
                guard openRecorderAndPoll(slug: slug, generation: generation) else {
                    capture.stop()
                    return
                }
                screen = capture
                began(sharing: target.name, apps: capture.sharedBundleIDs, targetPID: pid, whole: false)
            case .failure(.screenRecordingMissing):
                // Clicks and focus are still worth having: carry on without pixels (AX pre-check already passed).
                guard openRecorderAndPoll(slug: slug, generation: generation) else { return }
                notice = .screenRecordingMissing
                began(sharing: target.name, apps: Set([target.bundleID].compactMap { $0 }), targetPID: pid, whole: false)
            case .failure(.notShareable(let app)):
                notice = .notShareable(app: app)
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
            guard isActive(generation, waitingOnly: true) else {
                capture.stop()
                return
            }
            switch result {
            case .success:
                guard openRecorderAndPoll(slug: slug, generation: generation) else {
                    capture.stop()
                    return
                }
                screen = capture
                began(sharing: "The apps you chose", apps: capture.sharedBundleIDs, targetPID: nil, whole: true)
            case .failure(.cancelled):
                break
            case .failure(.notShareable(let app)):
                notice = .notShareable(app: app)
            case .failure:
                notice = .failed("Those apps couldn't be shared")
            }
        }
    }

    private func startShare(_ body: (String, UInt64) async -> Void) async {
        guard isActive(sessionGeneration, waitingOnly: true), !isStartingShare, canWatchFocus() else { return }
        isStartingShare = true
        defer { isStartingShare = false }
        let generation = sessionGeneration

        guard let slug = await readyToRecord(generation: generation), isActive(generation, waitingOnly: true) else { return }
        guard !isSynthetic else {
            if openRecorderAndPoll(slug: slug, generation: generation) { await playWalkthrough() }
            return
        }
        await body(slug, generation)
    }

    func togglePause() {
        guard let message = flow.togglePause() else { return }
        send(message)
        let paused = flow.capture == .paused
        if paused {
            lastGateClosedAtMs = max(lastGateClosedAtMs, Self.nowMs())
            cancelPendingKeyframeOCR()
        }
        syncGate()
        if paused { notice = .paused } else if notice == .paused { notice = nil }
    }

    /// Asks macOS for the microphone the first time, and only from here: the person's own click.
    func toggleMic() async {
        if isMicOn {
            speech?.stop()
            speech = nil
            isMicOn = false
            flow.isListening = false
            return
        }
        guard !isBusy, !isStartingMic, isOpen, !isEnded, flow.capture != .stopped else { return }
        isStartingMic = true
        defer { isStartingMic = false }
        let generation = sessionGeneration
        let wasPaused = flow.capture == .paused

        if !isSynthetic {
            // Ensure focus/password-field monitoring is active even for mic-only sessions (fail closed).
            if monitor == nil {
                let interactionMonitor = OnboardInteractionMonitor { [weak self] in self?.signal($0) }
                self.monitor = interactionMonitor
                interactionMonitor.start()
            }
            let speech = speech ?? OnboardSpeechCapture(
                onWord: { [weak self] in self?.heard($0) },
                onSentence: { [weak self] in self?.heard(sentence: $0) },
                onEnd: { [weak self] in self?.speechEnded() })
            self.speech = speech
            listeningSinceMs = Self.nowMs()
            let blockedAtStart = wasPaused || !(monitor?.isCaptureAllowed ?? false)
            let availability = await speech.start(startPaused: blockedAtStart)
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
            // A missing recorder is said in a notice. The words still reach the brief.
            if recorder == nil, let slug = await readyToRecord(generation: generation), canContinueMic(generation, speech: speech) {
                _ = openRecorderAndPoll(slug: slug, generation: generation)
            }
            guard canContinueMic(generation, speech: speech) else {
                speech.stop()
                if self.speech === speech { self.speech = nil }
                return
            }
        }
        // If capture was paused when the user clicked Mic, resume honestly so DreamyEdgeHue and UI
        // match the live microphone. If they clicked Pause while awaiting the permission prompt, keep paused.
        if wasPaused, flow.capture == .paused {
            togglePause()
        }
        isMicOn = true
        flow.isListening = true
        // A live microphone always shows as capture: the orb and the edge come on with it.
        flow.begin()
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
            notice = .textOnly
        }
    }

    private func makeScreenCapture(generation: UInt64) -> OnboardScreenCapture {
        OnboardScreenCapture(
            onFrame: { [weak self] frame in Task { @MainActor in self?.captured(frame, generation: generation) } },
            onEnd: { [weak self] in Task { @MainActor in self?.sharingEnded(generation: generation) } })
    }

    /// Sharing anything on screen needs Accessibility: without it a password field cannot be seen coming.
    private func canWatchFocus() -> Bool {
        guard isSynthetic || PermissionProbe.read().accessibility else {
            notice = .accessibilityMissing
            return false
        }
        return true
    }

    /// Checks that an onboard session exists and a person has an active, unpaused capture session
    /// without spawning `fatfish onboard record` yet.
    private func readyToRecord(generation: UInt64) async -> String? {
        guard let slug = await session(generation: generation) else { return nil }
        do {
            let status = try await client.sessionStatus()
            guard isActive(generation) else { return nil }
            guard status.active && !status.paused else {
                notice = .terminalNeeded(command: "fatfish session start")
                return nil
            }
            return slug
        } catch {
            guard isActive(generation) else { return nil }
            notice = OnboardNotice(error: error, command: "fatfish session start")
            return nil
        }
    }

    /// Opens the recorder's pipe and starts the ordered FIFO send queue + poll loop.
    @discardableResult
    private func openRecorderAndPoll(slug: String, generation: UInt64) -> Bool {
        if recorder != nil { return true }
        do {
            let newRecorder = try openRecorder(slug)
            recorder = newRecorder
            let (stream, continuation) = AsyncStream<QueuedWire>.makeStream()
            sendQueue = continuation
            sendDrainTask = Task { [weak self] in
                for await item in stream {
                    let result = await newRecorder.send(item.message)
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
            notice = OnboardNotice(error: error, command: "fatfish session start")
            return false
        }
    }

    func ensurePollTask(generation: UInt64) {
        guard pollTask == nil else { return }
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(5))
                await self?.poll(generation: generation)
            }
        }
    }

    private func frameSendCompleted(generation: UInt64) {
        guard generation == sessionGeneration else { return }
        isSendingFrame = false
        screen?.isAcceptingFrames = true
    }

    /// `whole`: the apps are shared with every window they have, not one window.
    private func began(sharing what: String, apps: Set<String>, targetPID: pid_t?, whole: Bool) {
        sharing = what
        sharedBundles = apps
        sharesWhole = whole
        flow.begin()
        monitor?.stop()
        let monitor = OnboardInteractionMonitor { [weak self] in self?.signal($0) }
        monitor.sharedBundleIDs = apps
        monitor.sharedTargetPID = targetPID
        if whole { monitor.sharedBrowsers = apps.filter { WindowExclusion.isBrowserBundle($0) } }
        self.monitor = monitor
        // Hold screen closed until monitor finishes its first AX evaluation.
        syncGate()
        monitor.start()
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
        cancelPendingKeyframeOCR(clearRateLimit: true)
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

    func finishRecording() async {
        stopCapturing()
        // Drain every queued control/taint/pin message in strict FIFO order before writing `stop`.
        sendQueue?.finish()
        sendQueue = nil
        let drain = sendDrainTask
        sendDrainTask = nil
        await drain?.value
        guard let recorder else { return }
        self.recorder = nil
        _ = try? await recorder.finish()
    }

    /// The person ended sharing from the menu bar: capture is held until they resume.
    private func sharingEnded(generation: UInt64) {
        guard generation == sessionGeneration, screen != nil else { return }
        screen?.stop()
        screen = nil
        if flow.isCaptureActive { togglePause() }
    }

    // MARK: What capture sees

    private func signal(_ signal: OnboardInteractionMonitor.Signal) {
        if case .gatePending = signal {
            lastGateClosedAtMs = max(lastGateClosedAtMs, Self.nowMs())
            pending = nil
            cancelPendingKeyframeOCR()
            syncGate()
            return
        }
        if case .gate(let gate) = signal {
            syncGate()
            if case .blocked(let reason, _) = gate {
                // What was captured just before the password field, or the app, is thrown away
                // both in the recorder's holdback buffer AND in this app's in-memory filmstrip/thumbnails.
                let now = Self.nowMs()
                lastGateClosedAtMs = max(lastGateClosedAtMs, now)
                pending = nil
                cancelPendingKeyframeOCR()
                send(.taint(tsMs: now, windowMs: OnboardWireMessage.taintWindowMs, reason: reason))
                purgeTaintedEvidence(since: now - OnboardWireMessage.taintWindowMs)
                gateNotice = gate.notice
                notice = gateNotice
            } else if notice == gateNotice {
                notice = nil
            }
            return
        }
        // What happens in an app that was not shared is not recorded at all.
        guard flow.isCaptureActive, monitor?.isCaptureAllowed == true, let front = sharedFront else { return }
        var event = OnboardWireMessage.Event(tsMs: Self.nowMs(), kind: "focus")
        event.app = front.app.name
        event.bundle = front.app.bundleID ?? ""
        event.windowTitle = front.windowTitle ?? ""
        switch signal {
        case .click(let at, let right):
            event.kind = "click"
            if right { event.detail = ["button": "right"] }
            place(&event, at)
            pending = ("click", at)
        case .dwell(let at):
            event.kind = "dwell"
            place(&event, at)
            pending = ("dwell", at)
        case .focus, .gate, .gatePending: break
        }
        send(.event(event))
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

    private func place(_ event: inout OnboardWireMessage.Event, _ point: CGPoint) {
        guard let at = screen?.framePoint(forScreenPoint: point) else { return }
        event.x = at.x
        event.y = at.y
    }

    /// Frames and speech are dropped/paused at the source while capture is paused or the gate is
    /// shut/pending. Fails closed whenever no interaction monitor is active.
    private func syncGate() {
        let allowed = flow.isCaptureActive && (monitor?.isCaptureAllowed ?? false)
        screen?.isOpen = allowed
        speech?.setPaused(!allowed)
    }

    private static let keyframeOCRStates = NSMapTable<OnboardModel, OnboardKeyframeOCRState>.weakToStrongObjects()
    private static let keyframeOCRMinInterval: Duration = .milliseconds(1_500)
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

    private func keyframeOCRState() -> OnboardKeyframeOCRState {
        if let existing = Self.keyframeOCRStates.object(forKey: self) {
            return existing
        }
        let created = OnboardKeyframeOCRState()
        Self.keyframeOCRStates.setObject(created, forKey: self)
        return created
    }

    private func cancelPendingKeyframeOCR(clearRateLimit: Bool = false) {
        guard let state = Self.keyframeOCRStates.object(forKey: self) else { return }
        let hadPendingTask = state.task != nil
        state.activeTaskID &+= 1
        state.task?.cancel()
        state.task = nil
        if hadPendingTask {
            isSendingFrame = false
            screen?.isAcceptingFrames = true
        }
        if clearRateLimit {
            state.lastOCRAt = nil
            Self.keyframeOCRStates.removeObject(forKey: self)
        }
    }

    private func captured(_ captured: OnboardScreenCapture.Frame, generation: UInt64) {
        // One frame on its way at a time: a slow recorder costs frames, not memory.
        // Drop any frame stamped at or before the most recent gate closure/pending window.
        guard generation == sessionGeneration, flow.isCaptureActive, let monitor, monitor.isCaptureAllowed,
            captured.tsMs > lastGateClosedAtMs, recorder != nil, !isSendingFrame
        else { return }
        var frame = OnboardWireMessage.Frame(tsMs: captured.tsMs, png: captured.png)
        // A shared window is still in the frame while another app is in front: that app is not named.
        let front = sharedFront
        frame.app = front?.app.name ?? (sharesWhole ? "" : sharing ?? "")
        frame.bundle = front?.app.bundleID ?? ""
        frame.windowTitle = front?.windowTitle ?? ""
        frame.dirtyRect = captured.dirtyRect
        if let pending {
            frame.trigger = pending.trigger
            if let at = screen?.framePoint(forScreenPoint: pending.at) {
                frame.cursorX = at.x
                frame.cursorY = at.y
            }
            self.pending = nil
        }
        // A click, a rest, or a new app is a keyframe: it is kept, and it joins the filmstrip.
        let isKeyframe = frame.trigger != "visual" || (front != nil && frame.app != lastKeyframeApp)
        frame.forceKeep = isKeyframe
        isSendingFrame = true
        screen?.isAcceptingFrames = false

        // On-device Vision OCR runs ONLY on keyframes (`forceKeep == true`), rate-limited to at
        // most 1 run per 1.5 s so rapid clicks never backlog capture.
        guard isKeyframe else {
            emitCapturedFrame(frame, isKeyframe: false, generation: generation)
            return
        }
        let state = keyframeOCRState()
        let now = ContinuousClock.now
        let withinRateLimit = state.lastOCRAt.map { now - $0 < Self.keyframeOCRMinInterval } ?? false
        if withinRateLimit {
            emitCapturedFrame(frame, isKeyframe: true, generation: generation)
            return
        }

        state.lastOCRAt = now
        state.activeTaskID &+= 1
        let taskID = state.activeTaskID
        let capturedPNG = captured.png
        let baseFrame = frame
        state.task?.cancel()
        let capturedState = state
        state.task = Task { [weak self] in
            var outcome = await Self.recognizeKeyframeOCR(pngData: capturedPNG)
            guard let self else {
                if var png = outcome.png {
                    outcome.png = nil
                    Self.scrubLocalData(&png)
                }
                return
            }
            defer {
                if capturedState.activeTaskID == taskID {
                    capturedState.task = nil
                }
            }

            @MainActor func dropAndRelease() {
                if var png = outcome.png {
                    outcome.png = nil
                    Self.scrubLocalData(&png)
                }
                if capturedState.activeTaskID == taskID, self.keyframeOCRState() === capturedState {
                    self.frameSendCompleted(generation: generation)
                }
            }

            guard !Task.isCancelled,
                capturedState.activeTaskID == taskID,
                self.keyframeOCRState() === capturedState,
                self.isKeyframeGateStillOpen(generation: generation, frameTsMs: baseFrame.tsMs, frame: baseFrame)
            else {
                dropAndRelease()
                return
            }

            // Re-check the privacy gate (excluded app / private window / secure field) AFTER OCR
            // completes, matching WindowCaptureBridge's double-check pattern. If tripped, drop the
            // entire frame so neither pixels nor OCR leave the app.
            let privacySnapshot = self.makePostOCRPrivacySnapshot(frame: baseFrame)
            let privacyOpen = await Self.recheckPostOCRPrivacy(privacySnapshot)

            guard privacyOpen,
                !Task.isCancelled,
                capturedState.activeTaskID == taskID,
                self.keyframeOCRState() === capturedState,
                self.isKeyframeGateStillOpen(generation: generation, frameTsMs: baseFrame.tsMs, frame: baseFrame)
            else {
                dropAndRelease()
                return
            }

            // Fail closed on attempted keyframe OCR/redaction: if RedactedBitmap, stripped PNG
            // encoding, or Vision OCR failed/timed out, drop the keyframe rather than emitting
            // raw un-OCR'd pixels.
            guard let redactedPNG = outcome.png else {
                dropAndRelease()
                return
            }
            var readyFrame = baseFrame
            readyFrame.png = redactedPNG
            outcome.png = nil
            readyFrame.ocrText = outcome.ocrText
            self.emitCapturedFrame(readyFrame, isKeyframe: true, generation: generation)
        }
    }

    private func isKeyframeGateStillOpen(generation: UInt64, frameTsMs: Int64, frame: OnboardWireMessage.Frame) -> Bool {
        guard generation == sessionGeneration,
            flow.isCaptureActive,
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

    private func emitCapturedFrame(_ frame: OnboardWireMessage.Frame, isKeyframe: Bool, generation: UInt64) {
        sendQueue?.yield(QueuedWire(message: .frame(frame), isFrame: true))
        guard isKeyframe else { return }
        lastKeyframeApp = frame.app
        let evidence = EvidenceFrame(tsMs: frame.tsMs, app: frame.app, windowTitle: frame.windowTitle)
        withAnimation(Motion.adaptive(Motion.unfold)) { brief.capture(evidence) }
        thumbnails = thumbnails.filter { brief.frame($0.key) != nil }
        let thumbnailPNG = frame.png
        Task {
            let picture = await Self.thumbnail(of: thumbnailPNG)
            if generation == sessionGeneration, brief.frame(evidence.id) != nil { thumbnails[evidence.id] = picture }
        }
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
    private nonisolated static func recognizeKeyframeOCR(pngData: Data) async -> KeyframeOCROutcome {
        guard let bitmap = makeRedactedBitmap(from: pngData) else {
            return KeyframeOCROutcome(png: nil, ocrText: nil)
        }
        defer { bitmap.scrub() }

        // Security Invariant #2: Vision OCR and stripped PNG encoding read the exact same
        // canonical RedactedBitmap pixels, which are zeroized in place via memset_s on exit.
        // Fail closed if Vision OCR does not succeed so unscreened pixels are never emitted.
        let result = await VisionOCR.recognizeAsync(bitmap: bitmap, timeout: VisionOCR.defaultTimeout)
        guard result.status == .ok else {
            return KeyframeOCROutcome(png: nil, ocrText: nil)
        }
        guard let encodedPNG = StrippedPNGEncoder.png(bitmap)?.data else {
            // Never pair OCR text with non-canonical bytes if stripped PNG encoding fails.
            return KeyframeOCROutcome(png: nil, ocrText: nil)
        }
        let ocrText = formatOCRText(result.lines, maxUTF8Bytes: maxKeyframeOCRUTF8Bytes)
        return KeyframeOCROutcome(png: encodedPNG, ocrText: ocrText)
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

    private nonisolated static func scrubLocalData(_ data: inout Data) {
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
        AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, true as CFTypeRef)
        if let focused = axElement(axAttribute(application, kAXFocusedUIElementAttribute)),
            isSecureAXElement(focused)
        {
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
                for child in children.compactMap(axElement) {
                    if axAttribute(child, kAXRoleAttribute) as? String == "AXSheet",
                        let sheetTitle = axAttribute(child, kAXTitleAttribute) as? String,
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
        guard flow.isCaptureActive, monitor?.isCaptureAllowed ?? false else { return }
        send(.transcriptWord(
            startMs: listeningSinceMs + word.startMs, endMs: listeningSinceMs + word.endMs, word: word.text, confidence: word.confidence,
            pass: word.pass))
    }

    /// What was heard is a guess until the person confirms it.
    private func heard(sentence: String) {
        guard flow.isCaptureActive, monitor?.isCaptureAllowed ?? false else { return }
        write { $0.add(sentence, to: prompt?.section ?? .goal, state: .inferred, evidence: $0.evidence.last?.id) }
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
            notice = OnboardNotice(error: error, command: "fatfish session start")
        }
    }

    /// An agent's question, if one is waiting, joins the prompts. Also detects external terminal
    /// confirmation/discard and surfaces unexpected poll errors instead of swallowing them.
    private func poll(generation: UInt64) async {
        guard !Task.isCancelled, isActive(generation),
            let slug = await starting?.value,
            !Task.isCancelled, isActive(generation)
        else { return }
        do throws(FatfishError) {
            let poll = try await client.poll(slug: slug, after: cursor)
            guard !Task.isCancelled, isActive(generation) else { return }
            cursor = poll.cursor
            for turn in poll.turns where turn.role == "agent" {
                prompts.append(OnboardPrompt(id: "turn-\(turn.seq)", section: .openQuestions, text: turn.text))
            }
        } catch .busy {
            return
        } catch .notFound where awaitingTerminalConfirm {
            guard !Task.isCancelled, isActive(generation) else { return }
            await finishRecording()
            guard isActive(generation) else { return }
            markFinishedFromTerminal()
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
        for window in windows where window[kCGWindowLayer] as? Int == 0 {
            if let pid = window[kCGWindowOwnerPID] as? pid_t, pid != getpid() { return NSRunningApplication(processIdentifier: pid) }
        }
        return nil
    }
}
