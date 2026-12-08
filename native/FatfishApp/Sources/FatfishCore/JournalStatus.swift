import Foundation

public struct SourceStatus: Identifiable, Hashable, Sendable {
    public enum State: String, Hashable, Sendable {
        case live, idle, failed, enabled, paused, off
    }

    public let feeder: Feeder
    public let state: State
    public let lastActiveAt: Date?
    /// Windows only: pixels are kept beside the text.
    public let imagesEnabled: Bool

    public var id: Feeder { feeder }

    /// The person said yes and has not paused it.
    public var isOn: Bool { state != .off && state != .paused }

    public init(feeder: Feeder, state: State, lastActiveAt: Date? = nil, imagesEnabled: Bool = false) {
        self.feeder = feeder
        self.state = state
        self.lastActiveAt = lastActiveAt
        self.imagesEnabled = imagesEnabled
    }
}

/// `fatfish status`: whether capture is on and whole.
public struct JournalStatus: Hashable, Sendable {
    public enum Continuity: Hashable, Sendable {
        /// Nothing captured yet.
        case firstRun
        case healthy
        /// Some capture may be missing since then.
        case gap(since: Date?, feeder: Feeder?)
    }

    public let captureEnabled: Bool
    public let continuity: Continuity
    /// The sources the person has turned on, off or paused. One never configured is left out.
    public let sources: [SourceStatus]
    /// True while `fatfish feed-git hook install --global` is active in git's global `core.hooksPath`.
    public let globalGitHookInstalled: Bool

    public init(
        captureEnabled: Bool,
        continuity: Continuity,
        sources: [SourceStatus],
        globalGitHookInstalled: Bool = false
    ) {
        self.captureEnabled = captureEnabled
        self.continuity = continuity
        self.sources = sources
        self.globalGitHookInstalled = globalGitHookInstalled
    }

    /// Off for a source the person never configured.
    public func source(_ feeder: Feeder) -> SourceStatus {
        sources.first { $0.feeder == feeder } ?? SourceStatus(feeder: feeder, state: .off)
    }
}

/// Summary of one `fatfish feed-* --json` run.
public struct FeedSyncResult: Hashable, Sendable {
    public let stored: Int
    public let duplicates: Int
    public let rejected: Int
    public let gaps: Int

    public init(stored: Int = 0, duplicates: Int = 0, rejected: Int = 0, gaps: Int = 0) {
        self.stored = stored
        self.duplicates = duplicates
        self.rejected = rejected
        self.gaps = gaps
    }
}

/// State of fatfish's opt-in global git post-commit hook (`fatfish feed-git hook status --global`).
public enum GitHookState: String, Hashable, Sendable {
    case installed
    case absent
    case foreign
}

/// `fatfish forget --dry-run`: what would go.
public struct ForgetPreview: Hashable, Sendable {
    public let items: Int
    public let gaps: Int
    public let firstAt: Date?
    public let lastAt: Date?

    public var hasAnythingToForget: Bool { items > 0 || gaps > 0 }

    public init(items: Int, gaps: Int = 0, firstAt: Date? = nil, lastAt: Date? = nil) {
        self.items = items
        self.gaps = gaps
        self.firstAt = firstAt
        self.lastAt = lastAt
    }
}

/// `fatfish forget`: counts of items and coverage gaps deleted.
public struct ForgetResult: Hashable, Sendable {
    public let items: Int
    public let gaps: Int

    public init(items: Int, gaps: Int = 0) {
        self.items = items
        self.gaps = gaps
    }
}

/// Microphone permission state, read passively via `AVCaptureDevice.authorizationStatus`.
public enum MicrophoneAccess: String, Hashable, Sendable {
    /// Never asked yet: an explicit click can show macOS's native 1-click Allow dialog.
    case notDetermined
    case allowed
    /// Previously denied or restricted: macOS lists fatfish in System Settings -> Microphone.
    case denied
}

/// What macOS lets this app do, read without asking.
public struct PermissionStatus: Hashable, Sendable {
    public let accessibility: Bool
    public let screenRecording: Bool
    public let microphoneAccess: MicrophoneAccess

    public var microphone: Bool { microphoneAccess == .allowed }
    public var allCaptureAllowed: Bool { accessibility && screenRecording }
    public var allAllowed: Bool { accessibility && screenRecording && microphone }

    public init(accessibility: Bool, screenRecording: Bool, microphoneAccess: MicrophoneAccess) {
        self.accessibility = accessibility
        self.screenRecording = screenRecording
        self.microphoneAccess = microphoneAccess
    }

    public init(accessibility: Bool, screenRecording: Bool, microphone: Bool = false) {
        self.accessibility = accessibility
        self.screenRecording = screenRecording
        self.microphoneAccess = microphone ? .allowed : .notDetermined
    }
}
