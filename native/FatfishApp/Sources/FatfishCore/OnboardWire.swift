import Foundation

// The `/onboard` wire (FAT-31). `fatfish onboard record --slug <slug>` reads one JSON object per
// line on its stdin (src/onboard/record.rs, WireMessage). Every other `fatfish onboard …` and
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
    /// 16-bit little-endian PCM.
    case audioChunk(startMs: Int64, endMs: Int64, sampleRate: Int, pcm: Data)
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

    /// Reads a line as record.rs does, with its defaults. Nil for what it counts as malformed.
    public init?(line: Data) {
        guard let wire = try? JSONDecoder().decode(Wire.self, from: line) else { return nil }
        switch wire.type {
        case "frame":
            guard let tsMs = wire.tsMs, let png = wire.pngB64.flatMap({ Data(base64Encoded: $0) }) else { return nil }
            var frame = Frame(tsMs: tsMs, png: png)
            frame.trigger = wire.trigger ?? "visual"
            frame.app = wire.app ?? ""
            frame.bundle = wire.bundle ?? ""
            frame.windowTitle = wire.windowTitle ?? ""
            frame.url = wire.url ?? ""
            frame.cursorX = wire.cursorX
            frame.cursorY = wire.cursorY
            frame.dirtyRect = wire.dirtyRect
            frame.axDiff = wire.axDiff ?? ""
            frame.axDelta = wire.axDelta ?? 0
            frame.forceKeep = wire.forceKeep ?? false
            frame.userPinned = wire.userPinned ?? false
            self = .frame(frame)
        case "event":
            guard let tsMs = wire.tsMs, let kind = wire.kind else { return nil }
            var event = Event(tsMs: tsMs, kind: kind)
            event.app = wire.app ?? ""
            event.bundle = wire.bundle ?? ""
            event.windowTitle = wire.windowTitle ?? ""
            event.url = wire.url ?? ""
            event.x = wire.x
            event.y = wire.y
            event.detail = wire.detail ?? [:]
            self = .event(event)
        case "transcript_word":
            guard let startMs = wire.startMs, let endMs = wire.endMs, let word = wire.word else { return nil }
            self = .transcriptWord(startMs: startMs, endMs: endMs, word: word, confidence: wire.confidence ?? 0.95, pass: wire.pass ?? 1)
        case "audio_chunk":
            guard let startMs = wire.startMs, let endMs = wire.endMs, let pcm = wire.pcmB64.flatMap({ Data(base64Encoded: $0) }) else { return nil }
            self = .audioChunk(startMs: startMs, endMs: endMs, sampleRate: wire.sampleRate ?? 16_000, pcm: pcm)
        case "taint":
            guard let tsMs = wire.tsMs else { return nil }
            // The recorder keeps no reason, so one this app doesn't know is still a taint.
            self = .taint(tsMs: tsMs, windowMs: wire.windowMs ?? Self.taintWindowMs, reason: wire.reason.flatMap(TaintReason.init) ?? .removed)
        case "pin": self = .pin(tsMs: wire.tsMs, frameSeq: wire.frameSeq)
        case "pause": self = .pause
        case "resume": self = .resume
        case "stop": self = .stop(tsMs: wire.tsMs)
        default: return nil
        }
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
        case .audioChunk(let startMs, let endMs, let sampleRate, let pcm):
            var wire = Wire(type: "audio_chunk")
            wire.startMs = startMs
            wire.endMs = endMs
            wire.sampleRate = sampleRate
            wire.pcmB64 = pcm.base64EncodedString()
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
    private struct Wire: Codable {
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
        var sampleRate: Int?
        var pcmB64: String?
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
            case forceKeep = "force_keep"
            case userPinned = "user_pinned"
            case startMs = "start_ms"
            case endMs = "end_ms"
            case sampleRate = "sample_rate"
            case pcmB64 = "pcm_b64"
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
        public let recentCommits: [String]
        public let recentContext2h: [String]
        public let guess: String

        private enum CodingKeys: String, CodingKey {
            case repo, branch, dirtyFiles, recentCommits, guess
            // What the decoder's snake-case conversion makes of `recent_context_2h`.
            case recentContext2h = "recentContext2H"
        }
    }

    public let sessionUuid: String
    public let slug: String
    public let mode: String
    public let status: String
    public let initialGuess: Guess
}

/// `session status`: the bounded capture session a person starts in a terminal. Without an active
/// one `onboard record` stores nothing.
public struct OnboardSessionStatus: Decodable, Hashable, Sendable {
    public let active: Bool
    public let paused: Bool
    public let expired: Bool
    public let sessionId: String?
    public let durationSecs: Int
    public let remainingSecs: Int
    public let allowApps: [String]
    public let autoPausedReason: String?
}

/// `onboard poll`: what the recorder stored after `cursor`, and what was said.
public struct OnboardPoll: Decodable, Hashable, Sendable {
    public struct Frame: Decodable, Hashable, Sendable {
        public let seq: Int64
        public let tsMs: Int64
        public let trigger: String
        public let app: String
        public let windowTitle: String
        public let width: Int
        public let height: Int
        public let tainted: Bool
        public let userPinned: Bool
    }

    public struct Event: Decodable, Hashable, Sendable {
        public let seq: Int64
        public let tsMs: Int64
        public let kind: String
        public let app: String
    }

    public struct Word: Decodable, Hashable, Sendable {
        public let seq: Int64
        public let startMs: Int64
        public let endMs: Int64
        public let word: String
        public let confidence: Double
        public let pass: Int
    }

    public struct Turn: Decodable, Hashable, Sendable {
        public let seq: Int64
        public let tsMs: Int64
        /// `agent` or `human`.
        public let role: String
        public let text: String
    }

    public let sessionUuid: String
    public let slug: String
    public let status: String
    public let cursor: Int64
    public let frames: [Frame]
    public let events: [Event]
    public let transcriptWords: [Word]
    public let turns: [Turn]
}

/// `onboard say`.
public struct OnboardSay: Decodable, Hashable, Sendable {
    public let seq: Int64
    public let role: String
}

/// `onboard turn --send`: what an agent listening on the turn bridge answered.
public struct OnboardTurn: Decodable, Hashable, Sendable {
    public struct Response: Decodable, Hashable, Sendable {
        public let ok: Bool
        public let seq: Int64?
        public let code: String?
    }

    public let response: Response
}

/// `onboard stop`.
public struct OnboardStop: Decodable, Hashable, Sendable {
    public let slug: String
    public let status: String
    public let scenes: Int
    public let deicticPeaks: Int
}

/// `onboard brief`.
public struct OnboardBriefSaved: Decodable, Hashable, Sendable {
    public let slug: String
    public let anchors: [String]
    public let bytes: Int
}

/// `onboard confirm`: the brief is in the journal.
public struct OnboardConfirm: Decodable, Hashable, Sendable {
    public struct Receipt: Decodable, Hashable, Sendable {
        public let slug: String
        public let briefItemId: String
        public let scenesCommitted: Int
        public let framesCommitted: Int
        public let anchorsLinked: Int
        public let hotShredded: Bool
    }

    public let receipt: Receipt
}

/// `onboard discard`: the draft and its frames are shredded.
public struct OnboardDiscard: Decodable, Hashable, Sendable {
    public struct Shred: Decodable, Hashable, Sendable {
        public let sessionUuid: String
        public let elapsedMs: Double
        public let filesRemoved: Int
    }

    public let slug: String
    public let shred: Shred
}

/// `onboard show`: a committed brief.
public struct OnboardShow: Decodable, Hashable, Sendable {
    public struct Session: Decodable, Hashable, Sendable {
        public let slug: String
        public let status: String
        public let mode: String
        public let briefMarkdown: String?
        public let anchors: [String]
    }

    public let session: Session
}

/// What `onboard record` prints when its stdin closes: what it kept and what it refused.
public struct OnboardRecordStats: Decodable, Hashable, Sendable {
    public let linesRead: Int
    public let malformedLines: Int
    public let framesAccepted: Int
    public let framesDroppedVisual: Int
    public let eventsAccepted: Int
    public let wordsAccepted: Int
    public let audioChunksAccepted: Int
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
