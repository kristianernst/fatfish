import Foundation

/// A made-up `/onboard` walkthrough for `--synthetic`, the plates and the tests, on the same
/// invented work as SyntheticFatfishData. Nothing here was captured or heard.
public enum SyntheticOnboardData {
    public static let sessionID = "5d02c11e-0000-4000-8000-000000000033"
    public static let slug = "payment-step-5d02c1"
    static let startMs = Int64(SyntheticFatfishData.now.timeIntervalSince1970 * 1000)

    /// The window in front when `/onboard` opens.
    public static let shareTarget = AppIdentity(name: "Design", bundleID: "example.design")

    public static let frames = [
        EvidenceFrame(tsMs: startMs + 4_000, app: "Design", windowTitle: "Checkout redesign — payment step"),
        EvidenceFrame(tsMs: startMs + 21_000, app: "Browser", windowTitle: "RFC 0042: Brief objects"),
        EvidenceFrame(tsMs: startMs + 38_000, app: "Design", windowTitle: "Checkout redesign — shipping step"),
        EvidenceFrame(tsMs: startMs + 52_000, app: "Design", windowTitle: "Checkout redesign — payment step"),
    ]

    /// What each frame shows. The made-up recorder keeps no pixels, so the app draws them.
    public static let pictures: [EvidenceFrame.ID: SyntheticFatfishData.Picture] = [
        frames[0].id: .paymentForm, frames[1].id: .document, frames[2].id: .shippingForm, frames[3].id: .paymentForm,
    ]

    /// The brief part-way through: some of it the person's, some of it still a guess, one sentence
    /// taken out. The first frame is pinned.
    public static let brief: TaskBrief = {
        var brief = TaskBrief(
            title: "Checkout payment step",
            sentences: [
                BriefSentence(id: "s1", section: .goal, text: "Move Apple Pay above the card form on the payment step.", state: .confirmed),
                BriefSentence(
                    id: "s2", section: .goal, text: "Raise the CVC hint to secondary ink and keep it under the field.", state: .inferred,
                    evidence: frames[0].id),
                BriefSentence(
                    id: "s3", section: .why, text: "A buyer who has a wallet should never scroll past fields they will not fill.", state: .confirmed,
                    evidence: frames[1].id),
                BriefSentence(id: "s4", section: .doneWhen, text: "The payment step matches the artboard at desktop width.", state: .inferred, evidence: frames[3].id),
                BriefSentence(id: "s5", section: .doneWhen, text: "The checkout tests pass.", state: .confirmed),
                BriefSentence(id: "s6", section: .doNotTouch, text: "The shipping step: it shipped yesterday.", state: .confirmed, evidence: frames[2].id),
                BriefSentence(id: "s7", section: .doNotTouch, text: "The order summary on the right.", state: .redacted),
                BriefSentence(id: "s8", section: .openQuestions, text: "Does the hint stay once the CVC is valid?", state: .inferred, evidence: frames[3].id),
            ],
            evidence: frames)
        brief.pin(frames[0].id)
        return brief
    }()

    /// The questions still waiting once the brief above has a goal and a reason.
    public static let prompts = Array(OnboardPrompt.opening.dropFirst(2))

    /// A 1 x 1 PNG: the made-up screen.
    static let pixel = Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")!

    /// What capture writes to the recorder for the walkthrough above: a frame per keyframe, the
    /// click that led to it, and a few spoken words.
    public static let walkthrough: [OnboardWireMessage] = frames.flatMap { evidence -> [OnboardWireMessage] in
        var frame = OnboardWireMessage.Frame(tsMs: evidence.tsMs, png: pixel)
        frame.trigger = "click"
        frame.app = evidence.app
        frame.windowTitle = evidence.windowTitle
        frame.forceKeep = true
        var click = OnboardWireMessage.Event(tsMs: evidence.tsMs - 200, kind: "click")
        click.app = evidence.app
        click.x = 412
        click.y = 288
        return [.event(click), .frame(frame)]
    } + ["Apple", "Pay", "goes", "above", "the", "card", "form"].enumerated().map { index, word in
        .transcriptWord(
            startMs: startMs + 5_000 + Int64(index) * 320, endMs: startMs + 5_300 + Int64(index) * 320, word: word, confidence: 0.92, pass: 2)
    }
}

/// A made-up `fatfish` that also answers `onboard` and `session`, in the shapes onboard.rs prints,
/// and takes the lines `onboard record` reads by record.rs's rules: a key press is refused, a
/// pause drops what follows, a taint throws its window away. Everything else goes to a
/// SyntheticBackend. It keeps every frame it is sent: the real recorder's visual detector is not
/// stood in for.
///
/// `atTerminal: false` is what an app meets today: no person started a capture session, and
/// `confirm` and `discard` are refused with `tty_required`.
public actor SyntheticOnboardBackend: FatfishBackend {
    private struct Stored<Value> {
        let seq: Int64
        var value: Value
    }

    private struct Session {
        let slug: String
        let mode: String
        var status = "waiting_for_person"
        var paused = false
        var stopped = false
        var seq: Int64 = 0
        var frames: [Stored<OnboardWireMessage.Frame>] = []
        var events: [Stored<OnboardWireMessage.Event>] = []
        var words: [Stored<(startMs: Int64, endMs: Int64, word: String, confidence: Double, pass: Int)>] = []
        var turns: [Stored<(role: String, text: String)>] = []
        var draft = ""
        var linesRead = 0
        var keystrokeRejects = 0
        var secretDrops = 0
        var taintEvents = 0
        var pausedDrops = 0

        mutating func next() -> Int64 {
            seq += 1
            return seq
        }

        mutating func taint(from start: Int64, to end: Int64) {
            frames.removeAll { (start...end).contains($0.value.tsMs) }
            events.removeAll { (start...end).contains($0.value.tsMs) }
            words.removeAll { $0.value.endMs >= start && $0.value.startMs <= end }
        }
    }

    private let journal: SyntheticBackend
    private let atTerminal: Bool
    private var session: Session?
    private var committed: [String: (mode: String, brief: String)] = [:]

    public init(journal: SyntheticBackend = SyntheticBackend(), atTerminal: Bool = true) {
        self.journal = journal
        self.atTerminal = atTerminal
    }

    public func rpc(_ line: Data, id: Int) async -> Data {
        await journal.rpc(line, id: id)
    }

    func committedBrief(for slug: String) -> String? {
        committed[slug]?.brief
    }

    func recordedFrames() -> [OnboardWireMessage.Frame] { session?.frames.map(\.value) ?? [] }
    func recordedEvents() -> [OnboardWireMessage.Event] { session?.events.map(\.value) ?? [] }
    func recordedWords() -> [String] { session?.words.map(\.value.word) ?? [] }
    func sessionPaused() -> Bool { session?.paused ?? false }

    public func run(_ arguments: [String], stdin: Data?) async -> Data {
        func value(_ flag: String) -> String? {
            arguments.firstIndex(of: flag).flatMap { $0 + 1 < arguments.count ? arguments[$0 + 1] : nil }
        }
        switch (arguments.first, arguments.dropFirst().first) {
        case ("session", "status"):
            return Self.line(["active": atTerminal, "paused": false])
        case ("onboard", "start"), ("onboard", "attach"):
            if arguments[1] == "start" {
                session = Session(slug: SyntheticOnboardData.slug, mode: value("--mode") ?? "walkthrough")
            } else if session?.slug != value("--slug") || value("--session-id") != SyntheticOnboardData.sessionID {
                return Self.refusal("not_found")
            }
            return Self.line([
                "slug": SyntheticOnboardData.slug, "session_uuid": SyntheticOnboardData.sessionID,
                "initial_guess": [
                    "repo": "checkout-web", "branch": "payment-step",
                    "dirty_files": ["M src/PaymentForm.tsx", "M src/CvcHint.tsx"],
                ] as [String: Any],
            ])
        case ("onboard", let command?):
            guard var open = session, open.slug == value("--slug") else { return Self.refusal("not_found") }
            defer { if session != nil { session = open } }
            return onboard(command, &open, arguments: arguments, value: value, stdin: stdin)
        default:
            return await journal.run(arguments, stdin: stdin)
        }
    }

    private func onboard(_ command: String, _ open: inout Session, arguments: [String], value: (String) -> String?, stdin: Data?) -> Data {
        switch command {
        case "pin", "omit":
            guard let seq = value("--frame").flatMap(Int64.init), let index = open.frames.firstIndex(where: { $0.seq == seq }) else {
                return Self.refusal("not_found")
            }
            if command == "pin" {
                open.frames[index].value.userPinned = true
            } else {
                open.frames.remove(at: index)
            }
            return Self.line(["slug": open.slug])
        case "review":
            guard open.stopped else { return Self.refusal("review_unavailable") }
            let refs = open.frames.map { [$0.value.tsMs, $0.seq] }
            return Self.line(["frame_refs": refs, "steps": [[
                "scene": 1, "observation": "Clicked in Design — Checkout payment step",
                "visible": "Apple Pay · Pay by card", "spoken": "Apple Pay goes above the card form", "after_frame": 2,
            ] as [String: Any]]])
        case "poll":
            let after = value("--after-seq").flatMap { Int64($0) } ?? 0
            return Self.line([
                "cursor": open.seq, "status": open.status,
                "turns": open.turns.filter { $0.seq > after }.map { stored -> [String: Any] in
                    ["seq": stored.seq, "role": stored.value.role, "text": stored.value.text]
                },
            ])
        case "say":
            let rawText: String? = arguments.contains("--stdin")
                ? stdin.map { String(decoding: $0, as: UTF8.self) }
                : value("--text")
            guard let text = rawText?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return Self.refusal("usage") }
            if Self.looksSecret(text) { return Self.refusal("secret_detected") }
            let role = value("--role") ?? "agent"
            let seq = open.next()
            open.turns.append(Stored(seq: seq, value: (role, text)))
            return Self.line(["seq": seq])
        case "brief":
            let text = String(decoding: stdin ?? Data(), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            if Self.looksSecret(text) { return Self.refusal("secret_detected") }
            if TaskBrief.validateV1(text) != nil { return Self.refusal("invalid_brief") }
            open.draft = text
            return Self.line(["slug": open.slug])
        case "confirm":
            guard atTerminal else { return Self.refusal("tty_required") }
            guard !open.draft.isEmpty else { return Self.refusal("rejected") }
            committed[open.slug] = (open.mode, open.draft)
            session = nil
            return Self.line(["receipt": ["brief_item_id": "onboard-\(open.slug)"]])
        case "discard":
            guard atTerminal else { return Self.refusal("tty_required") }
            session = nil
            return Self.line(["slug": open.slug])
        default:
            return Self.refusal("usage")
        }
    }

    /// The pipe `onboard record` reads, for this session. It is the app's only way to store capture.
    public nonisolated func recorder() -> any OnboardRecorder { Recorder(backend: self) }

    private struct Recorder: OnboardRecorder {
        let backend: SyntheticOnboardBackend

        func send(_ message: OnboardWireMessage) async -> OnboardSendResult {
            guard message.line() != nil else { return .dropped }
            return await backend.record(message) ? .sent : .broken
        }

        func finish() async throws(FatfishError) -> OnboardRecordStats {
            _ = await send(.stop(tsMs: nil))
            guard let stats = await backend.recorded() else { throw .refused(code: "session_not_active") }
            return stats
        }
    }

    /// One message, as record.rs's process_line takes it. False when nothing is reading.
    func record(_ message: OnboardWireMessage) -> Bool {
        guard atTerminal, var open = session, !open.stopped else { return false }
        defer { session = open }
        open.linesRead += 1
        switch message {
        case .pause:
            open.paused = true
            open.status = "paused"
        case .resume:
            open.paused = false
            open.status = "active"
        case .stop:
            open.stopped = true
            open.status = "stopped"
        case .taint(let tsMs, let windowMs, _):
            open.taintEvents += 1
            open.taint(from: tsMs - max(windowMs, 0), to: tsMs)
        case .pin(let tsMs, let frameSeq):
            let index = frameSeq.flatMap { seq in open.frames.firstIndex { $0.seq == seq } }
                ?? tsMs.flatMap { ts in open.frames.indices.min { abs(open.frames[$0].value.tsMs - ts) < abs(open.frames[$1].value.tsMs - ts) } }
            if let index { open.frames[index].value.userPinned = true }
        case .frame(let frame):
            if open.paused {
                open.pausedDrops += 1
            } else if Self.looksSecret(frame.windowTitle) || Self.looksSecret(frame.url) {
                open.secretDrops += 1
            } else if frame.png.starts(with: [0x89, 0x50, 0x4E, 0x47]) {
                open.status = "active"
                open.frames.append(Stored(seq: open.next(), value: frame))
            }
        case .event(let event):
            if OnboardWireMessage.isKeystrokeKind(event.kind) {
                open.keystrokeRejects += 1
            } else if open.paused {
                open.pausedDrops += 1
            } else {
                open.events.append(Stored(seq: open.next(), value: event))
            }
        case .transcriptWord(let startMs, let endMs, let word, let confidence, let pass):
            if open.paused {
                open.pausedDrops += 1
            } else if Self.looksSecret(word) {
                open.secretDrops += 1
                open.taint(from: startMs, to: endMs)
            } else {
                open.words.append(Stored(seq: open.next(), value: (startMs, endMs, word, confidence, pass)))
            }
        }
        return true
    }

    /// What `onboard record` prints as it exits. Nil stands for its `session_not_active` refusal.
    func recorded() -> OnboardRecordStats? {
        guard atTerminal, let open = session else { return nil }
        return OnboardRecordStats(
            linesRead: open.linesRead, framesAccepted: open.frames.count, eventsAccepted: open.events.count,
            wordsAccepted: open.words.count, keystrokeRejects: open.keystrokeRejects, secretDrops: open.secretDrops,
            taintEvents: open.taintEvents, pausedDrops: open.pausedDrops, stopped: open.stopped)
    }

    /// The made-up secret, as SyntheticBackend knows it.
    private static func looksSecret(_ text: String) -> Bool { text.contains("API_TOKEN=") }

    /// `{"v":1,"ok":false,"code":…,"error":…}`: onboard.rs's refusal.
    private static func refusal(_ code: String) -> Data {
        line(["ok": false, "code": code, "error": code])
    }

    /// One line as onboard.rs prints it: `v` first, and `ok` true unless the object says otherwise.
    private static func line(_ object: [String: Any]) -> Data {
        let reply = object.merging(["v": 1, "ok": true]) { said, _ in said }
        // The objects above hold strings, numbers, booleans, nulls, arrays and objects only.
        var line = (try? JSONSerialization.data(withJSONObject: reply, options: [.sortedKeys, .withoutEscapingSlashes]))
            ?? Data(#"{"v":1,"ok":false,"code":"internal","error":"internal"}"#.utf8)
        line.append(0x0A)
        return line
    }
}
