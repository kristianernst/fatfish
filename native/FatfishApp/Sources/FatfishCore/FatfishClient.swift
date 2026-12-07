import Foundation

/// A `fatfish` to talk to. FatfishTransport is the one installed on this Mac; SyntheticBackend is made up.
public protocol FatfishBackend: Sendable {
    /// Changes when the underlying `fatfish` binary is upgraded so cached capability latches reset.
    nonisolated var capabilityVersion: UInt64 { get }
    /// One `fatfish rpc` request line, and the reply line that answers `id`. Nil when this
    /// fatfish has no `rpc`.
    func rpc(_ line: Data, id: Int) async throws(FatfishError) -> Data?
    /// One `fatfish <arguments>` run to its end: what it printed. A refusal is a line of that.
    func run(_ arguments: [String], stdin: Data?) async throws(FatfishError) -> Data
}

public extension FatfishBackend {
    nonisolated var capabilityVersion: UInt64 { 0 }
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
/// `fatfish rpc` when there is one, else one run per request.
public actor FatfishClient {
    private let backend: any FatfishBackend
    private var nextID = 0
    private var hasRPC = true
    /// Cleared the first time this fatfish turns `recent --moments` down.
    private var serverGroupsMoments = true
    private var lastCapabilityVersion: UInt64

    public init(backend: any FatfishBackend) {
        self.backend = backend
        self.lastCapabilityVersion = backend.capabilityVersion
    }

    private func syncBackendCapabilities() {
        let current = backend.capabilityVersion
        if current != lastCapabilityVersion {
            lastCapabilityVersion = current
            hasRPC = true
            serverGroupsMoments = true
        }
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

    /// The newest moments, newest first.
    public func moments(in scope: SearchScope = .all) async throws(FatfishError) -> [Moment] {
        syncBackendCapabilities()
        let recent = RPCRequest.recent(RPCQuery(feeders: scope.feeders))
        let items = try await items(recent)
        guard !items.isEmpty else { return [] }
        syncBackendCapabilities()
        if serverGroupsMoments {
            let capabilityAtStart = lastCapabilityVersion
            let momentsQuery = RPCQuery(feeders: scope.feeders, limit: min(items.count, 50), snippetBytes: 120)
            do {
                return try RPCCodec.result(
                    MomentsReply.self,
                    stdout: try await backend.run(RPCRequest.recent(momentsQuery).arguments + ["--moments"], stdin: nil)
                ).moments(of: items)
            } catch .usage, .unreadable {
                if lastCapabilityVersion == capabilityAtStart {
                    serverGroupsMoments = false
                }
            }
        }
        return Moment.grouped(items)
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

    public func setSource(_ feeder: Feeder, _ action: SourceAction) async throws(FatfishError) {
        _ = try await run(["source", action.rawValue, feeder.cliName], as: Done.self)
    }

    /// Windows only: keep a window's pixels beside its text, or stop.
    public func setWindowImages(_ on: Bool) async throws(FatfishError) {
        _ = try await run(["source", on ? "enable" : "disable", Feeder.window.cliName, "--images"], as: Done.self)
    }

    /// What `forget` would delete, deleting nothing.
    public func forgetPreview(_ selector: ForgetSelector) async throws(FatfishError) -> ForgetPreview {
        if case .item(let id) = selector, !Self.isValidID(id) { throw .usage }
        return try await run(["forget"] + selector.arguments + ["--dry-run"], as: ForgetPreviewReply.self).preview
    }

    /// Deletes for good, and says how many items went.
    @discardableResult
    public func forget(_ selector: ForgetSelector) async throws(FatfishError) -> Int {
        if case .item(let id) = selector, !Self.isValidID(id) { throw .usage }
        return try await run(["forget"] + selector.arguments + (selector == .everything ? ["--yes"] : []), as: Done.self).forgotten ?? 0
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
        syncBackendCapabilities()
        if hasRPC {
            let capabilityAtStart = lastCapabilityVersion
            nextID += 1
            if let reply = try await backend.rpc(request.line(id: nextID), id: nextID) {
                return try RPCCodec.result(type, rpcReply: reply)
            }
            if lastCapabilityVersion == capabilityAtStart {
                hasRPC = false
            }
        }
        return try RPCCodec.result(type, stdout: try await backend.run(request.arguments, stdin: request.stdin), itemLines: request.printsItems)
    }

    /// The commands `rpc` doesn't carry.
    private func run<R: Decodable>(_ arguments: [String], as type: R.Type) async throws(FatfishError) -> R {
        try RPCCodec.result(type, stdout: try await backend.run(arguments + ["--json"], stdin: nil))
    }
}
