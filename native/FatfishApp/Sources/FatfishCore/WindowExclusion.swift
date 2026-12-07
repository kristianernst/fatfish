import Foundation

/// Layer-1 pre-capture exclusions enforced before walking Accessibility on macOS,
/// aligned with FAT-29 (`src/capture/redaction.rs`) and FAT-30 (`walker/src/image.rs`).
public enum WindowExclusion {
    public enum Reason: Equatable, Sendable {
        case excludedApp
        case privateWindow
    }

    private static let exactBundles: Set<String> = [
        "com.apple.passwords",
        "com.apple.keychainaccess",
        "com.apple.securityagent",
        "com.apple.loginwindow",
        "com.apple.coreautha",
        "com.apple.coreauthui",
        "com.apple.authorizationhost",
        "com.apple.passbook",
        "com.apple.wallet",
        "org.torproject.torbrowser",
        "torbrowser",
        "tor-browser",
        "tor browser",
        "1password",
        "bitwarden",
        "keepassxc",
        "keepass",
        "keepass2",
        "keepassx",
        "proton-pass",
        "protonpass",
        "enpass",
        "dashlane",
        "lastpass",
        "nordpass",
        "ledger-live-desktop",
        "ledger-live",
        "io.trezor.suite",
        "trezor-suite",
        "sh.fatfish.inspector",
        "org.fatfish.app",
    ]

    private static let bundlePrefixes: [String] = [
        "com.1password",
        "com.agilebits",
        "com.bitwarden",
        "org.keepassxc",
        "com.dashlane",
        "com.lastpass",
        "com.nordpass",
        "com.protonpass",
        "me.proton.pass",
        "com.enpass",
        "in.sinew.enpass",
        "com.roboform",
        "com.keepersecurity",
        "com.authy",
        "com.yubico",
        "com.apple.localauthentication",
        "com.apple.authkit",
        "com.apple.authenticationservices",
        "com.apple.security.",
    ]

    private static let excludedBundleSegments: Set<String> = [
        "bank",
        "banking",
        "1password",
        "bitwarden",
        "keepassxc",
        "keepass",
        "keepass2",
        "keepassx",
        "keychainaccess",
        "torbrowser",
        "dashlane",
        "lastpass",
        "enpass",
        "protonpass",
        "ledger",
        "trezor",
        "coinbase",
        "revolut",
        "wise",
        "stripe",
        "chase",
        "wellsfargo",
        "bankofamerica",
        "citibank",
        "schwab",
        "fidelity",
        "vanguard",
        "pinentry",
        "polkit",
        "askpass",
    ]

    private static let excludedAppNames: Set<String> = [
        "passwords",
        "keychain access",
        "1password",
        "bitwarden",
        "keepassxc",
        "proton pass",
        "enpass",
        "dashlane",
        "lastpass",
        "nordpass",
        "tor browser",
        "wallet",
        "ledger live",
        "trezor suite",
    ]

    private static let excludedAuthTitles: [String] = [
        "unlock login keychain",
        "unlock keychain",
        "wants to make changes",
        "touch id",
        "enter your password",
        "authentication required",
    ]

    private static let privateWindowMarkers: [String] = [
        "private browsing",
        "(incognito)",
        "[incognito]",
        "— incognito",
        "- incognito",
        "(inprivate)",
        "[inprivate]",
        "— inprivate",
        "- inprivate",
        "(private)",
        "[private]",
        "— private",
        "- private",
        "navigation privée",
        "privates surfen",
        "privates fenster",
        "modo incógnito",
        "navigazione in incognito",
        "privat browsing",
        "privat vindue",
        "privat fönster",
        "privat surfning",
        "tor window",
    ]

    /// True if `bundleID` or `appName` belongs to a default-deny password manager,
    /// keychain, OS auth prompt, Tor Browser, or banking/wallet app.
    public static func isExcludedApp(bundleID: String?, appName: String = "") -> Bool {
        if let bundleID {
            let lower = bundleID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if !lower.isEmpty {
                if exactBundles.contains(lower) { return true }
                if bundlePrefixes.contains(where: { prefix in
                    prefix.hasSuffix(".") ? lower.hasPrefix(prefix) : (lower == prefix || lower.hasPrefix(prefix + "."))
                }) {
                    return true
                }
                let segments = lower.split(whereSeparator: { $0 == "." || $0 == "-" || $0 == "_" || $0 == " " }).map(String.init)
                if segments.contains(where: { seg in
                    excludedBundleSegments.contains(seg) || seg.hasPrefix("pinentry") || seg.contains("askpass") || seg.hasPrefix("polkit")
                }) {
                    return true
                }
            }
        }
        let lowerApp = appName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if excludedAppNames.contains(lowerApp) { return true }
        return false
    }

    /// Classifies a window title before walking child AX nodes.
    public static func checkWindowTitle(_ title: String) -> Reason? {
        let lower = title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !lower.isEmpty else { return nil }
        if privateWindowMarkers.contains(where: { lower.contains($0) }) {
            return .privateWindow
        }
        if excludedAuthTitles.contains(where: { lower.contains($0) }) {
            return .excludedApp
        }
        return nil
    }
}
