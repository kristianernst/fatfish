import Foundation

/// The long-lived `fatfish onboard record` pipe: what capture writes to.
public protocol OnboardRecorder: Sendable {
    /// False when the recorder is gone, or did not take the line in time.
    func send(_ message: OnboardWireMessage) async -> Bool
    /// Sends `stop`, closes the pipe and says what the recorder counted. A refusal is thrown:
    /// `session_not_active` when no person started a capture session.
    func finish() async throws(FatfishError) -> OnboardRecordStats
}

public enum OnboardMode: String, Hashable, Sendable {
    case walkthrough, interview
}

/// `fatfish onboard …` and `fatfish session …`, one run each, through a backend. It never opens
/// hot.db, journal.db or the key, and it starts no capture: `start` only makes a session that waits
/// for the person.
///
/// `confirm`, `discard` and `fatfish session start` ask for a human terminal (onboard.rs
/// require_human_tty). Run from an app they are refused with `tty_required`, which a caller shows
/// as `OnboardNotice.terminalNeeded`.
public actor OnboardClient {
    private let backend: any FatfishBackend

    public init(backend: any FatfishBackend) {
        self.backend = backend
    }

    public func start(mode: OnboardMode = .walkthrough) async throws(FatfishError) -> OnboardStart {
        try await run(["onboard", "start", "--mode", mode.rawValue])
    }

    public func sessionStatus() async throws(FatfishError) -> OnboardSessionStatus {
        try await run(["session", "status"])
    }

    public func poll(slug: String, after cursor: Int64 = 0) async throws(FatfishError) -> OnboardPoll {
        try await run(["onboard", "poll", "--slug", slug, "--after-seq", "\(cursor)"], slug: slug)
    }

    /// What the person typed, as their turn. onboard.rs takes the text as an argument only.
    public func say(_ text: String, slug: String) async throws(FatfishError) -> OnboardSay {
        guard let text = OnboardWireMessage.clean(text) else { throw .usage }
        return try await run(["onboard", "say", "--slug", slug, "--role", "human", "--text", text], slug: slug)
    }

    /// The same turn, handed straight to an agent waiting on `onboard turn --listen`.
    public func turn(_ text: String, slug: String) async throws(FatfishError) -> OnboardTurn {
        guard let text = OnboardWireMessage.clean(text) else { throw .usage }
        return try await run(["onboard", "turn", "--slug", slug, "--role", "human", "--send", text], slug: slug)
    }

    public func stop(slug: String) async throws(FatfishError) -> OnboardStop {
        try await run(["onboard", "stop", "--slug", slug], slug: slug)
    }

    /// Saves the draft brief. It travels on stdin, never as an argument.
    public func brief(_ markdown: String, slug: String) async throws(FatfishError) -> OnboardBriefSaved {
        try await run(["onboard", "brief", "--slug", slug, "--stdin"], slug: slug, stdin: Data(String(decoding: markdown.utf8, as: UTF8.self).utf8))
    }

    public func confirm(slug: String) async throws(FatfishError) -> OnboardConfirm {
        try await run(["onboard", "confirm", "--slug", slug], slug: slug)
    }

    public func discard(slug: String) async throws(FatfishError) -> OnboardDiscard {
        try await run(["onboard", "discard", "--slug", slug], slug: slug)
    }

    public func show(slug: String) async throws(FatfishError) -> OnboardShow {
        try await run(["onboard", "show", "--slug", slug], slug: slug)
    }

    /// mod.rs validate_slug: lowercase letters, digits, `-` and `_`, 64 at most, not starting with a mark.
    public static func isValidSlug(_ slug: String) -> Bool {
        let bytes = Array(slug.utf8)
        guard let first = bytes.first, bytes.count <= 64, first != UInt8(ascii: "-"), first != UInt8(ascii: "_") else { return false }
        return bytes.allSatisfy { (0x61...0x7A).contains($0) || (0x30...0x39).contains($0) || $0 == 0x2D || $0 == 0x5F }
    }

    private func run<R: Decodable>(_ arguments: [String], slug: String? = nil, stdin: Data? = nil) async throws(FatfishError) -> R {
        if let slug, !Self.isValidSlug(slug) { throw .usage }
        return try RPCCodec.result(R.self, stdout: try await backend.run(arguments + ["--json"], stdin: stdin))
    }
}
