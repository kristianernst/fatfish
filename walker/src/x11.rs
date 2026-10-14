//! The focused X11 window, from `_NET_ACTIVE_WINDOW`, and the capture chord.

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, GrabMode, ImageOrder,
    KeyButMask, ModMask, Window,
};
use x11rb::rust_connection::RustConnection;

pub struct Focus {
    pub pid: u32,
    pub title: String,
    pub instance: String,
    pub class: String,
    pub gtk_id: String,
    pub kde: String,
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
        return Err("No focused window.".into());
    }
    let (instance, class) = wm_class(&conn, window);
    let title = text(&conn, window, b"_NET_WM_NAME");
    let title = if title.is_empty() {
        text(&conn, window, b"WM_NAME")
    } else {
        title
    };
    Ok(Focus {
        pid: cardinal(&conn, window, atom(&conn, b"_NET_WM_PID")?).unwrap_or(0),
        title,
        instance,
        class,
        gtk_id: text(&conn, window, b"_GTK_APPLICATION_ID"),
        kde: text(&conn, window, b"_KDE_NET_WM_DESKTOP_FILE"),
    })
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

fn display() -> Result<(RustConnection, Window), String> {
    // XWayland's _NET_ACTIVE_WINDOW knows only X11 windows, so it can name
    // a window that is not in front.
    let wayland = std::env::var("WAYLAND_DISPLAY").is_ok_and(|v| !v.is_empty())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland");
    if wayland {
        return Err("Window capture on Wayland is not supported yet.".into());
    }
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
    let root = conn
        .setup()
        .roots
        .get(screen)
        .map(|screen| screen.root)
        .ok_or("No display on this machine.")?;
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
