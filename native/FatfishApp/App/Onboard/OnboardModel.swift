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
    /// What the person was just doing: the newest moments, by title.
    private(set) var recentWork: [String] = []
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

    @ObservationIgnored private let client: OnboardClient
    @ObservationIgnored private let openRecorder: (String) throws(FatfishError) -> any OnboardRecorder
    @ObservationIgnored private var starting: Task<String?, Never>?
    @ObservationIgnored private var recorder: (any OnboardRecorder)?
    @ObservationIgnored private var screen: OnboardScreenCapture?
    @ObservationIgnored private var monitor: OnboardInteractionMonitor?
    @ObservationIgnored private var speech: OnboardSpeechCapture?
    @ObservationIgnored private var sharePID: pid_t?
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private var writingTask: Task<Void, Never>?
    @ObservationIgnored private var cursor: Int64 = 0
    /// What the next frame is a picture of: the click or the rest that came just before it.
    @ObservationIgnored private var pending: (trigger: String, at: CGPoint)?
    @ObservationIgnored private var isSendingFrame = false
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

    // MARK: Opening and closing

    /// ⌃⌥⌘O. The window in front of everything but fatfish's own is the one offered for sharing.
    func open(recentWork: [String]) {
        guard !isOpen else { return }
        isOpen = true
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
        starting = start()
    }

    /// `onboard start` makes a session that waits for the person. It captures nothing.
    private func start() -> Task<String?, Never> {
        Task {
            do throws(FatfishError) {
                return try await client.start().slug
            } catch {
                notice = OnboardNotice(error: error, command: "fatfish onboard start")
                return nil
            }
        }
    }

    /// The session's slug. A start that failed is tried once more, and says why if it fails again.
    private func session() async -> String? {
        if let slug = await starting?.value { return slug }
        guard isOpen else { return nil }
        starting = start()
        return await starting?.value
    }

    /// Leaves `/onboard`, keeping nothing in the app.
    func close() {
        stopCapturing()
        recorder = nil
        starting = nil
        isOpen = false
        isEnded = false
        flow = OnboardFlow()
        brief = TaskBrief(title: "")
        prompts = []
        notice = nil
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
    func shutdown() { stopCapturing() }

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
        guard flow.capture == .waiting, let target = shareTarget, canWatchFocus(), await startRecording() else { return }
        guard !isSynthetic else { return await playWalkthrough() }
        guard let pid = sharePID else { return }
        let capture = makeScreenCapture()
        switch await capture.shareFrontWindow(of: target, pid: pid) {
        case .success:
            screen = capture
            began(sharing: target.name, apps: capture.sharedBundleIDs, whole: false)
        case .failure(.screenRecordingMissing):
            // Clicks and focus are still worth having: carry on without pixels.
            notice = .screenRecordingMissing
            began(sharing: target.name, apps: Set([target.bundleID].compactMap { $0 }), whole: false)
        case .failure(.notShareable(let app)): notice = .notShareable(app: app)
        case .failure: notice = .failed("That window couldn't be shared")
        }
    }

    /// "Choose apps…": the system's picker, for this capture only.
    func chooseApps() async {
        guard flow.capture == .waiting, canWatchFocus(), await startRecording() else { return }
        guard !isSynthetic else { return await playWalkthrough() }
        let excluded = NSWorkspace.shared.runningApplications
            .filter { WindowExclusion.isExcludedApp(bundleID: $0.bundleIdentifier, appName: $0.localizedName ?? "") }
            .compactMap(\.bundleIdentifier) + [Bundle.main.bundleIdentifier].compactMap { $0 }
        let capture = makeScreenCapture()
        switch await capture.chooseApps(excluding: excluded) {
        case .success:
            screen = capture
            began(sharing: "the apps you chose", apps: capture.sharedBundleIDs, whole: true)
        case .failure(.cancelled): break
        case .failure(.notShareable(let app)): notice = .notShareable(app: app)
        case .failure: notice = .failed("Those apps couldn't be shared")
        }
    }

    func togglePause() {
        guard let message = flow.togglePause() else { return }
        send(message)
        let paused = flow.capture == .paused
        speech?.setPaused(paused)
        syncGate()
        if paused { notice = .paused } else if notice == .paused { notice = nil }
    }

    /// Asks macOS for the microphone the first time, and only from here: the person's own click.
    func toggleMic() async {
        if isMicOn {
            speech?.stop()
            isMicOn = false
            flow.isListening = false
            return
        }
        if !isSynthetic {
            let speech = speech ?? OnboardSpeechCapture(onWord: { [weak self] in self?.heard($0) }, onSentence: { [weak self] in self?.heard(sentence: $0) })
            self.speech = speech
            listeningSinceMs = Self.nowMs()
            guard await speech.start() == .listening else {
                notice = .textOnly
                return
            }
            // A missing recorder is said in a notice. The words still reach the brief.
            _ = await startRecording()
        }
        isMicOn = true
        flow.isListening = true
        // A live microphone always shows as capture: the orb and the edge come on with it.
        flow.begin()
    }

    private func makeScreenCapture() -> OnboardScreenCapture {
        OnboardScreenCapture(
            onFrame: { [weak self] frame in Task { @MainActor in self?.captured(frame) } },
            onEnd: { [weak self] in Task { @MainActor in self?.sharingEnded() } })
    }

    /// Sharing anything on screen needs Accessibility: without it a password field cannot be seen coming.
    private func canWatchFocus() -> Bool {
        guard isSynthetic || PermissionProbe.read().accessibility else {
            notice = .accessibilityMissing
            return false
        }
        return true
    }

    /// Opens the recorder's pipe once the session exists and a person has started capture for it.
    private func startRecording() async -> Bool {
        if recorder != nil { return true }
        guard let slug = await session() else { return false }
        do {
            guard try await client.sessionStatus().active else {
                notice = .terminalNeeded(command: "fatfish session start")
                return false
            }
            recorder = try openRecorder(slug)
            // An agent may ask something while the recorder runs.
            pollTask = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(5))
                    await self?.poll()
                }
            }
            return true
        } catch {
            notice = OnboardNotice(error: error, command: "fatfish session start")
            return false
        }
    }

    /// `whole`: the apps are shared with every window they have, not one window.
    private func began(sharing what: String, apps: Set<String>, whole: Bool) {
        sharing = what
        sharedBundles = apps
        sharesWhole = whole
        flow.begin()
        let monitor = OnboardInteractionMonitor { [weak self] in self?.signal($0) }
        if whole { monitor.sharedBrowsers = apps.filter { WindowExclusion.isBrowserBundle($0) } }
        monitor.start()
        self.monitor = monitor
        syncGate()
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
        screen?.stop()
        screen = nil
        monitor?.stop()
        monitor = nil
        speech?.stop()
        isMicOn = false
        pollTask?.cancel()
        pollTask = nil
        writingTask?.cancel()
        flow.stop()
    }

    /// The person ended sharing from the menu bar: capture is held until they resume.
    private func sharingEnded() {
        screen = nil
        if flow.isCaptureActive { togglePause() }
    }

    // MARK: What capture sees

    private func signal(_ signal: OnboardInteractionMonitor.Signal) {
        if case .gate(let gate) = signal {
            syncGate()
            if case .blocked(let reason, _) = gate {
                // What was captured just before the password field, or the app, is thrown away too.
                send(.taint(tsMs: Self.nowMs(), windowMs: OnboardWireMessage.taintWindowMs, reason: reason))
                gateNotice = gate.notice
                notice = gateNotice
            } else if notice == gateNotice {
                notice = nil
            }
            return
        }
        // What happens in an app that was not shared is not recorded at all.
        guard flow.isCaptureActive, let front = sharedFront else { return }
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
        case .focus, .gate: break
        }
        send(.event(event))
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

    /// Frames are dropped at the source while capture is paused or the gate is shut.
    private func syncGate() {
        screen?.isOpen = flow.isCaptureActive && (monitor?.gate.isOpen ?? true)
    }

    private func captured(_ captured: OnboardScreenCapture.Frame) {
        // One frame on its way at a time: a slow recorder costs frames, not memory.
        guard flow.isCaptureActive, let monitor, monitor.gate.isOpen, let recorder, !isSendingFrame else { return }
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
        Task {
            let taken = await recorder.send(.frame(frame))
            isSendingFrame = false
            if !taken { await recorderLeft() }
        }
        guard isKeyframe else { return }
        lastKeyframeApp = frame.app
        let evidence = EvidenceFrame(tsMs: frame.tsMs, app: frame.app, windowTitle: frame.windowTitle)
        withAnimation(Motion.unfold) { brief.capture(evidence) }
        thumbnails = thumbnails.filter { brief.frame($0.key) != nil }
        Task {
            let picture = await Self.thumbnail(of: captured.png)
            if brief.frame(evidence.id) != nil { thumbnails[evidence.id] = picture }
        }
    }

    @concurrent
    private nonisolated static func thumbnail(of png: Data) async -> NSImage? {
        SecureImageLoader.decodeThumbnail(from: png, maxPixelSize: 360)
    }

    private func heard(_ word: OnboardSpeechCapture.Word) {
        guard flow.isCaptureActive else { return }
        send(.transcriptWord(
            startMs: listeningSinceMs + word.startMs, endMs: listeningSinceMs + word.endMs, word: word.text, confidence: word.confidence,
            pass: word.pass))
    }

    /// What was heard is a guess until the person confirms it.
    private func heard(sentence: String) {
        guard flow.isCaptureActive else { return }
        write { $0.add(sentence, to: prompt?.section ?? .goal, state: .inferred, evidence: $0.evidence.last?.id) }
    }

    private func send(_ message: OnboardWireMessage) {
        guard let recorder else { return }
        Task {
            if !(await recorder.send(message)) { await recorderLeft() }
        }
    }

    /// The recorder stopped taking lines: capture ends, and fatfish's own reason is shown.
    private func recorderLeft() async {
        guard let recorder else { return }
        self.recorder = nil
        stopCapturing()
        do {
            _ = try await recorder.finish()
            notice = .failed("fatfish stopped recording")
        } catch {
            notice = OnboardNotice(error: error, command: "fatfish session start")
        }
    }

    /// An agent's question, if one is waiting, joins the prompts.
    private func poll() async {
        guard let slug = await starting?.value, let poll = try? await client.poll(slug: slug, after: cursor) else { return }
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
        Task {
            guard let slug = await starting?.value else { return }
            do throws(FatfishError) {
                _ = try await client.say(text, slug: slug)
            } catch .refused(code: "secret_detected") {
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

    // MARK: Committing

    /// ⌘↩: stops capture, saves the confirmed brief and asks fatfish to commit it. True when it is
    /// in the journal. A guess still waiting is left out.
    func commit() async -> Bool {
        guard brief.canCommit, !isBusy else { return false }
        isBusy = true
        defer { isBusy = false }
        guard let slug = await session() else { return false }
        await finishRecording()
        do {
            _ = try await client.brief(brief.markdown, slug: slug)
            _ = try await client.confirm(slug: slug)
        } catch {
            notice = OnboardNotice(error: error, command: "fatfish onboard confirm --slug \(slug)")
            return false
        }
        close()
        return true
    }

    /// Drops the draft. Nothing is written to the journal: only `confirm` ever writes there.
    func discard() async {
        guard !isBusy else { return }
        isBusy = true
        defer { isBusy = false }
        await finishRecording()
        guard let slug = await starting?.value else { return close() }
        do {
            _ = try await client.discard(slug: slug)
            close()
        } catch {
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
