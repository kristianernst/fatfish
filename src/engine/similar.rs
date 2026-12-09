//! Visual similarity search, threshold calibration, and synthetic 1568x1045 UI fixtures.
//!
//! Thresholds are empirically calibrated against deterministic `1568x1045` RGBA desktop UI
//! frames covering a code editor, checkout form, terminal, and browser dashboard.

use serde::Serialize;

use crate::appshot::TiledDhash;
use crate::journal::VisualDistance;

use super::Hit;

/// Normalized Hamming distance ceiling for visual near-duplicates (`<= 20 / 1024` bits).
///
/// Empirically calibrated against `1568x1045` synthetic desktop UI frames (code editor,
/// checkout form, terminal, browser dashboard) — see calibration table below:
///
/// | Class         | Fixture pair                                   | Bits | Distance | Changed tiles (`>2`) |
/// |---------------|------------------------------------------------|------|----------|----------------------|
/// | NearDuplicate | editor: caret blink                            |    0 |   0.0000 | 0/16                 |
/// | NearDuplicate | editor: clock minute tick (14:22 -> 14:23)     |    0 |   0.0000 | 0/16                 |
/// | NearDuplicate | editor: tiny tab hover highlight               |    1 |   0.0010 | 0/16                 |
/// | NearDuplicate | editor: 1-line text edit                       |    5 |   0.0049 | 1/16                 |
/// | NearDuplicate | editor: caret + clock + 1-line edit combo      |    5 |   0.0049 | 1/16                 |
/// | NearDuplicate | checkout: input caret blink                    |    0 |   0.0000 | 0/16                 |
/// | NearDuplicate | checkout: clock minute tick                    |    0 |   0.0000 | 0/16                 |
/// | NearDuplicate | checkout: CTA hover highlight                  |    0 |   0.0000 | 0/16                 |
/// | NearDuplicate | checkout: 1-line city field edit               |    2 |   0.0020 | 0/16                 |
/// | NearDuplicate | terminal: cursor blink                         |    1 |   0.0010 | 0/16                 |
/// | NearDuplicate | terminal: clock minute tick                    |    0 |   0.0000 | 0/16                 |
/// | NearDuplicate | terminal: 1-line prompt edit                   |    3 |   0.0029 | 1/16                 |
/// | NearDuplicate | dashboard: nav hover highlight                 |    1 |   0.0010 | 0/16                 |
/// | NearDuplicate | dashboard: clock minute tick                   |    0 |   0.0000 | 0/16                 |
/// | Similar       | checkout: cart badge + updated summary card    |   28 |   0.0273 | 2/16                 |
/// | Similar       | editor: diagnostic badges + toast              |   30 |   0.0293 | 5/16                 |
/// | Similar       | dashboard: alert badges + notification popover |   38 |   0.0371 | 5/16                 |
/// | Similar       | editor: right inspector panel toggled          |   60 |   0.0586 | 4/16                 |
/// | Similar       | editor: bottom terminal drawer toggled         |   66 |   0.0645 | 3/16                 |
/// | Similar       | checkout: promo drawer toggled                 |  114 |   0.1113 | 8/16                 |
/// | Similar       | terminal: split pane toggled                   |  128 |   0.1250 | 5/16                 |
/// | Similar       | checkout: small scroll (48px)                  |  140 |   0.1367 | 12/16                |
/// | Similar       | dashboard: small scroll (54px)                 |  142 |   0.1387 | 10/16                |
/// | Similar       | terminal: 1-line scroll                        |  178 |   0.1738 | 9/16                 |
/// | Similar       | dashboard: right outline toggled               |  183 |   0.1787 | 10/16                |
/// | Similar       | editor: 1-line scroll                          |  194 |   0.1895 | 13/16                |
/// | Distinct      | checkout: light -> dark theme flip             |  277 |   0.2705 | 14/16                |
/// | Distinct      | different app: editor vs terminal              |  293 |   0.2861 | 12/16                |
/// | Distinct      | different app: terminal vs dashboard           |  318 |   0.3105 | 15/16                |
/// | Distinct      | different app: terminal vs checkout            |  321 |   0.3135 | 15/16                |
/// | Distinct      | different page: checkout vs dashboard          |  347 |   0.3389 | 16/16                |
/// | Distinct      | different app: editor vs checkout              |  362 |   0.3535 | 15/16                |
/// | Distinct      | terminal: dark -> light theme flip             |  370 |   0.3613 | 10/16                |
/// | Distinct      | different page: checkout vs settings grid      |  389 |   0.3799 | 16/16                |
/// | Distinct      | different page: dashboard vs settings grid     |  400 |   0.3906 | 16/16                |
/// | Distinct      | different app: editor vs dashboard             |  421 |   0.4111 | 16/16                |
/// | Distinct      | dashboard: light -> dark theme flip            |  458 |   0.4473 | 16/16                |
/// | Distinct      | editor: dark -> light theme flip               |  509 |   0.4971 | 14/16                |
///
/// Calibration summary (38 pairs):
/// - `NEAR_DUPLICATE_DISTANCE = 0.02`: precision `1.000`, recall `1.000` (margin `0.0049 .. 0.0273`).
///   Note: the provisional `0.06` value falsely merged panel toggles (`0.0586`) and badge/toast
///   updates (`0.0273..0.0371`); `0.02` separates them cleanly while keeping >3x headroom for
///   caret/clock/hover/single-line edit perturbations.
/// - `DEFAULT_SIMILAR_DISTANCE = 0.22`: precision `1.000`, recall `1.000` (margin `0.1895 .. 0.2705`).
/// - `TILE_CHANGED_BIT_THRESHOLD = 2`: suppresses 1-2 bit sub-sampling jitter while matching the
///   exact changed tile footprint (0-1/16 edits, 4-8/16 panels, 9-13/16 scrolls, 10-16/16 distinct).
pub const NEAR_DUPLICATE_DISTANCE: f64 = 0.02;

/// Default normalized Hamming distance ceiling for `fatfish similar` (`<= 225 / 1024` bits).
/// Centered in the `[0.1895, 0.2705]` margin between same-screen scrolls/panel toggles and
/// theme flips / distinct apps / distinct page layouts.
pub const DEFAULT_SIMILAR_DISTANCE: f64 = 0.22;

/// Per-tile Hamming bit noise floor (`bits > 2` out of 64 counts as a changed tile).
/// Filters 1-2 bit sub-sampling jitter from carets/clock ticks while reporting the exact
/// changed tile footprint for edits (`1-2/16`), panels (`4-8/16`), and scrolls (`9-14/16`).
pub const TILE_CHANGED_BIT_THRESHOLD: u32 = 2;

/// Default maximum results returned by `fatfish similar`.
pub const DEFAULT_SIMILAR_LIMIT: usize = 10;
/// Hard ceiling for `fatfish similar --limit`.
pub const MAX_SIMILAR_LIMIT: usize = 50;
/// Lookback window (24 hours) when checking `near_duplicate_of` during `capture --image`.
pub const CAPTURE_NEAR_DUP_WINDOW_SECS: u64 = 24 * 3600;

/// Options for [`super::Reads::similar`]. Out-of-range values return `usage`.
#[derive(Clone, Debug)]
pub struct SimilarQuery {
    /// 1 to 50 (default 10).
    pub limit: usize,
    /// Normalized Hamming distance ceiling in `[0.0, 1.0]` (default `DEFAULT_SIMILAR_DISTANCE`).
    pub max_distance: f64,
    /// Optional `2h`, `1d`, or RFC 3339 timestamp.
    pub since: Option<String>,
    /// 40 to 2000 (default 240).
    pub snippet_bytes: usize,
}

impl Default for SimilarQuery {
    fn default() -> Self {
        Self {
            limit: DEFAULT_SIMILAR_LIMIT,
            max_distance: DEFAULT_SIMILAR_DISTANCE,
            since: None,
            snippet_bytes: 240,
        }
    }
}

/// One visually similar item returned by `fatfish similar` and warm RPC `"similar"`.
#[derive(Serialize)]
pub struct SimilarHit {
    #[serde(flatten)]
    pub hit: Hit,
    pub distance: f64,
    pub changed_tiles: u8,
}

/// Computes visual distance using the calibrated [`TILE_CHANGED_BIT_THRESHOLD`].
#[inline]
pub fn distance_between(a: &TiledDhash, b: &TiledDhash) -> VisualDistance {
    VisualDistance::between(a, b, TILE_CHANGED_BIT_THRESHOLD)
}

/// Returns `true` when two tiled hashes represent visual near-duplicates.
#[inline]
pub fn is_near_duplicate(a: &TiledDhash, b: &TiledDhash) -> bool {
    a.normalized_distance(b) <= NEAR_DUPLICATE_DISTANCE
}

/// Deterministic `1568x1045` synthetic desktop UI renderer for calibration and integration tests.
#[doc(hidden)]
pub mod synthetic {
    use crate::appshot::TiledDhash;

    pub const FRAME_WIDTH: u32 = 1568;
    pub const FRAME_HEIGHT: u32 = 1045;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum PairClass {
        NearDuplicate,
        Similar,
        Distinct,
    }

    #[derive(Clone, Copy, Debug)]
    pub struct Palette {
        pub bg: [u8; 4],
        pub surface: [u8; 4],
        pub surface_alt: [u8; 4],
        pub border: [u8; 4],
        pub text: [u8; 4],
        pub muted: [u8; 4],
        pub accent: [u8; 4],
        pub accent2: [u8; 4],
        pub warn: [u8; 4],
        pub ok: [u8; 4],
    }

    pub const DARK: Palette = Palette {
        bg: [22, 24, 30, 255],
        surface: [31, 34, 43, 255],
        surface_alt: [40, 44, 56, 255],
        border: [62, 68, 84, 255],
        text: [220, 226, 238, 255],
        muted: [130, 140, 160, 255],
        accent: [98, 168, 250, 255],
        accent2: [184, 134, 248, 255],
        warn: [242, 186, 84, 255],
        ok: [110, 214, 146, 255],
    };

    pub const LIGHT: Palette = Palette {
        bg: [246, 247, 250, 255],
        surface: [255, 255, 255, 255],
        surface_alt: [232, 236, 243, 255],
        border: [194, 202, 216, 255],
        text: [28, 33, 44, 255],
        muted: [108, 118, 134, 255],
        accent: [34, 102, 224, 255],
        accent2: [128, 64, 210, 255],
        warn: [198, 122, 18, 255],
        ok: [28, 142, 78, 255],
    };

    pub struct Canvas {
        pub w: u32,
        pub h: u32,
        pub pixels: Vec<u8>,
    }

    impl Canvas {
        pub fn new(w: u32, h: u32, fill: [u8; 4]) -> Self {
            let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
            for px in pixels.chunks_exact_mut(4) {
                px.copy_from_slice(&fill);
            }
            Self { w, h, pixels }
        }

        pub fn rect(&mut self, x: u32, y: u32, rw: u32, rh: u32, color: [u8; 4]) {
            let x1 = x.saturating_add(rw).min(self.w);
            let y1 = y.saturating_add(rh).min(self.h);
            for py in y.min(self.h)..y1 {
                let row = (py as usize) * (self.w as usize) * 4;
                for px in x.min(self.w)..x1 {
                    let off = row + (px as usize) * 4;
                    self.pixels[off..off + 4].copy_from_slice(&color);
                }
            }
        }

        pub fn hgrad_rect(
            &mut self,
            x: u32,
            y: u32,
            rw: u32,
            rh: u32,
            left: [u8; 4],
            right: [u8; 4],
        ) {
            let x0 = x.min(self.w);
            let x1 = x.saturating_add(rw).min(self.w);
            let y0 = y.min(self.h);
            let y1 = y.saturating_add(rh).min(self.h);
            let span = (x1.saturating_sub(x0)).max(1) as i32;
            for py in y0..y1 {
                let row = (py as usize) * (self.w as usize) * 4;
                for px in x0..x1 {
                    let t = (px - x0) as i32;
                    let off = row + (px as usize) * 4;
                    for c in 0..3 {
                        let a = i32::from(left[c]);
                        let b = i32::from(right[c]);
                        self.pixels[off + c] = (a + (b - a) * t / span) as u8;
                    }
                    self.pixels[off + 3] = 255;
                }
            }
        }

        pub fn border_rect(
            &mut self,
            x: u32,
            y: u32,
            rw: u32,
            rh: u32,
            fill: [u8; 4],
            border: [u8; 4],
        ) {
            self.rect(x, y, rw, rh, border);
            if rw > 2 && rh > 2 {
                self.rect(x + 1, y + 1, rw - 2, rh - 2, fill);
            }
        }

        /// Draws a deterministic synthetic text token run (word blocks with varied glyph shapes).
        pub fn text_line(
            &mut self,
            x: u32,
            y: u32,
            max_w: u32,
            seed: u64,
            pal: Palette,
            words: usize,
        ) {
            let mut s = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x517c_c1b7_2722_0a95;
            let mut next = || {
                s ^= s >> 12;
                s ^= s << 25;
                s ^= s >> 27;
                s.wrapping_mul(0x2545_f491_4f6c_dd1d)
            };
            let mut cx = x;
            let end_x = x.saturating_add(max_w).min(self.w);
            for w_idx in 0..words {
                let chars = 3 + ((next() % 9) as u32);
                let color = match (w_idx, next() % 7) {
                    (0, 0..=2) => pal.accent2,
                    (_, 0) => pal.accent,
                    (_, 1) => pal.ok,
                    (_, 2) => pal.muted,
                    _ => pal.text,
                };
                for _ in 0..chars {
                    if cx + 9 >= end_x {
                        return;
                    }
                    let glyph = next();
                    let top = if glyph & 1 == 0 { 0 } else { 3 };
                    let height = 11 - top + ((glyph >> 2) & 3) as u32;
                    self.rect(cx, y + top, 6, height.min(13), color);
                    if (glyph >> 4) & 1 == 1 {
                        self.rect(cx + 2, y + 5, 3, 2, pal.bg);
                    }
                    cx += 9;
                }
                cx += 10;
            }
        }

        /// Draws a tiny 5x7 bitmap digit (`0`..=`9`) at `(x, y)` scaled by `scale`.
        pub fn digit(&mut self, x: u32, y: u32, d: u8, scale: u32, color: [u8; 4]) {
            const FONT: [[u8; 7]; 10] = [
                [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e], // 0
                [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e], // 1
                [0x0e, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1f], // 2
                [0x0e, 0x11, 0x01, 0x06, 0x01, 0x11, 0x0e], // 3
                [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02], // 4
                [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e], // 5
                [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e], // 6
                [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // 7
                [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e], // 8
                [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c], // 9
            ];
            let rows = FONT[(d % 10) as usize];
            for (ry, &bits) in rows.iter().enumerate() {
                for rx in 0..5u32 {
                    if (bits >> (4 - rx)) & 1 == 1 {
                        self.rect(x + rx * scale, y + (ry as u32) * scale, scale, scale, color);
                    }
                }
            }
        }

        pub fn dhash(&self) -> TiledDhash {
            TiledDhash::from_rgba(&self.pixels, self.w, self.h).expect("valid synthetic canvas")
        }
    }

    fn draw_menu_bar(c: &mut Canvas, pal: Palette, minute: u8) {
        c.hgrad_rect(0, 0, c.w, 28, pal.surface, pal.surface_alt);
        c.rect(0, 27, c.w, 1, pal.border);
        for i in 0..5u32 {
            c.rect(18 + i * 72, 9, 44 + (i % 2) * 14, 10, pal.text);
        }
        // Clock in top-right menu bar (`14:22` -> `14:23`)
        let cx = c.w - 118;
        c.digit(cx, 7, 1, 2, pal.text);
        c.digit(cx + 15, 7, 4, 2, pal.text);
        c.rect(cx + 30, 10, 3, 3, pal.text);
        c.rect(cx + 30, 17, 3, 3, pal.text);
        c.digit(cx + 38, 7, minute / 10, 2, pal.text);
        c.digit(cx + 53, 7, minute % 10, 2, pal.text);
    }

    #[derive(Clone, Copy)]
    pub struct EditorOpts {
        pub pal: Palette,
        pub minute: u8,
        pub caret_on: bool,
        pub hover_tab: bool,
        pub edit_line: Option<usize>,
        pub scroll_lines: usize,
        pub right_panel_open: bool,
        pub bottom_drawer_open: bool,
        pub warn_badges: bool,
    }

    impl Default for EditorOpts {
        fn default() -> Self {
            Self {
                pal: DARK,
                minute: 22,
                caret_on: false,
                hover_tab: false,
                edit_line: None,
                scroll_lines: 0,
                right_panel_open: false,
                bottom_drawer_open: false,
                warn_badges: false,
            }
        }
    }

    pub fn render_editor(opts: EditorOpts) -> Canvas {
        let pal = opts.pal;
        let mut c = Canvas::new(FRAME_WIDTH, FRAME_HEIGHT, pal.bg);
        draw_menu_bar(&mut c, pal, opts.minute);

        // Title / tab strip
        c.rect(0, 28, FRAME_WIDTH, 38, pal.surface);
        c.rect(0, 65, FRAME_WIDTH, 1, pal.border);
        c.rect(16, 41, 12, 12, [235, 96, 86, 255]);
        c.rect(36, 41, 12, 12, [242, 186, 72, 255]);
        c.rect(56, 41, 12, 12, [92, 198, 104, 255]);

        let sidebar_w = 270u32;
        let right_w = if opts.right_panel_open { 310 } else { 0 };
        let bottom_h = if opts.bottom_drawer_open { 230 } else { 0 };

        for t in 0..4u32 {
            let tx = sidebar_w + 12 + t * 170;
            let fill = if t == 0 {
                pal.bg
            } else if t == 1 && opts.hover_tab {
                pal.border
            } else {
                pal.surface
            };
            c.border_rect(tx, 33, 160, 32, fill, pal.border);
            c.rect(
                tx + 14,
                44,
                92 - t * 8,
                9,
                if t == 0 { pal.text } else { pal.muted },
            );
        }

        // Left file explorer sidebar
        c.rect(0, 66, sidebar_w, FRAME_HEIGHT - 96, pal.surface);
        c.rect(sidebar_w - 1, 66, 1, FRAME_HEIGHT - 96, pal.border);
        for row in 0..24u32 {
            let ry = 82 + row * 34;
            if row == 4 {
                c.rect(8, ry - 4, sidebar_w - 18, 26, pal.surface_alt);
            }
            let indent = if row.is_multiple_of(5) { 16 } else { 36 };
            c.rect(
                indent,
                ry + 2,
                12,
                12,
                if row.is_multiple_of(5) {
                    pal.accent
                } else {
                    pal.muted
                },
            );
            c.rect(indent + 20, ry + 3, 78 + ((row * 37) % 105), 10, pal.text);
            // Diagnostic badge counts on sidebar files when warnings appear
            if opts.warn_badges && row % 3 == 1 && row < 18 {
                c.rect(sidebar_w - 44, ry - 1, 28, 18, pal.warn);
                c.digit(sidebar_w - 35, ry + 1, ((row % 7) + 2) as u8, 2, pal.bg);
            }
        }

        // Code area
        let code_x = sidebar_w + 68;
        let code_w = FRAME_WIDTH - code_x - right_w - 20;
        let code_bottom = FRAME_HEIGHT - 30 - bottom_h;
        c.rect(sidebar_w, 66, 60, code_bottom - 66, pal.surface);
        c.rect(sidebar_w + 59, 66, 1, code_bottom - 66, pal.border);
        let visible_rows = ((code_bottom - 78) / 28) as usize;
        for row in 0..visible_rows {
            let line_no = row + 1 + opts.scroll_lines;
            let ry = 78 + (row as u32) * 28;
            c.digit(
                sidebar_w + 14,
                ry + 2,
                ((line_no / 10) % 10) as u8,
                2,
                pal.muted,
            );
            c.digit(sidebar_w + 28, ry + 2, (line_no % 10) as u8, 2, pal.muted);
            let indent = (((line_no * 7) % 4) as u32) * 24;
            let seed = if opts.edit_line == Some(line_no) {
                (line_no as u64) * 1000 + 777
            } else {
                (line_no as u64) * 131 + 17
            };
            let words = if opts.edit_line == Some(line_no) {
                7
            } else {
                4 + (line_no % 8)
            };
            c.text_line(
                code_x + indent,
                ry,
                code_w.saturating_sub(indent),
                seed,
                pal,
                words,
            );
            if opts.caret_on && row == 10 {
                // Active cursor caret + subtle active-line indicator in gutter
                c.rect(code_x + indent + 240, ry - 2, 4, 22, pal.accent);
            }
        }

        // Optional right inspector panel
        if opts.right_panel_open {
            let rx = FRAME_WIDTH - right_w;
            c.rect(rx, 66, right_w, code_bottom - 66, pal.surface);
            c.rect(rx, 66, 1, code_bottom - 66, pal.border);
            for card in 0..5u32 {
                let cy = 86 + card * 155;
                if cy + 126 > code_bottom {
                    break;
                }
                c.border_rect(rx + 16, cy, right_w - 32, 126, pal.surface_alt, pal.border);
                c.rect(rx + 30, cy + 16, 140, 12, pal.accent);
                c.text_line(rx + 30, cy + 44, right_w - 60, (card + 50) as u64, pal, 4);
                c.text_line(rx + 30, cy + 72, right_w - 60, (card + 90) as u64, pal, 3);
            }
        }

        // Optional bottom terminal/problems drawer
        if opts.bottom_drawer_open {
            let by = code_bottom;
            c.rect(
                sidebar_w,
                by,
                FRAME_WIDTH - sidebar_w,
                bottom_h,
                pal.surface,
            );
            c.rect(sidebar_w, by, FRAME_WIDTH - sidebar_w, 2, pal.border);
            for i in 0..6u32 {
                c.text_line(
                    sidebar_w + 24,
                    by + 20 + i * 32,
                    FRAME_WIDTH - sidebar_w - 60,
                    7100 + u64::from(i),
                    pal,
                    8,
                );
            }
        }

        // Optional floating diagnostic toast + badge summary (badge count jump)
        if opts.warn_badges {
            c.border_rect(FRAME_WIDTH - 410, 74, 390, 120, pal.surface_alt, pal.warn);
            c.rect(FRAME_WIDTH - 392, 92, 42, 26, pal.warn);
            c.digit(FRAME_WIDTH - 378, 98, 9, 2, pal.bg);
            c.text_line(FRAME_WIDTH - 336, 98, 290, 8801, pal, 4);
            c.text_line(FRAME_WIDTH - 392, 138, 350, 8802, pal, 5);
        }

        // Bottom status bar
        let sy = FRAME_HEIGHT - 30;
        c.rect(0, sy, FRAME_WIDTH, 30, pal.surface_alt);
        c.rect(0, sy, FRAME_WIDTH, 1, pal.border);
        c.rect(14, sy + 7, 96, 16, pal.accent);
        if opts.warn_badges {
            c.rect(126, sy + 5, 160, 20, pal.warn);
            c.digit(138, sy + 8, 9, 2, pal.bg);
            c.rect(162, sy + 10, 108, 10, pal.bg);
        }
        c.rect(FRAME_WIDTH - 180, sy + 9, 150, 11, pal.muted);
        c
    }

    #[derive(Clone, Copy)]
    pub struct CheckoutOpts {
        pub pal: Palette,
        pub minute: u8,
        pub caret_on: bool,
        pub hover_cta: bool,
        pub edit_city: bool,
        pub scroll_px: u32,
        pub drawer_open: bool,
        pub cart_alert_badges: bool,
    }

    impl Default for CheckoutOpts {
        fn default() -> Self {
            Self {
                pal: LIGHT,
                minute: 22,
                caret_on: false,
                hover_cta: false,
                edit_city: false,
                scroll_px: 0,
                drawer_open: false,
                cart_alert_badges: false,
            }
        }
    }

    pub fn render_checkout(opts: CheckoutOpts) -> Canvas {
        let pal = opts.pal;
        let mut c = Canvas::new(FRAME_WIDTH, FRAME_HEIGHT, pal.bg);
        draw_menu_bar(&mut c, pal, opts.minute);

        // Browser chrome & URL bar
        c.rect(0, 28, FRAME_WIDTH, 66, pal.surface);
        c.rect(0, 93, FRAME_WIDTH, 1, pal.border);
        c.border_rect(190, 44, 920, 34, pal.surface_alt, pal.border);
        c.text_line(210, 54, 480, 701, pal, 4);
        c.rect(FRAME_WIDTH - 200, 46, 48, 30, pal.accent);
        c.digit(
            FRAME_WIDTH - 184,
            54,
            if opts.cart_alert_badges { 7 } else { 2 },
            2,
            pal.surface,
        );

        let y_shift = opts.scroll_px;
        let fx = 110u32;
        let fy = 140u32.saturating_sub(y_shift);
        c.border_rect(fx, fy, 760, 820, pal.surface, pal.border);
        c.rect(fx + 36, fy + 32, 280, 22, pal.text);
        for field in 0..6u32 {
            let iy = fy + 86 + field * 114;
            c.rect(fx + 36, iy, 160 + (field % 3) * 40, 12, pal.muted);
            c.border_rect(fx + 36, iy + 22, 688, 48, pal.bg, pal.border);
            let seed = if field == 2 && opts.edit_city {
                9999
            } else {
                300 + u64::from(field) * 19
            };
            c.text_line(fx + 54, iy + 39, 520, seed, pal, 3 + (field as usize % 3));
            if field == 2 && opts.caret_on {
                c.rect(fx + 290, iy + 32, 4, 26, pal.accent);
            }
        }

        // Right column: order summary card
        let rx = 920u32;
        let ry = 140u32.saturating_sub(y_shift);
        c.border_rect(rx, ry, 520, 620, pal.surface, pal.border);
        c.rect(rx + 30, ry + 30, 220, 20, pal.text);
        for item in 0..3u32 {
            let iy = ry + 84 + item * 110;
            c.hgrad_rect(rx + 30, iy, 74, 74, pal.accent, pal.accent2);
            c.text_line(rx + 124, iy + 14, 240, 500 + u64::from(item), pal, 3);
            c.rect(rx + 390, iy + 22, 90, 16, pal.text);
        }
        let cta_color = if opts.hover_cta {
            pal.accent2
        } else {
            pal.accent
        };
        c.rect(rx + 30, ry + 480, 460, 58, cta_color);
        c.rect(rx + 185, ry + 502, 150, 14, pal.surface);

        // Updated cart badge popover / promo applied banner
        if opts.cart_alert_badges {
            c.border_rect(rx, ry + 640, 520, 175, pal.surface_alt, pal.warn);
            c.rect(rx + 24, ry + 662, 64, 34, pal.warn);
            c.digit(rx + 48, ry + 670, 7, 2, pal.surface);
            c.text_line(rx + 108, ry + 672, 380, 9101, pal, 5);
            c.text_line(rx + 24, ry + 720, 460, 9102, pal, 6);
            c.rect(rx + 24, ry + 762, 240, 28, pal.ok);
        }

        if opts.drawer_open {
            c.border_rect(
                1140,
                94,
                428,
                FRAME_HEIGHT - 94,
                pal.surface_alt,
                pal.border,
            );
            for i in 0..7u32 {
                c.border_rect(1170, 130 + i * 115, 368, 92, pal.surface, pal.border);
                c.text_line(1190, 154 + i * 115, 300, 810 + u64::from(i), pal, 4);
                c.rect(1190, 186 + i * 115, 160, 16, pal.accent);
            }
        }
        c
    }

    #[derive(Clone, Copy)]
    pub struct TerminalOpts {
        pub pal: Palette,
        pub minute: u8,
        pub caret_on: bool,
        pub edit_prompt: bool,
        pub scroll_lines: usize,
        pub split_open: bool,
    }

    impl Default for TerminalOpts {
        fn default() -> Self {
            Self {
                pal: DARK,
                minute: 22,
                caret_on: false,
                edit_prompt: false,
                scroll_lines: 0,
                split_open: false,
            }
        }
    }

    pub fn render_terminal(opts: TerminalOpts) -> Canvas {
        let pal = opts.pal;
        let mut c = Canvas::new(FRAME_WIDTH, FRAME_HEIGHT, pal.bg);
        draw_menu_bar(&mut c, pal, opts.minute);
        c.rect(0, 28, FRAME_WIDTH, 32, pal.surface);
        c.rect(0, 59, FRAME_WIDTH, 1, pal.border);
        c.rect(640, 39, 280, 11, pal.muted);

        let pane_w = if opts.split_open {
            FRAME_WIDTH / 2 - 20
        } else {
            FRAME_WIDTH - 48
        };
        for row in 0..34usize {
            let line_no = row + opts.scroll_lines;
            let ry = 76 + (row as u32) * 27;
            if line_no.is_multiple_of(6) {
                c.rect(24, ry + 2, 16, 12, pal.ok);
                c.text_line(
                    50,
                    ry,
                    pane_w.saturating_sub(30),
                    (line_no as u64) * 31 + 5,
                    pal,
                    5,
                );
            } else {
                c.text_line(
                    24,
                    ry,
                    pane_w,
                    (line_no as u64) * 53 + 9,
                    pal,
                    6 + (line_no % 5),
                );
            }
        }
        let py = 76 + 34 * 27;
        c.rect(24, py + 2, 16, 12, pal.accent);
        let prompt_seed = if opts.edit_prompt { 44444 } else { 11111 };
        c.text_line(50, py, pane_w.saturating_sub(40), prompt_seed, pal, 4);
        if opts.caret_on {
            c.rect(360, py, 10, 16, pal.text);
        }

        if opts.split_open {
            let sx = FRAME_WIDTH / 2;
            c.rect(sx, 60, 2, FRAME_HEIGHT - 60, pal.border);
            c.rect(
                sx + 2,
                60,
                FRAME_WIDTH - sx - 2,
                FRAME_HEIGHT - 60,
                pal.surface,
            );
            for row in 0..30usize {
                let ry = 76 + (row as u32) * 30;
                c.text_line(
                    sx + 24,
                    ry,
                    FRAME_WIDTH - sx - 48,
                    (row as u64) * 97 + 1234,
                    pal,
                    5,
                );
            }
        }
        c
    }

    #[derive(Clone, Copy)]
    pub struct BrowserDashboardOpts {
        pub pal: Palette,
        pub minute: u8,
        pub hover_nav: bool,
        pub scroll_px: u32,
        pub outline_open: bool,
        pub alert_popover: bool,
    }

    impl Default for BrowserDashboardOpts {
        fn default() -> Self {
            Self {
                pal: LIGHT,
                minute: 22,
                hover_nav: false,
                scroll_px: 0,
                outline_open: true,
                alert_popover: false,
            }
        }
    }

    pub fn render_browser_dashboard(opts: BrowserDashboardOpts) -> Canvas {
        let pal = opts.pal;
        let mut c = Canvas::new(FRAME_WIDTH, FRAME_HEIGHT, pal.bg);
        draw_menu_bar(&mut c, pal, opts.minute);

        c.rect(0, 28, FRAME_WIDTH, 76, pal.surface);
        c.rect(0, 103, FRAME_WIDTH, 1, pal.border);
        c.border_rect(220, 46, 860, 36, pal.surface_alt, pal.border);
        c.text_line(240, 57, 460, 1701, pal, 4);
        let bx = FRAME_WIDTH - 240;
        c.rect(
            bx,
            48,
            if opts.alert_popover { 72 } else { 42 },
            32,
            if opts.alert_popover {
                pal.warn
            } else {
                pal.accent
            },
        );
        c.digit(
            bx + 14,
            56,
            if opts.alert_popover { 9 } else { 1 },
            2,
            pal.surface,
        );

        // Left docs sidebar
        c.rect(0, 104, 280, FRAME_HEIGHT - 104, pal.surface);
        c.rect(279, 104, 1, FRAME_HEIGHT - 104, pal.border);
        for i in 0..16u32 {
            let ny = 128 + i * 52;
            if i == 3 && opts.hover_nav {
                c.rect(12, ny - 6, 254, 34, pal.border);
            }
            c.rect(
                26,
                ny,
                140 + (i % 4) * 24,
                13,
                if i == 1 { pal.accent } else { pal.text },
            );
            if opts.alert_popover && i % 4 == 2 {
                c.rect(228, ny - 3, 32, 20, pal.warn);
                c.digit(239, ny, (i % 9) as u8, 2, pal.surface);
            }
        }

        let main_w = if opts.outline_open { 960 } else { 1230 };
        let y0 = 132u32.saturating_sub(opts.scroll_px);
        let card_w = (main_w - 48) / 3;
        for k in 0..3u32 {
            let kx = 308 + k * (card_w + 24);
            c.border_rect(kx, y0, card_w, 164, pal.surface, pal.border);
            c.rect(kx + 22, y0 + 22, 120, 13, pal.muted);
            c.rect(kx + 22, y0 + 56, 170, 34, pal.accent);
            c.text_line(kx + 22, y0 + 116, card_w - 44, 2100 + u64::from(k), pal, 3);
        }
        let cy = y0 + 194;
        c.border_rect(308, cy, main_w, 340, pal.surface, pal.border);
        for bar in 0..14u32 {
            let bh = 60 + ((bar * 73 + 29) % 210);
            let bx = 340 + bar * ((main_w - 64) / 14);
            c.hgrad_rect(bx, cy + 310 - bh, 38, bh, pal.accent, pal.accent2);
        }
        let ty = cy + 368;
        c.border_rect(308, ty, main_w, 340, pal.surface, pal.border);
        for row in 0..8u32 {
            let ry = ty + 24 + row * 38;
            c.rect(324, ry + 26, main_w - 32, 1, pal.border);
            c.text_line(332, ry, main_w - 56, 3300 + u64::from(row), pal, 6);
        }

        if opts.outline_open {
            c.rect(1296, 104, 272, FRAME_HEIGHT - 104, pal.surface);
            c.rect(1296, 104, 1, FRAME_HEIGHT - 104, pal.border);
            c.rect(1318, 132, 140, 14, pal.muted);
            for i in 0..11u32 {
                c.rect(1318, 172 + i * 44, 160 + (i % 3) * 28, 11, pal.text);
            }
        }

        // Notification badge dropdown popover
        if opts.alert_popover {
            c.border_rect(FRAME_WIDTH - 460, 96, 420, 310, pal.surface, pal.warn);
            for n in 0..4u32 {
                let py = 114 + n * 68;
                c.border_rect(FRAME_WIDTH - 442, py, 384, 54, pal.surface_alt, pal.border);
                c.rect(FRAME_WIDTH - 430, py + 12, 26, 26, pal.warn);
                c.text_line(FRAME_WIDTH - 392, py + 18, 320, 9500 + u64::from(n), pal, 4);
            }
        }
        c
    }

    /// A second distinct page layout inside the same light browser chrome (settings grid).
    pub fn render_browser_settings(pal: Palette) -> Canvas {
        let mut c = Canvas::new(FRAME_WIDTH, FRAME_HEIGHT, pal.bg);
        draw_menu_bar(&mut c, pal, 22);
        c.rect(0, 28, FRAME_WIDTH, 66, pal.surface);
        c.rect(0, 93, FRAME_WIDTH, 1, pal.border);
        c.border_rect(190, 44, 920, 34, pal.surface_alt, pal.border);
        c.text_line(210, 54, 480, 6101, pal, 4);

        // 3x3 card grid layout (distinct page layout from two-column checkout & chart dashboard)
        for row in 0..3u32 {
            for col in 0..3u32 {
                let x = 90 + col * 475;
                let y = 140 + row * 285;
                c.border_rect(x, y, 440, 250, pal.surface, pal.border);
                c.hgrad_rect(x + 1, y + 1, 438, 56, pal.surface_alt, pal.accent);
                c.rect(x + 24, y + 80, 210, 14, pal.text);
                c.text_line(
                    x + 24,
                    y + 114,
                    390,
                    u64::from(row * 10 + col + 400),
                    pal,
                    5,
                );
                c.text_line(
                    x + 24,
                    y + 148,
                    390,
                    u64::from(row * 10 + col + 500),
                    pal,
                    4,
                );
                // Toggle switch
                c.rect(
                    x + 340,
                    y + 196,
                    68,
                    30,
                    if (row + col).is_multiple_of(2) {
                        pal.ok
                    } else {
                        pal.border
                    },
                );
            }
        }
        c
    }

    pub struct CalibrationPair {
        pub label: &'static str,
        pub class: PairClass,
        pub a: TiledDhash,
        pub b: TiledDhash,
    }

    /// Deterministic paired `1568x1045` UI screenshot corpus covering near-duplicates,
    /// visually similar edits/scrolls/panels, and distinct frames.
    pub fn calibration_pairs() -> Vec<CalibrationPair> {
        let ed_base = render_editor(EditorOpts::default()).dhash();
        let ck_base = render_checkout(CheckoutOpts::default()).dhash();
        let tm_base = render_terminal(TerminalOpts::default()).dhash();
        let db_base = render_browser_dashboard(BrowserDashboardOpts::default()).dhash();
        let st_base = render_browser_settings(LIGHT).dhash();

        vec![
            // --- Near-duplicates (positive for both near-dup and similar) ---
            CalibrationPair {
                label: "editor: caret blink",
                class: PairClass::NearDuplicate,
                a: ed_base,
                b: render_editor(EditorOpts {
                    caret_on: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "editor: clock minute tick (14:22 -> 14:23)",
                class: PairClass::NearDuplicate,
                a: ed_base,
                b: render_editor(EditorOpts {
                    minute: 23,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "editor: tiny tab hover highlight",
                class: PairClass::NearDuplicate,
                a: ed_base,
                b: render_editor(EditorOpts {
                    hover_tab: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "editor: 1-line text edit",
                class: PairClass::NearDuplicate,
                a: ed_base,
                b: render_editor(EditorOpts {
                    edit_line: Some(12),
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "editor: caret + clock + 1-line edit combo",
                class: PairClass::NearDuplicate,
                a: ed_base,
                b: render_editor(EditorOpts {
                    caret_on: true,
                    minute: 23,
                    edit_line: Some(12),
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "checkout: input caret blink",
                class: PairClass::NearDuplicate,
                a: ck_base,
                b: render_checkout(CheckoutOpts {
                    caret_on: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "checkout: clock minute tick",
                class: PairClass::NearDuplicate,
                a: ck_base,
                b: render_checkout(CheckoutOpts {
                    minute: 23,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "checkout: CTA hover highlight",
                class: PairClass::NearDuplicate,
                a: ck_base,
                b: render_checkout(CheckoutOpts {
                    hover_cta: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "checkout: 1-line city field edit",
                class: PairClass::NearDuplicate,
                a: ck_base,
                b: render_checkout(CheckoutOpts {
                    edit_city: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "terminal: cursor blink",
                class: PairClass::NearDuplicate,
                a: tm_base,
                b: render_terminal(TerminalOpts {
                    caret_on: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "terminal: clock minute tick",
                class: PairClass::NearDuplicate,
                a: tm_base,
                b: render_terminal(TerminalOpts {
                    minute: 23,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "terminal: 1-line prompt edit",
                class: PairClass::NearDuplicate,
                a: tm_base,
                b: render_terminal(TerminalOpts {
                    edit_prompt: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "dashboard: nav hover highlight",
                class: PairClass::NearDuplicate,
                a: db_base,
                b: render_browser_dashboard(BrowserDashboardOpts {
                    hover_nav: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "dashboard: clock minute tick",
                class: PairClass::NearDuplicate,
                a: db_base,
                b: render_browser_dashboard(BrowserDashboardOpts {
                    minute: 23,
                    ..Default::default()
                })
                .dhash(),
            },
            // --- Similar (positive for similar, negative for near-dup) ---
            CalibrationPair {
                label: "editor: 1-line scroll",
                class: PairClass::Similar,
                a: ed_base,
                b: render_editor(EditorOpts {
                    scroll_lines: 1,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "editor: right inspector panel toggled",
                class: PairClass::Similar,
                a: ed_base,
                b: render_editor(EditorOpts {
                    right_panel_open: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "editor: bottom terminal drawer toggled",
                class: PairClass::Similar,
                a: ed_base,
                b: render_editor(EditorOpts {
                    bottom_drawer_open: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "editor: diagnostic badges + toast",
                class: PairClass::Similar,
                a: ed_base,
                b: render_editor(EditorOpts {
                    warn_badges: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "checkout: small scroll (48px)",
                class: PairClass::Similar,
                a: ck_base,
                b: render_checkout(CheckoutOpts {
                    scroll_px: 48,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "checkout: promo drawer toggled",
                class: PairClass::Similar,
                a: ck_base,
                b: render_checkout(CheckoutOpts {
                    drawer_open: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "checkout: cart badge + updated summary card",
                class: PairClass::Similar,
                a: ck_base,
                b: render_checkout(CheckoutOpts {
                    cart_alert_badges: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "terminal: 1-line scroll",
                class: PairClass::Similar,
                a: tm_base,
                b: render_terminal(TerminalOpts {
                    scroll_lines: 1,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "terminal: split pane toggled",
                class: PairClass::Similar,
                a: tm_base,
                b: render_terminal(TerminalOpts {
                    split_open: true,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "dashboard: small scroll (54px)",
                class: PairClass::Similar,
                a: db_base,
                b: render_browser_dashboard(BrowserDashboardOpts {
                    scroll_px: 54,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "dashboard: right outline toggled",
                class: PairClass::Similar,
                a: db_base,
                b: render_browser_dashboard(BrowserDashboardOpts {
                    outline_open: false,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "dashboard: alert badges + notification popover",
                class: PairClass::Similar,
                a: db_base,
                b: render_browser_dashboard(BrowserDashboardOpts {
                    alert_popover: true,
                    ..Default::default()
                })
                .dhash(),
            },
            // --- Distinct (negative for both near-dup and similar) ---
            CalibrationPair {
                label: "editor: dark -> light theme flip",
                class: PairClass::Distinct,
                a: ed_base,
                b: render_editor(EditorOpts {
                    pal: LIGHT,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "checkout: light -> dark theme flip",
                class: PairClass::Distinct,
                a: ck_base,
                b: render_checkout(CheckoutOpts {
                    pal: DARK,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "terminal: dark -> light theme flip",
                class: PairClass::Distinct,
                a: tm_base,
                b: render_terminal(TerminalOpts {
                    pal: LIGHT,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "dashboard: light -> dark theme flip",
                class: PairClass::Distinct,
                a: db_base,
                b: render_browser_dashboard(BrowserDashboardOpts {
                    pal: DARK,
                    ..Default::default()
                })
                .dhash(),
            },
            CalibrationPair {
                label: "different app: editor vs checkout",
                class: PairClass::Distinct,
                a: ed_base,
                b: ck_base,
            },
            CalibrationPair {
                label: "different app: editor vs terminal",
                class: PairClass::Distinct,
                a: ed_base,
                b: tm_base,
            },
            CalibrationPair {
                label: "different app: editor vs dashboard",
                class: PairClass::Distinct,
                a: ed_base,
                b: db_base,
            },
            CalibrationPair {
                label: "different page: checkout vs dashboard",
                class: PairClass::Distinct,
                a: ck_base,
                b: db_base,
            },
            CalibrationPair {
                label: "different page: checkout vs settings grid",
                class: PairClass::Distinct,
                a: ck_base,
                b: st_base,
            },
            CalibrationPair {
                label: "different page: dashboard vs settings grid",
                class: PairClass::Distinct,
                a: db_base,
                b: st_base,
            },
            CalibrationPair {
                label: "different app: terminal vs checkout",
                class: PairClass::Distinct,
                a: tm_base,
                b: ck_base,
            },
            CalibrationPair {
                label: "different app: terminal vs dashboard",
                class: PairClass::Distinct,
                a: tm_base,
                b: db_base,
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::synthetic::*;
    use super::*;

    fn pr(tp: usize, fp: usize, fn_: usize) -> (f64, f64) {
        let precision = if tp + fp == 0 {
            1.0
        } else {
            tp as f64 / (tp + fp) as f64
        };
        let recall = if tp + fn_ == 0 {
            1.0
        } else {
            tp as f64 / (tp + fn_) as f64
        };
        (precision, recall)
    }

    #[test]
    fn calibrated_thresholds_achieve_95_percent_precision_and_recall() {
        let pairs = calibration_pairs();
        let (mut nd_tp, mut nd_fp, mut nd_fn) = (0usize, 0usize, 0usize);
        let (mut sim_tp, mut sim_fp, mut sim_fn) = (0usize, 0usize, 0usize);

        for p in &pairs {
            let vd = distance_between(&p.a, &p.b);
            let max_t = *VisualDistance::per_tile_bits(&p.a, &p.b)
                .iter()
                .max()
                .unwrap();
            println!(
                "{:<14?} | {:<46} | bits={:4} | dist={:.4} | tiles={:2}/16 | max_tile={:2}",
                p.class, p.label, vd.total_bits, vd.distance, vd.changed_tiles, max_t
            );

            let want_nd = p.class == PairClass::NearDuplicate;
            let got_nd = vd.distance <= NEAR_DUPLICATE_DISTANCE;
            match (want_nd, got_nd) {
                (true, true) => nd_tp += 1,
                (false, true) => nd_fp += 1,
                (true, false) => nd_fn += 1,
                (false, false) => {}
            }

            let want_sim = p.class != PairClass::Distinct;
            let got_sim = vd.distance <= DEFAULT_SIMILAR_DISTANCE;
            match (want_sim, got_sim) {
                (true, true) => sim_tp += 1,
                (false, true) => sim_fp += 1,
                (true, false) => sim_fn += 1,
                (false, false) => {}
            }
        }

        let (nd_prec, nd_rec) = pr(nd_tp, nd_fp, nd_fn);
        let (sim_prec, sim_rec) = pr(sim_tp, sim_fp, sim_fn);
        println!(
            "near_dup  (<= {:.2}): TP={nd_tp} FP={nd_fp} FN={nd_fn} precision={nd_prec:.3} recall={nd_rec:.3}",
            NEAR_DUPLICATE_DISTANCE
        );
        println!(
            "similar   (<= {:.2}): TP={sim_tp} FP={sim_fp} FN={sim_fn} precision={sim_prec:.3} recall={sim_rec:.3}",
            DEFAULT_SIMILAR_DISTANCE
        );
        assert!(
            nd_prec >= 0.95 && nd_rec >= 0.95,
            "near-duplicate threshold failed: precision={nd_prec:.3} recall={nd_rec:.3}"
        );
        assert!(
            sim_prec >= 0.95 && sim_rec >= 0.95,
            "similar threshold failed: precision={sim_prec:.3} recall={sim_rec:.3}"
        );
    }
}
