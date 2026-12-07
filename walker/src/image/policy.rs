//! Excluded-app, private-window, and raw-secret detection for appshot capture.

/// Reason a window is excluded from appshot pixel capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExcludeReason {
    ExcludedApp,
    PrivateWindow,
}

const EXCLUDED_EXACT_BUNDLES: &[&str] = &[
    "com.apple.passwords",
    "com.apple.keychainaccess",
    "com.apple.securityagent",
    "com.apple.loginwindow",
    "com.apple.coreautha",
    "com.apple.authorizationhost",
    "com.apple.passbook",
    "com.apple.wallet",
    "org.torproject.torbrowser",
    "torbrowser",
    "tor-browser",
    "tor browser",
    "org.gnome.seahorse",
    "org.gnome.seahorse.application",
    "org.gnome.world.secrets",
    "seahorse",
    "gnome-keyring",
    "org.gnome.keyring",
    "gcr-prompter",
    "polkit-gnome-authentication-agent-1",
    "org.kde.kwalletmanager",
    "kwalletmanager",
    "kwallet",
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
];

const EXCLUDED_BUNDLE_PREFIXES: &[&str] = &[
    "com.1password",
    "com.agilebits",
    "com.bitwarden",
    "org.keepassxc",
    "com.apple.localauthentication",
    "com.apple.authkit",
    "com.apple.authenticationservices",
    "com.apple.security",
    "com.apple.coreauthui",
    "com.apple.systempreferences.security",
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
    "org.gnome.seahorse",
    "org.gnome.world.secrets",
    "org.torproject.torbrowser",
    "org.kde.kwallet",
    "com.ledger",
    "io.trezor",
    "pinentry",
    "polkit",
];

const EXCLUDED_APP_NAMES: &[&str] = &[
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
    "tor browser",
    "seahorse",
    "gnome keyring",
    "passwords and keys",
    "kwalletmanager",
    "keychain access",
    "ledger live",
    "trezor suite",
    "pinentry",
];

const BROWSER_BUNDLES: &[&str] = &[
    "com.google.chrome",
    "com.apple.safari",
    "company.thebrowser.browser",
    "com.microsoft.edgemac",
    "com.brave.browser",
    "org.mozilla.firefox",
    "org.chromium.chromium",
    "com.kagi.kagimacos",
    "app.zen-browser.zen",
    "com.vivaldi.vivaldi",
    "com.operasoftware.opera",
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "firefox",
    "firefox-esr",
    "brave-browser",
    "brave",
    "microsoft-edge",
    "vivaldi-stable",
    "opera",
    "org.gnome.epiphany",
    "epiphany",
    "librewolf",
    "io.gitlab.librewolf-community",
];

const AUTH_PROMPT_PHRASES: &[&str] = &[
    "wants to use your confidential information",
    "touch id or enter password",
    "enter your password to allow",
    "unlock keychain",
    "unlock your vault",
    "unlock login keyring",
    "enter password to unlock",
    "sign in with passkey",
    "authentication required",
];

const EXPLICIT_PRIVATE_MARKERS: &[&str] = &[
    "private browsing",
    "private window",
    "private tab",
    "(incognito)",
    "(inprivate)",
    "[inprivate]",
    "- incognito",
    "— incognito",
    "- inprivate",
    "— inprivate",
    "- private browsing",
    "— private browsing",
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
];

/// Returns true if `bundle_id` belongs to a default-deny password manager, keychain,
/// Tor Browser, auth prompt, or banking/wallet app.
pub fn is_excluded_bundle(bundle_id: &str) -> bool {
    let lower = bundle_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if EXCLUDED_EXACT_BUNDLES.contains(&lower.as_str()) {
        return true;
    }
    if EXCLUDED_BUNDLE_PREFIXES.iter().any(|prefix| {
        if prefix.ends_with('.') {
            lower.starts_with(prefix)
        } else {
            lower == *prefix || lower.starts_with(&format!("{prefix}."))
        }
    }) {
        return true;
    }
    lower.split(['.', '-', '_', ' ']).any(|seg| {
        matches!(
            seg,
            "bank"
                | "banking"
                | "1password"
                | "bitwarden"
                | "keepassxc"
                | "keepass"
                | "keepass2"
                | "keepassx"
                | "keychainaccess"
                | "seahorse"
                | "kwallet"
                | "torbrowser"
                | "dashlane"
                | "lastpass"
                | "enpass"
                | "protonpass"
                | "ledger"
                | "trezor"
                | "coinbase"
                | "revolut"
                | "wise"
                | "stripe"
                | "chase"
                | "wellsfargo"
                | "bankofamerica"
                | "citibank"
                | "schwab"
                | "fidelity"
                | "vanguard"
                | "pinentry"
                | "polkit"
                | "askpass"
        ) || seg.starts_with("pinentry")
            || seg.contains("askpass")
            || seg.starts_with("polkit")
    })
}

/// Returns true if `bundle_id` or `app_name` identifies a web browser.
pub fn is_browser(bundle_id: &str, app_name: &str) -> bool {
    let bundle = bundle_id.trim().to_ascii_lowercase();
    if !bundle.is_empty()
        && BROWSER_BUNDLES
            .iter()
            .any(|b| bundle == *b || bundle.starts_with(&format!("{b}.")))
    {
        return true;
    }
    let app = app_name.trim().to_ascii_lowercase();
    matches!(
        app.as_str(),
        "google chrome"
            | "chrome"
            | "chromium"
            | "firefox"
            | "mozilla firefox"
            | "brave"
            | "brave browser"
            | "safari"
            | "microsoft edge"
            | "edge"
            | "vivaldi"
            | "opera"
            | "arc"
            | "zen"
            | "zen browser"
            | "epiphany"
            | "web"
            | "librewolf"
    )
}

/// Pre-capture exclusion check across bundle id, app name, and window title.
pub fn check_window_exclusion(
    bundle_id: &str,
    app_name: &str,
    window_title: &str,
) -> Option<ExcludeReason> {
    if is_excluded_bundle(bundle_id) || is_excluded_app_name(app_name) {
        return Some(ExcludeReason::ExcludedApp);
    }
    let title = window_title.trim().to_lowercase();
    if AUTH_PROMPT_PHRASES.iter().any(|p| title.contains(p)) {
        return Some(ExcludeReason::ExcludedApp);
    }
    if is_private_browser_title(bundle_id, app_name, &title) {
        return Some(ExcludeReason::PrivateWindow);
    }
    None
}

fn is_excluded_app_name(app_name: &str) -> bool {
    let lower = app_name.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    EXCLUDED_APP_NAMES
        .iter()
        .any(|name| lower == *name || lower.starts_with(&format!("{name} ")))
}

fn is_private_browser_title(bundle_id: &str, app_name: &str, title_lower: &str) -> bool {
    if title_lower.is_empty() {
        return false;
    }
    if EXPLICIT_PRIVATE_MARKERS
        .iter()
        .any(|marker| title_lower.contains(marker))
    {
        return true;
    }
    if is_browser(bundle_id, app_name) {
        return title_lower.contains("incognito")
            || title_lower.contains("incógnito")
            || title_lower.contains("inkognito")
            || title_lower.contains("inprivate")
            || title_lower.ends_with("— private")
            || title_lower.ends_with("- private")
            || title_lower.ends_with("(private)")
            || title_lower == "private";
    }
    false
}

/// Fail-closed pre-capture secret detector aligned with `fatfish` (`src/engine/ingest.rs`)
/// so `fatfish-walker --with-image` suppresses pixels whenever raw window text or title
/// contains a credential/secret token.
pub fn looks_secret(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let bytes = text.as_bytes();
    if text.match_indices("-----BEGIN ").any(|(pos, _)| {
        let from = pos + "-----BEGIN ".len();
        let len = bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_uppercase() || **b == b' ')
            .count();
        text[from..from + len].contains("PRIVATE KEY")
    }) {
        return true;
    }
    for prefix in [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "sk-ant-",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
    ] {
        if text.contains(prefix) {
            return true;
        }
    }
    let mut i = 0;
    while i < bytes.len() {
        if let Some(rest) = text.get(i..) {
            if (rest.starts_with("AKIA") || rest.starts_with("ASIA"))
                && rest.len() >= 20
                && rest.as_bytes()[4..20]
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                return true;
            }
            if rest.starts_with("AIza")
                && rest.len() >= 39
                && rest.as_bytes()[4..39]
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
            {
                return true;
            }
            if let Some(after) = rest.strip_prefix("sk-") {
                let run = after
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
                    .count();
                if run >= 20 {
                    return true;
                }
            }
            if let Some(after) = rest
                .strip_prefix("Bearer ")
                .or_else(|| rest.strip_prefix("bearer "))
            {
                let run = after
                    .bytes()
                    .take_while(|b| !b.is_ascii_whitespace())
                    .count();
                if run >= 20 {
                    return true;
                }
            }
        }
        i += 1;
    }
    for line in text.lines() {
        let trimmed = line
            .trim_start()
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == ':' || c == '|' || c == ' ');
        if let Some((lhs, rhs)) = trimmed.split_once('=') {
            if rhs.starts_with('=') {
                continue;
            }
            let key = lhs.trim().trim_start_matches("export ").trim();
            let val = rhs.trim().trim_matches(|c| c == '"' || c == '\'');
            let looks_like_code = val.contains('$')
                || val.contains('(')
                || val.contains('[')
                || val.contains("::")
                || val.contains(char::is_whitespace);
            if !looks_like_code
                && val.len() >= 8
                && !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && [
                    "SECRET",
                    "TOKEN",
                    "PASSWORD",
                    "PASSWD",
                    "API_KEY",
                    "PRIVATE_KEY",
                ]
                .iter()
                .any(|kw| key.contains(kw))
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excluded_apps_and_private_titles_are_detected() {
        for (bundle, app, title) in [
            ("com.1password.1password", "1Password", "Vault"),
            ("1password", "1Password", "Main"),
            ("com.bitwarden.desktop", "Bitwarden", "Bitwarden"),
            ("org.keepassxc.KeePassXC", "KeePassXC", "Passwords.kdbx"),
            ("org.keepassxc.KeePassXC", "KeePassXC", "Vault"),
            ("me.proton.pass", "Proton Pass", "Vault"),
            ("in.sinew.enpass", "Enpass", "Enpass"),
            ("com.dashlane.dashlanephonefinal", "Dashlane", "Vault"),
            ("com.lastpass.LastPass", "LastPass", "Vault"),
            ("org.torproject.torbrowser", "Tor Browser", "Start"),
            ("tor browser", "Navigator", "Home"),
            (
                "org.gnome.seahorse.Application",
                "Passwords and Keys",
                "Login",
            ),
            ("seahorse", "Seahorse", "Keyring"),
            ("gnome-keyring", "GNOME Keyring", "Unlock"),
            ("com.chase.bank.mobile", "Chase", "Accounts"),
            ("firefox", "Firefox", "Unlock Login Keyring"),
            ("ledger-live-desktop", "Ledger Live", "Portfolio"),
            ("pinentry-gtk-2", "pinentry", "Passphrase"),
            ("ssh-askpass", "askpass", "Enter"),
        ] {
            assert_eq!(
                check_window_exclusion(bundle, app, title),
                Some(ExcludeReason::ExcludedApp),
                "expected ExcludedApp for ({bundle}, {app}, {title})"
            );
        }

        for (bundle, app, title) in [
            (
                "google-chrome",
                "Google Chrome",
                "Docs - Google Chrome (Incognito)",
            ),
            (
                "org.mozilla.firefox",
                "Firefox",
                "Search — Private Browsing",
            ),
            ("firefox", "Firefox", "Search — Private Browsing"),
            ("brave-browser", "Brave", "Page - Brave (Private)"),
            ("com.apple.Safari", "Safari", "Example — Private Browsing"),
            ("firefox", "Firefox", "Page — Navigation privée"),
            ("chromium", "Chromium", "Suchen — Privates Surfen"),
            ("google-chrome", "Chrome", "Página — Modo incógnito"),
            ("microsoft-edge", "Microsoft Edge", "Docs [InPrivate]"),
        ] {
            assert_eq!(
                check_window_exclusion(bundle, app, title),
                Some(ExcludeReason::PrivateWindow),
                "expected PrivateWindow for ({bundle}, {app}, {title})"
            );
        }

        // Normal work windows pass cleanly.
        for (bundle, app, title) in [
            ("org.fatfish.Fixture", "Fixture", "Fixture notes"),
            (
                "com.microsoft.VSCode",
                "VS Code",
                "private_key.rs — fatfish",
            ),
            ("xterm", "xterm", "Fixture terminal"),
            (
                "org.mozilla.firefox",
                "Firefox",
                "Release notes — Mozilla Firefox",
            ),
        ] {
            assert_eq!(
                check_window_exclusion(bundle, app, title),
                None,
                "normal window falsely excluded: ({bundle}, {app}, {title})"
            );
        }
    }

    #[test]
    fn looks_secret_detects_credentials_and_ignores_code() {
        assert!(looks_secret("AKIAIOSFODNN7EXAMPLE"));
        assert!(looks_secret("sk-proj1234567890abcdefghij"));
        assert!(looks_secret("xoxs-1234567890-abcdef"));
        assert!(looks_secret("-----BEGIN PGP PRIVATE KEY BLOCK-----"));
        assert!(looks_secret("12 | API_KEY=supersecretvalue123"));
        assert!(!looks_secret("MAX_TOKENS == 4096 // note"));
        assert!(!looks_secret("API_KEY = os.environ[\"API_KEY\"]"));
        assert!(!looks_secret("Release notes for checkout"));
    }
}
