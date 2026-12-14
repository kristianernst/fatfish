import Foundation

/// Layer-1 pre-capture exclusions enforced before walking Accessibility on macOS,
/// aligned with `src/appshot/redact.rs`.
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
        "com.strongboxsafe.strongbox",
        "com.mstarke.macpass",
        "org.fatfish.app",
        "sh.fatfish.inspector",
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
        "com.apple.coreauthui",
        "com.apple.systempreferences.security",
        "com.apple.security",
        "org.torproject.torbrowser",
        "com.ledger",
        "io.trezor",
        "com.strongboxsafe",
        "com.mstarke.macpass",
        "pinentry",
        "polkit",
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
        "strongbox",
        "macpass",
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

    private static let excludedAppNames: [String] = [
        "passwords",
        "keychain access",
        "1password",
        "bitwarden",
        "keepassxc",
        "keepass",
        "keepass2",
        "keepassx",
        "proton pass",
        "protonpass",
        "enpass",
        "dashlane",
        "lastpass",
        "nordpass",
        "strongbox",
        "macpass",
        "tor browser",
        "wallet",
        "ledger live",
        "trezor suite",
        "pinentry",
    ]

    private static let browserBundleMarkers: [String] = [
        "com.apple.safari",
        "com.apple.safaritechnologypreview",
        "com.google.chrome",
        "org.chromium.chromium",
        "com.brave.browser",
        "org.mozilla.firefox",
        "org.mozilla.firefoxdeveloperedition",
        "org.mozilla.firefoxbeta",
        "com.microsoft.edgemac",
        "company.thebrowser.browser",
        "company.thebrowser.dia",
        "ai.perplexity.comet",
        "com.kagi.kagimacos",
        "com.vivaldi.vivaldi",
        "com.operasoftware.opera",
        "com.operasoftware.operagx",
        "com.operasoftware.operaair",
        "app.zen-browser.zen",
        "org.mozilla.nightly",
        "com.duckduckgo.macos.browser",
        "net.mullvad.mullvadbrowser",
        "io.gitlab.librewolf-community",
        "net.waterfox.waterfox",
        "org.mozilla.floorp",
        "com.sigmaos.sigmaos.macos",
        "io.wavebox.wavebox",
        "com.pushplaylabs.sidekick",
        "net.imput.helium",
        "com.electron.min",
    ]

    private static let browserAppNames: Set<String> = [
        "google chrome",
        "google chrome beta",
        "google chrome dev",
        "google chrome canary",
        "chrome",
        "chromium",
        "firefox",
        "mozilla firefox",
        "firefox developer edition",
        "firefox nightly",
        "brave",
        "brave browser",
        "safari",
        "safari technology preview",
        "microsoft edge",
        "edge",
        "vivaldi",
        "opera",
        "opera gx",
        "opera air",
        "arc",
        "dia",
        "comet",
        "zen",
        "zen browser",
        "orion",
        "duckduckgo",
        "mullvad browser",
        "librewolf",
        "waterfox",
        "floorp",
        "sigmaos",
        "wavebox",
        "sidekick",
        "helium",
    ]

    private static let excludedAuthTitles: [String] = [
        "unlock login keychain",
        "unlock login keyring",
        "unlock keychain",
        "unlock your vault",
        "sign in with passkey",
        "wants to make changes",
        "wants to use your confidential information",
        "touch id or enter password",
        "touch id",
        "enter your password to allow",
        "enter your password",
        "enter password to unlock",
        "enter passphrase",
        "authentication required",
    ]

    /// Unambiguous private-browsing window markers matched across any app.
    /// Ambiguous suffixes such as `"- private"` or `"(private)"` are scoped to browsers below.
    private static let privateWindowMarkers: [String] = [
        "private browsing",
        "private window",
        "private tab",
        "new incognito",
        "(incognito)",
        "[incognito]",
        "— incognito",
        "- incognito",
        "(inprivate)",
        "[inprivate]",
        "— inprivate",
        "- inprivate",
        "navigation privée",
        "navegación privada",
        "ventana privada",
        "privates surfen",
        "privates fenster",
        "modo incógnito",
        "navigazione in incognito",
        "navigazione privata",
        "navegação privada",
        "janela anônima",
        "navegação anônima",
        "privénavigatie",
        "privévenster",
        "privat browsing",
        "privat vindue",
        "privat fönster",
        "privat surfning",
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
        if !lowerApp.isEmpty,
            excludedAppNames.contains(where: { lowerApp == $0 || lowerApp.hasPrefix($0 + " ") })
        {
            return true
        }
        return false
    }

    public static func isBrowserBundle(_ bundleID: String?) -> Bool {
        guard let bundleID else { return false }
        let lower = bundleID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !lower.isEmpty else { return false }
        return browserBundleMarkers.contains { lower == $0 || lower.hasPrefix($0 + ".") }
    }

    public static func isBrowser(bundleID: String?, appName: String = "") -> Bool {
        if isBrowserBundle(bundleID) { return true }
        let lowerApp = appName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return !lowerApp.isEmpty && browserAppNames.contains(lowerApp)
    }

    /// Classifies a window title (with optional browser `bundleID`/`appName` scoping) before walking child AX nodes.
    public static func checkWindowTitle(_ title: String, bundleID: String? = nil, appName: String = "") -> Reason? {
        let lower = title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !lower.isEmpty else { return nil }
        if privateWindowMarkers.contains(where: { lower.contains($0) }) {
            return .privateWindow
        }
        if isBrowser(bundleID: bundleID, appName: appName) {
            if lower.contains("sign in with chatgpt") || lower.contains("auth.openai.com")
                || (lower.contains("127.0.0.1:") && lower.contains("/auth/callback")) {
                return .excludedApp
            }
            if lower.contains("incognito")
                || lower.contains("incógnito")
                || lower.contains("inkognito")
                || lower.contains("inprivate")
                || lower.contains("new private")
                || lower.contains("tor window")
                || lower.contains("(private)")
                || lower.contains("[private]")
                || lower.hasSuffix(" - private")
                || lower.hasSuffix(" — private")
                || lower.contains(" - private ")
                || lower.contains(" — private ")
                || lower == "private"
            {
                return .privateWindow
            }
        }
        if excludedAuthTitles.contains(where: { lower.contains($0) }) {
            return .excludedApp
        }
        return nil
    }
}
