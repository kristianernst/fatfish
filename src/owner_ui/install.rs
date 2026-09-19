//! Standalone light Get fatfish page. Demo size until a real DMG exists.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Ready,
    Downloading,
    Done,
}

const CSS: &str = "
:root{--bg:#fff;--plate:#fff;--ink:#111214;--muted:#6b7280;--ok:#1f9d6a;--warn:#b45309;--primary:#111214;--on-primary:#fff;--input:#f3f4f6;--border:#ececec;--shadow:0 18px 40px rgb(15 18 25 / 8%)}
*{box-sizing:border-box}
html,body{margin:0;min-height:100%;background:var(--bg);color:var(--ink);font:15px/22px ui-sans-serif,system-ui,sans-serif}
body{display:flex;flex-direction:column;align-items:center;justify-content:center}
.plate{width:380px;margin:48px 16px;padding:24px 24px 20px;background:var(--plate);border:1px solid var(--border);border-radius:16px;box-shadow:var(--shadow)}
.head{display:flex;justify-content:space-between;gap:12px;align-items:flex-start}
h1{margin:0;font:600 18px/24px inherit;letter-spacing:-.02em}
.chip{display:inline-flex;align-items:center;gap:6px;border-radius:999px;padding:4px 10px;font:600 11px/16px inherit;white-space:nowrap}
.chip i{width:6px;height:6px;border-radius:50%;background:currentColor}
.chip.muted{background:var(--input);color:var(--muted)}
.chip.ok{background:color-mix(in srgb,var(--ok) 15%,transparent);color:var(--ok)}
.chip.warn{background:color-mix(in srgb,var(--warn) 15%,transparent);color:var(--warn)}
.line{margin:12px 0 0;color:var(--muted);font:13px/20px inherit}
.asset{display:flex;align-items:center;gap:12px;margin:20px 0 0;font:600 13px/18px inherit}
.asset small{display:block;margin-top:2px;font:400 12px/16px inherit;color:var(--muted);font-variant-numeric:tabular-nums}
.mark{width:36px;height:36px;border-radius:10px;background:var(--input);color:var(--ink);display:flex;align-items:center;justify-content:center;font:600 12px/16px inherit;flex:none}
.tag{margin-left:6px;color:var(--muted);font:11px/16px inherit}
.actions{display:flex;flex-wrap:wrap;gap:8px;margin:24px 0 0}
form{margin:0}
button{border:0;border-radius:999px;height:36px;padding:0 16px;font:600 12px/16px inherit}
button.primary{background:var(--primary);color:var(--on-primary)}
button:disabled{opacity:.45}
.demo{margin:16px -24px -20px;padding:10px 24px 12px;border-top:1px solid var(--border)}
.demo summary{color:rgb(107 114 128 / 70%);font:11px/16px inherit;cursor:pointer}
.demo .row{display:flex;flex-wrap:wrap;gap:8px 12px;margin-top:8px}
.demo button{height:auto;padding:0;background:none;color:var(--muted);font:11px/16px inherit}
";

pub(crate) fn phase(query: &str) -> Phase {
    match query
        .split('&')
        .find_map(|part| part.strip_prefix("p="))
        .unwrap_or("")
    {
        "downloading" => Phase::Downloading,
        "done" => Phase::Done,
        _ => Phase::Ready,
    }
}

pub(crate) fn render(phase: Phase) -> String {
    let (badge, tone, line, action, step) = match phase {
        Phase::Ready => (
            "Mac",
            "muted",
            "Early private build. Web DMG, like Goldfish.",
            "Download DMG",
            Some("downloading"),
        ),
        Phase::Downloading => (
            "Downloading…",
            "warn",
            "Requested — fetching fatfish.dmg.",
            "Downloading…",
            None,
        ),
        Phase::Done => (
            "Ready",
            "ok",
            "DMG on disk. Open once if Gatekeeper warns.",
            "Open Owner",
            None,
        ),
    };
    let mut page = String::from(
        "<!DOCTYPE html><html lang=en><head><meta charset=utf-8><title>Get fatfish</title><style>",
    );
    page.push_str(CSS);
    page.push_str("</style></head><body><div class=plate>");
    page.push_str("<div class=head><h1 id=title>Get fatfish</h1><span class=\"chip ");
    page.push_str(tone);
    page.push_str("\"><i></i><span id=badge>");
    page.push_str(badge);
    page.push_str("</span></span></div><p class=line>");
    page.push_str(line);
    page.push_str("</p><div class=asset><span class=mark aria-hidden=true>ff</span><span>fatfish.dmg<small>~42 MB<span class=tag>Demo</span> · Personal Team<span class=tag>Demo</span></small></span></div>");
    page.push_str("<div class=actions>");
    if matches!(phase, Phase::Downloading) {
        page.push_str("<button type=submit class=primary disabled>");
        page.push_str(action);
        page.push_str("</button>");
    } else {
        page.push_str("<form method=get action=\"");
        page.push_str(if matches!(phase, Phase::Done) {
            "/"
        } else {
            "/get"
        });
        page.push_str("\">");
        if let Some(step) = step {
            page.push_str("<input type=hidden name=p value=");
            page.push_str(step);
            page.push('>');
        }
        page.push_str("<button type=submit class=primary>");
        page.push_str(action);
        page.push_str("</button></form>");
    }
    page.push_str("</div>");
    page.push_str("<details class=demo><summary>Demo</summary><div class=row>");
    for (step, label) in [
        (None, "Ready"),
        (Some("downloading"), "Downloading…"),
        (Some("done"), "Done"),
    ] {
        page.push_str("<form method=get action=/get>");
        if let Some(step) = step {
            page.push_str("<input type=hidden name=p value=");
            page.push_str(step);
            page.push('>');
        }
        page.push_str("<button>");
        page.push_str(label);
        page.push_str("</button></form>");
    }
    page.push_str("</div></details>");
    page.push_str("<span hidden id=surface>get</span><span hidden id=phase>");
    page.push_str(match phase {
        Phase::Ready => "ready",
        Phase::Downloading => "downloading",
        Phase::Done => "done",
    });
    page.push_str("</span></div></body></html>");
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_fatfish_is_light_web_dmg_and_demo_tagged() {
        assert_eq!(phase(""), Phase::Ready);
        assert_eq!(phase("p=downloading"), Phase::Downloading);
        assert_eq!(phase("p=done"), Phase::Done);
        assert_eq!(phase("p=store"), Phase::Ready);

        let ready = render(Phase::Ready);
        assert!(ready.contains("id=title>Get fatfish"));
        assert!(ready.contains("id=surface>get"));
        assert!(ready.contains("id=phase>ready"));
        assert!(ready.contains("id=badge>Mac"));
        assert!(ready.contains("Early private build. Web DMG, like Goldfish."));
        assert!(ready.contains("fatfish.dmg"));
        assert!(ready.contains("~42 MB"));
        assert!(ready.contains("Personal Team"));
        assert!(ready.contains("Demo"));
        assert!(ready.contains("Download DMG"));
        assert!(ready.contains("action=\"/get\""));
        assert!(ready.contains("name=p value=downloading"));
        assert!(ready.contains("--bg:#fff"));
        assert!(!ready.contains("App Store"));
        assert!(!ready.contains("--bg:#0c0d10"));

        let downloading = render(Phase::Downloading);
        assert!(downloading.contains("id=phase>downloading"));
        assert!(downloading.contains("id=badge>Downloading…"));
        assert!(downloading.contains("Requested — fetching fatfish.dmg."));
        assert!(downloading.contains("disabled"));

        let done = render(Phase::Done);
        assert!(done.contains("id=phase>done"));
        assert!(done.contains("id=badge>Ready"));
        assert!(done.contains("DMG on disk. Open once if Gatekeeper warns."));
        assert!(done.contains("Open Owner"));
        assert!(done.contains("action=\"/\""));
        assert!(!done.contains("App Store"));

        if let Ok(out) = std::env::var("FATFISH_OWNER_UI_HTML") {
            let out = std::path::PathBuf::from(out);
            let _ = std::fs::create_dir_all(&out);
            let _ = std::fs::write(out.join("15-get-ready.html"), ready);
            let _ = std::fs::write(out.join("16-get-downloading.html"), downloading);
            let _ = std::fs::write(out.join("17-get-done.html"), done);
        }
    }
}
