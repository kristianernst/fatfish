import Foundation

/// Opt-in extra coding-agent transcript adapters supported by `fatfish feed-sync`.
/// Every adapter is off by default until explicitly enabled by the user.
public enum ExtraAgentAdapter: String, CaseIterable, Identifiable, Hashable, Sendable {
    case gemini
    case opencode
    case aider

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .gemini: "Gemini CLI"
        case .opencode: "OpenCode"
        case .aider: "Aider"
        }
    }

    public var summary: String {
        switch self {
        case .gemini: "Local Gemini CLI session history under ~/.gemini"
        case .opencode: "Local OpenCode conversations under ~/.local/share/opencode"
        case .aider: "Local .aider.input.history files in watched folders or home"
        }
    }

    public var glyph: SupportedAppGlyph {
        switch self {
        case .gemini: .gemini
        case .opencode: .opencode
        case .aider: .aider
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
        onboardRecording: Bool
    ) -> AutoCaptureDecision {
        guard autoCaptureEnabled else { return .skip(.autoCaptureOff) }
        guard windowSourceOn else { return .skip(.windowSourceOff) }
        guard !onboardRecording else { return .skip(.onboardRecording) }
        guard !screenLocked else { return .skip(.screenLocked) }
        guard idleSeconds < policy.maxIdleSeconds else { return .skip(.userIdle) }

        if WindowExclusion.isExcludedApp(bundleID: candidate.bundleID, appName: candidate.appName) {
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
