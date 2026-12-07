import AppKit
import FatfishAppKit
import FatfishCore
import FatfishOnboard
import SwiftUI

/// How far the desktop orb has opened: on its own, with the note capsule, or with the notes sheet too.
enum OrbSurface {
    case orb, capsule, sheet
}

/// One `/onboard`: the brief being drafted, what is being captured for it, and everything a
/// person can ask of it from the window or from the orb.
///
/// Nothing is captured until the person shares a window, picks apps or turns the microphone on.
/// With made-up data there is no fatfish, no screen, no pointer and no microphone behind it.
@Observable
final class OnboardModel {
    let isSynthetic: Bool
    private(set) var isOpen = false
    private(set) var flow = OnboardFlow()
    private(set) var brief = TaskBrief(title: "")
    private(set) var prompts: [OnboardPrompt] = []
    private(set) var notice: OnboardNotice?
    /// What the person was just doing: the newest moments.
    private(set) var recentWork: [Moment] = []
    /// The window in front when `/onboard` opened, if it may be shared.
    private(set) var shareTarget: AppIdentity?
    /// What is shared, once something is.
    private(set) var sharing: String?
    /// Small pictures of the brief's keyframes. With made-up data there are none: the app draws them.
    private(set) var thumbnails: [EvidenceFrame.ID: NSImage] = [:]
    private(set) var isMicOn = false
    /// Committing or discarding.
    private(set) var isBusy = false
    /// The draft is gone and only a notice is left to read.
    private(set) var isEnded = false
    var surface = OrbSurface.capsule

    private struct QueuedWire: Sendable {
        let message: OnboardWireMessage
        let isFrame: Bool
    }

    @ObservationIgnored private let client: OnboardClient
    @ObservationIgnored private let openRecorder: (String) throws(FatfishError) -> any OnboardRecorder
    @ObservationIgnored private var sessionGeneration: UInt64 = 0
    @ObservationIgnored private var starting: Task<String?, Never>?
    @ObservationIgnored private var initialGuess: OnboardStart.Guess?
    @ObservationIgnored private var recorder: (any OnboardRecorder)?
    @ObservationIgnored private var sendQueue: AsyncStream<QueuedWire>.Continuation?
    @ObservationIgnored private var sendDrainTask: Task<Void, Never>?
    @ObservationIgnored private var screen: OnboardScreenCapture?
    @ObservationIgnored private var activePickerCapture: OnboardScreenCapture?
    @ObservationIgnored private var monitor: OnboardInteractionMonitor?
    @ObservationIgnored private var speech: OnboardSpeechCapture?
    @ObservationIgnored private var sharePID: pid_t?
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private var writingTask: Task<Void, Never>?
    @ObservationIgnored private var cursor: Int64 = 0
    /// What the next frame is a picture of: the click or the rest that came just before it.
    @ObservationIgnored private var pending: (trigger: String, at: CGPoint)?
    @ObservationIgnored private var isSendingFrame = false
    @ObservationIgnored private var isStartingShare = false
    @ObservationIgnored private var isStartingMic = false
    @ObservationIgnored private var lastKeyframeApp: String?
    @ObservationIgnored private var listeningSinceMs: Int64 = 0
    @ObservationIgnored private var quitConfirmed = false
    /// What the shut gate said, so it can be taken back when the gate opens.
    @ObservationIgnored private var gateNotice: OnboardNotice?
    /// The apps the person shared. Nothing is said about any other app, not even its name.
    @ObservationIgnored private var sharedBundles: Set<String> = []
    @ObservationIgnored private var sharesWhole = false

    init(synthetic backend: SyntheticOnboardBackend) {
        isSynthetic = true
        client = OnboardClient(backend: backend)
        openRecorder = { _ in backend.recorder() }
    }

    init(transport: FatfishTransport) {
        isSynthetic = false
        client = OnboardClient(backend: transport)
        openRecorder = { slug throws(FatfishError) in try OnboardPipeSession(transport: transport, slug: slug) }
    }

    var prompt: OnboardPrompt? { prompts.first }

    /// A draft that closing or quitting would lose.
    var hasDraft: Bool { isOpen && !isEnded && (!brief.sentences.isEmpty || flow.capture != .waiting) }

    /// Only a made-up frame can be masked: fatfish has no mask for real pixels yet.
    var canMask: Bool { isSynthetic }

    /// The shared window's screen rect in top-left global points, if one window is shared.
    var sharedContentRect: CGRect? {
        guard let rect = screen?.sharedContentRect, !rect.isEmpty else { return nil }
        return rect
    }

    // MARK: Opening and closing

    /// ⌃⌥⌘O. The window in front of everything but fatfish's own is the one offered for sharing.
    func open(recentWork: [Moment]) {
        guard !isOpen else { return }
        sessionGeneration &+= 1
        let generation = sessionGeneration
        isOpen = true
        isEnded = false
        isStartingShare = false
        isStartingMic = false
        isSendingFrame = false
        initialGuess = nil
        self.recentWork = recentWork
        brief = TaskBrief(title: "Task brief")
        prompts = OnboardPrompt.opening
        if isSynthetic {
            shareTarget = SyntheticOnboardData.shareTarget
        } else if let front = Self.frontApp() {
            let app = AppIdentity(name: front.localizedName ?? "", bundleID: front.bundleIdentifier)
            if WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
                notice = .notShareable(app: app.name)
            } else {
                shareTarget = app
                sharePID = front.processIdentifier
            }
        }
        starting = start(generation: generation)
    }

    /// `onboard start` makes a session that waits for the person. It captures nothing.
    private func start(generation: UInt64) -> Task<String?, Never> {
        Task {
            do throws(FatfishError) {
                let started = try await client.start()
                guard !Task.isCancelled, generation == sessionGeneration, isOpen else { return nil }
                initialGuess = started.initialGuess
                return started.slug
            } catch {
                guard !Task.isCancelled, generation == sessionGeneration, isOpen else { return nil }
                notice = OnboardNotice(error: error, command: "fatfish onboard start")
                return nil
            }
        }
    }

    /// The session's slug. A start that failed is tried once more, and says why if it fails again.
    private func session(generation: UInt64) async -> String? {
        if let slug = await starting?.value, generation == sessionGeneration, isOpen { return slug }
        guard generation == sessionGeneration, isOpen else { return nil }
        starting = start(generation: generation)
        guard let slug = await starting?.value, generation == sessionGeneration, isOpen else { return nil }
        return slug
    }

    /// Leaves `/onboard`, keeping nothing in the app.
    func close() {
        sessionGeneration &+= 1
        starting?.cancel()
        starting = nil
        stopCapturing()
        cancelSendQueue()
        if let oldRecorder = recorder {
            recorder = nil
            // Never drop/reap a live pipe child synchronously on @MainActor.
            Task.detached(priority: .utility) { _ = try? await oldRecorder.finish() }
        }
        isOpen = false
        isEnded = false
        isStartingShare = false
        isStartingMic = false
        isSendingFrame = false
        initialGuess = nil
        flow = OnboardFlow()
        brief = TaskBrief(title: "")
        prompts = []
        notice = nil
        gateNotice = nil
        recentWork = []
        shareTarget = nil
        sharePID = nil
        sharing = nil
        sharedBundles = []
        sharesWhole = false
        thumbnails = [:]
        surface = .capsule
        cursor = 0
        pending = nil
        lastKeyframeApp = nil
        quitConfirmed = false
    }

    /// For the app's last moment: lets go of the screen, the pointer and the microphone.
    func shutdown() {
        sessionGeneration &+= 1
        starting?.cancel()
        starting = nil
        stopCapturing()
        cancelSendQueue()
        if let oldRecorder = recorder {
            recorder = nil
            Task.detached(priority: .utility) { _ = oldRecorder }
        }
    }

    private func cancelSendQueue() {
        sendQueue?.finish()
        sendQueue = nil
        sendDrainTask?.cancel()
        sendDrainTask = nil
    }

    /// False the first time a quit would lose a draft: the person is told, and asked.
    func mayQuit() -> Bool {
        guard hasDraft, !quitConfirmed else { return true }
        notice = .draftLostOnQuit
        return false
    }

    func perform(_ action: OnboardNotice.Action) {
        switch action {
        case .openMicrophoneSettings: if !isSynthetic { PermissionProbe.openSettings(for: .microphone) }
        case .openScreenRecordingSettings: if !isSynthetic { PermissionProbe.openSettings(for: .screenRecording) }
        case .openAccessibilitySettings: if !isSynthetic { PermissionProbe.openSettings(for: .accessibility) }
        case .quitAnyway:
            quitConfirmed = true
            NSApp.terminate(nil)
        }
    }

    func dismissNotice() { notice = nil }

    // MARK: Sharing

    /// Return, or a click on "Share <App>?": the one window in front, and only that window.
    func shareFrontWindow() async {
        guard flow.capture == .waiting, !isBusy, !isStartingShare, isOpen, !isEnded, let target = shareTarget, canWatchFocus() else { return }
        isStartingShare = true
        defer { isStartingShare = false }
        let generation = sessionGeneration

        guard let slug = await readyToRecord(generation: generation) else { return }
        guard generation == sessionGeneration, isOpen, !isEnded, !isBusy, flow.capture == .waiting else { return }

        guard !isSynthetic else {
            guard openRecorderAndPoll(slug: slug, generation: generation) else { return }
            await playWalkthrough()
            return
        }
        guard let pid = sharePID else { return }
        let capture = makeScreenCapture(generation: generation)
        let result = await capture.shareFrontWindow(of: target, pid: pid)
        guard generation == sessionGeneration, isOpen, !isEnded, !isBusy, flow.capture == .waiting else {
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

    /// "Choose apps…": the system's picker, for this capture only.
    func chooseApps() async {
        guard flow.capture == .waiting, !isBusy, !isStartingShare, isOpen, !isEnded, canWatchFocus() else { return }
        isStartingShare = true
        defer { isStartingShare = false }
        let generation = sessionGeneration

        guard let slug = await readyToRecord(generation: generation) else { return }
        guard generation == sessionGeneration, isOpen, !isEnded, !isBusy, flow.capture == .waiting else { return }

        guard !isSynthetic else {
            guard openRecorderAndPoll(slug: slug, generation: generation) else { return }
            await playWalkthrough()
            return
        }
        let excluded = NSWorkspace.shared.runningApplications
            .filter { WindowExclusion.isExcludedApp(bundleID: $0.bundleIdentifier, appName: $0.localizedName ?? "") }
            .compactMap(\.bundleIdentifier) + [Bundle.main.bundleIdentifier].compactMap { $0 }
        let capture = makeScreenCapture(generation: generation)
        activePickerCapture = capture
        defer {
            if activePickerCapture === capture { activePickerCapture = nil }
        }
        let result = await capture.chooseApps(excluding: excluded)
        guard generation == sessionGeneration, isOpen, !isEnded, !isBusy, flow.capture == .waiting else {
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
            let speech = speech ?? OnboardSpeechCapture(
                onWord: { [weak self] in self?.heard($0) },
                onSentence: { [weak self] in self?.heard(sentence: $0) },
                onEnd: { [weak self] in self?.speechEnded() })
            self.speech = speech
            listeningSinceMs = Self.nowMs()
            let blockedAtStart = wasPaused || monitor?.isCaptureAllowed == false
            let availability = await speech.start(startPaused: blockedAtStart)
            guard generation == sessionGeneration, isOpen, !isEnded, !isBusy, flow.capture != .stopped else {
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
            if recorder == nil, let slug = await readyToRecord(generation: generation),
                generation == sessionGeneration, isOpen, !isEnded, !isBusy, flow.capture != .stopped,
                self.speech === speech, speech.isListening
            {
                _ = openRecorderAndPoll(slug: slug, generation: generation)
            }
            guard generation == sessionGeneration, isOpen, !isEnded, !isBusy, flow.capture != .stopped,
                self.speech === speech, speech.isListening
            else {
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

    private func speechEnded() {
        speech = nil
        isMicOn = false
        flow.isListening = false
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
            guard generation == sessionGeneration, isOpen else { return nil }
            guard status.active && !status.paused else {
                notice = .terminalNeeded(command: "fatfish session start")
                return nil
            }
            return slug
        } catch {
            guard generation == sessionGeneration, isOpen else { return nil }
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
            pollTask = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(5))
                    await self?.poll(generation: generation)
                }
            }
            return true
        } catch {
            notice = OnboardNotice(error: error, command: "fatfish session start")
            return false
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

    private func stopCapturing() {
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
        withAnimation(Motion.unfold) {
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

    /// Frames and speech are dropped/paused at the source while capture is paused or the gate is shut/pending.
    private func syncGate() {
        let allowed = flow.isCaptureActive && (monitor?.isCaptureAllowed ?? true)
        screen?.isOpen = allowed
        speech?.setPaused(!allowed)
    }

    private func captured(_ captured: OnboardScreenCapture.Frame, generation: UInt64) {
        // One frame on its way at a time: a slow recorder costs frames, not memory.
        guard generation == sessionGeneration, flow.isCaptureActive, let monitor, monitor.isCaptureAllowed, recorder != nil, !isSendingFrame else { return }
        var frame = OnboardWireMessage.Frame(tsMs: Self.nowMs(), png: captured.png)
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
        withAnimation(Motion.unfold) { brief.capture(evidence) }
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
        guard flow.isCaptureActive, monitor?.isCaptureAllowed ?? true else { return }
        send(.transcriptWord(
            startMs: listeningSinceMs + word.startMs, endMs: listeningSinceMs + word.endMs, word: word.text, confidence: word.confidence,
            pass: word.pass))
    }

    /// What was heard is a guess until the person confirms it.
    private func heard(sentence: String) {
        guard flow.isCaptureActive, monitor?.isCaptureAllowed ?? true else { return }
        write { $0.add(sentence, to: prompt?.section ?? .goal, state: .inferred, evidence: $0.evidence.last?.id) }
    }

    private func send(_ message: OnboardWireMessage) {
        guard recorder != nil else { return }
        sendQueue?.yield(QueuedWire(message: message, isFrame: false))
    }

    /// The recorder stopped taking lines: capture ends, and fatfish's own reason is shown.
    private func recorderLeft(for brokenRecorder: any OnboardRecorder, generation: UInt64) async {
        guard generation == sessionGeneration, isOpen, recorder != nil else { return }
        self.recorder = nil
        sendQueue?.finish()
        sendQueue = nil
        // Invoked from inside sendDrainTask right before `break`: clear without self-cancelling
        // so `brokenRecorder.finish()` does not execute inside a cancelled task context.
        sendDrainTask = nil
        stopCapturing()
        do {
            _ = try await brokenRecorder.finish()
            guard generation == sessionGeneration, isOpen else { return }
            notice = .failed("fatfish stopped recording")
        } catch {
            guard generation == sessionGeneration, isOpen else { return }
            notice = OnboardNotice(error: error, command: "fatfish session start")
        }
    }

    /// An agent's question, if one is waiting, joins the prompts.
    private func poll(generation: UInt64) async {
        guard !Task.isCancelled, generation == sessionGeneration, isOpen,
            let slug = await starting?.value,
            !Task.isCancelled, generation == sessionGeneration, isOpen,
            let poll = try? await client.poll(slug: slug, after: cursor),
            !Task.isCancelled, generation == sessionGeneration, isOpen
        else { return }
        cursor = poll.cursor
        for turn in poll.turns where turn.role == "agent" {
            prompts.append(OnboardPrompt(id: "turn-\(turn.seq)", section: .openQuestions, text: turn.text))
        }
    }

    // MARK: The brief

    /// What the person typed: it answers the prompt, and it is theirs, so it is confirmed.
    func submit(_ text: String) {
        guard let id = write({ $0.add(text, to: prompt?.section ?? .goal, state: .confirmed) }) else { return }
        if !prompts.isEmpty { prompts.removeFirst() }
        let generation = sessionGeneration
        Task {
            guard let slug = await starting?.value, !Task.isCancelled, generation == sessionGeneration, isOpen else { return }
            do throws(FatfishError) {
                _ = try await client.say(text, slug: slug)
            } catch .refused(code: "secret_detected") {
                guard generation == sessionGeneration, isOpen else { return }
                // fatfish would not keep it, so the brief does not either.
                brief.delete(id)
                notice = .secretDetected
            } catch {
                // The session's own failure is already on screen. The words stay in the draft.
            }
        }
    }

    /// Esc: the prompt goes, unanswered.
    func skipPrompt() {
        if !prompts.isEmpty { prompts.removeFirst() }
    }

    func confirm(_ id: BriefSentence.ID) { write { $0.confirm(id) } }
    func redact(_ id: BriefSentence.ID) { write { $0.redact(id) } }
    func edit(_ id: BriefSentence.ID, text: String) { write { $0.edit(id, text: text) } }

    func pin(_ id: EvidenceFrame.ID) {
        guard brief.pin(id) else { return }
        send(.pin(tsMs: id, frameSeq: nil))
    }

    /// Takes a keyframe out of the draft and out of what the recorder holds.
    func remove(_ id: EvidenceFrame.ID) {
        guard withAnimation(Motion.unfold, { brief.remove(id) }) else { return }
        thumbnails[id] = nil
        send(.taint(tsMs: id, windowMs: 0, reason: .removed))
    }

    func mask(_ id: EvidenceFrame.ID) {
        guard canMask else { return }
        brief.mask(id)
    }

    /// Changes the brief, and lets the orb show it writing for a moment.
    @discardableResult
    private func write<Result>(_ change: (inout TaskBrief) -> Result) -> Result {
        let result = withAnimation(Motion.quick) { change(&brief) }
        flow.isWriting = true
        writingTask?.cancel()
        writingTask = Task {
            try? await Task.sleep(for: .milliseconds(1200))
            if !Task.isCancelled { flow.isWriting = false }
        }
        return result
    }

    private var sessionAnchors: [String] {
        var anchors: [String] = []
        if let guess = initialGuess {
            if !guess.repo.isEmpty { anchors.append("repo:\(guess.repo)") }
            if let branch = guess.branch, !branch.isEmpty { anchors.append("branch:\(branch)") }
            for dirty in guess.dirtyFiles.prefix(8) {
                let cleaned = dirty.trimmingCharacters(in: .whitespaces)
                let path = cleaned.split(separator: " ", maxSplits: 1).last.map(String.init) ?? cleaned
                if !path.isEmpty { anchors.append(path) }
            }
        }
        return anchors
    }

    // MARK: Committing

    /// ⌘↩: stops capture, drains pending wire messages (e.g. taints/pins), saves the confirmed
    /// brief and asks fatfish to commit it. True when it is in the journal.
    func commit() async -> Bool {
        guard brief.canCommit, !isBusy else { return false }
        isBusy = true
        defer { isBusy = false }
        let generation = sessionGeneration
        guard let slug = await session(generation: generation) else { return false }
        await finishRecording()
        guard generation == sessionGeneration, isOpen else { return false }
        do {
            _ = try await client.brief(brief.markdown(anchors: sessionAnchors), slug: slug)
            _ = try await client.confirm(slug: slug)
        } catch {
            guard generation == sessionGeneration, isOpen else { return false }
            notice = OnboardNotice(error: error, command: "fatfish onboard confirm --slug \(slug)")
            return false
        }
        guard generation == sessionGeneration, isOpen else { return true }
        close()
        return true
    }

    /// Drops the draft. Nothing is written to the journal: only `confirm` ever writes there.
    func discard() async {
        guard !isBusy else { return }
        isBusy = true
        defer { isBusy = false }
        let generation = sessionGeneration
        await finishRecording()
        guard generation == sessionGeneration, isOpen else { return }
        guard let slug = await starting?.value, generation == sessionGeneration, isOpen else { return close() }
        do {
            _ = try await client.discard(slug: slug)
            guard generation == sessionGeneration, isOpen else { return }
            close()
        } catch {
            guard generation == sessionGeneration, isOpen else { return }
            // The app's copy is gone either way. fatfish shreds its own when it is asked at a terminal.
            brief = TaskBrief(title: "")
            thumbnails = [:]
            prompts = []
            isEnded = true
            notice = OnboardNotice(error: error, command: "fatfish onboard discard --slug \(slug)")
        }
    }

    private func finishRecording() async {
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

    private static func nowMs() -> Int64 { Int64(Date.now.timeIntervalSince1970 * 1000) }

    /// The app whose window is in front, fatfish's own aside. Who owns a window is not private:
    /// this needs no permission, and reads no title.
    private static func frontApp() -> NSRunningApplication? {
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[CFString: Any]] ?? []
        for window in windows where window[kCGWindowLayer] as? Int == 0 {
            if let pid = window[kCGWindowOwnerPID] as? pid_t, pid != getpid() { return NSRunningApplication(processIdentifier: pid) }
        }
        return nil
    }
}
