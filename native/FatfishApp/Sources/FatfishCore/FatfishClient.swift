import Foundation

/// A `fatfish` to talk to. FatfishTransport is the one installed on this Mac; SyntheticBackend is made up.
public protocol FatfishBackend: Sendable {
    /// One `fatfish rpc` request line, and the reply line that answers `id`.
    func rpc(_ line: Data, id: Int) async throws(FatfishError) -> Data
    /// One `fatfish <arguments>` run to its end: what it printed. A refusal is a line of that.
    func run(_ arguments: [String], stdin: Data?) async throws(FatfishError) -> Data
}

public struct InitResult: Hashable, Sendable {
    public let keyPath: String?
    public let journalPath: String?
    public let alreadyInitialized: Bool

    public init(keyPath: String? = nil, journalPath: String? = nil, alreadyInitialized: Bool = false) {
        self.keyPath = keyPath
        self.journalPath = journalPath
        self.alreadyInitialized = alreadyInitialized
    }
}

public enum SourceAction: String, Hashable, Sendable {
    case enable, disable, pause, resume
}

public enum ForgetSelector: Hashable, Sendable {
    case item(String)
    case everything

    fileprivate var arguments: [String] {
        switch self {
        case .item(let id): ["--id", id]
        case .everything: ["--all"]
        }
    }
}

/// The journal, as the app asks for it. Every answer comes from `fatfish` through a backend: over
/// `fatfish rpc`, or one run per request for commands `rpc` doesn't carry.
public actor FatfishClient {
    public static let maxSyncSlices = 120

    private let backend: any FatfishBackend
    private var nextID = 0

    public init(backend: any FatfishBackend) {
        self.backend = backend
    }

    public func status() async throws(FatfishError) -> JournalStatus {
        try await send(.status, as: StatusReply.self).status
    }

    /// Creates the owner-only key file and encrypted journal on an explicit user action.
    /// Never called automatically at launch; idempotent when already initialized.
    @discardableResult
    public func initialize() async throws(FatfishError) -> InitResult {
        try await run(["init"], as: InitReply.self).result
    }

    /// The newest moments, newest first, with every referenced item hydrated in a single warm RPC call.
    public func moments(in scope: SearchScope = .all) async throws(FatfishError) -> [Moment] {
        try await send(
            .moments(RPCQuery(feeders: scope.feeders, hasImage: scope.hasImage), includeItems: true),
            as: MomentsReply.self
        )
        .hydratedMoments()
    }

    /// Ask the warm engine once, independently of any timeline search or category.
    /// This path hydrates bounded text excerpts. It never requests image bytes.
    public func interviewHistory() async throws(FatfishError) -> [Moment] {
        try await send(
            .moments(RPCQuery(limit: 100, snippetBytes: 800), includeItems: true),
            as: MomentsReply.self
        ).hydratedMoments()
    }

    /// The moments that hold what matches every word of `terms`.
    public func search(_ terms: String, in scope: SearchScope = .all) async throws(FatfishError) -> [Moment] {
        Moment.grouped(try await items(.search(terms: terms, RPCQuery(feeders: scope.feeders, hasImage: scope.hasImage))))
    }

    /// One item's whole text, not the snippet a moment carries.
    public func text(of id: String) async throws(FatfishError) -> String {
        guard Self.isValidID(id) else { throw .usage }
        return try await send(.show(id: id), as: ShownItem.self).text
    }

    /// Has fatfish write the item's picture to an owner-only file over warm RPC, and says where it is.
    /// Throws `.notFound` or `.refused(code: "image_not_found")` when no picture exists, `.busy` on
    /// cancellation or journal contention, `.usage` on invalid IDs, and `.unreadable` on unsafe paths.
    public func image(of id: String) async throws(FatfishError) -> URL {
        guard Self.isValidID(id) else { throw .usage }
        guard !Task.isCancelled else { throw .busy }
        let rawPath = try await send(.showImage(id: id), as: ShownImage.self).imagePath
        guard Self.isSafeAbsolutePath(rawPath) else { throw .unreadable }
        return URL(fileURLWithPath: rawPath)
    }

    /// Returns visually similar items for `id` over warm `fatfish rpc` `"similar"`.
    /// Returns `[]` gracefully when an older CLI does not recognize `"similar"` (`.usage`)
    /// or when the item / its image is not found (`.notFound` / `"image_not_found"`).
    public func similar(
        to id: String,
        limit: Int = 6,
        maxDistance: Double? = nil
    ) async throws(FatfishError) -> [SimilarHit] {
        guard Self.isValidID(id) else { throw .usage }
        do throws(FatfishError) {
            let replies = try await send(
                .similar(itemID: id, limit: limit, maxDistance: maxDistance),
                as: [SimilarHitReply].self)
            var results: [SimilarHit] = []
            results.reserveCapacity(replies.count)
            for reply in replies {
                results.append(try SimilarHit(reply: reply))
            }
            return results
        } catch .usage, .notFound, .refused(code: "image_not_found") {
            return []
        }
    }

    public func note(_ text: String) async -> CaptureOutcome {
        await store(.note(text: text), app: Feeder.note.label)
    }

    /// Stores a user-provided image note via `fatfish ingest --feeder note --image - --json`.
    public func ingestImageNote(payload: Data) async -> CaptureOutcome {
        do {
            let stdout = try await backend.run(["ingest", "--feeder", "note", "--image", "-", "--json"], stdin: payload)
            return CaptureOutcome(reply: try RPCCodec.result(StoreReply.self, stdout: stdout), app: Feeder.note.label)
        } catch {
            return CaptureOutcome(error: error)
        }
    }

    /// Stores the front window from its accessibility tree (WindowCaptureBridge).
    public func capture(window: Data, app: String) async -> CaptureOutcome {
        await store(.capture(window: window), app: app)
    }

    /// Stores the front window together with its screenshot via `fatfish capture --image --json`
    /// (routed through the 4-layer appshot pipeline in `src/appshot/mod.rs`).
    public func captureWithImage(window: Data, app: String) async -> CaptureOutcome {
        do {
            let stdout = try await backend.run(["capture", "--image", "--json"], stdin: window)
            return CaptureOutcome(reply: try RPCCodec.result(StoreReply.self, stdout: stdout), app: app)
        } catch {
            return CaptureOutcome(error: error)
        }
    }

    public func setSource(_ feeder: Feeder, _ action: SourceAction) async throws(FatfishError) {
        _ = try await run(["source", action.rawValue, feeder.cliName], as: Done.self)
    }

    /// One user action, one writer transaction. The app explicitly includes window pictures.
    public func setAllCapture(_ on: Bool) async throws(FatfishError) {
        let arguments = on ? ["source", "enable", "all", "--images"] : ["source", "disable", "all"]
        let reply = try await run(arguments, as: Done.self)
        guard reply.ok else { throw .unreadable }
    }

    /// Windows only: keep a window's pixels beside its text, or stop.
    public func setWindowImages(_ on: Bool) async throws(FatfishError) {
        _ = try await run(["source", on ? "enable" : "disable", Feeder.window.cliName, "--images"], as: Done.self)
    }

    /// Runs one bounded, resumable `fatfish rpc` `"sync"` slice for the given feeders.
    /// Callers must pass only consented feeders (`status.source(feeder).isOn`).
    public func syncRPC(feeders: [Feeder], budgetMs: Int = 250) async throws(FatfishError) -> RPCSyncResult {
        nextID += 1
        let id = nextID
        let line = RPCCodec.syncRequest(id: id, feeders: feeders, budgetMs: budgetMs)
        return try RPCCodec.result(RPCSyncResult.self, rpcReply: try await backend.rpc(line, id: id))
    }

    /// Runs the one-shot CLI feeder (`feed-shell`, `feed-transcripts`, `feed-codex`, `feed-cursor`).
    /// Callers must check consent (`status.source(feeder).isOn`) before calling.
    public func syncFeeder(_ feeder: Feeder) async throws(FatfishError) -> FeedSyncResult {
        guard let command = feeder.feedCommand else { throw .usage }
        let stdout = try await backend.run([command, "--json"], stdin: nil)
        return try RPCCodec.feedSyncResult(stdout: stdout)
    }

    /// Syncs ONLY the consented file-backed feeders whose state in `status` is ON (never `.off` or
    /// `.paused`) using resumable warm `fatfish rpc` `"sync"` slices, yielding between slices so
    /// user-initiated UI RPCs interleave cleanly. Falls back to the legacy one-shot `feed-*` CLI
    /// commands if the helper does not recognize `"cmd":"sync"` (`.usage` on the first slice).
    public func syncEnabledFeeders(
        using status: JournalStatus,
        feeders: [Feeder] = Feeder.syncableFeeders,
        budgetMs: Int = 250
    ) async -> Int {
        guard !Task.isCancelled else { return 0 }
        var seen: Set<Feeder> = []
        let enabled = feeders.filter { feeder in
            (feeder.feedCommand != nil || feeder == .note)
                && status.source(feeder).isOn
                && seen.insert(feeder).inserted
        }
        guard !enabled.isEmpty else { return 0 }

        var totalStored = 0
        for slice in 0..<Self.maxSyncSlices {
            guard !Task.isCancelled else { return totalStored }
            do {
                let result = try await syncRPC(feeders: enabled, budgetMs: budgetMs)
                totalStored += max(0, result.stored)
                if result.complete {
                    return totalStored
                }
            } catch .usage where slice == 0 {
                return await syncEnabledFeedersLegacy(enabled)
            } catch {
                // Stop cleanly on .busy, consent refusals, or transient RPC errors while returning
                // items already stored by earlier slices.
                return totalStored
            }
            guard !Task.isCancelled else { return totalStored }
            if slice + 1 < Self.maxSyncSlices {
                await Task.yield()
            }
        }
        return totalStored
    }

    private func syncEnabledFeedersLegacy(_ enabled: [Feeder]) async -> Int {
        var totalStored = 0
        for feeder in enabled {
            guard !Task.isCancelled else { break }
            guard feeder.feedCommand != nil else { continue }
            do {
                let result = try await syncFeeder(feeder)
                totalStored += result.stored
            } catch {
                // Skip .busy, consent refusals, or transient errors without aborting remaining feeders.
                continue
            }
        }
        return totalStored
    }

    /// Reads whether fatfish's opt-in global git post-commit hook is installed (`feed-git hook status --global`).
    public func gitGlobalHookStatus() async throws(FatfishError) -> GitHookState {
        let stdout = try await backend.run(["feed-git", "hook", "status", "--global", "--json"], stdin: nil)
        guard let state = try RPCCodec.gitHookState(stdout: stdout) else { throw .unreadable }
        return state
    }

    /// Installs fatfish's global git post-commit hook on explicit user request (`feed-git hook install --global`).
    /// Returns `.foreign` without overwriting when git's `core.hooksPath` is already set elsewhere.
    public func installGitGlobalHook() async throws(FatfishError) -> GitHookState {
        let stdout = try await backend.run(["feed-git", "hook", "install", "--global", "--json"], stdin: nil)
        if let state = try RPCCodec.gitHookState(stdout: stdout) {
            return state
        }
        let current = try await gitGlobalHookStatus()
        if current == .foreign { return .foreign }
        throw .refused(code: "git_hook_failed")
    }

    /// Removes fatfish's global git post-commit hook on explicit user request (`feed-git hook uninstall --global`).
    public func uninstallGitGlobalHook() async throws(FatfishError) -> GitHookState {
        let stdout = try await backend.run(["feed-git", "hook", "uninstall", "--global", "--json"], stdin: nil)
        guard let state = try RPCCodec.gitHookState(stdout: stdout) else { throw .unreadable }
        return state
    }

    /// Scans a local folder for git repos (depth 2) and backfills their last 30 days (`fatfish feed-git --scan <dir> --json`).
    public func scanGitRepos(in path: String) async throws(FatfishError) -> GitScanResult {
        guard Self.isSafeAbsolutePath(path) else { throw .usage }
        return try await run(["feed-git", "--scan", path], as: GitScanResult.self)
    }

    /// Lists canonical watched Markdown folders (`fatfish feed-markdown --list --json`).
    public func watchedMarkdownFolders() async throws(FatfishError) -> [String] {
        try await run(["feed-markdown", "--list"], as: WatchedFoldersReply.self).roots
    }

    /// Adds a local Markdown/Obsidian folder to watched folders and ingests it (`fatfish feed-markdown <dir> --watch --json`).
    public func watchMarkdownFolder(_ path: String) async throws(FatfishError) {
        guard Self.isSafeAbsolutePath(path) else { throw .usage }
        _ = try await backend.run(["feed-markdown", path, "--watch", "--json"], stdin: nil)
    }

    /// Removes a watched Markdown folder (`fatfish feed-markdown <dir> --unwatch --json`).
    public func unwatchMarkdownFolder(_ path: String) async throws(FatfishError) {
        guard Self.isSafeAbsolutePath(path) else { throw .usage }
        _ = try await run(["feed-markdown", path, "--unwatch"], as: Done.self)
    }

    /// Lists enabled opt-in extra agent adapters (`fatfish feed-sync --list-adapters --json`).
    public func enabledAgentAdapters() async throws(FatfishError) -> Set<ExtraAgentAdapter> {
        do throws(FatfishError) {
            let reply = try await run(["feed-sync", "--list-adapters"], as: AgentAdaptersReply.self)
            return Set(reply.adapters.compactMap(ExtraAgentAdapter.init(rawValue:)))
        } catch .usage {
            return []
        }
    }

    /// Enables or disables an opt-in extra agent adapter (`fatfish feed-sync --enable-adapter|--disable-adapter <name> --json`).
    public func setAgentAdapter(_ adapter: ExtraAgentAdapter, enabled: Bool) async throws(FatfishError) {
        let flag = enabled ? "--enable-adapter" : "--disable-adapter"
        _ = try await run(["feed-sync", flag, adapter.rawValue], as: Done.self)
    }

    /// What `forget` would delete, deleting nothing.
    public func forgetPreview(_ selector: ForgetSelector) async throws(FatfishError) -> ForgetPreview {
        if case .item(let id) = selector, !Self.isValidID(id) { throw .usage }
        return try await run(["forget"] + selector.arguments + ["--dry-run"], as: ForgetPreviewReply.self).preview
    }

    /// Deletes for good, returning both forgotten item and coverage-gap counts.
    @discardableResult
    public func forgetDetailed(_ selector: ForgetSelector) async throws(FatfishError) -> ForgetResult {
        if case .item(let id) = selector, !Self.isValidID(id) { throw .usage }
        let done = try await run(["forget"] + selector.arguments + (selector == .everything ? ["--yes"] : []), as: Done.self)
        return ForgetResult(items: done.forgotten ?? 0, gaps: done.forgottenGaps ?? 0)
    }

    /// Deletes for good, and says how many items went.
    @discardableResult
    public func forget(_ selector: ForgetSelector) async throws(FatfishError) -> Int {
        try await forgetDetailed(selector).items
    }

    private static func isValidID(_ id: String) -> Bool {
        !id.isEmpty && !id.hasPrefix("-") && !id.contains("\0")
    }

    /// Rejects relative paths, NUL bytes, and `..` segments.
    public static func isSafeAbsolutePath(_ path: String) -> Bool {
        guard path.hasPrefix("/"), !path.contains("\0") else { return false }
        return !path.split(separator: "/").contains("..")
    }

    private func items(_ request: RPCRequest) async throws(FatfishError) -> [MomentItem] {
        var items: [MomentItem] = []
        for hit in try await send(request, as: [Hit].self) { items.append(try MomentItem(hit: hit)) }
        return items
    }

    private func store(_ request: RPCRequest, app: String) async -> CaptureOutcome {
        do {
            return CaptureOutcome(reply: try await send(request, as: StoreReply.self), app: app)
        } catch {
            return CaptureOutcome(error: error)
        }
    }

    private func send<R: Decodable>(_ request: RPCRequest, as type: R.Type) async throws(FatfishError) -> R {
        nextID += 1
        return try RPCCodec.result(type, rpcReply: try await backend.rpc(request.line(id: nextID), id: nextID))
    }

    /// The commands `rpc` doesn't carry.
    private func run<R: Decodable>(_ arguments: [String], as type: R.Type) async throws(FatfishError) -> R {
        try RPCCodec.result(type, stdout: try await backend.run(arguments + ["--json"], stdin: nil))
    }
}
