import AppKit
import ApplicationServices
import AVFoundation
import FatfishCore
import Security

/// What macOS lets this app do. `read` only looks, so it is safe at launch. macOS asks the person
/// only from `openSettings`, which runs on a click.
@MainActor
public enum PermissionProbe {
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

    /// True when the running app bundle carries an ad-hoc code signature (per-build CDHash),
    /// which causes macOS TCC to invalidate Accessibility and Screen Recording on updates.
    /// Strictly inspects our own code signature; never touches the Keychain.
    public static let isAdHocSigned: Bool = {
        var selfCode: SecCode?
        guard SecCodeCopySelf([], &selfCode) == errSecSuccess, let selfCode else { return false }
        var staticCode: SecStaticCode?
        guard SecCodeCopyStaticCode(selfCode, [], &staticCode) == errSecSuccess, let staticCode else { return false }
        var info: CFDictionary?
        guard SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
            let dict = info as? [String: Any],
            let flags = dict[kSecCodeInfoFlags as String] as? UInt32
        else { return false }
        return isAdHocFlags(flags)
    }()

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
    /// an ad-hoc release build), then opens Accessibility settings so the next drag registers cleanly.
    public static func resetAccessibilityEntry(bundleIdentifier: String? = Bundle.main.bundleIdentifier) async {
        await resetTCC(service: "Accessibility", bundleIdentifier: bundleIdentifier)
        openSettings(for: .accessibility)
    }

    /// Clears a stale Screen Recording TCC entry for this app bundle only (e.g. when the toggle in
    /// System Settings appears enabled for an older code signature), then opens Screen Recording settings.
    public static func resetScreenRecordingEntry(bundleIdentifier: String? = Bundle.main.bundleIdentifier) async {
        await resetTCC(service: "ScreenCapture", bundleIdentifier: bundleIdentifier)
        openSettings(for: .screenRecording)
    }

    private static func resetTCC(service: String, bundleIdentifier: String?) async {
        let bundleID = (bundleIdentifier?.isEmpty == false) ? bundleIdentifier! : "org.fatfish.app"
        await Task.detached(priority: .userInitiated) {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/tccutil")
            process.arguments = ["reset", service, bundleID]
            process.standardOutput = FileHandle.nullDevice
            process.standardError = FileHandle.nullDevice
            do {
                try process.run()
                process.waitUntilExit()
            } catch {
                // Best effort: fall through and still open System Settings.
            }
        }.value
    }
}
