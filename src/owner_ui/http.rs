//! Local HTTP inspector for `owner-ui serve` (feature `owner-ui`).
//! Also compiled under `cfg(test)` so dispatch/origin helpers stay unit-tested
//! without linking TcpListener into default bins.

use std::io::Read;
#[cfg(feature = "owner-ui")]
use std::io::Write;
#[cfg(feature = "owner-ui")]
use std::net::TcpListener;
#[cfg(feature = "owner-ui")]
use std::time::Duration;

use super::html::render;
use super::install;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Status {
    Ok,
    Redirect,
    Forbidden,
    Close,
}

const MAX_REQUEST: usize = 4096;

#[cfg(feature = "owner-ui")]
pub fn serve(session: &mut super::OwnerPanel, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|_| "bind_failed")?;
    for incoming in listener.incoming() {
        let mut stream = incoming.map_err(|_| "accept_failed")?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let req = read_request(&mut stream);
        let (method, route, query) = routed_request(&req);
        let status = dispatch(session, method, route, &query, header(&req, "Origin"), port);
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
                let body = page(session, route, &query);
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

pub(crate) fn page(session: &super::OwnerPanel, route: &str, query: &str) -> String {
    if route == "/get" {
        install::render(install::phase(query))
    } else {
        render(&session.view())
    }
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
        if route == "/close" {
            if session.view().quit_demo != super::QuitDemo::Confirm {
                let _ = session.command("quit", "");
                return Status::Redirect;
            }
            let _ = session.command("close", "");
            return Status::Close;
        }
        let arg = routed_arg(method, route, query);
        let _ = session.command(route.trim_start_matches('/'), &arg);
        if route == "/quit" && session.view().closed {
            return Status::Close;
        }
        return Status::Redirect;
    }
    if route == "/inspect" {
        let q = form_q(query);
        let _ = session.command("inspect", &q);
    } else if matches!(
        route,
        "/home"
            | "/context"
            | "/storage"
            | "/session"
            | "/journal"
            | "/sources"
            | "/offline"
            | "/denied"
            | "/unreachable"
            | "/forget-confirm"
            | "/cancel"
            | "/settings"
            | "/about"
            | "/help"
            | "/quit"
            | "/update"
            | "/shortcuts"
            | "/welcome"
            | "/account"
            | "/privacy"
            | "/restart"
            | "/search"
            | "/sync"
            | "/export"
            | "/cache"
            | "/notify"
            | "/interrupt"
            | "/unenroll"
            | "/battery"
            | "/releases"
            | "/diagnostics"
            | "/backup"
            | "/history"
            | "/contact"
            | "/disk"
            | "/rate"
            | "/migrate"
            | "/a11y"
            | "/failed"
            | "/pending"
            | "/whatsnew"
            | "/feedback"
            | "/reconnect"
            | "/crash"
            | "/signout"
            | "/login"
            | "/mic"
            | "/suspend"
            | "/wipe"
            | "/quiet"
            | "/display"
            | "/thermal"
            | "/rename"
            | "/exportdone"
            | "/permission"
            | "/updateinstall"
            | "/share"
            | "/archive"
            | "/locked"
            | "/sourcegone"
            | "/diagnosticsdemo"
            | "/move"
            | "/timezone"
            | "/exportfailed"
            | "/clipboard"
            | "/resetsettings"
            | "/language"
            | "/metered"
            | "/devicebusy"
            | "/clearrecent"
            | "/appearance"
            | "/vpn"
            | "/focusassist"
            | "/forgetdevice"
            | "/locale"
            | "/lowmemory"
            | "/screensharing"
            | "/removeenroll"
            | "/scale"
            | "/bluetooth"
            | "/extdisplay"
            | "/pauseall"
            | "/orientation"
            | "/printer"
            | "/hotspot"
            | "/resumeall"
            | "/nightlight"
            | "/inputlanguage"
            | "/powersave"
            | "/stopall"
            | "/fontsize"
            | "/contrast"
            | "/headphones"
            | "/airplane"
    ) {
        let arg = routed_arg(method, route, query);
        let _ = session.command(route.trim_start_matches('/'), &arg);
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

fn read_request(stream: &mut impl Read) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    while buf.len() < MAX_REQUEST {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n.min(MAX_REQUEST - buf.len())]),
        }
        let Some(head) = header_end(&buf) else {
            continue;
        };
        if let Some(want) = declared_body_len(&buf[..head]) {
            let need = head + want.min(MAX_REQUEST - head);
            while buf.len() < need {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n.min(need - buf.len())]),
                }
            }
            buf.truncate(need.min(buf.len()));
        }
        break;
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
pub(crate) fn read_chunks(chunks: &[&[u8]]) -> String {
    struct Seq<'a> {
        chunks: &'a [&'a [u8]],
        i: usize,
    }
    impl Read for Seq<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(chunk) = self.chunks.get(self.i) else {
                return Ok(0);
            };
            self.i += 1;
            let n = chunk.len().min(buf.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            Ok(n)
        }
    }
    read_request(&mut Seq { chunks, i: 0 })
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn declared_body_len(headers: &[u8]) -> Option<usize> {
    header(std::str::from_utf8(headers).ok()?, "Content-Length")?
        .parse()
        .ok()
}

pub(crate) fn routed_request(req: &str) -> (&str, &str, String) {
    let start = req.split("\r\n").next().unwrap_or("");
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    (method, route, posted_query(method, query, req))
}

fn posted_query(method: &str, query: &str, req: &str) -> String {
    if method != "POST" {
        return query.to_string();
    }
    let body = form_urlencoded_body(req);
    if body.is_empty() {
        query.to_string()
    } else if query.is_empty() {
        body.to_string()
    } else {
        format!("{body}&{query}")
    }
}

fn form_urlencoded_body(req: &str) -> &str {
    let media = header(req, "Content-Type")
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .unwrap_or("");
    if !media.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        return "";
    }
    req.split_once("\r\n\r\n")
        .map(|(_, body)| body.trim_end_matches(['\0', '\r', '\n']))
        .unwrap_or("")
}

fn form_q(query: &str) -> String {
    query
        .split('&')
        .find_map(|part| part.strip_prefix("q="))
        .map(percent_decode)
        .unwrap_or_else(|| super::CANARY.to_string())
}

fn execute_on_go(route: &str) -> bool {
    matches!(
        route,
        "/cache"
            | "/restart"
            | "/backup"
            | "/disk"
            | "/interrupt"
            | "/unenroll"
            | "/crash"
            | "/signout"
            | "/suspend"
            | "/wipe"
            | "/rename"
            | "/archive"
            | "/locked"
            | "/move"
            | "/resetsettings"
            | "/clearrecent"
            | "/forgetdevice"
            | "/removeenroll"
            | "/pauseall"
            | "/resumeall"
            | "/stopall"
            | "/quit"
    )
}

fn execute_on_get(route: &str) -> bool {
    execute_on_go(route)
        || matches!(
            route,
            "/failed"
                | "/pending"
                | "/whatsnew"
                | "/feedback"
                | "/reconnect"
                | "/login"
                | "/mic"
                | "/quiet"
                | "/display"
                | "/thermal"
                | "/exportdone"
                | "/permission"
                | "/updateinstall"
                | "/share"
                | "/archive"
                | "/locked"
                | "/sourcegone"
                | "/diagnosticsdemo"
                | "/move"
                | "/timezone"
                | "/exportfailed"
                | "/clipboard"
                | "/resetsettings"
                | "/language"
                | "/metered"
                | "/devicebusy"
                | "/clearrecent"
                | "/appearance"
                | "/vpn"
                | "/focusassist"
                | "/forgetdevice"
                | "/locale"
                | "/lowmemory"
                | "/screensharing"
                | "/removeenroll"
                | "/scale"
                | "/bluetooth"
                | "/extdisplay"
                | "/pauseall"
                | "/orientation"
                | "/printer"
                | "/hotspot"
                | "/resumeall"
                | "/nightlight"
                | "/inputlanguage"
                | "/powersave"
                | "/stopall"
                | "/fontsize"
                | "/contrast"
                | "/headphones"
                | "/airplane"
        )
}

fn routed_arg(method: &str, route: &str, query: &str) -> String {
    if route == "/record" {
        return form_q(query);
    }
    if !matches!(
        route,
        "/journal"
            | "/settings"
            | "/about"
            | "/help"
            | "/denied"
            | "/update"
            | "/shortcuts"
            | "/welcome"
            | "/account"
            | "/privacy"
            | "/restart"
            | "/search"
            | "/sync"
            | "/export"
            | "/cache"
            | "/notify"
            | "/backup"
            | "/disk"
            | "/interrupt"
            | "/unenroll"
            | "/diagnostics"
            | "/history"
            | "/contact"
            | "/rate"
            | "/migrate"
            | "/a11y"
            | "/failed"
            | "/pending"
            | "/whatsnew"
            | "/feedback"
            | "/reconnect"
            | "/crash"
            | "/signout"
            | "/login"
            | "/mic"
            | "/suspend"
            | "/wipe"
            | "/quiet"
            | "/display"
            | "/thermal"
            | "/rename"
            | "/exportdone"
            | "/permission"
            | "/updateinstall"
            | "/share"
            | "/archive"
            | "/locked"
            | "/sourcegone"
            | "/diagnosticsdemo"
            | "/move"
            | "/timezone"
            | "/exportfailed"
            | "/clipboard"
            | "/resetsettings"
            | "/language"
            | "/metered"
            | "/devicebusy"
            | "/clearrecent"
            | "/appearance"
            | "/vpn"
            | "/focusassist"
            | "/forgetdevice"
            | "/locale"
            | "/lowmemory"
            | "/screensharing"
            | "/removeenroll"
            | "/scale"
            | "/bluetooth"
            | "/extdisplay"
            | "/pauseall"
            | "/orientation"
            | "/printer"
            | "/hotspot"
            | "/resumeall"
            | "/nightlight"
            | "/inputlanguage"
            | "/powersave"
            | "/stopall"
            | "/fontsize"
            | "/contrast"
            | "/headphones"
            | "/airplane"
            | "/quit"
    ) {
        return String::new();
    }
    if method != "POST" && execute_on_get(route) {
        return String::new();
    }
    form_arg(query)
}

fn form_arg(query: &str) -> String {
    query
        .split('&')
        .find_map(|part| part.strip_prefix("q="))
        .map(percent_decode)
        .unwrap_or_default()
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

    #[test]
    fn get_does_not_forward_execute_go() {
        assert_eq!(routed_arg("GET", "/cache", "q=go"), "");
        assert_eq!(routed_arg("GET", "/restart", "q=go"), "");
        assert_eq!(routed_arg("GET", "/backup", "q=go"), "");
        assert_eq!(routed_arg("GET", "/disk", "q=go"), "");
        assert_eq!(routed_arg("GET", "/interrupt", "q=go"), "");
        assert_eq!(routed_arg("GET", "/unenroll", "q=go"), "");
        assert_eq!(routed_arg("POST", "/cache", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/restart", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/backup", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/disk", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/interrupt", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/unenroll", "q=go"), "go");
        assert_eq!(routed_arg("GET", "/sync", "q=syncing"), "syncing");
        assert_eq!(routed_arg("GET", "/search", "q=empty"), "empty");
        assert_eq!(routed_arg("GET", "/rate", "q=waiting"), "waiting");
        assert_eq!(routed_arg("GET", "/migrate", "q=ready"), "ready");
        assert_eq!(routed_arg("GET", "/a11y", "q=motion"), "motion");
        assert_eq!(routed_arg("GET", "/failed", "q=retry"), "");
        assert_eq!(routed_arg("GET", "/failed", "q=retrying"), "");
        assert_eq!(routed_arg("GET", "/failed", "q=go"), "");
        assert_eq!(routed_arg("GET", "/pending", "q=confirmed"), "");
        assert_eq!(routed_arg("GET", "/pending", "q=go"), "");
        assert_eq!(routed_arg("GET", "/whatsnew", "q=dismissed"), "");
        assert_eq!(routed_arg("GET", "/whatsnew", "q=go"), "");
        assert_eq!(routed_arg("GET", "/feedback", "q=sent"), "");
        assert_eq!(routed_arg("GET", "/feedback", "q=go"), "");
        assert_eq!(routed_arg("POST", "/failed", "q=retry"), "retry");
        assert_eq!(routed_arg("POST", "/failed", "q=retrying"), "retrying");
        assert_eq!(routed_arg("POST", "/failed", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/pending", "q=confirmed"), "confirmed");
        assert_eq!(routed_arg("POST", "/whatsnew", "q=dismissed"), "dismissed");
        assert_eq!(routed_arg("POST", "/feedback", "q=sent"), "sent");
        assert_eq!(routed_arg("GET", "/reconnect", "q=go"), "");
        assert_eq!(routed_arg("GET", "/crash", "q=go"), "");
        assert_eq!(routed_arg("GET", "/signout", "q=go"), "");
        assert_eq!(routed_arg("GET", "/login", "q=go"), "");
        assert_eq!(routed_arg("GET", "/login", "q=on"), "");
        assert_eq!(routed_arg("GET", "/crash", "q=resume"), "");
        assert_eq!(routed_arg("GET", "/crash", "q=resumed"), "");
        assert_eq!(routed_arg("GET", "/crash", "q=started"), "");
        assert_eq!(routed_arg("POST", "/reconnect", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/crash", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/signout", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/login", "q=on"), "on");
        assert_eq!(routed_arg("POST", "/crash", "q=resume"), "resume");
        assert_eq!(routed_arg("POST", "/crash", "q=again"), "again");
        assert_eq!(routed_arg("POST", "/crash", "q=resumed"), "resumed");
        assert_eq!(routed_arg("POST", "/crash", "q=started"), "started");
        assert_eq!(routed_arg("GET", "/mic", "q=go"), "");
        assert_eq!(routed_arg("GET", "/mic", "q=unmute"), "");
        assert_eq!(routed_arg("GET", "/suspend", "q=go"), "");
        assert_eq!(routed_arg("GET", "/suspend", "q=resume"), "");
        assert_eq!(routed_arg("GET", "/suspend", "q=resumed"), "");
        assert_eq!(routed_arg("GET", "/suspend", "q=started"), "");
        assert_eq!(routed_arg("GET", "/wipe", "q=go"), "");
        assert_eq!(routed_arg("GET", "/quiet", "q=go"), "");
        assert_eq!(routed_arg("GET", "/quiet", "q=off"), "");
        assert_eq!(routed_arg("POST", "/mic", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/mic", "q=unmute"), "unmute");
        assert_eq!(routed_arg("POST", "/suspend", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/suspend", "q=resume"), "resume");
        assert_eq!(routed_arg("POST", "/suspend", "q=again"), "again");
        assert_eq!(routed_arg("POST", "/suspend", "q=resumed"), "resumed");
        assert_eq!(routed_arg("POST", "/suspend", "q=started"), "started");
        assert_eq!(routed_arg("POST", "/wipe", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/quiet", "q=on"), "on");
        assert_eq!(routed_arg("GET", "/display", "q=go"), "");
        assert_eq!(routed_arg("GET", "/display", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/thermal", "q=go"), "");
        assert_eq!(routed_arg("GET", "/thermal", "q=noted"), "");
        assert_eq!(routed_arg("GET", "/rename", "q=go"), "");
        assert_eq!(routed_arg("GET", "/rename", "q=Desk+Mac"), "");
        assert_eq!(routed_arg("GET", "/exportdone", "q=go"), "");
        assert_eq!(routed_arg("GET", "/exportdone", "q=saved"), "");
        assert_eq!(routed_arg("POST", "/display", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/thermal", "q=noted"), "noted");
        assert_eq!(routed_arg("POST", "/rename", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/rename", "q=Desk+Mac"), "Desk Mac");
        assert_eq!(routed_arg("POST", "/exportdone", "q=saved"), "saved");
        assert_eq!(routed_arg("GET", "/permission", "q=go"), "");
        assert_eq!(routed_arg("GET", "/updateinstall", "q=go"), "");
        assert_eq!(routed_arg("GET", "/updateinstall", "q=done"), "");
        assert_eq!(routed_arg("GET", "/share", "q=go"), "");
        assert_eq!(routed_arg("GET", "/share", "q=copied"), "");
        assert_eq!(routed_arg("GET", "/archive", "q=go"), "");
        assert_eq!(routed_arg("GET", "/archive", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/permission", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/updateinstall", "q=done"), "done");
        assert_eq!(routed_arg("POST", "/share", "q=copied"), "copied");
        assert_eq!(routed_arg("POST", "/archive", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/archive", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/locked", "q=go"), "");
        assert_eq!(routed_arg("GET", "/locked", "q=resume"), "");
        assert_eq!(routed_arg("GET", "/locked", "q=again"), "");
        assert_eq!(routed_arg("GET", "/locked", "q=resumed"), "");
        assert_eq!(routed_arg("GET", "/locked", "q=started"), "");
        assert_eq!(routed_arg("GET", "/sourcegone", "q=go"), "");
        assert_eq!(routed_arg("GET", "/sourcegone", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/diagnosticsdemo", "q=go"), "");
        assert_eq!(routed_arg("GET", "/diagnosticsdemo", "q=sent"), "");
        assert_eq!(routed_arg("GET", "/move", "q=go"), "");
        assert_eq!(routed_arg("GET", "/move", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/locked", "q=resume"), "resume");
        assert_eq!(routed_arg("POST", "/locked", "q=again"), "again");
        assert_eq!(routed_arg("POST", "/locked", "q=resumed"), "resumed");
        assert_eq!(routed_arg("POST", "/locked", "q=started"), "started");
        assert_eq!(routed_arg("POST", "/locked", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/sourcegone", "q=stop"), "stop");
        assert_eq!(routed_arg("POST", "/diagnosticsdemo", "q=sent"), "sent");
        assert_eq!(routed_arg("POST", "/move", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/move", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/timezone", "q=go"), "");
        assert_eq!(routed_arg("GET", "/timezone", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/timezone", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/exportfailed", "q=go"), "");
        assert_eq!(routed_arg("GET", "/exportfailed", "q=retry"), "");
        assert_eq!(routed_arg("GET", "/clipboard", "q=go"), "");
        assert_eq!(routed_arg("GET", "/clipboard", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/resetsettings", "q=go"), "");
        assert_eq!(routed_arg("GET", "/resetsettings", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/timezone", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/exportfailed", "q=retry"), "retry");
        assert_eq!(routed_arg("POST", "/clipboard", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/resetsettings", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/resetsettings", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/language", "q=go"), "");
        assert_eq!(routed_arg("GET", "/language", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/language", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/metered", "q=go"), "");
        assert_eq!(routed_arg("GET", "/metered", "q=anyway"), "");
        assert_eq!(routed_arg("GET", "/devicebusy", "q=go"), "");
        assert_eq!(routed_arg("GET", "/devicebusy", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/clearrecent", "q=go"), "");
        assert_eq!(routed_arg("GET", "/clearrecent", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/language", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/metered", "q=anyway"), "anyway");
        assert_eq!(routed_arg("POST", "/devicebusy", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/clearrecent", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/clearrecent", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/appearance", "q=go"), "");
        assert_eq!(routed_arg("GET", "/appearance", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/appearance", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/vpn", "q=go"), "");
        assert_eq!(routed_arg("GET", "/vpn", "q=more"), "");
        assert_eq!(routed_arg("GET", "/focusassist", "q=go"), "");
        assert_eq!(routed_arg("GET", "/focusassist", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/forgetdevice", "q=go"), "");
        assert_eq!(routed_arg("GET", "/forgetdevice", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/appearance", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/vpn", "q=more"), "more");
        assert_eq!(routed_arg("POST", "/focusassist", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/forgetdevice", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/forgetdevice", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/locale", "q=go"), "");
        assert_eq!(routed_arg("GET", "/locale", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/locale", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/lowmemory", "q=go"), "");
        assert_eq!(routed_arg("GET", "/lowmemory", "q=free"), "");
        assert_eq!(routed_arg("GET", "/screensharing", "q=go"), "");
        assert_eq!(routed_arg("GET", "/screensharing", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/removeenroll", "q=go"), "");
        assert_eq!(routed_arg("GET", "/removeenroll", "q=ask"), "");
        assert_eq!(routed_arg("POST", "/locale", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/lowmemory", "q=free"), "free");
        assert_eq!(routed_arg("POST", "/screensharing", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/removeenroll", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/removeenroll", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/scale", "q=go"), "");
        assert_eq!(routed_arg("GET", "/scale", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/scale", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/bluetooth", "q=go"), "");
        assert_eq!(routed_arg("GET", "/bluetooth", "q=switched"), "");
        assert_eq!(routed_arg("GET", "/extdisplay", "q=go"), "");
        assert_eq!(routed_arg("GET", "/extdisplay", "q=arranged"), "");
        assert_eq!(routed_arg("GET", "/pauseall", "q=go"), "");
        assert_eq!(routed_arg("GET", "/pauseall", "q=ask"), "");
        assert_eq!(routed_arg("GET", "/pauseall", "q=paused"), "");
        assert_eq!(routed_arg("POST", "/scale", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/bluetooth", "q=switched"), "switched");
        assert_eq!(routed_arg("POST", "/extdisplay", "q=arranged"), "arranged");
        assert_eq!(routed_arg("POST", "/pauseall", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/pauseall", "q=ask"), "ask");
        assert_eq!(routed_arg("GET", "/orientation", "q=go"), "");
        assert_eq!(routed_arg("GET", "/orientation", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/orientation", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/printer", "q=go"), "");
        assert_eq!(routed_arg("GET", "/printer", "q=printed"), "");
        assert_eq!(routed_arg("GET", "/hotspot", "q=go"), "");
        assert_eq!(routed_arg("GET", "/hotspot", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/resumeall", "q=go"), "");
        assert_eq!(routed_arg("GET", "/resumeall", "q=ask"), "");
        assert_eq!(routed_arg("GET", "/resumeall", "q=resume"), "");
        assert_eq!(routed_arg("GET", "/resumeall", "q=again"), "");
        assert_eq!(routed_arg("POST", "/orientation", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/printer", "q=printed"), "printed");
        assert_eq!(routed_arg("POST", "/hotspot", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/resumeall", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/resumeall", "q=ask"), "ask");
        assert_eq!(routed_arg("POST", "/resumeall", "q=resume"), "resume");
        assert_eq!(routed_arg("POST", "/resumeall", "q=again"), "again");
        assert_eq!(routed_arg("GET", "/nightlight", "q=go"), "");
        assert_eq!(routed_arg("GET", "/nightlight", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/inputlanguage", "q=go"), "");
        assert_eq!(routed_arg("GET", "/inputlanguage", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/inputlanguage", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/powersave", "q=go"), "");
        assert_eq!(routed_arg("GET", "/powersave", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/stopall", "q=go"), "");
        assert_eq!(routed_arg("GET", "/stopall", "q=ask"), "");
        assert_eq!(routed_arg("GET", "/stopall", "q=stopped"), "");
        assert_eq!(routed_arg("POST", "/nightlight", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/inputlanguage", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/powersave", "q=kept"), "kept");
        assert_eq!(routed_arg("POST", "/stopall", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/stopall", "q=ask"), "ask");
        assert_eq!(routed_arg("POST", "/stopall", "q=stopped"), "stopped");
        assert_eq!(routed_arg("GET", "/fontsize", "q=go"), "");
        assert_eq!(routed_arg("GET", "/fontsize", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/fontsize", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/contrast", "q=go"), "");
        assert_eq!(routed_arg("GET", "/contrast", "q=kept"), "");
        assert_eq!(routed_arg("GET", "/contrast", "q=stop"), "");
        assert_eq!(routed_arg("GET", "/headphones", "q=go"), "");
        assert_eq!(routed_arg("GET", "/headphones", "q=switched"), "");
        assert_eq!(routed_arg("GET", "/airplane", "q=go"), "");
        assert_eq!(routed_arg("GET", "/airplane", "q=opened"), "");
        assert_eq!(routed_arg("GET", "/quit", "q=go"), "");
        assert_eq!(routed_arg("GET", "/quit", "q=ask"), "");
        assert_eq!(routed_arg("GET", "/quit", "q=quit"), "");
        assert_eq!(routed_arg("POST", "/fontsize", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/contrast", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/headphones", "q=switched"), "switched");
        assert_eq!(routed_arg("POST", "/airplane", "q=opened"), "opened");
        assert_eq!(routed_arg("POST", "/quit", "q=go"), "go");
        assert_eq!(routed_arg("POST", "/quit", "q=ask"), "ask");
        assert_eq!(routed_arg("POST", "/quit", "q=quit"), "quit");
    }

    #[test]
    fn post_rename_reads_form_body_q() {
        let enter = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17508\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        let (method, route, query) = routed_request(enter);
        assert_eq!(method, "POST");
        assert_eq!(route, "/rename");
        assert_eq!(routed_arg(method, route, &query), "Office Pi");

        let charset = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Content-Type: application/x-www-form-urlencoded; charset=UTF-8\r\n",
            "\r\n",
            "q=Lab+NUC",
        );
        assert_eq!(
            routed_arg("POST", "/rename", &routed_request(charset).2),
            "Lab NUC"
        );

        let confirm = "POST /rename?q=go HTTP/1.1\r\n\r\n";
        assert_eq!(
            routed_arg("POST", "/rename", &routed_request(confirm).2),
            "go"
        );

        let both = concat!(
            "POST /rename?q=Desk+Mac HTTP/1.1\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        assert_eq!(
            routed_arg("POST", "/rename", &routed_request(both).2),
            "Office Pi"
        );

        let get = concat!(
            "GET /rename HTTP/1.1\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        assert_eq!(routed_arg("GET", "/rename", &routed_request(get).2), "");

        let other = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Content-Type: text/plain\r\n",
            "\r\n",
            "q=Office+Pi",
        );
        assert_eq!(routed_arg("POST", "/rename", &routed_request(other).2), "");
    }

    #[test]
    fn read_request_joins_split_content_length_body() {
        let head = concat!(
            "POST /rename HTTP/1.1\r\n",
            "Origin: http://127.0.0.1:17509\r\n",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            "Content-Length: 11\r\n",
            "\r\n",
        );
        let joined = read_chunks(&[head.as_bytes(), b"q=Office+Pi"]);
        let (method, route, query) = routed_request(&joined);
        assert_eq!((method, route), ("POST", "/rename"));
        assert_eq!(routed_arg(method, route, &query), "Office Pi");

        let joined = read_chunks(&[
            b"POST /rename HTTP/1.1\r\nOrigin: http://127.0.0.1:17509\r\n",
            b"Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 11\r\n\r\n",
            b"q=Office+Pi",
        ]);
        let (method, route, query) = routed_request(&joined);
        assert_eq!(routed_arg(method, route, &query), "Office Pi");
    }
}
