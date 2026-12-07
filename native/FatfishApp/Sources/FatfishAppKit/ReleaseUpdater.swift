import CryptoKit
import FatfishCore
import Foundation

/// Errors raised by the opt-in GitHub Releases updater. Never exposes raw system error codes to UI.
public enum ReleaseUpdateError: Error, Equatable, Sendable {
    case offline
    case invalidResponse
    case disallowedRedirect
    case payloadTooLarge
    case checksumParseFailed
    case checksumMismatch
    case archiveExtractionFailed
    case installFailed(String)

    public var sentence: String {
        switch self {
        case .offline: "Could not reach GitHub Releases."
        case .invalidResponse: "GitHub Releases returned an unexpected response."
        case .disallowedRedirect: "Blocked an unexpected update redirect."
        case .payloadTooLarge: "The release download was larger than expected."
        case .checksumParseFailed: "Could not read the release SHA-256 checksum."
        case .checksumMismatch: "SHA-256 verification failed. Nothing was installed."
        case .archiveExtractionFailed: "Could not unpack the release archive. Nothing was installed."
        case .installFailed(let detail): detail.isEmpty ? "Could not install the update." : detail
        }
    }
}

/// Network boundary for update checks and release downloads. Only implemented by
/// `GitHubReleaseTransport` (pinned to GitHub Releases) and test doubles.
public protocol ReleaseUpdateTransport: Sendable {
    func fetchLatestRedirectLocation() async throws(ReleaseUpdateError) -> String
    func downloadData(from url: URL, maxBytes: Int) async throws(ReleaseUpdateError) -> Data
}

/// Installer boundary for extracting and applying a verified release tarball.
public protocol ReleaseUpdateInstaller: Sendable {
    func install(
        archiveData: Data,
        expectedSHA256: String,
        appDirectory: URL,
        binDirectory: URL
    ) async throws(ReleaseUpdateError) -> URL
}

/// Ephemeral, pinned HTTPS transport talking strictly to `github.com` and GitHub's release asset
/// CDN (`*.githubusercontent.com`). Never reads journal/key files, cookies, or disk caches.
public final class GitHubReleaseTransport: ReleaseUpdateTransport, Sendable {
    public static let allowedDownloadHostSuffix = ".githubusercontent.com"

    public init() {}

    public static func isAllowedDownloadHost(_ host: String?) -> Bool {
        guard let host = host?.lowercased(), !host.isEmpty else { return false }
        return host == ReleaseUpdate.allowedHost || host.hasSuffix(allowedDownloadHostSuffix)
    }

    public func fetchLatestRedirectLocation() async throws(ReleaseUpdateError) -> String {
        let delegate = PinnedRedirectDelegate(mode: .captureLatestRedirect)
        let session = makeSession(delegate: delegate, timeout: 15)
        defer { session.finishTasksAndInvalidate() }

        var request = URLRequest(url: ReleaseUpdate.latestURL)
        request.httpMethod = "HEAD"
        request.setValue("fatfish-app", forHTTPHeaderField: "User-Agent")

        let response: URLResponse
        do {
            (_, response) = try await session.data(for: request)
        } catch {
            throw .offline
        }
        guard let http = response as? HTTPURLResponse else { throw .invalidResponse }
        if (300...399).contains(http.statusCode),
            let location = http.value(forHTTPHeaderField: "Location"),
            !location.isEmpty
        {
            return location
        }
        if http.statusCode == 200, let finalURL = http.url?.absoluteString {
            return finalURL
        }
        throw .invalidResponse
    }

    public func downloadData(from url: URL, maxBytes: Int) async throws(ReleaseUpdateError) -> Data {
        guard url.scheme?.lowercased() == "https",
            Self.isAllowedDownloadHost(url.host)
        else { throw .disallowedRedirect }

        let delegate = PinnedRedirectDelegate(mode: .allowGitHubAssetRedirects)
        let session = makeSession(delegate: delegate, timeout: 120)
        defer { session.finishTasksAndInvalidate() }

        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.setValue("fatfish-app", forHTTPHeaderField: "User-Agent")

        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as URLError where error.code == .cancelled && delegate.blockedRedirect {
            throw .disallowedRedirect
        } catch {
            if delegate.blockedRedirect { throw .disallowedRedirect }
            throw .offline
        }
        if delegate.blockedRedirect { throw .disallowedRedirect }
        guard let http = response as? HTTPURLResponse,
            http.statusCode == 200,
            http.url?.scheme?.lowercased() == "https",
            Self.isAllowedDownloadHost(http.url?.host)
        else { throw .invalidResponse }
        guard data.count <= maxBytes, !data.isEmpty else { throw .payloadTooLarge }
        return data
    }

    private func makeSession(delegate: PinnedRedirectDelegate, timeout: TimeInterval) -> URLSession {
        let config = URLSessionConfiguration.ephemeral
        config.waitsForConnectivity = false
        config.timeoutIntervalForRequest = timeout
        config.timeoutIntervalForResource = timeout
        config.httpCookieAcceptPolicy = .never
        config.httpShouldSetCookies = false
        config.urlCache = nil
        config.urlCredentialStorage = nil
        return URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
    }
}

private final class PinnedRedirectDelegate: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    enum Mode: Sendable {
        case captureLatestRedirect
        case allowGitHubAssetRedirects
    }

    private let mode: Mode
    private let lock = NSLock()
    private var _blockedRedirect = false

    var blockedRedirect: Bool {
        lock.withLock { _blockedRedirect }
    }

    init(mode: Mode) {
        self.mode = mode
    }

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        switch mode {
        case .captureLatestRedirect:
            // Do not follow the 302; the caller parses the Location header directly.
            completionHandler(nil)
        case .allowGitHubAssetRedirects:
            guard let nextURL = request.url,
                nextURL.scheme?.lowercased() == "https",
                GitHubReleaseTransport.isAllowedDownloadHost(nextURL.host)
            else {
                lock.withLock { _blockedRedirect = true }
                task.cancel()
                completionHandler(nil)
                return
            }
            completionHandler(request)
        }
    }
}

/// Verifies SHA-256 via CryptoKit, unpacks into a private `0700` temp directory, verifies the
/// expected layout with no symlink escapes, and runs the bundled `install.sh` atomically.
public struct TarballReleaseInstaller: ReleaseUpdateInstaller, Sendable {
    public init() {}

    public static func sha256Hex(of data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    public func install(
        archiveData: Data,
        expectedSHA256: String,
        appDirectory: URL,
        binDirectory: URL
    ) async throws(ReleaseUpdateError) -> URL {
        let actual = Self.sha256Hex(of: archiveData)
        guard actual == expectedSHA256.lowercased() else {
            throw .checksumMismatch
        }
        let result: Result<URL, ReleaseUpdateError> = await Task.detached(priority: .userInitiated) {
            let fm = FileManager.default
            let stage = fm.temporaryDirectory.appendingPathComponent("fatfish-update-\(UUID().uuidString)", isDirectory: true)
            do {
                try fm.createDirectory(at: stage, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            } catch {
                return .failure(.archiveExtractionFailed)
            }
            defer { try? fm.removeItem(at: stage) }

            let archiveURL = stage.appendingPathComponent(ReleaseUpdate.expectedArchiveName)
            do {
                try archiveData.write(to: archiveURL, options: .atomic)
            } catch {
                return .failure(.archiveExtractionFailed)
            }

            let tar = Process()
            tar.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
            tar.arguments = ["-xzf", archiveURL.path, "--no-same-owner", "--no-same-permissions", "-C", stage.path]
            tar.standardOutput = Pipe()
            tar.standardError = Pipe()
            do {
                try tar.run()
                tar.waitUntilExit()
            } catch {
                return .failure(.archiveExtractionFailed)
            }
            guard tar.terminationStatus == 0 else {
                return .failure(.archiveExtractionFailed)
            }

            let unpacked = stage.appendingPathComponent("fatfish-macos-arm64", isDirectory: true)
            let installScript = unpacked.appendingPathComponent("install.sh")
            let binary = unpacked.appendingPathComponent("fatfish")
            let bundledApp = unpacked.appendingPathComponent("fatfish.app", isDirectory: true)
            let canonicalStage = stage.resolvingSymlinksInPath().path + "/"
            for required in [unpacked, installScript, binary, bundledApp] {
                guard fm.fileExists(atPath: required.path),
                    required.resolvingSymlinksInPath().path.hasPrefix(canonicalStage)
                else {
                    return .failure(.archiveExtractionFailed)
                }
            }

            let installer = Process()
            installer.executableURL = URL(fileURLWithPath: "/bin/sh")
            installer.arguments = [installScript.path, unpacked.path]
            let home = fm.homeDirectoryForCurrentUser.path
            installer.environment = [
                "HOME": home,
                "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
                "FATFISH_APP_DIR": appDirectory.path,
                "FATFISH_BIN_DIR": binDirectory.path,
            ]
            let stderrPipe = Pipe()
            installer.standardOutput = Pipe()
            installer.standardError = stderrPipe
            do {
                try installer.run()
                installer.waitUntilExit()
            } catch {
                return .failure(.installFailed("Could not run the release installer."))
            }
            guard installer.terminationStatus == 0 else {
                let errData = stderrPipe.fileHandleForReading.readDataToEndOfFile()
                let errLine = String(data: errData, encoding: .utf8)?
                    .split(whereSeparator: \.isNewline)
                    .last
                    .map(String.init) ?? ""
                return .failure(.installFailed(errLine.isEmpty ? "Release installer exited \(installer.terminationStatus)." : errLine))
            }

            let installedApp = appDirectory.appendingPathComponent("fatfish.app", isDirectory: true)
            guard fm.fileExists(atPath: installedApp.path) else {
                return .failure(.installFailed("Updated fatfish.app was not found after install."))
            }
            return .success(installedApp)
        }.value
        return try result.get()
    }
}

/// Coordinates checking GitHub Releases for a newer version and downloading/verifying/installing it.
public struct ReleaseUpdater: Sendable {
    public static let maxChecksumBytes = 4 * 1024
    public static let maxArchiveBytes = 64 * 1024 * 1024

    private let transport: any ReleaseUpdateTransport
    private let installer: any ReleaseUpdateInstaller

    public init(
        transport: any ReleaseUpdateTransport = GitHubReleaseTransport(),
        installer: any ReleaseUpdateInstaller = TarballReleaseInstaller()
    ) {
        self.transport = transport
        self.installer = installer
    }

    public func checkForUpdate(currentVersion: AppVersion) async throws(ReleaseUpdateError) -> ReleaseUpdate? {
        let location = try await transport.fetchLatestRedirectLocation()
        guard let latest = ReleaseUpdate.parseVersion(fromRedirectLocation: location) else {
            throw .invalidResponse
        }
        return ReleaseUpdate.available(latest: latest, current: currentVersion)
    }

    /// Downloads the release checksum and tarball, verifies SHA-256, installs atomically, and
    /// returns the installed `fatfish.app` bundle URL ready for relaunch.
    public func applyUpdate(
        _ update: ReleaseUpdate,
        appDirectory: URL,
        binDirectory: URL,
        onStage: @Sendable (UpdateInstallStage) async -> Void = { _ in }
    ) async throws(ReleaseUpdateError) -> URL {
        await onStage(.downloading)
        let checksumData = try await transport.downloadData(from: update.checksumURL, maxBytes: Self.maxChecksumBytes)
        guard let checksumText = String(data: checksumData, encoding: .utf8),
            let expectedSHA256 = ReleaseUpdate.parseSHA256(fromChecksumText: checksumText)
        else {
            throw .checksumParseFailed
        }
        let archiveData = try await transport.downloadData(from: update.archiveURL, maxBytes: Self.maxArchiveBytes)

        await onStage(.verifying)
        let actualSHA256 = TarballReleaseInstaller.sha256Hex(of: archiveData)
        guard actualSHA256 == expectedSHA256 else {
            throw .checksumMismatch
        }

        await onStage(.installing)
        return try await installer.install(
            archiveData: archiveData,
            expectedSHA256: expectedSHA256,
            appDirectory: appDirectory,
            binDirectory: binDirectory)
    }

    /// Resolves the target directory for `fatfish.app` (prefers the running bundle's parent when
    /// it is a writable `.app`, otherwise `~/Applications`).
    public static func defaultInstallDirectories(
        bundleURL: URL = Bundle.main.bundleURL,
        homeDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> (appDirectory: URL, binDirectory: URL) {
        let fm = FileManager.default
        let fallbackApps = homeDirectory.appendingPathComponent("Applications", isDirectory: true)
        let appDir: URL
        if bundleURL.pathExtension.lowercased() == "app" {
            let parent = bundleURL.deletingLastPathComponent()
            appDir = fm.isWritableFile(atPath: parent.path) ? parent : fallbackApps
        } else {
            appDir = fallbackApps
        }
        let binDir = homeDirectory.appendingPathComponent(".local/bin", isDirectory: true)
        return (appDir, binDir)
    }
}
