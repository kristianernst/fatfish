import Foundation

/// Where an `/onboard` capture stands. The screen's edge glows on `isCaptureActive` and nothing
/// else; `phase` is only what the orb shows.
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

    public init(id: String, section: TaskBrief.Section, text: String) {
        self.id = id
        self.section = section
        self.text = text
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
        case .secretDetected: "Nothing from that moment was kept."
        case .notShareable(let app): "fatfish never captures \(app)."
        case .paused: "Nothing is captured until you resume."
        case .draftLostOnQuit: "It has not been committed. Commit it, or quit and lose it."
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
        case .blocked(.secureField, _): .secretDetected
        case .blocked(_, let app): .notShareable(app: app)
        }
    }
}
