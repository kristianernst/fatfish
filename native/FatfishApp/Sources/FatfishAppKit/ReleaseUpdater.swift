import CryptoKit
import Darwin
import FatfishCore
import Foundation
import os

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

/// Ephemeral, pinned HTTPS transport talking strictly to `github.com`,
/// `objects.githubusercontent.com`, and `release-assets.githubusercontent.com`.
/// Never reads journal/key files, cookies, or disk caches, and streams downloads with an active
/// byte cap so oversized payloads are aborted during transfer.
public final class GitHubReleaseTransport: ReleaseUpdateTransport, Sendable {
    public static let allowedDownloadHosts: Set<String> = [
        ReleaseUpdate.allowedHost,
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    ]

    private let expectedSigningAuthority: String?

    public init(expectedSigningAuthority: String? = nil) {
        self.expectedSigningAuthority = expectedSigningAuthority
    }

    public static func isAllowedDownloadHost(_ host: String?) -> Bool {
        guard let host = host?.lowercased(), !host.isEmpty else { return false }
        return allowedDownloadHosts.contains(host)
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
        guard maxBytes > 0 else { throw .payloadTooLarge }
        guard url.scheme?.lowercased() == "https",
            Self.isAllowedDownloadHost(url.host)
        else { throw .disallowedRedirect }

        let delegate = BoundedDownloadDelegate(maxBytes: maxBytes)
        let session = makeSession(delegate: delegate, timeout: 120)
        defer { session.finishTasksAndInvalidate() }

        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.setValue("fatfish-app", forHTTPHeaderField: "User-Agent")

        let task = session.downloadTask(with: request)
        let outcome: Result<Data, ReleaseUpdateError> = await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                delegate.start(task: task, continuation: continuation)
            }
        } onCancel: {
            task.cancel()
        }
        return try outcome.get()
    }

    private func makeSession(delegate: URLSessionDelegate, timeout: TimeInterval) -> URLSession {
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
    }

    private let mode: Mode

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
        }
    }
}

/// Streams a download to a temporary file while pinning every redirect to allowed GitHub hosts
/// and aborting the transfer immediately if `Content-Length` or received bytes exceed `maxBytes`.
private final class BoundedDownloadDelegate: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    private let maxBytes: Int
    private let lock = NSLock()
    private var continuation: CheckedContinuation<Result<Data, ReleaseUpdateError>, Never>?
    private var blockedRedirect = false
    private var exceededLimit = false

    init(maxBytes: Int) {
        self.maxBytes = maxBytes
    }

    func start(
        task: URLSessionDownloadTask,
        continuation: CheckedContinuation<Result<Data, ReleaseUpdateError>, Never>
    ) {
        lock.withLock { self.continuation = continuation }
        task.resume()
    }

    private func finish(_ result: Result<Data, ReleaseUpdateError>) {
        let pending = lock.withLock { () -> CheckedContinuation<Result<Data, ReleaseUpdateError>, Never>? in
            defer { continuation = nil }
            return continuation
        }
        pending?.resume(returning: result)
    }

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        guard let nextURL = request.url,
            nextURL.scheme?.lowercased() == "https",
            GitHubReleaseTransport.isAllowedDownloadHost(nextURL.host)
        else {
            lock.withLock { blockedRedirect = true }
            task.cancel()
            completionHandler(nil)
            return
        }
        completionHandler(request)
    }

    func urlSession(
        _ session: URLSession,
        downloadTask: URLSessionDownloadTask,
        didWriteData bytesWritten: Int64,
        totalBytesWritten: Int64,
        totalBytesExpectedToWrite: Int64
    ) {
        let cap = Int64(maxBytes)
        if totalBytesWritten > cap || (totalBytesExpectedToWrite > 0 && totalBytesExpectedToWrite > cap) {
            lock.withLock { exceededLimit = true }
            downloadTask.cancel()
        }
    }

    func urlSession(
        _ session: URLSession,
        downloadTask: URLSessionDownloadTask,
        didFinishDownloadingTo location: URL
    ) {
        let (blocked, exceeded) = lock.withLock { (blockedRedirect, exceededLimit) }
        if blocked {
            finish(.failure(.disallowedRedirect))
            return
        }
        if exceeded {
            finish(.failure(.payloadTooLarge))
            return
        }
        guard let http = downloadTask.response as? HTTPURLResponse,
            http.statusCode == 200,
            http.url?.scheme?.lowercased() == "https",
            GitHubReleaseTransport.isAllowedDownloadHost(http.url?.host)
        else {
            finish(.failure(.invalidResponse))
            return
        }

        var st = stat()
        guard Darwin.lstat(location.path, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else {
            finish(.failure(.invalidResponse))
            return
        }
        guard st.st_size > 0 else {
            finish(.failure(.invalidResponse))
            return
        }
        guard st.st_size <= Int64(maxBytes) else {
            finish(.failure(.payloadTooLarge))
            return
        }

        do {
            let handle = try FileHandle(forReadingFrom: location)
            defer { try? handle.close() }
            guard let data = try handle.readToEnd(), !data.isEmpty else {
                finish(.failure(.invalidResponse))
                return
            }
            guard data.count <= maxBytes else {
                finish(.failure(.payloadTooLarge))
                return
            }
            finish(.success(data))
        } catch {
            finish(.failure(.invalidResponse))
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        let (blocked, exceeded) = lock.withLock { (blockedRedirect, exceededLimit) }
        if blocked {
            finish(.failure(.disallowedRedirect))
        } else if exceeded {
            finish(.failure(.payloadTooLarge))
        } else if error != nil {
            finish(.failure(.offline))
        } else {
            finish(.failure(.invalidResponse))
        }
    }
}

/// Verifies SHA-256 via CryptoKit, inspects archive entries before extraction, unpacks into a
/// private `0700` temp directory, recursively verifies every extracted path (no symlinks, special
/// files, setuid/setgid bits, or escapes), and runs the bundled `install.sh` with drained pipes and
/// a bounded timeout.
public struct TarballReleaseInstaller: ReleaseUpdateInstaller, Sendable {
    package static let maxUncompressedArchiveBytes: UInt64 = 256 * 1024 * 1024
    package static let maxArchiveEntries = 10_000
    package static let expectedArchiveRoot = "fatfish-macos-arm64"

    package struct ProcessResult: Sendable {
        let exitCode: Int32
        let timedOut: Bool
        let stdout: Data
        let stderr: Data
    }

    private let expectedSigningAuthority: String?

    public init(expectedSigningAuthority: String? = nil) {
        self.expectedSigningAuthority = expectedSigningAuthority
    }

    public static func sha256Hex(of data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    /// Runs a child process with drained stdout/stderr pipes and a hard timeout so >64 KiB output
    /// can never deadlock on macOS pipe buffers.
    package static func runProcess(
        executableURL: URL,
        arguments: [String],
        environment: [String: String],
        timeout: TimeInterval = 60,
        maxOutputBytes: Int = 4 * 1024 * 1024
    ) throws -> ProcessResult {
        let process = Process()
        process.executableURL = executableURL
        process.arguments = arguments
        process.currentDirectoryURL = URL(fileURLWithPath: "/")
        process.environment = environment
        process.standardInput = FileHandle.nullDevice

        let stdoutPipe = Pipe()
        let stderrPipe = Pipe()
        process.standardOutput = stdoutPipe
        process.standardError = stderrPipe

        let exited = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in exited.signal() }

        try process.run()

        // Drain read ends concurrently BEFORE waiting for process exit so full 64 KiB pipe
        // buffers never deadlock the child.
        let readGroup = DispatchGroup()
        let capturedOutputs = OSAllocatedUnfairLock(initialState: (stdout: Data(), stderr: Data()))

        func drain(_ handle: FileHandle, isStdout: Bool) {
            readGroup.enter()
            DispatchQueue.global(qos: .userInitiated).async {
                defer {
                    try? handle.close()
                    readGroup.leave()
                }
                let fd = handle.fileDescriptor
                var buffer = [UInt8](repeating: 0, count: 65_536)
                var captured = Data()
                while true {
                    let count = Darwin.read(fd, &buffer, buffer.count)
                    if count > 0 {
                        let remaining = maxOutputBytes - captured.count
                        if remaining > 0 {
                            captured.append(contentsOf: buffer[..<min(count, remaining)])
                        }
                    } else if count == 0 {
                        break
                    } else if errno == EINTR {
                        continue
                    } else {
                        break
                    }
                }
                let finalData = captured
                capturedOutputs.withLock { state in
                    if isStdout { state.stdout = finalData } else { state.stderr = finalData }
                }
            }
        }

        drain(stdoutPipe.fileHandleForReading, isStdout: true)
        drain(stderrPipe.fileHandleForReading, isStdout: false)

        let waitResult = exited.wait(timeout: .now() + timeout)
        let timedOut = waitResult == .timedOut
        if timedOut {
            let pid = process.processIdentifier
            if process.isRunning {
                process.terminate()
                _ = exited.wait(timeout: .now() + .milliseconds(300))
            }
            if process.isRunning, pid > 0 {
                _ = Darwin.kill(pid, SIGKILL)
            }
            process.waitUntilExit()
        }
        readGroup.wait()

        let (out, err) = capturedOutputs.withLock { ($0.stdout, $0.stderr) }
        return ProcessResult(
            exitCode: process.terminationReason == .exit ? process.terminationStatus : -1,
            timedOut: timedOut,
            stdout: out,
            stderr: err
        )
    }

    /// Inspects `tar -tzf` and `tar -tzvf` output BEFORE extracting anything to disk. Rejects
    /// absolute paths, `..` traversal, entries outside `expectedRoot`, symlinks, hardlinks,
    /// device/FIFO/socket entries, setuid/setgid/sticky mode bits, and oversized archives.
    package static func inspectArchiveEntries(
        at archiveURL: URL,
        expectedRoot: String = expectedArchiveRoot
    ) -> Bool {
        let tarURL = URL(fileURLWithPath: "/usr/bin/tar")
        let tarEnv = ["PATH": "/usr/bin:/bin", "LC_ALL": "C"]
        guard
            let namesResult = try? runProcess(
                executableURL: tarURL,
                arguments: ["-tzf", archiveURL.path],
                environment: tarEnv,
                timeout: 30
            ),
            !namesResult.timedOut, namesResult.exitCode == 0,
            let verboseResult = try? runProcess(
                executableURL: tarURL,
                arguments: ["-tzvf", archiveURL.path],
                environment: tarEnv,
                timeout: 30
            ),
            !verboseResult.timedOut, verboseResult.exitCode == 0,
            let namesText = String(data: namesResult.stdout, encoding: .utf8),
            let verboseText = String(data: verboseResult.stdout, encoding: .utf8)
        else { return false }

        let nameLines = namesText.split(whereSeparator: \.isNewline).map(String.init)
        let verboseLines = verboseText.split(whereSeparator: \.isNewline).map(String.init)
        guard !nameLines.isEmpty,
            nameLines.count == verboseLines.count,
            nameLines.count <= maxArchiveEntries
        else { return false }

        var totalBytes: UInt64 = 0
        for (rawPath, verboseLine) in zip(nameLines, verboseLines) {
            guard isSafeArchivePath(rawPath, expectedRoot: expectedRoot) else { return false }
            guard let entrySize = parseSafeVerboseTarLine(verboseLine, rawPath: rawPath) else { return false }
            let (nextTotal, overflow) = totalBytes.addingReportingOverflow(entrySize)
            guard !overflow, nextTotal <= maxUncompressedArchiveBytes else { return false }
            totalBytes = nextTotal
        }
        return true
    }

    private static func isSafeArchivePath(_ rawPath: String, expectedRoot: String) -> Bool {
        guard !rawPath.isEmpty, !rawPath.contains("\0") else { return false }
        var normalized = rawPath
        if normalized.hasPrefix("./") {
            normalized.removeFirst(2)
        }
        guard !normalized.isEmpty, !normalized.hasPrefix("/") else { return false }
        let segments = normalized.split(separator: "/", omittingEmptySubsequences: false)
        guard !segments.contains("..") else { return false }
        return normalized == expectedRoot || normalized.hasPrefix(expectedRoot + "/")
    }

    /// Validates one BSD `tar -tzvf` line (`mode links owner group size month day time path`):
    /// permits ONLY regular files (`-`) and directories (`d`) with plain `rwx-` permission bits
    /// (rejecting symlinks `l`, hardlinks `h`, devices `c`/`b`, FIFOs `p`, sockets `s`, and
    /// setuid/setgid/sticky bits `s`/`S`/`t`/`T`).
    private static func parseSafeVerboseTarLine(_ line: String, rawPath: String) -> UInt64? {
        let fields = line.split(maxSplits: 5, omittingEmptySubsequences: true, whereSeparator: \.isWhitespace)
        guard fields.count >= 5 else { return nil }
        let mode = Array(fields[0])
        guard mode.count >= 10 else { return nil }
        let kind = mode[0]
        guard kind == "-" || kind == "d" else { return nil }
        for ch in mode[1..<10] {
            guard ch == "r" || ch == "w" || ch == "x" || ch == "-" else { return nil }
        }
        guard let size = UInt64(fields[4]) else { return nil }
        if !rawPath.contains(" -> "), line.contains(" -> ") { return nil }
        if !rawPath.contains(" link to "), line.contains(" link to ") { return nil }
        return size
    }

    /// Recursively verifies EVERY path inside `directory` via `lstat`: regular files and
    /// directories only (no symlinks, FIFOs, or devices), no setuid/setgid bits, and every
    /// canonicalized path strictly inside `canonicalStage`.
    private static func verifyExtractedTree(at directory: URL, canonicalStagePrefix: String) -> Bool {
        let fm = FileManager.default
        guard let enumerator = fm.enumerator(at: directory, includingPropertiesForKeys: nil, options: []) else {
            return false
        }
        var count = 0
        for case let entry as URL in enumerator {
            count += 1
            guard count <= maxArchiveEntries else { return false }
            var st = stat()
            guard Darwin.lstat(entry.path, &st) == 0 else { return false }
            let kind = st.st_mode & S_IFMT
            guard kind == S_IFREG || kind == S_IFDIR else { return false }
            guard (st.st_mode & (S_ISUID | S_ISGID)) == 0 else { return false }
            guard entry.resolvingSymlinksInPath().path.hasPrefix(canonicalStagePrefix) else { return false }
        }
        return count > 0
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

            // Inspect every archive entry BEFORE extracting a single byte to disk.
            guard Self.inspectArchiveEntries(at: archiveURL) else {
                return .failure(.archiveExtractionFailed)
            }

            let tarResult: ProcessResult
            do {
                tarResult = try Self.runProcess(
                    executableURL: URL(fileURLWithPath: "/usr/bin/tar"),
                    arguments: ["-xzf", archiveURL.path, "--no-same-owner", "--no-same-permissions", "-C", stage.path],
                    environment: ["PATH": "/usr/bin:/bin", "LC_ALL": "C"],
                    timeout: 60
                )
            } catch {
                return .failure(.archiveExtractionFailed)
            }
            guard !tarResult.timedOut, tarResult.exitCode == 0 else {
                return .failure(.archiveExtractionFailed)
            }

            let unpacked = stage.appendingPathComponent(Self.expectedArchiveRoot, isDirectory: true)
            let installScript = unpacked.appendingPathComponent("install.sh")
            let binary = unpacked.appendingPathComponent("fatfish")
            let bundledApp = unpacked.appendingPathComponent("fatfish.app", isDirectory: true)
            let canonicalStage = stage.resolvingSymlinksInPath().path + "/"
            for (required, expectDir) in [(unpacked, true), (installScript, false), (binary, false), (bundledApp, true)] {
                var st = stat()
                guard Darwin.lstat(required.path, &st) == 0,
                    (st.st_mode & S_IFMT) == (expectDir ? S_IFDIR : S_IFREG),
                    required.resolvingSymlinksInPath().path.hasPrefix(canonicalStage)
                else {
                    return .failure(.archiveExtractionFailed)
                }
            }
            guard Self.verifyExtractedTree(at: unpacked, canonicalStagePrefix: canonicalStage) else {
                return .failure(.archiveExtractionFailed)
            }

            let home = fm.homeDirectoryForCurrentUser.path
            let user = NSUserName()
            var installEnv: [String: String] = [
                "HOME": home,
                "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
                "TMPDIR": NSTemporaryDirectory(),
                "FATFISH_APP_DIR": appDirectory.path,
                "FATFISH_BIN_DIR": binDirectory.path,
            ]
            if !user.isEmpty {
                installEnv["USER"] = user
                installEnv["LOGNAME"] = user
            }
            if let authority = expectedSigningAuthority, !authority.isEmpty {
                installEnv["FATFISH_PREV_AUTHORITY"] = authority
                installEnv["FATFISH_REQUIRE_CODESIGN_PRESERVE"] = "1"
            }
            let installResult: ProcessResult
            do {
                installResult = try Self.runProcess(
                    executableURL: URL(fileURLWithPath: "/bin/sh"),
                    arguments: [installScript.path, unpacked.path],
                    environment: installEnv,
                    timeout: 60
                )
            } catch {
                return .failure(.installFailed("Could not run the release installer."))
            }
            guard !installResult.timedOut else {
                return .failure(.installFailed("Release installer timed out."))
            }
            guard installResult.exitCode == 0 else {
                let errLine = String(data: installResult.stderr, encoding: .utf8)?
                    .split(whereSeparator: \.isNewline)
                    .last
                    .map(String.init) ?? ""
                return .failure(.installFailed(errLine.isEmpty ? "Release installer exited \(installResult.exitCode)." : errLine))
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
