import Foundation

/// Shared by the toolbar, menu bar and Dock. Window pause never suspends other sources.
public struct CaptureMenuState: Equatable, Sendable {
    public let isOn: Bool
    public let canChange: Bool
    public let canPause: Bool
    public let pausedUntil: Date?
    public let isPartial: Bool
    public let hasExclusions: Bool

    public init(
        isOn: Bool, canChange: Bool, canPause: Bool, pausedUntil: Date? = nil,
        isPartial: Bool = false, hasExclusions: Bool = false
    ) {
        self.isOn = isOn
        self.canChange = canChange
        self.canPause = isOn && canPause
        self.pausedUntil = pausedUntil
        self.isPartial = isPartial
        self.hasExclusions = hasExclusions
    }

    public var detail: String {
        if isPartial { return "Using your previous settings. Turn off to stop all capture." }
        return Self.summary(includingExclusions: hasExclusions)
    }

    public static func summary(includingExclusions: Bool) -> String {
        let summary = "Active window text and screenshots, shell history, agent chats, Git and notes."
        return includingExclusions ? summary + " Turning this on includes previously excluded apps." : summary
    }

    public func pauseTitle(at now: Date = .now) -> String {
        guard let pausedUntil, pausedUntil > now else { return "Pause windows for 30 min" }
        let minutes = Int(ceil(pausedUntil.timeIntervalSince(now) / 60))
        return "Resume window capture (\(minutes)m left)"
    }
}

/// Opt-in extra coding-agent transcript adapters supported by `fatfish feed-sync`.
/// Every adapter is off by default until explicitly enabled by the user.
public enum ExtraAgentAdapter: String, CaseIterable, Identifiable, Hashable, Sendable {
    case gemini
    case opencode
    case aider
    case amp
    case cline
    case continueChat = "continue"
    case copilot
    case droid
    case goose
    case kilo
    case pi
    case roo

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .gemini: "Gemini CLI"
        case .opencode: "OpenCode"
        case .aider: "Aider"
        case .amp: "Amp"
        case .cline: "Cline"
        case .continueChat: "Continue"
        case .copilot: "VS Code Chat (Copilot)"
        case .droid: "Droid"
        case .goose: "Goose"
        case .kilo: "Kilo Code"
        case .pi: "Pi"
        case .roo: "Roo Code"
        }
    }

    public var summary: String {
        switch self {
        case .gemini: "Local Gemini CLI session history under ~/.gemini"
        case .opencode: "Local OpenCode conversations under ~/.local/share/opencode"
        case .aider: "Local .aider.input.history files in watched folders or home"
        case .amp: "Local Amp thread files"
        case .cline: "Cline task messages in VS Code and compatible editors"
        case .continueChat: "Local Continue session files"
        case .copilot: "All workspace chat JSON sessions in VS Code and compatible editors"
        case .droid: "Factory Droid message logs"
        case .goose: "Legacy Goose JSONL sessions"
        case .kilo: "Kilo Code task messages in VS Code and compatible editors"
        case .pi: "Local Pi coding agent sessions"
        case .roo: "Roo Code task messages in VS Code and compatible editors"
        }
    }

    public var glyph: SupportedAppGlyph {
        switch self {
        case .gemini: .gemini
        case .opencode: .opencode
        case .aider: .aider
        case .amp: .amp
        case .cline: .vscode
        case .continueChat: .vscode
        case .copilot: .copilot
        case .droid: .terminal
        case .goose: .goose
        case .kilo: .vscode
        case .pi: .terminal
        case .roo: .vscode
        }
    }
}

/// Snapshot of the currently focused macOS window inspected before deciding whether to auto-capture.
public struct AutoCaptureCandidate: Equatable, Hashable, Sendable {
    public let bundleID: String?
    public let appName: String
    public let windowTitle: String

    public init(bundleID: String?, appName: String, windowTitle: String) {
        self.bundleID = bundleID
        self.appName = appName
        self.windowTitle = windowTitle
    }

    /// Stable normalized key for comparing whether the user is still looking at the exact same window/tab.
    public var dedupKey: String {
        let appPart = (bundleID?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
            .flatMap { $0.isEmpty ? nil : $0 }
            ?? appName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let titlePart = windowTitle
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .split(whereSeparator: \.isWhitespace)
            .joined(separator: " ")
        return "\(appPart)\u{0}\(titlePart)"
    }
}

/// Tuning knobs for calm, opt-in passive window auto-capture.
public struct AutoCapturePolicy: Equatable, Sendable {
    /// Settling delay after switching apps so rapid ⌘Tab hops never spam captures.
    public let dwellSeconds: TimeInterval
    /// Quiet periodic check interval while staying active inside one app (detects tab/file changes).
    public let pollIntervalSeconds: TimeInterval
    /// Minimum time before re-capturing the exact same `(app, windowTitle)` while staying on it.
    public let sameWindowCooldownSeconds: TimeInterval
    /// Global floor between any two auto-captures so rapid app hopping stays calm.
    public let minCaptureIntervalSeconds: TimeInterval
    /// Skip auto-capture when the person has been idle for at least this many seconds.
    public let maxIdleSeconds: TimeInterval
    /// Cooldown after a privacy refusal (e.g. password field) on the same window so we don't spin.
    public let refusalCooldownSeconds: TimeInterval

    public static let `default` = AutoCapturePolicy()

    public init(
        dwellSeconds: TimeInterval = 2.5,
        pollIntervalSeconds: TimeInterval = 30.0,
        sameWindowCooldownSeconds: TimeInterval = 120.0,
        minCaptureIntervalSeconds: TimeInterval = 8.0,
        maxIdleSeconds: TimeInterval = 60.0,
        refusalCooldownSeconds: TimeInterval = 60.0
    ) {
        self.dwellSeconds = dwellSeconds
        self.pollIntervalSeconds = pollIntervalSeconds
        self.sameWindowCooldownSeconds = sameWindowCooldownSeconds
        self.minCaptureIntervalSeconds = minCaptureIntervalSeconds
        self.maxIdleSeconds = maxIdleSeconds
        self.refusalCooldownSeconds = refusalCooldownSeconds
    }
}

public enum AutoCaptureSkipReason: Equatable, Sendable {
    case autoCaptureOff
    case windowSourceOff
    case paused
    case onboardRecording
    case screenLocked
    case userIdle
    case excludedApp
    case privateWindow
    case globalCooldown
    case sameWindowCooldown
    case refusalCooldown
}

public enum AutoCaptureDecision: Equatable, Sendable {
    case capture
    case skip(AutoCaptureSkipReason)
}

/// Pure, testable decision gate for opt-in passive window auto-capture.
public struct AutoCaptureGateState: Equatable, Sendable {
    public let policy: AutoCapturePolicy
    public private(set) var lastCapturedKey: String?
    public private(set) var lastCapturedAt: Date?
    public private(set) var lastRefusedKey: String?
    public private(set) var lastRefusedAt: Date?

    public init(policy: AutoCapturePolicy = .default) {
        self.policy = policy
    }

    public func evaluate(
        candidate: AutoCaptureCandidate,
        now: Date,
        idleSeconds: TimeInterval,
        screenLocked: Bool,
        windowSourceOn: Bool,
        autoCaptureEnabled: Bool,
        onboardRecording: Bool,
        userExcludedApps: Set<String> = [],
        pausedUntil: Date? = nil
    ) -> AutoCaptureDecision {
        guard autoCaptureEnabled else { return .skip(.autoCaptureOff) }
        guard windowSourceOn else { return .skip(.windowSourceOff) }
        if let pausedUntil, now < pausedUntil {
            return .skip(.paused)
        }
        guard !onboardRecording else { return .skip(.onboardRecording) }
        guard !screenLocked else { return .skip(.screenLocked) }
        guard idleSeconds < policy.maxIdleSeconds else { return .skip(.userIdle) }

        if WindowExclusion.isExcludedApp(bundleID: candidate.bundleID, appName: candidate.appName)
            || Self.isUserExcluded(
                bundleID: candidate.bundleID,
                appName: candidate.appName,
                excludedApps: userExcludedApps
            )
        {
            return .skip(.excludedApp)
        }
        if let titleReason = WindowExclusion.checkWindowTitle(
            candidate.windowTitle,
            bundleID: candidate.bundleID,
            appName: candidate.appName
        ) {
            return .skip(titleReason == .privateWindow ? .privateWindow : .excludedApp)
        }

        let key = candidate.dedupKey
        if let lastRefusedAt, lastRefusedKey == key,
            now.timeIntervalSince(lastRefusedAt) < policy.refusalCooldownSeconds
        {
            return .skip(.refusalCooldown)
        }

        if let lastCapturedAt {
            let elapsed = now.timeIntervalSince(lastCapturedAt)
            if elapsed < policy.minCaptureIntervalSeconds {
                return .skip(.globalCooldown)
            }
            if lastCapturedKey == key && elapsed < policy.sameWindowCooldownSeconds {
                return .skip(.sameWindowCooldown)
            }
        }

        return .capture
    }

    public mutating func recordCaptured(_ candidate: AutoCaptureCandidate, at now: Date) {
        lastCapturedKey = candidate.dedupKey
        lastCapturedAt = now
        if lastRefusedKey == candidate.dedupKey {
            lastRefusedKey = nil
            lastRefusedAt = nil
        }
    }

    public mutating func recordRefused(_ candidate: AutoCaptureCandidate, at now: Date) {
        lastRefusedKey = candidate.dedupKey
        lastRefusedAt = now
    }

    public mutating func reset() {
        lastCapturedKey = nil
        lastCapturedAt = nil
        lastRefusedKey = nil
        lastRefusedAt = nil
    }

    public static func isUserExcluded(
        bundleID: String?,
        appName: String,
        excludedApps: Set<String>
    ) -> Bool {
        guard !excludedApps.isEmpty else { return false }
        let normalized = Set(
            excludedApps
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
                .filter { !$0.isEmpty }
        )
        guard !normalized.isEmpty else { return false }
        let nameKey = appName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if !nameKey.isEmpty, normalized.contains(nameKey) {
            return true
        }
        if let bundleKey = bundleID?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
            !bundleKey.isEmpty,
            normalized.contains(bundleKey)
        {
            return true
        }
        return false
    }
}

/// One local Obsidian vault discovered from Obsidian's metadata file for strictly opt-in watching.
public struct ObsidianVaultSuggestion: Equatable, Hashable, Identifiable, Sendable {
    public let path: String
    public let name: String

    public var id: String { path }

    public init(path: String, name: String) {
        self.path = path
        self.name = name
    }
}

/// Pure, read-only parser for Obsidian's `obsidian.json` vault registry.
/// Never reads markdown files inside any vault and never auto-watches anything.
public enum ObsidianVaultDiscovery {
    private static let maxConfigBytes = 1024 * 1024

    public static func defaultConfigURL() -> URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/obsidian/obsidian.json")
    }

    public static func parseVaults(from data: Data) -> [ObsidianVaultSuggestion] {
        guard data.count <= maxConfigBytes,
            let root = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
            let vaults = root["vaults"] as? [String: Any]
        else { return [] }

        var seen: Set<String> = []
        var result: [ObsidianVaultSuggestion] = []
        for entry in vaults.values {
            guard let dict = entry as? [String: Any],
                let rawPath = dict["path"] as? String
            else { continue }
            let cleanPath = normalizePath(rawPath)
            guard FatfishClient.isSafeAbsolutePath(cleanPath), seen.insert(cleanPath).inserted else {
                continue
            }
            let name = URL(fileURLWithPath: cleanPath).lastPathComponent
            guard !name.isEmpty, name != "/" else { continue }
            result.append(ObsidianVaultSuggestion(path: cleanPath, name: name))
        }
        return result.sorted { lhs, rhs in
            let order = lhs.name.localizedCaseInsensitiveCompare(rhs.name)
            if order != .orderedSame { return order == .orderedAscending }
            return lhs.path < rhs.path
        }
    }

    public static func unwatchedSuggestions(
        from vaults: [ObsidianVaultSuggestion],
        watchedFolders: [String]
    ) -> [ObsidianVaultSuggestion] {
        let watched = Set(watchedFolders.map(normalizePath))
        return vaults.filter { !watched.contains(normalizePath($0.path)) }
    }

    /// Reads local Obsidian vault registry metadata only (never touches vault contents) and returns
    /// existing non-symlink directories suitable for one-click opt-in watching.
    public static func discoverLocalVaults(configURL: URL = defaultConfigURL()) -> [ObsidianVaultSuggestion] {
        guard let values = try? configURL.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]),
            values.isRegularFile == true,
            values.isSymbolicLink != true,
            (values.fileSize ?? 0) <= maxConfigBytes,
            let data = try? Data(contentsOf: configURL, options: .mappedIfSafe)
        else { return [] }

        return parseVaults(from: data).filter { suggestion in
            let url = URL(fileURLWithPath: suggestion.path)
            guard let meta = try? url.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey]) else {
                return false
            }
            return meta.isDirectory == true && meta.isSymbolicLink != true
        }
    }

    /// On-demand suggestions only. Check directory metadata without listing notes.
    public static func markdownFolders(home: URL) -> [ObsidianVaultSuggestion] {
        let documents = home.appendingPathComponent("Documents", isDirectory: true)
        let keys: Set<URLResourceKey> = [.isDirectoryKey, .isSymbolicLinkKey]
        func directory(_ url: URL) -> Bool {
            guard let meta = try? url.resourceValues(forKeys: keys) else { return false }
            return meta.isDirectory == true && meta.isSymbolicLink != true
        }
        guard directory(documents) else { return [] }
        return ["Bear", "Craft", "iA Writer", "Logseq", "Notion", "Zettlr"].compactMap { name in
            let url = documents.appendingPathComponent(name, isDirectory: true)
            guard directory(url) else { return nil }
            return ObsidianVaultSuggestion(path: url.path, name: name)
        }
    }

    private static func normalizePath(_ raw: String) -> String {
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        while trimmed.count > 1 && trimmed.hasSuffix("/") {
            trimmed.removeLast()
        }
        return trimmed
    }
}

/// Zero-network local MCP setup snippets matching `fatfish mcp --print-config`.
public enum MCPSetupSnippet {
    public static let configJSON = """
    {
      "mcpServers": {
        "fatfish": {
          "command": "fatfish",
          "args": ["mcp"]
        }
      }
    }
    """

    public static let claudeCodeCommand = "claude mcp add fatfish -- fatfish mcp"
}
