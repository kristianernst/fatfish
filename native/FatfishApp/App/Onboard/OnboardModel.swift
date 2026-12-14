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
        var control: Task<[String: String], Never>?

        func resolved() async -> OnboardWireMessage {
            guard let control, case .event(var event) = message else { return message }
            event.detail.merge(await control.value) { existing, _ in existing }
            return .event(event)
        }
    }

    let isSynthetic: Bool
    private(set) var isOpen = false
    // Owned by this session so unsent edits survive navigation, never a new draft.
    var workspace = OnboardViewState()
    // Account settings are independent of the lifetime of a particular draft.
    var managesChatGPT = false
    var hasChatGPTPanel: Bool { managesChatGPT || workspace.showsChatGPT }
    var canManageChatGPT: Bool { !workspace.showsChatGPT && !isBusy && !isStartingShare && !isStartingMic }
    var flow = OnboardFlow()
    var brief = TaskBrief(title: "")
    var prompts: [OnboardPrompt] = []
    var notice: OnboardNotice?
    /// What the person was just doing: the newest moments.
    private(set) var recentWork: [Moment] = []
    private(set) var suggestions: [WorkSuggestion] = []
    @ObservationIgnored private var historyTask: Task<Void, Never>?
    @ObservationIgnored private var dismissedQuestions = Set<String>()
    @ObservationIgnored var liveQuestions = LiveWalkthroughInterviewer()
    @ObservationIgnored var liveQuestionTask: Task<Void, Never>?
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
    /// The encrypted draft has gone away without a commit receipt. Only the
    /// person's text remains, in this window. It must never start another draft.
    private(set) var isLocalCopy = false
    var surface = OrbSurface.capsule

    private(set) var draft: OnboardLink?
    private(set) var review: WalkthroughReview?
    private(set) var pinnedReviewFrames = Set<Int64>()
    var answerBindings: [BriefSentence.ID: OnboardAnswer] = [:]
    @ObservationIgnored var answerQueue: [PendingAnswer] = []
    @ObservationIgnored var answerTask: Task<Void, Never>?
    @ObservationIgnored var rejectedAnswerCount: UInt64 = 0
    @ObservationIgnored var answerRevision: UInt64 = 0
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
    @ObservationIgnored var captureRuntime = OnboardCaptureRuntime()
    @ObservationIgnored var screen: OnboardScreenCapture?
    @ObservationIgnored var desktopSession: OnboardDesktopSession?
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
    var gateNotice: OnboardNotice?
    /// The privacy hold survives dismissing its notice. Brief AX rechecks do
    /// not change the orb's state on every ordinary click.
    var heldForPrivacy: Bool { flow.isCaptureActive && gateNotice != nil }
    var showsCaptureGlow: Bool { flow.isCaptureActive && gateNotice == nil }
    /// The apps the person shared. Nothing is said about any other app, not even its name.
    @ObservationIgnored var sharedBundles: Set<String> = []
    @ObservationIgnored var sharesWhole = false
    /// Frames at or before the latest pause or confirmed privacy block are stale.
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

    var prompt: OnboardPrompt? {
        guard let prompt = prompts.first else { return nil }
        guard prompt.turnSeq == nil, proposal == nil, let review,
            let step = review.steps.first(where: { $0.id == workspace.selectedStep }) ?? review.steps.first
        else { return prompt }
        return prompt.about(step)
    }
    /// Never silently treat an orb note as an answer to a hidden question.
    var orbPrompt: OnboardPrompt? { prompt.flatMap { $0.isOrbQuestion ? $0 : nil } }

    var canAskChatGPT: Bool {
        isOpen && !isEnded && !isBusy && !isLocalCopy && proposal == nil && !isStartingShare && !isStartingMic && !managesChatGPT
    }

    var suppressesAutomaticCapture: Bool {
        flow.showsHUD || isStartingShare || isStartingMic || hasChatGPTPanel
    }

    var canTogglePause: Bool {
        !isBusy && (flow.capture != .paused || !hasChatGPTPanel)
    }

    func offerFollowUp(_ text: String, frame: Int64?) {
        guard canAskChatGPT, !text.isEmpty, text.count <= 240,
              frame == nil || frame.flatMap({ review?.timestamp(for: $0) }) != nil else { return }
        let question = OnboardPrompt(id: "chatgpt-" + UUID().uuidString, section: .notes, text: text, frameSeq: frame)
        prompts.removeAll { $0.isChatGPTQuestion }
        let position = prompts.prefix { $0.turnSeq != nil }.count
        prompts.insert(question, at: position)
        if flow.showsHUD, surface == .orb { surface = .sheet }
    }

    /// A draft that closing or quitting would lose.
    var hasDraft: Bool {
        isOpen && !isEnded && (!brief.sentences.isEmpty || flow.capture != .waiting || workspace.hasUnsentAnswer || workspace.hasStepNotes)
    }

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

    func loadHistory(from client: FatfishClient) {
        guard isOpen, !isEnded, !isLocalCopy, flow.capture == .waiting else { return }
        let generation = sessionGeneration
        historyTask?.cancel()
        historyTask = Task { [weak self] in
            guard let history = try? await InterviewHistory.read(from: client),
                !Task.isCancelled, let self, self.isActive(generation), !self.isEnded,
                self.flow.capture == .waiting else { return }
            self.suggestions = history.suggestions
            self.recentWork = history.recent
        }
    }

    private func clearHistory() {
        resetLiveQuestions(newSession: true)
        historyTask?.cancel()
        historyTask = nil
        suggestions = []
        recentWork = []
        dismissedQuestions.removeAll()
    }

    /// ⌃⌥⌘O. The window in front of everything but fatfish's own is the one offered for sharing.
    func open(recentWork: [Moment], attached: OnboardStart? = nil, priorTurns: [OnboardPoll.Turn] = []) {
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
            suggestions = SyntheticOnboardData.history.suggestions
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
            restoreAnswers(priorTurns)
            ensurePollTask(generation: generation)
        } else {
            starting = start(generation: generation)
        }
    }

    /// Opening a stopped link is strictly a review. Never create a draft,
    /// inspect the front window, start a recorder or offer to resume capture.
    func openReview(_ result: WalkthroughReview, for link: OnboardLink) {
        guard !isOpen, link.sessionID == result.sessionUuid, link.slug == result.slug else { return }
        sessionGeneration &+= 1
        isOpen = true
        isEnded = false
        draft = link
        client = client.bound(to: link)
        starting = Task { link.slug }
        flow.stop()
        brief = TaskBrief(title: "Task brief")
        prompts = OnboardPrompt.opening
        restoreAnswers(result.turns)
        applyReview(result)
        ensurePollTask(generation: sessionGeneration)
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
        guard !isLocalCopy else { return nil }
        if let slug = await starting?.value, isActive(generation) { return slug }
        guard isActive(generation) else { return nil }
        starting = start(generation: generation)
        guard let slug = await starting?.value, isActive(generation) else { return nil }
        return slug
    }

    /// A written interview need not be polling yet. If it disappears between
    /// answers, check its receipt just as a shared walkthrough would. Never make
    /// a replacement draft or silently retry those answers against another link.
    func checkClosedDraft(_ error: FatfishError, generation: UInt64) async -> Bool {
        guard error == .notFound || error == .refused(code: "draft_closed") else { return false }
        guard isActive(generation) else { return true }
        // A failed write is already inside a busy operation. Check its
        // receipt now, without letting background polls alter a pending save.
        await poll(generation: generation, checkingClosure: true)
        if isActive(generation), !isEnded, !isLocalCopy { ensurePollTask(generation: generation) }
        return true
    }

    /// Leaves `/onboard`, keeping nothing in the app.
    func close() {
        sessionGeneration &+= 1
        clearHistory()
        resetAnswers()
        workspace = OnboardViewState()
        starting?.cancel()
        starting = nil
        draft = nil
        review = nil
        pinnedReviewFrames.removeAll()
        proposal = nil
        stopCapturing()
        cancelSendQueue()
        if let oldRecorder = recorder {
            recorder = nil
            // Never drop/reap a live pipe child synchronously on @MainActor.
            Task.detached(priority: .utility) { _ = try? await oldRecorder.finish() }
        }
        isOpen = false
        isLocalCopy = false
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
        clearHistory()
        resetAnswers()
        workspace = OnboardViewState()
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
    @discardableResult
    func submit(_ text: String) -> Bool { submit(text, respondingTo: prompt) }

    /// The composer captures the question when typing starts. A later question must
    /// never acquire an answer meant for a different question (or a freeform note).
    @discardableResult
    func submit(_ text: String, respondingTo target: OnboardPrompt?, evidence: EvidenceFrame.ID? = nil) -> Bool {
        guard isOpen, !isEnded, !isBusy, acceptsAnswer(text) else { return false }
        let frame = target?.frameSeq.flatMap { review?.timestamp(for: $0) == nil ? nil : $0 }
        let liveFrame = target?.id.hasPrefix("live-") == true ? liveQuestions.evidenceTimestamp : nil
        let time = frame.flatMap { review?.timestamp(for: $0) } ?? (target == nil ? evidence : liveFrame)
        guard let sentence = write({ $0.add(text, to: target?.section ?? .notes, state: .confirmed, evidence: time) }) else { return false }
        queueAnswer(sentence, frame: frame, replyTo: target?.turnSeq)
        if let target {
            prompts.removeAll { $0.id == target.id || (!$0.isOrbQuestion && $0.section == target.section) }
        }
        return true
    }

    func acceptsAnswer(_ text: String) -> Bool {
        guard text.utf8.count <= TaskBrief.maxBriefBytes, !text.contains("\0") else {
            notice = .failed("Shorten this answer or remove unsupported characters.")
            return false
        }
        return true
    }

    /// Esc: the prompt goes, unanswered.
    func skipPrompt(_ id: OnboardPrompt.ID) {
        dismissedQuestions.insert(id)
        prompts.removeAll { $0.id == id }
    }

    func confirm(_ id: BriefSentence.ID) {
        if !isBusy, !isEnded, write({ $0.confirm(id) }) { queueAnswer(id) }
    }
    func redact(_ id: BriefSentence.ID) {
        if !isBusy, !isEnded, write({ $0.redact(id) }) { queueAnswer(id) }
    }
    func edit(_ id: BriefSentence.ID, text: String) {
        if !isBusy, !isEnded, acceptsAnswer(text), write({ $0.edit(id, text: text) }) { queueAnswer(id) }
    }

    /// Confirmed Task Brief v1 Markdown including active repo/branch anchors for direct agent handoff.
    var handoffMarkdown: String { proposal ?? brief.markdown(anchors: sessionAnchors) }

    /// Attaches a recent timeline moment directly into the live draft brief as a confirmed context sentence.
    func attachRecentMoment(_ moment: Moment) {
        guard isOpen, !isEnded, !isBusy, !isLocalCopy, flow.capture != .stopped,
            !attachedRecentIDs.contains(moment.id) else { return }
        if let id = write({ $0.seed(from: moment, asContext: true) }) {
            attachedRecentIDs.insert(moment.id)
            queueAnswer(id)
        }
    }

    /// Once the pipe has closed, edit the retained frame by its recorder sequence.
    @discardableResult
    func editRetainedFrame(_ seq: Int64, keep: Bool) -> Task<Void, Never>? {
        guard isOpen, !isEnded, !isBusy, proposal == nil, let id = review?.timestamp(for: seq) else { return nil }
        isBusy = true
        let generation = sessionGeneration
        return Task {
            defer { if isActive(generation) { isBusy = false } }
            guard isActive(generation) else { return }
            do {
                guard await flushAnswers(), isActive(generation) else { return }
                try await client.updateFrame(seq, keep: keep)
                guard isActive(generation) else { return }
                if keep {
                    pinnedReviewFrames.insert(seq)
                    _ = brief.pin(id)
                } else {
                    brief.remove(id)
                    thumbnails[id] = nil
                    detachAnswers(from: seq)
                    review = nil
                    let updated = try await client.review()
                    if isActive(generation) { applyReview(updated) }
                }
            } catch {
                if isActive(generation) { notice = .failed("Couldn’t update the walkthrough. Check the draft before saving.") }
            }
        }
    }

    func pin(_ id: EvidenceFrame.ID) {
        if flow.capture == .stopped {
            if let seq = review?.sequence(at: id) { editRetainedFrame(seq, keep: true) }
            return
        }
        guard brief.pin(id) else { return }
        send(.pin(tsMs: id, frameSeq: nil))
    }

    /// Takes a keyframe out of the draft and out of what the recorder holds.
    func remove(_ id: EvidenceFrame.ID) {
        if flow.capture == .stopped {
            if let seq = review?.sequence(at: id) { editRetainedFrame(seq, keep: false) }
            return
        }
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
        let generation = sessionGeneration
        defer { if isActive(generation) { isBusy = false } }
        notice = nil
        let drained = await finishRecording()
        guard isActive(generation) else { return }
        ensurePollTask(generation: generation)
        guard drained else {
            notice = .failed("Recording ended before all the steps could be saved.")
            return
        }
        await loadReview(generation: generation)
    }

    /// A written interview is useful by itself. End it without opening any capture devices.
    func reviewAnswers() async {
        guard isOpen, !isBusy, !isEnded, flow.capture == .waiting, !isStartingShare, !isStartingMic,
            recorder == nil, brief.canCommit else { return }
        isBusy = true
        let generation = sessionGeneration
        defer { if isActive(generation) { isBusy = false } }
        guard await flushAnswers(), brief.canCommit, isActive(generation) else { return }
        do {
            try await client.endInterview()
            guard isActive(generation) else { return }
            flow.stop()
            ensurePollTask(generation: generation)
            await loadReview(generation: generation)
        } catch {
            if await checkClosedDraft(error, generation: generation) { return }
            if isActive(generation) { notice = .failed("Couldn’t finish the interview. Your answers are still here.") }
        }
    }

    func retryReview() async {
        guard isOpen, !isBusy, !isEnded, flow.capture == .stopped, review == nil else { return }
        let generation = sessionGeneration
        isBusy = true
        defer { if isActive(generation) { isBusy = false } }
        await loadReview(generation: generation)
    }

    private func loadReview(generation: UInt64) async {
        guard await flushAnswers(), isActive(generation) else { return }
        do {
            var result = try await client.review()
            guard isActive(generation) else { return }
            if bindWalkthroughNotes(in: result) {
                guard await flushAnswers(), isActive(generation) else { return }
                result = try await client.review()
                guard isActive(generation) else { return }
            }
            applyReview(result)
        } catch {
            guard isActive(generation) else { return }
            notice = .failed("Couldn’t load the walkthrough. Your draft is still here.")
        }
    }

    private func applyReview(_ result: WalkthroughReview) {
        review = result
        historyTask?.cancel()
        suggestions = []
        recentWork = []
        workspace.reconcileNotes(with: result)
        pinnedReviewFrames = result.pinnedFrames
        proposal = nil
        if result.status == "ready_for_confirm", let text = result.proposal, TaskBrief.validateV1(text) == nil {
            proposal = text
        }
        // A re-review can remove the basis for a question. Keep real agent
        // turns first and preserve skips for this interview.
        prompts.removeAll { question in
            if question.isChatGPTQuestion, let frame = question.frameSeq {
                return result.timestamp(for: frame) == nil || !result.steps.contains { $0.includes(frame) }
            }
            return question.id.hasPrefix("local-") || question.id.hasPrefix("live-")
        }
        if proposal == nil {
            let followups = WalkthroughInterviewer.questions(for: result, brief: brief)
                .filter { !dismissedQuestions.contains($0.id) }
            let index = prompts.prefix { $0.isOrbQuestion }.count
            prompts.insert(contentsOf: followups, at: index)
        }
        // The recorder may have rejected or purged a preview after it was drawn.
        for frame in brief.evidence where result.sequence(at: frame.id) == nil {
            brief.remove(frame.id)
            thumbnails[frame.id] = nil
        }
    }

    // MARK: Committing

    /// Ask the writer to present the exact text and the retention terms.
    /// The user reviews the retained steps before this action becomes available.
    func commit() async -> Bool {
        guard isOpen, !isEnded, !isLocalCopy, !workspace.hasStepNotes, brief.canCommit || proposal != nil, !isBusy, !flow.showsHUD, !isStartingShare, !isStartingMic,
            flow.capture != .stopped || review != nil else { return false }
        isBusy = true
        let generation = sessionGeneration
        defer { if isActive(generation) { isBusy = false } }
        guard let slug = await session(generation: generation) else { return false }
        guard await flushAnswers(), isActive(generation), brief.canCommit || proposal != nil else { return false }
        let reviewed = handoffMarkdown
        let digest = OnboardClient.briefDigest(reviewed)
        do {
            if proposal == nil {
                _ = try await client.brief(reviewed, slug: slug)
                guard isActive(generation) else { return false }
            }
            _ = try await client.confirm(slug: slug, reviewing: reviewed, desktop: true)
        } catch {
            guard isActive(generation) else { return false }
            if case .refused(code: "confirmation_declined") = error { return false }
            if await checkClosedDraft(error, generation: generation) { return false }
            if case .refused(code: "tty_required") = error {
                ensurePollTask(generation: generation)
            }
            guard handoffMarkdown == reviewed else {
                notice = .failed("The brief changed. Review it again before saving.")
                return false
            }
            notice = OnboardNotice(error: error, command: "fatfish onboard confirm --slug \(slug) --session-id \(draft?.sessionID ?? "") --expect-sha256 \(digest)")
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
        if isLocalCopy { close(); return }
        isBusy = true
        let generation = sessionGeneration
        defer { if isActive(generation) { isBusy = false } }
        let wasRecording = flow.showsHUD
        if wasRecording { await finishRecording() }
        guard isActive(generation) else { return }
        guard let slug = await starting?.value, isActive(generation) else { return close() }
        do {
            _ = try await client.discard(slug: slug, desktop: true)
            guard isActive(generation) else { return }
            close()
        } catch {
            guard isActive(generation) else { return }
            let sessionID = draft?.sessionID ?? ""
            // Keep unsent text and evidence even if the native panel was dismissed.
            if wasRecording { await loadReview(generation: generation) }
            guard isActive(generation) else { return }
            if case .refused(code: "confirmation_declined") = error { return }
            notice = OnboardNotice(error: error, command: "fatfish onboard discard --slug \(slug) --session-id \(sessionID)")
        }
    }

    /// A missing draft could have expired or been removed. Keep human text
    /// recoverable without exposing a stale link, pictures or agent proposal.
    func keepLocalCopy(savedElsewhere: Bool = false) {
        sessionGeneration &+= 1
        clearHistory()
        resetAnswers()
        stopCapturing()
        starting?.cancel()
        starting = nil
        draft = nil
        initialGuess = nil
        attachedRecentIDs = []
        shareTarget = nil
        sharePID = nil
        review = nil
        proposal = nil
        pinnedReviewFrames.removeAll()
        thumbnails.removeAll()
        for frame in brief.evidence { brief.remove(frame.id) }
        for sentence in brief.sentences where sentence.state != .confirmed { brief.delete(sentence.id) }
        prompts.removeAll()
        workspace.recoverStepNotes()
        if let edit = workspace.edit, !brief.sentences.contains(where: { $0.id == edit.id }) {
            workspace.answer += (workspace.answer.isEmpty ? "" : "\n") + edit.text
            workspace.closeSentence()
        }
        workspace.answering = nil
        workspace.action = nil
        isStartingShare = false
        isStartingMic = false
        isBusy = false
        isLocalCopy = true
        notice = .failed(savedElsewhere
            ? "The brief was saved in Terminal. Copy your unfinished changes before closing."
            : "This link has expired or closed. You can still copy your brief.")
    }

    /// Only a confirmed journal status is proof that the brief was saved.
    func markFinishedFromTerminal() {
        if workspace.hasUnsentAnswer || workspace.hasStepNotes || workspace.edit != nil || !answerQueue.isEmpty {
            keepLocalCopy(savedElsewhere: true)
            return
        }
        clearHistory()
        resetAnswers()
        workspace = OnboardViewState()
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
