//! 4-layer appshot privacy redaction:
//! 1. Pre-capture bundle & private/incognito window denylist.
//! 2. Solid `#080808` pixel painting (`+4 px` clamped) over secure fields before OCR/encode.
//! 3. Unified secret detection across AX text and OCR visible screen text.

use serde::{Deserialize, Serialize};

use crate::engine::looks_secret;

/// Padding expanded around every `AXSecureTextField` / password rect before painting.
pub const REDACT_PADDING_PX: u32 = 4;
/// Solid opaque `#080808` fill painted directly onto raw RGBA pixels.
pub const REDACT_RGBA: [u8; 4] = [8, 8, 8, 255];
/// Schema cap on `opaque_masks_in_stored_pixels`.
pub const MAX_OPAQUE_MASKS: usize = 128;

/// Pixel-space rectangle within an image buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Pre-capture abort reason; aborts both AX text and pixels cleanly.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExcludeReason {
    ExcludedApp,
    PrivateWindow,
}

impl ExcludeReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::ExcludedApp => "appshot_excluded_app",
            Self::PrivateWindow => "appshot_private_window",
        }
    }
}

const EXCLUDED_EXACT_BUNDLES: &[&str] = &[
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
    "com.strongboxsafe.strongbox",
    "com.mstarke.macpass",
    "org.fatfish.app",
    "sh.fatfish.inspector",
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
    "com.strongboxsafe",
    "com.mstarke.macpass",
    "pinentry",
    "polkit",
];

const EXCLUDED_APP_NAMES: &[&str] = &[
    "passwords",
    "wallet",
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
    "com.apple.safaritechnologypreview",
    "company.thebrowser.browser",
    "company.thebrowser.dia",
    "ai.perplexity.comet",
    "com.microsoft.edgemac",
    "com.brave.browser",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.firefoxbeta",
    "org.mozilla.nightly",
    "org.chromium.chromium",
    "com.kagi.kagimacos",
    "app.zen-browser.zen",
    "com.vivaldi.vivaldi",
    "com.operasoftware.opera",
    "com.operasoftware.operagx",
    "com.operasoftware.operaair",
    "com.duckduckgo.macos.browser",
    "net.mullvad.mullvadbrowser",
    "net.waterfox.waterfox",
    "org.mozilla.floorp",
    "com.sigmaos.sigmaos.macos",
    "io.wavebox.wavebox",
    "com.pushplaylabs.sidekick",
    "net.imput.helium",
    "com.electron.min",
    "google-chrome",
    "google-chrome-stable",
    "google-chrome-beta",
    "google-chrome-unstable",
    "chromium",
    "chromium-browser",
    "firefox",
    "firefox-esr",
    "brave-browser",
    "brave",
    "microsoft-edge",
    "vivaldi-stable",
    "vivaldi",
    "opera",
    "waterfox",
    "floorp",
    "org.gnome.epiphany",
    "epiphany",
    "org.kde.falkon",
    "falkon",
    "qutebrowser",
    "librewolf",
    "io.gitlab.librewolf-community",
];

const AUTH_PROMPT_PHRASES: &[&str] = &[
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
];

const EXPLICIT_PRIVATE_MARKERS: &[&str] = &[
    "private browsing",
    "private window",
    "private tab",
    "new incognito",
    "(incognito)",
    "[incognito]",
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
/// Tor Browser, OS security/auth prompt, or banking/wallet app.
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
    // Banking / wallet / auth apps identified by a dedicated bundle segment.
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
                | "strongbox"
                | "macpass"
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

/// Returns true if `app_name` identifies an excluded password manager, keychain, wallet, or Tor app.
pub fn is_excluded_app_name(app_name: &str) -> bool {
    let lower = app_name.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    EXCLUDED_APP_NAMES
        .iter()
        .any(|name| lower == *name || lower.starts_with(&format!("{name} ")))
}

/// Returns true if `bundle_id` is a known web browser.
pub fn is_browser_bundle(bundle_id: &str) -> bool {
    let lower = bundle_id.trim().to_ascii_lowercase();
    !lower.is_empty()
        && BROWSER_BUNDLES
            .iter()
            .any(|b| lower == *b || lower.starts_with(&format!("{b}.")))
}

/// Returns true if `bundle_id` or `app_name` identifies a known web browser.
pub fn is_browser(bundle_id: &str, app_name: &str) -> bool {
    if is_browser_bundle(bundle_id) {
        return true;
    }
    let app = app_name.trim().to_ascii_lowercase();
    matches!(
        app.as_str(),
        "google chrome"
            | "google chrome beta"
            | "google chrome dev"
            | "google chrome canary"
            | "chrome"
            | "chromium"
            | "firefox"
            | "mozilla firefox"
            | "firefox developer edition"
            | "firefox nightly"
            | "brave"
            | "brave browser"
            | "safari"
            | "safari technology preview"
            | "microsoft edge"
            | "edge"
            | "vivaldi"
            | "opera"
            | "opera gx"
            | "opera air"
            | "arc"
            | "dia"
            | "comet"
            | "zen"
            | "zen browser"
            | "orion"
            | "duckduckgo"
            | "mullvad browser"
            | "waterfox"
            | "floorp"
            | "sigmaos"
            | "wavebox"
            | "sidekick"
            | "helium"
            | "falkon"
            | "qutebrowser"
            | "epiphany"
            | "web"
            | "librewolf"
    )
}

/// Layer 1 pre-capture gate: aborts both AX text and pixels for excluded bundles,
/// excluded app names, auth/banking prompts, and private/incognito browser windows.
pub fn check_window_exclusion_with_app(
    bundle_id: &str,
    app_name: &str,
    window_title: &str,
    private_mode: bool,
) -> Option<ExcludeReason> {
    if is_excluded_bundle(bundle_id) || is_excluded_app_name(app_name) {
        return Some(ExcludeReason::ExcludedApp);
    }
    let title = window_title.trim().to_lowercase();
    if AUTH_PROMPT_PHRASES.iter().any(|p| title.contains(p)) {
        return Some(ExcludeReason::ExcludedApp);
    }
    if private_mode || is_private_browser_title(bundle_id, app_name, &title) {
        return Some(ExcludeReason::PrivateWindow);
    }
    None
}

/// Layer 1 pre-capture gate (bundle + window title + private flag).
pub fn check_window_exclusion(
    bundle_id: &str,
    window_title: &str,
    private_mode: bool,
) -> Option<ExcludeReason> {
    check_window_exclusion_with_app(bundle_id, "", window_title, private_mode)
}

fn is_private_browser_title(bundle_id: &str, app_name: &str, title_lower: &str) -> bool {
    if title_lower.is_empty() {
        return false;
    }
    if EXPLICIT_PRIVATE_MARKERS
        .iter()
        .any(|m| title_lower.contains(m))
    {
        return true;
    }
    if is_browser(bundle_id, app_name) {
        return title_lower.contains("incognito")
            || title_lower.contains("incógnito")
            || title_lower.contains("inkognito")
            || title_lower.contains("inprivate")
            || title_lower.contains("new private")
            || title_lower.contains("tor window")
            || title_lower.contains("(private)")
            || title_lower.contains("[private]")
            || title_lower.ends_with("— private")
            || title_lower.ends_with("- private")
            || title_lower.contains(" - private ")
            || title_lower.contains(" — private ")
            || title_lower == "private";
    }
    false
}

/// Layer 2 pixel redaction: expands each secure rect by `+4 px` (clamped to image bounds)
/// and paints solid `#080808` (`RGBA [8, 8, 8, 255]`) directly onto `rgba` BEFORE any
/// OCR or encoding. Returns the exact stored-pixel masks written.
pub fn redact_rgba_buffer(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    secure_rects: &[Rect],
) -> Result<Vec<Rect>, &'static str> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or("invalid_image")?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err("invalid_image");
    }
    let mut masks = Vec::with_capacity(secure_rects.len().min(MAX_OPAQUE_MASKS));
    let stride = width as usize * 4;
    for rect in secure_rects {
        if rect.width == 0 || rect.height == 0 {
            continue;
        }
        let x0 = rect.x.saturating_sub(REDACT_PADDING_PX).min(width);
        let y0 = rect.y.saturating_sub(REDACT_PADDING_PX).min(height);
        let x1 = rect
            .x
            .saturating_add(rect.width)
            .saturating_add(REDACT_PADDING_PX)
            .min(width);
        let y1 = rect
            .y
            .saturating_add(rect.height)
            .saturating_add(REDACT_PADDING_PX)
            .min(height);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        for y in y0..y1 {
            let row = y as usize * stride;
            for x in x0..x1 {
                let off = row + x as usize * 4;
                rgba[off..off + 4].copy_from_slice(&REDACT_RGBA);
            }
        }
        let mask = Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
        push_bounded_mask(&mut masks, mask);
    }
    Ok(masks)
}

/// Appends `mask` while keeping `masks.len() <= MAX_OPAQUE_MASKS` by merging any overflow
/// into the bounding union of the last entry so every painted pixel stays covered.
pub fn push_bounded_mask(masks: &mut Vec<Rect>, mask: Rect) {
    if masks.len() < MAX_OPAQUE_MASKS {
        masks.push(mask);
    } else if let Some(last) = masks.last_mut() {
        let ux0 = last.x.min(mask.x);
        let uy0 = last.y.min(mask.y);
        let ux1 = last
            .x
            .saturating_add(last.width)
            .max(mask.x.saturating_add(mask.width));
        let uy1 = last
            .y
            .saturating_add(last.height)
            .max(mask.y.saturating_add(mask.height));
        *last = Rect {
            x: ux0,
            y: uy0,
            width: ux1 - ux0,
            height: uy1 - uy0,
        };
    }
}

/// Layer 3 unified secret check across AX text, OCR visible screen text, and item metadata.
/// A hit anywhere drops BOTH text and image (zero bytes stored).
pub fn contains_secret_anywhere(
    ax_text: &str,
    ocr_text: Option<&str>,
    reference: Option<&str>,
    locator: Option<&str>,
) -> bool {
    [Some(ax_text), ocr_text, reference, locator]
        .into_iter()
        .flatten()
        .any(looks_secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denylist_blocks_password_managers_keychain_auth_and_private_windows() {
        for bundle in [
            "com.1password.1password",
            "com.agilebits.onepassword7",
            "com.bitwarden.desktop",
            "com.apple.Passwords",
            "com.apple.keychainaccess",
            "com.apple.SecurityAgent",
            "org.keepassxc.keepassxc",
            "com.chase.bank.mobile",
        ] {
            assert_eq!(
                check_window_exclusion(bundle, "Main", false),
                Some(ExcludeReason::ExcludedApp),
                "{bundle}"
            );
        }
        assert_eq!(
            check_window_exclusion(
                "com.google.Chrome",
                "Docs - Google Chrome (Incognito)",
                false
            ),
            Some(ExcludeReason::PrivateWindow)
        );
        assert_eq!(
            check_window_exclusion("com.apple.Safari", "Search — Private Browsing", false),
            Some(ExcludeReason::PrivateWindow)
        );
        assert_eq!(
            check_window_exclusion("com.apple.Safari", "Example", true),
            Some(ExcludeReason::PrivateWindow)
        );
        // Normal dev/work windows pass.
        assert_eq!(
            check_window_exclusion("com.microsoft.VSCode", "private_key.rs — fatfish", false),
            None
        );
        assert_eq!(
            check_window_exclusion("com.apple.Terminal", "fatfish — cargo test", false),
            None
        );
    }

    #[test]
    fn pixel_redaction_paints_padded_080808_clamped_to_bounds() {
        let (w, h) = (32u32, 24u32);
        let mut rgba = vec![200u8; (w * h * 4) as usize];
        let rects = [
            Rect {
                x: 2,
                y: 1,
                width: 6,
                height: 4,
            },
            Rect {
                x: 28,
                y: 20,
                width: 6,
                height: 6,
            },
        ];
        let masks = redact_rgba_buffer(&mut rgba, w, h, &rects).unwrap();
        assert_eq!(
            masks,
            [
                Rect {
                    x: 0,
                    y: 0,
                    width: 12,
                    height: 9,
                },
                Rect {
                    x: 24,
                    y: 16,
                    width: 8,
                    height: 8,
                },
            ]
        );
        for y in 0..h {
            for x in 0..w {
                let px = &rgba[((y * w + x) * 4) as usize..((y * w + x) * 4 + 4) as usize];
                let covered = masks
                    .iter()
                    .any(|m| x >= m.x && x < m.x + m.width && y >= m.y && y < m.y + m.height);
                if covered {
                    assert_eq!(px, REDACT_RGBA, "({x},{y}) must be #080808");
                } else {
                    assert_eq!(px, [200, 200, 200, 200], "({x},{y}) untouched");
                }
            }
        }
    }
}
