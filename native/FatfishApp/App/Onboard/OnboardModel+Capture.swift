import AppKit
import FatfishAppKit
import FatfishCore
import FatfishOnboard
import SwiftUI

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
        sendQueue?.yield(QueuedWire(message: .frame(frame), isFrame: true))
        guard isKeyframe else { return }
        lastKeyframeApp = frame.app
        let evidence = EvidenceFrame(tsMs: frame.tsMs, app: frame.app, windowTitle: frame.windowTitle)
        withAnimation(Motion.adaptive(Motion.unfold)) { brief.capture(evidence) }
        thumbnails = thumbnails.filter { brief.frame($0.key) != nil }
        Task {
            let picture = await Self.thumbnail(of: captured.png)
            if generation == sessionGeneration, brief.frame(evidence.id) != nil { thumbnails[evidence.id] = picture }
        }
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
