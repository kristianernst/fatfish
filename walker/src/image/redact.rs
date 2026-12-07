//! Fail-closed password mask projection, painting, downscaling, and verification.

use super::{MaskRect, check_rgba_buffer};

/// Padding expanded around every password/secure rect before painting `#080808`.
pub const REDACT_PADDING_PX: i32 = 4;
/// Solid opaque `#080808` fill painted onto raw RGBA pixels.
pub const REDACT_RGBA: [u8; 4] = [8, 8, 8, 255];
/// Cap on stored opaque masks; overflow merges into a bounding union.
pub const MAX_MASKS: usize = 128;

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

    paint_masks(rgba, width, height, &masks);
    verify_opaque_masks(rgba, width, height, &masks)?;
    Ok(masks)
}

/// Downscales an RGBA8 frame to `max(w, h) <= max_long_edge` (integer box averaging),
/// scales every mask rect via conservative `floor`/`ceil` projection, re-paints solid
/// `#080808` over the scaled masks, and verifies every mask pixel.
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
    paint_masks(&mut out, sw, sh, &scaled_masks);
    verify_opaque_masks(&out, sw, sh, &scaled_masks)?;
    Ok((out, sw, sh, scaled_masks))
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

fn paint_masks(rgba: &mut [u8], width: u32, height: u32, masks: &[MaskRect]) {
    let w = width as usize;
    let h = height as usize;
    let stride = w * 4;
    for mask in masks {
        let x0 = mask.x.max(0) as usize;
        let y0 = mask.y.max(0) as usize;
        let x1 = x0.saturating_add(mask.width.max(0) as usize).min(w);
        let y1 = y0.saturating_add(mask.height.max(0) as usize).min(h);
        for y in y0..y1 {
            let row = y * stride;
            for x in x0..x1 {
                let off = row + x * 4;
                rgba[off..off + 4].copy_from_slice(&REDACT_RGBA);
            }
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::MAX_STORED_LONG_EDGE;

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
    fn mask_redaction_and_dimension_edge_cases() {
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
    }
}
