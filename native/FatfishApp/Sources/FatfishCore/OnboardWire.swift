import Foundation

// The `/onboard` wire. `fatfish onboard record --slug <slug>` reads one JSON object per line on
// its stdin (src/onboard/record.rs, WireMessage). Every other `fatfish onboard …` and
// `fatfish session …` command is one run that prints one JSON line (src/bin/fatfish/onboard.rs).
// Field names are spelled out here and nowhere else.

/// Why a stretch of capture is thrown away.
public enum TaintReason: String, Hashable, Sendable {
    case secureField = "secure_field"
    case excludedApp = "excluded_app"
    case privateWindow = "private_window"
    /// The person took a frame out of the draft.
    case removed = "user_removed"
}

/// One line for `fatfish onboard record`. There is no case for a key press, and `line()` refuses an
/// event whose kind names one: no keystroke can be put on the pipe.
public enum OnboardWireMessage: Hashable, Sendable {
    /// record.rs MAX_LINE_BYTES: a longer line is counted as malformed and dropped.
    public static let maxLineBytes = 16 * 1024 * 1024
    /// detector.rs DEFAULT_HOLDBACK_MS: how far back a taint reaches.
    public static let taintWindowMs: Int64 = 2_500

    public struct Rect: Codable, Hashable, Sendable {
        public var x: Int
        public var y: Int
        public var width: Int
        public var height: Int

        public init(x: Int, y: Int, width: Int, height: Int) {
            self.x = x
            self.y = y
            self.width = width
            self.height = height
        }
    }

    /// A screen frame as a PNG. record.rs also takes raw RGBA; the app never sends it.
    public struct Frame: Hashable, Sendable {
        public var tsMs: Int64
        /// `visual`, `click`, `after_click`, `dwell`, `settle` or `pin`.
        public var trigger = "visual"
        public var app = ""
        public var bundle = ""
        public var windowTitle = ""
        public var url = ""
        public var cursorX: Int?
        public var cursorY: Int?
        public var dirtyRect: Rect?
        public var png: Data
        public var axDiff = ""
        public var axDelta = 0.0
        public var ocrText: String?
        public var forceKeep = false
        public var userPinned = false

        public init(tsMs: Int64, png: Data) {
            self.tsMs = tsMs
            self.png = png
        }
    }

    /// Something the pointer or the focus did. Never a key.
    public struct Event: Hashable, Sendable {
        public var tsMs: Int64
        /// `click`, `dwell` or `focus`.
        public var kind: String
        public var app = ""
        public var bundle = ""
        public var windowTitle = ""
        public var url = ""
        public var x: Int?
        public var y: Int?
        public var detail: [String: String] = [:]

        public init(tsMs: Int64, kind: String) {
            self.tsMs = tsMs
            self.kind = kind
        }
    }

    case frame(Frame)
    case event(Event)
    /// `pass` 1 is the fast guess, 2 the settled word.
    case transcriptWord(startMs: Int64, endMs: Int64, word: String, confidence: Double, pass: Int)
    /// Throws away what was captured from `tsMs - windowMs` to `tsMs`.
    case taint(tsMs: Int64, windowMs: Int64, reason: TaintReason)
    case pin(tsMs: Int64?, frameSeq: Int64?)
    case pause
    case resume
    case stop(tsMs: Int64?)

    /// mod.rs is_keystroke_event: the kinds the recorder refuses and counts.
    public static func isKeystrokeKind(_ kind: String) -> Bool {
        ["key", "keydown", "keyup", "keystroke", "keypress", "text_input", "key_down", "key_up", "key_press", "raw_key", "key_event"]
            .contains(kind.trimmingCharacters(in: .whitespaces).lowercased())
    }

    /// The message as one line: a JSON object and a newline. Nil for a keystroke event, and for a
    /// line the recorder would drop as too long.
    public func line() -> Data? {
        if case .event(let event) = self {
            guard let kind = Self.clean(event.kind), !Self.isKeystrokeKind(kind) else { return nil }
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard var line = try? encoder.encode(wire), line.count < Self.maxLineBytes else { return nil }
        line.append(0x0A)
        return line
    }

    private var wire: Wire {
        switch self {
        case .frame(let frame):
            var wire = Wire(type: "frame")
            wire.tsMs = frame.tsMs
            wire.trigger = Self.clean(frame.trigger) ?? "visual"
            wire.app = Self.clean(frame.app)
            wire.bundle = Self.clean(frame.bundle)
            wire.windowTitle = Self.clean(frame.windowTitle)
            wire.url = Self.clean(frame.url)
            wire.cursorX = frame.cursorX
            wire.cursorY = frame.cursorY
            wire.dirtyRect = frame.dirtyRect
            wire.pngB64 = frame.png.base64EncodedString()
            wire.axDiff = Self.clean(frame.axDiff)
            wire.axDelta = frame.axDelta == 0 ? nil : frame.axDelta
            wire.ocrText = frame.ocrText.flatMap(Self.clean).flatMap {
                $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : $0
            }
            wire.forceKeep = frame.forceKeep ? true : nil
            wire.userPinned = frame.userPinned ? true : nil
            return wire
        case .event(let event):
            var wire = Wire(type: "event")
            wire.tsMs = event.tsMs
            wire.kind = Self.clean(event.kind)
            wire.app = Self.clean(event.app)
            wire.bundle = Self.clean(event.bundle)
            wire.windowTitle = Self.clean(event.windowTitle)
            wire.url = Self.clean(event.url)
            wire.x = event.x
            wire.y = event.y
            if !event.detail.isEmpty {
                var cleaned: [String: String] = [:]
                for (key, value) in event.detail {
                    if let cleanKey = Self.clean(key), let cleanValue = Self.clean(value) {
                        cleaned[cleanKey] = cleanValue
                    }
                }
                wire.detail = cleaned.isEmpty ? nil : cleaned
            }
            return wire
        case .transcriptWord(let startMs, let endMs, let word, let confidence, let pass):
            var wire = Wire(type: "transcript_word")
            wire.startMs = startMs
            wire.endMs = endMs
            wire.word = Self.clean(word) ?? ""
            wire.confidence = confidence
            wire.pass = pass
            return wire
        case .taint(let tsMs, let windowMs, let reason):
            var wire = Wire(type: "taint")
            wire.tsMs = tsMs
            wire.windowMs = windowMs
            wire.reason = reason.rawValue
            return wire
        case .pin(let tsMs, let frameSeq):
            var wire = Wire(type: "pin")
            wire.tsMs = tsMs
            wire.frameSeq = frameSeq
            return wire
        case .pause: return Wire(type: "pause")
        case .resume: return Wire(type: "resume")
        case .stop(let tsMs):
            var wire = Wire(type: "stop")
            wire.tsMs = tsMs
            return wire
        }
    }

    /// Valid UTF-8 with no NUL, or nil when nothing is left: a bridged string can carry a lone
    /// surrogate, and an empty field is left off the line.
    static func clean(_ text: String) -> String? {
        let clean = String(decoding: text.utf8, as: UTF8.self).replacingOccurrences(of: "\0", with: "")
        return clean.isEmpty ? nil : clean
    }

    /// Every field any message carries, under record.rs's names. A nil is left off the line.
    private struct Wire: Encodable {
        var type: String
        var tsMs: Int64?
        var trigger: String?
        var app: String?
        var bundle: String?
        var windowTitle: String?
        var url: String?
        var cursorX: Int?
        var cursorY: Int?
        var dirtyRect: Rect?
        var pngB64: String?
        var axDiff: String?
        var axDelta: Double?
        var ocrText: String?
        var forceKeep: Bool?
        var userPinned: Bool?
        var kind: String?
        var x: Int?
        var y: Int?
        var detail: [String: String]?
        var startMs: Int64?
        var endMs: Int64?
        var word: String?
        var confidence: Double?
        var pass: Int?
        var windowMs: Int64?
        var reason: String?
        var frameSeq: Int64?

        enum CodingKeys: String, CodingKey {
            case type, trigger, app, bundle, url, kind, x, y, detail, word, confidence, pass, reason
            case tsMs = "ts_ms"
            case windowTitle = "window_title"
            case cursorX = "cursor_x"
            case cursorY = "cursor_y"
            case dirtyRect = "dirty_rect"
            case pngB64 = "png_b64"
            case axDiff = "ax_diff"
            case axDelta = "ax_delta"
            case ocrText = "ocr_text"
            case forceKeep = "force_keep"
            case userPinned = "user_pinned"
            case startMs = "start_ms"
            case endMs = "end_ms"
            case windowMs = "window_ms"
            case frameSeq = "frame_seq"
        }
    }
}

// MARK: Replies

/// `onboard start`: a session waiting for the person, and fatfish's guess at what they are on.
public struct OnboardStart: Decodable, Hashable, Sendable {
    public struct Guess: Decodable, Hashable, Sendable {
        public let repo: String
        public let branch: String?
        public let dirtyFiles: [String]
    }

    public let slug: String
    public let sessionUuid: String
    public let initialGuess: Guess
}

/// `session status` describes a bounded terminal session. Desktop grants stay on their own pipe.
public struct OnboardSessionStatus: Decodable, Hashable, Sendable {
    public let active: Bool
    public let paused: Bool
}

/// `onboard poll`: the cursor and any turns recorded after it.
public struct OnboardPoll: Decodable, Hashable, Sendable {
    public struct Turn: Decodable, Hashable, Sendable {
        public let seq: Int64
        /// Incremental polls can include an empty `withdrawn` marker.
        public let role: String
        public let text: String
        public let answer: OnboardAnswer?
        public let question: OnboardQuestion?

        public init(seq: Int64, role: String, text: String, answer: OnboardAnswer? = nil, question: OnboardQuestion? = nil) {
            self.seq = seq
            self.role = role
            self.text = text
            self.answer = answer
            self.question = question
        }
    }

    public let status: String?
    public let proposal: String?
    public let terminalSession: String?
    public let cursor: Int64
    public let turns: [Turn]

    /// Only the pipe owner can drain a requested stop. Other views wait for publication.
    public func shouldEndCapture(hasRecorder: Bool) -> Bool {
        switch status {
        case "stopping": hasRecorder
        case "stopped", "ready_for_confirm": true
        default: false
        }
    }
}

/// `onboard say`.
public struct OnboardSay: Decodable, Hashable, Sendable {
    public let seq: Int64
}

/// `onboard brief`.
public struct OnboardBriefSaved: Decodable, Hashable, Sendable {
    public let slug: String
}

/// `onboard confirm`: the brief is in the journal.
public struct OnboardConfirm: Decodable, Hashable, Sendable {
    public struct Receipt: Decodable, Hashable, Sendable {
        public let briefItemId: String
    }

    public let receipt: Receipt
}

/// `onboard discard`: the draft and its frames are shredded.
public struct OnboardDiscard: Decodable, Hashable, Sendable {
    public let slug: String
}

/// What `onboard record` prints when its stdin closes: what it kept and what it refused.
public struct OnboardRecordStats: Decodable, Hashable, Sendable {
    public let linesRead: Int
    public let framesAccepted: Int
    public let eventsAccepted: Int
    public let wordsAccepted: Int
    public let keystrokeRejects: Int
    public let secretDrops: Int
    public let taintEvents: Int
    public let pausedDrops: Int
    public let stopped: Bool
}

extension OnboardRecordStats {
    /// From the line `onboard record` prints as it exits, `{"v":1,"ok":true,"slug":…,"stats":{…}}`,
    /// or its refusal.
    public static func read(_ stdout: Data) throws(FatfishError) -> OnboardRecordStats {
        struct Recorded: Decodable {
            let stats: OnboardRecordStats
        }
        return try RPCCodec.result(Recorded.self, stdout: stdout).stats
    }
}


/// A draft reference carries no capture authority. Reject alternate encodings and extra actions.
public struct OnboardLink: Equatable, Sendable {
    public let slug: String
    public let id: UUID
    public var sessionID: String { id.uuidString.lowercased() }
    public var string: String { "fatfish://onboard/\(slug)/\(sessionID)" }

    public init?(slug: String, sessionID: String) {
        guard OnboardClient.isValidSlug(slug), let id = UUID(uuidString: sessionID) else { return nil }
        self.id = id
        self.slug = slug
    }

    public init?(_ url: URL) {
        let path = url.pathComponents
        guard path.count == 3 else { return nil }
        self.init(slug: path[1], sessionID: path[2])
        guard url.absoluteString == string else { return nil }
    }
}

public struct WalkthroughReview: Decodable, Sendable {
    /// Position in the original image, before fitting the frame inside a thumbnail or sheet.
    public struct ClickPoint: Decodable, Sendable {
        public let frameSeq: Int64
        public let x, y, width, height: Int

        public func position(in size: CGSize, frame: Int64) -> CGPoint? {
            guard frame == frameSeq, width > 0, height > 0,
                (0..<width).contains(x), (0..<height).contains(y),
                size.width.isFinite, size.height.isFinite, size.width > 0, size.height > 0
            else { return nil }
            let scale = min(size.width / CGFloat(width), size.height / CGFloat(height))
            return CGPoint(
                x: (size.width - CGFloat(width) * scale) / 2 + (CGFloat(x) + 0.5) * scale,
                y: (size.height - CGFloat(height) * scale) / 2 + (CGFloat(y) + 0.5) * scale
            )
        }
    }


    public struct Step: Decodable, Identifiable, Sendable {
        public let scene: Int
        public let kind: String?
        public let observation: String
        public let visible: String
        public let spoken: String
        public let visibleStatus: String?
        public let removedVisible: String?
        public let beforeFrame: Int64?
        public let afterFrame: Int64?
        public let actionSeq: Int64?
        public let momentMs: Int64?
        public let citedFrames: [Int64]?
        public let axDetail: String?
        public let clickPoint: ClickPoint?
        public var id: String { "\(scene)-\(momentMs ?? 0)-\(actionSeq ?? 0)-\(beforeFrame ?? 0)-\(afterFrame ?? 0)" }
        public var reference: Int64? { afterFrame ?? beforeFrame ?? citedFrames?.last }
        public func includes(_ frame: Int64) -> Bool {
            beforeFrame == frame || afterFrame == frame || citedFrames?.contains(frame) == true
        }
        public var visibleLabel: String {
            switch visibleStatus {
            case "diff": "New on screen"
            case "ax_only": "UI detail"
            default: "On screen"
            }
        }
    }
    public let sessionUuid: String
    public let slug: String
    public let status: String
    public let proposal: String?
    public let steps: [Step]
    public let turns: [OnboardPoll.Turn]
    public let pinnedFrames: Set<Int64>
    private let byTime: [Int64: Int64]
    private let bySequence: [Int64: Int64]

    private enum CodingKeys: CodingKey {
        case sessionUuid, slug, status, proposal, steps, turns, pinnedFrames, frameRefs
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        sessionUuid = try fields.decode(String.self, forKey: .sessionUuid)
        slug = try fields.decode(String.self, forKey: .slug)
        status = try fields.decode(String.self, forKey: .status)
        proposal = try fields.decodeIfPresent(String.self, forKey: .proposal)
        steps = try fields.decode([Step].self, forKey: .steps)
        turns = try fields.decode([OnboardPoll.Turn].self, forKey: .turns)
        pinnedFrames = try fields.decodeIfPresent(Set<Int64>.self, forKey: .pinnedFrames) ?? []
        let rows = try fields.decode([[Int64]].self, forKey: .frameRefs)
        var timestamps: [Int64: Int64] = [:]
        var ambiguous = Set<Int64>()
        var sequences: [Int64: Int64] = [:]
        for pair in rows {
            guard pair.count == 2, pair[1] > 0, sequences[pair[1]] == nil else { throw FatfishError.unreadable }
            if timestamps.updateValue(pair[1], forKey: pair[0]) != nil { ambiguous.insert(pair[0]) }
            sequences[pair[1]] = pair[0]
        }
        // A timestamp alone cannot identify one of two simultaneous frames.
        // Keep both available to the review by sequence, never guess one.
        for timestamp in ambiguous { timestamps.removeValue(forKey: timestamp) }
        byTime = timestamps
        bySequence = sequences
    }

    public func sequence(at timestamp: Int64) -> Int64? { byTime[timestamp] }
    public func timestamp(for sequence: Int64) -> Int64? { bySequence[sequence] }
}

/// A durable reference for one person-authored sentence. Only the matching
/// turn holds the words. An edit or redaction can therefore replace it.
public struct OnboardAnswer: Decodable, Hashable, Sendable {
    public let id: UUID
    public let section: String
    public let frameSeq: Int64?
    public let replyTo: Int64?

    public init(id: UUID = UUID(), section: TaskBrief.Section, frameSeq: Int64? = nil, replyTo: Int64? = nil) {
        self.id = id
        self.section = section.wireName
        self.frameSeq = frameSeq
        self.replyTo = replyTo
    }

    public var briefSection: TaskBrief.Section? {
        TaskBrief.Section.allCases.first { $0.wireName == section }
    }
}

public struct OnboardQuestion: Decodable, Hashable, Sendable {
    public let section: String
    public let frameSeq: Int64?
    public var briefSection: TaskBrief.Section? {
        TaskBrief.Section.allCases.first { $0.wireName == section }
    }
}

extension TaskBrief.Section {
    var wireName: String {
        switch self {
        case .goal: "goal"
        case .why: "why"
        case .doneWhen: "done_when"
        case .doNotTouch: "do_not_touch"
        case .openQuestions: "open_questions"
        case .notes: "note"
        }
    }
}
