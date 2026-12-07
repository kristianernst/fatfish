import Foundation

/// What one capture did. The only place a CLI reply code is compared as a string is `init(cliReply:)`.
public enum CaptureOutcome: Hashable, Sendable {
    case saved
    case noText
    case looksLikeSecret
    case excludedApp
    case permissionNeeded
    case failed(String)

    /// The first stdout line of `fatfish capture`, which is JSON whenever stdout is not a terminal:
    /// `{"v":1,"line":1,"status":"ok","id":"…"}` or `{"v":1,"line":1,"status":"rejected","code":"secret_detected"}`.
    /// `excludedApp` and `permissionNeeded` never come from the CLI: the app decides them before it runs one.
    public init(cliReply line: Data) {
        struct Reply: Decodable {
            let status: String
            let code: String?
        }
        guard let reply = try? JSONDecoder().decode(Reply.self, from: line) else {
            self = .failed("unreadable_reply")
            return
        }
        self = switch (reply.status, reply.code) {
        // A dup is already in the journal.
        case ("ok", _), ("dup", _): .saved
        case (_, "empty_text"): .noText
        case (_, "secret_detected"): .looksLikeSecret
        case (_, let code?): .failed(code)
        default: .failed(reply.status)
        }
    }

    public var isStored: Bool { self == .saved }

    /// What the HUD says, in sentence case.
    public var title: String {
        switch self {
        case .saved: "Saved"
        case .noText: "No text in this window"
        case .looksLikeSecret: "Looks like a secret"
        case .excludedApp: "Excluded app"
        case .permissionNeeded: "Permission needed"
        case .failed: "Not saved"
        }
    }

    /// Only a stored capture can be taken back or masked.
    public var actions: [AppshotAction] { isStored ? [.undo, .mask] : [] }
}

public enum AppshotAction: String, Hashable, Sendable, CaseIterable {
    case undo = "Undo"
    case mask = "Mask"
}
