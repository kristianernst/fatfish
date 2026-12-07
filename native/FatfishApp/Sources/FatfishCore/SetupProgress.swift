import Foundation

/// Steps of the in-app first-run setup flow.
public enum SetupStep: String, CaseIterable, Hashable, Sendable {
    case journal, permissions, sources

    public var index: Int {
        switch self {
        case .journal: 0
        case .permissions: 1
        case .sources: 2
        }
    }

    /// Steps persisted across an app restart (e.g. macOS Quit & Reopen after granting Screen Recording).
    public var isPersisted: Bool {
        self == .permissions || self == .sources
    }
}

/// Persists only the in-progress onboarding step across app restarts so macOS's Quit & Reopen
/// after granting Screen Recording returns the person right where they left off.
public enum SetupProgressStore {
    public static let key = "fatfish.firstRunSetup.pendingStep"

    public static func load(from defaults: UserDefaults = .standard) -> SetupStep? {
        guard let raw = defaults.string(forKey: key),
            let step = SetupStep(rawValue: raw),
            step.isPersisted
        else { return nil }
        return step
    }

    public static func save(_ step: SetupStep?, to defaults: UserDefaults = .standard) {
        if let step, step.isPersisted {
            defaults.set(step.rawValue, forKey: key)
        } else {
            defaults.removeObject(forKey: key)
        }
    }
}
