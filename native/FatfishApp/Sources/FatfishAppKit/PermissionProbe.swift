import AppKit
import ApplicationServices
import FatfishCore

/// What macOS lets this app do. `read` only looks, so it is safe at launch. macOS asks the person
/// only from `openSettings`, which runs on a click.
@MainActor
public enum PermissionProbe {
    public enum Permission: Sendable {
        case accessibility, screenRecording, microphone
    }

    public static func read() -> PermissionStatus {
        PermissionStatus(accessibility: AXIsProcessTrusted(), screenRecording: CGPreflightScreenCaptureAccess())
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
