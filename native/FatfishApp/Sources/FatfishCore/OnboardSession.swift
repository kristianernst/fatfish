import Foundation

/// Where an `/onboard` capture stands. The app also checks privacy holds before lighting the edge.
public struct OnboardFlow: Hashable, Sendable {
    public enum Capture: Hashable, Sendable {
        /// Nothing is shared yet: the default until the person says go.
        case waiting
        case running
        case paused
        case stopped
    }

    public private(set) var capture = Capture.waiting
    /// The microphone is on and words are arriving.
    public var isListening = false
    /// The brief is being added to.
    public var isWriting = false

    public init() {}

    /// True only while capture is running and not paused.
    public var isCaptureActive: Bool { capture == .running }

    /// The floating orb is on the desktop from the first share until capture stops.
    public var showsHUD: Bool { capture == .running || capture == .paused }

    public var phase: OrbPhase {
        if capture == .paused { return .paused }
        return isWriting ? .writing : isListening ? .listening : .capturing
    }

    /// The person shared something. Does nothing once capture has stopped.
    public mutating func begin() {
        if capture == .waiting { capture = .running }
    }

    /// Returns the wire message that tells the recorder, or nil when there is nothing to pause.
    public mutating func togglePause() -> OnboardWireMessage? {
        switch capture {
        case .running:
            capture = .paused
            return .pause
        case .paused:
            capture = .running
            return .resume
        case .waiting, .stopped:
            return nil
        }
    }

    public mutating func stop() {
        capture = .stopped
        isListening = false
        isWriting = false
    }
}

/// One question for the person, answered or skipped, then gone.
public struct OnboardPrompt: Identifiable, Hashable, Sendable {
    public let id: String
    /// Where the answer goes in the brief.
    public let section: TaskBrief.Section
    public let text: String
    public let turnSeq: Int64?
    public let frameSeq: Int64?

    public var isChatGPTQuestion: Bool { id.hasPrefix("chatgpt-") }
    public var isOrbQuestion: Bool { turnSeq != nil || isChatGPTQuestion || id.hasPrefix("live-") }

    public init(id: String, section: TaskBrief.Section, text: String, turnSeq: Int64? = nil, frameSeq: Int64? = nil) {
        self.id = id
        self.section = section
        self.text = text
        self.turnSeq = turnSeq
        self.frameSeq = frameSeq
    }

    public init?(from turn: OnboardPoll.Turn) {
        guard turn.role == "agent", turn.seq > 0 else { return nil }
        self.init(id: "turn-\(turn.seq)", section: turn.question?.briefSection ?? .openQuestions,
            text: turn.text, turnSeq: turn.seq, frameSeq: turn.question?.frameSeq)
    }

    /// Ask about the picture in view without turning captured text into a
    /// question, implying that a click succeeded, or replacing an agent turn.
    public func about(_ step: WalkthroughReview.Step) -> Self {
        guard !isOrbQuestion, frameSeq == nil, let frame = step.reference else { return self }
        let question: String
        switch section {
        case .why where step.kind == "click":
            question = "Why is this click part of the task?"
        case .doneWhen where step.kind == "click":
            question = step.visibleStatus == "unchanged"
                ? "What did you expect to change after this click?"
                : "What should happen after this click?"
        case .doneWhen where step.visibleStatus == "diff" || step.visibleStatus == "cleared":
            question = "What should the agent check on this screen?"
        default: return self
        }
        return Self(id: id, section: section, text: question, frameSeq: frame)
    }

    /// Only a direct reply settles a structured question. Older free-form
    /// interviews have no reply IDs, so use their last human turn as a cutoff.
    public static func unanswered(in turns: [OnboardPoll.Turn]) -> [Self] {
        let replied = Set(turns.compactMap { $0.role == "human" ? $0.answer?.replyTo : nil })
        let legacy = turns.last { $0.role == "human" && $0.answer == nil }?.seq ?? 0
        return turns.filter { ($0.question != nil || $0.seq > legacy) && !replied.contains($0.seq) }.compactMap(Self.init(from:))
    }

    /// What `/onboard` asks when no agent is asking: one per section of the brief.
    public static let opening: [OnboardPrompt] = [
        OnboardPrompt(id: "goal", section: .goal, text: "What are you trying to get done?"),
        OnboardPrompt(id: "why", section: .why, text: "Why does it matter?"),
        OnboardPrompt(id: "done-when", section: .doneWhen, text: "How will you know it's done?"),
        OnboardPrompt(id: "do-not-touch", section: .doNotTouch, text: "Is there anything that must not change?"),
        OnboardPrompt(id: "open-questions", section: .openQuestions, text: "What is still undecided?"),
    ]
}

/// Something `/onboard` could not do, or left out, said calmly in one sentence.
public enum OnboardNotice: Hashable, Sendable {
    public enum Action: Hashable, Sendable {
        case openMicrophoneSettings, openScreenRecordingSettings, openAccessibilitySettings, quitAnyway

        public var label: String { self == .quitAnyway ? "Quit anyway" : "Open Settings" }
    }

    /// The microphone is denied, or no speech model is on this Mac: typing still works.
    case textOnly
    /// Screen Recording is off: clicks and focus are shared, pixels are not.
    case screenRecordingMissing
    /// Accessibility is off: nothing on screen is shared, since a password field could not be seen coming.
    case accessibilityMissing
    case secretDetected
    /// A temporary hold on an existing share, distinct from rejecting an answer.
    case privacyHold
    case notShareable(app: String)
    case paused
    /// The person asked to quit with a draft that was never committed.
    case draftLostOnQuit
    /// fatfish wants a person at a terminal for this step.
    case terminalNeeded(command: String)
    /// Anything else, as fatfish's own sentence.
    case failed(String)

    public var title: String {
        switch self {
        case .textOnly: "Text only"
        case .screenRecordingMissing: "Sharing clicks, not pixels"
        case .accessibilityMissing: "Allow Accessibility to share a window"
        case .secretDetected: CaptureOutcome.looksLikeSecret.sentence
        case .privacyHold: "Capture paused for privacy"
        case .notShareable: "Not shareable"
        case .paused: "Paused"
        case .draftLostOnQuit: "Quitting drops this draft"
        case .terminalNeeded: "Finish in a terminal"
        case .failed(let sentence): sentence
        }
    }

    public var detail: String? {
        switch self {
        case .textOnly: "The microphone is off for fatfish. Type what you would have said."
        case .screenRecordingMissing: "Screen Recording is off, so fatfish follows what you click and focus without pictures."
        case .accessibilityMissing: "fatfish uses it to look away when a password field has the focus. Until then you can talk or type."
        case .secretDetected: "That content was left out of the brief."
        case .privacyHold: "Capture resumes automatically when the privacy check passes."
        case .notShareable(let app): "This window in \(app) can’t be shared."
        case .paused: "Nothing is captured until you resume."
        case .draftLostOnQuit: "Save the brief first or quit and lose the draft in this window."
        case .terminalNeeded(let command): command
        case .failed: nil
        }
    }

    public var action: Action? {
        switch self {
        case .textOnly: .openMicrophoneSettings
        case .screenRecordingMissing: .openScreenRecordingSettings
        case .accessibilityMissing: .openAccessibilitySettings
        case .draftLostOnQuit: .quitAnyway
        default: nil
        }
    }

    /// What a refusal means for the person. `command` is the step fatfish wants typed in a terminal.
    public init(error: FatfishError, command: String) {
        self = switch error {
        case .refused(code: "tty_required"), .refused(code: "session_not_active"): .terminalNeeded(command: command)
        case .refused(code: "secret_detected"): .secretDetected
        default: .failed(error.sentence)
        }
    }
}

/// Whether what is in front may be captured right now. Layer 1 of WindowExclusion, asked each time
/// the front app, its window or its focus changes.
public enum ShareGate: Hashable, Sendable {
    case open
    case blocked(TaintReason, app: String)

    /// `windowTitle` is nil or blank when it could not be read. A browser whose title is unknown
    /// is held back: its window cannot be shown not to be private or an auth prompt.
    public init(app: AppIdentity, windowTitle: String?, secureFieldFocused: Bool) {
        let trimmedTitle = windowTitle?.trimmingCharacters(in: .whitespacesAndNewlines)
        if secureFieldFocused {
            self = .blocked(.secureField, app: app.name)
        } else if WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
            self = .blocked(.excludedApp, app: app.name)
        } else if let title = trimmedTitle, !title.isEmpty {
            switch WindowExclusion.checkWindowTitle(title, bundleID: app.bundleID, appName: app.name) {
            case .privateWindow: self = .blocked(.privateWindow, app: app.name)
            case .excludedApp: self = .blocked(.excludedApp, app: app.name)
            case nil: self = .open
            }
        } else {
            self = WindowExclusion.isBrowser(bundleID: app.bundleID, appName: app.name) ? .blocked(.privateWindow, app: app.name) : .open
        }
    }

    public var isOpen: Bool { self == .open }

    /// What the person is told while the gate is shut.
    public var notice: OnboardNotice? {
        switch self {
        case .open: nil
        case .blocked: .privacyHold
        }
    }
}
