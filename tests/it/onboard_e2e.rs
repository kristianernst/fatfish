//! Full end-to-end synthetic `/onboard` and `session` CLI rehearsal.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Stdio};
use std::time::{Duration, Instant};

use crate::common::{TempHome, run_command, run_interactive_pty};
use fatfish::onboard::{base64_encode, encode_stripped_png};
use serde_json::{Value, json};

struct CliHome(TempHome);

impl CliHome {
    fn new(name: &str) -> Self {
        Self(TempHome::new(&format!("onboard-e2e-{name}")))
    }

    fn home_dir(&self) -> PathBuf {
        self.0.join("fatfish")
    }

    fn run(&self, args: &[&str], stdin: &str) -> (i32, String, String) {
        let mut cmd = self.0.command();
        cmd.arg("--home").arg(self.home_dir()).args(args);
        let r = run_command(cmd, stdin, false);
        (r.code, r.out, r.err)
    }

    /// Runs `fatfish` attached to a real interactive PTY (with `setsid` + controlling `/dev/tty`)
    /// so TTY-gated human commands (`session start`, `onboard confirm`, `onboard discard`) are
    /// exercised through the genuine production path with zero bypass flags.
    fn run_in_tty(&self, args: &[&str], tty_input: &str) -> (i32, String) {
        let mut cmd = self.0.command();
        cmd.arg("--home").arg(self.home_dir()).args(args);
        run_interactive_pty(cmd, tty_input)
    }
}

fn last_json_line(raw: &str) -> Value {
    for line in raw.lines().rev() {
        let t = line.trim();
        if t.starts_with('{')
            && t.ends_with('}')
            && let Ok(v) = serde_json::from_str::<Value>(t)
        {
            return v;
        }
    }
    panic!("no JSON object found in output: {raw:?}");
}

fn synthetic_png_b64(seed: u8) -> String {
    let (w, h) = (96u32, 64u32);
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) as usize) * 4;
            rgba[off] = ((x as u16 * 5 + u16::from(seed) * 37) & 0xff) as u8;
            rgba[off + 1] = ((y as u16 * 9 + u16::from(seed) * 19) & 0xff) as u8;
            rgba[off + 2] = (seed.wrapping_mul(41)) ^ ((x ^ y) as u8);
            rgba[off + 3] = 255;
        }
    }
    let png = encode_stripped_png(&rgba, w, h).unwrap();
    base64_encode(&png)
}

#[test]
fn full_synthetic_onboard_cli_e2e_rehearsal() {
    let home = CliHome::new("rehearsal");

    // 0. Init journal, enable `notes` consent, and test bounded `fatfish session start|status|stop`.
    let (code, _, err) = home.run(&["init", "--json"], "");
    assert_eq!(code, 0, "{err}");

    let (code, _, err) = home.run(&["source", "enable", "notes"], "");
    assert_eq!(code, 0, "{err}");

    // Non-TTY `session start` MUST be refused (agents cannot unilaterally start capture sessions).
    let (code, out, _) = home.run(&["session", "start", "--duration", "45m", "--json"], "");
    assert_eq!(code, 1, "Piped non-TTY session start must be refused");
    let refused: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(refused["code"], "tty_required");

    // In a real human TTY: duration > 2h fails with exit 64.
    let (code, _) = home.run_in_tty(&["session", "start", "--duration", "3h", "--json"], "");
    assert_eq!(code, 64, "Duration > 2h must fail with exit 64");

    let (code, out) = home.run_in_tty(
        &[
            "session",
            "start",
            "--duration",
            "45m",
            "--allow-apps",
            "Cursor,Terminal",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{out}");
    let sess = last_json_line(&out);
    assert_eq!(sess["active"], true);
    assert_eq!(sess["duration_secs"], 2700);

    let (code, out, _) = home.run(&["session", "status", "--json"], "");
    assert_eq!(code, 0);
    let st: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(st["active"], true);

    let (code, _, _) = home.run(&["session", "stop", "--json"], "");
    assert_eq!(code, 0);

    // 1. `fatfish onboard start` -> creates sibling hot.db and emits initial guess.
    let (code, out, err) = home.run(
        &[
            "onboard",
            "start",
            "--slug",
            "auth-walkthrough",
            "--mode",
            "walkthrough",
            "--repo",
            home.0.to_str().unwrap(),
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let started: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(started["slug"], "auth-walkthrough");
    assert_eq!(started["status"], "waiting_for_person");
    let session_uuid = started["session_uuid"].as_str().unwrap().to_owned();
    let sibling_dir = home.0.join("fatfish-onboard").join(&session_uuid);
    assert!(sibling_dir.join("hot.db").exists());
    assert!(sibling_dir.join("salt.bin").exists());

    // `onboard record` MUST refuse when no active bounded session exists!
    let (code, out, _) = home.run(
        &[
            "onboard",
            "record",
            "--slug",
            "auth-walkthrough",
            "--holdback-ms",
            "0",
            "--json",
        ],
        "{\"type\":\"stop\"}\n",
    );
    assert_eq!(code, 1, "Record without active bounded session must fail");
    let rec_refused: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(rec_refused["code"], "session_not_active");

    // Human starts bounded session in TTY (allowing Cursor & Terminal only).
    let (code, out) = home.run_in_tty(
        &[
            "session",
            "start",
            "--duration",
            "30m",
            "--allow-apps",
            "Cursor,Terminal",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{out}");

    // 2. Piped `fatfish onboard record`: frames (including 1 disallowed app), click event,
    // rejected keystroke, English+Danish words, stop.
    let f1 = synthetic_png_b64(1);
    let f2 = synthetic_png_b64(2);
    let f3 = synthetic_png_b64(3);
    let f4 = synthetic_png_b64(4);
    let pipe_stream = [
        json!({"type":"frame","ts_ms":900,"trigger":"visual","app":"Slack","window_title":"DM","png_b64":f4,"force_keep":true}),
        json!({"type":"frame","ts_ms":1000,"trigger":"visual","app":"Cursor","window_title":"refresh.rs","png_b64":f1,"ax_diff":"retry_budget: 3","force_keep":true}),
        json!({"type":"transcript_word","start_ms":1100,"end_ms":1400,"word":"look","confidence":0.97}),
        json!({"type":"transcript_word","start_ms":1450,"end_ms":1800,"word":"here","confidence":0.97}),
        json!({"type":"frame","ts_ms":1600,"trigger":"click","app":"Cursor","window_title":"refresh.rs","cursor_x":40,"cursor_y":30,"png_b64":f2,"ax_diff":"Run test clicked","force_keep":true}),
        json!({"type":"event","ts_ms":1600,"kind":"click","app":"Cursor","x":40,"y":30}),
        json!({"type":"event","ts_ms":1700,"kind":"keydown","app":"Cursor","detail":{"key":"s"}}),
        json!({"type":"frame","ts_ms":25000,"trigger":"visual","app":"Terminal","window_title":"cargo test","png_b64":f3,"ax_diff":"thread refresh_rotates panicked","force_keep":true}),
        json!({"type":"transcript_word","start_ms":25500,"end_ms":26000,"word":"se","confidence":0.92}),
        json!({"type":"transcript_word","start_ms":26050,"end_ms":26400,"word":"her","confidence":0.92}),
        json!({"type":"stop","ts_ms":30000}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");

    let (code, out, err) = home.run(
        &[
            "onboard",
            "record",
            "--slug",
            "auth-walkthrough",
            "--holdback-ms",
            "0",
            "--json",
        ],
        &pipe_stream,
    );
    assert_eq!(code, 0, "{err}");
    let rec: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(rec["stats"]["keystroke_rejects"], 1);
    assert_eq!(
        rec["stats"]["paused_drops"], 1,
        "Disallowed app Slack must be dropped"
    );
    assert!(rec["stats"]["frames_accepted"].as_u64().unwrap() >= 3);

    // 3. `poll`, `say`, `scenes`, `scene 1`, `transcript`, `frames`, `frame --export`, `note`, `pin`.
    let (code, out, err) = home.run(
        &[
            "onboard",
            "poll",
            "--slug",
            "auth-walkthrough",
            "--after-seq",
            "0",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let polled: Value = serde_json::from_str(out.trim()).unwrap();
    assert!(polled["frames"].as_array().unwrap().len() >= 3);

    let (code, _, err) = home.run(
        &[
            "onboard",
            "say",
            "--slug",
            "auth-walkthrough",
            "--role",
            "agent",
            "Keep ManualClock?",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");

    // Human turn over --stdin (avoids argv exposure) succeeds and rejects secrets.
    let (code, out, err) = home.run(
        &[
            "onboard",
            "say",
            "--slug",
            "auth-walkthrough",
            "--role",
            "human",
            "--stdin",
            "--json",
        ],
        "Yes, keep ManualClock for deterministic tests.",
    );
    assert_eq!(code, 0, "{err}");
    let said: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(said["role"], "human");

    let (code, out, _) = home.run(
        &[
            "onboard",
            "say",
            "--slug",
            "auth-walkthrough",
            "--role",
            "human",
            "--stdin",
            "--json",
        ],
        "sk-ant-api03-SECRETTOKEN1234567890abcdef",
    );
    assert_ne!(code, 0);
    let refused: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(refused["code"], "secret_detected");

    let (code, out, err) = home.run(
        &["onboard", "scenes", "--slug", "auth-walkthrough", "--json"],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let scenes: Value = serde_json::from_str(out.trim()).unwrap();
    assert!(!scenes["scenes"].as_array().unwrap().is_empty());

    let (code, out, err) = home.run(
        &[
            "onboard",
            "frame",
            "--slug",
            "auth-walkthrough",
            "1",
            "--export",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let fr: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(fr["agent_cited"], true);
    let exported_hot = PathBuf::from(fr["exported_path"].as_str().unwrap());
    assert!(exported_hot.exists());

    let (code, _, err) = home.run(
        &[
            "onboard",
            "pin",
            "--slug",
            "auth-walkthrough",
            "--frame",
            "2",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");

    let (code, _, err) = home.run(
        &[
            "onboard",
            "note",
            "--slug",
            "auth-walkthrough",
            "--scene",
            "1",
            "Replace real clock sleep with ManualClock in refresh.rs.",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");

    // 4. Write Task Brief v1 via `brief --stdin`.
    let brief_md = "\
## Goal
Eliminate flaky sleep in auth token refresh tests using ManualClock.

## Why
Tests fail intermittently on slow hosts.

## Decisions
Inject ManualClock into refresh_rotates without altering storage format.

## Constraints
Do not touch session token wire format.

## Open questions
None remaining after walkthrough.

## Anchors
- repo:auth-service
- file:src/auth/refresh.rs
- app:Cursor
- host:auth.internal.test
";
    let (code, out, err) = home.run(
        &[
            "onboard",
            "brief",
            "--slug",
            "auth-walkthrough",
            "--stdin",
            "--json",
        ],
        brief_md,
    );
    assert_eq!(code, 0, "{err}");
    let br: Value = serde_json::from_str(out.trim()).unwrap();
    assert!(br["anchors"].as_array().unwrap().len() >= 4);

    // 5. Preview via `finish`, verify piped `confirm` WITHOUT TTY is REFUSED!
    let (code, out, err) = home.run(
        &["onboard", "finish", "--slug", "auth-walkthrough", "--json"],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let fin: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(fin["status"], "ready_for_confirm");
    let expected = fin["brief_sha256"].as_str().unwrap();
    assert_eq!(expected.len(), 64);
    assert_eq!(br["brief_sha256"], expected);
    assert!(
        fin["confirm_command"]
            .as_str()
            .unwrap()
            .contains(&session_uuid)
    );

    let (code, out, _) = home.run(
        &["onboard", "confirm", "--slug", "auth-walkthrough", "--json"],
        "",
    );
    assert_eq!(code, 1, "Unattended piped confirm MUST be refused");
    let refused: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(refused["code"], "tty_required");

    // 6. Confirm via real interactive human PTY prompt -> atomic commit + immediate crypto-shred!
    let (code, out) = home.run_in_tty(
        &[
            "onboard",
            "confirm",
            "--slug",
            "auth-walkthrough",
            "--session-id",
            &session_uuid,
            "--expect-sha256",
            expected,
            "--json",
        ],
        "yes\n",
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Eliminate flaky sleep in auth token refresh tests"),
        "{out}"
    );
    assert!(!out.contains("Replace real clock sleep with ManualClock in refresh.rs."));
    let conf = last_json_line(&out);
    assert_eq!(conf["receipt"]["hot_shredded"], true);
    let poll = |id| {
        home.run(
            &[
                "onboard",
                "poll",
                "--turns-only",
                "--session-id",
                id,
                "--slug",
                "auth-walkthrough",
                "--json",
            ],
            "",
        )
    };
    assert_eq!(
        last_json_line(&poll(&session_uuid).1)["status"],
        "committed"
    );
    assert_eq!(
        last_json_line(&poll("12345678-0000-4000-8000-000000000033").1)["code"],
        "not_found"
    );
    let brief_id = conf["receipt"]["brief_item_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        !sibling_dir.exists(),
        "Hot session dir must be crypto-shredded"
    );
    assert!(
        !exported_hot.exists(),
        "Hot view PNG must be removed on shred"
    );

    // 7. `fatfish context` surfaces brief via terms AND via 1-hop anchor hit (`auth.internal.test`)!
    let (code, ctx_out, err) = home.run(&["context", "auth.internal.test"], "");
    assert_eq!(code, 0, "{err}");
    assert!(
        ctx_out.contains("[note onboard:auth-walkthrough]"),
        "1-hop anchor query must surface parent onboard brief: {ctx_out}"
    );

    // 8. `fatfish onboard show auth-walkthrough --with-images` exports surviving 1568 px PNGs!
    let (code, show_out, err) = home.run(
        &[
            "onboard",
            "show",
            "auth-walkthrough",
            "--with-images",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let shown: Value = serde_json::from_str(show_out.trim()).unwrap();
    let imgs = shown["session"]["exported_images"].as_array().unwrap();
    assert!(!imgs.is_empty());
    let cold_view = PathBuf::from(imgs[0]["path"].as_str().unwrap());
    assert!(cold_view.exists());

    // 9. `fatfish forget --id <brief_id>` cascades cleanly to ALL child scenes/frames + deletes view PNG!
    let (code, _, err) = home.run(&["forget", "--id", &brief_id, "--json"], "");
    assert_eq!(code, 0, "{err}");
    assert!(
        !cold_view.exists(),
        "Cold view PNG must be cleaned on forget"
    );

    let (code, recent_after, err) = home.run(&["recent", "--json"], "");
    assert_eq!(code, 0, "{err}");
    assert!(
        !recent_after.contains("onboard:auth-walkthrough"),
        "Forgetting brief_id must cascade to all child onboard observations: {recent_after}"
    );

    let (code, _, _) = home.run(&["onboard", "show", "auth-walkthrough", "--json"], "");
    assert_eq!(code, 1, "Forgotten onboard session must no longer exist");
}

#[test]
fn onboard_view_ttl_sweeps_per_file_on_status_recent_and_show() {
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    let home = CliHome::new("view-ttl");
    let (code, _, err) = home.run(&["init", "--json"], "");
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = home.run(&["source", "enable", "notes"], "");
    assert_eq!(code, 0, "{err}");

    let (code, out, err) = home.run(
        &[
            "onboard",
            "start",
            "--slug",
            "ttl-check",
            "--mode",
            "walkthrough",
            "--repo",
            home.0.to_str().unwrap(),
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let started: Value = serde_json::from_str(out.trim()).unwrap();
    let session_uuid = started["session_uuid"].as_str().unwrap().to_owned();

    let (code, out) = home.run_in_tty(&["session", "start", "--duration", "15m", "--json"], "");
    assert_eq!(code, 0, "{out}");

    let f1 = synthetic_png_b64(10);
    let f2 = synthetic_png_b64(20);
    let pipe_stream = [
        json!({"type":"frame","ts_ms":1000,"trigger":"visual","app":"Cursor","window_title":"a.rs","png_b64":f1,"force_keep":true}),
        json!({"type":"frame","ts_ms":5000,"trigger":"click","app":"Cursor","window_title":"b.rs","cursor_x":10,"cursor_y":10,"png_b64":f2,"force_keep":true}),
        json!({"type":"stop","ts_ms":10000}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (code, _, err) = home.run(
        &[
            "onboard",
            "record",
            "--slug",
            "ttl-check",
            "--holdback-ms",
            "0",
            "--json",
        ],
        &pipe_stream,
    );
    assert_eq!(code, 0, "{err}");

    let brief_md = "\
## Goal
Verify 15m TTL enforcement for exported onboard screenshots.

## Why
Plaintext PNG views must not outlive their TTL.

## Decisions
Sweep stale views across common commands and onboard show.

## Constraints
Keep fresh views intact.

## Open questions
None.

## Anchors
- repo:ttl-check
";
    let (code, _, err) = home.run(
        &[
            "onboard",
            "brief",
            "--slug",
            "ttl-check",
            "--stdin",
            "--json",
        ],
        brief_md,
    );
    assert_eq!(code, 0, "{err}");

    let (code, out) = home.run_in_tty(
        &["onboard", "confirm", "--slug", "ttl-check", "--json"],
        "yes\n",
    );
    assert_eq!(code, 0, "{out}");

    // Text output prints the TTL alongside exported paths.
    let (code, text_out) = home.run_in_tty(&["onboard", "show", "ttl-check", "--with-images"], "");
    assert_eq!(code, 0, "{text_out}");
    assert!(
        text_out.contains("(expires in 15m)"),
        "show --with-images must print TTL next to paths: {text_out}"
    );

    // JSON output reports view_ttl_secs and returns exported paths.
    let (code, show_out, err) = home.run(
        &["onboard", "show", "ttl-check", "--with-images", "--json"],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let shown: Value = serde_json::from_str(show_out.trim()).unwrap();
    assert_eq!(shown["view_ttl_secs"], 900);
    let imgs = shown["session"]["exported_images"].as_array().unwrap();
    assert!(imgs.len() >= 2, "expected at least 2 exported images");
    let p0 = PathBuf::from(imgs[0]["path"].as_str().unwrap());
    let p1 = PathBuf::from(imgs[1]["path"].as_str().unwrap());
    assert!(p0.exists() && p1.exists());
    let session_view_dir = home
        .0
        .join("fatfish-onboard")
        .join("views")
        .join(&session_uuid);
    assert!(session_view_dir.is_dir());

    // Backdate ONLY the first file past 15m while keeping the second file (and folder) fresh.
    let stale_time = SystemTime::now() - Duration::from_secs(20 * 60);
    File::options()
        .write(true)
        .open(&p0)
        .unwrap()
        .set_modified(stale_time)
        .unwrap();

    // Common command (`status`) sweeps the stale file while keeping the fresh sibling.
    let (code, _, err) = home.run(&["status", "--json"], "");
    assert_eq!(code, 0, "{err}");
    assert!(!p0.exists(), "stale exported PNG must be swept by `status`");
    assert!(p1.exists(), "fresh sibling PNG must remain after `status`");
    assert!(session_view_dir.is_dir());

    // Backdate the remaining file too; `onboard show` (without --with-images) must sweep it
    // and remove the now-empty session folder.
    File::options()
        .write(true)
        .open(&p1)
        .unwrap()
        .set_modified(stale_time)
        .unwrap();
    let (code, _, err) = home.run(&["onboard", "show", "ttl-check", "--json"], "");
    assert_eq!(code, 0, "{err}");
    assert!(
        !p1.exists(),
        "stale exported PNG must be swept by `onboard show`"
    );
    assert!(
        !session_view_dir.exists(),
        "empty session view directory must be removed once all files expire"
    );

    // Re-export, backdate, and verify `recent` also sweeps stale views.
    let (code, show_out, err) = home.run(
        &["onboard", "show", "ttl-check", "--with-images", "--json"],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let shown: Value = serde_json::from_str(show_out.trim()).unwrap();
    for img in shown["session"]["exported_images"].as_array().unwrap() {
        let p = PathBuf::from(img["path"].as_str().unwrap());
        File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(stale_time)
            .unwrap();
    }
    let (code, _, err) = home.run(&["recent", "--json"], "");
    assert_eq!(code, 0, "{err}");
    assert!(
        !session_view_dir.exists(),
        "`recent` must sweep all stale exported PNGs and remove empty session dir"
    );
}

#[test]
fn finish_honors_hold_24h_and_session_stop_clears_corrupt_state() {
    let home = CliHome::new("hold-corrupt");
    let (code, _, err) = home.run(&["init", "--json"], "");
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = home.run(&["source", "enable", "notes"], "");
    assert_eq!(code, 0, "{err}");

    // 1. Corrupt session-state.json is recovered cleanly by `session stop`.
    let onboard_dir = home.0.join("fatfish-onboard");
    std::fs::create_dir_all(&onboard_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&onboard_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let state_path = onboard_dir.join("session-state.json");
    std::fs::write(&state_path, b"{truncated").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&state_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let (code, _, err) = home.run(&["session", "stop", "--json"], "");
    assert_eq!(code, 0, "session stop must clear corrupt state: {err}");
    assert!(!state_path.exists());
    let (code, out, err) = home.run(&["session", "status", "--json"], "");
    assert_eq!(code, 0, "{err}");
    let st: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(st["active"], false);

    // 2. `onboard finish --hold 24h` persists hold_until_ms so subsequent `confirm` holds hot store.
    let (code, out, err) = home.run(
        &[
            "onboard",
            "start",
            "--slug",
            "hold-test",
            "--mode",
            "walkthrough",
            "--repo",
            home.0.to_str().unwrap(),
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let started: Value = serde_json::from_str(out.trim()).unwrap();
    let session_uuid = started["session_uuid"].as_str().unwrap().to_owned();

    let (code, out) = home.run_in_tty(&["session", "start", "--duration", "15m", "--json"], "");
    assert_eq!(code, 0, "{out}");

    let f1 = synthetic_png_b64(31);
    let pipe_stream = [
        json!({"type":"frame","ts_ms":1000,"trigger":"visual","app":"Cursor","window_title":"hold.rs","png_b64":f1,"force_keep":true}),
        json!({"type":"stop","ts_ms":2000}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (code, _, err) = home.run(
        &[
            "onboard",
            "record",
            "--slug",
            "hold-test",
            "--holdback-ms",
            "0",
            "--json",
        ],
        &pipe_stream,
    );
    assert_eq!(code, 0, "{err}");

    let brief_md = "\
## Goal
Verify finish --hold 24h is preserved by confirm.

## Why
Users explicitly requesting a 24h hold must not lose hot.db on confirm.

## Decisions
Persist hold_until_ms during finish and commit atomically with committed status.

## Constraints
None.

## Open questions
None.

## Anchors
- repo:hold-test
";
    let (code, _, err) = home.run(
        &[
            "onboard",
            "brief",
            "--slug",
            "hold-test",
            "--stdin",
            "--json",
        ],
        brief_md,
    );
    assert_eq!(code, 0, "{err}");

    let (code, out, err) = home.run(
        &[
            "onboard",
            "finish",
            "--slug",
            "hold-test",
            "--hold",
            "24h",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let fin: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(fin["hold_24h"], true);
    // A delayed second stop must not erase the proposal waiting for the person.
    let stop = home.run(&["onboard", "stop", "--slug", "hold-test", "--json"], "");
    assert_eq!(last_json_line(&stop.1)["status"], "ready_for_confirm");
    let poll = home.run(
        &[
            "onboard",
            "poll",
            "--slug",
            "hold-test",
            "--turns-only",
            "--json",
        ],
        "",
    );
    assert_eq!(last_json_line(&poll.1)["proposal"], brief_md.trim());

    let (code, out) = home.run_in_tty(
        &["onboard", "confirm", "--slug", "hold-test", "--json"],
        "yes\n",
    );
    assert_eq!(code, 0, "{out}");
    let conf = last_json_line(&out);
    assert_eq!(conf["receipt"]["hot_shredded"], false);
    assert!(conf["receipt"]["hold_until_ms"].as_i64().is_some());
    assert!(
        onboard_dir.join(&session_uuid).join("hot.db").exists(),
        "hot.db must remain held 24h when requested via `finish --hold 24h`"
    );

    // 3. Negative --holdback-ms must exit 64 instead of silently clamping.
    let (code, _, _) = home.run(
        &[
            "onboard",
            "record",
            "--slug",
            "hold-test",
            "--holdback-ms",
            "-5",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 64);
}

#[test]
fn onboard_keyframe_ocr_e2e_inspect_secret_drop_and_compact() {
    let home = CliHome::new("ocr-e2e");
    let (code, _, err) = home.run(&["init", "--json"], "");
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = home.run(&["source", "enable", "notes"], "");
    assert_eq!(code, 0, "{err}");

    let (code, _, err) = home.run(
        &[
            "onboard",
            "start",
            "--slug",
            "ocr-checkout",
            "--mode",
            "walkthrough",
            "--repo",
            home.0.to_str().unwrap(),
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");

    let (code, out) = home.run_in_tty(&["session", "start", "--duration", "15m", "--json"], "");
    assert_eq!(code, 0, "{out}");

    let f1 = synthetic_png_b64(41);
    let f2 = synthetic_png_b64(82);
    let f3 = synthetic_png_b64(123);
    let f4 = synthetic_png_b64(164);
    let pipe_stream = [
        // Clean keyframe with visible screen text + icon-glyph junk.
        json!({
            "type": "frame",
            "ts_ms": 1_000,
            "trigger": "click",
            "app": "Figma",
            "bundle": "com.figma.Desktop",
            "window_title": "Checkout Spec",
            "png_b64": f1,
            "ocr_text": "8Z:tL\nD B <>\nKeep Apple Pay above the card form\nExpress wallet badge #1E2430",
            "force_keep": true,
            "user_pinned": true,
        }),
        // Keyframe whose ONLY secret is wrapped across lines in `ocr_text` -> ENTIRE frame dropped!
        // Placed cleanly outside the 2 s taint window of the clean frames so those test OCR folding.
        json!({
            "type": "frame",
            "ts_ms": 10_000,
            "trigger": "click",
            "app": "Terminal",
            "bundle": "com.apple.Terminal",
            "window_title": "deploy-logs",
            "png_b64": f2,
            "ocr_text": "API key\nsk-proj-AbCdEf\nGhIjKlMnOpQrStUvWx012345",
            "force_keep": true,
        }),
        // Frame with junk-only `ocr_text` -> no empty `## Visible screen text` heading, no `ocr_text` in frames --json.
        json!({
            "type": "frame",
            "ts_ms": 20_000,
            "trigger": "visual",
            "app": "Cursor",
            "bundle": "com.todesktop.230313mzl4w4u92",
            "window_title": "junk.rs",
            "png_b64": f3,
            "ocr_text": "8Z:tL\nD B <>",
            "force_keep": false,
        }),
        // Frame without `ocr_text` -> backward compatible.
        json!({
            "type": "frame",
            "ts_ms": 25_000,
            "trigger": "visual",
            "app": "Cursor",
            "bundle": "com.todesktop.230313mzl4w4u92",
            "window_title": "plain.rs",
            "png_b64": f4,
            "force_keep": false,
        }),
        json!({"type": "stop", "ts_ms": 30_000}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");

    let (code, out, err) = home.run(
        &[
            "onboard",
            "record",
            "--slug",
            "ocr-checkout",
            "--holdback-ms",
            "0",
            "--json",
        ],
        &pipe_stream,
    );
    assert_eq!(code, 0, "{err}");
    let rec: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(rec["stats"]["secret_drops"], 1);
    assert_eq!(rec["stats"]["frames_accepted"], 3);

    // `fatfish onboard frames --slug ocr-checkout --json` exposes `ocr_text` on OCR keyframes
    // and leaves junk-only / non-OCR frames clean with no empty heading.
    let (code, out, err) = home.run(
        &["onboard", "frames", "--slug", "ocr-checkout", "--json"],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let inspected: Value = serde_json::from_str(out.trim()).unwrap();
    let frames = inspected["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 3);
    assert!(
        frames.iter().all(|f| f["window_title"] != "deploy-logs"),
        "secret OCR frame must never appear in frames --json: {frames:?}"
    );

    let figma = frames
        .iter()
        .find(|f| f["window_title"] == "Checkout Spec")
        .unwrap();
    assert_eq!(
        figma["ocr_text"],
        "Keep Apple Pay above the card form\nExpress wallet badge #1E2430"
    );
    assert_eq!(
        figma["ax_diff"],
        "## Visible screen text\nKeep Apple Pay above the card form\nExpress wallet badge #1E2430"
    );

    let junk = frames
        .iter()
        .find(|f| f["window_title"] == "junk.rs")
        .unwrap();
    assert!(junk["ocr_text"].is_null());
    assert_eq!(junk["ax_diff"], "");

    let plain = frames
        .iter()
        .find(|f| f["window_title"] == "plain.rs")
        .unwrap();
    assert!(plain["ocr_text"].is_null());
    assert_eq!(plain["ax_diff"], "");

    // Write brief, confirm via PTY, and verify compacted keyframe OCR is recallable via `fatfish context`.
    let brief_md = "\
## Goal
Keep Apple Pay button order intact in checkout.

## Why
Design spec calls out express wallet placement.

## Decisions
Preserve button hierarchy.

## Constraints
Do not touch card input tokenization.

## Open questions
None.

## Anchors
- repo:checkout
- app:Figma
";
    let (code, _, err) = home.run(
        &[
            "onboard",
            "brief",
            "--slug",
            "ocr-checkout",
            "--stdin",
            "--json",
        ],
        brief_md,
    );
    assert_eq!(code, 0, "{err}");

    let (code, out) = home.run_in_tty(
        &["onboard", "confirm", "--slug", "ocr-checkout", "--json"],
        "yes\n",
    );
    assert_eq!(code, 0, "{out}");
    let conf = last_json_line(&out);
    assert_eq!(conf["receipt"]["hot_shredded"], true);

    let (code, ctx_out, err) = home.run(&["context", "Express wallet badge #1E2430"], "");
    assert_eq!(code, 0, "{err}");
    assert!(
        ctx_out.contains("Express wallet badge #1E2430")
            || ctx_out.contains("[note onboard:ocr-checkout]"),
        "compacted keyframe OCR must be discoverable via fatfish context: {ctx_out}"
    );
}

#[test]
fn desktop_walkthrough_attaches_without_recording_and_reviews_retained_interactions() {
    let home = CliHome::new("desktop");
    assert_eq!(home.run(&["init", "--json"], "").0, 0);
    let start = || {
        let (code, out, err) = home.run(&["onboard", "start", "--slug", "demo", "--json"], "");
        assert_eq!(code, 0, "{err}");
        last_json_line(&out)
    };
    let first = start();
    let id = first["session_uuid"].as_str().unwrap();
    assert_eq!(first["app_link"], format!("fatfish://onboard/demo/{id}"));
    let other = start();
    assert_ne!(other["session_uuid"], id);
    let run = |cmd, flags: &[&str], input| {
        let mut args = vec![
            "onboard",
            cmd,
            "--slug",
            "demo",
            "--session-id",
            id,
            "--json",
        ];
        args.extend_from_slice(flags);
        home.run(&args, input)
    };
    let attached = last_json_line(&run("attach", &[], "").1);
    assert_eq!(attached["session_uuid"], id);
    assert_eq!(attached["initial_guess"], first["initial_guess"]);
    assert_eq!(attached["status"], "waiting_for_person");
    assert_eq!(
        home.run(
            &[
                "onboard",
                "attach",
                "--slug",
                "other",
                "--session-id",
                id,
                "--json"
            ],
            ""
        )
        .0,
        1
    );
    assert_eq!(
        home.run(
            &["onboard", "record", "--desktop", "--slug", "demo", "--json"],
            ""
        )
        .0,
        64
    );
    assert_eq!(run("review", &[], "").0, 1);
    assert_eq!(
        last_json_line(&run("preview", &["--frame", "1"], "").1)["code"],
        "review_unavailable"
    );
    assert_eq!(
        run(
            "say",
            &["--role", "agent", "--stdin"],
            "What should change?"
        )
        .0,
        0
    );
    let poll = last_json_line(&run("poll", &["--turns-only"], "").1);
    assert_eq!(poll["turns"][0]["text"], "What should change?");
    assert!(poll.get("frames").is_none());
    assert_eq!(poll["status"], "waiting_for_person");
    assert_eq!(
        run("record", &[], "").0,
        1,
        "opening a draft must not grant capture"
    );
    // Run the desktop handshake within an existing synthetic bounded session. No GUI prompts.
    let (code, out) = home.run_in_tty(
        &[
            "session",
            "start",
            "--duration",
            "10m",
            "--allow-apps",
            "Design",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{out}");
    let stream = [
        json!({"type":"frame","ts_ms":1000,"trigger":"visual","app":"Design","window_title":"Checkout","png_b64":synthetic_png_b64(1),"force_keep":true,"ocr_text":"Customer checkout\nPay by card"}),
        json!({"type":"event","ts_ms":1900,"kind":"click","app":"Design","window_title":"Checkout","x":25,"y":30,
            "detail":{"role":"AXButton","title":"Continue to payment"}}),
        json!({"type":"frame","ts_ms":2100,"trigger":"click","app":"Design","window_title":"Checkout","png_b64":synthetic_png_b64(2),"force_keep":true,"ocr_text":"Customer checkout\nExpress wallet available"}),
        json!({"type":"transcript_word","start_ms":2050,"end_ms":2400,"word":"here"}),
        json!({"type":"event","ts_ms":2500,"kind":"click","app":"Unshared"}),
        json!({"type":"frame","ts_ms":12000,"trigger":"click","app":"Design","png_b64":synthetic_png_b64(4),"force_keep":true,"ocr_text":"Remove this moment"}),
        json!({"type":"taint","ts_ms":12000,"window_ms":500,"reason":"secure_field"}),
        json!({"type":"stop","ts_ms":13000}),
    ].into_iter().map(|line| line.to_string()).collect::<Vec<_>>().join("\n");
    let (code, out, err) = run("record", &["--desktop"], &stream);
    assert_eq!(code, 0, "{out} {err}");
    let ack: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
    assert_eq!(ack["session_uuid"], id);
    assert!(ack["remaining_secs"].as_u64().unwrap() <= 600);
    assert_eq!(last_json_line(&out)["stats"]["paused_drops"], 1);
    assert_eq!(run("record", &["--desktop"], "").0, 1);
    assert_eq!(run("attach", &[], "").0, 1);
    let (code, out, err) = run("review", &[], "");
    assert_eq!(code, 0, "{err}");
    let review = last_json_line(&out);
    let step = &review["steps"][0];
    assert_eq!(
        step["observation"], "Clicked button “Continue to payment” in Design — Checkout",
        "{out}"
    );
    assert_eq!(step["visible"], "Express wallet available", "{out}");
    assert_eq!(step["spoken"], "here");
    assert!(step["before_frame"].is_number() && step["after_frame"].is_number());
    assert_eq!(
        step["click_point"],
        json!({
            "frame_seq": step["before_frame"], "x":25, "y":30, "width":96, "height":64
        })
    );
    assert!(!out.contains("Unshared") && !out.contains("Remove this moment"));
    let link = first["app_link"].as_str().unwrap();
    let from_link = home.run(&["onboard", "review", link, "--json"], "");
    assert_eq!(last_json_line(&from_link.1), review);
    let note = ["--scene", "1", "--stdin"];
    assert_eq!(run("note", &note, "Compare checkout methods.\n").0, 0);
    assert_eq!(
        last_json_line(&run("notes", &["--scene", "1"], "").1)["notes"][0]["text"],
        "Compare checkout methods."
    );
    assert_eq!(
        run("note", &["--scene", "1", "--stdin", "extra"], "ambiguous").0,
        64
    );
    let seq = step["after_frame"].to_string();
    let preview = last_json_line(&run("preview", &["--frame", &seq], "").1);
    assert_eq!(preview["session_uuid"], id);
    assert_eq!(preview["seq"], step["after_frame"]);
    assert_eq!(preview["ts_ms"], 2100);
    assert_eq!(preview["png"], synthetic_png_b64(2));
    assert!(preview.get("path").is_none());
    assert!(
        last_json_line(&run("frames", &[], "").1)["frames"]
            .as_array()
            .unwrap()
            .iter()
            .all(|frame| frame["agent_cited"] == false && frame["user_pinned"] == false)
    );
    assert_eq!(run("preview", &["--frame", &seq, "--export"], "").0, 64);
    assert_eq!(run("pin", &["--frame", &seq], "").0, 0);
    assert_eq!(
        last_json_line(&run("review", &[], "").1)["pinned_frames"],
        json!([step["after_frame"]])
    );

    // A correction must replace the answer in both the live interview and a
    // fresh link read, without converting observations into confirmed intent.
    assert_eq!(review["summary"]["retained_frames"], 2);
    assert_eq!(review["summary"]["frames_with_ocr"], 2);
    let question = run(
        "say",
        &[
            "--role",
            "agent",
            "--section",
            "done_when",
            "--frame",
            &seq,
            "--stdin",
        ],
        "Which option should come first?",
    );
    assert_eq!(question.0, 0, "{question:?}");
    let question_seq = last_json_line(&question.1)["seq"].to_string();
    let answer = "12345678-4321-4000-8000-012345678901";
    let flags = [
        "--answer-id",
        answer,
        "--section",
        "done_when",
        "--frame",
        &seq,
        "--reply-to",
        &question_seq,
        "--stdin",
    ];
    let first_answer = run("answer", &flags, "Keep the old layout");
    assert_eq!(first_answer.0, 0, "{first_answer:?}");
    let after = last_json_line(&first_answer.1)["seq"].to_string();
    assert_eq!(run("answer", &flags, "Show wallets first").0, 0);
    let changes = last_json_line(&run("poll", &["--turns-only", "--after-seq", &after], "").1);
    assert_eq!(changes["turns"].as_array().unwrap().len(), 1);
    assert_eq!(changes["turns"][0]["answer"]["id"], answer);
    assert_eq!(changes["turns"][0]["answer"]["section"], "done_when");
    assert_eq!(
        changes["turns"][0]["answer"]["frame_seq"],
        step["after_frame"]
    );
    assert_eq!(changes["turns"][0]["text"], "Show wallets first");
    assert_eq!(
        changes["turns"][0]["answer"]["reply_to"].to_string(),
        question_seq
    );
    let queued = last_json_line(&run("poll", &["--turns-only"], "").1);
    assert_eq!(
        queued["turns"][1]["question"]["frame_seq"],
        step["after_frame"]
    );
    assert_eq!(queued["turns"][1]["question"]["section"], "done_when");
    assert_eq!(
        run(
            "answer",
            &[
                "--answer-id",
                answer,
                "--section",
                "goal",
                "--reply-to",
                "9999",
                "--stdin"
            ],
            "Invalid reply"
        )
        .0,
        1
    );
    let plain = home.run_in_tty(&["onboard", "review", link], "");
    assert_eq!(plain.0, 0, "{plain:?}");
    assert!(
        plain.1.contains("Expected result") && plain.1.contains("Show wallets first"),
        "{plain:?}"
    );
    assert!(!plain.1.contains("Keep the old layout"));
    assert_ne!(
        home.run(
            &[
                "onboard",
                "review",
                &format!("{link}?action=record"),
                "--json"
            ],
            ""
        )
        .0,
        0
    );
    let reqs = [
        json!({"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":link}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_item","arguments":{"link":link}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":link.replace("/demo/","/wrong/")}}),
    ].iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
    let (code, out, err) = home.run(&["mcp"], &format!("{reqs}\n"));
    assert_eq!(code, 0, "{err}");
    let replies: Vec<Value> = out
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 3);
    for reply in &replies[..2] {
        assert!(
            reply.to_string().contains("Express wallet available"),
            "{reply}"
        );
        let text = reply.to_string();
        assert!(
            text.contains("Expected result") && text.contains("Show wallets first"),
            "{text}"
        );
        assert!(!text.contains("Remove this moment") && !text.contains("Keep the old layout"));
    }
    assert!(replies[2].get("error").is_some());
    assert!(!out.contains("image/png"));
    let image_request = |args: Value| {
        let req = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_item","arguments":args}});
        let (status, out, err) = home.run(&["mcp"], &format!("{req}\n"));
        assert_eq!(status, 0, "{err}");
        last_json_line(&out)["result"].clone()
    };
    let text_only = image_request(
        json!({"link":link,"uri":null,"id":null,"ids":null,"frame_seq":null,"with_image":null}),
    );
    assert!(
        text_only.to_string().contains("Continue to payment"),
        "{text_only}"
    );
    let requested = json!({"link":link,"uri":null,"id":null,"ids":null,"frame_seq":step["after_frame"],"with_image":true});
    for invalid in [
        json!({"link":link,"frame_seq":step["after_frame"]}),
        json!({"link":link,"with_image":true}),
        json!({"link":link,"with_image":true,"frame_seq":0}),
        json!({"link":link,"with_image":true,"frame_seq":3}),
        json!({"link":link,"with_image":true,"frame_seq":1,"id":"another"}),
        json!({"link":link.replace("/demo/","/wrong/"),"with_image":true,"frame_seq":1}),
    ] {
        let result = image_request(invalid);
        assert_eq!(result["isError"], true, "{result}");
        assert!(!result.to_string().contains("image/png"));
    }
    let picture = image_request(requested.clone());
    assert_eq!(picture["isError"], false);
    assert_eq!(picture["content"][1]["type"], "image");
    assert_eq!(picture["content"][1]["mimeType"], "image/png");
    assert_eq!(picture["content"][1]["data"], preview["png"]);
    assert!(
        !home
            .0
            .join("fatfish-onboard")
            .join("views")
            .join(id)
            .exists()
    );
    assert_eq!(
        last_json_line(&run("frames", &[], "").1)["frames"][1]["agent_cited"],
        false
    );
    assert_eq!(run("omit", &["--frame", &seq], "").0, 0);
    assert_eq!(image_request(requested)["isError"], true);
    let revised = run("review", &[], "");
    assert_eq!(revised.0, 0);
    assert!(!revised.1.contains("Express wallet available"));
    let revised = last_json_line(&revised.1);
    assert_eq!(
        revised["steps"][0]["spoken"], "here",
        "omitting an image must keep narration that overlaps it"
    );
    assert_eq!(revised["turns"][2]["text"], "Show wallets first");
    assert!(revised["turns"][2]["answer"].get("frame_seq").is_none());
    assert!(revised["turns"][1]["question"].get("frame_seq").is_none());
    assert_eq!(revised["pinned_frames"], json!([]));
    assert_eq!(
        last_json_line(&run("preview", &["--frame", &seq], "").1)["code"],
        "not_found"
    );
    assert_eq!(
        last_json_line(&run("answer", &flags, "Must fail").1)["code"],
        "frame_unavailable"
    );
    assert_eq!(run("answer", &["--answer-id", answer, "--remove"], "").0, 0);
    let withdrawn = last_json_line(
        &run(
            "poll",
            &[
                "--turns-only",
                "--after-seq",
                &changes["cursor"].to_string(),
            ],
            "",
        )
        .1,
    );
    assert_eq!(withdrawn["turns"][0]["role"], "withdrawn");
    assert_eq!(withdrawn["turns"][0]["text"], "");
    assert_eq!(withdrawn["turns"][0]["answer"]["id"], answer);
    let cleaned = run("review", &[], "");
    assert!(!cleaned.1.contains("Show wallets first"));
    assert_eq!(
        last_json_line(&cleaned.1)["turns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mcp = home.run(&["mcp"], &format!("{reqs}\n"));
    assert_eq!(mcp.0, 0);
    assert!(!mcp.1.contains("Show wallets first") && !mcp.1.contains("Express wallet available"));
    let other_id = other["session_uuid"].as_str().unwrap();
    let other_poll = home.run(
        &[
            "onboard",
            "poll",
            "--slug",
            "demo",
            "--session-id",
            other_id,
            "--json",
        ],
        "",
    );
    let other_poll = last_json_line(&other_poll.1);
    assert_eq!(other_poll["status"], "waiting_for_person");
    assert!(other_poll["turns"].as_array().unwrap().is_empty());
}

fn checkout_command(home: &CliHome, id: &str, cmd: &str) -> Value {
    let args = [
        "onboard",
        cmd,
        "--slug",
        "checkout",
        "--session-id",
        id,
        "--json",
    ];
    last_json_line(&home.run(&args, "").1)
}

/// A real child in an isolated CLI home. Approve only the synthetic Design app
/// via the existing PTY fixture so this never invokes the system prompt.
fn open_desktop_pipe(home: &CliHome) -> (String, Child, BufReader<ChildStdout>) {
    assert_eq!(home.run(&["init", "--json"], "").0, 0);
    let (_, out, _) = home.run(&["onboard", "start", "--slug", "checkout", "--json"], "");
    let start = last_json_line(&out);
    let id = start["session_uuid"].as_str().unwrap();
    let (code, out) = home.run_in_tty(
        &[
            "session",
            "start",
            "--duration",
            "10m",
            "--allow-apps",
            "Design",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{out}");

    let mut child = home
        .0
        .command()
        .arg("--home")
        .arg(home.home_dir())
        .args([
            "onboard",
            "record",
            "--desktop",
            "--slug",
            "checkout",
            "--session-id",
            id,
            "--json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // The Mac waits for the grant before it sends its first byte of media.
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut ack = String::new();
        output.read_line(&mut ack).unwrap();
        let _ = tx.send((ack, output));
    });
    let (ack, output) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(last_json_line(&ack)["session_uuid"], id);
    (id.to_owned(), child, output)
}

#[test]
fn desktop_review_waits_for_privacy_buffer_after_external_stop() {
    let home = CliHome::new("desktop-drain");
    let (id, mut child, mut output) = open_desktop_pipe(&home);
    let run = |cmd| checkout_command(&home, &id, cmd);
    let stop_typed = home.run(
        &[
            "onboard",
            "stop",
            "--slug",
            "checkout",
            "--session-id",
            &id,
            "--if-waiting",
            "--json",
        ],
        "",
    );
    assert_eq!(last_json_line(&stop_typed.1)["code"], "not_waiting");
    assert_eq!(run("poll")["status"], "active");
    let mut input = child.stdin.take().unwrap();
    for msg in [
        json!({"type":"frame","ts_ms":1000,"app":"Design","png_b64":synthetic_png_b64(1),"force_keep":true,"ocr_text":"Payment options"}),
        json!({"type":"event","ts_ms":1100,"kind":"click","app":"Design"}),
        json!({"type":"frame","ts_ms":1200,"app":"Design","png_b64":synthetic_png_b64(2),"force_keep":true,"ocr_text":"Card selected"}),
        json!({"type":"frame","ts_ms":1800,"app":"Design","png_b64":synthetic_png_b64(3),"force_keep":true,"ocr_text":"Remove this frame"}),
        json!({"type":"pause"}),
    ] {
        writeln!(input, "{msg}").unwrap();
    }
    // The paused state proves the messages reached the holdback.
    let deadline = Instant::now() + Duration::from_secs(10);
    while run("poll")["status"] != "paused" {
        assert!(Instant::now() < deadline);
    }
    assert_eq!(run("record")["code"], "not_waiting");
    for _ in 0..2 {
        assert_eq!(run("stop")["status"], "stopping");
    }
    assert_eq!(run("poll")["status"], "stopping");
    assert_eq!(run("review")["code"], "review_unavailable");
    assert_eq!(run("finish")["code"], "not_stopped");
    let req = json!({"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":format!("fatfish://onboard/checkout/{id}")}});
    let mcp = home.run(&["mcp"], &format!("{req}\n"));
    assert!(last_json_line(&mcp.1).get("error").is_some(), "{mcp:?}");

    // Late privacy signals still win. A queued resume and late click must lose.
    for msg in [
        json!({"type":"taint","ts_ms":1800,"window_ms":100,"reason":"secure_field"}),
        json!({"type":"resume"}),
        json!({"type":"event","ts_ms":2000,"kind":"click","app":"Design","window_title":"Too late"}),
        json!({"type":"stop"}),
    ] {
        writeln!(input, "{msg}").unwrap();
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let result = last_json_line(&line);
    assert_eq!(result["stats"]["paused_drops"], 2);
    assert_eq!(result["stats"]["taint_events"], 1);
    let review = run("review");
    assert_eq!(review["ok"], true);
    assert_eq!(review["steps"][0]["visible"], "Card selected");
    assert_eq!(review["steps"].as_array().unwrap().len(), 1);
    assert_eq!(review["frame_refs"], json!([[1000, 1], [1200, 2]]));
    assert_eq!(run("poll")["status"], "stopped");
    assert_eq!(run("record")["code"], "not_waiting");
}

#[test]
fn desktop_stop_recovers_after_a_recorder_crash() {
    let home = CliHome::new("desktop-crash");
    let (id, mut child, _output) = open_desktop_pipe(&home);
    let run = |cmd| checkout_command(&home, &id, cmd);
    assert_eq!(run("stop")["status"], "stopping");
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(run("finish")["code"], "not_stopped");
    assert_eq!(run("stop")["status"], "stopped");
    assert_eq!(run("review")["ok"], true);
    assert_eq!(run("record")["code"], "not_waiting");
}

#[test]
fn written_interview_replaces_redacts_and_invalidates_the_old_proposal() {
    let home = CliHome::new("answer-revisions");
    assert_eq!(home.run(&["init", "--json"], "").0, 0);
    let start = home.run(
        &[
            "onboard",
            "start",
            "--mode",
            "interview",
            "--slug",
            "typed",
            "--json",
        ],
        "",
    );
    let start = last_json_line(&start.1);
    let id = start["session_uuid"].as_str().unwrap();
    let run = |cmd, flags: &[&str], input| {
        let mut args = vec![
            "onboard",
            cmd,
            "--slug",
            "typed",
            "--session-id",
            id,
            "--json",
        ];
        args.extend_from_slice(flags);
        home.run(&args, input)
    };
    let answer = "453b9b08-d706-4fea-925f-b320eb05a210";
    let args = ["--answer-id", answer, "--section", "goal", "--stdin"];
    for secret in [
        "use ghp_ 0123456789abcdefABCDEF",
        "key\nsk-ant-\napi03-1234567890abcdef",
    ] {
        for (command, flags) in [
            ("answer", &args[..]),
            ("say", &["--stdin"][..]),
            ("note", &["--scene", "1", "--stdin"][..]),
        ] {
            let refused = run(command, flags, secret);
            assert_eq!(
                last_json_line(&refused.1)["code"],
                "secret_detected",
                "{refused:?}"
            );
        }
    }
    assert_eq!(
        last_json_line(&run("poll", &["--turns-only"], "").1)["turns"],
        json!([])
    );
    assert_eq!(
        run(
            "answer",
            &["--answer-id", "bad", "--section", "goal", "--stdin"],
            "A"
        )
        .0,
        64
    );
    assert_eq!(
        run(
            "answer",
            &["--answer-id", answer, "--section", "private", "--stdin"],
            "B"
        )
        .0,
        64
    );
    assert_eq!(
        run(
            "answer",
            &["--answer-id", answer, "--section", "goal", "--text", "C"],
            ""
        )
        .0,
        64
    );
    assert_eq!(run("answer", &args, "Keep the old layout").0, 0);
    let original = last_json_line(&run("poll", &[], "").1);
    assert_eq!(original["turns"][0]["answer"]["id"], answer);
    assert_eq!(original["status"], "waiting_for_person");
    assert_eq!(run("stop", &["--if-waiting"], "").0, 0);
    assert_eq!(run("stop", &["--if-waiting"], "").0, 1);
    let draft = "## Goal\nKeep the old layout\n\n## Why\nContinuity\n\n## Decisions\nNone.\n\n## Do not touch\nBilling\n\n## Open questions\nNone.\n\n## Anchors\n- repo:checkout\n";
    let oversized = format!(
        "{draft}{}tail",
        " ".repeat(fatfish::onboard::compact::MAX_BRIEF_BYTES)
    );
    assert_eq!(
        last_json_line(&run("brief", &["--stdin"], &oversized).1)["code"],
        "invalid_brief"
    );
    assert_eq!(run("brief", &["--stdin"], draft).0, 0);
    let proposal = run("finish", &[], "");
    assert_eq!(proposal.0, 0, "{proposal:?}");
    let review = last_json_line(&run("review", &[], "").1);
    assert_eq!(review["status"], "ready_for_confirm");
    assert!(
        review["proposal"]
            .as_str()
            .unwrap()
            .contains("Keep the old layout")
    );
    assert_eq!(review["steps"], json!([]));
    let replacement = draft.replace("Keep the old layout", "Preview this change first");
    assert_eq!(run("brief", &["--stdin"], &replacement).0, 0);
    let digest = last_json_line(&proposal.1)["brief_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let (exit, terminal) = home.run_in_tty(
        &[
            "onboard",
            "confirm",
            "--slug",
            "typed",
            "--expect-sha256",
            &digest,
            "--json",
        ],
        "yes\n",
    );
    assert_eq!(exit, 1, "{terminal}");
    assert_eq!(last_json_line(&terminal)["code"], "brief_changed");
    assert!(!terminal.contains("Preview this change first"));
    let stale = last_json_line(&run("poll", &["--turns-only"], "").1);
    assert_eq!(stale["status"], "stopped");
    assert!(stale["proposal"].is_null());
    assert_eq!(run("brief", &["--stdin"], draft).0, 0);
    assert_eq!(run("finish", &[], "").0, 0);
    let refused = run("answer", &args, "sk-ant-api03-SECRETTOKEN1234567890abcdef");
    assert_eq!(last_json_line(&refused.1)["code"], "secret_detected");
    assert_eq!(last_json_line(&run("review", &[], "").1), review);
    assert_eq!(run("answer", &args, "Use the compact layout").0, 0);
    let delta = last_json_line(
        &run(
            "poll",
            &["--after-seq", &original["cursor"].to_string()],
            "",
        )
        .1,
    );
    assert_eq!(delta["turns"][0]["text"], "Use the compact layout");
    let corrected = run("review", &[], "");
    assert!(!corrected.1.contains("Keep the old layout"));
    let corrected = last_json_line(&corrected.1);
    assert_eq!(corrected["status"], "stopped");
    assert!(corrected["proposal"].is_null());
    assert_eq!(corrected["turns"].as_array().unwrap().len(), 1);
    assert_eq!(run("finish", &[], "").0, 1);
    let remove = ["--answer-id", answer, "--remove"];
    assert_eq!(run("answer", &remove, "").0, 0);
    assert_eq!(run("answer", &remove, "").0, 0);
    assert_eq!(
        last_json_line(&run("review", &[], "").1)["turns"],
        json!([])
    );
    for (command, flags) in [
        ("say", ["--role", "human", "--stdin"]),
        ("note", ["--scene", "1", "--stdin"]),
    ] {
        assert_eq!(run("brief", &["--stdin"], draft).0, 0);
        assert_eq!(run("finish", &[], "").0, 0);
        assert_eq!(run(command, &flags, "One more correction").0, 0);
        let poll = last_json_line(&run("poll", &["--turns-only"], "").1);
        assert_eq!(poll["status"], "stopped");
        assert!(poll["proposal"].is_null());
        assert_ne!(run("finish", &[], "").0, 0);
    }
}
