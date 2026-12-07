#[cfg(test)]
use super::BUILD;
use super::{StorageProbe, build_pin};
use serde_json::Value;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::OnceLock;
use zeroize::{Zeroize, Zeroizing};

const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_BLOB_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESULT_BYTES: usize = 16 * 1024 * 1024;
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
type Count = unsafe extern "C" fn(*mut c_void) -> c_int;
type ColumnType = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type Text = unsafe extern "C" fn(*mut c_void, c_int) -> *const u8;
type Blob = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_void;
type Bytes = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type Integer = unsafe extern "C" fn(*mut c_void, c_int) -> i64;
type Destructor = Option<unsafe extern "C" fn(*mut c_void)>;
type BindText = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int, Destructor) -> c_int;
type BindBlob = unsafe extern "C" fn(*mut c_void, c_int, *const c_void, c_int, Destructor) -> c_int;
type BindInteger = unsafe extern "C" fn(*mut c_void, c_int, i64) -> c_int;
type BindNull = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type Key = unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int;
type Limit = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;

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
        pub(super) fn sqlite3_rekey(db: *mut c_void, k: *const c_void, n: c_int) -> c_int;
        pub(super) fn sqlite3_get_autocommit(db: *mut c_void) -> c_int;
    }
}

pub(super) struct SqlCipher {
    open: Open,
    close: Close,
    prepare: Prepare,
    step: Step,
    finalize: Finalize,
    columns: Count,
    column_type: ColumnType,
    text: Text,
    blob: Blob,
    bytes: Bytes,
    integer: Integer,
    parameters: Count,
    bind_text: BindText,
    bind_blob: BindBlob,
    bind_integer: BindInteger,
    bind_null: BindNull,
    limit: Limit,
    autocommit: Count,
    pub(super) key: Option<Key>,
    rekey: Option<Key>,
}

impl SqlCipher {
    /// SQLCipher compiled from the vendored, pinned amalgamation by build.rs.
    pub(super) fn linked() -> Rc<Self> {
        use linked::*;
        Rc::new(Self {
            open: sqlite3_open_v2,
            close: sqlite3_close,
            prepare: sqlite3_prepare_v2,
            step: sqlite3_step,
            finalize: sqlite3_finalize,
            columns: sqlite3_column_count,
            column_type: sqlite3_column_type,
            text: sqlite3_column_text,
            blob: sqlite3_column_blob,
            bytes: sqlite3_column_bytes,
            integer: sqlite3_column_int64,
            parameters: sqlite3_bind_parameter_count,
            bind_text: sqlite3_bind_text,
            bind_blob: sqlite3_bind_blob,
            bind_integer: sqlite3_bind_int64,
            bind_null: sqlite3_bind_null,
            limit: sqlite3_limit,
            autocommit: sqlite3_get_autocommit,
            key: Some(sqlite3_key),
            rekey: Some(sqlite3_rekey),
        })
    }

    pub(super) fn connection(
        self: &Rc<Self>,
        path: &Path,
        readonly: bool,
    ) -> Result<Connection, String> {
        const SQLITE_OPEN_READWRITE: c_int = 2;
        // No URI or CREATE. Disk files are reserved first.
        let flags = if readonly {
            SQLITE_OPEN_READONLY
        } else {
            SQLITE_OPEN_READWRITE
        };
        self.connect(path.as_os_str().as_encoded_bytes().to_vec(), flags)
    }

    /// Read-only, through a `file:` URI carrying `query`: the only URI this crate opens, for
    /// `VerifiedCipher::open_snapshot`.
    fn snapshot_connection(
        self: &Rc<Self>,
        path: &Path,
        query: &str,
    ) -> Result<Connection, String> {
        const SQLITE_OPEN_URI: c_int = 0x40;
        let mut uri = b"file:".to_vec();
        for &byte in path.as_os_str().as_encoded_bytes() {
            if byte.is_ascii_alphanumeric() || b"/._-~".contains(&byte) {
                uri.push(byte);
            } else {
                uri.extend(format!("%{byte:02X}").bytes());
            }
        }
        uri.extend(format!("?{query}").bytes());
        self.connect(uri, SQLITE_OPEN_READONLY | SQLITE_OPEN_URI)
    }

    fn connect(self: &Rc<Self>, name: Vec<u8>, flags: c_int) -> Result<Connection, String> {
        // SQLite marks itself initialized before SQLCipher's SQLITE_EXTRA_INIT hook has
        // run, so a racing first open could key too early (`key_status_1`). The first
        // caller runs the whole init; the rest wait for it (BRA-201).
        static INIT: OnceLock<c_int> = OnceLock::new();
        // SAFETY: no arguments; sqlite3_initialize may be called from any thread.
        let init = *INIT.get_or_init(|| unsafe { linked::sqlite3_initialize() });
        if init != 0 {
            return Err(format!("sqlite_initialize_{}", init & 255));
        }
        let path = CString::new(name).map_err(|_| "invalid_path")?;
        let mut handle = std::ptr::null_mut();
        const SQLITE_OPEN_NOFOLLOW: c_int = 0x0100_0000;
        let flags = flags | SQLITE_OPEN_NOFOLLOW;
        // SAFETY: valid strings/out pointer; Rc confines use to the owning thread.
        let status = unsafe { (self.open)(path.as_ptr(), &mut handle, flags, std::ptr::null()) };
        if handle.is_null() {
            return Err(format!("sqlite_open_{}", status & 255));
        }
        let connection = Connection {
            api: Rc::clone(self),
            handle,
            legacy_key: false,
        };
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
            (self.limit)(handle, SQLITE_LIMIT_LENGTH, 8 * 1024 * 1024);
            (self.limit)(handle, SQLITE_LIMIT_SQL_LENGTH, MAX_TEXT_BYTES as c_int);
            (self.limit)(handle, SQLITE_LIMIT_COLUMN, 32);
            (self.limit)(handle, SQLITE_LIMIT_ATTACHED, 0);
            (self.limit)(handle, SQLITE_LIMIT_VARIABLE_NUMBER, 128);
        }
        Ok(connection)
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
    api: Rc<SqlCipher>,
    handle: *mut c_void,
    legacy_key: bool,
}

/// SQLCipher uses `x'<64 hex>'` as the AES key directly. Bare bytes are a
/// passphrase stretched by PBKDF2 (256k rounds) on every open.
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
    /// `raw` selects the raw-key form; otherwise the legacy passphrase form.
    pub(super) fn key(&self, key: &[u8], raw: bool) -> Result<(), String> {
        let blob = raw_key(key)?;
        let bytes = if raw { blob.as_slice() } else { key };
        let apply = self.api.key.ok_or("not_sqlcipher")?;
        // SAFETY: SQLCipher copies this live borrowed key during the call.
        let status = unsafe { apply(self.handle, bytes.as_ptr().cast(), bytes.len() as c_int) };
        if status != 0 {
            return Err(format!("key_status_{}", status & 255));
        }
        Ok(())
    }

    /// True when this store still opens only with the legacy passphrase form.
    pub(crate) fn legacy_key(&self) -> bool {
        self.legacy_key
    }

    /// Re-encrypts every page under the given form in one write transaction.
    /// SQLCipher ignores its own commit result, so only a reopen proves it.
    pub(crate) fn rekey(&self, key: &[u8], raw: bool) -> Result<(), String> {
        let blob = raw_key(key)?;
        let bytes = if raw { blob.as_slice() } else { key };
        let apply = self.api.rekey.ok_or("not_sqlcipher")?;
        // SAFETY: SQLCipher copies this live borrowed key during the call.
        let status = unsafe { apply(self.handle, bytes.as_ptr().cast(), bytes.len() as c_int) };
        if status != 0 {
            return Err("rekey_failed".into());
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
        let status =
            unsafe { (self.api.prepare)(self.handle, sql.as_ptr(), -1, &mut handle, &mut tail) };
        let statement = Statement {
            api: &self.api,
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
        if unsafe { (self.api.parameters)(handle) } as usize != params.len() {
            return Err("parameter_count".into());
        }
        for (offset, param) in params.iter().enumerate() {
            let index = offset as c_int + 1;
            // SAFETY: each index exists. SQLITE_STATIC (None) is safe because
            // Statement borrows params until after sqlite3_finalize in Drop.
            let status = unsafe {
                match param {
                    Param::Text(text) if text.len() <= MAX_TEXT_BYTES => (self.api.bind_text)(
                        handle,
                        index,
                        text.as_ptr().cast(),
                        text.len() as c_int,
                        None,
                    ),
                    Param::Blob(bytes) if bytes.len() <= MAX_BLOB_BYTES => (self.api.bind_blob)(
                        handle,
                        index,
                        bytes.as_ptr().cast(),
                        bytes.len() as c_int,
                        None,
                    ),
                    Param::Integer(value) => (self.api.bind_integer)(handle, index, *value),
                    Param::Null => (self.api.bind_null)(handle, index),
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
        unsafe { (self.api.autocommit)(self.handle) != 0 }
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
            match unsafe { (self.api.step)(statement.handle) } {
                101 => return Ok(std::mem::take(&mut *rows)),
                100 => {
                    if rows.len() >= 1000 {
                        return Err("row_limit".into());
                    }
                    // SAFETY: sqlite3_step returned SQLITE_ROW.
                    let count = unsafe { (self.api.columns)(statement.handle) };
                    if !(0..=32).contains(&count) {
                        return Err("column_limit".into());
                    }
                    let mut row = Zeroizing::new(Vec::new());
                    for column in 0..count {
                        // SAFETY: valid column index; each SQLite-owned value is
                        // copied before the next step/finalize invalidates it.
                        let cell = unsafe {
                            match (self.api.column_type)(statement.handle, column) {
                                1 => Cell::Integer((self.api.integer)(statement.handle, column)),
                                5 => Cell::Null,
                                kind @ (3 | 4) => {
                                    let pointer = if kind == 3 {
                                        (self.api.text)(statement.handle, column)
                                    } else {
                                        (self.api.blob)(statement.handle, column).cast()
                                    };
                                    let len = (self.api.bytes)(statement.handle, column);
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
        // SAFETY: all statements finalized before this connection's Rc drops.
        unsafe { (self.api.close)(self.handle) };
    }
}

struct Statement<'a> {
    api: &'a SqlCipher,
    handle: *mut c_void,
    _params: &'a [Param<'a>],
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        // SAFETY: live statement or NULL (permitted); bound params remain live.
        unsafe { (self.api.finalize)(self.handle) };
    }
}

const SQLITE_OPEN_READONLY: c_int = 1;

/// Canonical parent directory, original file name.
fn canonical_store_path(path: &Path) -> std::path::PathBuf {
    match (path.is_absolute(), path.parent(), path.file_name()) {
        (true, Some(dir), Some(name)) => {
            fs::canonicalize(dir).map_or_else(|_| path.to_path_buf(), |dir| dir.join(name))
        }
        _ => path.to_path_buf(),
    }
}

pub(crate) struct VerifiedCipher {
    pub(super) api: Rc<SqlCipher>,
}

impl VerifiedCipher {
    /// Fail-closed self-check of the linked build against the source pin, cached once per process.
    pub(crate) fn linked() -> Result<Self, String> {
        static VERIFIED: OnceLock<Result<(), String>> = OnceLock::new();
        VERIFIED
            .get_or_init(|| {
                let api = SqlCipher::linked();
                Self::verdict(&StorageProbe::inspect_loaded(&api, build_pin()?)?)
            })
            .clone()?;
        Ok(Self {
            api: SqlCipher::linked(),
        })
    }

    #[cfg(test)]
    fn linked_pinned(pin: &Value) -> Result<Self, String> {
        let api = SqlCipher::linked();
        Self::verdict(&StorageProbe::inspect_loaded(&api, pin)?)?;
        Ok(Self { api })
    }

    /// An ineligible build reports its self-check step code when one failed, so a
    /// key or provider-read failure is not collapsed into the generic code.
    fn verdict(manifest: &Value) -> Result<(), String> {
        if manifest["storage_test_eligible"] == true {
            return Ok(());
        }
        Err(manifest["self_check_error"]
            .as_str()
            .unwrap_or("sqlcipher_build_not_verified")
            .to_owned())
    }

    /// Raw-key form first. Only an HMAC/decrypt failure (SQLITE_NOTADB) may mean
    /// a legacy passphrase-form store; busy, I/O and other errors never fall through.
    pub(crate) fn open(
        &self,
        path: &Path,
        key: &[u8],
        readonly: bool,
    ) -> Result<Connection, String> {
        match self.open_as(path, key, readonly, true) {
            Err(reason) if reason == "sqlite_query_26" => self.open_as(path, key, readonly, false),
            opened => opened,
        }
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
        let open = |raw| self.keyed(&canonical, key, true, raw, Some(query));
        let opened = match open(true) {
            Err(reason) if reason == "sqlite_query_26" => open(false),
            opened => opened,
        };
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
        let open = |raw| self.keyed(path, key, true, raw, Some("immutable=1"));
        match open(true) {
            Err(reason) if reason == "sqlite_query_26" => open(false),
            opened => opened,
        }
    }

    pub(crate) fn open_as(
        &self,
        path: &Path,
        key: &[u8],
        readonly: bool,
        raw: bool,
    ) -> Result<Connection, String> {
        self.keyed(path, key, readonly, raw, None)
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
        let connection = self.api.connection(path, readonly)?;
        connection.key(key, true)?;
        connection.execute("PRAGMA cipher_compatibility = 4", &[])?;
        connection.scalar("SELECT count(*) FROM sqlite_schema", &[])?;
        for sql in [
            "PRAGMA temp_store=MEMORY",
            "PRAGMA secure_delete=ON",
            "PRAGMA foreign_keys=ON",
            "PRAGMA mmap_size=0",
            "PRAGMA busy_timeout=5000",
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
        raw: bool,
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
        let mut connection = match snapshot {
            Some(query) => self.api.snapshot_connection(path, query)?,
            None => self.api.connection(path, readonly)?,
        };
        connection.key(key, raw)?;
        // Authenticate an existing store before any journal-setting writes.
        connection.scalar("SELECT count(*) FROM sqlite_schema", &[])?;
        connection.configure(readonly, snapshot == Some("immutable=1"))?;
        connection.legacy_key = !raw;
        Ok(connection)
    }

    #[cfg(test)]
    pub(crate) fn test_fixture() -> Result<Self, String> {
        Self::linked()
    }
}

#[cfg(test)]
mod tests;
