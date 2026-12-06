//! Full end-to-end synthetic `/onboard` and `session` CLI rehearsal.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use fatfish_spikes::onboard::{base64_encode, encode_stripped_png};
use serde_json::{Value, json};

struct CliHome(PathBuf);

impl CliHome {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fat31-e2e-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(fs::canonicalize(dir).unwrap())
    }

    fn home_dir(&self) -> PathBuf {
        self.0.join("fatfish")
    }

    fn run(&self, args: &[&str], stdin: &str) -> (i32, String, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fatfish"));
        cmd.current_dir(&self.0)
            .env("HOME", &self.0)
            .env_remove("FATFISH_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .arg("--home")
            .arg(self.home_dir())
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }
}

impl Drop for CliHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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

    // 0. Init journal and test bounded `fatfish session start|status|stop`.
    let (code, _, err) = home.run(&["init", "--json"], "");
    assert_eq!(code, 0, "{err}");

    let (code, _, _) = home.run(&["session", "start", "--duration", "3h", "--json"], "");
    assert_eq!(code, 64, "Duration > 2h must fail with exit 64");

    let (code, out, err) = home.run(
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
    assert_eq!(code, 0, "{err}");
    let sess: Value = serde_json::from_str(out.trim()).unwrap();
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

    // 2. Piped `fatfish onboard record`: frames, click event, rejected keystroke, English+Danish words, stop.
    let f1 = synthetic_png_b64(1);
    let f2 = synthetic_png_b64(2);
    let f3 = synthetic_png_b64(3);
    let pipe_stream = [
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

    let (code, out, _) = home.run(
        &["onboard", "confirm", "--slug", "auth-walkthrough", "--json"],
        "",
    );
    assert_eq!(code, 1, "Unattended piped confirm MUST be refused");
    let refused: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(refused["code"], "tty_required");

    // 6. Confirm with explicit human override -> atomic commit + immediate crypto-shred!
    let (code, out, err) = home.run(
        &[
            "onboard",
            "confirm",
            "--slug",
            "auth-walkthrough",
            "--confirm-human-tty-override",
            "--json",
        ],
        "",
    );
    assert_eq!(code, 0, "{err}");
    let conf: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(conf["receipt"]["hot_shredded"], true);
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

    // 9. `fatfish forget --ref onboard:auth-walkthrough` cascades cleanly and deletes view PNG!
    let (code, _, err) = home.run(
        &["forget", "--ref", "onboard:auth-walkthrough", "--json"],
        "",
    );
    assert_eq!(code, 0, "{err}");
    assert!(
        !cold_view.exists(),
        "Cold view PNG must be cleaned on forget"
    );

    let (code, _, _) = home.run(&["onboard", "show", "auth-walkthrough", "--json"], "");
    assert_eq!(code, 1, "Forgotten onboard session must no longer exist");
}
