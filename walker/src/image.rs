//! Platform-independent Linux appshot image pipeline: ZPixmap RGBA8 unpacking,
//! fail-closed `#080808` password masking, stripped PNG encoding, FAT-29 bit-identical
//! 4x4 tiled dHash, excluded-app/private-window detection, and wire payload types.

use serde::{Deserialize, Serialize};

/// Padding expanded around every password/secure rect before painting `#080808`.
pub const REDACT_PADDING_PX: i32 = 4;
/// Solid opaque `#080808` fill painted onto raw RGBA pixels.
pub const REDACT_RGBA: [u8; 4] = [8, 8, 8, 255];
/// Cap on stored opaque masks; overflow merges into a bounding union.
pub const MAX_MASKS: usize = 128;
/// Maximum longest edge for stored/transmitted appshot PNGs (matches FAT-29 `MAX_STORED_LONG_EDGE`).
pub const MAX_STORED_LONG_EDGE: u32 = 1568;
/// Maximum allowed image dimension on either axis.
pub const MAX_IMAGE_DIM: u32 = 4096;
/// Maximum allowed total pixels (`4096 * 4096`).
pub const MAX_IMAGE_PIXELS: u64 = 4096 * 4096;
/// Maximum encoded PNG payload size (4 MiB).
pub const MAX_PNG_BYTES: usize = 4_194_304;
/// 4x4 grid of 64-bit tile hashes = 128 bytes.
pub const DHASH_BYTES: usize = 128;

const TILE_GRID: usize = 4;
const SAMPLE_COLS: usize = 9;
const SAMPLE_ROWS: usize = 8;
const MAX_CELL_SAMPLES: usize = 6;

/// Signed pixel-space rectangle (allows pre-clamping window-relative coordinates).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MaskRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Per-modality capture status emitted when `--with-image` is active.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModalityStatus {
    pub ax: String,
    pub image: String,
}

/// Optional redacted PNG payload emitted when `--with-image` succeeds.
/// Aligned directly with `FAT-29`'s `CaptureImageJson` wire contract so
/// `fatfish-walker --with-image` pipes straight into `fatfish capture --image`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePayload {
    pub mime_type: String,
    pub data_base64: String,
    pub width: u32,
    pub height: u32,
    pub original_width: u32,
    pub original_height: u32,
    pub opaque_masks_in_stored_pixels: Vec<MaskRect>,
    pub redacted_rects_count: usize,
    pub tiled_dhash_base64: String,
}

/// Byte order reported by the X11 server (`Setup.image_byte_order`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ByteOrder {
    LsbFirst,
    MsbFirst,
}

/// X11 ZPixmap image layout descriptor for RGBA8 unpacking.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ZPixmapFormat {
    pub width: u32,
    pub height: u32,
    pub depth: u8,
    pub bits_per_pixel: u8,
    pub scanline_pad: u8,
    pub byte_order: ByteOrder,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
}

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
/// Tor Browser, auth prompt, or banking/wallet app (aligned with FAT-29).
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

/// Projects AT-SPI screen-space password rectangles into X11 window-buffer pixels using
/// the AT-SPI `Frame` screen geometry (`frame_rect`) and X11 window geometry (`origin_x/y`,
/// `win_w/h`). Separates additive CSD/SSD border margins from multiplicative HiDPI scale
/// so password masks stay pixel-accurate on GTK4 CSD shadows, SSD titlebars, and HiDPI,
/// and fails closed if the window moved or geometry does not reconcile.
pub fn project_screen_masks(
    frame_rect: Option<MaskRect>,
    win_origin_x: i32,
    win_origin_y: i32,
    win_w: u32,
    win_h: u32,
    screen_rects: &[MaskRect],
) -> Result<Vec<MaskRect>, String> {
    if screen_rects.is_empty() {
        return Ok(Vec::new());
    }
    if win_w == 0 || win_h == 0 {
        return Err("empty window dimensions for mask projection".into());
    }
    let frame = frame_rect
        .ok_or_else(|| "missing AT-SPI frame extents for password masking".to_string())?;
    if frame.width <= 0 || frame.height <= 0 {
        return Err("non-positive AT-SPI frame extents".into());
    }

    let win_x = f64::from(win_origin_x);
    let win_y = f64::from(win_origin_y);
    let win_wf = f64::from(win_w);
    let win_hf = f64::from(win_h);
    let frame_x = f64::from(frame.x);
    let frame_y = f64::from(frame.y);
    let frame_w = f64::from(frame.width);
    let frame_h = f64::from(frame.height);

    // 1. Check integer scale factors (1x, 2x, 3x, 4x) with additive CSD/SSD decoration
    //    margins. Simultaneous 4-edge enclosure distinguishes genuine CSD (X11 surface
    //    encloses AT-SPI frame) or SSD (AT-SPI frame encloses X11 client window) from
    //    translation drift, which fails closed.
    let mut matched_scale: Option<(f64, f64)> = None;
    for s in [1.0_f64, 2.0, 3.0, 4.0] {
        let fx = frame_x * s;
        let fy = frame_y * s;
        let fw = frame_w * s;
        let fh = frame_h * s;
        let left_dx = fx - win_x;
        let right_dx = (win_x + win_wf) - (fx + fw);
        let top_dy = fy - win_y;
        let bottom_dy = (win_y + win_hf) - (fy + fh);
        let tol = 4.0 * s;
        let win_encloses_frame =
            left_dx >= -tol && right_dx >= -tol && top_dy >= -tol && bottom_dy >= -tol;
        let frame_encloses_win =
            left_dx <= tol && right_dx <= tol && top_dy <= tol && bottom_dy <= tol;
        if (win_encloses_frame || frame_encloses_win)
            && (left_dx - right_dx).abs() <= 8.0 * s
            && left_dx.abs() <= 64.0 * s
            && top_dy.abs() <= 96.0 * s
            && bottom_dy.abs() <= 96.0 * s
            && (win_wf - fw).abs() <= 128.0 * s
            && (win_hf - fh).abs() <= 128.0 * s
        {
            matched_scale = Some((s, s));
            break;
        }
    }

    // 2. Otherwise allow fractional HiDPI scale (e.g. 1.25x, 1.5x) only when AT-SPI frame
    //    and X11 drawable match tightly in both aspect ratio and scaled origin.
    let (sx, sy) = if let Some(scale) = matched_scale {
        scale
    } else {
        let sx = win_wf / frame_w;
        let sy = win_hf / frame_h;
        if sx.is_finite()
            && sy.is_finite()
            && (0.5..=4.0).contains(&sx)
            && (0.5..=4.0).contains(&sy)
            && (sx - sy).abs() <= 0.05
            && (frame_x * sx - win_x).abs() <= 4.0
            && (frame_y * sy - win_y).abs() <= 4.0
        {
            (sx, sy)
        } else {
            return Err(format!(
                "AT-SPI frame/X11 geometry mismatch (ratio {sx:.2}x, {sy:.2}x)"
            ));
        }
    };

    let mut out = Vec::with_capacity(screen_rects.len());
    for r in screen_rects {
        if r.width <= 0 || r.height <= 0 {
            return Err("non-positive password rect".into());
        }
        let rel_x0 = f64::from(r.x) * sx - win_x;
        let rel_y0 = f64::from(r.y) * sy - win_y;
        let rel_x1 = (i64::from(r.x) + i64::from(r.width)) as f64 * sx - win_x;
        let rel_y1 = (i64::from(r.y) + i64::from(r.height)) as f64 * sy - win_y;
        let x0 = rel_x0
            .floor()
            .clamp(i64::from(i32::MIN) as f64, i64::from(i32::MAX) as f64) as i32;
        let y0 = rel_y0
            .floor()
            .clamp(i64::from(i32::MIN) as f64, i64::from(i32::MAX) as f64) as i32;
        let x1 = rel_x1
            .ceil()
            .clamp(i64::from(i32::MIN) as f64, i64::from(i32::MAX) as f64) as i32;
        let y1 = rel_y1
            .ceil()
            .clamp(i64::from(i32::MIN) as f64, i64::from(i32::MAX) as f64) as i32;
        let w = x1.saturating_sub(x0);
        let h = y1.saturating_sub(y0);
        if w <= 0 || h <= 0 {
            return Err("projected password rect collapsed to empty".into());
        }
        out.push(MaskRect {
            x: x0,
            y: y0,
            width: w,
            height: h,
        });
    }
    Ok(out)
}

/// Downscales an RGBA8 frame to `max(w, h) <= max_long_edge` (integer box averaging),
/// scales every mask rect via conservative `floor`/`ceil` projection, re-paints solid
/// `#080808` over the scaled masks, and verifies every mask pixel (matching `FAT-29`).
pub fn downscale_and_repaint_masks(
    rgba: &[u8],
    width: u32,
    height: u32,
    masks: &[MaskRect],
    max_long_edge: u32,
) -> Result<(Vec<u8>, u32, u32, Vec<MaskRect>), String> {
    check_rgba_buffer(rgba, width, height)?;
    if width <= max_long_edge && height <= max_long_edge {
        return Ok((rgba.to_vec(), width, height, masks.to_vec()));
    }
    let (sw, sh) = if width >= height {
        let sh = ((u64::from(height) * u64::from(max_long_edge) + u64::from(width) / 2)
            / u64::from(width))
        .max(1) as u32;
        (max_long_edge.max(1), sh)
    } else {
        let sw = ((u64::from(width) * u64::from(max_long_edge) + u64::from(height) / 2)
            / u64::from(height))
        .max(1) as u32;
        (sw, max_long_edge.max(1))
    };
    let w = width as usize;
    let h = height as usize;
    let dsw = sw as usize;
    let dsh = sh as usize;
    let mut out = vec![0u8; dsw * dsh * 4];
    for dy in 0..dsh {
        let y0 = dy * h / dsh;
        let y1 = (((dy + 1) * h).div_ceil(dsh)).max(y0 + 1).min(h);
        for dx in 0..dsw {
            let x0 = dx * w / dsw;
            let x1 = (((dx + 1) * w).div_ceil(dsw)).max(x0 + 1).min(w);
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for y in y0..y1 {
                let row = &rgba[(y * w + x0) * 4..(y * w + x1) * 4];
                for px in row.chunks_exact(4) {
                    sum[0] += u64::from(px[0]);
                    sum[1] += u64::from(px[1]);
                    sum[2] += u64::from(px[2]);
                    sum[3] += u64::from(px[3]);
                    count += 1;
                }
            }
            let dst = (dy * dsw + dx) * 4;
            if count > 0 {
                for c in 0..4 {
                    out[dst + c] = (sum[c] / count) as u8;
                }
            }
        }
    }
    let sx = f64::from(sw) / f64::from(width);
    let sy = f64::from(sh) / f64::from(height);
    let mut scaled_masks = Vec::with_capacity(masks.len());
    for m in masks {
        let x0 = ((f64::from(m.x) * sx).floor() as i64).clamp(0, i64::from(sw));
        let y0 = ((f64::from(m.y) * sy).floor() as i64).clamp(0, i64::from(sh));
        let x1 =
            (((f64::from(m.x) + f64::from(m.width)) * sx).ceil() as i64).clamp(0, i64::from(sw));
        let y1 =
            (((f64::from(m.y) + f64::from(m.height)) * sy).ceil() as i64).clamp(0, i64::from(sh));
        let mw = (x1 - x0).max(1).min(i64::from(sw) - x0) as i32;
        let mh = (y1 - y0).max(1).min(i64::from(sh) - y0) as i32;
        scaled_masks.push(MaskRect {
            x: x0 as i32,
            y: y0 as i32,
            width: mw,
            height: mh,
        });
    }
    let stride = dsw * 4;
    for mask in &scaled_masks {
        let x0 = mask.x as usize;
        let y0 = mask.y as usize;
        let x1 = (x0 + mask.width as usize).min(dsw);
        let y1 = (y0 + mask.height as usize).min(dsh);
        for y in y0..y1 {
            let row = y * stride;
            for x in x0..x1 {
                let off = row + x * 4;
                out[off..off + 4].copy_from_slice(&REDACT_RGBA);
            }
        }
    }
    verify_opaque_masks(&out, sw, sh, &scaled_masks)?;
    Ok((out, sw, sh, scaled_masks))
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

/// Pads each positive `MaskRect` by `+4 px`, clamps strictly to `[0, width) x [0, height)`,
/// enforces `MAX_MASKS = 128` via bounding-union merge, paints solid `#080808`, and
/// verifies every clamped pixel with `verify_opaque_masks()` (fail-closed).
pub fn apply_masks(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    rects: &[MaskRect],
) -> Result<Vec<MaskRect>, String> {
    check_rgba_buffer(rgba, width, height)?;

    // Pad, clamp, and bound to MAX_MASKS before painting so any union-merged rect
    // is also painted solid `#080808` across its entire bounding box.
    let mut masks = Vec::with_capacity(rects.len().min(MAX_MASKS));
    let w_i64 = i64::from(width);
    let h_i64 = i64::from(height);
    let pad = i64::from(REDACT_PADDING_PX);

    for rect in rects {
        if rect.width <= 0 || rect.height <= 0 {
            return Err("non-positive password mask rect".into());
        }
        let x0 = (i64::from(rect.x) - pad).clamp(0, w_i64);
        let y0 = (i64::from(rect.y) - pad).clamp(0, h_i64);
        let x1 = (i64::from(rect.x) + i64::from(rect.width) + pad).clamp(0, w_i64);
        let y1 = (i64::from(rect.y) + i64::from(rect.height) + pad).clamp(0, h_i64);
        if x1 <= x0 || y1 <= y0 {
            return Err("password mask rect fell outside image bounds".into());
        }
        let clamped = MaskRect {
            x: x0 as i32,
            y: y0 as i32,
            width: (x1 - x0) as i32,
            height: (y1 - y0) as i32,
        };
        push_bounded_mask(&mut masks, clamped);
    }

    let stride = width as usize * 4;
    for mask in &masks {
        let x0 = mask.x as usize;
        let y0 = mask.y as usize;
        let x1 = x0 + mask.width as usize;
        let y1 = y0 + mask.height as usize;
        for y in y0..y1 {
            let row = y * stride;
            for x in x0..x1 {
                let off = row + x * 4;
                rgba[off..off + 4].copy_from_slice(&REDACT_RGBA);
            }
        }
    }

    verify_opaque_masks(rgba, width, height, &masks)?;
    Ok(masks)
}

fn push_bounded_mask(masks: &mut Vec<MaskRect>, mask: MaskRect) {
    if masks.len() < MAX_MASKS {
        masks.push(mask);
    } else if let Some(last) = masks.last_mut() {
        let ux0 = i64::from(last.x).min(i64::from(mask.x));
        let uy0 = i64::from(last.y).min(i64::from(mask.y));
        let ux1 = (i64::from(last.x) + i64::from(last.width))
            .max(i64::from(mask.x) + i64::from(mask.width));
        let uy1 = (i64::from(last.y) + i64::from(last.height))
            .max(i64::from(mask.y) + i64::from(mask.height));
        *last = MaskRect {
            x: ux0 as i32,
            y: uy0 as i32,
            width: (ux1 - ux0) as i32,
            height: (uy1 - uy0) as i32,
        };
    }
}

/// Fail-closed post-mask verifier: confirms every clamped pixel inside every mask rect
/// is solid `#080808` (`[8, 8, 8, 255]`).
pub fn verify_opaque_masks(
    rgba: &[u8],
    width: u32,
    height: u32,
    masks: &[MaskRect],
) -> Result<(), String> {
    check_rgba_buffer(rgba, width, height)?;
    let w_i64 = i64::from(width);
    let h_i64 = i64::from(height);
    let stride = width as usize * 4;

    for mask in masks {
        if mask.width <= 0 || mask.height <= 0 {
            return Err("non-positive mask rect during verification".into());
        }
        let x0 = i64::from(mask.x).clamp(0, w_i64) as usize;
        let y0 = i64::from(mask.y).clamp(0, h_i64) as usize;
        let x1 = (i64::from(mask.x) + i64::from(mask.width)).clamp(0, w_i64) as usize;
        let y1 = (i64::from(mask.y) + i64::from(mask.height)).clamp(0, h_i64) as usize;
        if x1 <= x0 || y1 <= y0 {
            return Err("mask rect fell outside image bounds".into());
        }
        for y in y0..y1 {
            let row = y * stride;
            for x in x0..x1 {
                let off = row + x * 4;
                if rgba[off..off + 4] != REDACT_RGBA {
                    return Err(format!("mask pixel ({x}, {y}) is not solid #080808"));
                }
            }
        }
    }
    Ok(())
}

/// Unpacks an X11 `ZPixmap` pixel buffer (depth 24/32, LSBFirst/MSBFirst, arbitrary visual
/// RGB bitmasks, row stride/pad) into opaque RGBA8 bytes.
pub fn unpack_zpixmap_to_rgba(data: &[u8], fmt: &ZPixmapFormat) -> Result<Vec<u8>, String> {
    check_dimensions(fmt.width, fmt.height)?;
    if !matches!(fmt.depth, 24 | 32) {
        return Err(format!("unsupported ZPixmap depth: {}", fmt.depth));
    }
    if !matches!(fmt.bits_per_pixel, 24 | 32) {
        return Err(format!(
            "unsupported ZPixmap bits_per_pixel: {}",
            fmt.bits_per_pixel
        ));
    }
    if !matches!(fmt.scanline_pad, 8 | 16 | 32) {
        return Err(format!(
            "unsupported ZPixmap scanline_pad: {}",
            fmt.scanline_pad
        ));
    }
    let (rm, gm, bm) = (fmt.red_mask, fmt.green_mask, fmt.blue_mask);
    if rm == 0 || gm == 0 || bm == 0 || (rm & gm) != 0 || (rm & bm) != 0 || (gm & bm) != 0 {
        return Err("invalid ZPixmap visual RGB masks".into());
    }
    if fmt.bits_per_pixel == 24 && ((rm | gm | bm) >> 24) != 0 {
        return Err("invalid 24bpp ZPixmap RGB mask outside pixel width".into());
    }
    let r_chan = ChannelMask::new(rm);
    let g_chan = ChannelMask::new(gm);
    let b_chan = ChannelMask::new(bm);
    for ch in [&r_chan, &g_chan, &b_chan] {
        let plus_one = ch
            .max
            .checked_add(1)
            .ok_or("non-contiguous ZPixmap RGB mask")?;
        if !plus_one.is_power_of_two() {
            return Err("non-contiguous ZPixmap RGB mask".into());
        }
    }

    let w = fmt.width as usize;
    let h = fmt.height as usize;
    let bpp = usize::from(fmt.bits_per_pixel);
    let pad = usize::from(fmt.scanline_pad);
    let row_bits = w
        .checked_mul(bpp)
        .ok_or_else(|| "ZPixmap row width overflow".to_string())?;
    let padded_bits = row_bits
        .div_ceil(pad)
        .checked_mul(pad)
        .ok_or_else(|| "ZPixmap stride overflow".to_string())?;
    let row_stride = padded_bits / 8;
    let needed = row_stride
        .checked_mul(h)
        .ok_or_else(|| "ZPixmap buffer size overflow".to_string())?;
    if data.len() < needed {
        return Err("ZPixmap buffer shorter than expected".into());
    }

    let bytes_per_pixel = bpp / 8;

    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = &data[y * row_stride..y * row_stride + row_stride];
        let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let s = x * bytes_per_pixel;
            let pixel = match (bytes_per_pixel, fmt.byte_order) {
                (4, ByteOrder::LsbFirst) => {
                    u32::from_le_bytes([src_row[s], src_row[s + 1], src_row[s + 2], src_row[s + 3]])
                }
                (4, ByteOrder::MsbFirst) => {
                    u32::from_be_bytes([src_row[s], src_row[s + 1], src_row[s + 2], src_row[s + 3]])
                }
                (3, ByteOrder::LsbFirst) => {
                    u32::from(src_row[s])
                        | (u32::from(src_row[s + 1]) << 8)
                        | (u32::from(src_row[s + 2]) << 16)
                }
                (3, ByteOrder::MsbFirst) => {
                    (u32::from(src_row[s]) << 16)
                        | (u32::from(src_row[s + 1]) << 8)
                        | u32::from(src_row[s + 2])
                }
                _ => unreachable!("bits_per_pixel validated as 24 or 32"),
            };
            let d = x * 4;
            dst_row[d] = r_chan.extract(pixel);
            dst_row[d + 1] = g_chan.extract(pixel);
            dst_row[d + 2] = b_chan.extract(pixel);
            dst_row[d + 3] = 255;
        }
    }
    Ok(rgba)
}

struct ChannelMask {
    mask: u32,
    shift: u32,
    max: u32,
}

impl ChannelMask {
    fn new(mask: u32) -> Self {
        let shift = mask.trailing_zeros();
        let max = mask >> shift;
        Self { mask, shift, max }
    }

    #[inline(always)]
    fn extract(&self, pixel: u32) -> u8 {
        let value = (pixel & self.mask) >> self.shift;
        if self.max == 255 {
            value as u8
        } else {
            ((u64::from(value) * 255 + u64::from(self.max) / 2) / u64::from(self.max)) as u8
        }
    }
}

/// Encodes an RGBA8 buffer to a metadata-stripped 8-bit PNG, enforcing `MAX_PNG_BYTES`.
pub fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    encode_rgba_png_with_limit(rgba, width, height, MAX_PNG_BYTES)
}

fn encode_rgba_png_with_limit(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    check_rgba_buffer(rgba, width, height)?;
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("png header error: {e}"))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("png encode error: {e}"))?;
    writer
        .finish()
        .map_err(|e| format!("png finish error: {e}"))?;
    if out.len() > max_bytes {
        return Err(format!(
            "encoded PNG exceeds {max_bytes} bytes ({} bytes)",
            out.len()
        ));
    }
    Ok(out)
}

/// Computes the 128-byte 4x4 tiled `dHash` bit-identically to macOS `FAT-29`
/// (`src/appshot/dhash.rs` & `native/AppshotCapture.swift`):
/// 4x4 tiles, 9x8 strided area mean (max 6 samples/axis) using integer Rec.601 luma
/// `(77*R + 150*G + 29*B) >> 8`, horizontal comparison `row_means[c] > row_means[c + 1]`
/// packed as 16 little-endian `u64` words.
pub fn tiled_dhash_4x4(rgba: &[u8], width: u32, height: u32) -> Result<[u8; DHASH_BYTES], String> {
    check_rgba_buffer(rgba, width, height)?;
    let w = width as usize;
    let h = height as usize;
    let mut out = [0u8; DHASH_BYTES];

    for ty in 0..TILE_GRID {
        let tile_y0 = ty * h / TILE_GRID;
        let tile_y1 = ((ty + 1) * h / TILE_GRID).max(tile_y0 + 1).min(h);
        let tile_h = tile_y1 - tile_y0;
        for tx in 0..TILE_GRID {
            let tile_x0 = tx * w / TILE_GRID;
            let tile_x1 = ((tx + 1) * w / TILE_GRID).max(tile_x0 + 1).min(w);
            let tile_w = tile_x1 - tile_x0;
            let mut hash = 0u64;
            let mut bit = 0u32;
            for r in 0..SAMPLE_ROWS {
                let y0 = tile_y0 + r * tile_h / SAMPLE_ROWS;
                let y1 = (tile_y0 + (r + 1) * tile_h / SAMPLE_ROWS)
                    .max(y0 + 1)
                    .min(h);
                let step_y = ((y1 - y0) / MAX_CELL_SAMPLES).max(1);
                let mut row_means = [0u32; SAMPLE_COLS];
                for (c, mean) in row_means.iter_mut().enumerate() {
                    let x0 = tile_x0 + c * tile_w / SAMPLE_COLS;
                    let x1 = (tile_x0 + (c + 1) * tile_w / SAMPLE_COLS)
                        .max(x0 + 1)
                        .min(w);
                    let step_x = ((x1 - x0) / MAX_CELL_SAMPLES).max(1);
                    let mut sum = 0u32;
                    let mut count = 0u32;
                    let mut y = y0;
                    while y < y1 {
                        let mut x = x0;
                        while x < x1 {
                            let off = (y * w + x) * 4;
                            sum += (77 * u32::from(rgba[off])
                                + 150 * u32::from(rgba[off + 1])
                                + 29 * u32::from(rgba[off + 2]))
                                >> 8;
                            count += 1;
                            x += step_x;
                        }
                        y += step_y;
                    }
                    *mean = sum / count.max(1);
                }
                for c in 0..8 {
                    if row_means[c] > row_means[c + 1] {
                        hash |= 1u64 << bit;
                    }
                    bit += 1;
                }
            }
            let tile_idx = ty * TILE_GRID + tx;
            out[tile_idx * 8..tile_idx * 8 + 8].copy_from_slice(&hash.to_le_bytes());
        }
    }
    Ok(out)
}

/// Standard RFC 4648 base64 encoder (zero extra dependencies).
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn check_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("image dimensions must be non-zero".into());
    }
    if width > MAX_IMAGE_DIM || height > MAX_IMAGE_DIM {
        return Err(format!("image dimension exceeds {MAX_IMAGE_DIM} px"));
    }
    if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err(format!("image exceeds {MAX_IMAGE_PIXELS} pixels"));
    }
    Ok(())
}

fn check_rgba_buffer(rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    check_dimensions(width, height)?;
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "image byte length overflow".to_string())?;
    if rgba.len() != expected {
        return Err(format!(
            "RGBA buffer length mismatch: got {}, expected {expected}",
            rgba.len()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_base64(input: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len() / 4 * 3);
        let bytes = input.as_bytes();
        assert_eq!(bytes.len() % 4, 0);
        let val = |b: u8| -> u32 {
            match b {
                b'A'..=b'Z' => u32::from(b - b'A'),
                b'a'..=b'z' => u32::from(b - b'a' + 26),
                b'0'..=b'9' => u32::from(b - b'0' + 52),
                b'+' => 62,
                b'/' => 63,
                _ => panic!("invalid base64 byte {b}"),
            }
        };
        for chunk in bytes.chunks_exact(4) {
            let a = val(chunk[0]);
            let b = val(chunk[1]);
            let c = if chunk[2] == b'=' { 0 } else { val(chunk[2]) };
            let d = if chunk[3] == b'=' { 0 } else { val(chunk[3]) };
            let triple = (a << 18) | (b << 12) | (c << 6) | d;
            out.push(((triple >> 16) & 0xff) as u8);
            if chunk[2] != b'=' {
                out.push(((triple >> 8) & 0xff) as u8);
            }
            if chunk[3] != b'=' {
                out.push((triple & 0xff) as u8);
            }
        }
        out
    }

    #[test]
    fn masks_pad_by_4px_clamp_to_bounds_and_paint_080808() {
        let (w, h) = (32u32, 24u32);
        let mut rgba = vec![200u8; (w * h * 4) as usize];
        let rects = [
            MaskRect {
                x: 2,
                y: 1,
                width: 6,
                height: 4,
            },
            MaskRect {
                x: 28,
                y: 20,
                width: 6,
                height: 6,
            },
            // Partially negative window-relative coordinate clamps to 0.
            MaskRect {
                x: -2,
                y: 12,
                width: 5,
                height: 3,
            },
        ];
        // Completely outside bounds fails closed instead of silently skipping.
        assert!(
            apply_masks(
                &mut rgba,
                w,
                h,
                &[MaskRect {
                    x: 100,
                    y: 100,
                    width: 10,
                    height: 10,
                }],
            )
            .is_err()
        );
        let masks = apply_masks(&mut rgba, w, h, &rects).unwrap();
        assert_eq!(
            masks,
            [
                MaskRect {
                    x: 0,
                    y: 0,
                    width: 12,
                    height: 9,
                },
                MaskRect {
                    x: 24,
                    y: 16,
                    width: 8,
                    height: 8,
                },
                MaskRect {
                    x: 0,
                    y: 8,
                    width: 7,
                    height: 11,
                },
            ]
        );
        verify_opaque_masks(&rgba, w, h, &masks).unwrap();
        for y in 0..h {
            for x in 0..w {
                let px = &rgba[((y * w + x) * 4) as usize..((y * w + x) * 4 + 4) as usize];
                let xi = x as i32;
                let yi = y as i32;
                let covered = masks
                    .iter()
                    .any(|m| xi >= m.x && xi < m.x + m.width && yi >= m.y && yi < m.y + m.height);
                if covered {
                    assert_eq!(px, REDACT_RGBA, "({x},{y}) must be #080808");
                } else {
                    assert_eq!(px, [200, 200, 200, 200], "({x},{y}) must stay untouched");
                }
            }
        }
    }

    #[test]
    fn masks_over_128_merge_into_bounding_union_and_stay_painted() {
        let (w, h) = (300u32, 40u32);
        let mut rgba = vec![180u8; (w * h * 4) as usize];
        let rects: Vec<MaskRect> = (0..140)
            .map(|i| MaskRect {
                x: i * 2,
                y: 8,
                width: 1,
                height: 4,
            })
            .collect();
        let masks = apply_masks(&mut rgba, w, h, &rects).unwrap();
        assert_eq!(masks.len(), MAX_MASKS);
        verify_opaque_masks(&rgba, w, h, &masks).unwrap();
        // Verify the 140th rect (x = 278) is still painted solid #080808.
        let off = ((10 * w + 278) * 4) as usize;
        assert_eq!(&rgba[off..off + 4], &REDACT_RGBA);
    }

    #[test]
    fn verify_opaque_masks_detects_unmasked_or_invalid_pixels() {
        let (w, h) = (16u32, 16u32);
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        let mask = MaskRect {
            x: 2,
            y: 2,
            width: 4,
            height: 4,
        };
        assert!(verify_opaque_masks(&rgba, w, h, &[mask]).is_err());

        let masks = apply_masks(&mut rgba, w, h, &[mask]).unwrap();
        assert!(verify_opaque_masks(&rgba, w, h, &masks).is_ok());

        // Corrupt a single pixel inside the mask -> verifier fails closed.
        let off = ((3 * w + 3) * 4) as usize;
        rgba[off] = 9;
        assert!(verify_opaque_masks(&rgba, w, h, &masks).is_err());

        // Non-positive mask rect fails closed in both apply and verify.
        assert!(
            apply_masks(
                &mut rgba,
                w,
                h,
                &[MaskRect {
                    x: 1,
                    y: 1,
                    width: 0,
                    height: 4,
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn unpack_zpixmap_handles_24_and_32bit_lsb_msb_rgb_bgr_and_stride() {
        // 3x2 image with 32-bit LSB BGRX (standard Xorg TrueColor depth 24, bpp 32).
        let fmt_32_lsb = ZPixmapFormat {
            width: 3,
            height: 2,
            depth: 24,
            bits_per_pixel: 32,
            scanline_pad: 32,
            byte_order: ByteOrder::LsbFirst,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        // Pixel (R=0x12, G=0x34, B=0x56) -> 0x00123456 -> LE bytes [0x56, 0x34, 0x12, 0x00].
        let mut buf = Vec::new();
        for i in 0..6u8 {
            buf.extend_from_slice(&[0x50 + i, 0x30 + i, 0x10 + i, 0x00]);
        }
        let rgba = unpack_zpixmap_to_rgba(&buf, &fmt_32_lsb).unwrap();
        assert_eq!(rgba.len(), 3 * 2 * 4);
        assert_eq!(&rgba[0..4], &[0x10, 0x30, 0x50, 255]);
        assert_eq!(&rgba[20..24], &[0x15, 0x35, 0x55, 255]);

        // 2x1 image with 32-bit MSB RGBX (red in high byte).
        let fmt_32_msb = ZPixmapFormat {
            width: 2,
            height: 1,
            depth: 32,
            bits_per_pixel: 32,
            scanline_pad: 32,
            byte_order: ByteOrder::MsbFirst,
            red_mask: 0xff00_0000,
            green_mask: 0x00ff_0000,
            blue_mask: 0x0000_ff00,
        };
        let msb_buf = [0xaa, 0xbb, 0xcc, 0x00, 0x11, 0x22, 0x33, 0x7f];
        let rgba = unpack_zpixmap_to_rgba(&msb_buf, &fmt_32_msb).unwrap();
        assert_eq!(rgba, vec![0xaa, 0xbb, 0xcc, 255, 0x11, 0x22, 0x33, 255]);

        // 3x2 image with 24-bit LSB BGR + 32-bit scanline_pad (9 bytes -> padded to 12 bytes/row).
        let fmt_24_lsb = ZPixmapFormat {
            width: 3,
            height: 2,
            depth: 24,
            bits_per_pixel: 24,
            scanline_pad: 32,
            byte_order: ByteOrder::LsbFirst,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        let row0 = [1, 2, 3, 4, 5, 6, 7, 8, 9, 0xee, 0xee, 0xee];
        let row1 = [10, 20, 30, 40, 50, 60, 70, 80, 90, 0xff, 0xff, 0xff];
        let mut padded = Vec::new();
        padded.extend_from_slice(&row0);
        padded.extend_from_slice(&row1);
        let rgba = unpack_zpixmap_to_rgba(&padded, &fmt_24_lsb).unwrap();
        assert_eq!(&rgba[0..4], &[3, 2, 1, 255]);
        assert_eq!(&rgba[8..12], &[9, 8, 7, 255]);
        assert_eq!(&rgba[12..16], &[30, 20, 10, 255]);
        assert_eq!(&rgba[20..24], &[90, 80, 70, 255]);

        // 1x1 image with 24-bit MSB RGB.
        let fmt_24_msb = ZPixmapFormat {
            width: 1,
            height: 1,
            depth: 24,
            bits_per_pixel: 24,
            scanline_pad: 8,
            byte_order: ByteOrder::MsbFirst,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        let rgba = unpack_zpixmap_to_rgba(&[0xde, 0xad, 0xbe], &fmt_24_msb).unwrap();
        assert_eq!(rgba, vec![0xde, 0xad, 0xbe, 255]);

        // Dimension cap enforced.
        let too_wide = ZPixmapFormat {
            width: MAX_IMAGE_DIM + 1,
            height: 1,
            ..fmt_32_lsb
        };
        assert!(unpack_zpixmap_to_rgba(&[], &too_wide).is_err());
    }

    #[test]
    fn tiled_dhash_is_deterministic_128_bytes_and_sensitive_to_changes() {
        let (w, h) = (64u32, 64u32);
        let mut img = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                // Horizontal gradient: bright on left, dark on right -> every bit = 1!
                let v = (255 - (x * 4)) as u8;
                img[off] = v;
                img[off + 1] = v;
                img[off + 2] = v;
                img[off + 3] = 255;
            }
        }
        let h1 = tiled_dhash_4x4(&img, w, h).unwrap();
        let h2 = tiled_dhash_4x4(&img, w, h).unwrap();
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), DHASH_BYTES);
        // Strictly decreasing horizontal luma sets all 64 bits in every tile.
        assert_eq!(h1, [0xffu8; 128]);

        // Flip gradient inside the bottom-right tile only (tile index 15).
        let mut edited = img.clone();
        for y in 48..64 {
            for x in 48..64 {
                let off = ((y * w + x) * 4) as usize;
                let v = ((x - 48) * 16) as u8;
                edited[off] = v;
                edited[off + 1] = v;
                edited[off + 2] = v;
            }
        }
        let h3 = tiled_dhash_4x4(&edited, w, h).unwrap();
        // First 15 tiles unchanged; 16th tile flipped to 0.
        assert_eq!(&h3[..120], &[0xffu8; 120]);
        assert_eq!(&h3[120..128], &[0x00u8; 8]);

        // Base64 round-trip produces exact 128 bytes.
        let b64 = encode_base64(&h3);
        assert_eq!(decode_base64(&b64), h3);

        // P2-2: Non-divisible & tiny edge dimensions (1x1, 3x3, 17x19) never panic or fail.
        for &(ew, eh) in &[(1u32, 1u32), (3, 3), (17, 19)] {
            let mut small = vec![0u8; (ew * eh * 4) as usize];
            for y in 0..eh {
                for x in 0..ew {
                    let off = ((y * ew + x) * 4) as usize;
                    small[off] = ((x * 23 + y * 7) & 0xff) as u8;
                    small[off + 1] = ((x * 11 + y * 19) & 0xff) as u8;
                    small[off + 2] = 128;
                    small[off + 3] = 255;
                }
            }
            let dh = tiled_dhash_4x4(&small, ew, eh).unwrap();
            assert_eq!(dh.len(), DHASH_BYTES);
            assert_eq!(dh, tiled_dhash_4x4(&small, ew, eh).unwrap());
        }
    }

    #[test]
    fn carbon_audit_p0_and_p1_regressions() {
        let mut rgba = vec![200u8; 64 * 64 * 4];
        let oob = [MaskRect {
            x: 500,
            y: 500,
            width: 40,
            height: 20,
        }];
        assert!(apply_masks(&mut rgba, 64, 64, &oob).is_err());

        let frame = MaskRect {
            x: 100,
            y: 50,
            width: 400,
            height: 300,
        };
        let pw = [MaskRect {
            x: 120,
            y: 80,
            width: 100,
            height: 24,
        }];
        let proj = project_screen_masks(Some(frame), 200, 100, 800, 600, &pw).unwrap();
        assert_eq!(
            proj,
            vec![MaskRect {
                x: 40,
                y: 60,
                width: 200,
                height: 48
            }]
        );
        assert!(project_screen_masks(Some(frame), 700, 700, 800, 600, &pw).is_err());

        // GTK4 CSD shadow around 1x Frame: projects relative to X11 drawable origin (not scaled).
        let csd_frame = MaskRect {
            x: 200,
            y: 200,
            width: 500,
            height: 400,
        };
        let csd_pw = [MaskRect {
            x: 220,
            y: 220,
            width: 200,
            height: 28,
        }];
        let csd_proj = project_screen_masks(Some(csd_frame), 180, 184, 540, 440, &csd_pw).unwrap();
        assert_eq!(
            csd_proj,
            vec![MaskRect {
                x: 40,
                y: 36,
                width: 200,
                height: 28
            }]
        );

        // X11 SSD titlebar included in AT-SPI Frame: projects relative to X11 client origin.
        let ssd_frame = MaskRect {
            x: 100,
            y: 100,
            width: 800,
            height: 632,
        };
        let ssd_pw = [MaskRect {
            x: 120,
            y: 140,
            width: 200,
            height: 24,
        }];
        let ssd_proj = project_screen_masks(Some(ssd_frame), 100, 132, 800, 600, &ssd_pw).unwrap();
        assert_eq!(
            ssd_proj,
            vec![MaskRect {
                x: 20,
                y: 8,
                width: 200,
                height: 24
            }]
        );

        // 1.5x fractional HiDPI exact frame match.
        let frac_proj = project_screen_masks(Some(frame), 150, 75, 600, 450, &pw).unwrap();
        assert_eq!(
            frac_proj,
            vec![MaskRect {
                x: 30,
                y: 45,
                width: 150,
                height: 36
            }]
        );

        // Translation drift without resize fails closed (violates 4-edge enclosure).
        assert!(project_screen_masks(Some(frame), 130, 50, 400, 300, &pw).is_err());
        assert!(project_screen_masks(Some(frame), 100, 80, 400, 300, &pw).is_err());

        assert!(looks_secret("AKIAIOSFODNN7EXAMPLE"));
        assert!(looks_secret("sk-proj1234567890abcdefghij"));
        assert!(looks_secret("xoxs-1234567890-abcdef"));
        assert!(looks_secret("-----BEGIN PGP PRIVATE KEY BLOCK-----"));
        assert!(looks_secret("12 | API_KEY=supersecretvalue123"));
        assert!(!looks_secret("MAX_TOKENS == 4096 // note"));
        assert!(!looks_secret("API_KEY = os.environ[\"API_KEY\"]"));
        assert!(!looks_secret("Release notes for checkout"));

        let (big_w, big_h) = (2000u32, 1000u32);
        let mut big = vec![180u8; (big_w * big_h * 4) as usize];
        let m = apply_masks(
            &mut big,
            big_w,
            big_h,
            &[MaskRect {
                x: 200,
                y: 100,
                width: 300,
                height: 60,
            }],
        )
        .unwrap();
        let (scaled, sw, sh, sm) =
            downscale_and_repaint_masks(&big, big_w, big_h, &m, MAX_STORED_LONG_EDGE).unwrap();
        assert_eq!(sw, MAX_STORED_LONG_EDGE);
        assert!(sh < 1000);
        assert_eq!(sm.len(), 1);
        verify_opaque_masks(&scaled, sw, sh, &sm).unwrap();

        assert!(check_window_exclusion("tor browser", "Navigator", "Home").is_some());
        assert!(
            check_window_exclusion("ledger-live-desktop", "Ledger Live", "Portfolio").is_some()
        );
        assert!(check_window_exclusion("pinentry-gtk-2", "pinentry", "Passphrase").is_some());
        assert!(check_window_exclusion("ssh-askpass", "askpass", "Enter").is_some());
        let bad_mask = ZPixmapFormat {
            width: 1,
            height: 1,
            depth: 24,
            bits_per_pixel: 24,
            scanline_pad: 8,
            byte_order: ByteOrder::LsbFirst,
            red_mask: 0xff00_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        assert!(unpack_zpixmap_to_rgba(&[0, 0, 0], &bad_mask).is_err());
    }

    #[test]
    fn post_mask_dhash_is_invariant_to_secret_pixels_inside_password_box() {
        let (w, h) = (64u32, 64u32);
        let rect = MaskRect {
            x: 16,
            y: 16,
            width: 24,
            height: 12,
        };
        let mut frame_a = vec![120u8; (w * h * 4) as usize];
        let mut frame_b = vec![120u8; (w * h * 4) as usize];
        // Draw two completely different patterns inside the password box.
        for y in 16..28u32 {
            for x in 16..40u32 {
                let off = ((y * w + x) * 4) as usize;
                frame_a[off..off + 4].copy_from_slice(&[255, 0, 0, 255]);
                frame_b[off..off + 4].copy_from_slice(&[0, 255, 255, 255]);
            }
        }
        apply_masks(&mut frame_a, w, h, &[rect]).unwrap();
        apply_masks(&mut frame_b, w, h, &[rect]).unwrap();
        assert_eq!(
            tiled_dhash_4x4(&frame_a, w, h).unwrap(),
            tiled_dhash_4x4(&frame_b, w, h).unwrap()
        );
    }

    #[test]
    fn png_round_trip_is_stripped_and_preserves_pixels() {
        let (w, h) = (16u32, 12u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                rgba[off] = (x * 16) as u8;
                rgba[off + 1] = (y * 20) as u8;
                rgba[off + 2] = ((x + y) * 7) as u8;
                rgba[off + 3] = 255;
            }
        }
        let png_bytes = encode_rgba_png(&rgba, w, h).unwrap();
        assert!(png_bytes.len() <= MAX_PNG_BYTES);
        assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");

        // Verify no ancillary text/metadata chunks exist.
        let mut cursor = 8usize;
        while cursor + 12 <= png_bytes.len() {
            let len =
                u32::from_be_bytes(png_bytes[cursor..cursor + 4].try_into().unwrap()) as usize;
            let ctype = &png_bytes[cursor + 4..cursor + 8];
            assert!(
                matches!(ctype, b"IHDR" | b"IDAT" | b"IEND"),
                "unexpected PNG chunk: {:?}",
                String::from_utf8_lossy(ctype)
            );
            cursor += 12 + len;
        }

        // Decode back with png crate and verify exact RGBA pixel equality.
        let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut decoded = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!((info.width, info.height), (w, h));
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(&decoded[..info.buffer_size()], rgba.as_slice());

        // Byte limit enforcement rejects oversized encoded PNGs.
        assert!(encode_rgba_png_with_limit(&rgba, w, h, png_bytes.len() - 1).is_err());
        assert!(encode_rgba_png_with_limit(&rgba, w, h, png_bytes.len()).is_ok());
    }

    #[test]
    fn excluded_apps_and_private_titles_match_fat29() {
        for (bundle, app, title) in [
            ("com.1password.1password", "1Password", "Vault"),
            ("1password", "1Password", "Main"),
            ("com.bitwarden.desktop", "Bitwarden", "Bitwarden"),
            ("org.keepassxc.KeePassXC", "KeePassXC", "Passwords.kdbx"),
            ("me.proton.pass", "Proton Pass", "Vault"),
            ("in.sinew.enpass", "Enpass", "Enpass"),
            ("com.dashlane.dashlanephonefinal", "Dashlane", "Vault"),
            ("com.lastpass.LastPass", "LastPass", "Vault"),
            ("org.torproject.torbrowser", "Tor Browser", "Start"),
            (
                "org.gnome.seahorse.Application",
                "Passwords and Keys",
                "Login",
            ),
            ("seahorse", "Seahorse", "Keyring"),
            ("gnome-keyring", "GNOME Keyring", "Unlock"),
            ("com.chase.bank.mobile", "Chase", "Accounts"),
            ("firefox", "Firefox", "Unlock Login Keyring"),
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
    fn wire_serialization_keeps_default_json_byte_identical_and_emits_with_image() {
        #[derive(Serialize)]
        struct TestWire<'a> {
            v: u8,
            app: &'a str,
            bundle: &'a str,
            nodes: &'a [serde_json::Value],
            #[serde(skip_serializing_if = "Option::is_none")]
            modality_status: Option<ModalityStatus>,
            #[serde(skip_serializing_if = "Option::is_none")]
            image: Option<ImagePayload>,
        }

        let nodes = [serde_json::json!({"depth": 0, "role": "AXWindow", "title": "Fixture notes"})];
        let default_wire = TestWire {
            v: 1,
            app: "Fixture",
            bundle: "org.fatfish.Fixture",
            nodes: &nodes,
            modality_status: None,
            image: None,
        };
        let default_json = serde_json::to_string(&default_wire).unwrap();
        assert_eq!(
            default_json,
            r#"{"v":1,"app":"Fixture","bundle":"org.fatfish.Fixture","nodes":[{"depth":0,"role":"AXWindow","title":"Fixture notes"}]}"#
        );
        assert!(!default_json.contains("modality_status"));
        assert!(!default_json.contains("\"image\""));

        let with_image_wire = TestWire {
            v: 1,
            app: "Fixture",
            bundle: "org.fatfish.Fixture",
            nodes: &nodes,
            modality_status: Some(ModalityStatus {
                ax: "ok".into(),
                image: "ok".into(),
            }),
            image: Some(ImagePayload {
                mime_type: "image/png".into(),
                data_base64: encode_base64(b"png"),
                width: 640,
                height: 480,
                original_width: 640,
                original_height: 480,
                opaque_masks_in_stored_pixels: vec![MaskRect {
                    x: 10,
                    y: 20,
                    width: 100,
                    height: 30,
                }],
                redacted_rects_count: 1,
                tiled_dhash_base64: encode_base64(&[0u8; DHASH_BYTES]),
            }),
        };
        let val: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&with_image_wire).unwrap()).unwrap();
        assert_eq!(val["modality_status"]["ax"], "ok");
        assert_eq!(val["modality_status"]["image"], "ok");
        assert_eq!(val["image"]["mime_type"], "image/png");
        assert_eq!(val["image"]["width"], 640);
        assert_eq!(val["image"]["height"], 480);
        assert_eq!(val["image"]["redacted_rects_count"], 1);
        assert_eq!(val["image"]["opaque_masks_in_stored_pixels"][0]["x"], 10);
        assert_eq!(
            decode_base64(val["image"]["tiled_dhash_base64"].as_str().unwrap()).len(),
            128
        );
    }
}
