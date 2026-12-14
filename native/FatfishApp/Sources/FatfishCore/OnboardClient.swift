import CryptoKit
import Foundation

/// Outcome of sending one line to `fatfish onboard record`.
public enum OnboardSendResult: Hashable, Sendable {
    /// Line written completely to the recorder's pipe.
    case sent
    /// Message itself was refused or unencodable (e.g. keystroke or oversized frame). Pipe is still healthy.
    case dropped
    /// Pipe is closed, timed out, cancelled, or broken; no further writes should be attempted.
    case broken
}

/// The long-lived `fatfish onboard record` pipe: what capture writes to.
public protocol OnboardRecorder: Sendable {
    func send(_ message: OnboardWireMessage) async -> OnboardSendResult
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
/// A bound Mac save can request a native review owned by the journal writer.
/// A plain pipe never grants approval. Older CLIs offer the terminal fallback.
public actor OnboardClient {
    private let backend: any FatfishBackend
    private let draft: OnboardLink?

    public init(backend: any FatfishBackend, draft: OnboardLink? = nil) {
        self.backend = backend
        self.draft = draft
    }

    public nonisolated func bound(to draft: OnboardLink) -> OnboardClient {
        OnboardClient(backend: backend, draft: draft)
    }

    public func attach() async throws(FatfishError) -> OnboardStart {
        guard let draft else { throw .usage }
        let start: OnboardStart = try await run(["onboard", "attach", "--slug", draft.slug], slug: draft.slug)
        guard start.slug == draft.slug, start.sessionUuid == draft.sessionID else { throw .unreadable }
        return start
    }

    public func review() async throws(FatfishError) -> WalkthroughReview {
        guard let draft else { throw .usage }
        let result: WalkthroughReview = try await run(["onboard", "review", "--slug", draft.slug], slug: draft.slug)
        guard result.sessionUuid == draft.sessionID, result.slug == draft.slug,
            result.status == "stopped" || result.status == "ready_for_confirm" else { throw .unreadable }
        return result
    }

    public func savedTasks() async throws(FatfishError) -> [SavedTaskEntry] {
        struct Reply: Decodable { let tasks: [SavedTaskEntry] }
        let reply: Reply = try await run(["onboard", "saved"])
        guard reply.tasks.count <= 12, Set(reply.tasks.map(\.id)).count == reply.tasks.count else { throw .unreadable }
        return reply.tasks
    }

    public func savedTask() async throws(FatfishError) -> SavedTask {
        guard let draft else { throw .usage }
        let result: SavedTask = try await run(["onboard", "review", "--slug", draft.slug], slug: draft.slug)
        guard result.link == draft else { throw .unreadable }
        return result
    }

    public func savedPicture(_ frame: SavedTask.Frame) async throws(FatfishError) -> Data {
        struct Reply: Decodable {
            let sessionUuid, status: String
            let seq: Int64
            let width, height: Int
            let png: Data
        }
        guard let draft, frame.seq > 0 else { throw .usage }
        let result: Reply = try await run(["onboard", "preview", "--slug", draft.slug, "--frame", String(frame.seq)], slug: draft.slug)
        guard result.status == "committed", result.sessionUuid == draft.sessionID,
              frame.seq == result.seq, frame.width == result.width, frame.height == result.height,
              result.png.count <= 4 * 1_024 * 1_024,
              result.png.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]) else { throw .unreadable }
        return result.png
    }

    public func endInterview() async throws(FatfishError) {
        struct Reply: Decodable {
            let slug: String
            let status: String
        }
        guard let draft else { throw .usage }
        let reply: Reply = try await run(["onboard", "stop", "--slug", draft.slug, "--if-waiting"], slug: draft.slug)
        guard reply.slug == draft.slug, reply.status == "stopped" else { throw .unreadable }
    }

    /// Fetch pixels only for a retained, selected frame. Never export to disk or
    /// mark a picture as an agent citation merely because the user viewed it.
    public func preview(_ seq: Int64, at timestamp: Int64) async throws(FatfishError) -> Data {
        struct Reply: Decodable {
            let sessionUuid: String
            let seq: Int64
            let tsMs: Int64
            let png: Data
        }
        guard let draft, seq > 0 else { throw .usage }
        let result: Reply = try await run(["onboard", "preview", "--slug", draft.slug, "--frame", String(seq)], slug: draft.slug)
        guard result.sessionUuid == draft.sessionID, result.seq == seq, result.tsMs == timestamp,
            result.png.count <= 4 * 1024 * 1024,
            result.png.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) else { throw .unreadable }
        return result.png
    }

    /// Keep a person's answer in sync with what an agent reads from the link.
    /// Passing nil redacts the prior turn. Freeform text only travels on stdin.
    public func saveAnswer(_ answer: OnboardAnswer, text: String?) async throws(FatfishError) {
        struct Reply: Decodable {
            let sessionUuid: String
            let answerId: UUID
            let seq: Int64?
        }
        guard let draft else { throw .usage }
        var args = ["onboard", "answer", "--slug", draft.slug, "--answer-id", answer.id.uuidString.lowercased()]
        var input: Data?
        if let text {
            guard let clean = OnboardWireMessage.clean(text), clean.utf8.count <= TaskBrief.maxBriefBytes,
                answer.briefSection != nil else { throw .usage }
            args += ["--section", answer.section, "--stdin"]
            if let seq = answer.frameSeq { args += ["--frame", String(seq)] }
            if let seq = answer.replyTo { args += ["--reply-to", String(seq)] }
            input = Data(clean.utf8)
        } else {
            args += ["--remove"]
        }
        let result: Reply = try await run(args, slug: draft.slug, stdin: input)
        guard result.sessionUuid == draft.sessionID, result.answerId == answer.id,
            (text == nil) == (result.seq == nil) else { throw .unreadable }
    }

    public func updateFrame(_ seq: Int64, keep: Bool) async throws(FatfishError) {
        guard let draft else { throw .usage }
        let _: OnboardBriefSaved = try await run(["onboard", keep ? "pin" : "omit", "--slug", draft.slug, "--frame", String(seq)], slug: draft.slug)
    }

    public func start(mode: OnboardMode = .walkthrough) async throws(FatfishError) -> OnboardStart {
        try await run(["onboard", "start", "--mode", mode.rawValue])
    }

    public func sessionStatus() async throws(FatfishError) -> OnboardSessionStatus {
        try await run(["session", "status"])
    }

    public func poll(slug: String, after cursor: Int64 = 0) async throws(FatfishError) -> OnboardPoll {
        let options = draft == nil ? [] : ["--turns-only"]
        return try await run(["onboard", "poll", "--slug", slug, "--after-seq", "\(cursor)"] + options, slug: slug)
    }

    /// What the person typed, as their turn. Travels on stdin so freeform text and accidental
    /// secrets never appear in child argv (`ps` / `KERN_PROCARGS2`).
    public func say(_ text: String, slug: String) async throws(FatfishError) -> OnboardSay {
        guard let text = OnboardWireMessage.clean(text) else { throw .usage }
        return try await run(["onboard", "say", "--slug", slug, "--role", "human", "--stdin"], slug: slug, stdin: Data(text.utf8))
    }

    /// Saves the draft brief. It travels on stdin, never as an argument.
    public func brief(_ markdown: String, slug: String) async throws(FatfishError) -> OnboardBriefSaved {
        try await run(["onboard", "brief", "--slug", slug, "--stdin"], slug: slug, stdin: Data(String(decoding: markdown.utf8, as: UTF8.self).utf8))
    }

    /// The CLI stores the trimmed UTF-8 bytes. Bind the terminal command to
    /// those exact bytes even when another agent is editing this same draft.
    public nonisolated static func briefDigest(_ markdown: String) -> String {
        let canonical = markdown.trimmingCharacters(in: .whitespacesAndNewlines)
        return SHA256.hash(data: Data(canonical.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    public func confirm(slug: String, reviewing markdown: String? = nil, desktop: Bool = false) async throws(FatfishError) -> OnboardConfirm {
        var command = ["onboard", "confirm", "--slug", slug]
        if desktop {
            guard draft != nil, let markdown, TaskBrief.validateV1(markdown) == nil else { throw .usage }
            command.append("--desktop")
        }
        if let markdown { command += ["--expect-sha256", Self.briefDigest(markdown)] }
        return try await run(command, slug: slug)
    }

    public func discard(slug: String, desktop: Bool = false) async throws(FatfishError) -> OnboardDiscard {
        guard !desktop || draft != nil else { throw .usage }
        return try await run(["onboard", "discard", "--slug", slug] + (desktop ? ["--desktop"] : []), slug: slug)
    }

    /// mod.rs validate_slug: lowercase letters, digits, `-` and `_`, 64 at most, not starting with a mark.
    public static func isValidSlug(_ slug: String) -> Bool {
        let bytes = Array(slug.utf8)
        guard let first = bytes.first, bytes.count <= 64, first != UInt8(ascii: "-"), first != UInt8(ascii: "_") else { return false }
        return bytes.allSatisfy { (0x61...0x7A).contains($0) || (0x30...0x39).contains($0) || $0 == 0x2D || $0 == 0x5F }
    }

    private func run<R: Decodable>(_ arguments: [String], slug: String? = nil, stdin: Data? = nil) async throws(FatfishError) -> R {
        if let slug, !Self.isValidSlug(slug) { throw .usage }
        var command = arguments
        if let draft, let slug {
            guard slug == draft.slug else { throw .usage }
            command += ["--session-id", draft.sessionID]
        }
        do {
            return try RPCCodec.result(R.self, stdout: try await backend.run(command + ["--json"], stdin: stdin))
        } catch .usage where arguments.contains("--desktop") {
            // A pre-desktop engine rejects the flag. Keep the existing, digest-bound
            // Terminal path available. Never retry a write without human review.
            throw .refused(code: "tty_required")
        }
    }
}
