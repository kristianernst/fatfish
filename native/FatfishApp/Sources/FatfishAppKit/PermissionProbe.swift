import AppKit
import ApplicationServices
import AVFoundation
import FatfishCore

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
        PermissionStatus(
            accessibility: AXIsProcessTrusted(),
            screenRecording: CGPreflightScreenCaptureAccess(),
            microphone: AVCaptureDevice.authorizationStatus(for: .audio) == .authorized)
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

    /// For a click on "Open Settings". The request lists fatfish under that permission, and the
    /// first time macOS shows its own prompt. Then System Settings opens on the pane.
    public static func openSettings(for permission: Permission) {
        let pane: String
        switch permission {
        case .accessibility:
            // kAXTrustedCheckOptionPrompt, by its value: the constant is a mutable global to Swift 6.
            _ = AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt": true] as CFDictionary)
            pane = "Privacy_Accessibility"
        case .screenRecording:
            _ = CGRequestScreenCaptureAccess()
            pane = "Privacy_ScreenCapture"
        case .microphone:
            // Asked for where the microphone is turned on. Here the pane is only opened.
            pane = "Privacy_Microphone"
        }
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)")!)
    }
}
