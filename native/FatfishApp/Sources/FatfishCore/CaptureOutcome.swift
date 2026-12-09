/// What one capture did. A person reads `sentence`; nothing here carries a result code.
public enum CaptureOutcome: Hashable, Sendable {
    /// In the journal. `id` is missing only while an identical capture is still being written.
    case saved(id: String?, app: String, hasImage: Bool, imageDropped: String? = nil, nearDuplicateOf: String? = nil)
    case emptyWindow
    case looksLikeSecret
    case excludedApp(name: String)
    case captureOff
    case capturePaused
    case permissionNeeded
    case notInstalled
    /// Anything else, as a sentence for the person.
    case failed(String)

    public var isStored: Bool {
        if case .saved = self { true } else { false }
    }

    public var imageDropped: String? {
        if case .saved(_, _, _, let reason, _) = self { reason } else { nil }
    }

    public var nearDuplicateOf: String? {
        if case .saved(_, _, _, _, let id) = self { id } else { nil }
    }

    public var sentence: String {
        switch self {
        case .saved(_, _, false, .some("ocr_required"), _): "Saved text only"
        case .saved(_, _, false, .some, _): "Saved text only"
        case .saved: "Saved"
        case .emptyWindow: "No text in this window"
        case .looksLikeSecret: "Left out: it looked like a secret"
        case .excludedApp(let name): "fatfish never captures \(name)"
        case .captureOff: "Capture is off. Turn it on in Settings."
        case .capturePaused: "Capture is paused. Resume it in Settings."
        case .permissionNeeded: "Allow Accessibility to capture windows"
        case .notInstalled: FatfishError.notInstalled.sentence
        case .failed(let sentence): sentence
        }
    }

    /// Only what is stored can be taken back.
    public var actions: [AppshotAction] {
        switch self {
        case .saved(.some, _, _, _, _): [.undo]
        case .permissionNeeded: [.openSettings]
        default: []
        }
    }
}

public enum AppshotAction: String, Hashable, Sendable {
    case undo = "Undo"
    case openSettings = "Open Settings"
}

/// Why `fatfish` did not answer. A person reads `sentence`.
public enum FatfishError: Error, Hashable, Sendable {
    /// No `fatfish` at ~/.local/bin.
    case notInstalled
    /// Brand-new machine with no key or journal yet (`not_initialized`).
    case notInitialized
    /// Existing setup whose key or journal can't be opened (permissions, missing file, mismatch).
    case journalUnavailable
    /// Another fatfish is writing. Worth trying again.
    case busy
    /// This `fatfish` doesn't take that command or option.
    case usage
    case notFound
    case sourceOff
    case sourcePaused
    /// Any other refusal. The code is for tests and logs, never for a person.
    case refused(code: String)
    /// A reply that isn't what the protocol says.
    case unreadable

    public var sentence: String {
        switch self {
        case .notInstalled: "fatfish isn't installed yet"
        case .notInitialized: "fatfish isn't set up on this Mac yet"
        case .journalUnavailable: "fatfish couldn't open the journal"
        case .busy: "Another fatfish is finishing a write. Try again in a moment."
        case .notFound: "That item is no longer in the journal"
        case .sourceOff: CaptureOutcome.captureOff.sentence
        case .sourcePaused: CaptureOutcome.capturePaused.sentence
        case .usage: "This version of fatfish can't do that"
        case .refused, .unreadable: "fatfish couldn't do that"
        }
    }
}
