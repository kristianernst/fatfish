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

    /// The newest moments, newest first. Hydrates any older item IDs clustered by `recent --moments`
    /// beyond the first 50 `recent` hits via batch `rpc show` so older moments are not silently dropped.
    public func moments(in scope: SearchScope = .all) async throws(FatfishError) -> [Moment] {
        var allItems = try await items(.recent(RPCQuery(feeders: scope.feeders)))
        guard !allItems.isEmpty else { return [] }
        let args = ["recent", "--limit", "\(min(allItems.count, 50))", "--snippet-bytes", "120"]
            + scope.feeders.flatMap { ["--feeder", $0.rawValue] }
            + ["--moments"]
        let reply = try await run(args, as: MomentsReply.self)
        let knownIDs = Set(allItems.map(\.id))
        var missingIDs: [String] = []
        var queuedMissing: Set<String> = []
        for entry in reply.moments {
            for itemID in entry.itemIds where !knownIDs.contains(itemID) && queuedMissing.insert(itemID).inserted {
                missingIDs.append(itemID)
                if missingIDs.count >= 200 { break }
            }
            if missingIDs.count >= 200 { break }
        }
        if !missingIDs.isEmpty {
            for start in stride(from: 0, to: missingIDs.count, by: 100) {
                let batch = Array(missingIDs[start..<min(start + 100, missingIDs.count)])
                if let fetched = try? await send(.showMany(ids: batch), as: [ShownHit].self) {
                    for shown in fetched {
                        if let item = try? MomentItem(hit: shown.hit) {
                            allItems.append(item)
                        }
                    }
                }
            }
        }
        return try reply.moments(of: allItems)
    }

    /// The moments that hold what matches every word of `terms`.
    public func search(_ terms: String, in scope: SearchScope = .all) async throws(FatfishError) -> [Moment] {
        Moment.grouped(try await items(.search(terms: terms, RPCQuery(feeders: scope.feeders))))
    }

    /// One item's whole text, not the snippet a moment carries.
    public func text(of id: String) async throws(FatfishError) -> String {
        guard Self.isValidID(id) else { throw .usage }
        return try await send(.show(id: id), as: ShownItem.self).text
    }

    /// Has fatfish write the item's picture to an owner-only file, and says where it is. Nil when
    /// the item has no picture, the path is unsafe, or this fatfish keeps none.
    public func image(of id: String) async -> URL? {
        guard Self.isValidID(id) else { return nil }
        guard let rawPath = (try? await run(["show", "--id", id, "--image"], as: ShownItem.self))?.imagePath,
            Self.isSafeAbsolutePath(rawPath)
        else { return nil }
        return URL(fileURLWithPath: rawPath)
    }

    public func note(_ text: String) async -> CaptureOutcome {
        await store(.note(text: text), app: Feeder.note.label)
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

    /// Windows only: keep a window's pixels beside its text, or stop.
    public func setWindowImages(_ on: Bool) async throws(FatfishError) {
        _ = try await run(["source", on ? "enable" : "disable", Feeder.window.cliName, "--images"], as: Done.self)
    }

    /// Runs the one-shot CLI feeder (`feed-shell`, `feed-transcripts`, `feed-codex`, `feed-cursor`).
    /// Callers must check consent (`status.source(feeder).isOn`) before calling.
    public func syncFeeder(_ feeder: Feeder) async throws(FatfishError) -> FeedSyncResult {
        guard let command = feeder.feedCommand else { throw .usage }
        let stdout = try await backend.run([command, "--json"], stdin: nil)
        return try RPCCodec.feedSyncResult(stdout: stdout)
    }

    /// Syncs ONLY the file-backed feeders whose consent state in `status` is ON (never `.off` or
    /// `.paused`). Skips `.busy` or consent refusals cleanly and returns total newly stored items.
    public func syncEnabledFeeders(
        using status: JournalStatus,
        feeders: [Feeder] = Feeder.syncableFeeders
    ) async -> Int {
        var totalStored = 0
        for feeder in feeders {
            guard !Task.isCancelled else { break }
            guard feeder.feedCommand != nil, status.source(feeder).isOn else { continue }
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

    private static func isSafeAbsolutePath(_ path: String) -> Bool {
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
