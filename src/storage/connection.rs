use super::{BUILD, StorageProbe};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use zeroize::{Zeroize, Zeroizing};

const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_BLOB_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESULT_BYTES: usize = 16 * 1024 * 1024;
const MAX_LIBRARY_BYTES: u64 = 64 * 1024 * 1024;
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
type Key = unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int;
type Limit = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;

#[cfg(not(target_os = "macos"))]
use openssl_sys as _;

/// Symbols from the statically linked SQLCipher (build.rs). Signatures match sqlite3.h.
mod linked {
    use std::ffi::{c_char, c_int, c_void};
    type Destructor = Option<unsafe extern "C" fn(*mut c_void)>;
    unsafe extern "C" {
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
        pub(super) fn sqlite3_limit(db: *mut c_void, id: c_int, v: c_int) -> c_int;
        pub(super) fn sqlite3_key(db: *mut c_void, k: *const c_void, n: c_int) -> c_int;
    }
}

struct SnapshotDirectory(PathBuf);

impl SnapshotDirectory {
    fn create() -> Result<Self, String> {
        let template = std::env::temp_dir().join("fatfish-sqlcipher-XXXXXX");
        let mut path = CString::new(template.as_os_str().as_encoded_bytes())
            .map_err(|_| "invalid_library_snapshot_directory")?
            .into_bytes_with_nul();
        // SAFETY: writable NUL-terminated template; mkdtemp creates a unique 0700 directory.
        if unsafe { libc::mkdtemp(path.as_mut_ptr().cast()) }.is_null() {
            return Err("library_snapshot_unavailable".into());
        }
        path.pop();
        Ok(Self(std::ffi::OsString::from_vec(path).into()))
    }

    fn path(&self) -> PathBuf {
        // A unique leaf name also avoids a loader search-path alias for a common dylib name.
        self.0
            .join(self.0.file_name().expect("snapshot directory has a name"))
    }
}

impl Drop for SnapshotDirectory {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_file(self.path());
        let _ = fs::remove_dir(&self.0);
    }
}

struct LibraryArtifact {
    _file: fs::File,
    directory: SnapshotDirectory,
    digest: String,
}

impl LibraryArtifact {
    fn snapshot(path: &Path) -> Result<Option<Self>, String> {
        if !path.is_absolute() {
            return Err("absolute_library_path_required".into());
        }
        let source = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        {
            Ok(source) => source,
            // System dyld-cache libraries can be inspected without a file, but never pinned.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("library_unavailable".into()),
        };
        if !source.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err("regular_library_file_required".into());
        }
        let directory = SnapshotDirectory::create()?;
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.path())
            .map_err(|_| "library_snapshot_unavailable")?;
        let copied = std::io::copy(&mut source.take(MAX_LIBRARY_BYTES + 1), &mut writer)
            .map_err(|_| "library_snapshot_failed")?;
        if copied > MAX_LIBRARY_BYTES {
            return Err("library_size_limit".into());
        }
        writer
            .set_permissions(fs::Permissions::from_mode(0o400))
            .map_err(|_| "library_snapshot_failed")?;
        drop(writer);
        let mut file = fs::File::open(directory.path()).map_err(|_| "library_snapshot_failed")?;
        fs::set_permissions(&directory.0, fs::Permissions::from_mode(0o500))
            .map_err(|_| "library_snapshot_failed")?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_LIBRARY_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "library_snapshot_failed")?;
        if bytes.len() as u64 != copied {
            return Err("library_snapshot_changed".into());
        }
        Ok(Some(Self {
            _file: file,
            directory,
            digest: StorageProbe::digest_hex(&bytes),
        }))
    }
}

struct Library {
    handle: *mut c_void,
    artifact: Option<LibraryArtifact>,
}

impl Library {
    fn open(path: &Path, artifact: Option<LibraryArtifact>) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("absolute_library_path_required".into());
        }
        let path = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "invalid_path")?;
        // SAFETY: NUL-terminated path; RTLD_LOCAL keeps the exports local.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return Err("library_unavailable".into());
        }
        Ok(Self { handle, artifact })
    }

    // T must match the C signature named by symbol. The owning library must
    // outlive all uses of the returned function pointer.
    unsafe fn symbol<T: Copy>(&self, name: &CStr) -> Result<T, String> {
        // SAFETY: live dlopen handle and a NUL-terminated symbol name.
        let pointer = unsafe { libc::dlsym(self.handle, name.as_ptr()) };
        if pointer.is_null() {
            return Err("missing_sqlite_symbol".into());
        }
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of_val(&pointer));
        // SAFETY: caller supplies the exact C function signature.
        Ok(unsafe { std::mem::transmute_copy(&pointer) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: the final Rc is gone; no connection or statement uses exports.
        unsafe { libc::dlclose(self.handle) };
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
    limit: Limit,
    pub(super) key: Option<Key>,
    _library: Option<Library>,
}

impl SqlCipher {
    pub(super) fn load(path: &Path) -> Result<Rc<Self>, String> {
        match LibraryArtifact::snapshot(path)? {
            Some(artifact) => Self::load_artifact(artifact),
            None => Self::from_library(Library::open(path, None)?),
        }
    }

    fn load_artifact(artifact: LibraryArtifact) -> Result<Rc<Self>, String> {
        Self::from_library(Library::open(&artifact.directory.path(), Some(artifact))?)
    }

    pub(super) fn is_linked(&self) -> bool {
        self._library.is_none()
    }

    pub(super) fn artifact_sha256(&self) -> Option<&str> {
        self._library
            .as_ref()?
            .artifact
            .as_ref()
            .map(|artifact| artifact.digest.as_str())
    }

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
            limit: sqlite3_limit,
            key: Some(sqlite3_key),
            _library: None,
        })
    }

    fn from_library(library: Library) -> Result<Rc<Self>, String> {
        // SAFETY: signatures match sqlite3.h; the Rc-owned Library outlives them.
        unsafe {
            Ok(Rc::new(Self {
                open: library.symbol(c"sqlite3_open_v2")?,
                close: library.symbol(c"sqlite3_close")?,
                prepare: library.symbol(c"sqlite3_prepare_v2")?,
                step: library.symbol(c"sqlite3_step")?,
                finalize: library.symbol(c"sqlite3_finalize")?,
                columns: library.symbol(c"sqlite3_column_count")?,
                column_type: library.symbol(c"sqlite3_column_type")?,
                text: library.symbol(c"sqlite3_column_text")?,
                blob: library.symbol(c"sqlite3_column_blob")?,
                bytes: library.symbol(c"sqlite3_column_bytes")?,
                integer: library.symbol(c"sqlite3_column_int64")?,
                parameters: library.symbol(c"sqlite3_bind_parameter_count")?,
                bind_text: library.symbol(c"sqlite3_bind_text")?,
                bind_blob: library.symbol(c"sqlite3_bind_blob")?,
                bind_integer: library.symbol(c"sqlite3_bind_int64")?,
                limit: library.symbol(c"sqlite3_limit")?,
                key: library.symbol(c"sqlite3_key").ok(),
                _library: Some(library),
            }))
        }
    }

    pub(super) fn connection(
        self: &Rc<Self>,
        path: &Path,
        readonly: bool,
    ) -> Result<Connection, String> {
        let path = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "invalid_path")?;
        let mut handle = std::ptr::null_mut();
        const SQLITE_OPEN_READONLY: c_int = 1;
        const SQLITE_OPEN_READWRITE: c_int = 2;
        const SQLITE_OPEN_NOFOLLOW: c_int = 0x0100_0000;
        // No URI or CREATE. Disk files are reserved first.
        let flags = (if readonly {
            SQLITE_OPEN_READONLY
        } else {
            SQLITE_OPEN_READWRITE
        }) | SQLITE_OPEN_NOFOLLOW;
        // SAFETY: valid strings/out pointer; Rc confines use to the owning thread.
        let status = unsafe { (self.open)(path.as_ptr(), &mut handle, flags, std::ptr::null()) };
        if handle.is_null() {
            return Err(format!("sqlite_open_{}", status & 255));
        }
        let connection = Connection {
            api: Rc::clone(self),
            handle,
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
}

impl Connection {
    pub(super) fn key(&self, key: &[u8]) -> Result<(), String> {
        if key.len() != 32 {
            return Err("key_must_be_32_bytes".into());
        }
        let apply = self.api.key.ok_or("not_sqlcipher")?;
        // SAFETY: SQLCipher copies this live borrowed key during the call.
        let status = unsafe { apply(self.handle, key.as_ptr().cast(), key.len() as c_int) };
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
                    _ => return Err("parameter_limit".into()),
                }
            };
            if status != 0 {
                return Err(format!("sqlite_bind_{}", status & 255));
            }
        }
        Ok(statement)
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

    fn configure(&self, readonly: bool) -> Result<(), String> {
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
            || self.scalar_text("PRAGMA journal_mode")? != "wal"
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

pub(crate) struct VerifiedCipher {
    pub(super) api: Rc<SqlCipher>,
}

impl VerifiedCipher {
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        let pin = serde_json::from_str(BUILD).map_err(|_| "invalid_build_manifest")?;
        Self::load_pinned(path, &pin)
    }

    /// Fail-closed self-check of the linked build against the source pin.
    pub(crate) fn linked() -> Result<Self, String> {
        let pin = serde_json::from_str(BUILD).map_err(|_| "invalid_build_manifest")?;
        Self::linked_pinned(&pin)
    }

    fn linked_pinned(pin: &Value) -> Result<Self, String> {
        let api = SqlCipher::linked();
        if StorageProbe::inspect_loaded(&api, pin)?["storage_test_eligible"] != true {
            return Err("sqlcipher_build_not_verified".into());
        }
        Ok(Self { api })
    }

    fn load_pinned(path: &Path, pin: &Value) -> Result<Self, String> {
        let artifact = LibraryArtifact::snapshot(path)?.ok_or("library_unavailable")?;
        Self::load_artifact(artifact, pin)
    }

    fn load_artifact(artifact: LibraryArtifact, pin: &Value) -> Result<Self, String> {
        let platform = format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH);
        if pin["artifacts"][&platform]["sha256"].as_str() != Some(artifact.digest.as_str()) {
            return Err("sqlcipher_build_not_verified".into());
        }
        let api = SqlCipher::load_artifact(artifact)?;
        let manifest = StorageProbe::inspect_loaded(&api, pin)?;
        if manifest["storage_test_eligible"] != true {
            return Err("sqlcipher_build_not_verified".into());
        }
        Ok(Self { api })
    }

    pub(crate) fn open(
        &self,
        path: &Path,
        key: &[u8],
        readonly: bool,
    ) -> Result<Connection, String> {
        if key.len() != 32 {
            return Err("key_must_be_32_bytes".into());
        }
        if !path.is_absolute()
            || !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        {
            return Err("reserved_database_required".into());
        }
        let connection = self.api.connection(path, readonly)?;
        connection.key(key)?;
        // Authenticate an existing store before any journal-setting writes.
        connection.scalar("SELECT count(*) FROM sqlite_schema", &[])?;
        connection.configure(readonly)?;
        Ok(connection)
    }

    #[cfg(test)]
    pub(crate) fn test_fixture() -> Result<Self, String> {
        Self::linked()
    }

    #[cfg(test)]
    fn test_pin(manifest: &Value) -> Result<(String, Value), String> {
        let mut pin: Value = serde_json::from_str(BUILD).map_err(|_| "invalid_build_manifest")?;
        let platform = format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH);
        let provider = match std::env::consts::OS {
            "macos" => "commoncrypto",
            "linux" => "openssl",
            _ => return Err("unsupported_test_host".into()),
        };
        let source = json!({"candidate_version":pin["candidate_version"], "commit":pin["commit"], "tarball_sha256":pin["tarball_sha256"], "sqlite_source_id":pin["sqlite_source_id"]});
        pin["required_compile_options"]
            .as_array_mut()
            .ok_or("invalid_build_manifest")?
            .push(json!("ENABLE_DBPAGE_VTAB"));
        if manifest["kind"] != "sqlcipher_test_fixture"
            || manifest["release_approved"] != false
            || manifest["source"] != source
            || manifest["platform"] != platform
            || manifest["required_compile_options"] != pin["required_compile_options"]
            || manifest["artifact"]["crypto_provider"] != provider
            || manifest["artifact"]["crypto_provider_version"]
                .as_str()
                .is_none_or(str::is_empty)
        {
            return Err("invalid_test_build_identity".into());
        }
        let library = manifest["artifact"]["path"]
            .as_str()
            .ok_or("invalid_test_artifact")?
            .to_owned();
        pin["artifacts"][&platform] = manifest["artifact"].clone();
        if std::env::consts::OS == "macos" {
            pin["artifacts"][&platform]["os_build"] = manifest["os_build"].clone();
        }
        Ok((library, pin))
    }
}

#[cfg(test)]
mod tests;
