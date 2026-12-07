//! SQLCipher build verification and encrypted connection lifecycle.
mod connection;
pub(crate) mod host;

pub(crate) use connection::{Cell, Connection, Param, VerifiedCipher};
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;
use zeroize::Zeroizing;

const BUILD: &str = include_str!("../native/sqlcipher-build.json");

pub(super) fn build_pin() -> Result<&'static Value, String> {
    static PIN: OnceLock<Result<Value, &'static str>> = OnceLock::new();
    PIN.get_or_init(|| serde_json::from_str(BUILD).map_err(|_| "invalid_build_manifest"))
        .as_ref()
        .map_err(|e| (*e).to_owned())
}

/// Content-free result of the statically linked SQLCipher self-check.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CipherInfo {
    pub cipher_version: String,
    pub crypto_provider: String,
    pub crypto_provider_version: String,
    pub sqlite_version: String,
    pub sqlite_source_id: String,
    pub compile_options: Vec<String>,
    pub build_pinned: bool,
    pub eligible: bool,
    pub self_check_error: Option<String>,
}

pub struct StorageProbe;

impl StorageProbe {
    /// Fail-closed self-check of the statically linked SQLCipher.
    pub fn inspect_linked() -> Result<CipherInfo, String> {
        Self::inspect_pinned(build_pin()?)
    }

    pub(super) fn inspect_pinned(pin: &Value) -> Result<CipherInfo, String> {
        let db = Connection::open_raw(Path::new(":memory:"), false)?;
        let cipher_version = db.scalar_text("PRAGMA cipher_version")?;
        let sqlite_version = db.scalar_text("SELECT sqlite_version()")?;
        let sqlite_source_id = db.scalar_text("SELECT sqlite_source_id()")?;
        let compile_options: Vec<String> = db
            .query("PRAGMA compile_options", &[])?
            .into_iter()
            .flatten()
            .filter_map(|cell| match cell {
                Cell::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        let version: Vec<u32> = sqlite_version
            .split('.')
            .filter_map(|p| p.parse().ok())
            .collect();
        let number = match version.as_slice() {
            [a, b, c] => a * 1_000_000 + b * 1000 + c,
            _ => 0,
        };
        let missing = pin["required_compile_options"]
            .as_array()
            .ok_or("invalid_build_manifest")?
            .iter()
            .filter_map(Value::as_str)
            .any(|o| !compile_options.iter().any(|v| v == o));
        // cipher_provider names the crypto provider compiled into the linked
        // SQLCipher, but only once keying has created a codec context. Read it
        // last: a failed key call must leave an unknown provider (so the pin
        // fails closed), not a failed inspection. The database is in memory and
        // discarded; nothing reaches disk.
        let (crypto_provider, crypto_provider_version, self_check_error) = Self::provider_reads(
            db.key(Self::random_key()?.as_slice()),
            || db.scalar_text("PRAGMA cipher_provider"),
            || db.scalar_text("PRAGMA cipher_provider_version"),
        );
        let source_pinned = pin["sqlite_source_id"].as_str() == Some(sqlite_source_id.as_str())
            && cipher_version.split_whitespace().next() == pin["candidate_version"].as_str();
        // Linked bytes come from the hash-gated amalgamation (build.rs), so the pin
        // is the source identity plus the crypto provider compiled in.
        let host = if cfg!(target_os = "macos") {
            "macos"
        } else {
            "other"
        };
        // An empty provider from a read that succeeded is a pin miss (generic code), not a step.
        let build_pinned = source_pinned
            && pin["linked"]["crypto"][host].as_str() == Some(crypto_provider.as_str());
        let eligible = !cipher_version.is_empty()
            && build_pinned
            && !missing
            && number >= pin["sqlite_minimum_number"].as_u64().unwrap_or(u64::MAX) as u32;
        Ok(CipherInfo {
            cipher_version,
            crypto_provider,
            crypto_provider_version,
            sqlite_version,
            sqlite_source_id,
            compile_options,
            build_pinned,
            eligible,
            self_check_error,
        })
    }

    /// The self-check key call and provider reads, in order. A failure leaves the
    /// provider unknown (so the pin fails closed) and names the failed step: the key
    /// call's own error code after `selfcheck_`, or a read's after `selfcheck_provider_`
    /// or `selfcheck_provider_version_`. Only codes from a SQLite return carry its
    /// status (`selfcheck_key_status_21`, `selfcheck_provider_sqlite_query_1`); shape
    /// and limit failures such as `_scalar_shape`, `_unexpected_blob` or `_sql_limit`
    /// carry none. Never key material.
    fn provider_reads(
        keyed: Result<(), String>,
        provider: impl FnOnce() -> Result<String, String>,
        version: impl FnOnce() -> Result<String, String>,
    ) -> (String, String, Option<String>) {
        let reads = keyed.map_err(|e| format!("selfcheck_{e}")).and_then(|()| {
            let provider = provider().map_err(|e| format!("selfcheck_provider_{e}"))?;
            let version = version().map_err(|e| format!("selfcheck_provider_version_{e}"))?;
            Ok((provider, version))
        });
        match reads {
            Ok((provider, version)) => (provider, version, None),
            Err(code) => (String::new(), String::new(), Some(code)),
        }
    }

    fn random_key() -> Result<Zeroizing<[u8; 32]>, String> {
        host::random_key()
    }
}
