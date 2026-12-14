import Foundation

/// Update tags are stable numeric versions. An installed alpha identifies
/// itself separately, so a stable release with the same base can replace it.
public struct AppVersion: Comparable, Hashable, Sendable, CustomStringConvertible {
    public let major: Int
    public let minor: Int
    public let patch: Int
    public let alpha: Int?

    public static var installed: AppVersion {
        let info = Bundle.main.infoDictionary
        let base = info?["CFBundleShortVersionString"] as? String ?? "0.0.0"
        let channel = info?["FatfishPrerelease"] as? String
        return AppVersion(parsing: base, prerelease: channel)
            ?? AppVersion(parsing: base)
            ?? AppVersion(major: 0, minor: 0, patch: 0)!
    }

    public init?(major: Int, minor: Int, patch: Int) {
        guard major >= 0, minor >= 0, patch >= 0 else { return nil }
        self.major = major
        self.minor = minor
        self.patch = patch
        self.alpha = nil
    }

    public init?(parsing raw: String, prerelease: String? = nil) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let body = trimmed.hasPrefix("v") || trimmed.hasPrefix("V") ? String(trimmed.dropFirst()) : trimmed
        let parts = body.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3 else { return nil }
        var nums: [Int] = []
        nums.reserveCapacity(3)
        for part in parts {
            guard !part.isEmpty, part.allSatisfy({ $0.isASCII && $0.isNumber }), let value = Int(part), value >= 0 else {
                return nil
            }
            nums.append(value)
        }
        self.major = nums[0]
        self.minor = nums[1]
        self.patch = nums[2]
        if let prerelease {
            guard prerelease.hasPrefix("alpha."),
                  let number = Int(prerelease.dropFirst("alpha.".count)),
                  number > 0, prerelease == "alpha.\(number)" else { return nil }
            alpha = number
        } else {
            alpha = nil
        }
    }

    public var tag: String { "v\(description)" }
    public var description: String {
        "\(major).\(minor).\(patch)" + (alpha.map { "-alpha.\($0)" } ?? "")
    }

    public static func < (lhs: AppVersion, rhs: AppVersion) -> Bool {
        let a = (lhs.major, lhs.minor, lhs.patch)
        let b = (rhs.major, rhs.minor, rhs.patch)
        if a != b { return a < b }
        guard let left = lhs.alpha else { return false }
        guard let right = rhs.alpha else { return true }
        return left < right
    }
}

/// A verified stable release available from GitHub Releases.
public struct ReleaseUpdate: Hashable, Sendable {
    public static let allowedHost = "github.com"
    public static let repositoryPath = "/kristianernst/fatfish"
    public static let latestURL = URL(string: "https://github.com/kristianernst/fatfish/releases/latest")!
    public static let expectedArchiveName = "fatfish-macos-arm64.tar.gz"
    public static let expectedChecksumName = "fatfish-macos-arm64.tar.gz.sha256"

    public let version: AppVersion
    public var tag: String { version.tag }
    public var releaseURL: URL {
        URL(string: "https://\(Self.allowedHost)\(Self.repositoryPath)/releases/tag/\(tag)")!
    }
    public var archiveURL: URL {
        URL(string: "https://\(Self.allowedHost)\(Self.repositoryPath)/releases/download/\(tag)/\(Self.expectedArchiveName)")!
    }
    public var checksumURL: URL {
        URL(string: "https://\(Self.allowedHost)\(Self.repositoryPath)/releases/download/\(tag)/\(Self.expectedChecksumName)")!
    }

    public init(version: AppVersion) {
        self.version = version
    }

    /// Parses the release tag from GitHub's `302 Location` header (or final URL) for
    /// `https://github.com/kristianernst/fatfish/releases/latest`.
    /// Rejects any non-HTTPS URL, foreign host, unexpected path, or non-semver tag.
    public static func parseVersion(fromRedirectLocation location: String) -> AppVersion? {
        let trimmed = location.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let url: URL?
        if trimmed.hasPrefix("/") {
            url = URL(string: "https://\(allowedHost)\(trimmed)")
        } else {
            url = URL(string: trimmed)
        }
        guard let url,
            url.scheme?.lowercased() == "https",
            url.host?.lowercased() == allowedHost
        else { return nil }

        let prefix = "\(repositoryPath)/releases/tag/"
        guard url.path.hasPrefix(prefix) else { return nil }
        let remainder = String(url.path.dropFirst(prefix.count))
        guard !remainder.isEmpty, !remainder.contains("/") else { return nil }
        return AppVersion(parsing: remainder)
    }

    /// Returns a `ReleaseUpdate` if `latest` is strictly newer than `current`, else `nil`.
    public static func available(latest: AppVersion, current: AppVersion) -> ReleaseUpdate? {
        latest.alpha == nil && latest > current ? ReleaseUpdate(version: latest) : nil
    }

    /// Parses a `shasum -a 256` / `sha256sum` line and validates both the 64-hex digest and
    /// expected archive filename. Returns a normalized lowercase 64-hex string or `nil`.
    public static func parseSHA256(
        fromChecksumText text: String,
        expectedFilename: String = expectedArchiveName
    ) -> String? {
        for rawLine in text.split(whereSeparator: \.isNewline) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            guard !line.isEmpty else { continue }
            let parts = line.split(maxSplits: 1, whereSeparator: \.isWhitespace)
            guard parts.count == 2 else { continue }
            let hex = String(parts[0]).lowercased()
            var filename = String(parts[1]).trimmingCharacters(in: .whitespaces)
            if filename.hasPrefix("*") {
                filename.removeFirst()
            }
            if filename.hasPrefix("./") {
                filename.removeFirst(2)
            }
            guard hex.count == 64,
                hex.allSatisfy({ $0.isASCII && ($0.isNumber || ("a"..."f").contains($0)) }),
                filename == expectedFilename
            else { continue }
            return hex
        }
        return nil
    }
}

/// Progress stages while downloading, verifying, and installing an update.
public enum UpdateInstallStage: Equatable, Sendable {
    case downloading
    case verifying
    case installing
    case relaunching

    public var label: String {
        switch self {
        case .downloading: "Downloading update…"
        case .verifying: "Verifying SHA-256…"
        case .installing: "Installing update…"
        case .relaunching: "Relaunching fatfish…"
        }
    }
}

/// UI state of the release updater.
public enum UpdateCheckState: Equatable, Sendable {
    case idle
    case checking
    case upToDate(checkedAt: Date)
    case available(ReleaseUpdate)
    case installing(ReleaseUpdate, stage: UpdateInstallStage)
    case failed(String, available: ReleaseUpdate? = nil)

    public var isBusy: Bool {
        switch self {
        case .checking, .installing: true
        default: false
        }
    }

    public var availableUpdate: ReleaseUpdate? {
        switch self {
        case .available(let update), .installing(let update, _): update
        case .failed(_, let update): update
        default: nil
        }
    }
}

/// Persists the opt-in automatic update check switch (default OFF so fresh installs remain
/// strictly zero-network) and last check timestamp for startup + daily polling.
public enum UpdatePreferencesStore {
    public static let automaticKey = "fatfish.updates.automaticCheckEnabled"
    public static let lastCheckedKey = "fatfish.updates.lastCheckedAt"
    /// 24 hours between periodic background checks once opted in.
    public static let pollInterval: TimeInterval = 24 * 60 * 60
    /// Minimum age before a startup check fires again (avoids rapid relaunch loops).
    public static let startupCooldown: TimeInterval = 60 * 60

    public static func isAutomaticCheckEnabled(in defaults: UserDefaults = .standard) -> Bool {
        defaults.bool(forKey: automaticKey)
    }

    public static func setAutomaticCheckEnabled(_ enabled: Bool, in defaults: UserDefaults = .standard) {
        defaults.set(enabled, forKey: automaticKey)
    }

    public static func lastCheckedAt(in defaults: UserDefaults = .standard) -> Date? {
        guard let seconds = defaults.object(forKey: lastCheckedKey) as? Double, seconds > 0 else { return nil }
        return Date(timeIntervalSince1970: seconds)
    }

    public static func setLastCheckedAt(_ date: Date?, in defaults: UserDefaults = .standard) {
        if let date {
            defaults.set(date.timeIntervalSince1970, forKey: lastCheckedKey)
        } else {
            defaults.removeObject(forKey: lastCheckedKey)
        }
    }

    /// True when an automatic check should run now given opt-in preference and staleness interval.
    public static func shouldRunAutomaticCheck(
        automaticEnabled: Bool,
        lastCheckedAt: Date?,
        now: Date,
        interval: TimeInterval = pollInterval
    ) -> Bool {
        guard automaticEnabled else { return false }
        guard let lastCheckedAt else { return true }
        return now.timeIntervalSince(lastCheckedAt) >= interval
    }

    /// Time remaining until the next periodic poll, clamped to >= 0.
    public static func secondsUntilNextPoll(
        lastCheckedAt: Date?,
        now: Date,
        interval: TimeInterval = pollInterval
    ) -> TimeInterval {
        guard let lastCheckedAt else { return 0 }
        return max(0, interval - now.timeIntervalSince(lastCheckedAt))
    }
}
