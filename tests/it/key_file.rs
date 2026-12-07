//! Key-file (`agents.key`) security, crash-safety, race, and temp-reaping CLI coverage.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

struct Home(PathBuf);

impl Home {
    /// Exclusive `0700` temp root. Never `remove_dir_all` a predictable path first.
    fn new(tag: &str) -> Self {
        let mut last = String::new();
        for attempt in 0..32u32 {
            let name = format!(
                "fatfish-keyfile-{}-{}-{:08x}-{}",
                tag,
                std::process::id(),
                nonce(attempt),
                attempt
            );
            let dir = std::env::temp_dir().join(name);
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Self(fs::canonicalize(dir).unwrap()),
                Err(e) => last = e.to_string(),
            }
        }
        panic!("exclusive temp home: {last}");
    }

    fn home(&self) -> PathBuf {
        self.0.join("h")
    }

    fn key(&self) -> PathBuf {
        self.home().join("agents.key")
    }

    fn journal_dir(&self) -> PathBuf {
        self.home().join("agents")
    }

    fn journal_db(&self) -> PathBuf {
        self.journal_dir().join("journal.db")
    }

    fn run(&self, args: &[&str]) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fatfish"));
        command
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env_remove("FATFISH_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .arg("--home")
            .arg(self.home())
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = command.output().unwrap();
        Run {
            code: output.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    fn spawn_init(&self) -> std::process::Child {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fatfish"));
        command
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env_remove("FATFISH_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .arg("--home")
            .arg(self.home())
            .arg("init")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        command.spawn().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct Run {
    code: i32,
    out: String,
    err: String,
}

impl Run {
    fn json_code(&self) -> Option<String> {
        let line = self.out.lines().next()?;
        let v: Value = serde_json::from_str(line).ok()?;
        v.get("code").and_then(|c| c.as_str()).map(str::to_owned)
    }
}

fn nonce(attempt: u32) -> u32 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    std::process::id().hash(&mut h);
    attempt.hash(&mut h);
    if let Ok(dur) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        dur.as_nanos().hash(&mut h);
    }
    h.finish() as u32
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn plant_key(path: &Path, bytes: &[u8], perm: u32) {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .unwrap();
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(perm)).unwrap();
}

/// A pid that has exited and been waited for, so `kill(pid, 0)` finds nothing.
fn dead_pid() -> u32 {
    let mut child = Command::new("true").spawn().expect("spawn true");
    let pid = child.id();
    child.wait().expect("wait for true");
    pid
}

/// A `.agents.key.<pid>.<nonce>` temp as `write_key` would leave it (0600).
fn plant_key_temp(home: &Home, pid: u32, nonce: u64, bytes: &[u8]) -> PathBuf {
    let path = home.home().join(format!(".agents.key.{pid}.{nonce}"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
    path
}

fn key_temps(home: &Home) -> Vec<PathBuf> {
    fs::read_dir(home.home())
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(".agents.key."))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn plant_journal_dir_without_key(home: &Home) {
    let dst = home.journal_dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(home.home())
        .unwrap();
    let _ = fs::set_permissions(home.home(), fs::Permissions::from_mode(0o700));
    std::fs::DirBuilder::new().mode(0o700).create(&dst).unwrap();
    let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o700));
    // Keep a marker file so the directory is non-empty like a real journal root.
    fs::write(dst.join(".keep"), b"").unwrap();
    assert!(!home.key().exists());
    assert!(dst.is_dir());
}

fn assert_no_journal_db_without_key(home: &Home) {
    assert!(
        !home.journal_db().exists() || home.key().exists(),
        "forbidden state: journal.db without agents.key under {}",
        home.home().display()
    );
}

#[test]
fn digest_intact_across_reopen() {
    let home = Home::new("digest");
    assert_eq!(home.run(&["init"]).code, 0);
    assert_eq!(home.run(&["source", "enable", "notes"]).code, 0);
    let body = "keyfile digest marker 9f3c2a";
    let ingest = home.run(&["ingest", "--feeder", "note", "--text", body]);
    assert_eq!(ingest.code, 0, "stderr={}", ingest.err);

    let key_before = fs::read(home.key()).unwrap();
    let recent = home.run(&["recent"]);
    assert_eq!(recent.code, 0, "stderr={}", recent.err);
    assert!(
        recent.out.contains(body),
        "recent missing body: out={} err={}",
        recent.out,
        recent.err
    );

    assert_eq!(home.run(&["status"]).code, 0);
    let again = home.run(&["recent"]);
    assert_eq!(again.code, 0, "stderr={}", again.err);
    assert!(
        again.out.contains(body),
        "reopen lost body: out={} err={}",
        again.out,
        again.err
    );
    assert_eq!(fs::read(home.key()).unwrap(), key_before);
}

#[test]
fn journal_dir_without_key_is_refused_with_key_missing() {
    let home = Home::new("journal-no-key");
    plant_journal_dir_without_key(&home);
    let recent = home.run(&["recent"]);
    assert_eq!(recent.code, 2, "out={} err={}", recent.out, recent.err);
    assert_eq!(recent.json_code().as_deref(), Some("key_missing"));
    assert_eq!(recent.err, "Journal found but no key\n");
    let init = home.run(&["init"]);
    assert_eq!(init.code, 2, "out={} err={}", init.out, init.err);
    assert_eq!(init.json_code().as_deref(), Some("key_missing"));
    assert!(!home.key().exists(), "refuse must not invent a key");
    assert_no_journal_db_without_key(&home);
}

#[test]
fn refuse_symlinked_key() {
    let home = Home::new("symlink-key");
    assert_eq!(home.run(&["init"]).code, 0);
    let real = home.home().join("agents.key.real");
    fs::rename(home.key(), &real).unwrap();
    std::os::unix::fs::symlink(&real, home.key()).unwrap();
    let open = home.run(&["recent"]);
    assert_eq!(open.code, 2, "stderr={}", open.err);
    assert_eq!(open.json_code().as_deref(), Some("key_invalid"));
}

#[test]
fn refuse_truncated_zero_and_wrong_length_key() {
    for (tag, bytes) in [
        ("truncated", &[0xABu8; 16][..]),
        ("zero", &[][..]),
        ("31", &[0u8; 31][..]),
        ("33", &[0u8; 33][..]),
    ] {
        let home = Home::new(tag);
        plant_key(&home.key(), bytes, 0o600);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(home.journal_dir())
            .unwrap();
        let open = home.run(&["recent"]);
        assert_eq!(open.code, 2, "{tag} stderr={}", open.err);
        assert_eq!(
            open.json_code().as_deref(),
            Some("key_invalid"),
            "{tag} err={}",
            open.err
        );
    }
}

#[test]
fn refuse_garbage_non_file_key_path() {
    let home = Home::new("garbage-dir-key");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(home.home())
        .unwrap();
    // agents.key as a directory is not a 32-byte file.
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(home.key())
        .unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(home.journal_dir())
        .unwrap();
    let open = home.run(&["recent"]);
    assert_eq!(open.code, 2, "stderr={}", open.err);
    assert_eq!(open.json_code().as_deref(), Some("key_invalid"));
}

#[test]
fn init_does_not_overwrite_preplanted_key() {
    let home = Home::new("preplant");
    plant_key(&home.key(), &[0x42u8; 32], 0o600);
    let before = fs::read(home.key()).unwrap();
    let init = home.run(&["init"]);
    // Key exists -> already_initialized path; without journal -> journal_missing.
    assert_eq!(init.code, 2, "out={} err={}", init.out, init.err);
    assert_eq!(init.json_code().as_deref(), Some("journal_missing"));
    assert_eq!(fs::read(home.key()).unwrap(), before, "O_EXCL / no replace");
    assert!(!home.journal_db().exists());
}

#[test]
fn concurrent_init_never_leaves_journal_db_without_key() {
    let home = Home::new("race");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(home.home())
        .unwrap();
    // Every racer exits 0: one creates, the rest lose the link race (or see the
    // key first) and report `already_initialized`, never `internal` or
    // `journal_missing` for a journal still being created.
    let children: Vec<std::process::Child> = (0..8).map(|_| home.spawn_init()).collect();
    let mut created = 0;
    let mut already = 0;
    for child in children {
        let output = child.wait_with_output().unwrap();
        let run = Run {
            code: output.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        };
        assert_eq!(run.code, 0, "out={} err={}", run.out, run.err);
        if run.out.contains("\"status\":\"already_initialized\"") {
            already += 1;
        } else if run.out.contains("\"key_path\"") {
            created += 1;
        } else {
            panic!("unexpected init output: out={} err={}", run.out, run.err);
        }
    }
    assert_eq!((created, already), (1, 7), "exactly one init creates");
    assert_no_journal_db_without_key(&home);
    assert!(home.journal_db().is_file());
    let meta = fs::symlink_metadata(home.key()).unwrap();
    assert_eq!(
        (meta.len(), mode(&home.key()), meta.nlink()),
        (32, 0o600, 1)
    );
    assert!(key_temps(&home).is_empty(), "no key temp left behind");
    assert_eq!(home.run(&["status"]).code, 0);
}

/// Temps a crashed publish left behind (dead pid) are reaped — by the next
/// `init` before a key exists, and by any later command after one does,
/// including a temp that is a second hard link to the key itself. A temp whose
/// pid is still alive is never reaped.
#[test]
fn crashed_key_temps_are_reaped_by_init_and_by_status() {
    let dead = dead_pid();

    let fresh = Home::new("reap-fresh");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(fresh.home())
        .unwrap();
    let orphan = plant_key_temp(&fresh, dead, 61, &[1u8; 32]);
    let init = fresh.run(&["init"]);
    assert_eq!(init.code, 0, "out={} err={}", init.out, init.err);
    assert!(!orphan.exists(), "orphan reaped by init");
    assert!(key_temps(&fresh).is_empty());

    let home = Home::new("reap-open");
    assert_eq!(home.run(&["init"]).code, 0);
    let key_before = fs::read(home.key()).unwrap();
    let stale = plant_key_temp(&home, dead, 62, &[2u8; 32]);
    let linked = home.home().join(format!(".agents.key.{dead}.63"));
    fs::hard_link(home.key(), &linked).unwrap();
    let live = plant_key_temp(&home, std::process::id(), 64, &[3u8; 32]);
    let status = home.run(&["status"]);
    assert_eq!(status.code, 0, "out={} err={}", status.out, status.err);
    assert!(!stale.exists(), "stale temp reaped by status");
    assert!(!linked.exists(), "hard-linked temp reaped by status");
    assert!(live.exists(), "a live pid's temp is kept");
    assert_eq!(fs::read(home.key()).unwrap(), key_before);
    assert_eq!(fs::symlink_metadata(home.key()).unwrap().nlink(), 1);
}

#[test]
fn mid_init_sigkill_never_leaves_journal_db_without_key() {
    for delay_us in [0u64, 50, 200, 1_000, 5_000, 20_000] {
        let home = Home::new(&format!("sigkill-{delay_us}"));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(home.home())
            .unwrap();
        let mut child = home.spawn_init();
        if delay_us > 0 {
            std::thread::sleep(Duration::from_micros(delay_us));
        }
        let group = -i32::try_from(child.id()).unwrap();
        // SAFETY: kill(2) with a process-group id; no pointers.
        unsafe {
            let _ = libc::kill(group, libc::SIGKILL);
        }
        let status = child.wait().unwrap();
        // Finished before kill, or died by SIGKILL — either is fine.
        let _ = status.signal();
        assert_no_journal_db_without_key(&home);
        // Reopen: complete pair opens; half-written journal.db refuses without
        // claiming key_missing / not_initialized (the key file is present).
        if home.journal_db().exists() {
            assert!(home.key().exists());
            let reopen = home.run(&["status"]);
            if reopen.code != 0 {
                let code = reopen.json_code();
                assert_ne!(
                    code.as_deref(),
                    Some("key_missing"),
                    "{code:?} err={}",
                    reopen.err
                );
                assert_ne!(code.as_deref(), Some("not_initialized"), "{code:?}");
            }
        } else if home.key().exists() {
            let code = home.run(&["recent"]).json_code();
            assert_eq!(code.as_deref(), Some("journal_missing"));
        } else if home.journal_dir().exists() {
            let code = home.run(&["recent"]).json_code();
            assert!(
                matches!(
                    code.as_deref(),
                    Some("key_missing") | Some("not_initialized") | Some("journal_missing")
                ),
                "{code:?}"
            );
        }
        // Whatever the kill left, one more `init` reaps the dead pid's key temp.
        let _ = home.run(&["init"]);
        assert!(
            key_temps(&home).is_empty(),
            "key temp left after SIGKILL at {delay_us}us: {:?}",
            key_temps(&home)
        );
    }
}

#[test]
fn prestate_key_without_journal_db_is_journal_missing() {
    let home = Home::new("prestate-key");
    plant_key(&home.key(), &[0x42u8; 32], 0o600);
    assert_eq!(
        home.run(&["recent"]).json_code().as_deref(),
        Some("journal_missing")
    );
    assert!(!home.journal_db().exists());
}

#[test]
fn half_written_zero_byte_key_is_refused() {
    let home = Home::new("half-zero");
    plant_key(&home.key(), &[], 0o600);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(home.journal_dir())
        .unwrap();
    let open = home.run(&["recent"]);
    assert_eq!(open.code, 2, "stderr={}", open.err);
    assert_eq!(open.json_code().as_deref(), Some("key_invalid"));
}

#[test]
fn symlinked_key_folder_is_judged_by_target() {
    let home = Home::new("symlink-folder");
    assert_eq!(home.run(&["init"]).code, 0);
    let dir = home.key().parent().unwrap().to_path_buf();
    let real = dir.with_extension("real");
    fs::rename(&dir, &real).unwrap();
    std::os::unix::fs::symlink(&real, &dir).unwrap();
    assert_eq!(home.run(&["status"]).code, 0);
    fs::set_permissions(&real, fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(
        home.run(&["recent"]).json_code().as_deref(),
        Some("key_permissions_too_open")
    );
}
