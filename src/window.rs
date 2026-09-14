use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Geometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    pub mixed_scale: bool,
}

pub struct WindowProbe;

impl WindowProbe {
    pub const MAX_PIXELS: usize = 8_000_000;

    pub fn dimensions(g: Geometry) -> Option<(usize, usize)> {
        if ![g.x, g.y, g.width, g.height, g.scale]
            .into_iter()
            .all(f64::is_finite)
            || g.width <= 0.0
            || g.height <= 0.0
            || g.scale <= 0.0
            || g.mixed_scale
        {
            return None;
        }
        let w = g.width * g.scale;
        let h = g.height * g.scale;
        // A fractional conversion is unresolved geometry, never implicit resampling.
        if !w.is_finite() || !h.is_finite() || w.fract() != 0.0 || h.fract() != 0.0 {
            return None;
        }
        let (w, h) = (w as usize, h as usize);
        (w > 0 && h > 0 && w.checked_mul(h)? <= Self::MAX_PIXELS).then_some((w, h))
    }

    // The native fixture is a solid sRGB field; any foreign pixel fails the oracle.
    // This measures isolation for this fixture, not arbitrary image provenance.
    pub fn pixels_match(rgba: &[u8], width: usize, height: usize, source: u32) -> bool {
        let Some(pixels) = width.checked_mul(height) else {
            return false;
        };
        if pixels == 0 || pixels > Self::MAX_PIXELS || rgba.len() != pixels * 4 {
            return false;
        }
        let expected = match source {
            1 => [0, 255, 0, 255],
            2 => [0, 0, 255, 255],
            _ => return false,
        };
        rgba.chunks_exact(4).all(|p| p == expected)
    }
}
