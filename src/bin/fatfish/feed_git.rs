//! `fatfish feed-git`: the last 30 days of commits, and an opt-in post-commit hook,
//! for one repo or, with `--global`, every repo through git's global `core.hooksPath`.
//!
//! A re-run stores nothing new because the journal dedupes on the commit sha
//! (`ref`). That is the resume cursor: an interrupted run sends the window
//! again and only the missing shas are stored. A cursor file would sit outside
//! the encrypted journal and would skip a commit after `forget`.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Hold, Paths, Reader, Reads, State, Status};
use fatfish::ids::Feeder;

use super::{Cli, Error, Fail};

const BATCH: usize = 500;
const CHUNK: usize = 100;
const MAX_SCAN_DEPTH: usize = 2;
const MAX_SCAN_REPOS: usize = 64;
const SCAN_SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    "DerivedData",
    "Library",
    "Applications",
    "venv",
    "__pycache__",
    "Pods",
];
const MARKER: &str = "fatfish-feed-git-hook";
const GAP_BUSY: &str =
    "Gap not recorded: the journal is busy. fatfish status won't show this failure.";

const HOOK_TAIL: &str = r#"repo=$(git -c core.fsmonitor=false rev-parse --show-toplevel 2>/dev/null) || exit "$status"
if [ -n "${FATFISH_HOOK_LOG:-}" ]; then
  log=$FATFISH_HOOK_LOG
elif [ -n "${FATFISH_HOME:-}" ]; then
  log=$FATFISH_HOME/feed-git-hook.log
elif [ -n "${HOME:-}" ]; then
  log=$HOME/.local/share/fatfish/feed-git-hook.log
else
  log=/tmp/fatfish-feed-git-hook.log
fi
mkdir -p "$(dirname "$log")" 2>/dev/null || true
fatfish feed-git "$repo" </dev/null >>"$log" 2>&1 &
exit "$status"
"#;

/// Every hook git runs from `core.hooksPath` (githooks(5)). The global dir
/// forwards each one to the repo's own `hooks/`, which that setting hides.
const HOOK_NAMES: &[&str] = &[
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

// `--git-common-dir`, not `--git-path hooks`: the latter resolves to the global dir.
// The repo's hook is skipped when it is this forwarder: the same file or a file in
// this dir (`.git/hooks` symlinked here). FATFISH_HOOK_FORWARDED holds the chain of
// fatfish forwarders (files with the marker) forwarded to, by real path. A forwarder
// that finds itself on it was reached through another (a copied forwarder) and stops
// there. Any other repo hook is never put on the chain and always runs: it is often
// one user script shared by many repos, and a commit made in another repo from
// inside it must meet that repo's hooks.
// The chain is `:`-separated, so a hook path containing `:` can match a longer
// entry by mistake; the only effect is that a forwarder at such a path stops early.
// With `here` empty (no real path), the dir and chain checks are skipped: an empty
// `here` would match every hook as "in this dir".
const REPO_HOOK: &str = r#"own=$(git -c core.fsmonitor=false rev-parse --path-format=absolute --git-common-dir 2>/dev/null)/hooks/$(basename "$0")
real() {
  if command -v realpath >/dev/null 2>&1; then
    realpath "$1" 2>/dev/null
  else
    real_dir=$(cd -P "$(dirname "$1")" 2>/dev/null && pwd -P) &&
      printf '%s/%s\n' "$real_dir" "$(basename "$1")"
  fi
}
here=$(real "$0")
there=$(real "$own")
nested=
case "$there" in
  ""|"$here") own= ;;
esac
if [ -n "$here" ]; then
  case ":${FATFISH_HOOK_FORWARDED:-}:" in
    *":$here:"*) nested=1 ;;
  esac
  case "$there" in
    "${here%/*}"/*) own= ;;
  esac
fi
if [ -n "$own" ] && grep -q @MARKER@ "$there" 2>/dev/null; then
  FATFISH_HOOK_FORWARDED=${FATFISH_HOOK_FORWARDED:-}:$there
  export FATFISH_HOOK_FORWARDED
fi
"#;

struct GitOut {
    code: u8,
    stdout: Vec<u8>,
}

struct Commit {
    sha: String,
    captured: String,
    message: String,
}

enum Outcome {
    TooBig,
    Exit(u8),
}

enum HookKind {
    Absent,
    Ours,
    Foreign,
}

extern "C" fn exit_on_signal(sig: libc::c_int) {
    let code = match sig {
        libc::SIGHUP => 129,
        libc::SIGINT => 130,
        libc::SIGTERM => 143,
        _ => 1,
    };
    // SAFETY: `_exit` is async-signal-safe. The handler does not read memory
    // and does not return, so the interrupted git wait cannot resume.
    unsafe { libc::_exit(code) }
}

fn arm_signals() {
    // SAFETY: `signal` only changes this process's disposition. A hook ignores
    // SIGHUP before exec so a background feed is not killed when the hook exits;
    // that ignored disposition is left in place. Otherwise the handler above runs.
    unsafe {
        for sig in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
            let previous = libc::signal(sig, libc::SIG_IGN);
            if previous != libc::SIG_IGN {
                libc::signal(sig, exit_on_signal as libc::sighandler_t);
            }
        }
    }
}

fn git_cmd() -> Command {
    let mut cmd = Command::new("git");
    cmd.args(["-c", "core.fsmonitor=false"]);
    cmd
}

fn run_git(repo: &Path, args: &[&str]) -> GitOut {
    let run = git_cmd()
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("LC_ALL", "C")
        .env("TZ", "UTC0")
        .output();
    let Ok(out) = run else {
        let _ = writeln!(std::io::stderr(), "feed-git: could not run git");
        return GitOut {
            code: 127,
            stdout: Vec::new(),
        };
    };
    let _ = std::io::stderr().write_all(&out.stderr);
    let code = match out.status.code() {
        Some(code) => u8::try_from(code).unwrap_or(1),
        None => {
            let sig = out.status.signal().unwrap_or(1);
            u8::try_from(128 + sig).unwrap_or(1)
        }
    };
    GitOut {
        code,
        stdout: out.stdout,
    }
}

fn text_line(stdout: &[u8]) -> String {
    String::from_utf8_lossy(stdout).trim().to_owned()
}

/// Drop the C0 controls the shell feeder dropped. Tab and newline stay in a
/// message; the folder name also loses tab, newline and DEL.
fn strip(bytes: &[u8], locator: bool) -> Vec<u8> {
    bytes
        .iter()
        .copied()
        .filter(|byte| match byte {
            0x01..=0x08 | 0x0b..=0x1f => false,
            b'\t' | b'\n' | 0x7f => !locator,
            _ => true,
        })
        .collect()
}

fn locator_name(toplevel: &str) -> String {
    let name = Path::new(toplevel.trim()).file_name().unwrap_or_default();
    String::from_utf8_lossy(&strip(name.as_encoded_bytes(), true)).into_owned()
}

fn parse_log(bytes: &[u8]) -> Vec<Commit> {
    let mut commits = Vec::new();
    for record in bytes.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let kept = strip(record, false);
        let text = String::from_utf8_lossy(&kept);
        let Some((sha, rest)) = text.split_once(' ') else {
            continue;
        };
        let (captured, message) = rest.split_once(' ').unwrap_or((rest, ""));
        commits.push(Commit {
            sha: sha.to_owned(),
            captured: captured.to_owned(),
            message: message.to_owned(),
        });
    }
    commits
}

fn commit_line(commit: &Commit, locator: &str) -> String {
    serde_json::to_string(&serde_json::json!({
        "v": 1,
        "feeder": "git",
        "text": commit.message,
        "ref": commit.sha,
        "locator": locator,
        "captured": commit.captured,
    }))
    .unwrap_or_default()
}

fn hook_script(chained: bool) -> String {
    let mut script = String::from("#!/bin/sh\n# fatfish-feed-git-hook\ntrap '' HUP\nstatus=0\n");
    if chained {
        script.push_str(
            "saved=$(dirname \"$0\")/post-commit.fatfish-saved\n\
             if [ -x \"$saved\" ]; then\n  \"$saved\" \"$@\" || status=$?\nfi\n",
        );
    }
    script.push_str(HOOK_TAIL);
    script
}

fn global_hook_script(name: &str) -> String {
    let mut script = format!(
        "#!/bin/sh\n# {MARKER}\n{}",
        REPO_HOOK.replace("@MARKER@", MARKER)
    );
    if name != "post-commit" {
        script.push_str("[ -x \"$own\" ] && exec \"$own\" \"$@\"\nexit 0\n");
        return script;
    }
    // A forwarder reached through another one leaves the feed to the first.
    script.push_str(
        "trap '' HUP\nstatus=0\nif [ -x \"$own\" ]; then\n  \"$own\" \"$@\" || status=$?\nfi\n\
         [ -n \"$nested\" ] && exit \"$status\"\n",
    );
    script.push_str(HOOK_TAIL);
    script
}

fn write_global_hooks(dir: &Path) -> std::io::Result<()> {
    // 0700, like `init`: with `--home DIR` this can be the first thing to create DIR.
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    for name in HOOK_NAMES {
        let path = dir.join(name);
        fs::write(&path, global_hook_script(name))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The global `core.hooksPath`, or `None` when it is unset.
fn global_hooks_path() -> Result<Option<PathBuf>, u8> {
    let out = run_git(
        Path::new("."),
        &["config", "--global", "--get", "core.hooksPath"],
    );
    match out.code {
        0 => Ok(Some(PathBuf::from(text_line(&out.stdout)))),
        1 => Ok(None),
        code => Err(code),
    }
}

fn classify(path: &Path) -> std::io::Result<HookKind> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HookKind::Absent),
        Err(error) => Err(error),
        Ok(_) => {
            let bytes = fs::read(path).unwrap_or_default();
            let ours = bytes
                .windows(MARKER.len())
                .any(|window| window == MARKER.as_bytes());
            Ok(if ours {
                HookKind::Ours
            } else {
                HookKind::Foreign
            })
        }
    }
}

fn write_hook(path: &Path, chained: bool) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, hook_script(chained))?;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)
}

fn chain_hook(path: &Path, saved: &Path) -> std::io::Result<()> {
    fs::rename(path, saved)?;
    if let Err(error) = write_hook(path, true) {
        let _ = fs::rename(saved, path);
        return Err(error);
    }
    Ok(())
}

fn hooks_dir(repo: &Path) -> Result<PathBuf, u8> {
    let out = run_git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    );
    if out.code != 0 {
        return Err(out.code);
    }
    Ok(PathBuf::from(text_line(&out.stdout)))
}

#[derive(Default)]
struct ScanCounts {
    repos: usize,
    stored: usize,
    duplicates: usize,
    rejected: usize,
    refusal: Option<Hold>,
}

fn discover_git_repos(
    roots: &[PathBuf],
    max_depth: usize,
    max_repos: usize,
) -> Result<Vec<PathBuf>, String> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for root in roots {
        let meta = fs::symlink_metadata(root)
            .map_err(|_| format!("feed-git --scan: {} not found", root.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("feed-git --scan: {} is a symlink", root.display()));
        }
        if !meta.is_dir() {
            return Err(format!(
                "feed-git --scan: {} is not a directory",
                root.display()
            ));
        }
        walk_git_repos(root, 0, max_depth, max_repos, &mut seen, &mut found);
    }
    Ok(found)
}

fn walk_git_repos(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_repos: usize,
    seen: &mut BTreeSet<PathBuf>,
    found: &mut Vec<PathBuf>,
) {
    if found.len() >= max_repos {
        return;
    }
    if fs::symlink_metadata(dir.join(".git")).is_ok() {
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if seen.insert(canonical.clone()) {
            found.push(canonical);
        }
        return;
    }
    if depth >= max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    children.sort();
    for child in children {
        if found.len() >= max_repos {
            return;
        }
        let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || SCAN_SKIP_DIRS.contains(&name) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&child) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        walk_git_repos(&child, depth + 1, max_depth, max_repos, seen, found);
    }
}

fn repo_has_head(repo: &Path) -> bool {
    let status = git_cmd()
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    matches!(status, Ok(s) if s.success())
}

impl Cli {
    pub(super) fn feed_git(&self, wait: Duration) -> Result<u8, Fail> {
        arm_signals();
        let words = &self.args.words;
        if self.args.has("--scan") {
            if words.first().is_some_and(|word| word == "hook")
                || self.args.has("--chain")
                || self.args.has("--global")
            {
                return Err(Fail::Usage(
                    "--scan cannot be combined with hook, --chain or --global. \
                     See fatfish feed-git --help"
                        .into(),
                ));
            }
            if words.is_empty() {
                return Err(Fail::Usage(
                    "feed-git --scan needs at least one folder path. \
                     See fatfish feed-git --help"
                        .into(),
                ));
            }
            return self.scan_repos(words, wait);
        }
        if words.first().is_some_and(|word| word == "hook") {
            return self.hook(&words[1..]);
        }
        if self.args.has("--chain") || self.args.has("--global") {
            return Err(Fail::Usage(
                "--chain and --global are only for feed-git hook. See fatfish feed-git --help"
                    .into(),
            ));
        }
        if words.is_empty() {
            return Err(Fail::Usage(
                "feed-git needs a repo path. See fatfish feed-git --help".into(),
            ));
        }
        let mut code = 0u8;
        for repo in words {
            let next = self.feed_repo(Path::new(repo), wait)?;
            if next != 0 && next != 1 {
                return Ok(next);
            }
            if next == 1 {
                code = 1;
            }
        }
        Ok(code)
    }

    fn scan_repos(&self, words: &[String], wait: Duration) -> Result<u8, Fail> {
        let roots: Vec<PathBuf> = words.iter().map(PathBuf::from).collect();
        let repos =
            discover_git_repos(&roots, MAX_SCAN_DEPTH, MAX_SCAN_REPOS).map_err(Fail::Usage)?;
        let mut counts = ScanCounts::default();
        for repo in &repos {
            if !repo_has_head(repo) {
                continue;
            }
            counts.repos += 1;
            if let Some(exit) = self.feed_repo_for_scan(repo, wait, &mut counts)? {
                return Ok(exit);
            }
            if counts.refusal.is_some() && counts.stored == 0 && counts.duplicates == 0 {
                break;
            }
        }
        if let Some(hold) = counts.refusal
            && counts.stored == 0
            && counts.duplicates == 0
        {
            return Err(Fail::Engine(Error::of(super::hold_code(hold))));
        }
        self.note_stored(counts.stored);
        if self.json {
            super::emit(super::Ordered(&[
                ("v", serde_json::json!(1)),
                ("ok", serde_json::json!(true)),
                ("repos", serde_json::json!(counts.repos)),
                ("stored", serde_json::json!(counts.stored)),
                ("duplicates", serde_json::json!(counts.duplicates)),
                ("rejected", serde_json::json!(counts.rejected)),
            ]))?;
        } else {
            let repo_word = if counts.repos == 1 { "repo" } else { "repos" };
            let dup_word = if counts.duplicates == 1 {
                "duplicate"
            } else {
                "duplicates"
            };
            super::say(&format!(
                "Scanned {} {repo_word}. Stored {}, {} {dup_word}, {} rejected.",
                counts.repos, counts.stored, counts.duplicates, counts.rejected
            ))?;
        }
        Ok(if counts.rejected > 0 { 1 } else { 0 })
    }

    fn feed_repo_for_scan(
        &self,
        repo: &Path,
        wait: Duration,
        counts: &mut ScanCounts,
    ) -> Result<Option<u8>, Fail> {
        let top = run_git(repo, &["rev-parse", "--show-toplevel"]);
        if top.code != 0 {
            return Ok(None);
        }
        let locator = locator_name(&text_line(&top.stdout));
        let listed = run_git(
            repo,
            &[
                "rev-list",
                "--count",
                "--no-merges",
                "--since=30.days.ago",
                "HEAD",
            ],
        );
        if listed.code != 0 {
            return Ok(None);
        }
        let Ok(total) = text_line(&listed.stdout).parse::<usize>() else {
            return Ok(None);
        };
        if total == 0 {
            return Ok(None);
        }
        let mut left = total;
        while left > 0 {
            let skip = left.saturating_sub(BATCH);
            let max = left - skip;
            let skip_arg = format!("--skip={skip}");
            let max_arg = format!("--max-count={max}");
            let log = run_git(
                repo,
                &[
                    "-c",
                    "log.showSignature=false",
                    "log",
                    "-z",
                    "--no-merges",
                    "--since=30.days.ago",
                    "--reverse",
                    &skip_arg,
                    &max_arg,
                    "--date=format-local:%Y-%m-%dT%H:%M:%SZ",
                    "--format=%H %cd %B",
                ],
            );
            if log.code != 0 {
                self.record_gap(wait);
                return Ok(None);
            }
            let lines: Vec<String> = parse_log(&log.stdout)
                .iter()
                .map(|commit| commit_line(commit, &locator))
                .collect();
            if lines.is_empty() {
                left = skip;
                continue;
            }
            if let Some(exit) = self.send_scan(&lines, wait, counts)? {
                return Ok(Some(exit));
            }
            if counts.refusal.is_some() && counts.stored == 0 && counts.duplicates == 0 {
                return Ok(None);
            }
            left = skip;
        }
        Ok(None)
    }

    fn send_scan(
        &self,
        lines: &[String],
        wait: Duration,
        counts: &mut ScanCounts,
    ) -> Result<Option<u8>, Fail> {
        match self.store_lines_scan(lines, wait, counts)? {
            Outcome::TooBig => {
                for chunk in lines.chunks(CHUNK) {
                    match self.store_lines_scan(chunk, wait, counts)? {
                        Outcome::TooBig => {
                            eprintln!(
                                "feed-git: {} commits not stored: chunk still over 8 MiB",
                                chunk.len()
                            );
                            counts.rejected += chunk.len();
                        }
                        Outcome::Exit(0 | 1) => {}
                        Outcome::Exit(exit) => return Ok(Some(exit)),
                    }
                }
                Ok(None)
            }
            Outcome::Exit(0 | 1) => Ok(None),
            Outcome::Exit(exit) => Ok(Some(exit)),
        }
    }

    fn store_lines_scan(
        &self,
        lines: &[String],
        wait: Duration,
        counts: &mut ScanCounts,
    ) -> Result<Outcome, Fail> {
        let paths = self.paths.as_ref().expect("feed-git paths");
        let clock = Rc::new(MonotonicClock::default());
        let mut engine = match Engine::open(paths, clock, wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(Outcome::Exit(self.fail(Fail::Engine(error)))),
        };
        match engine.ingest(lines.join("\n").as_bytes()) {
            Err(error) if error.code == "batch_too_large" => Ok(Outcome::TooBig),
            Err(error) => Ok(Outcome::Exit(self.fail(Fail::Engine(error)))),
            Ok(statuses) => {
                for status in &statuses {
                    match status {
                        Status::Ok(_) => counts.stored += 1,
                        Status::Dup(_) => counts.duplicates += 1,
                        Status::Gap => {}
                        Status::Rejected(_) => counts.rejected += 1,
                        Status::Refused { hold, .. } => {
                            counts.rejected += 1;
                            if counts.refusal.is_none() {
                                counts.refusal = Some(*hold);
                            }
                        }
                    }
                }
                Ok(Outcome::Exit(0))
            }
        }
    }

    fn hook(&self, words: &[String]) -> Result<u8, Fail> {
        let chain = self.args.has("--chain");
        if self.args.has("--global") {
            if chain {
                return Err(Fail::Usage(
                    "--chain is not for --global: each repo's own hook runs first. \
                     See fatfish feed-git --help"
                        .into(),
                ));
            }
            return match words {
                [action] if action == "install" => self.global_install(),
                [action] if action == "uninstall" => self.global_uninstall(),
                [action] if action == "status" => self.global_status(),
                _ => Err(Fail::Usage(
                    "feed-git hook --global needs install, uninstall or status, and no repo. \
                     See fatfish feed-git --help"
                        .into(),
                )),
            };
        }
        let usage = "feed-git hook needs install, uninstall or status, and one repo. \
                     See fatfish feed-git --help";
        let (action, repo) = match words {
            [action, repo] => (action.as_str(), Path::new(repo)),
            _ => return Err(Fail::Usage(usage.into())),
        };
        if chain && action != "install" {
            return Err(Fail::Usage(
                "--chain is only for feed-git hook install. See fatfish feed-git --help".into(),
            ));
        }
        match action {
            "install" => self.hook_install(repo, chain),
            "uninstall" => self.hook_uninstall(repo),
            "status" => self.hook_status(repo),
            _ => Err(Fail::Usage(usage.into())),
        }
    }

    fn feed_repo(&self, repo: &Path, wait: Duration) -> Result<u8, Fail> {
        let top = run_git(repo, &["rev-parse", "--show-toplevel"]);
        if top.code != 0 {
            return Ok(top.code);
        }
        let locator = locator_name(&text_line(&top.stdout));
        let listed = run_git(
            repo,
            &[
                "rev-list",
                "--count",
                "--no-merges",
                "--since=30.days.ago",
                "HEAD",
            ],
        );
        if listed.code != 0 {
            return Ok(listed.code);
        }
        let total: usize = match text_line(&listed.stdout).parse() {
            Ok(count) => count,
            Err(_) => {
                eprintln!("feed-git: git rev-list did not return a count");
                return Ok(1);
            }
        };
        let mut left = total;
        let mut code = 0u8;
        loop {
            let skip = left.saturating_sub(BATCH);
            let max = left - skip;
            let skip_arg = format!("--skip={skip}");
            let max_arg = format!("--max-count={max}");
            let log = run_git(
                repo,
                &[
                    "-c",
                    "log.showSignature=false",
                    "log",
                    "-z",
                    "--no-merges",
                    "--since=30.days.ago",
                    "--reverse",
                    &skip_arg,
                    &max_arg,
                    "--date=format-local:%Y-%m-%dT%H:%M:%SZ",
                    "--format=%H %cd %B",
                ],
            );
            if log.code != 0 {
                self.record_gap(wait);
                return Ok(log.code);
            }
            let lines: Vec<String> = parse_log(&log.stdout)
                .iter()
                .map(|commit| commit_line(commit, &locator))
                .collect();
            code = self.send(&lines, wait, code)?;
            if code != 0 && code != 1 {
                return Ok(code);
            }
            left = skip;
            if left == 0 {
                break;
            }
        }
        Ok(code)
    }

    /// One ingest, then chunks of 100 when the batch is over 8 MiB. Exit 1 is
    /// remembered. Any other ingest exit stops the run. The refused batch is
    /// not printed.
    fn send(&self, lines: &[String], wait: Duration, code: u8) -> Result<u8, Fail> {
        match self.store_lines(lines, wait)? {
            Outcome::TooBig => self.send_chunks(lines, wait, code),
            Outcome::Exit(0) => Ok(code),
            Outcome::Exit(1) => Ok(1),
            Outcome::Exit(exit) => Ok(exit),
        }
    }

    fn send_chunks(&self, lines: &[String], wait: Duration, mut code: u8) -> Result<u8, Fail> {
        for chunk in lines.chunks(CHUNK) {
            match self.store_lines(chunk, wait)? {
                Outcome::TooBig => {
                    eprintln!(
                        "feed-git: {} commits not stored: chunk still over 8 MiB",
                        chunk.len()
                    );
                    code = 1;
                }
                Outcome::Exit(0) => {}
                Outcome::Exit(1) => code = 1,
                Outcome::Exit(exit) => return Ok(exit),
            }
        }
        Ok(code)
    }

    fn store_lines(&self, lines: &[String], wait: Duration) -> Result<Outcome, Fail> {
        let paths = self.paths.as_ref().expect("feed-git paths");
        let clock = Rc::new(MonotonicClock::default());
        let mut engine = match Engine::open(paths, clock, wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(Outcome::Exit(self.fail(Fail::Engine(error)))),
        };
        match engine.ingest(lines.join("\n").as_bytes()) {
            Err(error) if error.code == "batch_too_large" => Ok(Outcome::TooBig),
            Err(error) => Ok(Outcome::Exit(self.fail(Fail::Engine(error)))),
            Ok(statuses) => Ok(Outcome::Exit(self.report(&statuses)?)),
        }
    }

    fn record_gap(&self, wait: Duration) {
        let Some(paths) = self.paths.as_ref() else {
            return;
        };
        let clock = Rc::new(MonotonicClock::default());
        let mut engine = match Engine::open(paths, clock, wait) {
            Ok(engine) => engine,
            Err(error) => return gap_error(&error),
        };
        if let Err(error) = engine.ingest(br#"{"v":1,"feeder":"git","gap":true}"#) {
            gap_error(&error);
        }
    }

    fn hook_install(&self, repo: &Path, chain: bool) -> Result<u8, Fail> {
        let path = match hooks_dir(repo) {
            Ok(dir) => dir.join("post-commit"),
            Err(code) => return Ok(code),
        };
        match classify(&path) {
            Err(error) => return hook_io(error),
            Ok(HookKind::Ours) => {}
            Ok(HookKind::Absent) => {
                if let Err(error) = write_hook(&path, false) {
                    return hook_io(error);
                }
            }
            Ok(HookKind::Foreign) if !chain => {
                eprintln!(
                    "post-commit is not a fatfish hook. Left it in place. \
                     Pass --chain to run it and then fatfish."
                );
                return Ok(1);
            }
            Ok(HookKind::Foreign) => {
                if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
                    eprintln!("post-commit is a symlink. Left it in place.");
                    return Ok(1);
                }
                let saved = path.with_file_name("post-commit.fatfish-saved");
                if saved.exists() {
                    eprintln!(
                        "post-commit.fatfish-saved already exists. \
                         Uninstall the fatfish hook before chaining again."
                    );
                    return Ok(1);
                }
                if let Err(error) = chain_hook(&path, &saved) {
                    return hook_io(error);
                }
            }
        }
        super::say("installed")?;
        Ok(0)
    }

    fn hook_uninstall(&self, repo: &Path) -> Result<u8, Fail> {
        let path = match hooks_dir(repo) {
            Ok(dir) => dir.join("post-commit"),
            Err(code) => return Ok(code),
        };
        let word = match classify(&path) {
            Err(error) => return hook_io(error),
            Ok(HookKind::Absent) => "absent",
            Ok(HookKind::Foreign) => "foreign",
            Ok(HookKind::Ours) => {
                if let Err(error) = fs::remove_file(&path) {
                    return hook_io(error);
                }
                let saved = path.with_file_name("post-commit.fatfish-saved");
                if saved.exists()
                    && let Err(error) = fs::rename(&saved, &path)
                {
                    return hook_io(error);
                }
                "removed"
            }
        };
        super::say(word)?;
        Ok(0)
    }

    fn hook_status(&self, repo: &Path) -> Result<u8, Fail> {
        let path = match hooks_dir(repo) {
            Ok(dir) => dir.join("post-commit"),
            Err(code) => return Ok(code),
        };
        let word = match classify(&path) {
            Err(error) => return hook_io(error),
            Ok(HookKind::Absent) => "absent",
            Ok(HookKind::Ours) => "installed",
            Ok(HookKind::Foreign) => "foreign",
        };
        super::say(word)?;
        Ok(0)
    }

    fn global_dir(&self) -> PathBuf {
        let paths = self.paths.as_ref().expect("feed-git paths");
        paths.journal.with_file_name("git-hooks")
    }

    fn global_install(&self) -> Result<u8, Fail> {
        let dir = self.global_dir();
        match global_hooks_path() {
            Err(code) => return Ok(code),
            Ok(Some(set)) if set != dir => {
                eprintln!(
                    "core.hooksPath is already set globally to {}. Left it in place.",
                    set.display()
                );
                return Ok(1);
            }
            Ok(_) => {}
        }
        if let Err(error) = write_global_hooks(&dir) {
            return hook_io(error);
        }
        let set = run_git(
            Path::new("."),
            &[
                "config",
                "--global",
                "core.hooksPath",
                &dir.to_string_lossy(),
            ],
        );
        if set.code != 0 {
            return Ok(set.code);
        }
        super::say("installed")?;
        if let Some(warning) = self.consent_warning() {
            eprintln!("{warning}");
        }
        Ok(0)
    }

    /// The hook stores nothing while git is off or paused; say so at install.
    fn consent_warning(&self) -> Option<&'static str> {
        let paths = self.paths.as_ref().expect("feed-git paths");
        let clock = Rc::new(MonotonicClock::default());
        let Ok(health) = Reader::open(paths, clock, Duration::ZERO).and_then(|r| r.status()) else {
            return Some(
                "Git capture is unknown: the journal is unreadable, so the hook may store nothing. Check with: fatfish status",
            );
        };
        let state = health
            .sources
            .iter()
            .find(|s| s.feeder == Feeder::Git)
            .map(|s| s.state);
        match state {
            None | Some(State::Off) => Some(
                "Git is off, so the hook stores nothing yet. To store commits: fatfish source enable git",
            ),
            Some(State::Paused) => Some(
                "Git is paused, so the hook stores nothing yet. To store commits: fatfish source resume git",
            ),
            Some(_) => None,
        }
    }

    fn global_uninstall(&self) -> Result<u8, Fail> {
        let dir = self.global_dir();
        let word = match global_hooks_path() {
            Err(code) => return Ok(code),
            Ok(None) => "absent",
            Ok(Some(set)) if set != dir => "foreign",
            Ok(Some(_)) => {
                let unset = run_git(
                    Path::new("."),
                    &["config", "--global", "--unset", "core.hooksPath"],
                );
                if unset.code != 0 {
                    return Ok(unset.code);
                }
                if let Err(error) = fs::remove_dir_all(&dir) {
                    return hook_io(error);
                }
                "removed"
            }
        };
        super::say(word)?;
        Ok(0)
    }

    fn global_status(&self) -> Result<u8, Fail> {
        let word = match global_hooks_path() {
            Err(code) => return Ok(code),
            Ok(None) => "absent",
            Ok(Some(set)) if set == self.global_dir() => "installed",
            Ok(Some(_)) => "foreign",
        };
        super::say(word)?;
        Ok(0)
    }
}

/// True while fatfish's `git-hooks` directory exists and git's global `core.hooksPath`
/// points at it. Skips spawning `git` whenever the global hook is not installed.
pub(super) fn global_hook_installed(paths: &Paths) -> bool {
    let dir = paths.journal.with_file_name("git-hooks");
    dir.is_dir() && global_hook_installed_via_git(&dir)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileStamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime_secs: i64,
    mtime_nsec: i64,
    ctime_secs: i64,
    ctime_nsec: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PathStamp {
    link: Option<FileStamp>,
    target: Option<FileStamp>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct GitConfigEnv {
    git_config_global: Option<OsString>,
    xdg_config_home: Option<OsString>,
    home: Option<OsString>,
}

impl GitConfigEnv {
    fn from_process() -> Self {
        Self {
            git_config_global: std::env::var_os("GIT_CONFIG_GLOBAL"),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            home: std::env::var_os("HOME"),
        }
    }

    fn config_paths(&self) -> Vec<PathBuf> {
        if let Some(global) = self.git_config_global.as_deref() {
            return if global.is_empty() {
                Vec::new()
            } else {
                vec![PathBuf::from(global)]
            };
        }
        let mut paths = Vec::with_capacity(2);
        if let Some(xdg) = self.xdg_config_home.as_deref().filter(|v| !v.is_empty()) {
            paths.push(PathBuf::from(xdg).join("git").join("config"));
        } else if let Some(home) = self.home.as_deref().filter(|v| !v.is_empty()) {
            paths.push(
                PathBuf::from(home)
                    .join(".config")
                    .join("git")
                    .join("config"),
            );
        }
        if let Some(home) = self.home.as_deref().filter(|v| !v.is_empty()) {
            paths.push(PathBuf::from(home).join(".gitconfig"));
        }
        paths
    }
}

#[derive(Debug, Eq, PartialEq)]
struct GlobalHookKey {
    dir: PathBuf,
    dir_stamp: PathStamp,
    hook_script_stamp: PathStamp,
    env: GitConfigEnv,
    config_stamps: Vec<(PathBuf, PathStamp)>,
}

impl GlobalHookKey {
    fn snapshot(dir: &Path, env: GitConfigEnv) -> Self {
        let config_stamps = env
            .config_paths()
            .into_iter()
            .map(|p| {
                let stamp = path_stamp(&p);
                (p, stamp)
            })
            .collect();
        Self {
            dir: dir.to_path_buf(),
            dir_stamp: path_stamp(dir),
            hook_script_stamp: path_stamp(&dir.join("post-commit")),
            env,
            config_stamps,
        }
    }
}

struct CachedGlobalHook {
    key: GlobalHookKey,
    installed: bool,
}

/// Stat-keyed cache for `global_hook_installed` inside long-lived `fatfish rpc`.
///
/// `git config --global --get` disables `--includes` by default, so its result depends strictly
/// on `GIT_CONFIG_GLOBAL` (when set) or `$XDG_CONFIG_HOME/git/config` / `~/.config/git/config`
/// and `~/.gitconfig` (following symlinks). Keying on those file stats plus the `git-hooks`
/// directory and `post-commit` script returns the cached `bool` in microseconds with zero
/// subprocess spawns when unchanged, and re-probes immediately on any install, uninstall, or
/// git config edit.
#[derive(Default)]
pub(super) struct GlobalHookCache {
    cached: Option<CachedGlobalHook>,
    #[cfg(test)]
    spawns: u64,
}

impl GlobalHookCache {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn is_installed(&mut self, paths: &Paths) -> bool {
        let dir = paths.journal.with_file_name("git-hooks");
        let env = GitConfigEnv::from_process();
        self.check_with(&dir, env, global_hook_installed_via_git)
    }

    fn check_with(
        &mut self,
        dir: &Path,
        env: GitConfigEnv,
        probe: impl FnOnce(&Path) -> bool,
    ) -> bool {
        if !dir.is_dir() {
            self.cached = None;
            return false;
        }
        let key = GlobalHookKey::snapshot(dir, env);
        if let Some(entry) = &self.cached
            && entry.key == key
        {
            return entry.installed;
        }
        #[cfg(test)]
        {
            self.spawns += 1;
        }
        let installed = probe(dir);
        self.cached = Some(CachedGlobalHook { key, installed });
        installed
    }
}

fn file_stamp(meta: &fs::Metadata) -> FileStamp {
    FileStamp {
        dev: meta.dev(),
        ino: meta.ino(),
        len: meta.len(),
        mtime_secs: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
        ctime_secs: meta.ctime(),
        ctime_nsec: meta.ctime_nsec(),
    }
}

fn path_stamp(path: &Path) -> PathStamp {
    let link = fs::symlink_metadata(path).ok();
    let is_symlink = link.as_ref().is_some_and(|m| m.file_type().is_symlink());
    let link_stamp = link.as_ref().map(file_stamp);
    let target_stamp = if is_symlink {
        fs::metadata(path).ok().map(|m| file_stamp(&m))
    } else {
        link_stamp
    };
    PathStamp {
        link: link_stamp,
        target: target_stamp,
    }
}

fn global_hook_installed_via_git(dir: &Path) -> bool {
    // Quiet: status runs this on every call, and git may be missing.
    let out = git_cmd()
        .args(["config", "--global", "--get", "core.hooksPath"])
        .stderr(std::process::Stdio::null())
        .output();
    matches!(out, Ok(out) if out.status.success() && Path::new(&text_line(&out.stdout)) == dir)
}

fn gap_error(error: &Error) {
    if error.exit_code() == 3 {
        eprintln!("{GAP_BUSY}");
    } else {
        eprintln!("{}", super::copy::error(error.code));
    }
}

fn hook_io(error: std::io::Error) -> Result<u8, Fail> {
    eprintln!("feed-git hook: {error}");
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_git_hooks_dir_reports_not_installed_without_spawning_git() {
        let home = std::env::temp_dir().join(format!("fatfish-githooks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let paths = Paths::under(&home).unwrap();
        assert!(!global_hook_installed(&paths));
        // Even if a regular file sits at `git-hooks`, `is_dir()` stays false.
        fs::write(home.join("git-hooks"), b"not-a-dir").unwrap();
        assert!(!global_hook_installed(&paths));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn run_git_disables_core_fsmonitor_on_untrusted_repos() {
        let cmd = git_cmd();
        let args: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
        assert_eq!(args, ["-c", "core.fsmonitor=false"]);

        let dir = std::env::temp_dir().join(format!("fatfish-fsmonitor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let init = Command::new("git")
            .args(["init", "-q"])
            .arg(&dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(init.status.success(), "{init:?}");

        let sentinel = dir.join("fsmonitor-ran");
        let hook = dir.join("evil-fsmonitor.sh");
        fs::write(
            &hook,
            format!("#!/bin/sh\ntouch '{}'\n", sentinel.display()),
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["config", "core.fsmonitor", &hook.to_string_lossy()])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(cfg.status.success(), "{cfg:?}");

        let status = run_git(&dir, &["status", "--porcelain"]);
        assert_eq!(status.code, 0);
        assert!(
            !sentinel.exists(),
            "core.fsmonitor must never execute under run_git"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn global_hook_cache_memoizes_unchanged_config_and_invalidates_on_edits_and_symlinks() {
        let root = std::env::temp_dir().join(format!(
            "fatfish-hook-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        let fake_home = root.join("home");
        let fake_xdg = root.join("xdg");
        let global_cfg = root.join("gitconfig");
        let target_cfg = root.join("dotfiles-gitconfig");
        let hooks_dir = root.join("store").join("git-hooks");
        fs::create_dir_all(&fake_home).unwrap();
        fs::create_dir_all(&fake_xdg).unwrap();

        let probe_with_env = |env: &GitConfigEnv| {
            let env = env.clone();
            move |dir: &Path| -> bool {
                let mut cmd = git_cmd();
                cmd.args(["config", "--global", "--get", "core.hooksPath"])
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env_remove("GIT_CONFIG_GLOBAL")
                    .env_remove("XDG_CONFIG_HOME")
                    .env_remove("HOME")
                    .stderr(std::process::Stdio::null());
                if let Some(v) = &env.git_config_global {
                    cmd.env("GIT_CONFIG_GLOBAL", v);
                }
                if let Some(v) = &env.xdg_config_home {
                    cmd.env("XDG_CONFIG_HOME", v);
                }
                if let Some(v) = &env.home {
                    cmd.env("HOME", v);
                }
                matches!(
                    cmd.output(),
                    Ok(out) if out.status.success() && Path::new(&text_line(&out.stdout)) == dir
                )
            }
        };

        let env_global = GitConfigEnv {
            git_config_global: Some(global_cfg.as_os_str().to_os_string()),
            xdg_config_home: Some(fake_xdg.as_os_str().to_os_string()),
            home: Some(fake_home.as_os_str().to_os_string()),
        };

        let mut cache = GlobalHookCache::new();

        // 1. Absent `git-hooks` dir -> false with zero git subprocess spawns.
        assert!(!cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        assert_eq!(cache.spawns, 0);

        // 2. Install hooks dir + global config pointing to it -> spawns once, then memoizes.
        write_global_hooks(&hooks_dir).unwrap();
        fs::write(
            &global_cfg,
            format!("[core]\n\thooksPath = {}\n", hooks_dir.display()),
        )
        .unwrap();
        assert!(cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        assert_eq!(cache.spawns, 1);
        for _ in 0..5 {
            assert!(cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        }
        assert_eq!(
            cache.spawns, 1,
            "unchanged git config and hook script must hit cache with 0 spawns"
        );

        // 3. Editing global git config to unset core.hooksPath immediately invalidates cache.
        let unset = Command::new("git")
            .args(["config", "--global", "--unset", "core.hooksPath"])
            .env("GIT_CONFIG_GLOBAL", &global_cfg)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(unset.status.success(), "{unset:?}");
        assert!(!cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        assert_eq!(cache.spawns, 2);
        // Memoizes `false` too while unchanged.
        assert!(!cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        assert_eq!(cache.spawns, 2);

        // 4. Symlinked global git config (e.g. dotfile manager): tracks target edits too!
        fs::remove_file(&global_cfg).unwrap();
        fs::write(
            &target_cfg,
            format!("[core]\n\thooksPath = {}\n", hooks_dir.display()),
        )
        .unwrap();
        std::os::unix::fs::symlink(&target_cfg, &global_cfg).unwrap();
        assert!(cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        assert_eq!(cache.spawns, 3);
        assert!(cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        assert_eq!(cache.spawns, 3);

        // Editing ONLY the symlink target file invalidates cache immediately!
        fs::write(&target_cfg, "[core]\n\thooksPath = /other/foreign/hooks\n").unwrap();
        assert!(!cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        assert_eq!(cache.spawns, 4);

        // 5. Modifying the hook script (`post-commit`) invalidates cache even if gitconfig didn't change.
        let post_commit = hooks_dir.join("post-commit");
        let mut script = fs::read_to_string(&post_commit).unwrap();
        script.push_str("# touched\n");
        fs::write(&post_commit, script).unwrap();
        assert!(!cache.check_with(&hooks_dir, env_global.clone(), probe_with_env(&env_global)));
        assert_eq!(cache.spawns, 5);

        // 6. Standard HOME/.gitconfig + XDG_CONFIG_HOME/git/config (without GIT_CONFIG_GLOBAL).
        let env_xdg = GitConfigEnv {
            git_config_global: None,
            xdg_config_home: Some(fake_xdg.as_os_str().to_os_string()),
            home: Some(fake_home.as_os_str().to_os_string()),
        };
        let xdg_git_cfg = fake_xdg.join("git").join("config");
        fs::create_dir_all(xdg_git_cfg.parent().unwrap()).unwrap();
        fs::write(
            &xdg_git_cfg,
            format!("[core]\n\thooksPath = {}\n", hooks_dir.display()),
        )
        .unwrap();
        assert!(cache.check_with(&hooks_dir, env_xdg.clone(), probe_with_env(&env_xdg)));
        assert_eq!(cache.spawns, 6);
        assert!(cache.check_with(&hooks_dir, env_xdg.clone(), probe_with_env(&env_xdg)));
        assert_eq!(cache.spawns, 6);

        // Overriding via ~/.gitconfig immediately invalidates the XDG-backed cache entry.
        fs::write(
            fake_home.join(".gitconfig"),
            "[core]\n\thooksPath = /override/hooks\n",
        )
        .unwrap();
        assert!(!cache.check_with(&hooks_dir, env_xdg.clone(), probe_with_env(&env_xdg)));
        assert_eq!(cache.spawns, 7);

        // 7. Removing `git-hooks` dir returns false immediately with zero subprocess spawns.
        fs::remove_dir_all(&hooks_dir).unwrap();
        assert!(!cache.check_with(&hooks_dir, env_xdg.clone(), probe_with_env(&env_xdg)));
        assert_eq!(cache.spawns, 7);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discover_git_repos_respects_depth_skips_vendor_hidden_and_symlinks() {
        let root = std::env::temp_dir().join(format!(
            "fatfish-scan-repos-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        let sibling = root.join("external");
        let scan_root = root.join("workspace");
        fs::create_dir_all(scan_root.join("alpha/.git")).unwrap();
        fs::create_dir_all(scan_root.join("org/beta/.git")).unwrap();
        fs::create_dir_all(scan_root.join("org/deep/too-deep/.git")).unwrap();
        fs::create_dir_all(scan_root.join(".hidden/.git")).unwrap();
        fs::create_dir_all(scan_root.join("node_modules/pkg/.git")).unwrap();
        fs::create_dir_all(scan_root.join("target/sub/.git")).unwrap();
        fs::create_dir_all(sibling.join(".git")).unwrap();
        std::os::unix::fs::symlink(&sibling, scan_root.join("linked")).unwrap();

        let found = discover_git_repos(&[scan_root.clone(), scan_root.clone()], 2, 64).unwrap();
        let names: Vec<String> = found
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names, vec!["alpha", "beta"]);

        // Passing a symlink root directly is rejected.
        let err = discover_git_repos(&[scan_root.join("linked")], 2, 64).unwrap_err();
        assert!(err.contains("symlink"), "unexpected error: {err}");

        // Passing a direct repo root finds itself without descending.
        let direct = discover_git_repos(&[scan_root.join("alpha")], 2, 64).unwrap();
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].file_name().unwrap(), "alpha");

        let _ = fs::remove_dir_all(&root);
    }
}
