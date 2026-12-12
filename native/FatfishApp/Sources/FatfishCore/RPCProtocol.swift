import Foundation

// The wire: what `fatfish` reads and prints. A request is one line for `fatfish rpc`
// (src/bin/fatfish/rpc.rs), or one `fatfish <command> --json` run for commands `rpc` doesn't carry.
// Result codes and feeder names are compared as strings in this file and nowhere else.

/// What a `recent`, `moments`, or `search` asks for. The limits are the most the CLI gives.
public struct RPCQuery: Hashable, Sendable {
    public var limit: Int
    public var snippetBytes: Int
    /// Empty means every feeder.
    public var feeders: [Feeder]
    /// When true, restricts results to items stored with an image (`"has_image": true`).
    public var hasImage: Bool

    public init(feeders: [Feeder] = [], limit: Int = 50, snippetBytes: Int = 2000, hasImage: Bool = false) {
        self.feeders = feeders
        self.limit = limit
        self.snippetBytes = snippetBytes
        self.hasImage = hasImage
    }
}

/// One visually similar item returned by `fatfish rpc` `"similar"`.
public struct SimilarHit: Identifiable, Hashable, Sendable {
    public let item: MomentItem
    public let distance: Double
    public let changedTiles: Int

    public var id: String { item.id }

    public init(item: MomentItem, distance: Double, changedTiles: Int) {
        self.item = item
        self.distance = distance
        self.changedTiles = changedTiles
    }
}

public enum RPCRequest: Hashable, Sendable {
    case status
    case recent(RPCQuery)
    case moments(RPCQuery, includeItems: Bool = false)
    case search(terms: String, RPCQuery)
    case show(id: String)
    case showMany(ids: [String])
    case showImage(id: String)
    case similar(itemID: String, limit: Int = 6, maxDistance: Double? = nil)
    case note(text: String)
    /// The front window's accessibility tree, as `fatfish capture` reads it on stdin.
    case capture(window: Data)
    /// One bounded, resumable file-feeder sync slice over `fatfish rpc`.
    case sync(feeders: [Feeder], budgetMs: Int = 250)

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
            let budgetMs: Int?
            let cmd: String
            let feeders: [String]?
            let hasImage: Bool?
            let id: Int
            let ids: [String]?
            let includeItems: Bool?
            let itemId: String?
            let limit: Int?
            let maxDistance: Double?
            let snippetBytes: Int?
            let terms: String?
            let text: String?
            let window: String?

            init(
                cmd: String,
                id: Int,
                budgetMs: Int? = nil,
                feeders: [String]? = nil,
                hasImage: Bool? = nil,
                ids: [String]? = nil,
                includeItems: Bool? = nil,
                itemId: String? = nil,
                limit: Int? = nil,
                maxDistance: Double? = nil,
                snippetBytes: Int? = nil,
                terms: String? = nil,
                text: String? = nil,
                window: String? = nil
            ) {
                self.budgetMs = budgetMs
                self.cmd = cmd
                self.feeders = feeders
                self.hasImage = hasImage
                self.id = id
                self.ids = ids
                self.includeItems = includeItems
                self.itemId = itemId
                self.limit = limit
                self.maxDistance = maxDistance
                self.snippetBytes = snippetBytes
                self.terms = terms
                self.text = text
                self.window = window
            }

            enum CodingKeys: String, CodingKey {
                case budgetMs = "budget_ms"
                case cmd, feeders
                case hasImage = "has_image"
                case id, ids
                case includeItems = "include_items"
                case itemId = "item_id"
                case limit
                case maxDistance = "max_distance"
                case snippetBytes = "snippet_bytes"
                case terms, text, window
            }
        }
        let payload: Payload = switch self {
        case .status:
            Payload(cmd: "status", id: id)
        case .recent(let query):
            Payload(
                cmd: "recent", id: id, feeders: query.feeders.isEmpty ? nil : query.feeders.map(\.rawValue),
                hasImage: query.hasImage ? true : nil, limit: query.limit, snippetBytes: query.snippetBytes)
        case .moments(let query, let includeItems):
            Payload(
                cmd: "moments", id: id, feeders: query.feeders.isEmpty ? nil : query.feeders.map(\.rawValue),
                hasImage: query.hasImage ? true : nil, includeItems: includeItems ? true : nil, limit: query.limit,
                snippetBytes: query.snippetBytes)
        case .search(let terms, let query):
            Payload(
                cmd: "search", id: id, feeders: query.feeders.isEmpty ? nil : query.feeders.map(\.rawValue),
                hasImage: query.hasImage ? true : nil, limit: query.limit, snippetBytes: query.snippetBytes,
                terms: Self.words(terms).joined(separator: " "))
        case .show(let itemID):
            Payload(cmd: "show", id: id, itemId: itemID)
        case .showMany(let itemIDs):
            Payload(cmd: "show", id: id, ids: itemIDs)
        case .showImage(let itemID):
            Payload(cmd: "show_image", id: id, itemId: itemID)
        case .similar(let itemID, let limit, let maxDistance):
            Payload(
                cmd: "similar", id: id, itemId: itemID, limit: limit,
                maxDistance: maxDistance.flatMap { $0.isFinite ? $0 : nil })
        case .note(let text):
            Payload(cmd: "note", id: id, text: text)
        case .capture(let window):
            Payload(cmd: "capture", id: id, window: String(decoding: window, as: UTF8.self))
        case .sync(let feeders, let budgetMs):
            // `rpc` parses canonical feeder IDs (`Feeder::parse` in src/ids.rs), matching `rawValue`.
            Payload(cmd: "sync", id: id, budgetMs: budgetMs, feeders: feeders.map(\.rawValue))
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        var encoded = (try? encoder.encode(payload)) ?? Data("{\"cmd\":\"invalid\",\"id\":\(id)}".utf8)
        encoded.append(0x0A)
        return encoded
    }
}

public struct RPCSyncResult: Decodable, Hashable, Sendable {
    public let stored: Int
    public let duplicates: Int
    public let tombstoned: Int
    public let skippedSecrets: Int
    public let rejected: Int
    public let complete: Bool
    public let dirtyFiles: Int
    public let scannedFiles: Int

    public init(
        stored: Int = 0,
        duplicates: Int = 0,
        tombstoned: Int = 0,
        skippedSecrets: Int = 0,
        rejected: Int = 0,
        complete: Bool = true,
        dirtyFiles: Int = 0,
        scannedFiles: Int = 0
    ) {
        self.stored = stored
        self.duplicates = duplicates
        self.tombstoned = tombstoned
        self.skippedSecrets = skippedSecrets
        self.rejected = rejected
        self.complete = complete
        self.dirtyFiles = dirtyFiles
        self.scannedFiles = scannedFiles
    }

    private enum CodingKeys: String, CodingKey {
        case stored
        case duplicates
        case tombstoned
        case skippedSecrets
        case skipped_secrets
        case rejected
        case complete
        case dirtyFiles
        case dirty_files
        case scannedFiles
        case scanned_files
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        stored = try container.decode(Int.self, forKey: .stored)
        complete = try container.decode(Bool.self, forKey: .complete)
        duplicates = try container.decodeIfPresent(Int.self, forKey: .duplicates) ?? 0
        tombstoned = try container.decodeIfPresent(Int.self, forKey: .tombstoned) ?? 0
        skippedSecrets =
            try container.decodeIfPresent(Int.self, forKey: .skippedSecrets)
            ?? (try container.decodeIfPresent(Int.self, forKey: .skipped_secrets))
            ?? 0
        rejected = try container.decodeIfPresent(Int.self, forKey: .rejected) ?? 0
        dirtyFiles =
            try container.decodeIfPresent(Int.self, forKey: .dirtyFiles)
            ?? (try container.decodeIfPresent(Int.self, forKey: .dirty_files))
            ?? 0
        scannedFiles =
            try container.decodeIfPresent(Int.self, forKey: .scannedFiles)
            ?? (try container.decodeIfPresent(Int.self, forKey: .scanned_files))
            ?? 0
    }
}

public enum RPCCodec {
    /// One `fatfish rpc` `"sync"` request line: `{"budget_ms":250,"cmd":"sync","feeders":[...],"id":12}\n`.
    public static func syncRequest(id: Int, feeders: [Feeder], budgetMs: Int = 250) -> Data {
        RPCRequest.sync(feeders: feeders, budgetMs: budgetMs).line(id: id)
    }

    /// One `fatfish rpc` `"similar"` request line: `{"cmd":"similar","id":...,"item_id":"...","limit":6}\n`.
    public static func similarRequest(
        id: Int,
        itemID: String,
        limit: Int = 6,
        maxDistance: Double? = nil
    ) -> Data {
        RPCRequest.similar(itemID: itemID, limit: limit, maxDistance: maxDistance).line(id: id)
    }

    /// The request a `fatfish rpc` reply line answers, or nil if none is named.
    public static func replyID(_ line: Data) -> Int? {
        struct IDOnly: Decodable { let id: Int }
        return (try? JSONDecoder().decode(IDOnly.self, from: line))?.id
    }

    /// The result in a `fatfish rpc` reply: `{"id":1,"ok":true,"result":…}`, or the refusal in
    /// `{"id":1,"ok":false,"code":"…","retryable":false}`.
    public static func result<R: Decodable>(_ type: R.Type, rpcReply line: Data) throws(FatfishError) -> R {
        guard let reply = try? decoder().decode(Reply<R>.self, from: line) else { throw .unreadable }
        if let result = reply.result, reply.ok { return result }
        guard let code = reply.code, !reply.ok else { throw .unreadable }
        throw FatfishError(code: code, retryable: reply.retryable ?? false)
    }

    /// The result one `fatfish <arguments>` run printed: a single JSON object line.
    /// A refusal is the line `{"v":1,"ok":false,"code":"…","retryable":false}`.
    public static func result<R: Decodable>(_ type: R.Type, stdout: Data) throws(FatfishError) -> R {
        guard let first = stdout.split(separator: 0x0A).first(where: { !$0.allSatisfy { $0 == 0x20 || $0 == 0x0D } }) else {
            throw .unreadable
        }
        if let refusal = try? decoder().decode(Refusal.self, from: first), !refusal.ok {
            throw FatfishError(code: refusal.code, retryable: refusal.retryable ?? false)
        }
        guard let result = try? decoder().decode(R.self, from: first) else { throw .unreadable }
        return result
    }

    /// Parses zero or more JSONL report lines from `fatfish feed-* --json`.
    /// Empty stdout (no items found or no history/transcript directory yet) yields zero counts.
    /// A protocol refusal (`{"v":1,"ok":false,"code":"…"}`) throws the typed `FatfishError`.
    public static func feedSyncResult(stdout: Data) throws(FatfishError) -> FeedSyncResult {
        let lines = stdout.split(separator: 0x0A).filter { line in
            !line.allSatisfy { $0 == 0x20 || $0 == 0x0D || $0 == 0x09 }
        }
        guard !lines.isEmpty else { return FeedSyncResult() }
        let dec = decoder()
        var stored = 0
        var duplicates = 0
        var rejected = 0
        var gaps = 0
        for line in lines {
            if let refusal = try? dec.decode(Refusal.self, from: line), !refusal.ok {
                throw FatfishError(code: refusal.code, retryable: refusal.retryable ?? false)
            }
            guard let report = try? dec.decode(FeedReportLine.self, from: line) else {
                throw .unreadable
            }
            switch report.status {
            case "ok":
                stored += 1
            case "dup":
                duplicates += 1
            case "gap":
                gaps += 1
            case "rejected":
                if report.code == "source_disabled", stored == 0, duplicates == 0 {
                    throw .sourceOff
                }
                if report.code == "source_paused", stored == 0, duplicates == 0 {
                    throw .sourcePaused
                }
                rejected += 1
            default:
                throw .unreadable
            }
        }
        return FeedSyncResult(stored: stored, duplicates: duplicates, rejected: rejected, gaps: gaps)
    }

    /// Parses plain-text or JSON refusal output from `fatfish feed-git hook status|install|uninstall --global`.
    /// Returns `nil` when stdout is empty (e.g. `install` left a foreign `core.hooksPath` in place).
    public static func gitHookState(stdout: Data) throws(FatfishError) -> GitHookState? {
        guard let first = stdout.split(separator: 0x0A).first(where: { !$0.allSatisfy { $0 == 0x20 || $0 == 0x0D || $0 == 0x09 } }) else {
            return nil
        }
        if let refusal = try? decoder().decode(Refusal.self, from: first), !refusal.ok {
            throw FatfishError(code: refusal.code, retryable: refusal.retryable ?? false)
        }
        let word = String(decoding: first, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        switch word {
        case "installed": return .installed
        case "absent", "removed": return .absent
        case "foreign": return .foreign
        default: throw .unreadable
        }
    }

    private struct FeedReportLine: Decodable {
        let status: String
        let code: String?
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

/// One stored item in `recent`, `search` and `recent --moments`. `image` or `has_image` is present
/// and true for a window or note stored with its picture.
struct Hit: Decodable, Hashable, Sendable {
    var id: String
    var feeder: String
    var ref: String?
    var locator: String?
    var at: String
    var snippet: String
    var image: Bool?
    var hasImage: Bool?
    var nearDuplicateOf: String?

    var resolvedHasImage: Bool {
        (image ?? false) || (hasImage ?? false)
    }
}

/// One visually similar item returned by `fatfish rpc` `"similar"`: all `Hit` fields plus
/// `distance` and `changed_tiles`.
struct SimilarHitReply: Decodable, Hashable, Sendable {
    var id: String
    var feeder: String
    var ref: String?
    var locator: String?
    var at: String
    var snippet: String
    var image: Bool?
    var hasImage: Bool?
    var nearDuplicateOf: String?
    var distance: Double
    var changedTiles: Int

    var hit: Hit {
        Hit(
            id: id,
            feeder: feeder,
            ref: ref,
            locator: locator,
            at: at,
            snippet: snippet,
            image: image,
            hasImage: hasImage,
            nearDuplicateOf: nearDuplicateOf)
    }
}

extension SimilarHit {
    init(reply: SimilarHitReply) throws(FatfishError) {
        self.init(
            item: try MomentItem(hit: reply.hit),
            distance: reply.distance,
            changedTiles: reply.changedTiles)
    }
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
            capturedAt: capturedAt, hasImage: hit.resolvedHasImage, nearDuplicateOf: hit.nearDuplicateOf,
            feeder: feeder)
    }
}

extension Moment {
    /// Quiet for longer than this starts a new moment.
    public static let quietGap: TimeInterval = 20 * 60

    /// Groups items that follow each other within `quietGap` into moments (used for search results).
    /// Sessions, never clock buckets: a moment starts when its first item was captured, whatever the
    /// clock said.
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

/// `fatfish recent --moments --json` (src/engine/moments.rs): one line,
/// `{"schema_version":1,"moments":[{"id","day","display_time","started_at","ended_at","title","apps","item_ids","has_image"}]}`.
/// A moment names its items by id; `recent` with the same query carries them. Every field is
/// required, so a reply in any other shape is unreadable. The app says days and times with its own
/// clock, so only the id, title, started_at, and item ids are used.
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
    /// Inline hit payloads returned when `rpc` `"moments"` is called with `"include_items": true`.
    let items: [Hit]?

    /// Hydrates moments directly from the inline `items` array returned in a single warm `rpc`
    /// `"moments"` call with `"include_items": true`.
    func hydratedMoments() throws(FatfishError) -> [Moment] {
        guard schemaVersion == 1, let hits = items else { throw .unreadable }
        var mapped: [MomentItem] = []
        mapped.reserveCapacity(hits.count)
        for hit in hits {
            mapped.append(try MomentItem(hit: hit))
        }
        return try moments(of: mapped)
    }

    /// The moments, holding the items `recent` listed. An id `recent` did not list (stored between
    /// the two reads) is left out until the next refresh, and so is a moment left with none.
    /// When `entry.hasImage` is true and no item carried per-hit `image` / `has_image` yet, marks
    /// window items in the moment as having an image so thumbnails load immediately.
    func moments(of items: [MomentItem]) throws(FatfishError) -> [Moment] {
        guard schemaVersion == 1 else { throw .unreadable }
        let byID = Dictionary(items.map { ($0.id, $0) }) { first, _ in first }
        return moments.compactMap { entry in
            var mapped = entry.itemIds.compactMap { byID[$0] }
            if entry.hasImage, !mapped.contains(where: \.hasImage) {
                mapped = mapped.map { item in
                    guard item.kind == .appshot else { return item }
                    return MomentItem(
                        id: item.id, kind: item.kind, app: item.app, place: item.place,
                        title: item.title, body: item.body, capturedAt: item.capturedAt, hasImage: true,
                        nearDuplicateOf: item.nearDuplicateOf, feeder: item.feeder)
                }
            }
            return Moment(
                id: entry.id,
                title: entry.title,
                items: mapped,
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
    let globalGitHook: String?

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
        return JournalStatus(
            captureEnabled: captureEnabled,
            continuity: continuity,
            sources: sources,
            globalGitHookInstalled: globalGitHook == "installed")
    }
}

/// `show`: an item in full. `image_path` is present with `--image`.
struct ShownItem: Decodable {
    let text: String
    let imagePath: String?
}

/// `show_image`: materialized owner-only image view path and metadata over `fatfish rpc`.
struct ShownImage: Decodable {
    let id: String
    let imagePath: String
    let mimeType: String
    let width: Int
    let height: Int
}

/// `note`, `capture`, and `ingest`: `{"status":"ok","id":"…"}`, `{"status":"dup"}` or
/// `{"status":"rejected","code":"secret_detected"}`.
struct StoreReply: Decodable {
    let status: String
    let id: String?
    let code: String?
    let image: Bool?
    let imageDropped: String?
    let nearDuplicateOf: String?
}

/// `source` and `forget`: `{"v":1,"ok":true,…}`.
struct Done: Decodable {
    let ok: Bool
    let forgotten: Int?
    let forgottenGaps: Int?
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
    let firstAt: String?
    let lastAt: String?

    var preview: ForgetPreview {
        ForgetPreview(
            items: wouldForget,
            gaps: wouldForgetGaps ?? 0,
            firstAt: firstAt.flatMap(Timestamp.date),
            lastAt: lastAt.flatMap(Timestamp.date)
        )
    }
}

struct WatchedFoldersReply: Decodable {
    let roots: [String]
}

struct AgentAdaptersReply: Decodable {
    let adapters: [String]
}

/// `fatfish feed-git --scan <dir> --json` summary.
public struct GitScanResult: Decodable, Equatable, Hashable, Sendable {
    public let repos: Int
    public let stored: Int
    public let duplicates: Int
    public let rejected: Int

    public init(repos: Int = 0, stored: Int = 0, duplicates: Int = 0, rejected: Int = 0) {
        self.repos = repos
        self.stored = stored
        self.duplicates = duplicates
        self.rejected = rejected
    }
}

extension CaptureOutcome {
    /// `app` is the window's app. A duplicate is already in the journal, so it is saved too.
    init(reply: StoreReply, app: String) {
        self = switch (reply.status, reply.code) {
        case ("ok", _), ("dup", _):
            .saved(
                id: reply.id,
                app: app,
                hasImage: reply.image ?? false,
                imageDropped: reply.imageDropped,
                nearDuplicateOf: reply.nearDuplicateOf)
        case (_, "empty_text"): .emptyWindow
        case (_, "secret_detected"): .looksLikeSecret
        case (_, "appshot_excluded_app"): .excludedApp(name: app)
        case (_, "source_disabled"): .captureOff
        case (_, "source_paused"): .capturePaused
        case (_, "appshot_private_window"): .failed("Private windows are never captured")
        case (_, "text_too_large"), (_, "batch_too_large"): .failed("This window is too large to save")
        case (_, "ocr_required"): .failed("Image couldn't be scanned; nothing stored")
        case (_, "ocr_timeout"): .failed("Image scan timed out; try again in a moment")
        case (_, "ocr_unavailable"): .failed("On-device image scanning isn't available on this Mac")
        case (_, "invalid_image"): .failed("That image couldn't be read")
        default: .failed("This couldn't be saved")
        }
    }

    public init(error: FatfishError) {
        self = switch error {
        case .notInstalled: .notInstalled
        case .sourceOff: .captureOff
        case .sourcePaused: .capturePaused
        case .refused(code: "ocr_unavailable"): .failed("On-device image scanning isn't available on this Mac")
        default: .failed(error.sentence)
        }
    }
}
