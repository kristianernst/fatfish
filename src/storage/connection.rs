#[cfg(test)]
use super::BUILD;
use super::{CipherInfo, StorageProbe, build_pin};
#[cfg(test)]
use serde_json::Value;
use std::ffi::{CStr, CString, c_int, c_void};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use zeroize::{Zeroize, Zeroizing};

const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_BLOB_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESULT_BYTES: usize = 16 * 1024 * 1024;
const SQLITE_OPEN_READONLY: c_int = 1;
const SQLITE_OPEN_READWRITE: c_int = 2;
const SQLITE_OPEN_URI: c_int = 0x40;
const SQLITE_OPEN_NOFOLLOW: c_int = 0x0100_0000;

#[cfg(not(target_os = "macos"))]
use openssl_sys as _;

/// Symbols from the statically linked SQLCipher (build.rs). Signatures match sqlite3.h.
mod linked {
    use std::ffi::{c_char, c_int, c_void};
    type Destructor = Option<unsafe extern "C" fn(*mut c_void)>;
    unsafe extern "C" {
        pub(super) fn sqlite3_initialize() -> c_int;
        pub(super) fn sqlite3_open_v2(
            f: *const c_char,
            db: *mut *mut c_void,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        pub(super) fn sqlite3_close(db: *mut c_void) -> c_int;
        pub(super) fn sqlite3_prepare_v2(
            db: *mut c_void,
            sql: *const c_char,
            n: c_int,
            stmt: *mut *mut c_void,
            tail: *mut *const c_char,
        ) -> c_int;
        pub(super) fn sqlite3_step(stmt: *mut c_void) -> c_int;
        pub(super) fn sqlite3_finalize(stmt: *mut c_void) -> c_int;
        pub(super) fn sqlite3_column_count(stmt: *mut c_void) -> c_int;
        pub(super) fn sqlite3_column_type(stmt: *mut c_void, i: c_int) -> c_int;
        pub(super) fn sqlite3_column_text(stmt: *mut c_void, i: c_int) -> *const u8;
        pub(super) fn sqlite3_column_blob(stmt: *mut c_void, i: c_int) -> *const c_void;
        pub(super) fn sqlite3_column_bytes(stmt: *mut c_void, i: c_int) -> c_int;
        pub(super) fn sqlite3_column_int64(stmt: *mut c_void, i: c_int) -> i64;
        pub(super) fn sqlite3_bind_parameter_count(stmt: *mut c_void) -> c_int;
        pub(super) fn sqlite3_bind_text(
            stmt: *mut c_void,
            i: c_int,
            v: *const c_char,
            n: c_int,
            d: Destructor,
        ) -> c_int;
        pub(super) fn sqlite3_bind_blob(
            stmt: *mut c_void,
            i: c_int,
            v: *const c_void,
            n: c_int,
            d: Destructor,
        ) -> c_int;
        pub(super) fn sqlite3_bind_int64(stmt: *mut c_void, i: c_int, v: i64) -> c_int;
        pub(super) fn sqlite3_bind_null(stmt: *mut c_void, i: c_int) -> c_int;
        pub(super) fn sqlite3_limit(db: *mut c_void, id: c_int, v: c_int) -> c_int;
        pub(super) fn sqlite3_key(db: *mut c_void, k: *const c_void, n: c_int) -> c_int;
        pub(super) fn sqlite3_get_autocommit(db: *mut c_void) -> c_int;
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Param<'a> {
    Text(&'a str),
    Blob(&'a [u8]),
    Integer(i64),
    Null,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Cell {
    Text(String),
    Blob(Vec<u8>),
    Integer(i64),
    Null,
}

impl std::fmt::Debug for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Text(_) => "Text(<redacted>)",
            Self::Blob(_) => "Blob(<redacted>)",
            Self::Integer(_) => "Integer(<redacted>)",
            Self::Null => "Null",
        })
    }
}

impl Zeroize for Cell {
    fn zeroize(&mut self) {
        match self {
            Self::Text(text) => text.zeroize(),
            Self::Blob(bytes) => bytes.zeroize(),
            Self::Integer(value) => value.zeroize(),
            Self::Null => (),
        }
    }
}

pub(crate) struct Connection {
    handle: *mut c_void,
}

/// SQLCipher uses `x'<64 hex>'` as the raw AES key directly (no PBKDF2 stretching).
fn raw_key(key: &[u8]) -> Result<Zeroizing<[u8; 67]>, String> {
    if key.len() != 32 {
        return Err("key_must_be_32_bytes".into());
    }
    let mut blob = Zeroizing::new([b'\''; 67]);
    blob[0] = b'x';
    for (i, byte) in key.iter().enumerate() {
        blob[2 + 2 * i] = b"0123456789abcdef"[usize::from(byte >> 4)];
        blob[3 + 2 * i] = b"0123456789abcdef"[usize::from(byte & 15)];
    }
    Ok(blob)
}

impl Connection {
    pub(super) fn open_raw(path: &Path, readonly: bool) -> Result<Self, String> {
        // No URI or CREATE. Disk files are reserved first.
        let flags = if readonly {
            SQLITE_OPEN_READONLY
        } else {
            SQLITE_OPEN_READWRITE
        };
        Self::connect(path.as_os_str().as_encoded_bytes().to_vec(), flags)
    }

    /// Read-only, through a `file:` URI carrying `query`: the only URI this crate opens, for
    /// `VerifiedCipher::open_snapshot` and `open_main_file`.
    fn open_snapshot_uri(path: &Path, query: &str) -> Result<Self, String> {
        let mut uri = b"file:".to_vec();
        for &byte in path.as_os_str().as_encoded_bytes() {
            if byte.is_ascii_alphanumeric() || b"/._-~".contains(&byte) {
                uri.push(byte);
            } else {
                uri.extend(format!("%{byte:02X}").bytes());
            }
        }
        uri.extend(format!("?{query}").bytes());
        Self::connect(uri, SQLITE_OPEN_READONLY | SQLITE_OPEN_URI)
    }

    fn connect(name: Vec<u8>, flags: c_int) -> Result<Self, String> {
        // SQLite marks itself initialized before SQLCipher's SQLITE_EXTRA_INIT hook has
        // run, so a racing first open could key too early (`key_status_1`). The first
        // caller runs the whole init; the rest wait for it.
        static INIT: OnceLock<c_int> = OnceLock::new();
        // SAFETY: no arguments; sqlite3_initialize may be called from any thread.
        let init = *INIT.get_or_init(|| unsafe { linked::sqlite3_initialize() });
        if init != 0 {
            return Err(format!("sqlite_initialize_{}", init & 255));
        }
        let path = CString::new(name).map_err(|_| "invalid_path")?;
        let mut handle = std::ptr::null_mut();
        let flags = flags | SQLITE_OPEN_NOFOLLOW;
        // SAFETY: valid strings/out pointer; raw pointer handle confines Connection to one thread.
        let status =
            unsafe { linked::sqlite3_open_v2(path.as_ptr(), &mut handle, flags, std::ptr::null()) };
        if handle.is_null() {
            return Err(format!("sqlite_open_{}", status & 255));
        }
        let connection = Self { handle };
        if status != 0 {
            return Err(format!("sqlite_open_{}", status & 255));
        }
        const SQLITE_LIMIT_LENGTH: c_int = 0;
        const SQLITE_LIMIT_SQL_LENGTH: c_int = 1;
        const SQLITE_LIMIT_COLUMN: c_int = 2;
        const SQLITE_LIMIT_ATTACHED: c_int = 7;
        const SQLITE_LIMIT_VARIABLE_NUMBER: c_int = 9;
        // SAFETY: a live connection; sqlite3_limit accepts these documented ids.
        unsafe {
            linked::sqlite3_limit(handle, SQLITE_LIMIT_LENGTH, 8 * 1024 * 1024);
            linked::sqlite3_limit(handle, SQLITE_LIMIT_SQL_LENGTH, MAX_TEXT_BYTES as c_int);
            linked::sqlite3_limit(handle, SQLITE_LIMIT_COLUMN, 32);
            linked::sqlite3_limit(handle, SQLITE_LIMIT_ATTACHED, 0);
            linked::sqlite3_limit(handle, SQLITE_LIMIT_VARIABLE_NUMBER, 128);
        }
        Ok(connection)
    }

    pub(super) fn key(&self, key: &[u8]) -> Result<(), String> {
        let blob = raw_key(key)?;
        // SAFETY: SQLCipher copies this live borrowed key during the call.
        let status =
            unsafe { linked::sqlite3_key(self.handle, blob.as_ptr().cast(), blob.len() as c_int) };
        if status != 0 {
            return Err(format!("key_status_{}", status & 255));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn key_passphrase_for_test(&self, key: &[u8]) -> Result<(), String> {
        // SAFETY: test-only comparison against PBKDF2 passphrase keying; SQLCipher copies key.
        let status =
            unsafe { linked::sqlite3_key(self.handle, key.as_ptr().cast(), key.len() as c_int) };
        if status != 0 {
            return Err(format!("key_status_{}", status & 255));
        }
        Ok(())
    }

    fn prepare<'a>(&'a self, sql: &str, params: &'a [Param<'a>]) -> Result<Statement<'a>, String> {
        if sql.len() > MAX_TEXT_BYTES {
            return Err("sql_limit".into());
        }
        let sql = CString::new(sql).map_err(|_| "invalid_sql")?;
        let mut handle = std::ptr::null_mut();
        let mut tail = std::ptr::null();
        // SAFETY: live connection, valid SQL string and initialized out pointers.
        let status = unsafe {
            linked::sqlite3_prepare_v2(self.handle, sql.as_ptr(), -1, &mut handle, &mut tail)
        };
        let statement = Statement {
            handle,
            _params: params,
        };
        if status != 0 || handle.is_null() {
            return Err(format!("sqlite_query_{}", status & 255));
        }
        if !tail.is_null() {
            // SAFETY: tail is within the still-live NUL-terminated SQL string.
            let remaining = unsafe { CStr::from_ptr(tail) }.to_bytes();
            if !remaining.iter().all(u8::is_ascii_whitespace) {
                return Err("multiple_sql_statements".into());
            }
        }
        // SAFETY: the prepared statement is live.
        if unsafe { linked::sqlite3_bind_parameter_count(handle) } as usize != params.len() {
            return Err("parameter_count".into());
        }
        for (offset, param) in params.iter().enumerate() {
            let index = offset as c_int + 1;
            // SAFETY: each index exists. SQLITE_STATIC (None) is safe because
            // Statement borrows params until after sqlite3_finalize in Drop.
            let status = unsafe {
                match param {
                    Param::Text(text) if text.len() <= MAX_TEXT_BYTES => linked::sqlite3_bind_text(
                        handle,
                        index,
                        text.as_ptr().cast(),
                        text.len() as c_int,
                        None,
                    ),
                    Param::Blob(bytes) if bytes.len() <= MAX_BLOB_BYTES => {
                        linked::sqlite3_bind_blob(
                            handle,
                            index,
                            bytes.as_ptr().cast(),
                            bytes.len() as c_int,
                            None,
                        )
                    }
                    Param::Integer(value) => linked::sqlite3_bind_int64(handle, index, *value),
                    Param::Null => linked::sqlite3_bind_null(handle, index),
                    _ => return Err("parameter_limit".into()),
                }
            };
            if status != 0 {
                return Err(format!("sqlite_bind_{}", status & 255));
            }
        }
        Ok(statement)
    }

    /// No transaction is open: none began, it ended, or SQLite rolled it back by itself.
    pub(crate) fn is_autocommit(&self) -> bool {
        // SAFETY: live connection handle; sqlite3_get_autocommit only reads its state.
        unsafe { linked::sqlite3_get_autocommit(self.handle) != 0 }
    }

    pub(crate) fn execute(&self, sql: &str, params: &[Param<'_>]) -> Result<(), String> {
        self.query(sql, params).map(|mut rows| rows.zeroize())
    }

    pub(crate) fn query(&self, sql: &str, params: &[Param<'_>]) -> Result<Vec<Vec<Cell>>, String> {
        let statement = self.prepare(sql, params)?;
        let mut rows = Zeroizing::new(Vec::new());
        let mut total_bytes = 0;
        loop {
            // SAFETY: initialized statement stays live until Drop.
            match unsafe { linked::sqlite3_step(statement.handle) } {
                101 => return Ok(std::mem::take(&mut *rows)),
                100 => {
                    if rows.len() >= 1000 {
                        return Err("row_limit".into());
                    }
                    // SAFETY: sqlite3_step returned SQLITE_ROW.
                    let count = unsafe { linked::sqlite3_column_count(statement.handle) };
                    if !(0..=32).contains(&count) {
                        return Err("column_limit".into());
                    }
                    let mut row = Zeroizing::new(Vec::new());
                    for column in 0..count {
                        // SAFETY: valid column index; each SQLite-owned value is
                        // copied before the next step/finalize invalidates it.
                        let cell = unsafe {
                            match linked::sqlite3_column_type(statement.handle, column) {
                                1 => Cell::Integer(linked::sqlite3_column_int64(
                                    statement.handle,
                                    column,
                                )),
                                5 => Cell::Null,
                                kind @ (3 | 4) => {
                                    let pointer = if kind == 3 {
                                        linked::sqlite3_column_text(statement.handle, column)
                                    } else {
                                        linked::sqlite3_column_blob(statement.handle, column).cast()
                                    };
                                    let len =
                                        linked::sqlite3_column_bytes(statement.handle, column);
                                    let limit = if kind == 3 {
                                        MAX_TEXT_BYTES
                                    } else {
                                        MAX_BLOB_BYTES
                                    };
                                    if len < 0 || len as usize > limit {
                                        return Err("value_limit".into());
                                    }
                                    total_bytes += len as usize;
                                    if total_bytes > MAX_RESULT_BYTES {
                                        return Err("result_limit".into());
                                    }
                                    let bytes = if len == 0 {
                                        &[]
                                    } else if pointer.is_null() {
                                        return Err("sqlite_value_unavailable".into());
                                    } else {
                                        std::slice::from_raw_parts(pointer, len as usize)
                                    };
                                    if kind == 3 {
                                        Cell::Text(
                                            std::str::from_utf8(bytes)
                                                .map_err(|_| "invalid_stored_utf8")?
                                                .to_owned(),
                                        )
                                    } else {
                                        Cell::Blob(bytes.to_vec())
                                    }
                                }
                                _ => return Err("unsupported_sqlite_type".into()),
                            }
                        };
                        row.push(cell);
                    }
                    rows.push(std::mem::take(&mut *row));
                }
                code => return Err(format!("sqlite_query_{}", code & 255)),
            }
        }
    }

    pub(crate) fn scalar(&self, sql: &str, params: &[Param<'_>]) -> Result<Cell, String> {
        let mut rows = Zeroizing::new(self.query(sql, params)?);
        if rows.is_empty() {
            return Ok(Cell::Null);
        }
        if rows.len() != 1 || rows[0].len() != 1 {
            return Err("scalar_shape".into());
        }
        Ok(rows.remove(0).remove(0))
    }

    pub(super) fn scalar_text(&self, sql: &str) -> Result<String, String> {
        match self.scalar(sql, &[])? {
            Cell::Text(text) => Ok(text),
            Cell::Integer(value) => Ok(value.to_string()),
            Cell::Null => Ok(String::new()),
            Cell::Blob(mut bytes) => {
                bytes.zeroize();
                Err("unexpected_blob".into())
            }
        }
    }

    /// An `immutable` file is read like a temp file, outside any journal mode.
    fn configure(&self, readonly: bool, immutable: bool) -> Result<(), String> {
        for sql in [
            "PRAGMA temp_store=MEMORY",
            "PRAGMA secure_delete=ON",
            "PRAGMA foreign_keys=ON",
            // 32 MiB: hot index pages stay decrypted across reads, not re-HMACed per query.
            "PRAGMA cache_size=-32768",
            "PRAGMA mmap_size=0",
            "PRAGMA synchronous=FULL",
            "PRAGMA busy_timeout=0",
        ] {
            self.execute(sql, &[])?;
        }
        if readonly {
            self.execute("PRAGMA query_only=ON", &[])?;
        } else {
            self.execute("PRAGMA max_page_count=2097152", &[])?;
            // auto_vacuum can only change on an empty file; later SETs still dirty pages.
            if self.scalar("SELECT count(*) FROM sqlite_schema", &[])? == Cell::Integer(0) {
                self.execute("PRAGMA auto_vacuum=INCREMENTAL", &[])?;
            }
            self.execute("PRAGMA journal_mode=WAL", &[])?;
            self.execute("PRAGMA wal_autocheckpoint=0", &[])?;
        }
        if self.scalar_text("PRAGMA temp_store")? != "2"
            || self.scalar_text("PRAGMA secure_delete")? != "1"
            || self.scalar_text("PRAGMA foreign_keys")? != "1"
            || self.scalar_text("PRAGMA synchronous")? != "2"
            || (!immutable && self.scalar_text("PRAGMA journal_mode")? != "wal")
            || (!readonly && self.scalar_text("PRAGMA auto_vacuum")? != "2")
        {
            return Err("unsafe_runtime_settings".into());
        }
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: all statements finalized before this connection drops.
        unsafe { linked::sqlite3_close(self.handle) };
    }
}

struct Statement<'a> {
    handle: *mut c_void,
    _params: &'a [Param<'a>],
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        // SAFETY: live statement or NULL (permitted); bound params remain live.
        unsafe { linked::sqlite3_finalize(self.handle) };
    }
}

/// Canonical parent directory, original file name.
fn canonical_store_path(path: &Path) -> std::path::PathBuf {
    match (path.is_absolute(), path.parent(), path.file_name()) {
        (true, Some(dir), Some(name)) => {
            fs::canonicalize(dir).map_or_else(|_| path.to_path_buf(), |dir| dir.join(name))
        }
        _ => path.to_path_buf(),
    }
}

pub(crate) struct VerifiedCipher;

impl VerifiedCipher {
    /// Fail-closed self-check of the linked build against the source pin, cached once per process.
    pub(crate) fn linked() -> Result<Self, String> {
        static VERIFIED: OnceLock<Result<(), String>> = OnceLock::new();
        VERIFIED
            .get_or_init(|| Self::verdict(&StorageProbe::inspect_pinned(build_pin()?)?))
            .clone()?;
        Ok(Self)
    }

    #[cfg(test)]
    fn linked_pinned(pin: &Value) -> Result<Self, String> {
        Self::verdict(&StorageProbe::inspect_pinned(pin)?)?;
        Ok(Self)
    }

    /// An ineligible build reports its self-check step code when one failed, so a
    /// key or provider-read failure is not collapsed into the generic code.
    fn verdict(info: &CipherInfo) -> Result<(), String> {
        if info.eligible {
            return Ok(());
        }
        Err(info
            .self_check_error
            .clone()
            .unwrap_or_else(|| "sqlcipher_build_not_verified".into()))
    }

    pub(crate) fn open(
        &self,
        path: &Path,
        key: &[u8],
        readonly: bool,
    ) -> Result<Connection, String> {
        self.keyed(path, key, readonly, None)
    }

    /// Reads a store without writing anything beside it (`forget --dry-run` and readers). With no
    /// WAL frames the file is complete and opens `immutable=1`; with frames, `readonly_shm=1` reads
    /// the WAL into heap memory. Either way SQLite creates and changes no `-wal` or `-shm`, and
    /// the caller holds a shared or exclusive lock on `writer.lock`, so neither file changes meanwhile.
    pub(crate) fn open_snapshot(&self, path: &Path, key: &[u8]) -> Result<Connection, String> {
        let canonical = canonical_store_path(path);
        if !canonical.is_absolute() {
            return Err("reserved_database_required".into());
        }
        let mut wal = canonical.as_os_str().to_owned();
        wal.push("-wal");
        // Fail closed on symlinked/non-regular WAL or non-NotFound stat errors: falling back
        // to `immutable=1` would ignore WAL frames and could serve stale pre-forget data.
        let query = match fs::symlink_metadata(&wal) {
            Ok(meta) if !meta.is_file() => return Err("journal_snapshot_unavailable".into()),
            Ok(meta) if meta.len() > 0 => "readonly_shm=1",
            Ok(_) => "immutable=1",
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "immutable=1",
            Err(_) => return Err("journal_snapshot_unavailable".into()),
        };
        let opened = self.keyed(&canonical, key, true, Some(query));
        // A WAL with frames but no -shm: readonly_shm refuses (SQLITE_CANTOPEN) rather than
        // build the index, and so writes nothing. Only a writer's open can recover it.
        opened.map_err(|reason| match (query, reason.as_str()) {
            ("readonly_shm=1", "sqlite_query_14") => "journal_snapshot_unavailable".into(),
            _ => reason,
        })
    }

    /// The main file alone, `immutable=1`: WAL frames are not read and nothing beside it is
    /// written. For a format check when frames have no `-shm` (`open_snapshot` refuses).
    pub(crate) fn open_main_file(&self, path: &Path, key: &[u8]) -> Result<Connection, String> {
        self.keyed(path, key, true, Some("immutable=1"))
    }

    /// Opens an ephemeral `/onboard` hot SQLCipher store keyed with a per-session
    /// 32-byte raw DEK (`PRAGMA cipher_compatibility = 4`, `temp_store = MEMORY`,
    /// `journal_mode = WAL`, `synchronous = NORMAL`).
    pub(crate) fn open_hot(
        &self,
        path: &Path,
        key: &[u8],
        readonly: bool,
    ) -> Result<Connection, String> {
        if key.len() != 32 {
            return Err("key_must_be_32_bytes".into());
        }
        let path = &canonical_store_path(path);
        if !path.is_absolute()
            || !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        {
            return Err("reserved_database_required".into());
        }
        let connection = Connection::open_raw(path, readonly)?;
        connection.key(key)?;
        connection.execute("PRAGMA cipher_compatibility = 4", &[])?;
        connection.execute("PRAGMA busy_timeout=5000", &[])?;
        connection.scalar("SELECT count(*) FROM sqlite_schema", &[])?;
        for sql in [
            "PRAGMA temp_store=MEMORY",
            "PRAGMA secure_delete=ON",
            "PRAGMA foreign_keys=ON",
            "PRAGMA mmap_size=0",
            "PRAGMA synchronous=NORMAL",
        ] {
            connection.execute(sql, &[])?;
        }
        if readonly {
            connection.execute("PRAGMA query_only=ON", &[])?;
        } else {
            connection.execute("PRAGMA journal_mode=WAL", &[])?;
        }
        if connection.scalar_text("PRAGMA temp_store")? != "2"
            || connection.scalar_text("PRAGMA secure_delete")? != "1"
            || connection.scalar_text("PRAGMA foreign_keys")? != "1"
            || connection.scalar_text("PRAGMA synchronous")? != "1"
            || (!readonly && connection.scalar_text("PRAGMA journal_mode")? != "wal")
        {
            return Err("unsafe_runtime_settings".into());
        }
        Ok(connection)
    }

    fn keyed(
        &self,
        path: &Path,
        key: &[u8],
        readonly: bool,
        snapshot: Option<&str>,
    ) -> Result<Connection, String> {
        if key.len() != 32 {
            return Err("key_must_be_32_bytes".into());
        }
        // SQLITE_OPEN_NOFOLLOW refuses a symlink in any path component (macOS
        // /var -> /private/var holds every TMPDIR), so every open, snapshots included, goes
        // through the canonical directory. The file name stays, so the store itself still
        // can't be a link.
        let path = &canonical_store_path(path);
        if !path.is_absolute()
            || !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        {
            return Err("reserved_database_required".into());
        }
        let connection = match snapshot {
            Some(query) => Connection::open_snapshot_uri(path, query)?,
            None => Connection::open_raw(path, readonly)?,
        };
        connection.key(key)?;
        // Authenticate an existing store before any journal-setting writes.
        connection.scalar("SELECT count(*) FROM sqlite_schema", &[])?;
        connection.configure(readonly, snapshot == Some("immutable=1"))?;
        Ok(connection)
    }

    #[cfg(test)]
    pub(crate) fn test_fixture() -> Result<Self, String> {
        Self::linked()
    }

    #[cfg(test)]
    pub(crate) fn open_passphrase_for_test(
        &self,
        path: &Path,
        key: &[u8],
    ) -> Result<Connection, String> {
        let path = canonical_store_path(path);
        let connection = Connection::open_raw(&path, true)?;
        connection.key_passphrase_for_test(key)?;
        connection.scalar("SELECT count(*) FROM sqlite_schema", &[])?;
        Ok(connection)
    }
}

#[cfg(test)]
mod tests;
