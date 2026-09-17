//! Local inspector. Requested≠confirmed is one happening phrase; no duplicate rows.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use super::View;

const CSS: &str = "
:root{--canvas:#101113;--ink:#F5F6F7;--muted:#BFC2C9;--warn:#E8BF7A;--control:rgb(255 255 255 / 8%);--axis:#4D525A}
*{box-sizing:border-box}
html,body{margin:0;background:var(--canvas);color:var(--ink);font:15px/22px ui-sans-serif,system-ui,sans-serif}
.window{width:420px;margin:48px auto;padding:18px 22px 22px}
.status{margin-bottom:18px}
.title{font-size:13px;margin:0 0 18px;letter-spacing:-.02em}
.row{display:flex;justify-content:space-between;gap:16px;padding:7px 0}
.k{color:var(--muted)}
.actions{display:flex;flex-wrap:wrap;gap:8px;margin:18px 0 8px}
form{margin:0}
button{background:var(--control);color:var(--ink);border:0;border-radius:16px;height:32px;padding:0 14px;font:13px/20px inherit}
button.outline{background:transparent;box-shadow:inset 0 0 0 1px var(--axis)}
button.selected{background:var(--ink);color:var(--canvas)}
button:disabled{opacity:.35}
.search{display:flex;gap:8px;margin:12px 0 8px}
.search input{flex:1;height:32px;border:0;border-radius:16px;background:var(--control);color:var(--ink);padding:0 12px;font:13px inherit}
.fail{color:var(--warn);font-size:13px;margin-top:10px}
.hit{margin-top:16px}
.hit .meta{color:var(--muted);font-size:12px;line-height:18px}
.hit pre{margin:6px 0 0;font:13px/20px ui-monospace,Menlo,monospace;white-space:pre-wrap}
.note{color:var(--muted);font-size:12px;line-height:18px;margin-top:20px}
";

pub fn render(view: &View<'_>) -> String {
    let mut page = String::from(
        "<!DOCTYPE html><html lang=en><head><meta charset=utf-8><title>fatfish</title><style>",
    );
    page.push_str(CSS);
    page.push_str("</style></head><body><div class=window><div class=status>");
    action(
        &mut page,
        "/stop",
        "Stop",
        !view.stop_completed && !view.closed,
        view.happening == "Stopped",
        true,
    );
    page.push_str("</div><h1 class=title>fatfish</h1>");
    row(&mut page, "Permitted", "permitted", view.permitted);
    row(&mut page, "Happening", "happening", view.happening);
    row(&mut page, "Retained", "retained", &view.retained);
    page.push_str("<div class=actions>");
    action(
        &mut page,
        "/enroll",
        "Enroll",
        !view.closed && matches!(view.permitted, "none" | "revoked"),
        false,
        true,
    );
    action(
        &mut page,
        "/start",
        "Start",
        !view.closed
            && view.permitted == "Notes"
            && matches!(view.happening, "Idle" | "Paused" | "Stopped"),
        view.happening == "Recording",
        true,
    );
    action(
        &mut page,
        &format!("/record?q={}", super::CANARY),
        "Add synthetic sample",
        !view.closed && view.happening == "Recording",
        false,
        true,
    );
    if view.happening == "Pausing…" || view.happening == "Stopping…" {
        action(&mut page, "/poll", "Wait for ack", true, false, false);
    } else {
        action(
            &mut page,
            "/pause",
            "Pause",
            !view.closed && view.happening == "Recording",
            view.happening == "Paused",
            true,
        );
    }
    action(
        &mut page,
        "/revoke",
        "Revoke",
        !view.closed && view.permitted == "Notes",
        view.permitted == "revoked",
        true,
    );
    action(
        &mut page,
        "/forget",
        "Forget",
        !view.closed && view.journal_available,
        false,
        true,
    );
    page.push_str("</div><form class=search method=get action=/inspect>");
    page.push_str("<input name=q value=\"");
    page.push_str(&esc(super::CANARY));
    page.push_str("\" aria-label=Search><button type=submit>Inspect</button></form>");
    if let Some(failure) = view.failure {
        page.push_str("<p class=fail id=failure>");
        page.push_str(&esc(failure));
        page.push_str("</p>");
    }
    for hit in view.hits {
        page.push_str("<div class=hit><div class=meta>");
        page.push_str(&esc(&hit.source));
        page.push_str(" · ");
        page.push_str(&esc(&hit.wall_start));
        page.push_str(" – ");
        page.push_str(&esc(&hit.wall_end));
        page.push_str("</div><pre>");
        page.push_str(&esc(hit.text.as_str()));
        page.push_str("</pre></div>");
    }
    if view.stop_completed {
        page.push_str("<p class=note id=stop-completed>Stop completed</p>");
    }
    page.push_str("<p class=note>Closing this window stops the recorder.</p>");
    action(
        &mut page,
        "/close",
        "Close",
        !view.closed,
        view.closed,
        true,
    );
    page.push_str("</div></body></html>");
    page
}

fn row(page: &mut String, key: &str, id: &str, value: &str) {
    page.push_str("<div class=row><span class=k>");
    page.push_str(key);
    page.push_str("</span><span id=");
    page.push_str(id);
    page.push('>');
    page.push_str(&esc(value));
    page.push_str("</span></div>");
}

fn action(page: &mut String, href: &str, label: &str, enabled: bool, filled: bool, outline: bool) {
    if enabled {
        page.push_str("<form method=post action=\"");
        page.push_str(href);
        page.push_str("\">");
    }
    page.push_str("<button type=submit");
    if filled {
        page.push_str(" class=selected");
    } else if outline {
        page.push_str(" class=outline");
    }
    if !enabled {
        page.push_str(" disabled");
    }
    page.push('>');
    page.push_str(label);
    page.push_str("</button>");
    if enabled {
        page.push_str("</form>");
    }
}

fn esc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Status {
    Ok,
    Redirect,
    Forbidden,
    Close,
}

pub fn serve(session: &mut super::OwnerPanel, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|_| "bind_failed")?;
    for incoming in listener.incoming() {
        let mut stream = incoming.map_err(|_| "accept_failed")?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req = std::str::from_utf8(&buf[..n]).unwrap_or("");
        let start = req.split("\r\n").next().unwrap_or("");
        let mut parts = start.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("/");
        let (route, query) = path.split_once('?').unwrap_or((path, ""));
        let status = dispatch(session, method, route, query, header(req, "Origin"), port);
        match status {
            Status::Forbidden => {
                let _ = stream.write_all(
                    b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                );
            }
            Status::Redirect | Status::Close => {
                let _ = stream.write_all(
                    b"HTTP/1.1 303 See Other\r\nLocation: /\r\nConnection: close\r\n\r\n",
                );
            }
            Status::Ok => {
                let body = render(&session.view());
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        }
        if status == Status::Close {
            break;
        }
    }
    Ok(())
}

pub(crate) fn dispatch(
    session: &mut super::OwnerPanel,
    method: &str,
    route: &str,
    query: &str,
    origin: Option<&str>,
    port: u16,
) -> Status {
    if method == "POST" {
        if !local_origin(origin, port) {
            return Status::Forbidden;
        }
        let arg = if route == "/record" {
            form_q(query)
        } else {
            String::new()
        };
        let _ = session.command(route.trim_start_matches('/'), &arg);
        return if route == "/close" {
            Status::Close
        } else {
            Status::Redirect
        };
    }
    if route == "/inspect" {
        let q = form_q(query);
        let _ = session.command("inspect", &q);
    }
    Status::Ok
}

fn local_origin(origin: Option<&str>, port: u16) -> bool {
    let Some(origin) = origin else {
        return false;
    };
    let rest = origin
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| origin.strip_prefix("http://localhost:"))
        .or_else(|| origin.strip_prefix("http://[::1]:"));
    rest.is_some_and(|value| value.parse::<u16>() == Ok(port))
}

fn header<'a>(req: &'a str, name: &str) -> Option<&'a str> {
    req.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn form_q(query: &str) -> String {
    query
        .split('&')
        .find_map(|part| part.strip_prefix("q="))
        .map(percent_decode)
        .unwrap_or_else(|| super::CANARY.to_string())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex(hi), hex(lo))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decode_plus_and_hex() {
        assert_eq!(percent_decode("C%2B%2B"), "C++");
        assert_eq!(percent_decode("a+b"), "a b");
        assert_eq!(percent_decode("%20ok"), " ok");
        assert_eq!(percent_decode("plain"), "plain");
    }

    #[test]
    fn local_origin_accepts_loopback_only() {
        assert!(local_origin(Some("http://127.0.0.1:17463"), 17463));
        assert!(local_origin(Some("http://localhost:17463"), 17463));
        assert!(local_origin(Some("http://[::1]:17463"), 17463));
        assert!(!local_origin(None, 17463));
        assert!(!local_origin(Some("https://evil.example"), 17463));
        assert!(!local_origin(Some("http://127.0.0.1:9"), 17463));
        assert!(!local_origin(Some("http://127.0.0.1:17463.evil"), 17463));
        assert!(!local_origin(Some("null"), 17463));
    }
}
