//! The focused X11 window, from `_NET_ACTIVE_WINDOW`, and the capture chord.

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, GrabMode, ImageFormat,
    ImageOrder, KeyButMask, ModMask, Screen, Visualid, Visualtype, Window,
};
use x11rb::rust_connection::RustConnection;

pub struct Focus {
    pub xid: Window,
    pub pid: u32,
    pub title: String,
    pub instance: String,
    pub class: String,
    pub gtk_id: String,
    pub kde: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowGeometry {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u32,
    pub height: u32,
}

pub struct CapturedWindowImage {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub origin_x: i32,
    pub origin_y: i32,
}

/// Snapshot an X11 window's root-relative origin and size without reading pixels.
pub fn window_geometry(xid: Window) -> Result<WindowGeometry, String> {
    if xid == 0 {
        return Err("No focused window for geometry check.".into());
    }
    let (conn, screen_idx) = display_screen()?;
    let root = conn.setup().roots[screen_idx].root;
    if conn.setup().roots.iter().any(|s| s.root == xid) {
        return Err("Refusing root window geometry check.".into());
    }
    let geom = conn
        .get_geometry(xid)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let origin = conn
        .translate_coordinates(xid, root, 0, 0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    Ok(WindowGeometry {
        origin_x: i32::from(origin.dst_x),
        origin_y: i32::from(origin.dst_y),
        width: u32::from(geom.width),
        height: u32::from(geom.height),
    })
}

pub fn is_fatfish(class: &str, instance: &str) -> bool {
    [class, instance].into_iter().any(|name| {
        let name = name.to_ascii_lowercase();
        name == "fatfish" || name == "fatfish-walker"
    })
}

pub fn focus() -> Result<Focus, String> {
    let (conn, root) = display()?;
    let window = cardinal(&conn, root, atom(&conn, b"_NET_ACTIVE_WINDOW")?).unwrap_or(0);
    if window == 0 {
        return Err(fatfish_walker::NO_FOCUSED_WINDOW.into());
    }
    let (instance, class) = wm_class(&conn, window);
    let title = text(&conn, window, b"_NET_WM_NAME");
    let title = if title.is_empty() {
        text(&conn, window, b"WM_NAME")
    } else {
        title
    };
    Ok(Focus {
        xid: window,
        pid: cardinal(&conn, window, atom(&conn, b"_NET_WM_PID")?).unwrap_or(0),
        title,
        instance,
        class,
        gtk_id: text(&conn, window, b"_GTK_APPLICATION_ID"),
        kde: text(&conn, window, b"_KDE_NET_WM_DESKTOP_FILE"),
    })
}

/// Window-scoped X11 capture only: never grabs the root window.
pub fn capture_window_image(xid: Window) -> Result<CapturedWindowImage, String> {
    if xid == 0 {
        return Err("No focused window for image capture.".into());
    }
    let (conn, screen_idx) = display_screen()?;
    let screen = &conn.setup().roots[screen_idx];
    let root = screen.root;
    if conn.setup().roots.iter().any(|s| s.root == xid) {
        return Err("Refusing root window capture.".into());
    }
    let geom = conn
        .get_geometry(xid)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let width = u32::from(geom.width);
    let height = u32::from(geom.height);
    if width == 0
        || height == 0
        || width > fatfish_walker::image::MAX_IMAGE_DIM
        || height > fatfish_walker::image::MAX_IMAGE_DIM
        || u64::from(width) * u64::from(height) > fatfish_walker::image::MAX_IMAGE_PIXELS
    {
        return Err("Window dimensions outside capture limits.".into());
    }
    let origin = conn
        .translate_coordinates(xid, root, 0, 0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let reply = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            xid,
            0,
            0,
            geom.width,
            geom.height,
            !0,
        )
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let visual_id = if reply.visual != 0 {
        reply.visual
    } else {
        conn.get_window_attributes(xid)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?
            .visual
    };
    let pixmap_fmt = conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|f| f.depth == reply.depth)
        .ok_or_else(|| format!("No X11 pixmap format for depth {}.", reply.depth))?;
    let visual = find_visual(screen, visual_id)
        .ok_or_else(|| format!("No X11 visual metadata for visual {visual_id}."))?;
    let byte_order = if u8::from(conn.setup().image_byte_order) == u8::from(ImageOrder::MSB_FIRST) {
        fatfish_walker::image::ByteOrder::MsbFirst
    } else {
        fatfish_walker::image::ByteOrder::LsbFirst
    };
    let fmt = fatfish_walker::image::ZPixmapFormat {
        width,
        height,
        depth: reply.depth,
        bits_per_pixel: pixmap_fmt.bits_per_pixel,
        scanline_pad: pixmap_fmt.scanline_pad,
        byte_order,
        red_mask: visual.red_mask,
        green_mask: visual.green_mask,
        blue_mask: visual.blue_mask,
    };
    let rgba = fatfish_walker::image::unpack_zpixmap_to_rgba(&reply.data, &fmt)?;
    Ok(CapturedWindowImage {
        rgba,
        width,
        height,
        origin_x: i32::from(origin.dst_x),
        origin_y: i32::from(origin.dst_y),
    })
}

fn find_visual(screen: &Screen, visual_id: Visualid) -> Option<&Visualtype> {
    screen
        .allowed_depths
        .iter()
        .flat_map(|depth| depth.visuals.iter())
        .find(|visual| visual.visual_id == visual_id)
}

/// Block until Control-Alt-Super-F. The grab dies when this process exits.
pub fn wait_for_chord() -> Result<(), String> {
    let (conn, root) = display()?;
    let key = keycode(&conn, 0x0066)?;
    let aux = ChangeWindowAttributesAux::new().event_mask(EventMask::KEY_PRESS);
    conn.change_window_attributes(root, &aux)
        .map_err(|e| e.to_string())?
        .check()
        .map_err(|e| e.to_string())?;
    let base = ModMask::CONTROL | ModMask::M1 | ModMask::M4;
    for extra in [
        ModMask::default(),
        ModMask::LOCK,
        ModMask::M2,
        ModMask::LOCK | ModMask::M2,
    ] {
        conn.grab_key(
            false,
            root,
            base | extra,
            key,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .map_err(|e| e.to_string())?
        .check()
        .map_err(|_| "The capture chord is already in use.".to_string())?;
    }
    conn.flush().map_err(|e| e.to_string())?;
    loop {
        match conn.wait_for_event().map_err(|e| e.to_string())? {
            Event::KeyPress(event) if event.detail == key && chord(event.state) => return Ok(()),
            Event::Error(_) => {}
            _ => {}
        }
    }
}

fn display_screen() -> Result<(RustConnection, usize), String> {
    let Ok(raw) = std::env::var("DISPLAY") else {
        return Err("No display on this machine.".into());
    };
    if raw.is_empty() {
        return Err("No display on this machine.".into());
    }
    if !fatfish_walker::local_display(&raw) {
        return Err("Refusing a display that is not a local socket.".into());
    }
    let (conn, screen) =
        RustConnection::connect(None).map_err(|_| "No display on this machine.")?;
    if conn.setup().roots.get(screen).is_none() {
        return Err("No display on this machine.".into());
    }
    Ok((conn, screen))
}

fn display() -> Result<(RustConnection, Window), String> {
    let (conn, screen) = display_screen()?;
    let root = conn.setup().roots[screen].root;
    Ok((conn, root))
}

fn chord(state: KeyButMask) -> bool {
    let bits = u16::from(state);
    let need = u16::from(ModMask::CONTROL | ModMask::M1 | ModMask::M4);
    bits & need == need
}

fn keycode(conn: &RustConnection, keysym: u32) -> Result<u8, String> {
    let setup = conn.setup();
    let min = setup.min_keycode;
    let count = setup.max_keycode.saturating_sub(min).saturating_add(1);
    let reply = conn
        .get_keyboard_mapping(min, count)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let width = usize::from(reply.keysyms_per_keycode);
    if width == 0 {
        return Err("This keyboard has no f key.".into());
    }
    for (i, keys) in reply.keysyms.chunks(width).enumerate() {
        if keys.first() == Some(&keysym) {
            let index = u8::try_from(i).map_err(|_| "This keyboard has no f key.".to_string())?;
            return min
                .checked_add(index)
                .ok_or_else(|| "This keyboard has no f key.".to_string());
        }
    }
    Err("This keyboard has no f key.".into())
}

fn atom(conn: &RustConnection, name: &[u8]) -> Result<Atom, String> {
    conn.intern_atom(false, name)
        .map_err(|e| e.to_string())?
        .reply()
        .map(|reply| reply.atom)
        .map_err(|e| e.to_string())
}

fn cardinal(conn: &RustConnection, window: Window, property: Atom) -> Option<u32> {
    let reply = conn
        .get_property(false, window, property, AtomEnum::ANY, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let bytes: [u8; 4] = reply.value.get(..4)?.try_into().ok()?;
    Some(
        if u8::from(conn.setup().image_byte_order) == u8::from(ImageOrder::MSB_FIRST) {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        },
    )
}

fn text(conn: &RustConnection, window: Window, name: &[u8]) -> String {
    let Ok(property) = atom(conn, name) else {
        return String::new();
    };
    let Ok(cookie) = conn.get_property(false, window, property, AtomEnum::ANY, 0, 1024) else {
        return String::new();
    };
    let Ok(reply) = cookie.reply() else {
        return String::new();
    };
    lossy(&reply.value)
}

fn wm_class(conn: &RustConnection, window: Window) -> (String, String) {
    let Ok(property) = atom(conn, b"WM_CLASS") else {
        return (String::new(), String::new());
    };
    let Ok(cookie) = conn.get_property(false, window, property, AtomEnum::ANY, 0, 1024) else {
        return (String::new(), String::new());
    };
    let Ok(reply) = cookie.reply() else {
        return (String::new(), String::new());
    };
    let mut parts = reply
        .value
        .split(|b| *b == 0)
        .filter(|part| !part.is_empty());
    (
        lossy(parts.next().unwrap_or(&[])),
        lossy(parts.next().unwrap_or(&[])),
    )
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim()
        .trim_matches('\u{0}')
        .to_string()
}
