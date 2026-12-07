//! `fatfish-walker`: the window in front, on X11 or Wayland, as the Mac probe's JSON.
//! The core `fatfish` binary does not link this crate.

#[cfg(target_os = "linux")]
mod rules;
#[cfg(target_os = "linux")]
mod walk;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
use std::io::{self, Write};
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::thread;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use fatfish_walker::image::{ImagePayload, MaskRect, ModalityStatus};
#[cfg(target_os = "linux")]
use serde::Serialize;

#[cfg(target_os = "linux")]
use walk::{active, tree};
#[cfg(target_os = "linux")]
use x11::{focus, is_fatfish, wait_for_chord};

#[cfg(target_os = "linux")]
#[derive(Serialize)]
struct Wire<'a> {
    v: u8,
    app: String,
    bundle: String,
    nodes: &'a [walk::Node],
    #[serde(skip_serializing_if = "Option::is_none")]
    modality_status: Option<ModalityStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<ImagePayload>,
}

fn main() {
    std::process::exit(run());
}

#[cfg(not(target_os = "linux"))]
fn run() -> i32 {
    eprintln!("Window capture needs Linux.");
    1
}

#[cfg(target_os = "linux")]
fn run() -> i32 {
    linux().unwrap_or_else(|line| {
        if !line.is_empty() {
            eprintln!("{line}");
        }
        fatfish_walker::exit_for(&line)
    })
}

#[cfg(target_os = "linux")]
fn linux() -> Result<i32, String> {
    let mut grab = false;
    let mut with_image = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--grab" => grab = true,
            "--with-image" => with_image = true,
            "-h" | "--help" => {
                println!(
                    "Usage: fatfish-walker [--grab] [--with-image]\n\n\
                     Print the focused window as JSON. fatfish capture-window runs this."
                );
                return Ok(0);
            }
            other => {
                return Err(format!(
                    "Unknown option: {other}. See fatfish capture-window --help"
                ));
            }
        }
    }
    let is_wayland = rules::wayland();
    if grab && is_wayland {
        return Err(
            "The capture chord needs X11. On Wayland, bind fatfish capture-window \
                    to a shortcut in your desktop's settings."
                .into(),
        );
    }
    if grab {
        wait_for_chord()?;
    }
    let addr = rules::session_bus_address()?;
    let (focused, pre_geom, walked) = if is_wayland {
        let (focused, walked) = zbus::block_on(active(&addr, with_image))?;
        if is_fatfish(&focused.class, &focused.instance) {
            return Err("The focused window is fatfish.".into());
        }
        (focused, None, walked)
    } else {
        let focused = focus()?;
        if is_fatfish(&focused.class, &focused.instance) {
            return Err("The focused window is fatfish.".into());
        }
        let pre_geom = if with_image {
            x11::window_geometry(focused.xid).ok()
        } else {
            None
        };
        let walked = zbus::block_on(tree(&addr, &focused, with_image))?;
        (focused, pre_geom, walked)
    };
    stall();
    let exists = |id: &str| rules::desktop_file(id).is_some();
    let sandbox = rules::read_sandbox(focused.pid);
    let bundle = rules::bundle_id(
        sandbox.as_deref(),
        &focused.gtk_id,
        &focused.kde,
        &focused.class,
        exists,
    );
    let named = rules::desktop_file(&bundle).and_then(|path| rules::desktop_name(&path));
    let app = rules::app_name(
        named.as_deref(),
        &walked.app,
        &focused.instance,
        &focused.class,
    );
    let (modality_status, image) = if with_image {
        let ax = if walked.title_only {
            "title_only"
        } else {
            "ok"
        }
        .to_string();
        let node_title = walked
            .nodes
            .first()
            .map(|node| node.title.as_str())
            .unwrap_or("");
        let excluded = rules::is_excluded_window(&bundle, &app, node_title)
            || rules::is_excluded_window(&bundle, &app, &focused.title)
            || rules::is_excluded_window(&focused.class, &focused.instance, &focused.title)
            || rules::is_excluded_window(&focused.instance, &focused.class, &focused.title);
        let raw_secret = fatfish_walker::image::looks_secret(&focused.title)
            || fatfish_walker::image::looks_secret(&app)
            || walked.nodes.iter().any(|n| {
                fatfish_walker::image::looks_secret(&n.title)
                    || fatfish_walker::image::looks_secret(&n.description)
                    || fatfish_walker::image::looks_secret(&n.value)
                    || fatfish_walker::image::looks_secret(&n.url)
            });
        if excluded {
            (
                Some(ModalityStatus {
                    ax,
                    image: "excluded".into(),
                }),
                None,
            )
        } else if raw_secret {
            (
                Some(ModalityStatus {
                    ax,
                    image: "secret_detected".into(),
                }),
                None,
            )
        } else if walked.title_only {
            // Fail closed: windows with no AT-SPI tree or containing a terminal role
            // cannot be audited for password fields or scrollback secrets.
            (
                Some(ModalityStatus {
                    ax,
                    image: "unavailable".into(),
                }),
                None,
            )
        } else if walked.password_mask_failed {
            (
                Some(ModalityStatus {
                    ax,
                    image: "redacted_failed".into(),
                }),
                None,
            )
        } else if is_wayland {
            let status = zbus::block_on(wayland::probe_image_capture(&addr));
            (
                Some(ModalityStatus {
                    ax,
                    image: status.modality_image().into(),
                }),
                None,
            )
        } else {
            capture_x11_image(
                focused.xid,
                pre_geom,
                walked.frame_rect,
                &walked.password_rects,
                ax,
            )
        }
    } else {
        (None, None)
    };
    let wire = Wire {
        v: 1,
        app,
        bundle,
        nodes: &walked.nodes,
        modality_status,
        image,
    };
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &wire).map_err(|e| e.to_string())?;
    out.write_all(b"\n").map_err(|e| e.to_string())?;
    Ok(0)
}

#[cfg(target_os = "linux")]
fn capture_x11_image(
    xid: u32,
    pre_geom: Option<x11::WindowGeometry>,
    frame_rect: Option<MaskRect>,
    password_rects: &[MaskRect],
    ax: String,
) -> (Option<ModalityStatus>, Option<ImagePayload>) {
    let Ok(mut shot) = x11::capture_window_image(xid) else {
        return (
            Some(ModalityStatus {
                ax,
                image: "unavailable".into(),
            }),
            None,
        );
    };
    let post_geom = x11::WindowGeometry {
        origin_x: shot.origin_x,
        origin_y: shot.origin_y,
        width: shot.width,
        height: shot.height,
    };
    if pre_geom != Some(post_geom) {
        return (
            Some(ModalityStatus {
                ax,
                image: "redacted_failed".into(),
            }),
            None,
        );
    }
    let Ok(rel_rects) = fatfish_walker::image::project_screen_masks(
        frame_rect,
        shot.origin_x,
        shot.origin_y,
        shot.width,
        shot.height,
        password_rects,
    ) else {
        return (
            Some(ModalityStatus {
                ax,
                image: "redacted_failed".into(),
            }),
            None,
        );
    };
    let Ok(applied) =
        fatfish_walker::image::apply_masks(&mut shot.rgba, shot.width, shot.height, &rel_rects)
    else {
        return (
            Some(ModalityStatus {
                ax,
                image: "redacted_failed".into(),
            }),
            None,
        );
    };
    let orig_w = shot.width;
    let orig_h = shot.height;
    let Ok((stored_rgba, stored_w, stored_h, stored_masks)) =
        fatfish_walker::image::downscale_and_repaint_masks(
            &shot.rgba,
            orig_w,
            orig_h,
            &applied,
            fatfish_walker::image::MAX_STORED_LONG_EDGE,
        )
    else {
        return (
            Some(ModalityStatus {
                ax,
                image: "redacted_failed".into(),
            }),
            None,
        );
    };
    let Ok(dhash) = fatfish_walker::image::tiled_dhash_4x4(&stored_rgba, stored_w, stored_h) else {
        return (
            Some(ModalityStatus {
                ax,
                image: "unavailable".into(),
            }),
            None,
        );
    };
    let Ok(png) = fatfish_walker::image::encode_rgba_png(&stored_rgba, stored_w, stored_h) else {
        return (
            Some(ModalityStatus {
                ax,
                image: "unavailable".into(),
            }),
            None,
        );
    };
    let redacted_rects_count = stored_masks.len();
    (
        Some(ModalityStatus {
            ax,
            image: "ok".into(),
        }),
        Some(ImagePayload {
            mime_type: "image/png".into(),
            data_base64: fatfish_walker::image::encode_base64(&png),
            width: stored_w,
            height: stored_h,
            original_width: orig_w,
            original_height: orig_h,
            opaque_masks_in_stored_pixels: stored_masks,
            redacted_rects_count,
            tiled_dhash_base64: fatfish_walker::image::encode_base64(&dhash),
        }),
    )
}

/// Debug-only test hook. `FATFISH_WALKER_STALL` names a file written after
/// the walk; the process waits until `path.done` exists so the synthetic
/// proof can pause the window source before fatfish ingests. A release
/// build ignores it.
#[cfg(all(target_os = "linux", debug_assertions))]
fn stall() {
    let Ok(path) = std::env::var("FATFISH_WALKER_STALL") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    let _ = std::fs::write(&path, b"walked");
    let done = format!("{path}.done");
    for _ in 0..200 {
        if Path::new(&done).exists() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(all(target_os = "linux", not(debug_assertions)))]
fn stall() {}
