import AppKit
import ApplicationServices
import AVFoundation
import Darwin
import FatfishCore
import Security

/// What macOS lets this app do. `read` only looks, so it is safe at launch. macOS asks the person
/// only from explicit user actions (`openSettings`, `requestAccessibilityAccess`,
/// `requestMicrophoneAccess`, `resetAccessibilityEntry`, `resetScreenRecordingEntry`).
@MainActor
public enum PermissionProbe {
    /// System-wide distributed notification broadcast by macOS whenever Accessibility TCC state changes.
    public nonisolated static let accessibilityNotificationName = NSNotification.Name("com.apple.accessibility.api")

    public enum Permission: Sendable {
        case accessibility, screenRecording, microphone

        /// Whether macOS's Privacy & Security pane accepts a dragged `.app` bundle onto its list.
        public var acceptsAppDrop: Bool {
            switch self {
            case .accessibility, .screenRecording: true
            case .microphone: false
            }
        }
    }

    public enum ResetOutcome: Equatable, Sendable {
        /// `tccutil` cleared the stale TCC row and macOS was asked to register the running bundle fresh.
        case resetAndPrompted
        /// macOS refused a non-root `tccutil` reset of the system TCC database; the user must select
        /// `fatfish` in System Settings, click `−` to delete the stale entry, and add/drag it back.
        case requiresManualRemoval
    }

    public static func read() -> PermissionStatus {
        let micAccess: MicrophoneAccess = switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: .allowed
        case .notDetermined: .notDetermined
        case .denied, .restricted: .denied
        @unknown default: .denied
        }
        return PermissionStatus(
            accessibility: AXIsProcessTrusted(),
            screenRecording: CGPreflightScreenCaptureAccess(),
            microphoneAccess: micAccess)
    }

    /// Cached bundle URL and icons for the running app so SwiftUI view bodies never touch disk or LaunchServices.
    public static let runningAppURL: URL? = appBundleURL()
    public static let runningAppIcon: NSImage = appIconImage(for: runningAppURL)
    public static let fallbackAppIcon: NSImage = appIconImage(for: nil)

    public enum CodeSigningStatus: Equatable, Sendable {
        case certificate(authority: String)
        case adHoc
    }

    /// Cached code-signing info for the running app bundle. Strictly inspects our own static code
    /// signature embedded in the binary; never queries or touches the user's Keychain.
    private static let selfSigningInfo: (isAdHoc: Bool, authority: String?) = {
        var selfCode: SecCode?
        guard SecCodeCopySelf([], &selfCode) == errSecSuccess, let selfCode else { return (false, nil) }
        var staticCode: SecStaticCode?
        guard SecCodeCopyStaticCode(selfCode, [], &staticCode) == errSecSuccess, let staticCode else { return (false, nil) }
        var info: CFDictionary?
        guard SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
            let dict = info as? [String: Any]
        else { return (false, nil) }
        let flags = dict[kSecCodeInfoFlags as String] as? UInt32 ?? 0
        let adHoc = isAdHocFlags(flags)
        var commonName: String?
        if !adHoc,
            let certs = dict[kSecCodeInfoCertificates as String] as? [SecCertificate],
            let leaf = certs.first
        {
            var cfName: CFString?
            if SecCertificateCopyCommonName(leaf, &cfName) == errSecSuccess, let name = cfName as String?, !name.isEmpty {
                commonName = name
            }
        }
        return (adHoc, commonName)
    }()

    /// True when the running app bundle carries an ad-hoc code signature (per-build CDHash),
    /// which causes macOS TCC to invalidate Accessibility and Screen Recording on updates.
    public static let isAdHocSigned: Bool = selfSigningInfo.isAdHoc

    /// Leaf certificate common name (e.g. `"fatfish"` or `"Apple Development: ..."`), or `nil` when ad-hoc.
    public static let signingAuthority: String? = selfSigningInfo.authority

    /// Human-readable signing classification for the running bundle.
    public static let codeSigningStatus: CodeSigningStatus = classifySigning(
        flags: isAdHocSigned ? SecCodeSignatureFlags.adhoc.rawValue : 0,
        leafCommonName: signingAuthority
    )

    public static func classifySigning(flags: UInt32, leafCommonName: String?) -> CodeSigningStatus {
        guard !isAdHocFlags(flags) else { return .adHoc }
        if let name = leafCommonName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
            return .certificate(authority: name)
        }
        return .adHoc
    }

    public static func isAdHocFlags(_ flags: UInt32) -> Bool {
        (flags & SecCodeSignatureFlags.adhoc.rawValue) != 0
    }

    /// The `.app` bundle a person can drag into System Settings -> Privacy & Security.
    /// Prefers the running `.app` bundle, falling back to installed `~/Applications/fatfish.app`
    /// or `/Applications/fatfish.app` when launched from a bare dev binary.
    public static func appBundleURL(
        bundleURL: URL = Bundle.main.bundleURL,
        homeDirectory: URL = FileManager.default.homeDirectoryForCurrentUser,
        applicationsDirectory: URL = URL(fileURLWithPath: "/Applications", isDirectory: true)
    ) -> URL? {
        let candidates = [
            bundleURL,
            homeDirectory.appendingPathComponent("Applications/fatfish.app", isDirectory: true),
            applicationsDirectory.appendingPathComponent("fatfish.app", isDirectory: true),
        ]
        for candidate in candidates where candidate.pathExtension.lowercased() == "app" {
            var isDir: ObjCBool = false
            if FileManager.default.fileExists(atPath: candidate.path, isDirectory: &isDir), isDir.boolValue {
                return candidate.resolvingSymlinksInPath()
            }
        }
        return nil
    }

    /// Detects other installed `fatfish.app` bundles (e.g. both `/Applications/fatfish.app` and
    /// `~/Applications/fatfish.app`) that differ from the running `.app` bundle. Having two copies
    /// on disk frequently causes System Settings to grant Accessibility to the non-running copy.
    /// Strictly read-only directory presence checks; never touches user data or Keychain.
    public static func duplicateAppBundleURLs(
        bundleURL: URL = Bundle.main.bundleURL,
        homeDirectory: URL = FileManager.default.homeDirectoryForCurrentUser,
        applicationsDirectory: URL = URL(fileURLWithPath: "/Applications", isDirectory: true)
    ) -> [URL] {
        guard bundleURL.pathExtension.lowercased() == "app" else { return [] }
        var runningIsDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: bundleURL.path, isDirectory: &runningIsDir),
            runningIsDir.boolValue
        else { return [] }
        let runningCanonical = bundleURL.resolvingSymlinksInPath().standardizedFileURL.path
        let candidates = [
            homeDirectory.appendingPathComponent("Applications/fatfish.app", isDirectory: true),
            applicationsDirectory.appendingPathComponent("fatfish.app", isDirectory: true),
        ]
        var seen: Set<String> = [runningCanonical]
        var duplicates: [URL] = []
        for candidate in candidates {
            var isDir: ObjCBool = false
            guard FileManager.default.fileExists(atPath: candidate.path, isDirectory: &isDir),
                isDir.boolValue
            else { continue }
            let resolved = candidate.resolvingSymlinksInPath().standardizedFileURL
            if seen.insert(resolved.path).inserted {
                duplicates.append(resolved)
            }
        }
        return duplicates
    }

    /// Formats a bundle path with `~/` when inside `homeDirectory` for readable UI copy.
    public static func displayPath(
        for url: URL,
        homeDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> String {
        let path = url.standardizedFileURL.path
        let home = homeDirectory.resolvingSymlinksInPath().standardizedFileURL.path
        if path == home { return "~" }
        let prefix = home.hasSuffix("/") ? home : home + "/"
        if path.hasPrefix(prefix) {
            return "~/" + path.dropFirst(prefix.count)
        }
        return path
    }

    /// The app icon used inside draggable permission chips.
    public static func appIconImage(for appURL: URL? = nil) -> NSImage {
        if let appURL {
            return NSWorkspace.shared.icon(forFile: appURL.path)
        }
        if let appIcon = NSApp?.applicationIconImage {
            return appIcon
        }
        return NSImage(systemSymbolName: "app.fill", accessibilityDescription: "fatfish") ?? NSImage()
    }

    /// Selects `fatfish.app` in Finder as a fallback for adding it to System Settings manually.
    public static func revealAppInFinder(appURL: URL? = nil) {
        guard let url = appURL ?? appBundleURL() else { return }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    /// For a click on "Open Settings". Opens the matching System Settings privacy pane directly
    /// without pre-inserting an off Accessibility row that would block dragging `fatfish.app` in.
    public static func openSettings(for permission: Permission) {
        let pane: String
        switch permission {
        case .accessibility:
            pane = "Privacy_Accessibility"
        case .screenRecording:
            pane = "Privacy_ScreenCapture"
        case .microphone:
            pane = "Privacy_Microphone"
        }
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)")!)
    }

    /// Explicit user action ONLY: prompts macOS to register the running `fatfish.app` bundle in
    /// System Settings -> Privacy & Security -> Accessibility and opens that pane.
    @discardableResult
    public static func requestAccessibilityAccess() -> Bool {
        // kAXTrustedCheckOptionPrompt, by its documented string value (the global symbol is non-Sendable in Swift 6).
        let trusted = AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt": true] as CFDictionary)
        if !trusted {
            openSettings(for: .accessibility)
        }
        return trusted
    }

    /// Triggered only by an explicit click on the Microphone row. When never asked yet, shows
    /// macOS's native 1-click Allow dialog (Microphone has no drag-and-drop list in System Settings);
    /// if previously denied, opens System Settings -> Microphone where fatfish is now listed.
    @discardableResult
    public static func requestMicrophoneAccess() async -> Bool {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            return true
        case .notDetermined:
            return await AVCaptureDevice.requestAccess(for: .audio)
        case .denied, .restricted:
            openSettings(for: .microphone)
            return false
        @unknown default:
            openSettings(for: .microphone)
            return false
        }
    }

    /// Clears a stale ad-hoc Accessibility TCC entry for this app bundle only (e.g. after upgrading
    /// an ad-hoc release build). When `tccutil` succeeds, prompts macOS to register the exact
    /// running bundle fresh; when macOS refuses a non-root reset of the system TCC database, opens
    /// System Settings and reports `.requiresManualRemoval` so the UI guides the user to click `−`.
    @discardableResult
    public static func resetAccessibilityEntry(
        bundleIdentifier: String? = Bundle.main.bundleIdentifier
    ) async -> ResetOutcome {
        let didReset = await resetTCC(service: "Accessibility", bundleIdentifier: bundleIdentifier)
        if didReset {
            try? await Task.sleep(for: .milliseconds(150))
            _ = AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt": true] as CFDictionary)
            openSettings(for: .accessibility)
            return .resetAndPrompted
        }
        openSettings(for: .accessibility)
        return .requiresManualRemoval
    }

    /// Clears a stale Screen Recording TCC entry for this app bundle only (e.g. when the toggle in
    /// System Settings appears enabled for an older code signature), then opens Screen Recording settings.
    @discardableResult
    public static func resetScreenRecordingEntry(
        bundleIdentifier: String? = Bundle.main.bundleIdentifier
    ) async -> ResetOutcome {
        let didReset = await resetTCC(service: "ScreenCapture", bundleIdentifier: bundleIdentifier)
        if didReset {
            try? await Task.sleep(for: .milliseconds(150))
            _ = CGRequestScreenCaptureAccess()
            openSettings(for: .screenRecording)
            return .resetAndPrompted
        }
        openSettings(for: .screenRecording)
        return .requiresManualRemoval
    }

    /// Resets every currently ungranted capture permission (Accessibility and/or Screen Recording)
    /// in one explicit user action so stale entries from earlier builds clear cleanly together.
    @discardableResult
    public static func resetMissingCaptureEntries(
        accessibilityGranted: Bool,
        screenRecordingGranted: Bool,
        bundleIdentifier: String? = Bundle.main.bundleIdentifier
    ) async -> ResetOutcome {
        var anyReset = false
        if !accessibilityGranted {
            if await resetTCC(service: "Accessibility", bundleIdentifier: bundleIdentifier) {
                anyReset = true
                try? await Task.sleep(for: .milliseconds(120))
                _ = AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt": true] as CFDictionary)
            }
        }
        if !screenRecordingGranted {
            if await resetTCC(service: "ScreenCapture", bundleIdentifier: bundleIdentifier) {
                anyReset = true
                try? await Task.sleep(for: .milliseconds(120))
                _ = CGRequestScreenCaptureAccess()
            }
        }
        openSettings(for: !accessibilityGranted ? .accessibility : .screenRecording)
        return anyReset ? .resetAndPrompted : .requiresManualRemoval
    }

    private static func resetTCC(service: String, bundleIdentifier: String?) async -> Bool {
        let bundleID = (bundleIdentifier?.isEmpty == false) ? bundleIdentifier! : "org.fatfish.app"
        return await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: runTccutilSync(service: service, bundleID: bundleID))
            }
        }
    }

    private nonisolated static func runTccutilSync(service: String, bundleID: String) -> Bool {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/tccutil")
        process.arguments = ["reset", service, bundleID]
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        let exited = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in exited.signal() }
        do {
            try process.run()
        } catch {
            return false
        }
        if exited.wait(timeout: .now() + 5) == .timedOut {
            let pid = process.processIdentifier
            if process.isRunning {
                process.terminate()
                _ = exited.wait(timeout: .now() + .milliseconds(250))
            }
            if process.isRunning, pid > 0 {
                _ = Darwin.kill(pid, SIGKILL)
            }
            process.waitUntilExit()
            return false
        }
        return process.terminationReason == .exit && process.terminationStatus == 0
    }
}
