//! One freedesktop notification. A missing bus, a missing service, or a
//! handshake that does not finish is ignored, so `capture-window` keeps
//! the exit and the lines it already printed.

use std::collections::HashMap;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use zbus::zvariant::Value;

const TIMEOUT: Duration = Duration::from_secs(2);

pub fn notify(summary: &str, body: &str) {
    let summary = summary.to_owned();
    let body = plain(body);
    let (done, wait) = mpsc::channel();
    // `method_timeout` starts after the session handshake. A peer that accepts
    // and never speaks would otherwise block the command.
    let started = thread::Builder::new().spawn(move || {
        let _ = send(&summary, &body);
        let _ = done.send(());
    });
    if started.is_err() {
        return;
    }
    let _ = wait.recv_timeout(TIMEOUT);
}

fn send(summary: &str, body: &str) -> zbus::Result<()> {
    let conn = zbus::blocking::connection::Builder::session()?
        .method_timeout(TIMEOUT)
        .build()?;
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
    Ok(())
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
}
