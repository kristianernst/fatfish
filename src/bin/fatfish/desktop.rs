//! One freedesktop notification. A missing bus, a missing service, or a
//! handshake that does not finish is ignored, so `capture-window` keeps
//! the exit and the lines it already printed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use zbus::Address;
use zbus::address::Transport;
use zbus::zvariant::Value;

const TIMEOUT: Duration = Duration::from_secs(2);

pub fn notify(summary: &str, body: &str) {
    let addresses = session_addresses();
    if addresses.is_empty() {
        return;
    }
    let summary = summary.to_owned();
    let body = plain(body);
    let (done, wait) = mpsc::channel();
    // `method_timeout` starts after the session handshake. A peer that accepts
    // and never speaks would otherwise block the command.
    let started = thread::Builder::new().spawn(move || {
        let _ = send(&addresses, &summary, &body);
        let _ = done.send(());
    });
    if started.is_err() {
        return;
    }
    let _ = wait.recv_timeout(TIMEOUT);
}

fn session_addresses() -> Vec<String> {
    let env_addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    crate::capture::session_bus_addresses_from(env_addr.as_deref(), runtime_dir.as_deref())
}

fn send(addresses: &[String], summary: &str, body: &str) -> zbus::Result<()> {
    let mut last_err = None;
    for raw in addresses {
        if !crate::capture::unix_only_dbus_address(raw) {
            continue;
        }
        let Ok(addr) = Address::from_str(raw) else {
            continue;
        };
        if !matches!(addr.transport(), Transport::Unix(_)) {
            continue;
        }
        let conn = match zbus::blocking::connection::Builder::address(addr)?
            .method_timeout(TIMEOUT)
            .build()
        {
            Ok(conn) => conn,
            Err(err) => {
                last_err = Some(err);
                continue;
            }
        };
        let hints = hints();
        conn.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "fatfish",
                0u32,
                "",
                summary,
                body,
                &[] as &[&str],
                &hints,
                -1i32,
            ),
        )?;
        return Ok(());
    }
    Err(last_err.unwrap_or_else(|| {
        zbus::Error::Address("refusing non-unix or missing session bus address".to_owned())
    }))
}

/// urgency 0 is low. `transient` asks the daemon not to store the notification.
fn hints() -> HashMap<&'static str, Value<'static>> {
    HashMap::from([("urgency", Value::U8(0)), ("transient", Value::Bool(true))])
}

fn plain(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_with_markup_stays_text() {
        assert_eq!(plain("Vec<T> & Co"), "Vec&lt;T&gt; &amp; Co");
    }

    #[test]
    fn a_notice_is_transient_and_low() {
        let hints = hints();
        assert_eq!(hints["urgency"], Value::U8(0));
        assert_eq!(hints["transient"], Value::Bool(true));
    }

    #[test]
    fn send_refuses_non_unix_transports() {
        for bad in [
            "tcp:host=127.0.0.1,port=1",
            "nonce-tcp:host=127.0.0.1,port=1,noncefile=/etc/passwd",
            "unixexec:path=/bin/false",
            "ibus:",
            "unix:path=/tmp/a;tcp:host=127.0.0.1,port=1",
        ] {
            let err = send(&[bad.to_owned()], "s", "b").unwrap_err();
            assert!(
                matches!(err, zbus::Error::Address(_)),
                "expected address refusal for {bad:?}, got {err:?}"
            );
        }
    }
}
