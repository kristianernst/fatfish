//! Local display check, unix-only D-Bus validation, and the exits `fatfish capture-window` reads.
//! The walk itself is Linux-only. The `fatfish` binary does not link this crate.

use std::path::Path;

/// X11 found no focused window.
pub const NO_FOCUSED_WINDOW: &str = "No focused window.";

/// Wayland found no accessible window in front.
pub const NO_WINDOW_ACCESSIBILITY: &str = "No window in front has accessibility. Nothing was read.";

/// D-Bus session or a11y bus address is not a local unix socket.
pub const BUS_REFUSED: &str = "Refusing a bus address that is not a local unix socket.";

/// Neither `DBUS_SESSION_BUS_ADDRESS` nor a usable `XDG_RUNTIME_DIR` was available.
pub const NO_SESSION_BUS: &str = "No session bus on this machine.";

/// Both no-window lines. `fatfish` uses 2 for engine errors, so it does not forward this.
pub const EXIT_NO_WINDOW: i32 = 2;

/// Process exit for a walker error line. Unknown options stay 64; everything else is 1.
pub fn exit_for(line: &str) -> i32 {
    match line {
        NO_FOCUSED_WINDOW | NO_WINDOW_ACCESSIBILITY => EXIT_NO_WINDOW,
        line if line.starts_with("Unknown") => 64,
        _ => 1,
    }
}

/// Every entry in a D-Bus address list must use a local `unix:` transport with a
/// `path=` or `abstract=` target. Refuses `tcp:`, `nonce-tcp:`, `unixexec:`, `ibus:`,
/// control characters, and any multi-entry list containing a non-`unix:` or malformed entry.
pub fn unix_only(addr: &str) -> bool {
    let addr = addr.trim();
    if addr.is_empty() || addr.chars().any(char::is_control) {
        return false;
    }
    addr.split(';').all(|one| {
        let Some(rest) = one.trim().strip_prefix("unix:") else {
            return false;
        };
        if rest.is_empty() {
            return false;
        }
        let mut has_target = false;
        for pair in rest.split(',') {
            let Some((key, value)) = pair.split_once('=') else {
                return false;
            };
            if key.is_empty() || value.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return false;
            }
            if matches!(key, "path" | "abstract") {
                has_target = true;
            }
        }
        has_target
    })
}

/// Resolves a validated `unix:` session bus address from `DBUS_SESSION_BUS_ADDRESS`,
/// or builds `unix:path=<dir>/bus` from `$XDG_RUNTIME_DIR` when unset.
/// An explicit invalid `DBUS_SESSION_BUS_ADDRESS` is refused and never falls back.
pub fn session_bus_address_from(
    env_addr: Option<&str>,
    xdg_runtime_dir: Option<&Path>,
) -> Result<String, String> {
    if let Some(raw) = env_addr {
        if !unix_only(raw) {
            return Err(BUS_REFUSED.into());
        }
        let normalized = raw
            .trim()
            .split(';')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(";");
        return Ok(normalized);
    }
    let Some(dir) = xdg_runtime_dir.filter(|dir| !dir.as_os_str().is_empty()) else {
        return Err(NO_SESSION_BUS.into());
    };
    if !dir.is_absolute() {
        return Err(BUS_REFUSED.into());
    }
    let Some(bus) = dir.join("bus").to_str().map(str::to_owned) else {
        return Err(BUS_REFUSED.into());
    };
    if bus.contains([',', ';']) {
        return Err(BUS_REFUSED.into());
    }
    let candidate = format!("unix:path={bus}");
    if unix_only(&candidate) {
        Ok(candidate)
    } else {
        Err(BUS_REFUSED.into())
    }
}

/// A local X11 display: `:N`, `:N.S`, or a `unix:` socket.
/// `host:N` names a remote display and is refused.
pub fn local_display(display: &str) -> bool {
    let display = display.trim();
    if let Some(rest) = display.strip_prefix("unix:") {
        return !rest.is_empty();
    }
    let Some(rest) = display.strip_prefix(':') else {
        return false;
    };
    let mut parts = rest.split('.');
    let Some(number) = parts.next() else {
        return false;
    };
    let screen = parts.next();
    parts.next().is_none() && digits(number) && screen.is_none_or(digits)
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_displays_are_accepted() {
        assert!(local_display(":0"));
        assert!(local_display(":17"));
        assert!(local_display(":0.0"));
        assert!(local_display(":0.1"));
        assert!(local_display(" :17.0 "));
        assert!(local_display("unix:0"));
        assert!(local_display("unix:/tmp/.X11-unix/X0"));
        assert!(!local_display(""));
        assert!(!local_display("unix:"));
        assert!(!local_display("localhost:0"));
        assert!(!local_display("127.0.0.1:0"));
        assert!(!local_display("example.com:1.0"));
        assert!(!local_display("::0"));
        assert!(!local_display(":0.0.1"));
        assert!(!local_display(":.0"));
        assert!(!local_display(":0."));
        assert!(!local_display("host:0"));
    }

    #[test]
    fn unix_only_enforces_strict_local_unix_transport_and_pairs() {
        for good in [
            "unix:path=/tmp/bus",
            "unix:path=/run/user/1000/bus,guid=0123456789abcdef0123456789abcdef",
            "unix:abstract=/tmp/dbus-abc123",
            " unix:path=/a ; unix:path=/b ",
            "unix:path=/tmp/bus\n",
        ] {
            assert!(unix_only(good), "expected valid unix address: {good:?}");
        }
        for bad in [
            "",
            "   ",
            "unix:",
            "unix:foo=bar",
            "unix:path=",
            "unix:abstract=",
            "unix:path=/a,badpair",
            "unix:path=/a,=val",
            "unix:path=/a,bad-key=1",
            "unix:path=/a;",
            ";unix:path=/a",
            "UNIX:path=/tmp/bus",
            "unix:path=/tmp/bus\0extra",
            "unix:path=/tmp/bus\nsecond",
            "unix:path=/tmp/bus\r\nextra",
            "tcp:host=127.0.0.1,port=1",
            "nonce-tcp:host=127.0.0.1,port=1,noncefile=/etc/passwd",
            "unixexec:path=/bin/sh,argv1=-c,argv2=id",
            "ibus:",
            "autolaunch:",
            "launchd:env=DBUS_LAUNCHD_SESSION_BUS_SOCKET",
            "systemd:/run/dbus",
            "unix:path=/a;tcp:host=127.0.0.1,port=1",
            "unix:path=/a;nonce-tcp:host=127.0.0.1,port=1",
            "unix:path=/a;unixexec:path=/bin/sh",
            "unix:path=/a;ibus:",
        ] {
            assert!(!unix_only(bad), "expected refusal for address: {bad:?}");
        }
    }

    #[test]
    fn session_bus_address_builds_unix_socket_from_xdg_runtime_dir_and_never_falls_back_on_bad_env()
    {
        assert_eq!(
            session_bus_address_from(Some(" unix:path=/a ; unix:abstract=/b "), None),
            Ok("unix:path=/a;unix:abstract=/b".to_string())
        );
        assert_eq!(
            session_bus_address_from(Some("unix:path=/tmp/bus\n"), None),
            Ok("unix:path=/tmp/bus".to_string())
        );
        // Explicit invalid DBUS_SESSION_BUS_ADDRESS must NOT fall back to XDG_RUNTIME_DIR.
        assert_eq!(
            session_bus_address_from(
                Some("tcp:host=127.0.0.1,port=1"),
                Some(Path::new("/run/user/1000"))
            ),
            Err(BUS_REFUSED.to_string())
        );
        assert_eq!(
            session_bus_address_from(Some(""), Some(Path::new("/run/user/1000"))),
            Err(BUS_REFUSED.to_string())
        );
        // When unset, build unix:path=<dir>/bus (never reading the socket as a text file).
        assert_eq!(
            session_bus_address_from(None, Some(Path::new("/run/user/1000"))),
            Ok("unix:path=/run/user/1000/bus".to_string())
        );
        assert_eq!(
            session_bus_address_from(None, Some(Path::new("/run/user/1000/"))),
            Ok("unix:path=/run/user/1000/bus".to_string())
        );
        // Reject missing/empty/relative/injected XDG_RUNTIME_DIR values.
        assert_eq!(
            session_bus_address_from(None, None),
            Err(NO_SESSION_BUS.to_string())
        );
        assert_eq!(
            session_bus_address_from(None, Some(Path::new(""))),
            Err(NO_SESSION_BUS.to_string())
        );
        assert_eq!(
            session_bus_address_from(None, Some(Path::new("relative/dir"))),
            Err(BUS_REFUSED.to_string())
        );
        assert_eq!(
            session_bus_address_from(None, Some(Path::new("/run/user/a,b"))),
            Err(BUS_REFUSED.to_string())
        );
        assert_eq!(
            session_bus_address_from(None, Some(Path::new("/run/user/a;b"))),
            Err(BUS_REFUSED.to_string())
        );
        assert_eq!(
            session_bus_address_from(None, Some(Path::new("/run/user/1000\nfoo"))),
            Err(BUS_REFUSED.to_string())
        );
    }
}
