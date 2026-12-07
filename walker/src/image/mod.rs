//! Platform-independent Linux appshot image pipeline: ZPixmap RGBA8 unpacking,
//! fail-closed `#080808` password masking, stripped PNG encoding, bit-identical
//! 4x4 tiled dHash, excluded-app/private-window detection, and wire payload types.

mod encode;
mod policy;
mod redact;
mod zpixmap;

use serde::{Deserialize, Serialize};

pub use encode::{DHASH_BYTES, MAX_PNG_BYTES, encode_rgba_png, tiled_dhash_4x4};
pub use policy::{
    ExcludeReason, check_window_exclusion, is_browser, is_excluded_bundle, looks_secret,
};
pub use redact::{
    MAX_MASKS, REDACT_PADDING_PX, REDACT_RGBA, apply_masks, downscale_and_repaint_masks,
    project_screen_masks, verify_opaque_masks,
};
pub use zpixmap::{ByteOrder, ZPixmapFormat, unpack_zpixmap_to_rgba};

/// Maximum longest edge for stored/transmitted appshot PNGs.
pub const MAX_STORED_LONG_EDGE: u32 = 1568;
/// Maximum allowed image dimension on either axis.
pub const MAX_IMAGE_DIM: u32 = 4096;
/// Maximum allowed total pixels (`4096 * 4096`).
pub const MAX_IMAGE_PIXELS: u64 = 4096 * 4096;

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
/// Matches the `CaptureImageJson` wire contract so `fatfish-walker --with-image`
/// pipes straight into `fatfish capture --image`.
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

#[cfg(test)]
mod tests {
    use super::*;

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
