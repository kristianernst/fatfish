//! `scripts/feed-git.sh` and `scripts/fatfish-smoke.sh` (BRA-189) against the
//! built `fatfish`, on synthetic git repos made in temp dirs.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

const DAY: u64 = 86_400;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fatfish-feed-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("synth-repo")).unwrap();
        Self(fs::canonicalize(dir).unwrap())
    }

    fn repo(&self) -> PathBuf {
        self.0.join("synth-repo")
    }

    /// A command with the fatfish home, HOME and git config all inside the temp dir, and git
    /// never looking for a repo above it.
    fn command(&self, program: &str, cwd: &Path) -> Command {
        let bin = Path::new(env!("CARGO_BIN_EXE_fatfish")).parent().unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let mut command = Command::new(program);
        command
            .current_dir(cwd)
            .env("PATH", path)
            .env("HOME", &self.0)
            .env("FATFISH_HOME", self.0.join("home"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", &self.0)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME");
        command
    }

    fn fatfish(&self, args: &[&str]) -> Output {
        let out = self
            .command("fatfish", &self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "fatfish {args:?}: {out:?}");
        out
    }

    fn feed(&self, cwd: &Path) -> Output {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/feed-git.sh");
        self.command("sh", cwd).arg(script).output().unwrap()
    }

    /// Builds the repo with `git fast-import` and returns each mark's commit sha.
    fn import(&self, stream: &str) -> Vec<String> {
        let repo = self.repo();
        let git = |args: &[&str]| {
            let out = self.command("git", &repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q"]);
        let mut child = self
            .command("git", &repo)
            .args(["fast-import", "--quiet", "--export-marks=../marks"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stream.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        git(&["symbolic-ref", "HEAD", "refs/heads/synth"]);
        let marks = fs::read_to_string(self.0.join("marks")).unwrap();
        let mut marks: Vec<(u32, String)> = marks
            .lines()
            .map(|l| {
                let (mark, sha) = l.split_once(' ').unwrap();
                (mark[1..].parse().unwrap(), sha.to_owned())
            })
            .collect();
        marks.sort();
        marks.into_iter().map(|(_, sha)| sha).collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One fast-import commit on `branch`, `days` old, after `from` (and merging `merge`).
fn commit(branch: &str, mark: u32, days: u64, message: &str, from: &[u32]) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut out = format!(
        "commit refs/heads/{branch}\nmark :{mark}\n\
         committer Synthetic <synthetic@example.invalid> {} +0000\ndata {}\n{message}\n",
        now - days * DAY,
        message.len()
    );
    for (i, parent) in from.iter().enumerate() {
        let kind = if i == 0 { "from" } else { "merge" };
        out += &format!("{kind} :{parent}\n");
    }
    out
}

fn statuses(out: &Output) -> Vec<String> {
    String::from_utf8(out.stdout.clone())
        .unwrap()
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["status"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn feed_git_stores_recent_commits_once_and_serves_them() {
    let dir = Dir::new("store");
    let body = "Add release checklist\n\nA \"quoted\" word, a back\\slash and a\ttab.";
    let shas = dir.import(
        &[
            commit(
                "synth",
                1,
                40,
                "Old synthetic commit outside the window",
                &[],
            ),
            commit("synth", 2, 3, body, &[1]),
            commit(
                "side",
                3,
                2,
                "Fix flaky clock test: use a manual clock",
                &[2],
            ),
            commit("synth", 4, 2, "Rename the snippet helper", &[2]),
            commit("synth", 5, 1, "Merge branch 'side'", &[4, 3]),
        ]
        .concat(),
    );
    dir.fatfish(&["init"]);
    let fed = dir.feed(&dir.repo());
    assert!(fed.status.success(), "{fed:?}");
    assert_eq!(statuses(&fed), ["ok"; 3]);

    let recent = dir.fatfish(&["recent", "--feeder", "git", "--snippet-bytes", "2000"]);
    let mut stored: Vec<(String, String, String)> = String::from_utf8(recent.stdout)
        .unwrap()
        .lines()
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            let s = |k: &str| v[k].as_str().unwrap().to_owned();
            (s("ref"), s("locator"), s("snippet"))
        })
        .collect();
    stored.sort();
    let mut want = vec![
        (shas[1].clone(), body.replace('\t', " ")),
        (
            shas[2].clone(),
            "Fix flaky clock test: use a manual clock".into(),
        ),
        (shas[3].clone(), "Rename the snippet helper".into()),
    ];
    want.sort();
    let want: Vec<_> = want
        .into_iter()
        .map(|(sha, text)| (sha, "synth-repo".to_owned(), text))
        .collect();
    assert_eq!(stored, want);

    let again = dir.feed(&dir.repo());
    assert!(again.status.success(), "{again:?}");
    assert_eq!(statuses(&again), ["dup"; 3]);

    let context = dir.fatfish(&["context", "flaky", "clock", "test"]);
    let context = String::from_utf8(context.stdout).unwrap();
    let bullet = format!(
        "\n- [git {}] Fix flaky clock test: use a manual clock\n",
        &shas[2][..7]
    );
    assert!(context.contains(&bullet), "{context}");

    let status: Value = serde_json::from_slice(&dir.fatfish(&["status", "--json"]).stdout).unwrap();
    assert_eq!(status["sources"][0]["id"], "git");
    assert_eq!(status["sources"][0]["state"], "live");
    assert_eq!(status["sources"][0]["detail"], "1 repo");
    assert_eq!(status["continuity"], "healthy");
}

#[test]
fn feed_git_splits_more_than_500_commits_across_ingest_calls() {
    let dir = Dir::new("split");
    let stream: String = (1..=501)
        .map(|n| {
            let from: &[u32] = if n == 1 { &[] } else { &[n - 1] };
            commit("synth", n, 1, &format!("Synthetic commit {n}"), from)
        })
        .collect();
    dir.import(&stream);
    dir.fatfish(&["init"]);
    let fed = dir.feed(&dir.repo());
    assert!(fed.status.success(), "{fed:?}");
    assert_eq!(statuses(&fed), vec!["ok"; 501]);
}

#[test]
fn feed_git_outside_a_repo_fails_and_stores_nothing() {
    let dir = Dir::new("norepo");
    dir.fatfish(&["init"]);
    let fed = dir.feed(&dir.repo());
    assert!(!fed.status.success(), "{fed:?}");
    assert!(fed.stdout.is_empty(), "{fed:?}");
    let status: Value = serde_json::from_slice(&dir.fatfish(&["status", "--json"]).stdout).unwrap();
    assert_eq!(status["sources"][0]["state"], "not_connected");
}

#[test]
fn smoke_script_passes() {
    let dir = Dir::new("smoke");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/fatfish-smoke.sh");
    let out = dir.command("sh", &dir.0).arg(script).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"fatfish smoke: PASS\n");
}
