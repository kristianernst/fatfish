//! Wave 6.2 integration tests: streaming sync engine, HMAC `feed-stat.v1`
//! cache equivalence & zero-plaintext invariants, 30-day forget tombstones,
//! fish shell history, Markdown collector, opt-in Aider adapter, and RPC `sync`.

use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Paths, Reader};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::common::{Run, TempHome, run_command};

struct SyncEnv {
    temp: TempHome,
    home: PathBuf,
}

impl SyncEnv {
    fn new(tag: &str) -> Self {
        let temp = TempHome::new(tag);
        let home = temp.home();
        let env = Self { temp, home };
        assert_eq!(env.run(&["init"]).code, 0);
        env
    }

    fn root(&self) -> &Path {
        self.temp.root()
    }

    fn command(&self) -> Command {
        let mut cmd = self.temp.command();
        cmd.env_remove("XDG_CACHE_HOME")
            .env_remove("HISTFILE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("CURSOR_CONFIG_DIR")
            .env_remove("AIDER_INPUT_HISTORY_FILE");
        cmd
    }

    fn run(&self, args: &[&str]) -> Run {
        let mut cmd = self.command();
        cmd.args(args).arg("--home").arg(&self.home);
        run_command(cmd, "", false)
    }

    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &Path)]) -> Run {
        let mut cmd = self.command();
        cmd.args(args).arg("--home").arg(&self.home);
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        run_command(cmd, "", false)
    }

    fn enable(&self, sources: &[&str]) {
        for s in sources {
            let r = self.run(&["source", "enable", s]);
            assert_eq!(r.code, 0, "enable {s}: {r:?}");
        }
    }

    fn spawn_rpc(&self, extra_args: &[&str]) -> RpcSession {
        let mut cmd = self.command();
        cmd.arg("rpc")
            .arg("--home")
            .arg(&self.home)
            .args(extra_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        RpcSession {
            child,
            stdin,
            stdout,
        }
    }

    /// Returns a deterministic sorted snapshot of `(feeder, ref, locator, snippet)` for all items.
    fn snapshot_items(&self) -> Vec<(String, String, String, String)> {
        let run = self.run(&["recent", "--limit", "50", "--snippet-bytes", "2000"]);
        assert_eq!(run.code, 0, "{run:?}");
        let mut items: Vec<_> = run
            .json()
            .into_iter()
            .map(|v| {
                (
                    v["feeder"].as_str().unwrap_or("").to_owned(),
                    v["ref"].as_str().unwrap_or("").to_owned(),
                    v["locator"].as_str().unwrap_or("").to_owned(),
                    v["snippet"].as_str().unwrap_or("").to_owned(),
                )
            })
            .collect();
        items.sort();
        items
    }
}

struct RpcSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl RpcSession {
    fn call(&mut self, req: Value) -> Value {
        writeln!(self.stdin, "{req}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).unwrap();
        assert!(n > 0, "rpc stdout closed unexpectedly");
        serde_json::from_str(line.trim()).unwrap_or_else(|e| panic!("bad rpc json {e}: {line}"))
    }
}

impl Drop for RpcSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn set_mtime(path: &Path, sec: i64, nsec: i64) {
    let cpath = CString::new(path.as_os_str().as_bytes()).unwrap();
    let times = [
        libc::timespec {
            tv_sec: sec,
            tv_nsec: nsec,
        },
        libc::timespec {
            tv_sec: sec,
            tv_nsec: nsec,
        },
    ];
    // SAFETY: `cpath` is a valid NUL-terminated path and `times` points to 2 `timespec` entries.
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0) };
    assert_eq!(
        rc,
        0,
        "utimensat({}) failed: {}",
        path.display(),
        std::io::Error::last_os_error()
    );
}

fn backdate(path: &Path, secs_ago: i64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    set_mtime(path, now - secs_ago, 0);
}

fn backdate_tree(root: &Path, secs_ago: i64) {
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        dirs.push(dir.clone());
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if let Ok(ft) = entry.file_type() {
                if ft.is_dir() {
                    stack.push(p);
                } else if ft.is_file() {
                    backdate(&p, secs_ago);
                }
            }
        }
    }
    for d in dirs.into_iter().rev() {
        backdate(&d, secs_ago);
    }
}

fn copy_dir_files(src: &Path, dst: &Path) {
    if dst.exists() {
        fs::remove_dir_all(dst).unwrap();
    }
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let p = entry.path();
        if p.is_file() {
            fs::copy(&p, dst.join(entry.file_name())).unwrap();
        }
    }
}

fn claude_line(uuid: &str, ts: &str, text: &str) -> String {
    format!(
        r#"{{"type":"user","uuid":"{uuid}","timestamp":"{ts}","cwd":"/tmp/demo","message":{{"role":"user","content":"{text}"}}}}"#
    )
}

fn codex_meta(thread: &str, ts: &str) -> String {
    format!(
        r#"{{"timestamp":"{ts}","type":"session_meta","payload":{{"id":"{thread}","session_id":"{thread}","parent_thread_id":null,"cwd":"/tmp/demo"}}}}"#
    )
}

fn codex_user(ts: &str, text: &str) -> String {
    format!(
        r#"{{"timestamp":"{ts}","type":"response_item","payload":{{"type":"message","role":"user","content":[{{"type":"input_text","text":"{text}"}}]}}}}"#
    )
}

fn cursor_user(ts: &str, text: &str) -> String {
    format!(
        r#"{{"role":"user","timestamp":"{ts}","message":{{"content":[{{"type":"text","text":"<user_query>{text}</user_query>"}}]}}}}"#
    )
}

/// Proves cached `feed-sync` stays 100% equivalent to `--no-cache` across:
/// append + partial trailing line, same-size & different-size rewrite, truncate,
/// rotate (new inode), same-second edit (2s racy guard), restored journal
/// (`device_sequence` rollback), and `forget` (`feed_epoch` bump + tombstone).
#[test]
fn cache_equivalence_across_append_rewrite_truncate_rotate_racy_restore_and_forget() {
    let cached = SyncEnv::new("equiv-cached");
    let nocache = SyncEnv::new("equiv-nocache");
    for env in [&cached, &nocache] {
        env.enable(&["shell", "transcripts", "codex"]);
    }

    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let ts1 = (now - time::Duration::hours(3)).format(&Rfc3339).unwrap();
    let ts2 = (now - time::Duration::hours(2)).format(&Rfc3339).unwrap();
    let ts3 = (now - time::Duration::hours(1)).format(&Rfc3339).unwrap();
    let unix1 = (now - time::Duration::hours(3)).unix_timestamp();
    let thread = "aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa";

    let write_initial = |env: &SyncEnv| {
        let claude_dir = env.root().join(".claude/projects/demo");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::write(
            claude_dir.join("s1.jsonl"),
            format!("{}\n", claude_line("c-1", &ts1, "Initial claude prompt")),
        )
        .unwrap();

        let codex_dir = env.root().join(".codex/sessions/2026/10/14");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            codex_dir.join(format!("rollout-{thread}.jsonl")),
            format!(
                "{}\n{}\n",
                codex_meta(thread, &ts1),
                codex_user(&ts1, "Initial codex prompt")
            ),
        )
        .unwrap();

        fs::write(
            env.root().join(".zsh_history"),
            format!(": {unix1}:0;cargo check --workspace\n"),
        )
        .unwrap();

        backdate(&env.root().join(".zsh_history"), 60);
        backdate_tree(&env.root().join(".claude"), 60);
        backdate_tree(&env.root().join(".codex"), 60);
    };

    write_initial(&cached);
    write_initial(&nocache);

    let sync_both = |c: &SyncEnv, n: &SyncEnv| -> (Value, Value) {
        let rc = c.run(&["feed-sync", "--json"]);
        let rn = n.run(&["feed-sync", "--no-cache", "--json"]);
        assert_eq!(rc.code, 0, "cached sync: {rc:?}");
        assert_eq!(rn.code, 0, "nocache sync: {rn:?}");
        assert_eq!(
            c.snapshot_items(),
            n.snapshot_items(),
            "cached vs --no-cache journal diverged"
        );
        (rc.first_json(), rn.first_json())
    };

    // A. Initial cold sync + clean steady tick
    let (r1, _) = sync_both(&cached, &nocache);
    assert_eq!(r1["stored"], 3);
    let clean = cached.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(clean["dirty_files"], 0);
    assert_eq!(clean["stored"], 0);

    // B. Append + partial trailing line (no newline yet -> waits for next tick)
    let partial_claude = claude_line("c-partial", &ts2, "Partial line waiting for newline");
    let partial_codex = codex_user(&ts2, "Codex partial waiting for newline");
    for env in [&cached, &nocache] {
        let mut f = OpenOptions::new()
            .append(true)
            .open(env.root().join(".claude/projects/demo/s1.jsonl"))
            .unwrap();
        writeln!(f, "{}", claude_line("c-2", &ts2, "Appended claude prompt")).unwrap();
        write!(f, "{}", &partial_claude[..24]).unwrap();

        let mut cf = OpenOptions::new()
            .append(true)
            .open(
                env.root()
                    .join(format!(".codex/sessions/2026/10/14/rollout-{thread}.jsonl")),
            )
            .unwrap();
        writeln!(cf, "{}", codex_user(&ts2, "Appended codex prompt")).unwrap();
        write!(cf, "{}", &partial_codex[..20]).unwrap();
    }
    let (r_app, _) = sync_both(&cached, &nocache);
    assert_eq!(r_app["stored"], 2, "only complete lines stored: {r_app}");

    // Finish the partial lines with trailing `\n`
    for env in [&cached, &nocache] {
        let mut f = OpenOptions::new()
            .append(true)
            .open(env.root().join(".claude/projects/demo/s1.jsonl"))
            .unwrap();
        writeln!(f, "{}", &partial_claude[24..]).unwrap();

        let mut cf = OpenOptions::new()
            .append(true)
            .open(
                env.root()
                    .join(format!(".codex/sessions/2026/10/14/rollout-{thread}.jsonl")),
            )
            .unwrap();
        writeln!(cf, "{}", &partial_codex[20..]).unwrap();
    }
    let (r_fin, _) = sync_both(&cached, &nocache);
    assert_eq!(
        r_fin["stored"], 2,
        "completed partial lines stored: {r_fin}"
    );
    // Verify Codex ordinal counter resumed accurately (`thread:3` for 3rd prompt)
    assert!(
        cached
            .snapshot_items()
            .iter()
            .any(|(f, r, _, t)| f == "codex"
                && r == &format!("{thread}:3")
                && t.contains("Codex partial"))
    );

    // C. Rewrite from byte 0 (invalidates 4 KiB tail tag -> falls back to offset 0)
    for env in [&cached, &nocache] {
        let p = env.root().join(".claude/projects/demo/s1.jsonl");
        fs::write(
            &p,
            format!(
                "{}\n{}\n{}\n{}\n",
                claude_line("c-1", &ts1, "Initial claude prompt"),
                claude_line("c-rewritten", &ts2, "Rewritten middle prompt"),
                claude_line("c-2", &ts2, "Appended claude prompt"),
                claude_line("c-partial", &ts2, "Partial line waiting for newline"),
            ),
        )
        .unwrap();
        backdate(&p, 60);
    }
    let (r_rw, _) = sync_both(&cached, &nocache);
    assert_eq!(r_rw["stored"], 1, "rewritten middle prompt caught: {r_rw}");

    // D. Truncate (smaller file than cached offset) with a fresh 2nd prompt
    for env in [&cached, &nocache] {
        let p = env
            .root()
            .join(format!(".codex/sessions/2026/10/14/rollout-{thread}.jsonl"));
        let new_thread = "bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb";
        fs::write(
            &p,
            format!(
                "{}\n{}\n",
                codex_meta(new_thread, &ts3),
                codex_user(&ts3, "Truncated fresh codex prompt")
            ),
        )
        .unwrap();
        backdate(&p, 60);
    }
    let (r_tr, _) = sync_both(&cached, &nocache);
    assert_eq!(r_tr["stored"], 1, "truncated file re-read from 0: {r_tr}");

    // E. Rotate (rename old file away, create new inode at same path)
    for env in [&cached, &nocache] {
        let p = env.root().join(".claude/projects/demo/s1.jsonl");
        let rotated = env.root().join(".claude/projects/demo/s1.old");
        fs::rename(&p, &rotated).unwrap();
        fs::write(
            &p,
            format!("{}\n", claude_line("c-rot", &ts3, "Rotated inode prompt")),
        )
        .unwrap();
        backdate(&p, 60);
    }
    let (r_rot, _) = sync_both(&cached, &nocache);
    assert_eq!(r_rot["stored"], 1, "rotated inode detected: {r_rot}");

    // F. Same-second edit (2s racy guard): overwrite with IDENTICAL byte length & IDENTICAL mtime
    // within 2s of sweep_start — cache MUST NOT treat it as clean!
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let body_a = format!("{}\n", claude_line("c-racy-a", &ts3, "Racy text AAAA"));
    let body_b = format!("{}\n", claude_line("c-racy-b", &ts3, "Racy text BBBB"));
    assert_eq!(body_a.len(), body_b.len());
    for env in [&cached, &nocache] {
        let p = env.root().join(".claude/projects/demo/racy.jsonl");
        fs::write(&p, &body_a).unwrap();
        set_mtime(&p, now_sec, 0);
    }
    let (r_ra, _) = sync_both(&cached, &nocache);
    assert_eq!(r_ra["stored"], 1);
    for env in [&cached, &nocache] {
        let p = env.root().join(".claude/projects/demo/racy.jsonl");
        fs::write(&p, &body_b).unwrap();
        set_mtime(&p, now_sec, 0);
    }
    let (r_rb, _) = sync_both(&cached, &nocache);
    assert_eq!(
        r_rb["stored"], 1,
        "2s racy guard must catch same-second same-size edit: {r_rb}"
    );
    // Backdate `racy.jsonl` now that the 2s racy guard test has passed, so Step G starts clean.
    for env in [&cached, &nocache] {
        backdate(&env.root().join(".claude/projects/demo/racy.jsonl"), 60);
    }
    let _ = cached.run(&["feed-sync", "--json"]);

    // G. Restored journal (`device_sequence` rollback invalidates `feed-stat.v1`)
    {
        let agents_dir = cached.home.join("agents");
        let snapshot_dir = cached.root().join("journal-backup");
        copy_dir_files(&agents_dir, &snapshot_dir);

        // Advance journal `device_sequence` and persist `feed-stat.v1` at the higher sequence.
        let extra = cached.root().join(".claude/projects/demo/post-snap.jsonl");
        fs::write(
            &extra,
            format!("{}\n", claude_line("c-post-snap", &ts3, "After snapshot")),
        )
        .unwrap();
        backdate(&extra, 60);
        let synced = cached.run(&["feed-sync", "--json"]).first_json();
        assert_eq!(synced["stored"], 1);
        let clean_after = cached.run(&["feed-sync", "--json"]).first_json();
        assert_eq!(clean_after["dirty_files"], 0);

        // Restore the older journal snapshot (lower `device_sequence`) while leaving
        // `feed-stat.v1` and `post-snap.jsonl` in place on disk!
        copy_dir_files(&snapshot_dir, &agents_dir);
        let after_restore = cached.run(&["feed-sync", "--json"]).first_json();
        assert!(
            after_restore["dirty_files"].as_u64().unwrap_or(0) > 0,
            "restored journal must invalidate feed-stat.v1: {after_restore}"
        );
        assert_eq!(
            after_restore["stored"], 1,
            "post-snap.jsonl must be re-imported after journal restore: {after_restore}"
        );
        // Clean up extra file in cached env so final forget equivalence stays aligned.
        fs::remove_file(&extra).unwrap();
    }

    // H. Forget bumps `feed_epoch` and tombstones prevent re-import on both cached & --no-cache
    for env in [&cached, &nocache] {
        let hits = env
            .run(&["recent", "--feeder", "transcript", "--limit", "50"])
            .json();
        let target_id = hits
            .iter()
            .find(|h| h["ref"].as_str() == Some("c-rot"))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(env.run(&["forget", "--id", &target_id]).code, 0);
    }
    let rc = cached.run(&["feed-sync", "--json"]).first_json();
    let rn = nocache
        .run(&["feed-sync", "--no-cache", "--json"])
        .first_json();
    assert_eq!(rc["stored"], 0);
    assert_eq!(rn["stored"], 0);
    assert!(
        rc["tombstoned"].as_u64().unwrap_or(0) >= 1,
        "cached feed-sync must report tombstoned: {rc}"
    );
    assert!(
        rn["tombstoned"].as_u64().unwrap_or(0) >= 1,
        "nocache feed-sync must report tombstoned: {rn}"
    );
    assert!(
        !cached
            .snapshot_items()
            .iter()
            .any(|(_, r, _, _)| r == "c-rot"),
        "forgotten item must stay forgotten"
    );
}

/// Proves forgetting an item from ANY of the 5 file feeders (shell, transcript,
/// codex, cursor, markdown/note) prevents re-import on subsequent `feed-*`,
/// `feed-sync`, AND `rpc sync`, while explicit manual `ingest --feeder note`
/// remains unaffected by tombstones.
#[test]
fn forget_tombstones_block_reimport_across_all_feeders_cli_and_rpc() {
    let env = SyncEnv::new("tombstones-all");
    env.enable(&["shell", "transcripts", "codex", "cursor", "notes"]);

    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let ts = (now - time::Duration::hours(1)).format(&Rfc3339).unwrap();
    let unix = (now - time::Duration::hours(1)).unix_timestamp();

    // 1. Shell
    fs::write(
        env.root().join(".zsh_history"),
        format!(": {unix}:0;cargo test tombstone_shell_case\n"),
    )
    .unwrap();
    // 2. Claude transcript
    let claude_dir = env.root().join(".claude/projects/tb");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::write(
        claude_dir.join("s1.jsonl"),
        format!(
            "{}\n",
            claude_line("tb-claude-1", &ts, "Tombstone claude prompt")
        ),
    )
    .unwrap();
    // 3. Codex
    let thread = "cccccccc-3333-4333-8333-cccccccccccc";
    let codex_dir = env.root().join(".codex/sessions/2026/10/14");
    fs::create_dir_all(&codex_dir).unwrap();
    fs::write(
        codex_dir.join(format!("rollout-{thread}.jsonl")),
        format!(
            "{}\n{}\n",
            codex_meta(thread, &ts),
            codex_user(&ts, "Tombstone codex prompt")
        ),
    )
    .unwrap();
    // 4. Cursor
    let sess = "dddddddd-4444-4444-8444-dddddddddddd";
    let cursor_dir = env
        .root()
        .join(format!(".cursor/projects/tb/agent-transcripts/{sess}"));
    fs::create_dir_all(&cursor_dir).unwrap();
    fs::write(
        cursor_dir.join(format!("{sess}.jsonl")),
        format!("{}\n", cursor_user(&ts, "Tombstone cursor prompt")),
    )
    .unwrap();
    // 5. Markdown folder (watched)
    let md_dir = env.root().join("docs-tb");
    fs::create_dir_all(&md_dir).unwrap();
    fs::write(
        md_dir.join("notes.md"),
        "# Secret Topic\nTombstone markdown body\n",
    )
    .unwrap();
    let md_watch = env.run(&[
        "feed-markdown",
        md_dir.to_str().unwrap(),
        "--watch",
        "--json",
    ]);
    assert_eq!(md_watch.code, 0, "{md_watch:?}");

    // Sync remaining 4 feeders via `feed-sync`.
    let initial = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(initial["stored"], 4, "{initial}");

    // Collect all 5 stored item IDs (and save the Markdown ref for manual ingest check).
    let hits = env.run(&["recent", "--limit", "20"]).json();
    assert_eq!(hits.len(), 5, "{hits:?}");
    let md_ref = hits.iter().find(|h| h["feeder"] == "note").unwrap()["ref"]
        .as_str()
        .unwrap()
        .to_owned();

    // Forget every single item individually!
    for hit in &hits {
        let id = hit["id"].as_str().unwrap();
        assert_eq!(env.run(&["forget", "--id", id]).code, 0);
    }
    assert!(env.run(&["recent", "--limit", "20"]).json().is_empty());

    // Individual `feed-*` CLIs with `--no-cache` MUST NOT re-import ANY forgotten item!
    for cmd in [
        vec!["feed-shell", "--no-cache"],
        vec!["feed-transcripts", "--no-cache"],
        vec!["feed-codex", "--no-cache"],
        vec!["feed-cursor", "--no-cache"],
        vec!["feed-markdown", md_dir.to_str().unwrap(), "--no-cache"],
    ] {
        let r = env.run(&cmd);
        assert_eq!(r.code, 0, "{cmd:?}: {r:?}");
        assert!(
            r.json().is_empty(),
            "{cmd:?} must emit 0 stored lines for tombstoned item: {r:?}"
        );
    }
    assert!(env.run(&["recent", "--limit", "20"]).json().is_empty());

    // `feed-sync --no-cache` MUST NOT re-import and must count all 5 tombstoned!
    let fsync = env.run(&["feed-sync", "--no-cache", "--json"]).first_json();
    assert_eq!(fsync["stored"], 0, "{fsync}");
    assert_eq!(fsync["tombstoned"], 5, "{fsync}");

    // `rpc sync` with `no_cache: true` MUST NOT re-import and must count all 5 tombstoned!
    let mut rpc = env.spawn_rpc(&[]);
    let reply = rpc.call(json!({"id": 1, "cmd": "sync", "no_cache": true}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["stored"], 0, "{reply}");
    assert_eq!(reply["result"]["tombstoned"], 5, "{reply}");
    drop(rpc);

    assert!(env.run(&["recent", "--limit", "20"]).json().is_empty());

    // Explicit manual `ingest --feeder note` with the SAME ref is NOT blocked by feed tombstones!
    let manual = env.run(&[
        "ingest",
        "--feeder",
        "note",
        "--ref",
        &md_ref,
        "--text",
        "Explicitly re-added manual note",
    ]);
    assert_eq!(manual.code, 0, "{manual:?}");
    assert_eq!(manual.first_json()["status"], "ok");
}

/// Scans raw `feed-stat.v1` bytes for canary path/filename/timestamp strings and
/// verifies mode `0600`, zero plaintext leakage, and clean discard on tampering.
#[test]
fn feed_stat_cache_has_zero_plaintext_and_discards_on_tamper() {
    let env = SyncEnv::new("zero-plaintext");
    env.enable(&["shell", "transcripts", "codex", "cursor", "notes"]);

    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let ts = (now - time::Duration::hours(2)).format(&Rfc3339).unwrap();
    let unix = (now - time::Duration::hours(2)).unix_timestamp();

    let canary_proj = "canary_secret_project_xyz";
    let canary_file = "super_private_session_999.jsonl";
    let canary_md_dir = "ultra_secret_md_folder_777";
    let canary_md_file = "confidential_roadmap_888.md";

    fs::write(
        env.root().join(".zsh_history"),
        format!(": {unix}:0;cargo check --locked\n"),
    )
    .unwrap();
    let cdir = env.root().join(".claude/projects").join(canary_proj);
    fs::create_dir_all(&cdir).unwrap();
    fs::write(
        cdir.join(canary_file),
        format!("{}\n", claude_line("zp-1", &ts, "Check cache secrecy")),
    )
    .unwrap();

    let mdir = env.root().join(canary_md_dir);
    fs::create_dir_all(&mdir).unwrap();
    fs::write(mdir.join(canary_md_file), "# Canary\nPrivate doc body\n").unwrap();
    assert_eq!(
        env.run(&["feed-markdown", mdir.to_str().unwrap(), "--watch", "--json"])
            .code,
        0
    );

    backdate(&env.root().join(".zsh_history"), 60);
    backdate_tree(&env.root().join(".claude"), 60);
    backdate_tree(&mdir, 60);

    let r = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(r["complete"], true);

    let cache_file = env.home.join("cache/feed-stat.v1");
    let meta = fs::symlink_metadata(&cache_file).expect("feed-stat.v1 must exist");
    assert!(!meta.file_type().is_symlink());
    assert!(meta.is_file());
    assert_eq!(meta.mode() & 0o777, 0o600, "feed-stat.v1 must be 0600");

    let raw = fs::read(&cache_file).unwrap();
    assert_eq!(&raw[0..4], b"FFST");
    assert_eq!(u16::from_le_bytes([raw[4], raw[5]]), 1);

    let root_str = env.root().to_string_lossy().into_owned();
    let unix_str = unix.to_string();
    let canaries = [
        canary_proj,
        canary_file,
        canary_md_dir,
        canary_md_file,
        ".zsh_history",
        ".claude",
        root_str.as_str(),
        unix_str.as_str(),
        "2026-",
    ];
    for needle in canaries {
        let nb = needle.as_bytes();
        assert!(
            !raw.windows(nb.len()).any(|w| w == nb),
            "feed-stat.v1 leaked plaintext canary {needle:?}"
        );
    }

    // Tamper 1 byte in trailer -> next feed-sync cleanly discards cache and rescans all files!
    let mut tampered = raw.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x55;
    fs::write(&cache_file, &tampered).unwrap();

    let after_tamper = env.run(&["feed-sync", "--json"]).first_json();
    assert!(
        after_tamper["dirty_files"].as_u64().unwrap_or(0) >= 3,
        "tampered cache must be discarded and rescan files: {after_tamper}"
    );
    // And rewritten cache is clean again on the next tick.
    let recovered = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(recovered["dirty_files"], 0);
}

/// Verifies fish shell history discovery (`$XDG_DATA_HOME/fish/fish_history` and
/// `$HOME/.local/share/fish/fish_history`), escape decoding, `paths:` skipping,
/// and secret filtering.
#[test]
fn fish_shell_history_parsing_and_secret_filtering() {
    let env = SyncEnv::new("fish-shell");
    env.enable(&["shell"]);

    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let recent = (now - time::Duration::hours(1)).unix_timestamp();
    let old = (now - time::Duration::days(45)).unix_timestamp();

    let xdg_data = env.root().join("xdg-data");
    let fish_file = xdg_data.join("fish/fish_history");
    fs::create_dir_all(fish_file.parent().unwrap()).unwrap();
    let body = format!(
        "- cmd: cargo test --locked --workspace\n\
         \x20\x20when: {recent}\n\
         \x20\x20paths:\n\
         \x20\x20\x20\x20- src/lib.rs\n\
         - cmd: ls -la\n\
         \x20\x20when: {recent}\n\
         - cmd: export API_TOKEN=sk-ant-secret123456\n\
         \x20\x20when: {recent}\n\
         - cmd: printf 'a\\\\b\\nc'\n\
         \x20\x20when: {}\n\
         - cmd: cargo check --old\n\
         \x20\x20when: {old}\n",
        recent + 10
    );
    fs::write(&fish_file, body).unwrap();

    let fed = env.run_with_env(&["feed-shell", "--json"], &[("XDG_DATA_HOME", &xdg_data)]);
    assert_eq!(fed.code, 0, "{fed:?}");
    assert_eq!(fed.err, "Skipped 1 command that may hold a secret.\n");
    assert_eq!(fed.json().len(), 2, "{fed:?}");

    let stored = env
        .run(&["recent", "--feeder", "shell", "--limit", "10"])
        .json();
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0]["locator"], "fish_history");
    assert_eq!(stored[1]["locator"], "fish_history");
    assert_eq!(stored[0]["snippet"], "printf 'a\\b\nc'");
    assert_eq!(stored[1]["snippet"], "cargo test --locked --workspace");

    // Also verify default `$HOME/.local/share/fish/fish_history` fallback via `feed-sync`.
    let fallback_fish = env.root().join(".local/share/fish/fish_history");
    fs::create_dir_all(fallback_fish.parent().unwrap()).unwrap();
    fs::write(
        &fallback_fish,
        format!("- cmd: git status -sb\n  when: {}\n", recent + 20),
    )
    .unwrap();
    let synced = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(synced["stored"], 1, "{synced}");
    let all = env
        .run(&["recent", "--feeder", "shell", "--limit", "10"])
        .json();
    assert!(all.iter().any(|h| h["snippet"] == "git status -sb"));
}

/// Verifies `feed-markdown`: heading splitting, >32 KiB section chunking,
/// revision bumping (`-2`, `-3`), unchanged zero-dup behavior, `context`
/// dropping superseded revisions, `--watch`/`--list`/`--unwatch`, and `notes`
/// consent gating.
#[test]
fn feed_markdown_headings_revisions_watch_unwatch_and_consent_gate() {
    let env = SyncEnv::new("feed-markdown");

    let md_dir = env.root().join("vault");
    fs::create_dir_all(md_dir.join(".git")).unwrap();
    fs::create_dir_all(md_dir.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(md_dir.join("target/doc")).unwrap();
    fs::write(md_dir.join(".git/ignored.md"), "# Git Ignored\nBody\n").unwrap();
    fs::write(md_dir.join("node_modules/pkg/ignored.md"), "# NM\nBody\n").unwrap();
    fs::write(md_dir.join("target/doc/ignored.md"), "# Target\nBody\n").unwrap();

    let outside = env.root().join("outside.md");
    fs::write(&outside, "# Outside Symlink\nMust not be read\n").unwrap();
    std::os::unix::fs::symlink(&outside, md_dir.join("linked.md")).unwrap();

    let big_body = "alpha beta gamma delta epsilon zeta eta theta\n".repeat(900);
    let guide = md_dir.join("guide.md");
    fs::write(
        &guide,
        format!(
            "# Overview\n\
             Initial overview.\n\
             ```sh\n\
             # not a heading inside fence\n\
             echo ok\n\
             ```\n\
             ## Setup\n\
             Setup version one alpha.\n\
             ### Deep\n\
             Deep section.\n\
             ## Setup\n\
             Duplicate heading section.\n\
             # Huge\n\
             {big_body}"
        ),
    )
    .unwrap();

    // 1. Consent gate: notes OFF refuses `feed-markdown`.
    let off = env.run(&[
        "feed-markdown",
        md_dir.to_str().unwrap(),
        "--watch",
        "--json",
    ]);
    assert_eq!(off.code, 1, "{off:?}");
    assert_eq!(off.first_json()["code"], "source_disabled");
    let list_off = env.run(&["feed-markdown", "--list", "--json"]).first_json();
    assert_eq!(list_off["roots"], json!([]));

    // 2. Enable notes and run `feed-markdown --watch`.
    env.enable(&["notes"]);
    let fed = env.run(&[
        "feed-markdown",
        md_dir.to_str().unwrap(),
        "--watch",
        "--json",
    ]);
    assert_eq!(fed.code, 0, "{fed:?}");
    let statuses = fed.json();
    assert!(
        statuses.len() >= 6 && statuses.iter().all(|s| s["status"] == "ok"),
        "expected >= 6 split sections (including >32 KiB chunks): {statuses:?}"
    );

    let canon = fs::canonicalize(&md_dir).unwrap();
    let list = env.run(&["feed-markdown", "--list", "--json"]).first_json();
    assert_eq!(list["roots"], json!([canon.to_str().unwrap()]));

    let notes = env
        .run(&["recent", "--feeder", "note", "--limit", "20"])
        .json();
    assert!(
        notes.iter().all(|n| !n["snippet"]
            .as_str()
            .unwrap_or("")
            .contains("Outside Symlink")
            && !n["snippet"].as_str().unwrap_or("").contains("Git Ignored")),
        "ignored dirs and symlinks must never be ingested: {notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n["ref"].as_str().unwrap_or("").ends_with("#setup_2")),
        "duplicate heading should use _2 suffix: {notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n["ref"].as_str().unwrap_or("").ends_with("#huge_p2")),
        ">32 KiB section should split with _p2 suffix: {notes:?}"
    );

    // 3. Re-running `--no-cache` on unchanged file emits zero new revisions (all dup).
    let rerun = env.run(&[
        "feed-markdown",
        md_dir.to_str().unwrap(),
        "--no-cache",
        "--json",
    ]);
    assert_eq!(rerun.code, 0, "{rerun:?}");
    assert!(
        rerun.json().iter().all(|s| s["status"] == "dup"),
        "unchanged markdown must emit zero new revisions: {rerun:?}"
    );

    // 4. Edit ONLY `## Setup` -> `feed-sync` stores revision `-2` for that section ONLY!
    fs::write(
        &guide,
        format!(
            "# Overview\n\
             Initial overview.\n\
             ```sh\n\
             # not a heading inside fence\n\
             echo ok\n\
             ```\n\
             ## Setup\n\
             Setup version two beta.\n\
             ### Deep\n\
             Deep section.\n\
             ## Setup\n\
             Duplicate heading section.\n\
             # Huge\n\
             {big_body}"
        ),
    )
    .unwrap();
    let rev2 = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(rev2["stored"], 1, "only edited section bumps to -2: {rev2}");
    let notes_v2 = env
        .run(&["recent", "--feeder", "note", "--limit", "20"])
        .json();
    assert!(
        notes_v2
            .iter()
            .any(|n| n["ref"].as_str().unwrap_or("").ends_with("#setup-2"))
    );

    // `context` automatically drops superseded v1 revision!
    let brief = env.run(&["context", "Setup"]);
    assert_eq!(brief.code, 0, "{brief:?}");
    assert!(brief.out.contains("Setup version two beta"), "{brief:?}");
    assert!(
        !brief.out.contains("Setup version one alpha"),
        "context must drop superseded v1 revision: {brief:?}"
    );

    // 5. Edit `## Setup` a third time -> revision `-3`!
    fs::write(
        &guide,
        format!(
            "# Overview\n\
             Initial overview.\n\
             ```sh\n\
             # not a heading inside fence\n\
             echo ok\n\
             ```\n\
             ## Setup\n\
             Setup version three gamma.\n\
             ### Deep\n\
             Deep section.\n\
             ## Setup\n\
             Duplicate heading section.\n\
             # Huge\n\
             {big_body}"
        ),
    )
    .unwrap();
    let rev3 = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(rev3["stored"], 1, "third edit bumps to -3: {rev3}");
    let notes_v3 = env
        .run(&["recent", "--feeder", "note", "--limit", "20"])
        .json();
    assert!(
        notes_v3
            .iter()
            .any(|n| n["ref"].as_str().unwrap_or("").ends_with("#setup-3"))
    );

    // 6. Pause notes -> edits are NOT synced!
    assert_eq!(env.run(&["source", "pause", "notes"]).code, 0);
    fs::write(md_dir.join("paused.md"), "# Paused\nShould not store\n").unwrap();
    let paused_sync = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(paused_sync["stored"], 0, "{paused_sync}");

    // 7. Resume notes & `--unwatch` -> stops watching folder.
    assert_eq!(env.run(&["source", "resume", "notes"]).code, 0);
    let unw = env
        .run(&[
            "feed-markdown",
            md_dir.to_str().unwrap(),
            "--unwatch",
            "--json",
        ])
        .first_json();
    assert_eq!(unw["watched"], false);
    assert_eq!(unw["changed"], true);
    assert_eq!(
        env.run(&["feed-markdown", "--list", "--json"]).first_json()["roots"],
        json!([])
    );
    let after_unwatch = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(
        after_unwatch["stored"], 0,
        "unwatched folder must not sync: {after_unwatch}"
    );
}

/// Verifies Aider adapter is OFF by default even when `transcripts` is ON,
/// collects `.aider.input.history` when opted in via `--enable-adapter aider`,
/// and stops collecting when disabled via `--disable-adapter aider`.
#[test]
fn aider_adapter_defaults_off_and_toggles_via_feed_sync() {
    let env = SyncEnv::new("aider-adapter");
    env.enable(&["transcripts"]);

    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let ts_recent = now - time::Duration::hours(1);
    let ts_old = now - time::Duration::days(45);
    let fmt_aider = |dt: OffsetDateTime| {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.123456",
            dt.year(),
            u8::from(dt.month()),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        )
    };

    let aider_file = env.root().join(".aider.input.history");
    fs::write(
        &aider_file,
        format!(
            "# {}\n+Old prompt beyond 30 days\n\n\
             # {}\n+Refactor HMAC stat cache\n+across two lines\n\n\
             # {}\n+secret token sk-ant-secret123456\n",
            fmt_aider(ts_old),
            fmt_aider(ts_recent),
            fmt_aider(ts_recent + time::Duration::minutes(1))
        ),
    )
    .unwrap();

    // Unknown adapter rejected with exit 64.
    let bad = env.run(&["feed-sync", "--enable-adapter", "nonexistent"]);
    assert_eq!(bad.code, 64, "{bad:?}");

    // Default OFF: `feed-sync` must NOT touch `.aider.input.history` even though `transcripts` is ON!
    let off = env.run(&["feed-sync", "--json"]).first_json();
    assert_eq!(off["stored"], 0, "aider must default OFF: {off}");
    assert_eq!(
        off["scanned_files"], 0,
        "aider file not scanned while OFF: {off}"
    );

    // Opt-in via `--enable-adapter aider`: collects recent non-secret prompt & filters secret.
    let on = env
        .run(&["feed-sync", "--enable-adapter", "aider", "--json"])
        .first_json();
    assert_eq!(on["stored"], 1, "{on}");
    assert_eq!(on["skipped_secrets"], 1, "{on}");

    let hits = env
        .run(&["recent", "--feeder", "transcript", "--limit", "10"])
        .json();
    assert_eq!(hits.len(), 1);
    assert!(hits[0]["ref"].as_str().unwrap_or("").starts_with("aider:"));
    assert_eq!(
        hits[0]["snippet"],
        "Refactor HMAC stat cache\nacross two lines"
    );

    // Disable adapter -> newly appended prompt is ignored.
    let mut f = OpenOptions::new().append(true).open(&aider_file).unwrap();
    writeln!(
        f,
        "\n# {}\n+Should not ingest after disable\n",
        fmt_aider(ts_recent + time::Duration::minutes(5))
    )
    .unwrap();
    let disabled = env
        .run(&["feed-sync", "--disable-adapter", "aider", "--json"])
        .first_json();
    assert_eq!(disabled["stored"], 0, "{disabled}");
    assert_eq!(
        env.run(&["recent", "--feeder", "transcript", "--limit", "10"])
            .json()
            .len(),
        1
    );
}

/// Verifies exact RPC `"sync"` wire contract, selective `feeders` filtering,
/// off/paused consent enforcement, and steady tick with `dirty_files == 0`,
/// `complete == true`, and **0 writer opens** while an external `Reader` holds `LOCK_SH`.
#[test]
fn rpc_sync_steady_tick_filters_feeders_and_succeeds_with_active_reader() {
    let env = SyncEnv::new("rpc-sync");
    env.enable(&["shell", "transcripts", "codex", "notes"]);
    // Keep `cursor` OFF intentionally!

    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let ts = (now - time::Duration::hours(2)).format(&Rfc3339).unwrap();
    let unix = (now - time::Duration::hours(2)).unix_timestamp();

    fs::write(
        env.root().join(".zsh_history"),
        format!(": {unix}:0;cargo test --locked\n"),
    )
    .unwrap();
    let cdir = env.root().join(".claude/projects/rpc-proj");
    fs::create_dir_all(&cdir).unwrap();
    fs::write(
        cdir.join("s1.jsonl"),
        format!(
            "{}\n",
            claude_line("rpc-c-1", &ts, "RPC sync claude prompt")
        ),
    )
    .unwrap();
    let thread = "eeeeeeee-5555-4555-8555-eeeeeeeeeeee";
    let xdir = env.root().join(".codex/sessions/2026/10/14");
    fs::create_dir_all(&xdir).unwrap();
    fs::write(
        xdir.join(format!("rollout-{thread}.jsonl")),
        format!(
            "{}\n{}\n",
            codex_meta(thread, &ts),
            codex_user(&ts, "RPC sync codex prompt")
        ),
    )
    .unwrap();
    let sess = "ffffffff-6666-4666-8666-ffffffffffff";
    let udir = env
        .root()
        .join(format!(".cursor/projects/rpc/agent-transcripts/{sess}"));
    fs::create_dir_all(&udir).unwrap();
    fs::write(
        udir.join(format!("{sess}.jsonl")),
        format!("{}\n", cursor_user(&ts, "Cursor OFF must never sync")),
    )
    .unwrap();
    let mdir = env.root().join("rpc-md");
    fs::create_dir_all(&mdir).unwrap();
    fs::write(mdir.join("spec.md"), "# RPC Spec\nMarkdown note body\n").unwrap();
    assert_eq!(
        env.run(&["feed-markdown", mdir.to_str().unwrap(), "--watch", "--json"])
            .code,
        0
    );

    backdate(&env.root().join(".zsh_history"), 60);
    backdate_tree(&env.root().join(".claude"), 60);
    backdate_tree(&env.root().join(".codex"), 60);
    backdate_tree(&env.root().join(".cursor"), 60);
    backdate_tree(&mdir, 60);

    let mut rpc = env.spawn_rpc(&[]);

    // 1. Filtered `feeders: ["shell", "cursor"]`: syncs ONLY `shell` (skips OFF `cursor`).
    let r1 = rpc.call(json!({
        "id": 1,
        "cmd": "sync",
        "feeders": ["shell", "cursor"],
        "budget_ms": 250,
        "no_cache": false
    }));
    assert_eq!(r1["id"], 1);
    assert_eq!(r1["ok"], true, "{r1}");
    assert_eq!(r1["result"]["stored"], 1, "{r1}");
    assert_eq!(r1["result"]["scanned_files"], 1, "{r1}");
    assert_eq!(r1["result"]["complete"], true, "{r1}");

    // 2. Omitted `feeders`: syncs all remaining consented file feeders (claude + codex; md already stored).
    let r2 = rpc.call(json!({"id": 2, "cmd": "sync"}));
    assert_eq!(r2["ok"], true, "{r2}");
    assert_eq!(r2["result"]["stored"], 2, "{r2}");
    assert_eq!(r2["result"]["complete"], true, "{r2}");
    assert_eq!(
        r2["result"]["scanned_files"], 4,
        "shell+claude+codex+md=4: {r2}"
    );
    // Cursor remained OFF so zero cursor items exist.
    assert!(
        env.run(&["recent", "--feeder", "cursor", "--limit", "10"])
            .json()
            .is_empty()
    );

    // 3. Verify exact keys in wire contract.
    let obj = r2["result"].as_object().unwrap();
    for key in [
        "stored",
        "duplicates",
        "tombstoned",
        "skipped_secrets",
        "rejected",
        "complete",
        "dirty_files",
        "scanned_files",
    ] {
        assert!(
            obj.contains_key(key),
            "missing RPC sync result field {key}: {r2}"
        );
    }

    // 4. Pause `codex`, append a new Codex line, verify RPC `sync` skips paused feeder.
    assert_eq!(env.run(&["source", "pause", "codex"]).code, 0);
    let mut cf = OpenOptions::new()
        .append(true)
        .open(xdir.join(format!("rollout-{thread}.jsonl")))
        .unwrap();
    writeln!(cf, "{}", codex_user(&ts, "Paused codex must not sync")).unwrap();
    let r3 = rpc.call(json!({"id": 3, "cmd": "sync"}));
    assert_eq!(r3["ok"], true, "{r3}");
    assert_eq!(r3["result"]["stored"], 0, "paused codex skipped: {r3}");
    drop(rpc);

    // 5. Steady tick with an external active `Reader` holding `LOCK_SH` and `--wait 0`:
    // proves zero writer opens (Engine::open would immediately fail with `journal_writer_already_open`).
    let paths = Paths::under(&env.home).unwrap();
    let _active_reader = Reader::open(&paths, Rc::new(MonotonicClock::default()), Duration::ZERO)
        .expect("external shared reader");

    let db_path = env.home.join("agents/journal.db");
    let before_meta = fs::metadata(&db_path).unwrap();

    let mut rpc_wait0 = env.spawn_rpc(&["--wait", "0"]);
    // First tick warms in-memory DirListingCache; second tick is full steady state.
    let warm = rpc_wait0.call(json!({"id": 10, "cmd": "sync"}));
    assert_eq!(
        warm["ok"], true,
        "steady sync must not need writer lock: {warm}"
    );
    assert_eq!(warm["result"]["dirty_files"], 0, "{warm}");
    assert_eq!(warm["result"]["complete"], true, "{warm}");
    assert_eq!(warm["result"]["stored"], 0, "{warm}");
    assert_eq!(
        warm["result"]["scanned_files"], 3,
        "shell+claude+md=3: {warm}"
    );

    let steady = rpc_wait0.call(json!({"id": 11, "cmd": "sync"}));
    assert_eq!(steady["ok"], true, "{steady}");
    assert_eq!(steady["result"]["dirty_files"], 0, "{steady}");
    assert_eq!(steady["result"]["complete"], true, "{steady}");
    assert_eq!(steady["result"]["stored"], 0, "{steady}");
    assert_eq!(steady["result"]["scanned_files"], 3, "{steady}");

    let after_meta = fs::metadata(&db_path).unwrap();
    assert_eq!(
        (
            before_meta.len(),
            before_meta.mtime(),
            before_meta.mtime_nsec()
        ),
        (
            after_meta.len(),
            after_meta.mtime(),
            after_meta.mtime_nsec()
        ),
        "journal.db must remain completely untouched on steady ticks"
    );
}

#[test]
fn markdown_numbered_headings_forget_and_revision_isolation() {
    let env = SyncEnv::new("md-phases");
    env.enable(&["notes"]);

    let docs = env.root().join("phases");
    fs::create_dir_all(&docs).unwrap();
    let plan = docs.join("plan.md");
    fs::write(
        &plan,
        "## Phase\nInitial phase alpha details\n\n## Phase 2\nSecond phase beta details\n",
    )
    .unwrap();
    let first = env.run(&[
        "feed-markdown",
        docs.to_str().unwrap(),
        "--watch",
        "--no-cache",
    ]);
    assert_eq!(first.code, 0, "{first:?}");
    let first_rows = first.json();
    assert_eq!(first_rows.len(), 2, "{first_rows:?}");

    let recent = env.run(&["recent", "--limit", "10"]).json();
    assert_eq!(recent.len(), 2, "{recent:?}");
    let phase1 = recent
        .iter()
        .find(|r| r["ref"].as_str().unwrap().ends_with("#phase"))
        .expect("phase 1 note");
    let phase2 = recent
        .iter()
        .find(|r| r["ref"].as_str().unwrap().ends_with("#phase_2"))
        .expect("phase 2 note");
    assert_ne!(phase1["id"], phase2["id"]);

    // Forget `## Phase`; re-syncing MUST NOT resurrect `## Phase` as `#phase-3` or touch `## Phase 2`.
    assert_eq!(
        env.run(&["forget", "--id", phase1["id"].as_str().unwrap()])
            .code,
        0
    );
    let after_forget = env.run(&["feed-sync", "--no-cache", "--json"]).first_json();
    assert_eq!(after_forget["stored"], 0, "{after_forget}");
    assert_eq!(after_forget["tombstoned"], 1, "{after_forget}");
    let remaining = env.run(&["recent", "--limit", "10"]).json();
    assert_eq!(remaining.len(), 1, "{remaining:?}");
    assert!(
        remaining[0]["ref"].as_str().unwrap().ends_with("#phase_2"),
        "{remaining:?}"
    );

    // Edit `## Phase 2`: MUST store `#phase_2-2` and supersede `#phase_2` cleanly in `context`.
    fs::write(
        &plan,
        "## Phase\nInitial phase alpha details\n\n## Phase 2\nUpdated phase gamma details\n",
    )
    .unwrap();
    let after_edit = env.run(&["feed-sync", "--no-cache", "--json"]).first_json();
    assert_eq!(after_edit["stored"], 1, "{after_edit}");
    assert_eq!(after_edit["tombstoned"], 1, "{after_edit}");

    let ctx = env.run(&["context", "phase"]);
    assert_eq!(ctx.code, 0, "{ctx:?}");
    assert!(
        ctx.out.contains("Updated phase gamma details"),
        "{}",
        ctx.out
    );
    assert!(
        !ctx.out.contains("Second phase beta details"),
        "superseded Phase 2 revision must be dropped: {}",
        ctx.out
    );
    assert!(
        !ctx.out.contains("Initial phase alpha details"),
        "forgotten Phase 1 must never appear: {}",
        ctx.out
    );
}

#[test]
fn feed_markdown_forget_survives_file_rename_and_heading_edit() {
    let env = SyncEnv::new("md-body-tombstone");
    env.enable(&["notes"]);

    let docs = env.root().join("private_notes");
    fs::create_dir_all(&docs).unwrap();
    let original = docs.join("private.md");
    fs::write(
        &original,
        "## Private Plan\nForgotten canary body zeta9941 must stay buried.\n\n## Public Plan\nPublic canary body alpha1102 stays searchable.\n",
    )
    .unwrap();

    let first = env.run(&[
        "feed-markdown",
        docs.to_str().unwrap(),
        "--watch",
        "--no-cache",
    ]);
    assert_eq!(first.code, 0, "{first:?}");

    let hits = env.run(&["search", "zeta9941", "--json"]).json();
    assert_eq!(hits.len(), 1, "{hits:?}");
    let private_id = hits[0]["id"].as_str().unwrap().to_owned();

    // Forget the private section.
    assert_eq!(env.run(&["forget", "--id", &private_id]).code, 0);

    // 1. Rename the Markdown file: forgotten body MUST NOT come back on sync.
    let renamed = docs.join("private-renamed.md");
    fs::rename(&original, &renamed).unwrap();
    let after_rename = env.run(&["feed-sync", "--no-cache", "--json"]).first_json();
    assert_eq!(
        after_rename["stored"], 1,
        "only Public Plan (new path ref) may store: {after_rename}"
    );
    assert_eq!(after_rename["tombstoned"], 1, "{after_rename}");
    assert!(
        env.run(&["search", "zeta9941", "--json"]).json().is_empty(),
        "renamed file must not resurrect forgotten Markdown body"
    );

    // 2. Edit ONLY the heading over the same forgotten body: MUST still stay tombstoned.
    fs::write(
        &renamed,
        "## Completely Different Heading\nForgotten canary body zeta9941 must stay buried.\n\n## Public Plan\nPublic canary body alpha1102 stays searchable.\n",
    )
    .unwrap();
    let after_heading = env.run(&["feed-sync", "--no-cache", "--json"]).first_json();
    assert_eq!(after_heading["stored"], 0, "{after_heading}");
    assert_eq!(after_heading["tombstoned"], 1, "{after_heading}");
    assert!(
        env.run(&["search", "zeta9941", "--json"]).json().is_empty(),
        "heading edit must not resurrect forgotten Markdown body"
    );

    // 3. Replace the body with genuinely new content under the new heading: MUST store cleanly.
    fs::write(
        &renamed,
        "## Completely Different Heading\nFresh non-forgotten body omega7723.\n\n## Public Plan\nPublic canary body alpha1102 stays searchable.\n",
    )
    .unwrap();
    let after_new_body = env.run(&["feed-sync", "--no-cache", "--json"]).first_json();
    assert_eq!(after_new_body["stored"], 1, "{after_new_body}");
    assert_eq!(env.run(&["search", "omega7723", "--json"]).json().len(), 1);
}
