//! Probe-only SQLCipher ABI adapter. No production journal or SQLite fallback.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const BUILD: &str = include_str!("../native/sqlcipher-build.json");
const CANARY: &str = "FATFISH_SYNTHETIC_ONLY_SP03_91D752C0";
type Open = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type Close = unsafe extern "C" fn(*mut c_void) -> c_int;
type Prepare = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    c_int,
    *mut *mut c_void,
    *mut *const c_char,
) -> c_int;
type Step = unsafe extern "C" fn(*mut c_void) -> c_int;
type Finalize = unsafe extern "C" fn(*mut c_void) -> c_int;
type Columns = unsafe extern "C" fn(*mut c_void) -> c_int;
type Text = unsafe extern "C" fn(*mut c_void, c_int) -> *const u8;
type Bytes = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type Key = unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int;

struct Library(*mut c_void);

impl Library {
    fn open(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("absolute_library_path_required".into());
        }
        let path = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "invalid_path")?;
        // SAFETY: path is NUL-terminated and RTLD_LOCAL keeps exports local. Only
        // an owner-supplied library is executed; never accept a path from content.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return Err("library_unavailable".into());
        }
        Ok(Self(handle))
    }

    // SAFETY contract: T must be the exact C ABI function-pointer type named by
    // symbol. All call sites below use SQLite's published C signatures. Symbols
    // are used only while Library is alive. No Send/Sync implementation exists.
    unsafe fn symbol<T: Copy>(&self, name: &CStr) -> Result<T, String> {
        // SAFETY: the dlopen handle remains live; name is NUL-terminated.
        let pointer = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        if pointer.is_null() {
            return Err(format!("missing_symbol:{}", name.to_string_lossy()));
        }
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of_val(&pointer));
        // SAFETY: caller supplies the exact signature, per the contract above.
        Ok(unsafe { std::mem::transmute_copy(&pointer) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: every connection and symbol borrower is gone before Library.
        unsafe { libc::dlclose(self.0) };
    }
}

struct SqlCipher {
    open: Open,
    close: Close,
    prepare: Prepare,
    step: Step,
    finalize: Finalize,
    columns: Columns,
    text: Text,
    bytes: Bytes,
    key: Option<Key>,
    _library: Library,
}

impl SqlCipher {
    fn load(path: &Path) -> Result<Self, String> {
        let library = Library::open(path)?;
        // SAFETY: these are the exact published SQLite/SQLCipher C signatures.
        // The owning Library outlives all function pointers and connections.
        unsafe {
            Ok(Self {
                open: library.symbol(c"sqlite3_open_v2")?,
                close: library.symbol(c"sqlite3_close")?,
                prepare: library.symbol(c"sqlite3_prepare_v2")?,
                step: library.symbol(c"sqlite3_step")?,
                finalize: library.symbol(c"sqlite3_finalize")?,
                columns: library.symbol(c"sqlite3_column_count")?,
                text: library.symbol(c"sqlite3_column_text")?,
                bytes: library.symbol(c"sqlite3_column_bytes")?,
                key: library.symbol(c"sqlite3_key").ok(),
                _library: library,
            })
        }
    }

    fn connection(&self, path: &Path, readonly: bool) -> Result<Connection<'_>, String> {
        let path = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "invalid_path")?;
        let mut handle = std::ptr::null_mut();
        // No URI or CREATE flags. Disk files must already have been reserved.
        let flags = if readonly { 1 } else { 2 };
        // SAFETY: valid strings/out pointer, no concurrent use of the connection.
        let status = unsafe { (self.open)(path.as_ptr(), &mut handle, flags, std::ptr::null()) };
        if handle.is_null() {
            return Err(format!("sqlite_open_{status}"));
        }
        let connection = Connection { api: self, handle };
        if status != 0 {
            return Err(format!("sqlite_open_{status}"));
        }
        Ok(connection)
    }
}

struct Connection<'a> {
    api: &'a SqlCipher,
    handle: *mut c_void,
}

impl Connection<'_> {
    fn key(&self, key: &[u8]) -> Result<(), String> {
        if key.len() != 32 {
            return Err("key_must_be_32_bytes".into());
        }
        let apply = self.api.key.ok_or("not_sqlcipher")?;
        // SAFETY: connection is live and owned by this thread. SQLCipher copies
        // the key during this synchronous call; the borrowed input stays live.
        let status = unsafe { apply(self.handle, key.as_ptr().cast(), key.len() as c_int) };
        if status != 0 {
            return Err(format!("key_status_{status}"));
        }
        Ok(())
    }

    fn query(&self, sql: &str) -> Result<Vec<Vec<String>>, String> {
        let sql = CString::new(sql).map_err(|_| "invalid_sql")?;
        let mut handle = std::ptr::null_mut();
        // SAFETY: live same-thread connection, valid SQL and output pointer.
        let status = unsafe {
            (self.api.prepare)(
                self.handle,
                sql.as_ptr(),
                -1,
                &mut handle,
                std::ptr::null_mut(),
            )
        };
        let statement = Statement {
            api: self.api,
            handle,
        };
        if status != 0 || handle.is_null() {
            return Err(format!("sqlite_query_{status}"));
        }
        let mut rows = Vec::new();
        loop {
            // SAFETY: statement is initialized and remains live until Drop.
            match unsafe { (self.api.step)(statement.handle) } {
                101 => return Ok(rows),
                100 => {
                    if rows.len() >= 1024 {
                        return Err("row_limit".into());
                    }
                    // SAFETY: sqlite3_step returned SQLITE_ROW for this statement.
                    let count = unsafe { (self.api.columns)(statement.handle) };
                    if !(0..=32).contains(&count) {
                        return Err("column_limit".into());
                    }
                    let mut row = Vec::new();
                    for i in 0..count {
                        // SAFETY: i is a valid column; SQLite owns these bytes
                        // until the next step/finalize. Copy before that happens.
                        let value = unsafe {
                            let pointer = (self.api.text)(statement.handle, i);
                            let len = (self.api.bytes)(statement.handle, i);
                            if !(0..=8192).contains(&len) {
                                return Err("value_limit".into());
                            }
                            if pointer.is_null() {
                                String::new()
                            } else {
                                String::from_utf8_lossy(std::slice::from_raw_parts(
                                    pointer,
                                    len as usize,
                                ))
                                .into_owned()
                            }
                        };
                        row.push(value);
                    }
                    rows.push(row);
                }
                code => return Err(format!("sqlite_query_{}", code & 255)),
            }
        }
    }

    fn scalar(&self, sql: &str) -> Result<String, String> {
        Ok(self
            .query(sql)?
            .first()
            .and_then(|r| r.first())
            .cloned()
            .unwrap_or_default())
    }

    fn configure(&self) -> Result<(), String> {
        for sql in [
            "PRAGMA temp_store=MEMORY",
            "PRAGMA secure_delete=ON",
            "PRAGMA foreign_keys=ON",
            "PRAGMA cache_size=-2048",
            "PRAGMA mmap_size=0",
        ] {
            self.query(sql)?;
        }
        if self.scalar("PRAGMA temp_store")? != "2" || self.scalar("PRAGMA secure_delete")? != "1" {
            return Err("unsafe_runtime_settings".into());
        }
        Ok(())
    }
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        // SAFETY: all statements have been finalized, library is still live.
        unsafe { (self.api.close)(self.handle) };
    }
}

struct Statement<'a> {
    api: &'a SqlCipher,
    handle: *mut c_void,
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        // SAFETY: either a live statement or NULL (SQLite permits NULL).
        unsafe { (self.api.finalize)(self.handle) };
    }
}

pub struct StorageProbe;

impl StorageProbe {
    pub fn inspect(library: &str) -> Result<Value, String> {
        let path = Path::new(library);
        let api = SqlCipher::load(path)?;
        // System dyld-cache libraries may have no standalone file. They can be
        // inspected, but an absent artifact hash can never satisfy the build pin.
        let hash = fs::read(path).ok().map(|bytes| Self::digest_hex(&bytes));
        let db = api.connection(Path::new(":memory:"), false)?;
        let cipher = db.scalar("PRAGMA cipher_version")?;
        let sqlite = db.scalar("SELECT sqlite_version()")?;
        let source = db.scalar("SELECT sqlite_source_id()")?;
        let options: Vec<String> = db
            .query("PRAGMA compile_options")?
            .into_iter()
            .flatten()
            .collect();
        let pin: Value = serde_json::from_str(BUILD).map_err(|_| "invalid_build_manifest")?;
        let version: Vec<u32> = sqlite.split('.').filter_map(|p| p.parse().ok()).collect();
        let number = match version.as_slice() {
            [a, b, c] => a * 1_000_000 + b * 1000 + c,
            _ => 0,
        };
        let missing: Vec<&str> = pin["required_compile_options"]
            .as_array()
            .ok_or("invalid_build_manifest")?
            .iter()
            .filter_map(Value::as_str)
            .filter(|o| !options.iter().any(|v| v == o))
            .collect();
        // cipher_provider names the crypto library the loader actually bound, but
        // only once keying has created a codec context. Read it last: a library
        // that is not SQLCipher may still export sqlite3_key and reject the call,
        // and that must leave an unknown provider, not a failed inspection. The
        // database is in memory and discarded; nothing reaches disk.
        let keyed = api.key.is_some() && db.key(Self::random_key()?.as_slice()).is_ok();
        let (provider, provider_version) = if keyed {
            (
                db.scalar("PRAGMA cipher_provider").unwrap_or_default(),
                db.scalar("PRAGMA cipher_provider_version")
                    .unwrap_or_default(),
            )
        } else {
            (String::new(), String::new())
        };
        let platform = format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH);
        let artifact = &pin["artifacts"][&platform];
        let pinned = hash.is_some()
            && artifact["sha256"].as_str() == hash.as_deref()
            && artifact["crypto_provider"].as_str() == Some(provider.as_str())
            && artifact["crypto_provider_version"].as_str() == Some(provider_version.as_str())
            && pin["sqlite_source_id"].as_str() == Some(source.as_str())
            && cipher.split_whitespace().next() == pin["candidate_version"].as_str();
        let encryption_present = !cipher.is_empty() && api.key.is_some();
        let eligible = encryption_present
            && pinned
            && missing.is_empty()
            && number >= pin["sqlite_minimum_number"].as_u64().unwrap_or(u64::MAX) as u32;
        Ok(
            json!({"spike":"SP-03","kind":"runtime_manifest","status":if eligible {"ELIGIBLE_FOR_SYNTHETIC_TEST"} else {"BLOCKED"},
            "platform":platform,"artifact_sha256":hash,"cipher_version":cipher,
            "crypto_provider":provider,"crypto_provider_version":provider_version,"sqlite_version":sqlite,
            "sqlite_source_id":source,"compile_options":options,"missing_compile_options":missing,
            "encryption_present":encryption_present,"build_pinned":pinned,"storage_test_eligible":eligible,
            "capture_enabled":false,"disk_database_opened":false}),
        )
    }

    /// Cipher round trip under a key that exists only for this process.
    ///
    /// It exercises the pinned library, not the key lifecycle: no OS key store
    /// is involved, so it cannot stand in for the macOS Keychain gate.
    pub fn exercise_ephemeral(library: &str, directory: &str) -> Result<Value, String> {
        let key = Self::random_key()?;
        let mut report = Self::exercise(library, directory, key.as_slice(), true)?;
        report["key_source"] = json!("ephemeral_process_only_no_key_store");
        Ok(report)
    }

    pub fn exercise(
        library: &str,
        directory: &str,
        key: &[u8],
        create: bool,
    ) -> Result<Value, String> {
        if key.len() != 32 {
            return Err("key_must_be_32_bytes".into());
        }
        let manifest = Self::inspect(library)?;
        crate::Report::emit(manifest.clone());
        if manifest["storage_test_eligible"] != true {
            return Err("unverified_sqlcipher_build_no_store_opened".into());
        }
        let directory = Path::new(directory);
        if !directory.is_absolute() {
            return Err("absolute_fixture_directory_required".into());
        }
        let path = directory.join("synthetic-sp03.db");
        if create {
            // create_dir/create_new are exclusive; never reset or reuse a journal.
            DirBuilder::new()
                .mode(0o700)
                .create(directory)
                .map_err(|_| "fixture_directory_must_be_new")?;
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| "fixture_file_reservation_failed")?;
        } else if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return Err("existing_fixture_missing_no_reset".into());
        }
        let api = SqlCipher::load(Path::new(library))?;
        let db = api.connection(&path, !create)?;
        db.key(key)?;
        db.configure()?;
        if create {
            if db.scalar("PRAGMA journal_mode=WAL")? != "wal" {
                return Err("wal_not_enabled".into());
            }
            db.query("PRAGMA wal_autocheckpoint=0")?;
            db.query("CREATE TABLE fixture (body TEXT NOT NULL)")?;
            db.query(&format!("INSERT INTO fixture VALUES ('{CANARY}')"))?;
            db.query("CREATE VIRTUAL TABLE search USING fts5(body)")?;
            db.query("INSERT INTO search(search,rank) VALUES('secure-delete',1)")?;
            db.query("INSERT INTO search SELECT body FROM fixture")?;
        }
        if db.scalar("SELECT body FROM fixture")? != CANARY
            || db.scalar("SELECT count(*) FROM search WHERE search MATCH 'FATFISH_SYNTHETIC_ONLY_SP03_91D752C0'")? != "1" {
            return Err("correct_key_or_fts_read_failed".into());
        }
        Self::scan_fixture_files(directory)?;
        drop(db);
        let before = Self::file_hash(&path)?;
        let mut wrong = Zeroizing::new([0x5Au8; 32]);
        if wrong.as_slice() == key {
            wrong[0] ^= 1;
        }
        let bad = api.connection(&path, true)?;
        bad.key(wrong.as_slice())?;
        let wrong_result = bad.query("SELECT count(*) FROM sqlite_master");
        drop(bad);
        if wrong_result != Err("sqlite_query_26".into()) {
            return Err("wrong_key_did_not_fail_with_notadb".into());
        }
        if before != Self::file_hash(&path)? {
            return Err("wrong_key_modified_fixture".into());
        }
        let unkeyed = api.connection(&path, true)?;
        let unkeyed_result = unkeyed.query("SELECT count(*) FROM sqlite_master");
        drop(unkeyed);
        if unkeyed_result != Err("sqlite_query_26".into()) {
            return Err("missing_key_did_not_fail_with_notadb".into());
        }
        let reopened = api.connection(&path, true)?;
        reopened.key(key)?;
        reopened.configure()?;
        if reopened.scalar("SELECT body FROM fixture")? != CANARY {
            return Err("correct_key_reopen_failed".into());
        }
        Self::scan_fixture_files(directory)?;
        Ok(json!({"spike":"SP-03","status":"SYNTHETIC_STORAGE_PASS",
            "wrong_key":"SQLITE_NOTADB","missing_key":"SQLITE_NOTADB",
            "correct_key_reopen":true,"fts5":true,
            "database_unchanged_by_wrong_key":true,"fixture_files_plaintext_scan":"pass",
            "physical_lock":"NOT_RUN","system_temp_scan":"NOT_RUN",
            "restart_mode":!create,"capture_enabled":false,"release_approved":false}))
    }

    fn random_key() -> Result<Zeroizing<[u8; 32]>, String> {
        let mut key = Zeroizing::new([0u8; 32]);
        fs::File::open("/dev/urandom")
            .and_then(|mut source| source.read_exact(key.as_mut_slice()))
            .map_err(|_| "os_randomness_unavailable")?;
        Ok(key)
    }

    fn file_hash(path: &Path) -> Result<Vec<u8>, String> {
        Ok(Sha256::digest(fs::read(path).map_err(|_| "fixture_read_failed")?).to_vec())
    }

    // sha2 0.11 Output is hybrid-array::Array, which has no LowerHex.
    fn digest_hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        Sha256::digest(bytes)
            .iter()
            .fold(String::with_capacity(64), |mut out, &b| {
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0xf) as usize] as char);
                out
            })
    }

    fn scan_fixture_files(directory: &Path) -> Result<(), String> {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let path: PathBuf = directory.join(format!("synthetic-sp03.db{suffix}"));
            match fs::read(path) {
                // An encrypted database never keeps SQLite's plaintext file header.
                Ok(bytes) if suffix.is_empty() && bytes.starts_with(b"SQLite format 3\0") => {
                    return Err("plaintext_sqlite_header_in_fixture".into());
                }
                Ok(bytes) if bytes.windows(CANARY.len()).any(|p| p == CANARY.as_bytes()) => {
                    return Err("plaintext_canary_in_fixture_files".into());
                }
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err("fixture_scan_failed".into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_hex_matches_empty_sha256_vector() {
        assert_eq!(
            StorageProbe::digest_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
