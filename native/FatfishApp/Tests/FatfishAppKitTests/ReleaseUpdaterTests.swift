import FatfishAppKit
import FatfishCore
import Foundation
import Testing

private actor MockReleaseTransport: ReleaseUpdateTransport {
    var redirectResult: Result<String, ReleaseUpdateError>
    var downloads: [URL: Result<Data, ReleaseUpdateError>]

    init(
        redirectResult: Result<String, ReleaseUpdateError>,
        downloads: [URL: Result<Data, ReleaseUpdateError>] = [:]
    ) {
        self.redirectResult = redirectResult
        self.downloads = downloads
    }

    func fetchLatestRedirectLocation() async throws(ReleaseUpdateError) -> String {
        try redirectResult.get()
    }

    func downloadData(from url: URL, maxBytes: Int) async throws(ReleaseUpdateError) -> Data {
        guard let result = downloads[url] else { throw .invalidResponse }
        let data = try result.get()
        guard data.count <= maxBytes, !data.isEmpty else { throw .payloadTooLarge }
        return data
    }
}

private actor RecordingInstaller: ReleaseUpdateInstaller {
    private(set) var calls = 0
    private(set) var lastSHA256: String?
    let returnedURL: URL

    init(returnedURL: URL) {
        self.returnedURL = returnedURL
    }

    func install(
        archiveData: Data,
        expectedSHA256: String,
        appDirectory: URL,
        binDirectory: URL
    ) async throws(ReleaseUpdateError) -> URL {
        calls += 1
        lastSHA256 = expectedSHA256
        return returnedURL
    }
}

private actor StageRecorder {
    private(set) var stages: [UpdateInstallStage] = []
    func append(_ stage: UpdateInstallStage) { stages.append(stage) }
}

@Suite struct ReleaseUpdaterTests {
    @Test func allowedDownloadHostsAreStrictlyPinnedToGitHub() {
        #expect(GitHubReleaseTransport.isAllowedDownloadHost("github.com"))
        #expect(GitHubReleaseTransport.isAllowedDownloadHost("GITHUB.COM"))
        #expect(GitHubReleaseTransport.isAllowedDownloadHost("objects.githubusercontent.com"))
        #expect(GitHubReleaseTransport.isAllowedDownloadHost("release-assets.githubusercontent.com"))

        #expect(!GitHubReleaseTransport.isAllowedDownloadHost(nil))
        #expect(!GitHubReleaseTransport.isAllowedDownloadHost(""))
        #expect(!GitHubReleaseTransport.isAllowedDownloadHost("evil.com"))
        #expect(!GitHubReleaseTransport.isAllowedDownloadHost("github.com.evil.com"))
        #expect(!GitHubReleaseTransport.isAllowedDownloadHost("githubusercontent.com.evil.com"))
    }

    @Test func checkForUpdateComparesAgainstCurrentVersionAndRejectsSpoofedRedirect() async throws {
        let current = try #require(AppVersion(parsing: "0.2.0"))

        let newerTransport = MockReleaseTransport(
            redirectResult: .success("https://github.com/kristianernst/fatfish/releases/tag/v0.2.1"))
        let newer = try await ReleaseUpdater(transport: newerTransport).checkForUpdate(currentVersion: current)
        #expect(newer?.tag == "v0.2.1")

        let sameTransport = MockReleaseTransport(
            redirectResult: .success("https://github.com/kristianernst/fatfish/releases/tag/v0.2.0"))
        let same = try await ReleaseUpdater(transport: sameTransport).checkForUpdate(currentVersion: current)
        #expect(same == nil)

        let spoofedTransport = MockReleaseTransport(
            redirectResult: .success("https://evil.example/kristianernst/fatfish/releases/tag/v9.9.9"))
        await #expect(throws: ReleaseUpdateError.invalidResponse) {
            _ = try await ReleaseUpdater(transport: spoofedTransport).checkForUpdate(currentVersion: current)
        }
    }

    @Test func applyUpdateRejectsTamperedArchiveBeforeCallingInstaller() async throws {
        let update = ReleaseUpdate(version: try #require(AppVersion(parsing: "0.2.1")))
        let expectedBytes = Data("good-tarball".utf8)
        let tamperedBytes = Data("tampered-tarball".utf8)
        let checksum = "\(TarballReleaseInstaller.sha256Hex(of: expectedBytes))  fatfish-macos-arm64.tar.gz\n"
        let transport = MockReleaseTransport(
            redirectResult: .success(update.releaseURL.absoluteString),
            downloads: [
                update.checksumURL: .success(Data(checksum.utf8)),
                update.archiveURL: .success(tamperedBytes),
            ])
        let installer = RecordingInstaller(returnedURL: URL(fileURLWithPath: "/tmp/fatfish.app"))
        let updater = ReleaseUpdater(transport: transport, installer: installer)

        await #expect(throws: ReleaseUpdateError.checksumMismatch) {
            _ = try await updater.applyUpdate(
                update,
                appDirectory: URL(fileURLWithPath: "/tmp/apps"),
                binDirectory: URL(fileURLWithPath: "/tmp/bin"))
        }
        #expect(await installer.calls == 0)
    }

    @Test func applyUpdateReportsStagesAndCallsInstallerOnMatch() async throws {
        let update = ReleaseUpdate(version: try #require(AppVersion(parsing: "0.2.1")))
        let payload = Data("verified-tarball".utf8)
        let digest = TarballReleaseInstaller.sha256Hex(of: payload)
        let checksum = "\(digest)  fatfish-macos-arm64.tar.gz\n"
        let transport = MockReleaseTransport(
            redirectResult: .success(update.releaseURL.absoluteString),
            downloads: [
                update.checksumURL: .success(Data(checksum.utf8)),
                update.archiveURL: .success(payload),
            ])
        let targetApp = URL(fileURLWithPath: "/tmp/apps/fatfish.app")
        let installer = RecordingInstaller(returnedURL: targetApp)
        let recorder = StageRecorder()
        let updater = ReleaseUpdater(transport: transport, installer: installer)

        let installed = try await updater.applyUpdate(
            update,
            appDirectory: URL(fileURLWithPath: "/tmp/apps"),
            binDirectory: URL(fileURLWithPath: "/tmp/bin")
        ) { stage in
            await recorder.append(stage)
        }

        #expect(installed == targetApp)
        #expect(await installer.calls == 1)
        #expect(await installer.lastSHA256 == digest)
        #expect(await recorder.stages == [.downloading, .verifying, .installing])
    }

    @Test func tarballReleaseInstallerVerifiesAndInstallsSyntheticArchive() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("fatfish-updater-it-\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: root) }

        let srcPkg = root.appendingPathComponent("src/fatfish-macos-arm64", isDirectory: true)
        let srcApp = srcPkg.appendingPathComponent("fatfish.app/Contents/MacOS", isDirectory: true)
        try fm.createDirectory(at: srcApp, withIntermediateDirectories: true)

        let fakeBin = srcPkg.appendingPathComponent("fatfish")
        try Data("#!/bin/sh\necho 'fatfish 0.2.1 (deadbeef)'\n".utf8).write(to: fakeBin)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fakeBin.path)

        let fakeAppBin = srcApp.appendingPathComponent("fatfish")
        try Data("#!/bin/sh\nexit 0\n".utf8).write(to: fakeAppBin)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fakeAppBin.path)

        let fakeInstall = srcPkg.appendingPathComponent("install.sh")
        let installScript = """
        #!/bin/sh
        set -eu
        dir="$1"
        mkdir -p "$FATFISH_BIN_DIR" "$FATFISH_APP_DIR"
        cp "$dir/fatfish" "$FATFISH_BIN_DIR/fatfish"
        chmod 755 "$FATFISH_BIN_DIR/fatfish"
        rm -rf "$FATFISH_APP_DIR/fatfish.app"
        cp -R "$dir/fatfish.app" "$FATFISH_APP_DIR/fatfish.app"
        """
        try Data(installScript.utf8).write(to: fakeInstall)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fakeInstall.path)

        let tarball = root.appendingPathComponent("fatfish-macos-arm64.tar.gz")
        let tar = Process()
        tar.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
        tar.arguments = ["-czf", tarball.path, "-C", root.appendingPathComponent("src").path, "fatfish-macos-arm64"]
        try tar.run()
        tar.waitUntilExit()
        #expect(tar.terminationStatus == 0)

        let archiveData = try Data(contentsOf: tarball)
        let digest = TarballReleaseInstaller.sha256Hex(of: archiveData)
        let destAppDir = root.appendingPathComponent("dest-apps", isDirectory: true)
        let destBinDir = root.appendingPathComponent("dest-bin", isDirectory: true)

        let installer = TarballReleaseInstaller()
        await #expect(throws: ReleaseUpdateError.checksumMismatch) {
            _ = try await installer.install(
                archiveData: archiveData,
                expectedSHA256: String(repeating: "0", count: 64),
                appDirectory: destAppDir,
                binDirectory: destBinDir)
        }
        #expect(!fm.fileExists(atPath: destAppDir.appendingPathComponent("fatfish.app").path))

        let installedApp = try await installer.install(
            archiveData: archiveData,
            expectedSHA256: digest,
            appDirectory: destAppDir,
            binDirectory: destBinDir)
        #expect(installedApp == destAppDir.appendingPathComponent("fatfish.app", isDirectory: true))
        #expect(fm.fileExists(atPath: destBinDir.appendingPathComponent("fatfish").path))
        #expect(fm.fileExists(atPath: installedApp.appendingPathComponent("Contents/MacOS/fatfish").path))
    }
}
