//! SQLCipher build verification and the synthetic storage probe.
mod connection;
pub(crate) mod host;

use connection::SqlCipher;
pub(crate) use connection::{Cell, Connection, Param, VerifiedCipher};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use zeroize::Zeroizing;

const BUILD: &str = include_str!("../native/sqlcipher-build.json");
const CANARY: &str = "FATFISH_SYNTHETIC_ONLY_SP03_91D752C0";

pub struct StorageProbe;

impl StorageProbe {
    pub fn inspect(library: &str) -> Result<Value, String> {
        let path = Path::new(library);
        let api = SqlCipher::load(path)?;
        let pin: Value = serde_json::from_str(BUILD).map_err(|_| "invalid_build_manifest")?;
        Self::inspect_loaded(&api, &pin)
    }

    /// Fail-closed self-check of the statically linked SQLCipher; content-free manifest.
    pub fn inspect_linked() -> Result<Value, String> {
        let cipher = VerifiedCipher::linked()?;
        let pin: Value = serde_json::from_str(BUILD).map_err(|_| "invalid_build_manifest")?;
        Self::inspect_loaded(&cipher.api, &pin)
    }

    fn inspect_loaded(api: &Rc<SqlCipher>, pin: &Value) -> Result<Value, String> {
        let hash = api.artifact_sha256();
        let db = api.connection(Path::new(":memory:"), false)?;
        let cipher = db.scalar_text("PRAGMA cipher_version")?;
        let sqlite = db.scalar_text("SELECT sqlite_version()")?;
        let source = db.scalar_text("SELECT sqlite_source_id()")?;
        let options: Vec<String> = db
            .query("PRAGMA compile_options", &[])?
            .into_iter()
            .flatten()
            .filter_map(|cell| match cell {
                Cell::Text(text) => Some(text),
                _ => None,
            })
            .collect();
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
                db.scalar_text("PRAGMA cipher_provider").unwrap_or_default(),
                db.scalar_text("PRAGMA cipher_provider_version")
                    .unwrap_or_default(),
            )
        } else {
            (String::new(), String::new())
        };
        let platform = format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH);
        let artifact = &pin["artifacts"][&platform];
        let os_build = Self::os_build();
        let source_pinned = pin["sqlite_source_id"].as_str() == Some(source.as_str())
            && cipher.split_whitespace().next() == pin["candidate_version"].as_str();
        // Linked bytes come from the hash-gated amalgamation (build.rs), so the pin
        // is the source identity plus the crypto provider compiled in.
        let host = if cfg!(target_os = "macos") {
            "macos"
        } else {
            "other"
        };
        let linked_provider = pin["linked"]["crypto"][host].as_str();
        // CommonCrypto lives in Apple's shared cache and may report "unknown".
        // Its bytes are not covered by our dylib hash; bind eligibility to the OS.
        let os_pinned = api.is_linked()
            || std::env::consts::OS != "macos"
            || (os_build.is_some() && artifact["os_build"].as_str() == os_build.as_deref());
        let pinned = source_pinned
            && if api.is_linked() {
                linked_provider == Some(provider.as_str())
            } else {
                hash.is_some()
                    && os_pinned
                    && artifact["sha256"].as_str() == hash
                    && artifact["crypto_provider"].as_str() == Some(provider.as_str())
                    && artifact["crypto_provider_version"].as_str()
                        == Some(provider_version.as_str())
            };
        let encryption_present = !cipher.is_empty() && api.key.is_some();
        let eligible = encryption_present
            && pinned
            && missing.is_empty()
            && number >= pin["sqlite_minimum_number"].as_u64().unwrap_or(u64::MAX) as u32;
        Ok(
            json!({"spike":"SP-03","kind":"runtime_manifest","status":if eligible {"ELIGIBLE_FOR_SYNTHETIC_TEST"} else {"BLOCKED"},
            "platform":platform,"backend":if api.is_linked() {"linked"} else {"artifact"},
            "artifact_sha256":hash,"cipher_version":cipher,
            "os_build":os_build,"os_build_pinned":os_pinned,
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
        let cipher = VerifiedCipher::load(Path::new(library))?;
        let api = &cipher.api;
        let db: Connection = cipher.open(&path, key, !create)?;
        if create {
            if db.scalar_text("PRAGMA journal_mode=WAL")? != "wal" {
                return Err("wal_not_enabled".into());
            }
            db.execute("PRAGMA wal_autocheckpoint=0", &[])?;
            db.execute("CREATE TABLE fixture (body TEXT NOT NULL)", &[])?;
            db.execute("INSERT INTO fixture VALUES (?1)", &[Param::Text(CANARY)])?;
            db.execute("CREATE VIRTUAL TABLE search USING fts5(body)", &[])?;
            db.execute(
                "INSERT INTO search(search,rank) VALUES('secure-delete',?1)",
                &[Param::Integer(1)],
            )?;
            db.execute("INSERT INTO search SELECT body FROM fixture", &[])?;
        }
        if db.scalar_text("SELECT body FROM fixture")? != CANARY
            || db.scalar_text("SELECT count(*) FROM search WHERE search MATCH 'FATFISH_SYNTHETIC_ONLY_SP03_91D752C0'")? != "1" {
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
        let wrong_result = bad.query("SELECT count(*) FROM sqlite_master", &[]);
        drop(bad);
        if wrong_result != Err("sqlite_query_26".into()) {
            return Err("wrong_key_did_not_fail_with_notadb".into());
        }
        if before != Self::file_hash(&path)? {
            return Err("wrong_key_modified_fixture".into());
        }
        let unkeyed = api.connection(&path, true)?;
        let unkeyed_result = unkeyed.query("SELECT count(*) FROM sqlite_master", &[]);
        drop(unkeyed);
        if unkeyed_result != Err("sqlite_query_26".into()) {
            return Err("missing_key_did_not_fail_with_notadb".into());
        }
        let reopened = cipher.open(&path, key, true)?;
        if reopened.scalar_text("SELECT body FROM fixture")? != CANARY {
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
        host::random_key()
    }

    fn os_build() -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            let mut bytes = [0u8; 128];
            let mut size = bytes.len();
            // SAFETY: the output points to a writable buffer of the stated size;
            // null newp means read-only access to the kernel's build identifier.
            let status = unsafe {
                libc::sysctlbyname(
                    c"kern.osversion".as_ptr(),
                    bytes.as_mut_ptr().cast(),
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if status == 0 && size > 1 && size <= bytes.len() && bytes[size - 1] == 0 {
                return std::str::from_utf8(&bytes[..size - 1])
                    .ok()
                    .map(str::to_owned);
            }
        }
        None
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
