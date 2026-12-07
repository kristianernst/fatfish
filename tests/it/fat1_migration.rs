//! FAT-1 keyfile / migration CLI coverage.
//!
//! All cases run. The key-folder cases were `#[ignore]`d until the FAT-1 key-file
//! branch landed and are on now. Keychain-era state is fixture files only, never a
//! real Keychain or `security` CLI.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fat1-migration");

struct Home(PathBuf);

impl Home {
    /// Exclusive `0700` temp root. Never `remove_dir_all` a predictable path first.
    fn new(tag: &str) -> Self {
        let mut last = String::new();
        for attempt in 0..32u32 {
            let name = format!(
                "fatfish-fat1-{}-{}-{:08x}-{}",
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

fn decode_hex(path: &Path) -> Vec<u8> {
    let text = fs::read_to_string(path).unwrap();
    let hex: String = text.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    assert!(hex.len().is_multiple_of(2), "{}", path.display());
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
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

fn plant_keychain_era(home: &Home) {
    let src = Path::new(FIXTURES).join("keychain-era/agents");
    let dst = home.journal_dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(home.home())
        .unwrap();
    let _ = fs::set_permissions(home.home(), fs::Permissions::from_mode(0o700));
    std::fs::DirBuilder::new().mode(0o700).create(&dst).unwrap();
    let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o700));
    // Keep the fixture's `.keep` so the directory is non-empty like a real journal root.
    fs::copy(src.join(".keep"), dst.join(".keep")).unwrap();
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

// --- Key file and journal pre-states ------------------------------------------

#[test]
fn fresh_init_creates_0600_key_in_0700_dirs() {
    let home = Home::new("fresh");
    let run = home.run(&["init"]);
    assert_eq!(run.code, 0, "stderr={}", run.err);
    assert_eq!(mode(&home.key()), 0o600);
    assert_eq!(mode(&home.journal_dir()), 0o700);
    assert_eq!(mode(home.key().parent().unwrap()), 0o700);
    assert!(home.journal_db().is_file());
}

#[test]
fn reopen_after_init_is_already_initialized() {
    let home = Home::new("reopen");
    assert_eq!(home.run(&["init"]).code, 0);
    let again = home.run(&["init"]);
    assert_eq!(again.code, 0, "stderr={}", again.err);
    assert!(
        again.out.contains("already_initialized") || again.err.contains("Already"),
        "out={} err={}",
        again.out,
        again.err
    );
    let status = home.run(&["status"]);
    assert_eq!(status.code, 0, "stderr={}", status.err);
}

#[test]
fn digest_intact_across_reopen() {
    let home = Home::new("digest");
    assert_eq!(home.run(&["init"]).code, 0);
    assert_eq!(home.run(&["source", "enable", "notes"]).code, 0);
    let body = "FAT-1 digest marker 9f3c2a";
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
fn keychain_era_fixture_is_refused_with_key_missing() {
    let home = Home::new("keychain-era");
    plant_keychain_era(&home);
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
fn refuse_0644_and_0640_key() {
    for (tag, perm) in [("0644", 0o644), ("0640", 0o640)] {
        let home = Home::new(tag);
        assert_eq!(home.run(&["init"]).code, 0);
        fs::set_permissions(home.key(), fs::Permissions::from_mode(perm)).unwrap();
        let open = home.run(&["recent"]);
        assert_eq!(open.code, 2, "{tag} stderr={}", open.err);
        assert_eq!(
            open.json_code().as_deref(),
            Some("key_permissions_too_open"),
            "{tag}"
        );
        assert_eq!(mode(&home.key()), perm, "{tag}: never chmodded");
    }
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
    let truncated = decode_hex(&Path::new(FIXTURES).join("keys/truncated-16.hex"));
    assert_eq!(truncated.len(), 16);

    for (tag, bytes) in [
        ("truncated", truncated.as_slice()),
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
    let planted = decode_hex(&Path::new(FIXTURES).join("keys/valid-32.hex"));
    plant_key(&home.key(), &planted, 0o600);
    let before = fs::read(home.key()).unwrap();
    let init = home.run(&["init"]);
    // Key exists → already_initialized path; without journal → journal_missing.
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
    // FAT-1 follow-up: every racer exits 0 — one creates, the rest lose the
    // link race (or see the key first) and report `already_initialized`, never
    // `internal` or `journal_missing` for a journal still being created.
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

/// FAT-1 follow-up: temps a crashed publish left behind (dead pid) are reaped —
/// by the next `init` before a key exists, and by any later command after one
/// does, including a temp that is a second hard link to the key itself. A temp
/// whose pid is still alive is never reaped.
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
    // Process-level SIGKILL of `fatfish init` at several delays. Precise mid-write
    // seams would need cfg(test) hooks in Ryan's engine files (off-limits); timing
    // + filesystem pre-states cover the behavioural invariant instead.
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
        // FAT-1 follow-up: whatever the kill left, one more `init` (any outcome)
        // reaps the dead pid's key temp; no `.agents.key.*` may survive it.
        let _ = home.run(&["init"]);
        assert!(
            key_temps(&home).is_empty(),
            "key temp left after SIGKILL at {delay_us}us: {:?}",
            key_temps(&home)
        );
    }
}

#[test]
fn prestate_journal_dir_without_key_stays_refused() {
    let home = Home::new("prestate-jdir");
    plant_keychain_era(&home);
    assert_no_journal_db_without_key(&home);
    assert_eq!(
        home.run(&["recent"]).json_code().as_deref(),
        Some("key_missing")
    );
}

#[test]
fn prestate_key_without_journal_db_is_journal_missing() {
    let home = Home::new("prestate-key");
    let planted = decode_hex(&Path::new(FIXTURES).join("keys/valid-32.hex"));
    plant_key(&home.key(), &planted, 0o600);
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
    // Touch an empty journal.db placeholder would be "journal without valid key";
    // plant only the dir so we assert key_invalid on the zero-byte key.
    let open = home.run(&["recent"]);
    assert_eq!(open.code, 2, "stderr={}", open.err);
    assert_eq!(open.json_code().as_deref(), Some("key_invalid"));
}

// --- Key folder (FAT-1 key file) ---------------------------------------------

#[test]
fn refuse_0755_key_directory() {
    let home = Home::new("dir-0755");
    assert_eq!(home.run(&["init"]).code, 0);
    fs::set_permissions(
        home.key().parent().unwrap(),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let open = home.run(&["recent"]);
    assert_eq!(open.code, 2, "stderr={}", open.err);
    assert_eq!(
        open.json_code().as_deref(),
        Some("key_permissions_too_open")
    );
    assert_eq!(
        open.err,
        "Key folder is open to others\nFix it with: chmod 700 ~/h\n"
    );
    assert_eq!(mode(home.key().parent().unwrap()), 0o755, "never chmodded");
}

#[test]
fn init_refuses_open_folder_before_writing_key() {
    let home = Home::new("open-folder-init");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(home.home())
        .unwrap();
    fs::set_permissions(home.home(), fs::Permissions::from_mode(0o755)).unwrap();
    let init = home.run(&["init"]);
    assert_eq!(init.code, 2, "stderr={}", init.err);
    assert_eq!(
        init.json_code().as_deref(),
        Some("key_permissions_too_open")
    );
    assert_eq!(
        init.err,
        "Key folder is open to others, nothing changed\nFix it with: chmod 700 ~/h\n"
    );
    assert_eq!(mode(&home.home()), 0o755, "never chmodded");
    assert!(!home.key().exists(), "no key written");
    assert!(!home.journal_db().exists(), "no journal written");
}

#[test]
fn refuse_loose_key_dir_modes() {
    let home = Home::new("loose-dirs");
    assert_eq!(home.run(&["init"]).code, 0);
    let dir = home.key().parent().unwrap().to_path_buf();
    for loose in [0o755, 0o750, 0o705, 0o770, 0o711] {
        fs::set_permissions(&dir, fs::Permissions::from_mode(loose)).unwrap();
        let open = home.run(&["recent"]);
        assert_eq!(
            open.json_code().as_deref(),
            Some("key_permissions_too_open"),
            "{loose:o}"
        );
        assert_eq!(mode(&dir), loose, "{loose:o}: never chmodded");
    }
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

#[test]
fn key_folder_owned_by_another_user_is_refused() {
    // CLI `--home DIR` owns both key and journal parents, so a foreign-owned
    // key folder cannot be aimed at without writing under that folder. Ryan's
    // engine unit test uses Paths { key: /root/agents.key, ... }. Here we only
    // cover the reachable CLI stand-in: an open (0755) folder we own.
    let home = Home::new("foreign-dir-cli");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(home.home())
        .unwrap();
    fs::set_permissions(home.home(), fs::Permissions::from_mode(0o755)).unwrap();
    let init = home.run(&["init"]);
    assert_eq!(init.code, 2, "stderr={}", init.err);
    assert_eq!(
        init.json_code().as_deref(),
        Some("key_permissions_too_open")
    );
    assert!(!home.key().exists());
}
