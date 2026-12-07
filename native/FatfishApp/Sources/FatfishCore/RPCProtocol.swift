import Foundation

// The wire: what `fatfish` reads and prints. A request is one line for `fatfish rpc`
// (src/bin/fatfish/rpc.rs), or the arguments of one `fatfish <command> --json` run for a fatfish
// that has no `rpc`. Both answer with the same JSON, so one set of types decodes both. Result codes
// and feeder names are compared as strings in this file and nowhere else.

/// What a `recent` or a `search` asks for. The limits are the most the CLI gives.
public struct RPCQuery: Hashable, Sendable {
    public var limit: Int
    public var snippetBytes: Int
    /// Empty means every feeder.
    public var feeders: [Feeder]

    public init(feeders: [Feeder] = [], limit: Int = 50, snippetBytes: Int = 2000) {
        self.feeders = feeders
        self.limit = limit
        self.snippetBytes = snippetBytes
    }

    fileprivate var arguments: [String] {
        ["--limit", "\(limit)", "--snippet-bytes", "\(snippetBytes)"] + feeders.flatMap { ["--feeder", $0.rawValue] }
    }
}

public enum RPCRequest: Hashable, Sendable {
    case status
    case recent(RPCQuery)
    case search(terms: String, RPCQuery)
    case show(id: String)
    case note(text: String)
    /// The front window's accessibility tree, as `fatfish capture` reads it on stdin.
    case capture(window: Data)

    /// Search takes plain words, eight at most. A leading dash would read as an option in a one-shot run.
    /// Normalizes UTF-8 and strips NUL bytes so `Process.arguments` never encounters lone surrogates or NULs.
    public static func words(_ terms: String) -> [String] {
        let safe = String(decoding: terms.utf8, as: UTF8.self).replacingOccurrences(of: "\0", with: "")
        return safe.split(whereSeparator: \.isWhitespace).map { String($0.drop { $0 == "-" }) }.filter { !$0.isEmpty }.prefix(8).map { $0 }
    }

    /// One `fatfish rpc` request: a JSON object and a newline. The window travels as a string,
    /// which rpc.rs takes as readily as an object, so a newline inside it can never split the line.
    /// Uses `JSONEncoder` over typed Swift structs so bridged strings with lone UTF-16 surrogates
    /// are repaired to U+FFFD rather than crashing `JSONSerialization`.
    public func line(id: Int) -> Data {
        struct Payload: Encodable {
            let cmd: String
            let feeders: [String]?
            let id: Int
            let itemId: String?
            let limit: Int?
            let snippetBytes: Int?
            let terms: String?
            let text: String?
            let window: String?

            enum CodingKeys: String, CodingKey {
                case cmd, feeders, id
                case itemId = "item_id"
                case limit
                case snippetBytes = "snippet_bytes"
                case terms, text, window
            }
        }
        let payload: Payload = switch self {
        case .status:
            Payload(cmd: "status", feeders: nil, id: id, itemId: nil, limit: nil, snippetBytes: nil, terms: nil, text: nil, window: nil)
        case .recent(let query):
            Payload(
                cmd: "recent", feeders: query.feeders.isEmpty ? nil : query.feeders.map(\.rawValue), id: id, itemId: nil,
                limit: query.limit, snippetBytes: query.snippetBytes, terms: nil, text: nil, window: nil)
        case .search(let terms, let query):
            Payload(
                cmd: "search", feeders: query.feeders.isEmpty ? nil : query.feeders.map(\.rawValue), id: id, itemId: nil,
                limit: query.limit, snippetBytes: query.snippetBytes, terms: Self.words(terms).joined(separator: " "), text: nil, window: nil)
        case .show(let itemID):
            Payload(cmd: "show", feeders: nil, id: id, itemId: itemID, limit: nil, snippetBytes: nil, terms: nil, text: nil, window: nil)
        case .note(let text):
            Payload(cmd: "note", feeders: nil, id: id, itemId: nil, limit: nil, snippetBytes: nil, terms: nil, text: text, window: nil)
        case .capture(let window):
            Payload(
                cmd: "capture", feeders: nil, id: id, itemId: nil, limit: nil, snippetBytes: nil, terms: nil, text: nil,
                window: String(decoding: window, as: UTF8.self))
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        var encoded = (try? encoder.encode(payload)) ?? Data("{\"cmd\":\"invalid\",\"id\":\(id)}".utf8)
        encoded.append(0x0A)
        return encoded
    }

    /// The same request as one run of a fatfish without `rpc`. Notes travel over anonymous-pipe
    /// `stdin` rather than `argv` so plaintext notes and pasted secrets never appear in `ps` / `KERN_PROCARGS2`.
    public var arguments: [String] {
        switch self {
        case .status: ["status", "--json"]
        case .recent(let query): ["recent", "--json"] + query.arguments
        case .search(let terms, let query): ["search", "--json"] + query.arguments + Self.words(terms)
        case .show(let id): ["show", "--json", "--id", id]
        case .note: ["ingest", "--json"]
        case .capture: ["capture", "--json"]
        }
    }

    public var stdin: Data? {
        switch self {
        case .capture(let window):
            return window
        case .note(let text):
            struct NoteLine: Encodable {
                let v: Int
                let feeder: String
                let text: String
            }
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
            var encoded = (try? encoder.encode(NoteLine(v: 1, feeder: "note", text: String(decoding: text.utf8, as: UTF8.self))))
                ?? Data(#"{"feeder":"note","text":"","v":1}"#.utf8)
            encoded.append(0x0A)
            return encoded
        default:
            return nil
        }
    }

    /// `recent` and `search` print one JSON line per item when run once.
    var printsItems: Bool {
        switch self {
        case .recent, .search: true
        default: false
        }
    }
}

public enum RPCCodec {
    /// The request a `fatfish rpc` reply line answers. Nil for a line that names none, which is
    /// also what a fatfish without `rpc` prints before it exits 64.
    /// Scans top-level JSON object keys without parsing the entire reply tree, avoiding a double
    /// full-JSON decode on every RPC call.
    public static func replyID(_ line: Data) -> Int? {
        line.withUnsafeBytes { raw -> Int? in
            guard let buf = raw.bindMemory(to: UInt8.self).baseAddress else { return nil }
            let count = raw.count
            var i = 0
            func skipWS() {
                while i < count {
                    let b = buf[i]
                    if b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D { i += 1 } else { break }
                }
            }
            func skipString() -> Bool {
                guard i < count, buf[i] == 0x22 else { return false }
                i += 1
                while i < count {
                    let b = buf[i]
                    if b == 0x5C {
                        i += 2
                    } else if b == 0x22 {
                        i += 1
                        return true
                    } else {
                        i += 1
                    }
                }
                return false
            }
            func skipValue() -> Bool {
                skipWS()
                guard i < count else { return false }
                switch buf[i] {
                case 0x22:
                    return skipString()
                case 0x7B, 0x5B:
                    var depth = 0
                    while i < count {
                        let b = buf[i]
                        if b == 0x22 {
                            guard skipString() else { return false }
                            continue
                        }
                        if b == 0x7B || b == 0x5B {
                            depth += 1
                        } else if b == 0x7D || b == 0x5D {
                            depth -= 1
                            i += 1
                            if depth == 0 { return true }
                            continue
                        }
                        i += 1
                    }
                    return false
                default:
                    let start = i
                    while i < count {
                        let b = buf[i]
                        if b == 0x2C || b == 0x7D || b == 0x5D || b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D { break }
                        i += 1
                    }
                    return i > start
                }
            }
            skipWS()
            guard i < count, buf[i] == 0x7B else { return nil }
            i += 1
            while true {
                skipWS()
                guard i < count else { return nil }
                if buf[i] == 0x7D { return nil }
                guard buf[i] == 0x22 else { return nil }
                let keyStart = i + 1
                guard skipString() else { return nil }
                let keyEnd = i - 1
                let isIDKey = (keyEnd - keyStart == 2) && buf[keyStart] == 0x69 && buf[keyStart + 1] == 0x64
                skipWS()
                guard i < count, buf[i] == 0x3A else { return nil }
                i += 1
                if isIDKey {
                    skipWS()
                    let numStart = i
                    if i < count, buf[i] == 0x2D { i += 1 }
                    let digitsStart = i
                    while i < count, buf[i] >= 0x30 && buf[i] <= 0x39 { i += 1 }
                    guard i > digitsStart else { return nil }
                    // Ensure the integer terminates cleanly (not a float or trailing junk).
                    if i < count {
                        let next = buf[i]
                        guard next == 0x2C || next == 0x7D || next == 0x20 || next == 0x09 || next == 0x0A || next == 0x0D else {
                            return nil
                        }
                    }
                    let slice = UnsafeBufferPointer(start: buf + numStart, count: i - numStart)
                    return Int(String(decoding: slice, as: UTF8.self))
                }
                guard skipValue() else { return nil }
                skipWS()
                guard i < count else { return nil }
                if buf[i] == 0x2C {
                    i += 1
                } else if buf[i] == 0x7D {
                    return nil
                } else {
                    return nil
                }
            }
        }
    }

    /// The result in a `fatfish rpc` reply: `{"id":1,"ok":true,"result":…}`, or the refusal in
    /// `{"id":1,"ok":false,"code":"…","retryable":false}`.
    public static func result<R: Decodable>(_ type: R.Type, rpcReply line: Data) throws(FatfishError) -> R {
        guard let reply = try? decoder().decode(Reply<R>.self, from: line) else { throw .unreadable }
        if let result = reply.result, reply.ok { return result }
        guard let code = reply.code, !reply.ok else { throw .unreadable }
        throw FatfishError(code: code, retryable: reply.retryable ?? false)
    }

    /// The result one `fatfish <arguments>` run printed: a JSON line, or with `itemLines` one line
    /// per item. A refusal is the line `{"v":1,"ok":false,"code":"…","retryable":false}`. A search
    /// that found nothing prints nothing.
    public static func result<R: Decodable>(_ type: R.Type, stdout: Data, itemLines: Bool = false) throws(FatfishError) -> R {
        let lines = stdout.split(separator: 0x0A).filter { !$0.allSatisfy { $0 == 0x20 || $0 == 0x0D } }
        if let first = lines.first, let refusal = try? decoder().decode(Refusal.self, from: first), !refusal.ok {
            throw FatfishError(code: refusal.code, retryable: refusal.retryable ?? false)
        }
        let json = itemLines ? Data("[".utf8) + lines.joined(separator: Data(",".utf8)) + Data("]".utf8) : lines.first.map { Data($0) }
        guard let json, let result = try? decoder().decode(R.self, from: json) else { throw .unreadable }
        return result
    }

    private struct Reply<R: Decodable>: Decodable {
        let ok: Bool
        let result: R?
        let code: String?
        let retryable: Bool?
    }

    private struct Refusal: Decodable {
        let ok: Bool
        let code: String
        let retryable: Bool?
    }

    private static func decoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }
}

extension FatfishError {
    init(code: String, retryable: Bool) {
        self = switch code {
        case "usage": .usage
        case "not_found": .notFound
        case "source_disabled": .sourceOff
        case "source_paused": .sourcePaused
        case _ where retryable: .busy
        case "not_initialized": .notInitialized
        case "workspace_mismatch", "sqlcipher_build_not_verified": .journalUnavailable
        case _ where code.hasPrefix("key_") || code.hasPrefix("journal_"): .journalUnavailable
        default: .refused(code: code)
        }
    }
}

enum Timestamp {
    /// An RFC 3339 time as `fatfish` prints it: with an offset or `Z`, with or without a fraction.
    static func date(_ text: String) -> Date? {
        var text = text
        if let dot = text.firstIndex(of: "."), let zone = text[dot...].firstIndex(where: { "Zz+-".contains($0) }) {
            text.removeSubrange(dot..<zone)
        }
        return try? Date(text, strategy: .iso8601)
    }
}

/// One stored item in `recent`, `search` and `recent --moments`. `image` is there, and true, only
/// for a window stored with its picture (FAT-29).
struct Hit: Decodable, Hashable, Sendable {
    var id: String
    var feeder: String
    var ref: String?
    var locator: String?
    var at: String
    var snippet: String
    var image: Bool?
}

extension MomentItem {
    /// A window's first line is its title; a commit's is its subject; a note's is the note.
    init(hit: Hit) throws(FatfishError) {
        guard let capturedAt = Timestamp.date(hit.at) else { throw .unreadable }
        let feeder = Feeder(rawValue: hit.feeder)
        let kind = feeder?.kind ?? .code
        let lines = hit.snippet.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: "\n", maxSplits: 1)
        let app = kind == .appshot ? hit.locator ?? Feeder.window.label : feeder?.label ?? "Other"
        self.init(
            id: hit.id, kind: kind, app: AppIdentity(name: app), place: kind == .appshot ? nil : hit.locator,
            title: lines.first.map { $0.trimmingCharacters(in: .whitespaces) } ?? app,
            body: lines.count > 1 ? lines[1].trimmingCharacters(in: .whitespacesAndNewlines) : "",
            capturedAt: capturedAt, hasImage: hit.image ?? false)
    }
}

extension Moment {
    /// Quiet for longer than this starts a new moment.
    public static let quietGap: TimeInterval = 20 * 60

    /// Moments for a fatfish that has no `recent --moments`: items that follow each other within
    /// `quietGap` are one moment. Sessions, never clock buckets: a moment starts when its first
    /// item was captured, whatever the clock said.
    public static func grouped(_ items: [MomentItem]) -> [Moment] {
        var sessions: [[MomentItem]] = []
        for item in items.sorted(by: { ($0.capturedAt, $0.id) < ($1.capturedAt, $1.id) }) {
            if let last = sessions.last?.last, item.capturedAt.timeIntervalSince(last.capturedAt) <= quietGap {
                sessions[sessions.count - 1].append(item)
            } else {
                sessions.append([item])
            }
        }
        return sessions.reversed().compactMap { Moment(items: $0) }
    }
}

/// `fatfish recent --moments --json` (FAT-30, src/engine/moments.rs): one line,
/// `{"schema_version":1,"moments":[{"id","day","display_time","started_at","ended_at","title","apps","item_ids","has_image"}]}`.
/// A moment names its items by id; `recent` with the same query carries them. Every field is
/// required, so a reply in any other shape is unreadable and the client groups the items itself.
/// The app says days and times with its own clock, so only the id, title and item ids are used.
struct MomentsReply: Decodable {
    struct Entry: Decodable {
        let id: String
        let day: String
        let displayTime: String
        let startedAt: String
        let endedAt: String
        let title: String
        let apps: [String]
        let itemIds: [String]
        let hasImage: Bool
    }

    let schemaVersion: Int
    let moments: [Entry]

    /// The moments, holding the items `recent` listed. An id `recent` did not list (stored between
    /// the two reads) is left out until the next refresh, and so is a moment left with none.
    func moments(of items: [MomentItem]) throws(FatfishError) -> [Moment] {
        guard schemaVersion == 1 else { throw .unreadable }
        let byID = Dictionary(items.map { ($0.id, $0) }) { first, _ in first }
        return moments.compactMap { entry in
            Moment(
                id: entry.id,
                title: entry.title,
                items: entry.itemIds.compactMap { byID[$0] },
                startedAt: Timestamp.date(entry.startedAt)
            )
        }
    }
}

/// `status`: the fields the app reads from the status line.
struct StatusReply: Decodable {
    struct Gap: Decodable {
        let since: String?
        let feeder: String?
    }

    struct Source: Decodable {
        let id: String
        let state: String
        let lastEventAt: String?
        let imagesEnabled: Bool?
    }

    let captureEnabled: Bool
    let continuity: String?
    let gap: Gap?
    let sources: [Source]

    /// A source or a state this app doesn't know, from a newer fatfish, is left out.
    var status: JournalStatus {
        let continuity: JournalStatus.Continuity = switch continuity {
        case "healthy": .healthy
        case "gap": .gap(since: gap?.since.flatMap(Timestamp.date), feeder: gap?.feeder.flatMap(Feeder.init))
        default: .firstRun
        }
        let sources = sources.compactMap { source -> SourceStatus? in
            guard let feeder = Feeder(rawValue: source.id), let state = SourceStatus.State(rawValue: source.state) else { return nil }
            return SourceStatus(
                feeder: feeder, state: state, lastActiveAt: source.lastEventAt.flatMap(Timestamp.date),
                imagesEnabled: source.imagesEnabled ?? false)
        }
        return JournalStatus(captureEnabled: captureEnabled, continuity: continuity, sources: sources)
    }
}

/// `show`: an item in full. `image_path` is there with `--image` (FAT-29).
struct ShownItem: Decodable {
    let text: String
    let imagePath: String?
}

/// `note` and `capture`: `{"status":"ok","id":"…"}`, `{"status":"dup"}` or
/// `{"status":"rejected","code":"secret_detected"}`. A one-shot run adds `v` and `line`.
struct StoreReply: Decodable {
    let status: String
    let id: String?
    let code: String?
    let image: Bool?
}

/// `source` and `forget`: `{"v":1,"ok":true,…}`.
struct Done: Decodable {
    let ok: Bool
    let forgotten: Int?
}

/// `init`: `{"v":1,"ok":true,"key_path":...,"journal_path":...}` or `{"v":1,"ok":true,"status":"already_initialized"}`.
struct InitReply: Decodable {
    let ok: Bool
    let keyPath: String?
    let journalPath: String?
    let status: String?

    var result: InitResult {
        InitResult(
            keyPath: keyPath,
            journalPath: journalPath,
            alreadyInitialized: status == "already_initialized")
    }
}

struct ForgetPreviewReply: Decodable {
    let wouldForget: Int
    let wouldForgetGaps: Int?
    let preUpgradeCopy: Bool?
    let firstAt: String?
    let lastAt: String?

    var preview: ForgetPreview {
        ForgetPreview(
            items: wouldForget,
            gaps: wouldForgetGaps ?? 0,
            preUpgradeCopy: preUpgradeCopy ?? false,
            firstAt: firstAt.flatMap(Timestamp.date),
            lastAt: lastAt.flatMap(Timestamp.date)
        )
    }
}

extension CaptureOutcome {
    /// `app` is the window's app. A duplicate is already in the journal, so it is saved too.
    init(reply: StoreReply, app: String) {
        self = switch (reply.status, reply.code) {
        case ("ok", _), ("dup", _): .saved(id: reply.id, app: app, hasImage: reply.image ?? false)
        case (_, "empty_text"): .emptyWindow
        case (_, "secret_detected"): .looksLikeSecret
        case (_, "appshot_excluded_app"): .excludedApp(name: app)
        case (_, "source_disabled"): .captureOff
        case (_, "source_paused"): .capturePaused
        case (_, "appshot_private_window"): .failed("Private windows are never captured")
        case (_, "text_too_large"), (_, "batch_too_large"): .failed("This window is too large to save")
        default: .failed("This couldn't be saved")
        }
    }

    public init(error: FatfishError) {
        self = switch error {
        case .notInstalled: .notInstalled
        case .sourceOff: .captureOff
        case .sourcePaused: .capturePaused
        default: .failed(error.sentence)
        }
    }
}
