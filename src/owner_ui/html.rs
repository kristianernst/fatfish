//! Local inspector. One badge + one line; requested stays visible until poll.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use super::{Glance, JournalDemo, OfflineKind, View};

const CSS: &str = "
:root{--bg:#0c0d10;--plate:rgba(20,21,26,.92);--ink:#f2f3f5;--muted:#9aa0ab;--ok:#5dcea4;--warn:#e6b35c;--danger:#ff7a7a;--primary:#7aa2ff;--on-primary:#0c0d10;--input:rgb(255 255 255 / 8%);--border:rgb(255 255 255 / 8%)}
*{box-sizing:border-box}
html,body{margin:0;min-height:100%;background:var(--bg);color:var(--ink);font:15px/22px ui-sans-serif,system-ui,sans-serif}
body{display:flex;flex-direction:column;align-items:center;justify-content:center}
.plate{width:380px;margin:48px 16px;padding:24px 24px 20px;background:var(--plate);border:1px solid var(--border);border-radius:16px}
.head{display:flex;justify-content:space-between;gap:12px;align-items:flex-start}
h1{margin:0;font:600 18px/24px inherit;letter-spacing:-.02em}
.chip{display:inline-flex;align-items:center;gap:6px;border-radius:999px;padding:4px 10px;font:600 11px/16px inherit;white-space:nowrap}
.chip i{width:6px;height:6px;border-radius:50%;background:currentColor}
.chip.muted{background:var(--input);color:var(--muted)}
.chip.ok{background:color-mix(in srgb,var(--ok) 15%,transparent);color:var(--ok)}
.chip.warn{background:color-mix(in srgb,var(--warn) 15%,transparent);color:var(--warn)}
.chip.danger{background:color-mix(in srgb,var(--danger) 15%,transparent);color:var(--danger)}
.line{margin:12px 0 0;color:var(--muted);font:13px/20px inherit}
.source{display:flex;align-items:center;gap:12px;margin:20px 0 0;font:600 13px/18px inherit}
.source small{display:block;margin-top:2px;font:400 11px/16px inherit;color:var(--muted)}
.source .st{margin-left:auto;font:600 11px/16px inherit;color:var(--warn)}
.source .st.done{color:var(--muted)}
.note{width:26px;height:26px;border-radius:6px;background:#f7d154;box-shadow:inset 0 5px 0 #f2c94c,inset 0 7px 0 #e8b83a;flex:none}
.actions{display:flex;flex-wrap:wrap;gap:8px;margin:24px 0 0}
form{margin:0}
button{border:0;border-radius:999px;height:36px;padding:0 16px;font:600 12px/16px inherit}
button.primary{background:var(--primary);color:var(--on-primary)}
button.quiet{background:var(--input);color:var(--ink)}
button.danger{background:var(--danger);color:var(--on-primary)}
button.warn{background:color-mix(in srgb,var(--warn) 22%,transparent);color:var(--warn)}
button:disabled{opacity:.45}
.demo{margin:16px -24px -20px;padding:10px 24px 12px;border-top:1px solid var(--border)}
.demo summary{color:rgb(154 160 171 / 70%);font:11px/16px inherit;cursor:pointer}
.demo .row{display:flex;flex-wrap:wrap;gap:8px 12px;margin-top:8px}
.demo button,.demo .row form button{height:auto;padding:0;background:none;color:var(--muted);font:11px/16px inherit}
.fail{margin:12px 0 0;color:var(--warn);font:13px/20px inherit}
.hit{margin:16px 24px 0}
.hit .meta{color:var(--muted);font:12px/18px inherit}
.hit pre{margin:6px 0 0;font:13px/20px ui-monospace,Menlo,monospace;white-space:pre-wrap}
.glance{margin:16px 0 0;padding:0;list-style:none}
.glance li{display:flex;align-items:center;gap:12px;padding:8px 0}
.glance .who{flex:1;min-width:0}
.glance .who b{display:block;font:600 13px/18px inherit}
.glance .who small{display:block;font:400 11px/16px inherit;color:var(--muted)}
.glance .when{font:11px/16px inherit;color:var(--muted)}
.chrome{width:16px;height:16px;border-radius:50%;background:conic-gradient(#ea4335 0 33%,#fbbc05 33% 50%,#34a853 50% 83%,#4285f4 83% 100%);flex:none;position:relative}
.chrome:after{content:\"\";position:absolute;inset:4px;border-radius:50%;background:#4285f4;box-shadow:0 0 0 1.5px #fff}
.kv{display:flex;justify-content:space-between;gap:12px;margin:14px 0 0;font:13px/20px inherit}
.kv .k{color:var(--muted)}
.tag{margin-left:6px;color:var(--muted);font:11px/16px inherit}
.entry{margin:20px 0 0}
.entry .meta{display:flex;align-items:center;gap:8px;color:var(--muted);font:12px/18px inherit}
.entry h2{margin:10px 0 0;font:600 14px/20px inherit}
.entry p{margin:8px 0 0;color:var(--muted);font:13px/20px inherit}
.src{display:flex;align-items:center;gap:12px;margin:16px 0 0;font:600 13px/18px inherit}
.src.dim{opacity:.6}
.src small{display:block;margin-top:2px;font:400 11px/16px inherit;color:var(--muted)}
";

const NOTES: &str = "<span class=note aria-hidden=true></span>";

#[derive(Clone, Copy)]
enum Tone {
    Ok,
    Warn,
    Danger,
    Muted,
}

pub fn render(view: &View<'_>) -> String {
    let (title, badge, tone, line) = plate(view);
    let enrolled = matches!(view.permitted, "Notes" | "TextEdit window");
    let source = match view.permitted {
        "TextEdit window" => "TextEdit window",
        _ => "Notes",
    };
    let mut page = String::from(
        "<!DOCTYPE html><html lang=en><head><meta charset=utf-8><title>fatfish</title><style>",
    );
    page.push_str(CSS);
    page.push_str("</style></head><body><div class=plate>");
    page.push_str("<div class=head><h1 id=title>");
    page.push_str(title);
    page.push_str("</h1>");
    chip(&mut page, tone, badge);
    page.push_str("</div><p class=line>");
    page.push_str(&esc(line));
    page.push_str("</p>");
    facts(view, &mut page);
    body(view, enrolled, source, &mut page);
    actions(view, enrolled, &mut page);
    demo(view, enrolled, &mut page);
    if let Some(failure) = view.failure {
        page.push_str("<p class=fail id=failure>");
        page.push_str(&esc(failure));
        page.push_str("</p>");
    }
    page.push_str("</div>");
    if matches!(screen(view), Screen::Session) {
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
    }
    if view.stop_completed {
        page.push_str("<p hidden id=stop-completed>Stop completed</p>");
    }
    page.push_str("</body></html>");
    page
}

#[derive(Clone, Copy)]
enum Screen {
    Home,
    Context,
    Storage,
    Stopped,
    Session,
    Journal,
    Forget,
    Sources,
    Offline,
}

fn screen(view: &View<'_>) -> Screen {
    if view.happening == "Blocked" || view.closed {
        return Screen::Session;
    }
    match view.glance {
        Glance::Forget => return Screen::Forget,
        Glance::Offline => return Screen::Offline,
        _ => {}
    }
    if view.start_unacked || view.revoke_unacked || view.demo_fail {
        return Screen::Session;
    }
    if !matches!(view.happening, "Idle" | "Paused" | "Stopped") {
        return Screen::Session;
    }
    match view.glance {
        Glance::Context => Screen::Context,
        Glance::Storage => Screen::Storage,
        Glance::Journal => Screen::Journal,
        Glance::Sources => Screen::Sources,
        Glance::Forget => Screen::Forget,
        Glance::Offline => Screen::Offline,
        Glance::Stopped if view.permitted == "revoked" => Screen::Stopped,
        Glance::Home if view.happening == "Idle" || view.permitted == "revoked" => Screen::Home,
        Glance::Home | Glance::Session | Glance::Stopped => Screen::Session,
    }
}

fn plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match screen(view) {
        Screen::Home => {
            let enrolled = matches!(view.permitted, "Notes" | "TextEdit window");
            if enrolled {
                (
                    "Owner",
                    "Ready",
                    Tone::Ok,
                    "Sources enrolled. Start when you are ready.",
                )
            } else {
                (
                    "Owner",
                    "Idle",
                    Tone::Muted,
                    if view.journal_available {
                        "No session. Enroll sources to begin."
                    } else {
                        "journal unavailable"
                    },
                )
            }
        }
        Screen::Context => (
            "Recent context",
            "Local",
            Tone::Muted,
            if !view.hits.is_empty() || !view.inspected {
                "Last captures from this Mac."
            } else {
                "Nothing captured yet on this Mac."
            },
        ),
        Screen::Storage => (
            "Storage",
            "On this Mac",
            Tone::Muted,
            "Journal on disk. Limits apply on this Mac.",
        ),
        Screen::Stopped => {
            if view.forgotten {
                (
                    "Session ended",
                    "Cleared",
                    Tone::Muted,
                    "Enrollment and journal cleared. You are back at idle.",
                )
            } else {
                (
                    "Session ended",
                    "Stopped",
                    Tone::Muted,
                    "Revoked. Capture stopped. Journal remains until Forget.",
                )
            }
        }
        Screen::Journal => journal_plate(view),
        Screen::Forget => forget_plate(view),
        Screen::Sources => {
            if matches!(view.permitted, "Notes" | "TextEdit window") {
                (
                    "Sources",
                    "Enrolled",
                    Tone::Ok,
                    "Notes is live. Chrome is design-only until granted.",
                )
            } else {
                ("Sources", "None", Tone::Muted, "No sources enrolled yet.")
            }
        }
        Screen::Offline => offline_plate(view),
        Screen::Session => session_plate(view),
    }
}

fn journal_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    let empty = match view.journal_demo {
        JournalDemo::Empty => true,
        JournalDemo::Live => view.hits.is_empty() && view.inspected,
        JournalDemo::Chrome | JournalDemo::Notes => false,
    };
    (
        "Journal",
        "Local",
        Tone::Muted,
        if empty {
            "Nothing to inspect yet."
        } else {
            "One capture from this Mac."
        },
    )
}

fn forget_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.forget_unacked {
        (
            "Forget journal",
            "Forgetting…",
            Tone::Warn,
            "Requested — waiting to clear local journal.",
        )
    } else if view.forgotten {
        (
            "Forget journal",
            "Cleared",
            Tone::Ok,
            "Enrollment and journal are gone. You are idle.",
        )
    } else {
        (
            "Forget journal",
            "Confirm",
            Tone::Muted,
            "Clears enrollment and local captures. Cannot undo.",
        )
    }
}

fn offline_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    match view.offline_kind {
        OfflineKind::Denied => (
            "Owner unavailable",
            "Denied",
            Tone::Danger,
            "Notes permission denied. Capture stays off.",
        ),
        OfflineKind::Unreachable => (
            "Owner unavailable",
            "Unreachable",
            Tone::Warn,
            "Owner process is not responding.",
        ),
        OfflineKind::Offline => (
            "Owner unavailable",
            "Offline",
            Tone::Muted,
            "No connection to the local Owner.",
        ),
    }
}

fn session_plate(view: &View<'_>) -> (&'static str, &'static str, Tone, &'static str) {
    if view.happening == "Blocked" {
        return (
            "Session",
            "Blocked",
            Tone::Danger,
            "Close and reopen this journal.",
        );
    }
    if view.revoke_unacked {
        return (
            "Revoke enrollment",
            "Revoking…",
            Tone::Warn,
            "Requested — waiting for sources to clear.",
        );
    }
    if view.permitted == "revoked" {
        return (
            "Revoke enrollment",
            "None enrolled",
            Tone::Muted,
            "Permission cleared. Forget is separate.",
        );
    }
    if view.start_unacked {
        return (
            "Start capture",
            "Starting…",
            Tone::Warn,
            "Requested — waiting for barrier ack.",
        );
    }
    if view.demo_fail {
        return (
            "Pause",
            "Failed: no ack",
            Tone::Danger,
            "No ack. Still capturing.",
        );
    }
    match view.happening {
        "Pausing…" => (
            "Pause",
            "Pause requested",
            Tone::Warn,
            "Requested — waiting for barrier ack.",
        ),
        "Stopping…" => (
            "Stop",
            "Stopping…",
            Tone::Warn,
            "Requested — waiting for barrier ack.",
        ),
        "Recording" => (
            "Capturing",
            "Capturing",
            Tone::Ok,
            if view.journal_available {
                "Journal writing locally."
            } else {
                "journal unavailable"
            },
        ),
        "Paused" => (
            "Pause",
            "Paused",
            Tone::Muted,
            "Barrier confirmed. Journal retained.",
        ),
        "Stopped" => ("Session", "Stopped", Tone::Muted, "Stop completed."),
        "Pause failed" => (
            "Pause",
            "Failed: no ack",
            Tone::Danger,
            "No ack. Still capturing.",
        ),
        "Idle" if matches!(view.permitted, "Notes" | "TextEdit window") => (
            "Start capture",
            "Ready",
            Tone::Muted,
            "Enrollment confirmed. Ready when you are.",
        ),
        _ => (
            "Enroll sources",
            "None enrolled",
            Tone::Muted,
            if view.journal_available {
                "Choose which apps may contribute text."
            } else {
                "journal unavailable"
            },
        ),
    }
}

fn body(view: &View<'_>, enrolled: bool, source: &str, page: &mut String) {
    match screen(view) {
        Screen::Home if enrolled => {
            page.push_str("<div class=source>");
            page.push_str(NOTES);
            page.push_str(&esc(source));
            page.push_str("</div>");
            return;
        }
        Screen::Context => {
            context_body(view, page);
            return;
        }
        Screen::Storage => {
            page.push_str("<div class=kv><span class=k>Used</span><span>1.4 / 8 GiB<span class=tag>Demo</span></span></div>");
            page.push_str("<div class=kv><span class=k>Keep context</span><span>30 days<span class=tag>Demo</span></span></div>");
            return;
        }
        Screen::Journal => {
            journal_body(view, page);
            return;
        }
        Screen::Sources => {
            sources_body(enrolled, source, page);
            return;
        }
        Screen::Offline if matches!(view.offline_kind, OfflineKind::Denied) => {
            page.push_str(
                "<p class=line>Sample — design fiction. Notes permission is not a live gate.</p>",
            );
            return;
        }
        Screen::Forget | Screen::Offline | Screen::Stopped | Screen::Home => return,
        Screen::Session => {}
    }
    if !view.demo_fail && (view.start_unacked || view.happening == "Recording") {
        page.push_str("<div class=source>");
        page.push_str(NOTES);
        page.push_str(&esc(source));
        page.push_str("</div>");
        return;
    }
    if view.revoke_unacked || view.permitted == "revoked" || view.happening == "Idle" {
        page.push_str("<div class=source>");
        page.push_str(NOTES);
        page.push_str("<span>");
        page.push_str(&esc(source));
        if view.happening == "Idle" && !enrolled {
            page.push_str("<small>Open note body text</small>");
        }
        page.push_str("</span>");
        if view.revoke_unacked {
            page.push_str("<span class=st>Revoking…</span>");
        } else if view.permitted == "revoked" {
            page.push_str("<span class=\"st done\">Revoked</span>");
        }
        page.push_str("</div>");
    }
}

fn actions(view: &View<'_>, enrolled: bool, page: &mut String) {
    page.push_str("<div class=actions>");
    match screen(view) {
        Screen::Home => {
            if enrolled {
                action(page, "/start", "Start capture", true, "primary");
            } else {
                action(
                    page,
                    "/enroll",
                    "Enroll sources",
                    view.journal_available,
                    "primary",
                );
            }
        }
        Screen::Context => {
            if view.hits.is_empty() && view.inspected && !enrolled {
                action(
                    page,
                    "/enroll",
                    "Enroll sources",
                    view.journal_available,
                    "primary",
                );
            } else {
                page.push_str("<form class=search method=get action=/inspect>");
                page.push_str("<input type=hidden name=q value=\"\">");
                page.push_str("<button type=submit class=primary>Open journal</button></form>");
            }
        }
        Screen::Storage => {
            action(page, "/storage", "Manage storage", false, "primary");
            action(page, "/home", "Return home", true, "quiet");
        }
        Screen::Stopped => {
            action(page, "/home", "Return home", true, "primary");
            if !view.forgotten {
                action(
                    page,
                    "/forget-confirm",
                    "Forget journal",
                    view.journal_available,
                    "quiet",
                );
            }
        }
        Screen::Journal => {
            let empty = match view.journal_demo {
                JournalDemo::Empty => true,
                JournalDemo::Live => view.hits.is_empty() && view.inspected,
                JournalDemo::Chrome | JournalDemo::Notes => false,
            };
            action(
                page,
                "/context",
                if empty {
                    "Open glance"
                } else {
                    "Back to glance"
                },
                true,
                "primary",
            );
        }
        Screen::Forget => {
            if view.forget_unacked {
                action(page, "/poll", "Waiting…", false, "warn");
            } else if view.forgotten {
                action(page, "/home", "Return home", true, "primary");
            } else {
                action(
                    page,
                    "/forget",
                    "Forget forever",
                    view.journal_available,
                    "danger",
                );
                action(page, "/cancel", "Cancel", true, "quiet");
            }
        }
        Screen::Sources => {
            if enrolled {
                action(page, "/start", "Start capture", true, "primary");
            } else {
                action(
                    page,
                    "/enroll",
                    "Enroll Notes",
                    view.journal_available,
                    "primary",
                );
            }
        }
        Screen::Offline => match view.offline_kind {
            OfflineKind::Denied => action(page, "/offline", "Open settings", false, "primary"),
            OfflineKind::Offline | OfflineKind::Unreachable => {
                action(
                    page,
                    "/home",
                    "Try again",
                    view.journal_available,
                    "primary",
                );
            }
        },
        Screen::Session => session_actions(view, enrolled, page),
    }
    page.push_str("</div>");
}

fn session_actions(view: &View<'_>, enrolled: bool, page: &mut String) {
    if view.closed || view.happening == "Blocked" {
        action(page, "/close", "Close", false, "quiet");
    } else if view.revoke_unacked {
        action(page, "/poll", "Revoking…", false, "warn");
    } else if view.permitted == "revoked" {
        action(page, "/enroll", "Enroll again", true, "primary");
        action(
            page,
            "/forget-confirm",
            "Forget journal",
            view.journal_available,
            "quiet",
        );
    } else if view.start_unacked {
        action(page, "/poll", "Starting…", false, "warn");
    } else if view.happening == "Pausing…" || view.happening == "Stopping…" {
        action(
            page,
            "/poll",
            if view.happening == "Stopping…" {
                "Stopping…"
            } else {
                "Pause requested…"
            },
            false,
            "warn",
        );
    } else if view.demo_fail || view.happening == "Recording" || view.happening == "Pause failed" {
        let retry = view.demo_fail || view.happening == "Pause failed";
        action(
            page,
            "/pause",
            if retry { "Retry pause" } else { "Pause" },
            true,
            if retry { "warn" } else { "quiet" },
        );
        action(page, "/stop", "Stop", !view.stop_completed, "danger");
    } else if view.happening == "Paused" {
        action(page, "/start", "Resume", true, "primary");
        action(
            page,
            "/forget-confirm",
            "Forget",
            view.journal_available,
            "quiet",
        );
        action(page, "/stop", "Stop", !view.stop_completed, "danger");
    } else if view.happening == "Stopped" {
        action(page, "/start", "Start capture", enrolled, "primary");
    } else if enrolled {
        action(page, "/start", "Start capture", true, "primary");
    } else {
        action(
            page,
            "/enroll",
            "Enroll Notes",
            view.journal_available,
            "primary",
        );
    }
}

fn demo(view: &View<'_>, enrolled: bool, page: &mut String) {
    match screen(view) {
        Screen::Home => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            action(page, "/session", "Open enroll", true, "");
            action(page, "/context", "Context glance", true, "");
            action(page, "/sources", "Sources", true, "");
            action(page, "/storage", "Storage summary", true, "");
            action(page, "/offline", "Offline", true, "");
            page.push_str("<form method=get action=\"/get\"><button>Get fatfish</button></form>");
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Context | Screen::Storage | Screen::Journal | Screen::Sources => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            action(page, "/home", "Home", true, "");
            if matches!(screen(view), Screen::Journal) {
                action(page, "/journal?q=chrome", "Chrome entry", true, "");
                action(page, "/journal?q=notes", "Notes entry", true, "");
                action(page, "/journal?q=empty", "Empty", true, "");
            } else if matches!(screen(view), Screen::Context) {
                action(page, "/storage", "Storage summary", true, "");
            } else {
                action(page, "/context", "Context glance", true, "");
            }
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Forget => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            if view.forget_unacked {
                action(page, "/poll", "Ack", true, "");
            }
            action(page, "/home", "Home", true, "");
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Offline => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            action(page, "/offline", "Offline", true, "");
            action(page, "/denied", "Permission denied", true, "");
            action(page, "/unreachable", "Unreachable", true, "");
            action(page, "/home", "Home", true, "");
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Stopped => {
            page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
            action(page, "/home", "Home", true, "");
            action(page, "/close", "Close", !view.closed, "");
            page.push_str("</div></details>");
            return;
        }
        Screen::Session => {}
    }
    let pending = view.start_unacked
        || view.revoke_unacked
        || matches!(view.happening, "Pausing…" | "Stopping…");
    page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
    if pending {
        action(page, "/poll", "Ack", true, "");
    }
    if enrolled && !view.closed && !view.revoke_unacked && view.permitted != "revoked" {
        action(page, "/revoke", "Revoke", true, "");
    }
    if view.happening == "Recording" && !view.start_unacked && !view.demo_fail {
        action(page, "/fail", "Simulate fail", true, "");
        action(
            page,
            &format!("/record?q={}", super::CANARY),
            "Add synthetic sample",
            true,
            "",
        );
    }
    page.push_str("<form class=search method=get action=/inspect>");
    page.push_str("<input type=hidden name=q value=\"");
    page.push_str(&esc(super::CANARY));
    page.push_str("\"><button type=submit>Inspect</button></form>");
    action(page, "/home", "Home", true, "");
    action(page, "/close", "Close", !view.closed, "");
    page.push_str("</div></details>");
}

fn facts(view: &View<'_>, page: &mut String) {
    page.push_str("<span hidden id=permitted>");
    page.push_str(&esc(view.permitted));
    page.push_str("</span><span hidden id=happening>");
    page.push_str(&esc(view.happening));
    page.push_str("</span><span hidden id=retained>");
    page.push_str(&esc(&view.retained));
    page.push_str("</span><span hidden id=surface>");
    page.push_str(match screen(view) {
        Screen::Home => "home",
        Screen::Context => "context",
        Screen::Storage => "storage",
        Screen::Stopped => "stopped",
        Screen::Session => "session",
        Screen::Journal => "journal",
        Screen::Forget => "forget",
        Screen::Sources => "sources",
        Screen::Offline => "offline",
    });
    page.push_str("</span>");
}

fn context_body(view: &View<'_>, page: &mut String) {
    if !view.hits.is_empty() {
        page.push_str("<ul class=glance id=journal-rows>");
        for hit in view.hits {
            page.push_str("<li>");
            page.push_str(NOTES);
            page.push_str("<span class=who><b>");
            page.push_str(&esc(hit.text.as_str()));
            page.push_str("</b><small>");
            page.push_str(&esc(&hit.source));
            page.push_str("</small></span><span class=when>");
            page.push_str(&esc(&hit.wall_start));
            page.push_str("</span></li>");
        }
        page.push_str("</ul>");
        return;
    }
    if view.inspected {
        page.push_str("<p class=line>Start a session to write the journal.</p>");
        return;
    }
    page.push_str("<ul class=glance id=samples>");
    sample(page, true, "Tab: fatfish owner contracts", "Chrome", "2m");
    sample(page, false, "Meeting notes — boarding", "Notes", "11m");
    sample(page, true, "PR #57 sparse session shell", "Chrome", "28m");
    page.push_str("</ul><p class=line>Sample rows — not journal evidence.</p>");
}

fn journal_body(view: &View<'_>, page: &mut String) {
    match journal_entry(view) {
        None => {}
        Some((chrome, sample, app, when, title, body)) => {
            page.push_str("<div class=entry>");
            page.push_str("<div class=meta>");
            if chrome {
                page.push_str("<span class=chrome aria-hidden=true></span>");
            } else {
                page.push_str(NOTES);
            }
            page.push_str("<span>");
            page.push_str(&esc(app));
            page.push_str("</span><span>·</span><span>");
            page.push_str(&esc(&when));
            page.push_str("</span>");
            if sample {
                page.push_str("<span class=tag>Sample</span>");
            }
            page.push_str("</div><h2>");
            page.push_str(&esc(&title));
            page.push_str("</h2><p>");
            page.push_str(&esc(&body));
            page.push_str("</p></div>");
        }
    }
}

fn journal_entry(view: &View<'_>) -> Option<(bool, bool, &'static str, String, String, String)> {
    match view.journal_demo {
        JournalDemo::Empty => None,
        JournalDemo::Chrome => Some((
            true,
            true,
            "Chrome",
            "2 minutes ago".into(),
            "Tab: fatfish owner contracts".into(),
            "Inspect hit on the session shell. Open journal from Recent context.".into(),
        )),
        JournalDemo::Notes => Some((
            false,
            true,
            "Notes",
            "11 minutes ago".into(),
            "Meeting notes — boarding".into(),
            "George first boarding ask. Sparse Owner plates; no Kristian wait.".into(),
        )),
        JournalDemo::Live if !view.hits.is_empty() => {
            let hit = &view.hits[0];
            let chrome = hit.source.contains("chrome");
            Some((
                chrome,
                false,
                if chrome { "Chrome" } else { "Notes" },
                hit.wall_start.clone(),
                hit.text.as_str().to_owned(),
                hit.source.clone(),
            ))
        }
        JournalDemo::Live if view.inspected => None,
        JournalDemo::Live => Some((
            true,
            true,
            "Chrome",
            "2 minutes ago".into(),
            "Tab: fatfish owner contracts".into(),
            "Inspect hit on the session shell. Open journal from Recent context.".into(),
        )),
    }
}

fn sources_body(enrolled: bool, source: &str, page: &mut String) {
    if !enrolled {
        page.push_str("<p class=line>Enroll Notes to begin a session.</p>");
        return;
    }
    page.push_str("<div class=src>");
    page.push_str(NOTES);
    page.push_str("<span>");
    page.push_str(&esc(source));
    page.push_str("<small>Enrolled</small></span></div>");
    page.push_str("<div class=\"src dim\">");
    page.push_str("<span class=chrome aria-hidden=true></span>");
    page.push_str("<span>Chrome<small>Design only · not granted</small></span></div>");
}

fn sample(page: &mut String, chrome: bool, blurb: &str, app: &str, when: &str) {
    page.push_str("<li>");
    if chrome {
        page.push_str("<span class=chrome aria-hidden=true></span>");
    } else {
        page.push_str(NOTES);
    }
    page.push_str("<span class=who><b>");
    page.push_str(&esc(blurb));
    page.push_str("</b><small>");
    page.push_str(app);
    page.push_str(" · Sample</small></span><span class=when>");
    page.push_str(when);
    page.push_str("</span></li>");
}

fn chip(page: &mut String, tone: Tone, label: &str) {
    page.push_str("<span class=\"chip ");
    page.push_str(match tone {
        Tone::Ok => "ok",
        Tone::Warn => "warn",
        Tone::Danger => "danger",
        Tone::Muted => "muted",
    });
    page.push_str("\"><i></i><span id=badge>");
    page.push_str(&esc(label));
    page.push_str("</span></span>");
}

fn action(page: &mut String, href: &str, label: &str, enabled: bool, class: &str) {
    if enabled {
        page.push_str("<form method=post action=\"");
        page.push_str(href);
        page.push_str("\">");
    }
    page.push_str("<button type=submit");
    if !class.is_empty() {
        page.push_str(" class=");
        page.push_str(class);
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
                let body = page(session, route, query);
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
        super::install::render(super::install::phase(query))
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
        let arg = if route == "/record" {
            form_q(query)
        } else if route == "/journal" {
            form_arg(query)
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
    ) {
        let arg = if route == "/journal" {
            form_arg(query)
        } else {
            String::new()
        };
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

fn form_q(query: &str) -> String {
    query
        .split('&')
        .find_map(|part| part.strip_prefix("q="))
        .map(percent_decode)
        .unwrap_or_else(|| super::CANARY.to_string())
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
}
