//! Role mapping, app identity, and the unix-only bus check. No I/O except
//! desktop-file and sandbox lookup.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use atspi::{Role, State, StateSet};

pub const BUS_REFUSED: &str = "Refusing a bus address that is not a local unix socket.";

pub const A11Y: &str = "\
Accessibility is off on this machine.
Turn it on, then run fatfish capture-window again.
  gsettings set org.gnome.desktop.interface toolkit-accessibility true";

/// Every address in a D-Bus address list must be a `unix:` transport.
pub fn unix_only(addr: &str) -> bool {
    let addr = addr.trim();
    !addr.is_empty() && addr.split(';').all(|one| one.trim().starts_with("unix:"))
}

/// A Wayland session. XWayland's `_NET_ACTIVE_WINDOW` knows only X11
/// windows, so there the X11 focus can name a window that is not in front.
pub fn wayland() -> bool {
    std::env::var("WAYLAND_DISPLAY").is_ok_and(|v| !v.is_empty())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland")
}

pub fn session_bus_address() -> Result<String, String> {
    let raw = match std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        Ok(addr) => addr,
        Err(_) => {
            let run =
                std::env::var_os("XDG_RUNTIME_DIR").ok_or("No session bus on this machine.")?;
            fs::read_to_string(PathBuf::from(run).join("bus"))
                .map_err(|_| "No session bus on this machine.".to_string())?
        }
    };
    let addr = raw.trim().to_string();
    if !unix_only(&addr) {
        return Err(BUS_REFUSED.into());
    }
    Ok(addr)
}

pub struct Mapped {
    pub role: &'static str,
    pub subrole: &'static str,
    pub read_text: bool,
    pub value_from_name: bool,
    pub secret: bool,
    /// A terminal's text, including its children, is never read.
    pub terminal: bool,
}

pub fn map_node(
    role: Role,
    attrs: &HashMap<String, String>,
    state: StateSet,
    in_nav: bool,
) -> Mapped {
    let secret = role == Role::PasswordText || secret_attr(attrs);
    let terminal = role == Role::Terminal;
    let subrole = if secret {
        "AXSecureTextField"
    } else if opens_nav(role, attrs) {
        "AXLandmarkNavigation"
    } else {
        ""
    };
    let ax = match role {
        Role::Frame | Role::Window | Role::Dialog => "AXWindow",
        Role::DocumentWeb | Role::DocumentFrame => "AXWebArea",
        Role::Terminal => "AXGroup",
        Role::Text => {
            if state.contains(State::SingleLine) && !state.contains(State::MultiLine) {
                "AXTextField"
            } else {
                "AXTextArea"
            }
        }
        Role::Entry => {
            if state.contains(State::MultiLine) {
                "AXTextArea"
            } else {
                "AXTextField"
            }
        }
        Role::Label | Role::Static | Role::Paragraph => "AXStaticText",
        Role::Heading => "AXHeading",
        Role::Link => "AXLink",
        Role::Image => "AXImage",
        Role::ToolBar => "AXToolbar",
        Role::MenuBar => "AXMenuBar",
        Role::Menu | Role::PopupMenu => "AXMenu",
        Role::PageTabList => "AXTabGroup",
        Role::ScrollBar => "AXScrollBar",
        Role::Button | Role::ToggleButton => "AXButton",
        Role::CheckBox => "AXCheckBox",
        Role::RadioButton => "AXRadioButton",
        Role::ComboBox => "AXPopUpButton",
        Role::Slider => "AXSlider",
        Role::SpinButton => "AXIncrementor",
        Role::Tree | Role::TreeTable => "AXOutline",
        Role::List | Role::ListBox if in_nav || nav_attr(attrs) => "AXOutline",
        Role::List | Role::ListBox => "AXList",
        Role::PasswordText => "AXTextField",
        Role::Landmark => "AXGroup",
        _ => "AXGroup",
    };
    Mapped {
        role: ax,
        subrole,
        // Any non-secret object with the Text interface. Password and terminal nodes never.
        read_text: !secret && !terminal,
        value_from_name: !secret
            && !terminal
            && matches!(role, Role::Label | Role::Static | Role::Paragraph),
        secret,
        terminal,
    }
}

pub fn opens_nav(role: Role, attrs: &HashMap<String, String>) -> bool {
    role == Role::Landmark && nav_attr(attrs)
}

fn nav_attr(attrs: &HashMap<String, String>) -> bool {
    attrs
        .get("xml-roles")
        .is_some_and(|roles| roles.split_whitespace().any(|role| role == "navigation"))
}

fn secret_attr(attrs: &HashMap<String, String>) -> bool {
    attrs.iter().any(|(key, value)| {
        let key = key.to_ascii_lowercase();
        let value = value.to_ascii_lowercase();
        key == "password"
            || key == "protected"
            || key.contains("password")
            || value.contains("password")
            || value.contains("one-time-code")
            || ((key == "input-purpose" || key == "autocomplete")
                && value.split([' ', '-', '_']).any(|w| w == "pin"))
    })
}

/// `Hyperlink.GetURI` wins. Otherwise a description that is an http(s) URL.
pub fn http_url(description: &str) -> Option<String> {
    let description = description.trim();
    let url = description.starts_with("https://") || description.starts_with("http://");
    if url && !description.contains(char::is_whitespace) {
        Some(description.to_string())
    } else {
        None
    }
}

/// A hypertext value marks each embedded child with U+FFFC. When the
/// children include text leaves (Chromium), they carry all of the text and
/// the value is dropped. Otherwise (Firefox) only the marks are dropped.
pub fn embedded(value: &str, text_children: bool) -> String {
    if !value.contains('\u{FFFC}') {
        return value.to_string();
    }
    if text_children {
        return String::new();
    }
    value.replace('\u{FFFC}', "").trim().to_string()
}

/// The last `max` Unicode scalar values of `text`.
pub fn last_chars(text: &str, max: usize) -> &str {
    if max == 0 {
        return "";
    }
    match text.char_indices().rev().nth(max - 1) {
        Some((start, _)) => &text[start..],
        None => text,
    }
}

pub fn sandbox_id(flatpak_info: Option<&str>, cgroup: &str) -> Option<String> {
    flatpak_name(flatpak_info.unwrap_or(""))
        .or_else(|| flatpak_cgroup(cgroup))
        .or_else(|| snap_cgroup(cgroup))
        .map(str::to_string)
}

fn flatpak_name(info: &str) -> Option<&str> {
    let mut app = false;
    for line in info.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('[') {
            app = rest.trim_end_matches(']') == "Application";
            continue;
        }
        if app && let Some(name) = line.strip_prefix("name=") {
            let name = name.trim();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn flatpak_cgroup(cgroup: &str) -> Option<&str> {
    let rest = cgroup.split("app-flatpak-").nth(1)?;
    let body = rest.split(".scope").next()?;
    let (id, pid) = body.rsplit_once('-')?;
    (!id.is_empty() && pid.chars().all(|c| c.is_ascii_digit())).then_some(id)
}

fn snap_cgroup(cgroup: &str) -> Option<&str> {
    let rest = cgroup.split("snap.").nth(1)?;
    let name = rest.split('.').next()?;
    (!name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    .then_some(name)
}

pub fn bundle_id(
    sandbox: Option<&str>,
    gtk_id: &str,
    kde: &str,
    class: &str,
    desktop_exists: impl Fn(&str) -> bool,
) -> String {
    if let Some(id) = sandbox.filter(|id| !id.is_empty()) {
        return id.to_string();
    }
    let gtk = desktop_key(gtk_id);
    if !gtk.is_empty() && desktop_exists(gtk) {
        return gtk.to_string();
    }
    if let Some(id) = kde_id(kde, &desktop_exists) {
        return id;
    }
    class.to_ascii_lowercase()
}

pub fn desktop_key(value: &str) -> &str {
    let base = value.trim().rsplit(['/', '\\']).next().unwrap_or("");
    base.strip_suffix(".desktop").unwrap_or(base)
}

fn kde_id(value: &str, desktop_exists: &impl Fn(&str) -> bool) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value.contains('/') && Path::new(value).is_file() {
        return Path::new(value)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|id| !id.is_empty());
    }
    let id = desktop_key(value);
    (!id.is_empty() && desktop_exists(id)).then(|| id.to_string())
}

pub fn desktop_file(id: &str) -> Option<PathBuf> {
    let name = format!("{}.desktop", desktop_key(id));
    data_dirs()
        .into_iter()
        .map(|dir| dir.join("applications").join(&name))
        .find(|path| path.is_file())
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(home));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share"));
    }
    let extra =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for dir in extra.split(':').filter(|dir| !dir.is_empty()) {
        dirs.push(PathBuf::from(dir));
    }
    dirs
}

pub fn desktop_name(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("Name[") {
            continue;
        }
        if let Some(name) = line.strip_prefix("Name=") {
            let name = name.trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

pub fn app_name(desktop: Option<&str>, atspi_name: &str, instance: &str, class: &str) -> String {
    [desktop.unwrap_or(""), atspi_name, instance, class]
        .into_iter()
        .map(str::trim)
        .find(|part| !part.is_empty())
        .unwrap_or("app")
        .to_string()
}

pub fn read_sandbox(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let info = fs::read_to_string(format!("/proc/{pid}/root/.flatpak-info")).ok();
    let cgroup = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    sandbox_id(info.as_deref(), &cgroup)
}

/// True when the window belongs to an excluded password manager/keychain/auth app
/// or a private/incognito browser window (FAT-29 parity).
pub fn is_excluded_window(bundle_id: &str, app_name: &str, window_title: &str) -> bool {
    fatfish_walker::image::check_window_exclusion(bundle_id, app_name, window_title).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attrs(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn embedded_marks_never_reach_the_value() {
        assert_eq!(embedded("Plain text.", true), "Plain text.");
        assert_eq!(embedded("See \u{FFFC}.", true), "");
        assert_eq!(embedded("\u{FFFC}\u{FFFC}", false), "");
        assert_eq!(embedded("See \u{FFFC} here.", false), "See  here.");
    }

    #[test]
    fn unix_addresses_only() {
        assert!(unix_only("unix:path=/tmp/bus"));
        assert!(unix_only("unix:abstract=/bus"));
        assert!(unix_only(" unix:path=/a ; unix:path=/b "));
        assert!(!unix_only(""));
        assert!(!unix_only("tcp:host=127.0.0.1,port=1"));
        assert!(!unix_only("nonce-tcp:host=127.0.0.1,port=1"));
        assert!(!unix_only("unix:path=/a;tcp:host=127.0.0.1,port=1"));
        assert!(!unix_only("systemd:/run/dbus"));
    }

    #[test]
    fn terminal_text_is_not_read() {
        let mapped = map_node(Role::Terminal, &attrs(&[]), StateSet::empty(), false);
        assert!(mapped.terminal);
        assert!(!mapped.read_text);
        assert!(!mapped.value_from_name);
        assert_ne!(mapped.role, "AXTextArea");
        assert_ne!(mapped.role, "AXTextField");
    }

    #[test]
    fn password_text_is_not_read() {
        let mapped = map_node(Role::PasswordText, &attrs(&[]), StateSet::empty(), false);
        assert!(!mapped.read_text);
        assert!(!mapped.value_from_name);
        assert!(mapped.secret);
        assert_eq!(mapped.subrole, "AXSecureTextField");
        let hidden = map_node(
            Role::Entry,
            &attrs(&[("text-input-type", "password")]),
            StateSet::empty(),
            false,
        );
        assert!(hidden.secret);
        assert!(!hidden.read_text);
    }

    #[test]
    fn roles_match_the_mac_names() {
        let empty = StateSet::empty();
        assert_eq!(
            map_node(Role::Frame, &attrs(&[]), empty, false).role,
            "AXWindow"
        );
        assert_eq!(
            map_node(Role::Heading, &attrs(&[]), empty, false).role,
            "AXHeading"
        );
        assert_eq!(
            map_node(Role::Link, &attrs(&[]), empty, false).role,
            "AXLink"
        );
        assert_eq!(
            map_node(Role::ToolBar, &attrs(&[]), empty, false).role,
            "AXToolbar"
        );
        assert_eq!(
            map_node(Role::Button, &attrs(&[]), empty, false).role,
            "AXButton"
        );
        assert_eq!(
            map_node(Role::Label, &attrs(&[]), empty, false).role,
            "AXStaticText"
        );
        let label = map_node(Role::Label, &attrs(&[]), empty, false);
        assert!(label.value_from_name);
        assert!(label.read_text);
        assert_eq!(
            map_node(Role::Entry, &attrs(&[]), empty, false).role,
            "AXTextField"
        );
        assert!(map_node(Role::Entry, &attrs(&[]), empty, false).read_text);
        assert_eq!(
            map_node(
                Role::Entry,
                &attrs(&[]),
                StateSet::new(State::MultiLine),
                false
            )
            .role,
            "AXTextArea"
        );
        assert_eq!(
            map_node(Role::List, &attrs(&[]), empty, false).role,
            "AXList"
        );
        assert_eq!(
            map_node(Role::List, &attrs(&[]), empty, true).role,
            "AXOutline"
        );
        let nav = map_node(
            Role::Landmark,
            &attrs(&[("xml-roles", "navigation")]),
            empty,
            false,
        );
        assert_eq!(nav.subrole, "AXLandmarkNavigation");
    }

    #[test]
    fn identity_order_is_sandbox_then_desktop_then_class() {
        let exists = |id: &str| id == "org.gtk.App" || id == "org.kde.kate";
        assert_eq!(
            bundle_id(Some("org.flatpak.App"), "org.gtk.App", "", "XTerm", exists),
            "org.flatpak.App"
        );
        assert_eq!(
            bundle_id(None, "org.gtk.App", "", "XTerm", exists),
            "org.gtk.App"
        );
        assert_eq!(
            bundle_id(None, "missing", "org.kde.kate", "Kate", exists),
            "org.kde.kate"
        );
        assert_eq!(bundle_id(None, "missing", "", "XTerm", exists), "xterm");
        let info = "[Application]\nname=org.foo.Bar\n";
        assert_eq!(sandbox_id(Some(info), "").as_deref(), Some("org.foo.Bar"));
        let cgroup = "0::/app.slice/app-flatpak-org.mozilla.firefox-123.scope\n";
        assert_eq!(
            sandbox_id(None, cgroup).as_deref(),
            Some("org.mozilla.firefox")
        );
        let snap = "0::/apps.slice/snap.firefox.firefox-99.scope\n";
        assert_eq!(sandbox_id(None, snap).as_deref(), Some("firefox"));
    }

    #[test]
    fn http_description_is_a_link_target() {
        assert_eq!(
            http_url("https://example.com/note").as_deref(),
            Some("https://example.com/note")
        );
        assert_eq!(
            http_url("  http://example.com ").as_deref(),
            Some("http://example.com")
        );
        assert_eq!(http_url("notes"), None);
        assert_eq!(http_url("file:///tmp/x"), None);
        assert_eq!(http_url("https://example.com/note is the page"), None);
    }

    #[test]
    fn last_chars_keeps_the_suffix() {
        assert_eq!(last_chars("abcdef", 3), "def");
        assert_eq!(last_chars("åéî", 2), "éî");
        assert_eq!(last_chars("ab", 10), "ab");
        assert_eq!(last_chars("ab", 0), "");
    }

    #[test]
    fn excluded_windows_are_detected() {
        assert!(is_excluded_window(
            "org.keepassxc.KeePassXC",
            "KeePassXC",
            "Vault"
        ));
        assert!(is_excluded_window(
            "firefox",
            "Firefox",
            "Search — Private Browsing"
        ));
        assert!(!is_excluded_window(
            "org.fatfish.Fixture",
            "Fixture",
            "Fixture notes"
        ));
    }
}
