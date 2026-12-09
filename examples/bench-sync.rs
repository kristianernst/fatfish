//! Synthetic Wave 6.2 sync engine benchmarks. Temp homes only, zero network,
//! zero host paths touched.
//!
//! Run with:
//!   cargo build --release --bin fatfish && cargo run --release --example bench-sync
//! (Also auto-builds the sibling `fatfish` binary if missing.)

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Paths, Reader};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const TARGET_CORPUS_BYTES: usize = 577 * 1024 * 1024;
const CORPUS_FILES: usize = 136;
const LARGE_TREE_DIRS: usize = 700;
const LARGE_TREE_FILES: usize = 1_200;
const APPEND_BYTES: usize = 1024 * 1024;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Result<Self, String> {
        let now_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "fatfish-bench-sync-{tag}-{}-{now_ns}",
            std::process::id()
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| e.to_string())?;
        Ok(Self(fs::canonicalize(path).map_err(|e| e.to_string())?))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct RpcClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl RpcClient {
    fn spawn(bin: &Path, root: &Path, home: &Path) -> Result<Self, String> {
        let mut cmd = isolated_cmd(bin, root);
        cmd.args(["rpc", "--home"])
            .arg(home)
            .args(["--wait", "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("spawn rpc: {e}"))?;
        let stdin = child.stdin.take().ok_or("rpc stdin missing")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("rpc stdout missing")?);
        Ok(Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        })
    }

    fn sync(&mut self, budget_ms: u64, no_cache: bool) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({
            "id": id,
            "cmd": "sync",
            "budget_ms": budget_ms,
            "no_cache": no_cache,
        });
        writeln!(self.stdin, "{req}").map_err(|e| format!("rpc write: {e}"))?;
        self.stdin.flush().map_err(|e| format!("rpc flush: {e}"))?;
        let mut line = String::new();
        let n = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| format!("rpc read: {e}"))?;
        if n == 0 {
            return Err("rpc closed unexpectedly".into());
        }
        let reply: Value =
            serde_json::from_str(line.trim()).map_err(|e| format!("rpc json: {e}: {line}"))?;
        if reply.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(format!("rpc error reply: {reply}"));
        }
        Ok(reply["result"].clone())
    }
}

impl Drop for RpcClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn isolated_cmd(bin: &Path, root: &Path) -> Command {
    let mut cmd = Command::new(bin);
    cmd.current_dir(root)
        .env("HOME", root)
        .env_remove("FATFISH_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env_remove("HISTFILE")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("CURSOR_CONFIG_DIR")
        .env_remove("AIDER_INPUT_HISTORY_FILE");
    cmd
}

fn run_cli(bin: &Path, root: &Path, home: &Path, args: &[&str]) -> Result<Value, String> {
    let mut cmd = isolated_cmd(bin, root);
    cmd.args(args)
        .arg("--home")
        .arg(home)
        .arg("--json")
        .stdin(Stdio::null());
    let output = cmd.output().map_err(|e| format!("run cli {args:?}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cli {args:?} failed ({}): stdout={} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let out = String::from_utf8_lossy(&output.stdout);
    let line = out.lines().next().unwrap_or("{}");
    serde_json::from_str(line).map_err(|e| format!("cli json {args:?}: {e}: {line}"))
}

fn resolve_fatfish_bin() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("FATFISH_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Ok(p);
        }
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let profile_dir = exe
        .parent()
        .and_then(Path::parent)
        .ok_or("unexpected example executable layout")?;
    let candidate = profile_dir.join("fatfish");
    if candidate.is_file() {
        return Ok(candidate);
    }
    let is_release = profile_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "release");
    let mut build = Command::new("cargo");
    build.args(["build", "--locked", "--bin", "fatfish"]);
    if is_release {
        build.arg("--release");
    }
    let status = build
        .status()
        .map_err(|e| format!("failed to build fatfish binary: {e}"))?;
    if !status.success() || !candidate.is_file() {
        return Err(format!("could not build {}", candidate.display()));
    }
    Ok(candidate)
}

fn backdate_path(path: &Path, secs_ago: i64) -> Result<(), String> {
    let cpath = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs() as i64;
    let target = now.saturating_sub(secs_ago);
    let times = [
        libc::timespec {
            tv_sec: target,
            tv_nsec: 0,
        },
        libc::timespec {
            tv_sec: target,
            tv_nsec: 0,
        },
    ];
    // SAFETY: `cpath` is a valid NUL-terminated path and `times` points to a 2-element array.
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0) };
    if rc != 0 {
        return Err(format!(
            "utimensat({}): {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn backdate_tree(root: &Path, secs_ago: i64) -> Result<(), String> {
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        dirs.push(dir.clone());
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if let Ok(ft) = entry.file_type() {
                if ft.is_dir() {
                    stack.push(p);
                } else if ft.is_file() {
                    backdate_path(&p, secs_ago)?;
                }
            }
        }
    }
    for dir in dirs.into_iter().rev() {
        backdate_path(&dir, secs_ago)?;
    }
    Ok(())
}

fn child_max_rss_bytes() -> Result<u64, String> {
    let mut usage: libc::rusage = std::mem::MaybeUninit::zeroed().assume_init_or_default();
    // SAFETY: `usage` is a valid mutable `libc::rusage` pointer.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &raw mut usage) };
    if rc != 0 {
        return Err(format!(
            "getrusage(RUSAGE_CHILDREN): {}",
            std::io::Error::last_os_error()
        ));
    }
    #[cfg(target_os = "macos")]
    {
        Ok(usage.ru_maxrss as u64)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok((usage.ru_maxrss as u64) * 1024)
    }
}

trait ZeroInitRusage {
    fn assume_init_or_default(self) -> libc::rusage;
}

impl ZeroInitRusage for std::mem::MaybeUninit<libc::rusage> {
    fn assume_init_or_default(self) -> libc::rusage {
        // SAFETY: `libc::rusage` is a plain C struct where all-zero is a valid representation.
        unsafe { self.assume_init() }
    }
}

fn percentile(sorted: &[Duration], pct: usize) -> Duration {
    sorted[(pct * sorted.len()).div_ceil(100) - 1]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn init_sources(bin: &Path, root: &Path, home: &Path, sources: &[&str]) -> Result<(), String> {
    run_cli(bin, root, home, &["init"])?;
    for src in sources {
        run_cli(bin, root, home, &["source", "enable", src])?;
    }
    Ok(())
}

/// Builds a 577 MiB / 136-file synthetic multi-feeder corpus (1 shell history,
/// 80 Claude Code JSONL files, 45 Codex rollouts, 10 Cursor transcripts) and
/// returns `(total_bytes, total_files, append_target_claude_file)`.
fn build_577m_corpus(root: &Path) -> Result<(usize, usize, PathBuf), String> {
    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let ts_unix = (now - time::Duration::hours(2)).unix_timestamp();
    let ts_rfc = (now - time::Duration::hours(2))
        .format(&Rfc3339)
        .map_err(|e| e.to_string())?;

    let mut total_bytes = 0usize;
    let mut total_files = 0usize;

    // 1. Shell history (1 file, ~32 KiB / ~500 recent commands)
    {
        let hist = root.join(".zsh_history");
        let mut w =
            BufWriter::with_capacity(64 * 1024, File::create(&hist).map_err(|e| e.to_string())?);
        let mut written = 0usize;
        for i in 0..500usize {
            let line = format!(
                ": {}:0;cargo test --package fatfish case_{i:04}\n",
                ts_unix + (i as i64)
            );
            w.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
            written += line.len();
        }
        w.flush().map_err(|e| e.to_string())?;
        total_bytes += written;
        total_files += 1;
    }

    let remaining = TARGET_CORPUS_BYTES.saturating_sub(total_bytes);
    let claude_count = 80usize;
    let codex_count = 45usize;
    let cursor_count = 10usize;
    assert_eq!(1 + claude_count + codex_count + cursor_count, CORPUS_FILES);

    // Reusable ~8 KiB realistic assistant/tool JSONL padding lines.
    let pad_text = "x".repeat(7_900);
    let claude_assistant_line = format!(
        r#"{{"type":"assistant","uuid":"a-pad","timestamp":"{ts_rfc}","message":{{"role":"assistant","content":[{{"type":"text","text":"{pad_text}"}}]}}}}"#
    ) + "\n";
    let codex_assistant_line = format!(
        r#"{{"timestamp":"{ts_rfc}","type":"response_item","payload":{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{pad_text}"}}]}}}}"#
    ) + "\n";
    let cursor_assistant_line = format!(
        r#"{{"role":"assistant","message":{{"content":[{{"type":"text","text":"{pad_text}"}}]}}}}"#
    ) + "\n";

    let per_cursor = 1_700 * 1024usize;
    let cursor_total_target = per_cursor * cursor_count;
    let per_codex = 3_600 * 1024usize;
    let codex_total_target = per_codex * codex_count;
    let claude_total_target = remaining.saturating_sub(cursor_total_target + codex_total_target);
    let per_claude = claude_total_target / claude_count;

    let mut append_target = PathBuf::new();

    // 2. Claude Code (80 files across 8 projects)
    for i in 0..claude_count {
        let proj = root
            .join(".claude")
            .join("projects")
            .join(format!("proj-{}", i % 8));
        fs::create_dir_all(&proj).map_err(|e| e.to_string())?;
        let path = proj.join(format!("session-{i:03}.jsonl"));
        if i == 0 {
            append_target = path.clone();
        }
        let target = if i + 1 == claude_count {
            claude_total_target - per_claude * (claude_count - 1) + 1024 * 1024
        } else {
            per_claude
        };
        let mut w =
            BufWriter::with_capacity(256 * 1024, File::create(&path).map_err(|e| e.to_string())?);
        let u1 = format!(
            r#"{{"type":"user","uuid":"c-{i}-1","timestamp":"{ts_rfc}","cwd":"/tmp/proj-{}","message":{{"role":"user","content":"Inspect streaming sync slice {i}"}}}}"#,
            i % 8
        ) + "\n";
        let u2 = format!(
            r#"{{"type":"user","uuid":"c-{i}-2","timestamp":"{ts_rfc}","cwd":"/tmp/proj-{}","message":{{"role":"user","content":"Verify cache invalidation case {i}"}}}}"#,
            i % 8
        ) + "\n";
        w.write_all(u1.as_bytes()).map_err(|e| e.to_string())?;
        let mut written = u1.len();
        while written + claude_assistant_line.len() + u2.len() <= target {
            w.write_all(claude_assistant_line.as_bytes())
                .map_err(|e| e.to_string())?;
            written += claude_assistant_line.len();
        }
        w.write_all(u2.as_bytes()).map_err(|e| e.to_string())?;
        written += u2.len();
        w.flush().map_err(|e| e.to_string())?;
        total_bytes += written;
        total_files += 1;
    }

    // 3. Codex CLI (45 files across 9 date folders)
    for i in 0..codex_count {
        let day_dir = root
            .join(".codex")
            .join("sessions")
            .join("2026")
            .join("10")
            .join(format!("{:02}", 1 + (i % 9)));
        fs::create_dir_all(&day_dir).map_err(|e| e.to_string())?;
        let thread = format!("11111111-1111-4111-8111-{i:012}");
        let path = day_dir.join(format!("rollout-{i:03}-{thread}.jsonl"));
        let mut w =
            BufWriter::with_capacity(256 * 1024, File::create(&path).map_err(|e| e.to_string())?);
        let meta = format!(
            r#"{{"timestamp":"{ts_rfc}","type":"session_meta","payload":{{"id":"{thread}","session_id":"{thread}","parent_thread_id":null,"cwd":"/tmp/codex-{}"}}}}"#,
            i % 5
        ) + "\n";
        let u1 = format!(
            r#"{{"timestamp":"{ts_rfc}","type":"response_item","payload":{{"type":"message","role":"user","content":[{{"type":"input_text","text":"Benchmark codex rollout {i}"}}]}}}}"#
        ) + "\n";
        w.write_all(meta.as_bytes()).map_err(|e| e.to_string())?;
        w.write_all(u1.as_bytes()).map_err(|e| e.to_string())?;
        let mut written = meta.len() + u1.len();
        while written + codex_assistant_line.len() <= per_codex {
            w.write_all(codex_assistant_line.as_bytes())
                .map_err(|e| e.to_string())?;
            written += codex_assistant_line.len();
        }
        w.flush().map_err(|e| e.to_string())?;
        total_bytes += written;
        total_files += 1;
    }

    // 4. Cursor CLI (10 files)
    for i in 0..cursor_count {
        let sess_id = format!("22222222-2222-4222-8222-{i:012}");
        let dir = root
            .join(".cursor")
            .join("projects")
            .join(format!("cur-{i}"))
            .join("agent-transcripts")
            .join(&sess_id);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{sess_id}.jsonl"));
        let mut w =
            BufWriter::with_capacity(256 * 1024, File::create(&path).map_err(|e| e.to_string())?);
        let u1 = format!(
            r#"{{"role":"user","timestamp":"{ts_rfc}","message":{{"content":[{{"type":"text","text":"<user_query>Benchmark cursor session {i}</user_query>"}}]}}}}"#
        ) + "\n";
        w.write_all(u1.as_bytes()).map_err(|e| e.to_string())?;
        let mut written = u1.len();
        while written + cursor_assistant_line.len() <= per_cursor {
            w.write_all(cursor_assistant_line.as_bytes())
                .map_err(|e| e.to_string())?;
            written += cursor_assistant_line.len();
        }
        w.flush().map_err(|e| e.to_string())?;
        total_bytes += written;
        total_files += 1;
    }

    // Backdate files & dirs by 60s so steady ticks are cleanly outside the 2s racy window.
    backdate_path(&root.join(".zsh_history"), 60)?;
    backdate_tree(&root.join(".claude"), 60)?;
    backdate_tree(&root.join(".codex"), 60)?;
    backdate_tree(&root.join(".cursor"), 60)?;

    Ok((total_bytes, total_files, append_target))
}

/// Builds a synthetic 1,200-file / 700-directory Claude projects tree.
fn build_1200_files_700_dirs(root: &Path) -> Result<(), String> {
    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let ts_rfc = (now - time::Duration::hours(1))
        .format(&Rfc3339)
        .map_err(|e| e.to_string())?;
    let projects_root = root.join(".claude").join("projects");
    fs::create_dir_all(&projects_root).map_err(|e| e.to_string())?;

    for d in 0..LARGE_TREE_DIRS {
        let dir = projects_root.join(format!("p-{d:03}"));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    for f in 0..LARGE_TREE_FILES {
        let d = f % LARGE_TREE_DIRS;
        let path = projects_root
            .join(format!("p-{d:03}"))
            .join(format!("s-{f:04}.jsonl"));
        let body = format!(
            r#"{{"type":"user","uuid":"tree-{f}","timestamp":"{ts_rfc}","cwd":"/tmp/p-{d:03}","message":{{"role":"user","content":"Tree steady sync file {f}"}}}}"#
        ) + "\n";
        fs::write(&path, body).map_err(|e| e.to_string())?;
    }
    backdate_tree(&root.join(".claude"), 60)?;
    Ok(())
}

fn append_1mib_claude(path: &Path, iter: usize) -> Result<(), String> {
    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let ts_rfc = (now - time::Duration::seconds(5))
        .format(&Rfc3339)
        .map_err(|e| e.to_string())?;
    let mut file = OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut w = BufWriter::with_capacity(256 * 1024, &mut file);
    let user_line = format!(
        r#"{{"type":"user","uuid":"append-{iter}","timestamp":"{ts_rfc}","cwd":"/tmp/proj-0","message":{{"role":"user","content":"Incremental 1 MiB append prompt {iter}"}}}}"#
    ) + "\n";
    let pad = "y".repeat(7_900);
    let pad_line = format!(
        r#"{{"type":"assistant","uuid":"a-app-{iter}","timestamp":"{ts_rfc}","message":{{"role":"assistant","content":[{{"type":"text","text":"{pad}"}}]}}}}"#
    ) + "\n";
    w.write_all(user_line.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut written = user_line.len();
    while written < APPEND_BYTES {
        w.write_all(pad_line.as_bytes())
            .map_err(|e| e.to_string())?;
        written += pad_line.len();
    }
    w.flush().map_err(|e| e.to_string())?;
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("bench-sync: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let bin = resolve_fatfish_bin()?;
    println!("bench-sync binary={}", bin.display());

    // -------------------------------------------------------------------------
    // Corpus A: 577 MiB / 136 synthetic files
    // -------------------------------------------------------------------------
    let temp_a = TempDir::new("corpus577m")?;
    let home_a = temp_a.0.join("fatfish-home");
    let gen_start = Instant::now();
    let (corpus_bytes, corpus_files, append_target) = build_577m_corpus(&temp_a.0)?;
    init_sources(
        &bin,
        &temp_a.0,
        &home_a,
        &["shell", "transcripts", "codex", "cursor"],
    )?;
    println!(
        "corpus_a: {:.1} MiB ({corpus_bytes} bytes), {corpus_files} files generated in {:.2}s",
        corpus_bytes as f64 / (1024.0 * 1024.0),
        gen_start.elapsed().as_secs_f64()
    );

    // 4. Cold resumable 250 ms slice + peak RSS (`getrusage` RUSAGE_CHILDREN maxrss)
    let mut slices = 0usize;
    let mut first_slice_ms = 0.0f64;
    let mut first_slice_complete = false;
    let mut total_cold_stored = 0usize;
    let cold_start = Instant::now();
    loop {
        slices += 1;
        let t0 = Instant::now();
        let res = run_cli(
            &bin,
            &temp_a.0,
            &home_a,
            &["feed-sync", "--budget-ms", "250"],
        )?;
        let dt = ms(t0.elapsed());
        let complete = res["complete"].as_bool().unwrap_or(false);
        total_cold_stored += res["stored"].as_u64().unwrap_or(0) as usize;
        if slices == 1 {
            first_slice_ms = dt;
            first_slice_complete = complete;
        }
        if complete || slices >= 120 {
            if !complete {
                return Err("cold resumable sync did not complete within 120 slices".into());
            }
            break;
        }
    }
    let cold_total_ms = ms(cold_start.elapsed());
    let peak_rss_bytes = child_max_rss_bytes()?;
    let peak_rss_mib = peak_rss_bytes as f64 / (1024.0 * 1024.0);
    println!(
        "[4] cold_resumable_250ms: first_slice={first_slice_ms:.2} ms (complete={first_slice_complete}), \
         slices={slices}, total={cold_total_ms:.2} ms, stored={total_cold_stored}, \
         peak_rss={peak_rss_mib:.2} MiB ({peak_rss_bytes} bytes)"
    );

    // 1. Steady tick on 577 MiB / 136 files (RPC `sync` p50 & CLI `feed-sync` p50, writer opens = 0)
    // Hold a shared Reader lock on `home_a` while measuring: any `Engine::open` with `--wait 0`
    // would immediately fail with `journal_writer_already_open`, proving writer_opens == 0.
    {
        let paths_a = Paths::under(&home_a).map_err(|e| e.code.to_owned())?;
        let _shared_reader =
            Reader::open(&paths_a, Rc::new(MonotonicClock::default()), Duration::ZERO)
                .map_err(|e| e.code.to_owned())?;

        let mut rpc = RpcClient::spawn(&bin, &temp_a.0, &home_a)?;
        for _ in 0..3 {
            let r = rpc.sync(250, false)?;
            assert_eq!(r["dirty_files"].as_u64(), Some(0), "warmup dirty: {r}");
            assert_eq!(r["scanned_files"].as_u64(), Some(corpus_files as u64));
            assert_eq!(r["complete"].as_bool(), Some(true));
        }
        let mut rpc_samples = Vec::with_capacity(21);
        for _ in 0..21 {
            let t0 = Instant::now();
            let r = rpc.sync(250, false)?;
            rpc_samples.push(t0.elapsed());
            assert_eq!(r["dirty_files"].as_u64(), Some(0));
            assert_eq!(r["scanned_files"].as_u64(), Some(corpus_files as u64));
            assert_eq!(r["complete"].as_bool(), Some(true));
        }
        rpc_samples.sort();
        drop(rpc);

        for _ in 0..2 {
            let r = run_cli(&bin, &temp_a.0, &home_a, &["feed-sync", "--wait", "0"])?;
            assert_eq!(r["dirty_files"].as_u64(), Some(0));
        }
        let mut cli_samples = Vec::with_capacity(11);
        for _ in 0..11 {
            let t0 = Instant::now();
            let r = run_cli(&bin, &temp_a.0, &home_a, &["feed-sync", "--wait", "0"])?;
            cli_samples.push(t0.elapsed());
            assert_eq!(r["dirty_files"].as_u64(), Some(0));
            assert_eq!(r["scanned_files"].as_u64(), Some(corpus_files as u64));
            assert_eq!(r["complete"].as_bool(), Some(true));
        }
        cli_samples.sort();

        println!(
            "[1] steady_577m_136f: rpc_sync p50={:.2} ms p95={:.2} ms | \
             cli_feed_sync p50={:.2} ms p95={:.2} ms | writer_opens=0 (verified via held LOCK_SH)",
            ms(percentile(&rpc_samples, 50)),
            ms(percentile(&rpc_samples, 95)),
            ms(percentile(&cli_samples, 50)),
            ms(percentile(&cli_samples, 95)),
        );
    }

    // 3. Incremental 1 MiB append tick (p50) via warm RPC `sync`
    {
        let mut rpc = RpcClient::spawn(&bin, &temp_a.0, &home_a)?;
        // Prime DirListingCache and StatCache inside RPC session.
        let prime = rpc.sync(250, false)?;
        assert_eq!(prime["dirty_files"].as_u64(), Some(0));

        for w in 0..2usize {
            append_1mib_claude(&append_target, w)?;
            let r = rpc.sync(250, false)?;
            assert_eq!(r["stored"].as_u64(), Some(1), "append warmup: {r}");
            assert_eq!(r["complete"].as_bool(), Some(true));
        }
        let mut append_samples = Vec::with_capacity(11);
        for i in 2..13usize {
            append_1mib_claude(&append_target, i)?;
            let t0 = Instant::now();
            let r = rpc.sync(250, false)?;
            append_samples.push(t0.elapsed());
            assert_eq!(r["stored"].as_u64(), Some(1), "append sample {i}: {r}");
            assert_eq!(r["dirty_files"].as_u64(), Some(1), "append sample {i}: {r}");
            assert_eq!(r["complete"].as_bool(), Some(true));
        }
        append_samples.sort();
        println!(
            "[3] incremental_1mib_append: rpc_sync p50={:.2} ms p95={:.2} ms (tailing 1 MiB only)",
            ms(percentile(&append_samples, 50)),
            ms(percentile(&append_samples, 95)),
        );
    }

    // -------------------------------------------------------------------------
    // Corpus B: 1,200 files / 700 directories
    // -------------------------------------------------------------------------
    let temp_b = TempDir::new("tree1200f700d")?;
    let home_b = temp_b.0.join("fatfish-home");
    build_1200_files_700_dirs(&temp_b.0)?;
    init_sources(&bin, &temp_b.0, &home_b, &["transcripts"])?;

    // Drain initial cold sync to populate feed-stat.v1.
    for _ in 0..60 {
        let r = run_cli(
            &bin,
            &temp_b.0,
            &home_b,
            &["feed-sync", "--budget-ms", "5000"],
        )?;
        if r["complete"].as_bool() == Some(true) {
            break;
        }
    }

    // 2. Steady tick on 1,200 files / 700 dirs (p50, writer_opens = 0)
    {
        let paths_b = Paths::under(&home_b).map_err(|e| e.code.to_owned())?;
        let _shared_reader =
            Reader::open(&paths_b, Rc::new(MonotonicClock::default()), Duration::ZERO)
                .map_err(|e| e.code.to_owned())?;

        let mut rpc = RpcClient::spawn(&bin, &temp_b.0, &home_b)?;
        for _ in 0..3 {
            let r = rpc.sync(250, false)?;
            assert_eq!(r["dirty_files"].as_u64(), Some(0));
            assert_eq!(r["scanned_files"].as_u64(), Some(LARGE_TREE_FILES as u64));
            assert_eq!(r["complete"].as_bool(), Some(true));
        }
        let mut rpc_samples = Vec::with_capacity(21);
        for _ in 0..21 {
            let t0 = Instant::now();
            let r = rpc.sync(250, false)?;
            rpc_samples.push(t0.elapsed());
            assert_eq!(r["dirty_files"].as_u64(), Some(0));
            assert_eq!(r["scanned_files"].as_u64(), Some(LARGE_TREE_FILES as u64));
            assert_eq!(r["complete"].as_bool(), Some(true));
        }
        rpc_samples.sort();
        drop(rpc);

        for _ in 0..2 {
            let r = run_cli(&bin, &temp_b.0, &home_b, &["feed-sync", "--wait", "0"])?;
            assert_eq!(r["dirty_files"].as_u64(), Some(0));
        }
        let mut cli_samples = Vec::with_capacity(11);
        for _ in 0..11 {
            let t0 = Instant::now();
            let r = run_cli(&bin, &temp_b.0, &home_b, &["feed-sync", "--wait", "0"])?;
            cli_samples.push(t0.elapsed());
            assert_eq!(r["dirty_files"].as_u64(), Some(0));
            assert_eq!(r["scanned_files"].as_u64(), Some(LARGE_TREE_FILES as u64));
            assert_eq!(r["complete"].as_bool(), Some(true));
        }
        cli_samples.sort();

        println!(
            "[2] steady_1200f_700d: rpc_sync p50={:.2} ms p95={:.2} ms | \
             cli_feed_sync p50={:.2} ms p95={:.2} ms | writer_opens=0",
            ms(percentile(&rpc_samples, 50)),
            ms(percentile(&rpc_samples, 95)),
            ms(percentile(&cli_samples, 50)),
            ms(percentile(&cli_samples, 95)),
        );
    }

    Ok(())
}
