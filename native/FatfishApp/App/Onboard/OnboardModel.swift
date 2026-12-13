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
    struct QueuedWire: Sendable {
        let message: OnboardWireMessage
        let isFrame: Bool
    }

    let isSynthetic: Bool
    private(set) var isOpen = false
    var flow = OnboardFlow()
    var brief = TaskBrief(title: "")
    var prompts: [OnboardPrompt] = []
    var notice: OnboardNotice?
    /// What the person was just doing: the newest moments.
    private(set) var recentWork: [Moment] = []
    /// Recent timeline moments the person clicked to seed into the active brief.
    private(set) var attachedRecentIDs: Set<Moment.ID> = []
    /// The window in front when `/onboard` opened, if it may be shared.
    private(set) var shareTarget: AppIdentity?
    /// What is shared, once something is.
    var sharing: String?
    /// Small pictures of the brief's keyframes. With made-up data there are none: the app draws them.
    var thumbnails: [EvidenceFrame.ID: NSImage] = [:]
    var isMicOn = false
    /// Committing or discarding.
    private(set) var isBusy = false
    /// The draft is gone and only a notice is left to read.
    private(set) var isEnded = false
    var surface = OrbSurface.capsule

    private(set) var draft: OnboardLink?
    private(set) var review: WalkthroughReview?
    var proposal: String?
    @ObservationIgnored private(set) var client: OnboardClient
    @ObservationIgnored let openRecorder: (OnboardLink) async throws(FatfishError) -> (any OnboardRecorder, Int, String?)
    @ObservationIgnored var terminalSession: String?
    @ObservationIgnored var expiryTask: Task<Void, Never>?
    @ObservationIgnored var sessionGeneration: UInt64 = 0
    @ObservationIgnored var starting: Task<String?, Never>?
    @ObservationIgnored private var initialGuess: OnboardStart.Guess?
    @ObservationIgnored var recorder: (any OnboardRecorder)?
    @ObservationIgnored var sendQueue: AsyncStream<QueuedWire>.Continuation?
    @ObservationIgnored var sendDrainTask: Task<Void, Never>?
    @ObservationIgnored var screen: OnboardScreenCapture?
    @ObservationIgnored var activePickerCapture: OnboardScreenCapture?
    @ObservationIgnored var monitor: OnboardInteractionMonitor?
    @ObservationIgnored var speech: OnboardSpeechCapture?
    @ObservationIgnored var sharePID: pid_t?
    @ObservationIgnored var pollTask: Task<Void, Never>?
    @ObservationIgnored var writingTask: Task<Void, Never>?
    @ObservationIgnored var cursor: Int64 = 0
    /// What the next frame is a picture of: the click or the rest that came just before it.
    @ObservationIgnored var pending: (trigger: String, at: CGPoint)?
    @ObservationIgnored var isSendingFrame = false
    var isStartingShare = false
    var isStartingMic = false
    @ObservationIgnored var lastKeyframeApp: String?
    @ObservationIgnored var listeningSinceMs: Int64 = 0
    @ObservationIgnored private var quitConfirmed = false
    /// What the shut gate said, so it can be taken back when the gate opens.
    @ObservationIgnored var gateNotice: OnboardNotice?
    /// The apps the person shared. Nothing is said about any other app, not even its name.
    @ObservationIgnored var sharedBundles: Set<String> = []
    @ObservationIgnored var sharesWhole = false
    /// Most recent wall-clock ms at which the share gate became pending or blocked.
    @ObservationIgnored var lastGateClosedAtMs: Int64 = 0

    init(synthetic backend: SyntheticOnboardBackend) {
        isSynthetic = true
        client = OnboardClient(backend: backend)
        openRecorder = { _ in (backend.recorder(), 1800, nil) }
    }

    init(transport: FatfishTransport) {
        isSynthetic = false
        client = OnboardClient(backend: transport)
        openRecorder = { draft async throws(FatfishError) in
            try await OnboardPipeSession.open(transport: transport, draft: draft)
        }
    }

    var prompt: OnboardPrompt? { prompts.first }

    /// A draft that closing or quitting would lose.
    var hasDraft: Bool { isOpen && !isEnded && (!brief.sentences.isEmpty || flow.capture != .waiting) }

    /// The shared window's screen rect in top-left global points, if one window is shared.
    var sharedContentRect: CGRect? {
        guard let rect = screen?.sharedContentRect, !rect.isEmpty else { return nil }
        return rect
    }

    func isActive(_ generation: UInt64, forSharing: Bool = false) -> Bool {
        guard generation == sessionGeneration, isOpen else { return false }
        if forSharing {
            return !isEnded && !isBusy && sharing == nil && (flow.capture == .waiting || flow.isCaptureActive)
        }
        return true
    }

    // MARK: Opening and closing

    /// ⌃⌥⌘O. The window in front of everything but fatfish's own is the one offered for sharing.
    func open(recentWork: [Moment], attached: OnboardStart? = nil) {
        guard !isOpen else { return }
        sessionGeneration &+= 1
        let generation = sessionGeneration
        isOpen = true
        isEnded = false
        isStartingShare = false
        isStartingMic = false
        isSendingFrame = false
        lastGateClosedAtMs = 0
        initialGuess = nil
        self.recentWork = recentWork
        attachedRecentIDs = []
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
        if let attached {
            bind(attached)
            starting = Task { attached.slug }
            ensurePollTask(generation: generation)
        } else {
            starting = start(generation: generation)
        }
    }

    private func bind(_ session: OnboardStart) {
        guard let link = OnboardLink(slug: session.slug, sessionID: session.sessionUuid) else { return }
        draft = link
        initialGuess = session.initialGuess
        client = client.bound(to: link)
    }

    /// `onboard start` makes a session that waits for the person. It captures nothing.
    private func start(generation: UInt64) -> Task<String?, Never> {
        Task {
            do throws(FatfishError) {
                let started = try await client.start()
                guard !Task.isCancelled, isActive(generation) else { return nil }
                bind(started)
                guard draft != nil else { throw FatfishError.unreadable }
                return started.slug
            } catch {
                guard !Task.isCancelled, isActive(generation) else { return nil }
                notice = OnboardNotice(error: error, command: "fatfish onboard start")
                return nil
            }
        }
    }

    /// The session's slug. A start that failed is tried once more, and says why if it fails again.
    func session(generation: UInt64) async -> String? {
        if let slug = await starting?.value, isActive(generation) { return slug }
        guard isActive(generation) else { return nil }
        starting = start(generation: generation)
        guard let slug = await starting?.value, isActive(generation) else { return nil }
        return slug
    }

    /// Leaves `/onboard`, keeping nothing in the app.
    func close() {
        sessionGeneration &+= 1
        starting?.cancel()
        starting = nil
        draft = nil
        review = nil
        proposal = nil
        stopCapturing()
        cancelSendQueue()
        if let oldRecorder = recorder {
            recorder = nil
            // Never drop/reap a live pipe child synchronously on @MainActor.
            Task.detached(priority: .utility) { _ = try? await oldRecorder.finish() }
        }
        isOpen = false
        isBusy = false
        isEnded = false
        isStartingShare = false
        isStartingMic = false
        isSendingFrame = false
        lastGateClosedAtMs = 0
        initialGuess = nil
        flow = OnboardFlow()
        brief = TaskBrief(title: "")
        prompts = []
        notice = nil
        gateNotice = nil
        recentWork = []
        attachedRecentIDs = []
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
        draft = nil
        review = nil
        proposal = nil
        stopCapturing()
        cancelSendQueue()
        if let oldRecorder = recorder {
            recorder = nil
            Task.detached(priority: .utility) { _ = oldRecorder }
        }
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

    // MARK: The brief

    /// What the person typed: it answers the prompt, and it is theirs, so it is confirmed.
    func submit(_ text: String) {
        guard let id = write({ $0.add(text, to: prompt?.section ?? .goal, state: .confirmed) }) else { return }
        if !prompts.isEmpty { prompts.removeFirst() }
        let generation = sessionGeneration
        Task {
            guard let slug = await starting?.value, !Task.isCancelled, isActive(generation) else { return }
            do throws(FatfishError) {
                _ = try await client.say(text, slug: slug)
            } catch .refused(code: "secret_detected") {
                guard isActive(generation) else { return }
                // fatfish would not keep it, so the brief does not either.
                brief.delete(id)
                notice = .secretDetected
            } catch {
                guard isActive(generation) else { return }
                // Surface non-secret `say` failures while keeping the person's typed sentence in the draft.
                notice = OnboardNotice(error: error, command: "fatfish onboard say")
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

    /// Confirmed Task Brief v1 Markdown including active repo/branch anchors for direct agent handoff.
    var handoffMarkdown: String { proposal ?? brief.markdown(anchors: sessionAnchors) }

    /// Attaches a recent timeline moment directly into the live draft brief as a confirmed context sentence.
    func attachRecentMoment(_ moment: Moment) {
        guard !isEnded, !isBusy, !attachedRecentIDs.contains(moment.id) else { return }
        if write({ $0.seed(from: moment) }) != nil {
            attachedRecentIDs.insert(moment.id)
        }
    }

    /// Once the pipe has closed, edit the retained frame by its recorder sequence.
    private func editRetainedFrame(_ id: EvidenceFrame.ID, keep: Bool) {
        guard !isBusy, let seq = review?.sequence(at: id) else { return }
        isBusy = true
        let generation = sessionGeneration
        Task {
            defer { if isActive(generation) { isBusy = false } }
            guard isActive(generation) else { return }
            do {
                try await client.updateFrame(seq, keep: keep)
                guard isActive(generation) else { return }
                if keep {
                    _ = brief.pin(id)
                } else {
                    brief.remove(id)
                    thumbnails[id] = nil
                    review = nil
                    prompts.removeAll { $0.id == "review" }
                    let updated = try await client.review()
                    if isActive(generation) { applyReview(updated) }
                }
            } catch {
                if isActive(generation) { notice = .failed("Couldn’t update the walkthrough. Check the draft before saving.") }
            }
        }
    }

    func pin(_ id: EvidenceFrame.ID) {
        if flow.capture == .stopped { return editRetainedFrame(id, keep: true) }
        guard brief.pin(id) else { return }
        send(.pin(tsMs: id, frameSeq: nil))
    }

    /// Takes a keyframe out of the draft and out of what the recorder holds.
    func remove(_ id: EvidenceFrame.ID) {
        if flow.capture == .stopped { return editRetainedFrame(id, keep: false) }
        guard withAnimation(Motion.adaptive(Motion.unfold), { brief.remove(id) }) else { return }
        thumbnails[id] = nil
        send(.taint(tsMs: id, windowMs: 0, reason: .removed))
    }

    /// Changes the brief, and lets the orb show it writing for a moment.
    @discardableResult
    func write<Result>(_ change: (inout TaskBrief) -> Result) -> Result {
        let result = withAnimation(Motion.adaptive(Motion.quick)) { change(&brief) }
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

    /// End collection first, then read the recorder's retained evidence. Never promote
    /// observations or speech to confirmed intent without a person's answer.
    func stopAndReview() async {
        guard isOpen, !isBusy, !isEnded, flow.showsHUD || flow.capture == .waiting else { return }
        isBusy = true
        defer { isBusy = false }
        let generation = sessionGeneration
        notice = nil
        let drained = await finishRecording()
        guard isActive(generation) else { return }
        ensurePollTask(generation: generation)
        guard drained else {
            notice = .failed("Recording ended before all the steps could be saved.")
            return
        }
        do {
            let result = try await client.review()
            guard isActive(generation) else { return }
            applyReview(result)
            if let step = result.steps.last(where: { !$0.visible.isEmpty }) {
                let text = String(step.visible.prefix(68))
                let question = OnboardPrompt(id: "review", section: .doneWhen, text: "You showed “\(text)”. What should happen at this step?")
                let index = prompts.prefix { $0.id.hasPrefix("turn-") }.count
                prompts.insert(question, at: index)
            }
        } catch {
            guard isActive(generation) else { return }
            notice = .failed("Couldn’t load the walkthrough. Your draft is still here.")
        }
    }

    private func applyReview(_ result: WalkthroughReview) {
        review = result
        // The recorder may have rejected or purged a preview after it was drawn.
        for frame in brief.evidence where result.sequence(at: frame.id) == nil {
            brief.remove(frame.id)
            thumbnails[frame.id] = nil
        }
    }

    // MARK: Committing

    /// Save a local brief or present the agent's finished proposal for terminal confirmation.
    /// The user reviews the retained steps before this action becomes available.
    func commit() async -> Bool {
        guard brief.canCommit || proposal != nil, !isBusy, !flow.showsHUD, !isStartingShare, !isStartingMic else { return false }
        isBusy = true
        defer { isBusy = false }
        let generation = sessionGeneration
        guard let slug = await session(generation: generation) else { return false }
        do {
            if proposal == nil {
                _ = try await client.brief(brief.markdown(anchors: sessionAnchors), slug: slug)
            }
            _ = try await client.confirm(slug: slug)
        } catch {
            guard isActive(generation) else { return false }
            if case .refused(code: "tty_required") = error {
                ensurePollTask(generation: generation)
            }
            notice = OnboardNotice(error: error, command: "fatfish onboard confirm --slug \(slug) --session-id \(draft?.sessionID ?? "")")
            return false
        }
        await finishRecording()
        guard isActive(generation) else { return true }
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
        guard isActive(generation) else { return }
        guard let slug = await starting?.value, isActive(generation) else { return close() }
        do {
            _ = try await client.discard(slug: slug)
            guard isActive(generation) else { return }
            close()
        } catch {
            guard isActive(generation) else { return }
            let sessionID = draft?.sessionID ?? ""
            proposal = nil
            review = nil
            draft = nil
            // The app's copy is gone either way. fatfish shreds its own when it is asked at a terminal.
            brief = TaskBrief(title: "")
            thumbnails = [:]
            prompts = []
            isEnded = true
            notice = OnboardNotice(error: error, command: "fatfish onboard discard --slug \(slug) --session-id \(sessionID)")
        }
    }

    /// Clears the in-app draft and marks the session ended once an external terminal `confirm` or
    /// `discard` has completed so quit (`⌘Q`) is no longer blocked.
    func markFinishedFromTerminal() {
        proposal = nil
        review = nil
        draft = nil
        brief = TaskBrief(title: "")
        thumbnails = [:]
        prompts = []
        isEnded = true
        notice = .failed("Finished in terminal")
    }
}
