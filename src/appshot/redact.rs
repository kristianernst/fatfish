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

/// Normalized `[0.0, 1.0]` rectangle convertible to pixel bounds without under-covering.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl NormalizedRect {
    /// Converts normalized coordinates to pixel bounds using floor/ceil so redaction never shrinks.
    pub fn to_pixels(self, image_width: u32, image_height: u32) -> Option<Rect> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
            || image_width == 0
            || image_height == 0
        {
            return None;
        }
        let w = image_width as f32;
        let h = image_height as f32;
        let x0 = (self.x.clamp(0.0, 1.0) * w).floor() as u32;
        let y0 = (self.y.clamp(0.0, 1.0) * h).floor() as u32;
        let x1 = ((self.x + self.width).clamp(0.0, 1.0) * w).ceil() as u32;
        let y1 = ((self.y + self.height).clamp(0.0, 1.0) * h).ceil() as u32;
        let x1 = x1.min(image_width);
        let y1 = y1.min(image_height);
        (x1 > x0 && y1 > y0).then_some(Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }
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
    "com.apple.authorizationhost",
    "com.apple.passbook",
    "com.apple.wallet",
    "org.torproject.torbrowser",
    "sh.fatfish.inspector",
];

const EXCLUDED_BUNDLE_PREFIXES: &[&str] = &[
    "com.1password",
    "com.agilebits",
    "com.bitwarden",
    "org.keepassxc",
    "com.apple.localauthentication",
    "com.apple.authkit",
    "com.apple.authenticationservices",
    "com.apple.security.",
    "com.dashlane",
    "com.lastpass",
    "com.nordpass",
    "com.protonpass",
    "me.proton.pass",
    "com.enpass",
    "com.authy",
    "com.yubico",
];

const BROWSER_BUNDLES: &[&str] = &[
    "com.google.chrome",
    "com.apple.safari",
    "company.thebrowser.browser",
    "com.microsoft.edgemac",
    "com.brave.browser",
    "org.mozilla.firefox",
    "org.chromium.chromium",
    "com.kagi.kagimacOS",
    "com.kagi.kagimacos",
    "app.zen-browser.zen",
    "com.vivaldi.vivaldi",
    "com.operasoftware.opera",
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "firefox",
    "brave-browser",
    "microsoft-edge",
];

const AUTH_PROMPT_PHRASES: &[&str] = &[
    "wants to use your confidential information",
    "touch id or enter password",
    "enter your password to allow",
    "unlock keychain",
    "unlock your vault",
    "sign in with passkey",
    "authentication required",
];

/// Returns true if `bundle_id` belongs to a default-deny password manager, keychain,
/// OS security/auth prompt, or banking/wallet app.
pub fn is_excluded_bundle(bundle_id: &str) -> bool {
    let lower = bundle_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if EXCLUDED_EXACT_BUNDLES.contains(&lower.as_str()) {
        return true;
    }
    if EXCLUDED_BUNDLE_PREFIXES
        .iter()
        .any(|prefix| lower == *prefix || lower.starts_with(&format!("{prefix}.")))
    {
        return true;
    }
    // Banking / wallet apps identified by a dedicated bundle segment (e.g. com.chase.bank).
    lower.split('.').any(|seg| {
        matches!(
            seg,
            "bank" | "banking" | "1password" | "bitwarden" | "keepassxc" | "keychainaccess"
        )
    })
}

/// Returns true if `bundle_id` is a known web browser.
pub fn is_browser_bundle(bundle_id: &str) -> bool {
    let lower = bundle_id.trim().to_ascii_lowercase();
    BROWSER_BUNDLES
        .iter()
        .any(|b| lower == *b || lower.starts_with(&format!("{b}.")))
}

/// Layer 1 pre-capture gate: aborts both AX text and pixels for excluded bundles,
/// auth/banking prompts, and private/incognito browser windows.
pub fn check_window_exclusion(
    bundle_id: &str,
    window_title: &str,
    private_mode: bool,
) -> Option<ExcludeReason> {
    if is_excluded_bundle(bundle_id) {
        return Some(ExcludeReason::ExcludedApp);
    }
    let title = window_title.trim().to_lowercase();
    if AUTH_PROMPT_PHRASES.iter().any(|p| title.contains(p)) {
        return Some(ExcludeReason::ExcludedApp);
    }
    if private_mode || is_private_browser_title(bundle_id, &title) {
        return Some(ExcludeReason::PrivateWindow);
    }
    None
}

fn is_private_browser_title(bundle_id: &str, title_lower: &str) -> bool {
    if title_lower.is_empty() {
        return false;
    }
    let explicit = [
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
        "privates surfen",
        "modo incógnito",
    ];
    if explicit.iter().any(|m| title_lower.contains(m)) {
        return true;
    }
    if is_browser_bundle(bundle_id) {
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

    #[test]
    fn normalized_rect_never_undercovers() {
        let n = NormalizedRect {
            x: 0.251,
            y: 0.251,
            width: 0.1,
            height: 0.1,
        };
        let r = n.to_pixels(100, 100).unwrap();
        assert_eq!(r.x, 25);
        assert_eq!(r.y, 25);
        assert_eq!(r.width, 11);
        assert_eq!(r.height, 11);
    }
}
