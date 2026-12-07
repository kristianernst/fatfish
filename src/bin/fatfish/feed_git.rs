//! `fatfish feed-git`: the last 30 days of commits, and an opt-in post-commit hook,
//! for one repo or, with `--global`, every repo through git's global `core.hooksPath`.
//!
//! A re-run stores nothing new because the journal dedupes on the commit sha
//! (`ref`). That is the resume cursor: an interrupted run sends the window
//! again and only the missing shas are stored. A cursor file would sit outside
//! the encrypted journal and would skip a commit after `forget`.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use fatfish_spikes::engine::{Engine, Paths, Reader, Reads, State};
use fatfish_spikes::policy::clock::MonotonicClock;
use fatfish_spikes::policy::ids::Feeder;

use super::{Cli, Error, Fail};

const BATCH: usize = 500;
const CHUNK: usize = 100;
const MARKER: &str = "fatfish-feed-git-hook";
const GAP_BUSY: &str =
    "Gap not recorded: the journal is busy. fatfish status won't show this failure.";

const HOOK_TAIL: &str = r#"repo=$(git rev-parse --show-toplevel 2>/dev/null) || exit "$status"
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
const REPO_HOOK: &str = r#"own=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null)/hooks/$(basename "$0")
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

fn run_git(repo: &Path, args: &[&str]) -> GitOut {
    let run = Command::new("git")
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
    // 0700, like `init`: with `--home DIR` this can be the first thing to create DIR (FAT-1).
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

impl Cli {
    pub(super) fn feed_git(&self, wait: Duration) -> Result<u8, Fail> {
        arm_signals();
        let words = &self.args.words;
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

/// True while git's global `core.hooksPath` is fatfish's hooks dir.
pub(super) fn global_hook_installed(paths: &Paths) -> bool {
    let dir = paths.journal.with_file_name("git-hooks");
    match global_hooks_path_fast() {
        ConfigScan::Found(path) => path.is_some_and(|p| Path::new(&p) == dir),
        ConfigScan::Fallback => global_hook_installed_via_git(&dir),
    }
}

fn global_hook_installed_via_git(dir: &Path) -> bool {
    // Quiet: status runs this on every call, and git may be missing.
    let out = Command::new("git")
        .args(["config", "--global", "--get", "core.hooksPath"])
        .stderr(std::process::Stdio::null())
        .output();
    matches!(out, Ok(out) if out.status.success() && Path::new(&text_line(&out.stdout)) == dir)
}

#[derive(Debug, Eq, PartialEq)]
enum ConfigScan {
    Found(Option<String>),
    Fallback,
}

/// Reads `$XDG_CONFIG_HOME/git/config` (else `~/.config/git/config`) and `~/.gitconfig` directly
/// so `status` skips spawning `git` in the common case. Falls back to `git` on env overrides,
/// unset `HOME`, relative `XDG_CONFIG_HOME`, unreadable/non-UTF-8 files, `[include]`/`[includeIf]`,
/// line continuations, unclosed quotes, or valueless `hooksPath` entries.
fn global_hooks_path_fast() -> ConfigScan {
    for var in [
        "GIT_CONFIG",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ] {
        if std::env::var_os(var).is_some() {
            return ConfigScan::Fallback;
        }
    }
    let home = std::env::var_os("HOME");
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let Some([xdg_cfg, dot_cfg]) = resolve_global_config_paths(home.as_deref(), xdg.as_deref())
    else {
        return ConfigScan::Fallback;
    };
    scan_global_configs(&[Some(&xdg_cfg), Some(&dot_cfg)])
}

fn resolve_global_config_paths(
    home: Option<&std::ffi::OsStr>,
    xdg: Option<&std::ffi::OsStr>,
) -> Option<[PathBuf; 2]> {
    // When HOME is unset, git falls back to getpwuid(getuid())->pw_dir; defer to git.
    let home = home.filter(|v| !v.is_empty()).map(PathBuf::from)?;
    let xdg_cfg = match xdg.filter(|v| !v.is_empty()).map(PathBuf::from) {
        Some(dir) if !dir.is_absolute() => return None,
        Some(dir) => dir.join("git/config"),
        None => home.join(".config/git/config"),
    };
    Some([xdg_cfg, home.join(".gitconfig")])
}

fn scan_global_configs(paths: &[Option<&Path>]) -> ConfigScan {
    let mut found = None;
    let mut existing = 0usize;
    for path in paths.iter().flatten() {
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return ConfigScan::Fallback,
        };
        existing += 1;
        // Git versions differ on whether `--global` merges XDG + ~/.gitconfig or picks ~/.gitconfig
        // exclusively; defer dual-file setups to the host's `git`.
        if existing > 1 {
            return ConfigScan::Fallback;
        }
        match scan_gitconfig(&content) {
            ConfigScan::Found(Some(value)) => found = Some(value),
            ConfigScan::Found(None) => {}
            ConfigScan::Fallback => return ConfigScan::Fallback,
        }
    }
    ConfigScan::Found(found)
}

/// Strict subset of git's config grammar: returns `ConfigScan::Fallback` on any construct
/// outside standard single-header lines and valid key/value entries so the fast path never
/// disagrees with `git config --global --get core.hooksPath`.
fn scan_gitconfig(content: &str) -> ConfigScan {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    // Git only folds `\r\n`; a lone trailing `\r` at EOF fails on valueless keys.
    if content.ends_with('\r') {
        return ConfigScan::Fallback;
    }
    let mut has_section = false;
    let mut in_core = false;
    let mut found = None;
    for raw in content.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        // Bare CR, NUL, VT, FF, DEL or other control chars: defer to git.
        if raw.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return ConfigScan::Fallback;
        }
        let line = raw.trim_start_matches([' ', '\t']);
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let Some((header, after)) = split_section_header(rest) else {
                return ConfigScan::Fallback;
            };
            let after = after.trim_start_matches([' ', '\t']);
            if !after.is_empty() && !after.starts_with('#') && !after.starts_with(';') {
                return ConfigScan::Fallback;
            }
            let name_len = header
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
                .count();
            let section = &header[..name_len];
            if !section
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
            {
                return ConfigScan::Fallback;
            }
            if section.eq_ignore_ascii_case("include") || section.eq_ignore_ascii_case("includeif")
            {
                return ConfigScan::Fallback;
            }
            let rest_header = &header[name_len..];
            if rest_header.is_empty() {
                in_core = section.eq_ignore_ascii_case("core");
            } else if valid_subsection(rest_header) {
                in_core = false;
            } else {
                return ConfigScan::Fallback;
            }
            has_section = true;
            continue;
        }
        if !has_section || has_continuation_or_unclosed_quote(line) {
            return ConfigScan::Fallback;
        }
        let bytes = line.as_bytes();
        if !bytes.first().is_some_and(u8::is_ascii_alphabetic) {
            return ConfigScan::Fallback;
        }
        let key_len = bytes
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
            .count();
        let key = &line[..key_len];
        let rest = line[key_len..].trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            // Bare valueless `hooksPath` overrides earlier values in git; defer to git.
            if in_core && key.eq_ignore_ascii_case("hookspath") {
                return ConfigScan::Fallback;
            }
            continue;
        }
        let Some(value) = rest.strip_prefix('=') else {
            return ConfigScan::Fallback;
        };
        // Parse every key's value so invalid escapes anywhere in the file defer to git.
        let Some(parsed) = parse_git_value(value) else {
            return ConfigScan::Fallback;
        };
        if in_core && key.eq_ignore_ascii_case("hookspath") {
            if parsed.trim() != parsed {
                return ConfigScan::Fallback;
            }
            found = Some(parsed);
        }
    }
    ConfigScan::Found(found)
}

fn valid_subsection(rest: &str) -> bool {
    if let Some(dot) = rest.strip_prefix('.') {
        return !dot.is_empty()
            && dot
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    }
    let trimmed = rest.trim_start_matches([' ', '\t']);
    if trimmed.len() == rest.len() {
        return false;
    }
    let Some(inner) = trimmed.strip_prefix('"') else {
        return false;
    };
    let mut escaped = false;
    for (idx, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => return idx + 1 == inner.len(),
            _ => {}
        }
    }
    false
}

fn has_continuation_or_unclosed_quote(line: &str) -> bool {
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if !in_quotes {
            match ch {
                '#' | ';' => return false,
                '"' => in_quotes = true,
                '\\' => escaped = true,
                _ => {}
            }
        } else {
            match ch {
                '"' => in_quotes = false,
                '\\' => escaped = true,
                _ => {}
            }
        }
    }
    in_quotes || escaped
}

fn split_section_header(rest: &str) -> Option<(&str, &str)> {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            ']' if !in_quotes => return Some((&rest[..idx], &rest[idx + 1..])),
            _ => {}
        }
    }
    None
}

fn parse_git_value(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut pending_ws = String::new();
    let mut in_quotes = false;
    let mut chars = raw.trim_start_matches([' ', '\t']).chars();
    while let Some(ch) = chars.next() {
        if !in_quotes {
            match ch {
                '#' | ';' => break,
                '"' => {
                    out.push_str(&pending_ws);
                    pending_ws.clear();
                    in_quotes = true;
                }
                ' ' | '\t' => pending_ws.push(ch),
                '\\' => {
                    out.push_str(&pending_ws);
                    pending_ws.clear();
                    out.push(unescape_git(chars.next()?)?);
                }
                _ => {
                    out.push_str(&pending_ws);
                    pending_ws.clear();
                    out.push(ch);
                }
            }
        } else {
            match ch {
                '"' => in_quotes = false,
                '\\' => out.push(unescape_git(chars.next()?)?),
                _ => out.push(ch),
            }
        }
    }
    (!in_quotes).then_some(out)
}

fn unescape_git(ch: char) -> Option<char> {
    match ch {
        '"' => Some('"'),
        '\\' => Some('\\'),
        'n' => Some('\n'),
        't' => Some('\t'),
        'b' => Some('\x08'),
        _ => None,
    }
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
    fn scans_core_hookspath_and_comments_without_spawning_git() {
        let cfg = "\
# leading comment
[user]
\tname = Synthetic
[Core]
\t; semicolon comment
\thookspath = /tmp/fatfish/git-hooks # trailing comment
";
        assert_eq!(
            scan_gitconfig(cfg),
            ConfigScan::Found(Some("/tmp/fatfish/git-hooks".into()))
        );
        let quoted = "[core]\n\thooksPath = \"/tmp/my hooks/git-hooks\" ; comment\n";
        assert_eq!(
            scan_gitconfig(quoted),
            ConfigScan::Found(Some("/tmp/my hooks/git-hooks".into()))
        );
        let hash_in_quote = "[core]\n\thooksPath = \"/tmp/a#b\" # trailing\n";
        assert_eq!(
            scan_gitconfig(hash_in_quote),
            ConfigScan::Found(Some("/tmp/a#b".into()))
        );
        let bom = "\u{feff}[core]\n\thooksPath = /tmp/bom-hooks\n";
        assert_eq!(
            scan_gitconfig(bom),
            ConfigScan::Found(Some("/tmp/bom-hooks".into()))
        );
        let sub = "[core \"other\"]\n\thooksPath = /wrong\n";
        assert_eq!(scan_gitconfig(sub), ConfigScan::Found(None));
        let dot_sub = "[core.other]\n\thooksPath = /wrong\n";
        assert_eq!(scan_gitconfig(dot_sub), ConfigScan::Found(None));
    }

    #[test]
    fn unset_home_or_relative_xdg_triggers_fallback() {
        use std::ffi::OsStr;
        assert_eq!(resolve_global_config_paths(None, None), None);
        assert_eq!(
            resolve_global_config_paths(Some(OsStr::new("")), None),
            None
        );
        assert_eq!(
            resolve_global_config_paths(Some(OsStr::new("/home/u")), Some(OsStr::new("rel/cfg"))),
            None
        );
        assert_eq!(
            resolve_global_config_paths(Some(OsStr::new("/home/u")), None),
            Some([
                PathBuf::from("/home/u/.config/git/config"),
                PathBuf::from("/home/u/.gitconfig"),
            ])
        );
        assert_eq!(
            resolve_global_config_paths(Some(OsStr::new("/home/u")), Some(OsStr::new("/xdg"))),
            Some([
                PathBuf::from("/xdg/git/config"),
                PathBuf::from("/home/u/.gitconfig"),
            ])
        );
    }

    #[test]
    fn absent_or_single_global_config_scans_fast_and_dual_config_falls_back() {
        let dir = std::env::temp_dir().join(format!("fatfish-gitconfig-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let xdg = dir.join("xdg");
        let dot = dir.join("dot");
        assert_eq!(
            scan_global_configs(&[Some(&xdg), Some(&dot)]),
            ConfigScan::Found(None)
        );
        fs::write(&xdg, "[core]\n\thooksPath = /from/xdg\n").unwrap();
        assert_eq!(
            scan_global_configs(&[Some(&xdg), Some(&dot)]),
            ConfigScan::Found(Some("/from/xdg".into()))
        );
        // When both XDG config and ~/.gitconfig exist, defer to the host's git.
        fs::write(&dot, "[user]\n\tname = Synthetic\n").unwrap();
        assert_eq!(
            scan_global_configs(&[Some(&xdg), Some(&dot)]),
            ConfigScan::Fallback
        );
        fs::remove_file(&xdg).unwrap();
        fs::write(&dot, "[core]\n\thooksPath = /from/home\n").unwrap();
        assert_eq!(
            scan_global_configs(&[Some(&xdg), Some(&dot)]),
            ConfigScan::Found(Some("/from/home".into()))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn include_directives_and_complex_syntax_trigger_git_fallback() {
        for cfg in [
            "[include]\n\tpath = ~/.gitconfig.local\n[core]\n\thooksPath = /a\n",
            "\u{feff}[include]\n\tpath = ~/.gitconfig.local\n",
            "[core]\n\thooksPath = /a\n[includeIf \"gitdir:~/work/\"]\n\tpath = ~/.work\n",
            "[core]\n\thooksPath = /a \\\n\t/b\n",
            "[alias]\n\tfoo = bar \\\n[core]\n\thooksPath = /fake\n",
            "[alias]\n\tfoo = \"bar\n[core]\n\thooksPath = /fake\"\n",
            "[core]\n\thooksPath = /a\n\thooksPath\n",
            "[core]\n\thooksPath = /a\n\tflag # comment\n",
            "[core]\n\thooksPath = /a\n\tflag ; comment\n",
            "[core]\n\thooksPath = /a\n\tflag\r",
            "[core]\n\thooksPath # comment = ignored\n",
            "[core] [other]\n\thooksPath = /dir\n",
            "[other] [core]\n\thooksPath = /dir\n",
            "[other] [include]\n\tpath = ~/.local\n",
            "[core] hooksPath = /inline\n",
            "[core]\r\thooksPath = /bare-cr\r",
            "\u{00a0}[core]\n\thooksPath = /nbsp\n",
            "[core ]\n\thooksPath = /space-in-header\n",
            "[core \"sub\" ]\n\thooksPath = /space-after-sub\n",
            "hooksPath = /before-section\n",
            "[core]\n\tfoo.bar = 1\n\thooksPath = /dir\n",
            "[core]\n\t= bad\n\thooksPath = /dir\n",
            "[user]\n\tname = \"\\z\"\n[core]\n\thooksPath = /dir\n",
            "[core]\n\thooksPath = \" /padded \"\n",
        ] {
            assert_eq!(scan_gitconfig(cfg), ConfigScan::Fallback, "{cfg:?}");
        }
    }

    #[test]
    fn fast_scanner_matches_git_config_on_every_non_fallback_case() {
        let dir =
            std::env::temp_dir().join(format!("fatfish-gitconfig-oracle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cfg");
        let cases = [
            "[core]\n\thooksPath = /tmp/fatfish/git-hooks\n",
            "\u{feff}[core]\n\thooksPath = /tmp/bom\n",
            "[core]\r\n\thooksPath = \"/tmp/with space\" # comment\r\n",
            "[core]\n\thooksPath = /first\n\thooksPath = /second\n",
            "[user]\n\tname = Synthetic\n\tflag\n[core \"sub\"]\n\thooksPath = /ignored\n",
            "[core.sub]\n\thooksPath = /ignored\n",
            "[core]\n\thooksPath = \"/tmp/a#b\" ; semi\n",
            "[core]\n\thooksPath = \"/tmp/\\\"quoted\\\"\"\n",
            "[core] [other]\n\thooksPath = /dir\n",
            "[core ]\n\thooksPath = /dir\n",
            "[user]\n\tname = \"\\z\"\n[core]\n\thooksPath = /dir\n",
        ];
        for (i, cfg) in cases.iter().enumerate() {
            fs::write(&file, cfg).unwrap();
            let out = Command::new("git")
                .args(["config", "--file"])
                .arg(&file)
                .args(["--get", "core.hooksPath"])
                .output();
            let Ok(out) = out else { continue };
            let git_val = out.status.success().then(|| text_line(&out.stdout));
            if let ConfigScan::Found(fast_val) = scan_gitconfig(cfg) {
                assert_eq!(fast_val, git_val, "case {i}: {cfg:?}");
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
