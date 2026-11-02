//! One freedesktop notification. A missing bus or daemon is ignored so
//! `capture-window` keeps the exit and the lines it already printed.

use std::collections::HashMap;
use std::time::Duration;

use zbus::zvariant::Value;

const TIMEOUT: Duration = Duration::from_secs(2);

pub fn notify(summary: &str, body: &str) {
    let _ = send(summary, &plain(body));
}

fn send(summary: &str, body: &str) -> zbus::Result<()> {
    let conn = zbus::blocking::connection::Builder::session()?
        .method_timeout(TIMEOUT)
        .build()?;
    let hints: HashMap<&str, Value> = HashMap::new();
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
}
