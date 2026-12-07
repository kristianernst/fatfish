//! Sibling encrypted hot SQLCipher store (`<parent>/fatfish-onboard/<session-uuid>/hot.db`).
//!
//! Lives outside `fatfish/` and `fatfish/agents/` so `Journal::directory_bytes` stays untouched.
//! Keyed per-session via `DEK = HMAC-SHA256(agents_key, "fatfish/onboard/hot/v1" || uuid || salt)`
//! held in `Zeroizing<[u8; 32]>` and dropped immediately after keying SQLCipher.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use super::detector::{DHASH_BYTES, FrameSignature, LUMA_CELLS};
use super::{
    ensure_private_dir, is_keystroke_event, validate_session_uuid, validate_slug,
    verify_private_dir, verify_private_file,
};
use crate::engine::Paths;
use crate::storage::host::fill_random;
use crate::storage::{Cell, Connection, Param, VerifiedCipher};

pub const ORPHAN_TTL_MS: i64 = 24 * 3600 * 1000;
pub const HOLD_24H_MS: i64 = 24 * 3600 * 1000;
pub const VIEW_TTL_SECS: u64 = 15 * 60;

const HOT_SCHEMA: &[&str] = &[
    "CREATE TABLE meta (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        session_uuid TEXT NOT NULL,
        slug TEXT NOT NULL,
        mode TEXT NOT NULL,
        status TEXT NOT NULL,
        created_at_ms INTEGER NOT NULL,
        hold_until_ms INTEGER,
        repo_root TEXT NOT NULL,
        initial_guess_json TEXT NOT NULL,
        draft_brief_md TEXT NOT NULL,
        stopped_at_ms INTEGER,
        poll_counter INTEGER NOT NULL DEFAULT 0
    ) STRICT",
    "CREATE TABLE hot_frames (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        poll_seq INTEGER NOT NULL DEFAULT 0,
        ts_ms INTEGER NOT NULL,
        trigger TEXT NOT NULL,
        app TEXT NOT NULL,
        bundle TEXT NOT NULL,
        window_title TEXT NOT NULL,
        url TEXT NOT NULL,
        cursor_x INTEGER,
        cursor_y INTEGER,
        dirty_rect_json TEXT NOT NULL,
        width INTEGER NOT NULL,
        height INTEGER NOT NULL,
        png_bytes BLOB NOT NULL,
        crop_png_bytes BLOB,
        tiled_dhash BLOB NOT NULL CHECK(length(tiled_dhash)=512),
        luma_means BLOB NOT NULL CHECK(length(luma_means)=4608),
        ax_diff TEXT NOT NULL,
        tainted INTEGER NOT NULL DEFAULT 0 CHECK(tainted IN (0,1)),
        user_pinned INTEGER NOT NULL DEFAULT 0 CHECK(user_pinned IN (0,1)),
        agent_cited INTEGER NOT NULL DEFAULT 0 CHECK(agent_cited IN (0,1)),
        deictic_score INTEGER NOT NULL DEFAULT 0,
        scene_id INTEGER
    ) STRICT",
    "CREATE TABLE hot_events (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        poll_seq INTEGER NOT NULL DEFAULT 0,
        ts_ms INTEGER NOT NULL,
        kind TEXT NOT NULL CHECK(lower(kind) NOT IN ('key','keydown','keyup','keystroke','keypress','text_input','key_down','key_up','key_press','raw_key','key_event')),
        app TEXT NOT NULL,
        bundle TEXT NOT NULL,
        window_title TEXT NOT NULL,
        url TEXT NOT NULL,
        x INTEGER,
        y INTEGER,
        detail_json TEXT NOT NULL
    ) STRICT",
    "CREATE TABLE hot_transcript_words (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        poll_seq INTEGER NOT NULL DEFAULT 0,
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        word TEXT NOT NULL,
        confidence INTEGER NOT NULL,
        pass INTEGER NOT NULL DEFAULT 1
    ) STRICT",
    "CREATE TABLE hot_audio_chunks (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        sample_rate INTEGER NOT NULL,
        pcm_i16_le BLOB NOT NULL
    ) STRICT",
    "CREATE TABLE hot_scenes (
        scene_id INTEGER PRIMARY KEY,
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        lead_app TEXT NOT NULL,
        title TEXT NOT NULL,
        summary TEXT NOT NULL,
        frame_count INTEGER NOT NULL,
        word_count INTEGER NOT NULL
    ) STRICT",
    "CREATE TABLE hot_notes (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        scene_id INTEGER NOT NULL,
        created_at_ms INTEGER NOT NULL,
        text TEXT NOT NULL
    ) STRICT",
    "CREATE TABLE hot_turns (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        poll_seq INTEGER NOT NULL DEFAULT 0,
        ts_ms INTEGER NOT NULL,
        role TEXT NOT NULL,
        text TEXT NOT NULL
    ) STRICT",
    "CREATE INDEX hot_frames_by_ts ON hot_frames(ts_ms)",
    "CREATE INDEX hot_frames_by_scene ON hot_frames(scene_id, seq)",
    "CREATE INDEX hot_frames_by_poll ON hot_frames(poll_seq)",
    "CREATE INDEX hot_events_by_ts ON hot_events(ts_ms)",
    "CREATE INDEX hot_events_by_poll ON hot_events(poll_seq)",
    "CREATE INDEX hot_words_by_start ON hot_transcript_words(start_ms)",
    "CREATE INDEX hot_words_by_poll ON hot_transcript_words(poll_seq)",
    "CREATE INDEX hot_turns_by_poll ON hot_turns(poll_seq)",
];

/// Sibling `fatfish-onboard` root directory, ALWAYS outside `fatfish/` and `fatfish/agents/`.
///
/// Examples:
/// - `~/.local/share/fatfish/agents` -> `~/.local/share/fatfish-onboard`
/// - `/tmp/x/fatfish/agents` -> `/tmp/x/fatfish-onboard`
/// - `/tmp/x/h/agents` -> `/tmp/x/h-onboard`
pub fn onboard_root_from_journal_dir(journal_dir: &Path) -> Result<PathBuf, String> {
    let fatfish_home = journal_dir.parent().ok_or("invalid_journal_path")?;
    let parent = fatfish_home.parent().ok_or("invalid_journal_path")?;
    let sibling_name = match fatfish_home.file_name().and_then(|n| n.to_str()) {
        Some("fatfish") | None => "fatfish-onboard".to_owned(),
        Some(other) => format!("{other}-onboard"),
    };
    Ok(parent.join(sibling_name))
}

pub fn onboard_root(paths: &Paths) -> Result<PathBuf, String> {
    onboard_root_from_journal_dir(&paths.journal)
}

/// Derives the per-session 32-byte DEK via HMAC-SHA256.
pub fn derive_hot_dek(
    agents_key: &[u8; 32],
    session_uuid: &str,
    salt: &[u8; 32],
) -> Zeroizing<[u8; 32]> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(agents_key)
        .expect("HMAC-SHA256 accepts any key size");
    mac.update(b"fatfish/onboard/hot/v1");
    mac.update(session_uuid.as_bytes());
    mac.update(salt);
    Zeroizing::new(mac.finalize().into_bytes().into())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotMeta {
    pub session_uuid: String,
    pub slug: String,
    pub mode: String,
    pub status: String,
    pub created_at_ms: i64,
    pub hold_until_ms: Option<i64>,
    pub repo_root: String,
    pub initial_guess_json: String,
    pub draft_brief_md: String,
    pub stopped_at_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotFrameRow {
    pub seq: i64,
    pub ts_ms: i64,
    pub trigger: String,
    pub app: String,
    pub bundle: String,
    pub window_title: String,
    pub url: String,
    pub cursor_x: Option<i32>,
    pub cursor_y: Option<i32>,
    pub dirty_rect_json: String,
    pub width: u32,
    pub height: u32,
    pub png_len: usize,
    pub has_crop: bool,
    pub ax_diff: String,
    pub tainted: bool,
    pub user_pinned: bool,
    pub agent_cited: bool,
    /// `0.0..=1.0`, stored in SQLite as integer basis points `0..=10000`.
    pub deictic_score: f64,
    pub scene_id: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct HotFrameInsert<'a> {
    pub ts_ms: i64,
    pub trigger: &'a str,
    pub app: &'a str,
    pub bundle: &'a str,
    pub window_title: &'a str,
    pub url: &'a str,
    pub cursor_x: Option<i32>,
    pub cursor_y: Option<i32>,
    pub dirty_rect_json: &'a str,
    pub width: u32,
    pub height: u32,
    pub png_bytes: &'a [u8],
    pub crop_png_bytes: Option<&'a [u8]>,
    pub signature: &'a FrameSignature,
    pub ax_diff: &'a str,
    pub user_pinned: bool,
}

#[derive(Clone, Debug)]
pub struct HotEventInsert<'a> {
    pub ts_ms: i64,
    pub kind: &'a str,
    pub app: &'a str,
    pub bundle: &'a str,
    pub window_title: &'a str,
    pub url: &'a str,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub detail_json: &'a str,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotEventRow {
    pub seq: i64,
    pub ts_ms: i64,
    pub kind: String,
    pub app: String,
    pub bundle: String,
    pub window_title: String,
    pub url: String,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub detail_json: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotWordRow {
    pub seq: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub word: String,
    /// `0.0..=1.0`, stored as `0..=10000` basis points.
    pub confidence: f64,
    pub pass: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotSceneRow {
    pub scene_id: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub lead_app: String,
    pub title: String,
    pub summary: String,
    pub frame_count: i64,
    pub word_count: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotNoteRow {
    pub id: i64,
    pub scene_id: i64,
    pub created_at_ms: i64,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotTurnRow {
    pub seq: i64,
    pub ts_ms: i64,
    pub role: String,
    pub text: String,
}

pub type PollDelta = (
    Vec<HotFrameRow>,
    Vec<HotEventRow>,
    Vec<HotWordRow>,
    Vec<HotTurnRow>,
    i64,
);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShredReport {
    pub session_uuid: String,
    pub elapsed_ms: f64,
    pub files_removed: usize,
}

pub struct HotStore {
    db: Connection,
    session_dir: PathBuf,
    session_uuid: String,
}

impl HotStore {
    pub fn session_uuid(&self) -> &str {
        &self.session_uuid
    }

    pub fn session_dir(&self) -> &Path {
        &self.session_dir
    }

    pub fn db_path(&self) -> PathBuf {
        self.session_dir.join("hot.db")
    }

    /// Creates a new encrypted sibling `hot.db` with a fresh 32-byte CSPRNG `salt.bin` (`0600`).
    pub fn create(
        onboard_root: &Path,
        agents_key: &[u8; 32],
        meta: &HotMeta,
    ) -> Result<Self, String> {
        validate_session_uuid(&meta.session_uuid)?;
        validate_slug(&meta.slug)?;
        let root = ensure_private_dir(onboard_root)?;
        crate::engine::exclude_from_backup_path(&root);
        let session_dir = root.join(&meta.session_uuid);
        DirBuilder::new()
            .mode(0o700)
            .create(&session_dir)
            .map_err(|_| "hot_session_dir_exists")?;
        verify_private_dir(&session_dir)?;
        crate::engine::exclude_from_backup_path(&session_dir);

        let mut salt = Zeroizing::new([0u8; 32]);
        fill_random(salt.as_mut_slice())?;
        let salt_path = session_dir.join("salt.bin");
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&salt_path)
                .map_err(|_| "salt_create_failed")?;
            f.write_all(salt.as_slice())
                .and_then(|()| f.sync_all())
                .map_err(|_| "salt_write_failed")?;
        }
        let db_path = session_dir.join("hot.db");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&db_path)
            .map_err(|_| "hot_db_reserve_failed")?;

        let cipher = VerifiedCipher::linked()?;
        let db = {
            let dek = derive_hot_dek(agents_key, &meta.session_uuid, &salt);
            cipher.open_hot(&db_path, dek.as_ref(), false)?
            // `dek` drops and zeroizes immediately here.
        };
        drop(salt);

        db.execute("BEGIN IMMEDIATE", &[])?;
        let init = (|| -> Result<(), String> {
            for stmt in HOT_SCHEMA {
                db.execute(stmt, &[])?;
            }
            let hold = meta.hold_until_ms.map_or(Param::Null, Param::Integer);
            let stopped = meta.stopped_at_ms.map_or(Param::Null, Param::Integer);
            db.execute(
                "INSERT INTO meta(singleton,session_uuid,slug,mode,status,created_at_ms,hold_until_ms,repo_root,initial_guess_json,draft_brief_md,stopped_at_ms) \
                 VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                &[
                    Param::Text(&meta.session_uuid),
                    Param::Text(&meta.slug),
                    Param::Text(&meta.mode),
                    Param::Text(&meta.status),
                    Param::Integer(meta.created_at_ms),
                    hold,
                    Param::Text(&meta.repo_root),
                    Param::Text(&meta.initial_guess_json),
                    Param::Text(&meta.draft_brief_md),
                    stopped,
                ],
            )
        })();
        match init {
            Ok(()) => db.execute("COMMIT", &[])?,
            Err(e) => {
                let _ = db.execute("ROLLBACK", &[]);
                return Err(e);
            }
        }
        Ok(Self {
            db,
            session_dir,
            session_uuid: meta.session_uuid.clone(),
        })
    }

    /// Opens an existing encrypted sibling `hot.db`, verifying directory ownership, `0700` modes,
    /// non-symlink invariants, and `0600` salt/db files.
    pub fn open(
        onboard_root: &Path,
        agents_key: &[u8; 32],
        session_uuid: &str,
        readonly: bool,
    ) -> Result<Self, String> {
        validate_session_uuid(session_uuid)?;
        let root = super::canonical_parent_join(onboard_root)?;
        verify_private_dir(&root)?;
        let session_dir = root.join(session_uuid);
        verify_private_dir(&session_dir)?;

        let salt_path = session_dir.join("salt.bin");
        let salt_meta = verify_private_file(&salt_path)?;
        if salt_meta.len() != 32 {
            return Err("invalid_salt".into());
        }
        let mut salt = Zeroizing::new([0u8; 32]);
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&salt_path)
            .and_then(|mut f| f.read_exact(salt.as_mut_slice()))
            .map_err(|_| "salt_read_failed")?;

        let db_path = session_dir.join("hot.db");
        verify_private_file(&db_path)?;

        let cipher = VerifiedCipher::linked()?;
        let db = {
            let dek = derive_hot_dek(agents_key, session_uuid, &salt);
            cipher.open_hot(&db_path, dek.as_ref(), readonly)?
        };
        drop(salt);

        Ok(Self {
            db,
            session_dir,
            session_uuid: session_uuid.to_owned(),
        })
    }

    /// Resolves a slug by inspecting encrypted sibling session stores (slug never appears in filenames).
    pub fn find_by_slug(
        onboard_root: &Path,
        agents_key: &[u8; 32],
        slug: &str,
        readonly: bool,
    ) -> Result<Self, String> {
        validate_slug(slug)?;
        let root = super::canonical_parent_join(onboard_root)?;
        if !root.exists() {
            return Err("session_not_found".into());
        }
        verify_private_dir(&root)?;
        let mut matches: Vec<(i64, String)> = Vec::new();
        for entry in fs::read_dir(&root).map_err(|_| "onboard_dir_unreadable")? {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name();
            let Some(uuid) = name.to_str() else { continue };
            if validate_session_uuid(uuid).is_err() {
                continue;
            }
            if let Ok(store) = Self::open(&root, agents_key, uuid, true)
                && let Ok(meta) = store.meta()
                && meta.slug == slug
            {
                matches.push((meta.created_at_ms, uuid.to_owned()));
            }
        }
        matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let Some((_, uuid)) = matches.into_iter().next() else {
            return Err("session_not_found".into());
        };
        Self::open(&root, agents_key, &uuid, readonly)
    }

    pub fn meta(&self) -> Result<HotMeta, String> {
        let rows = self.db.query(
            "SELECT session_uuid,slug,mode,status,created_at_ms,hold_until_ms,repo_root,initial_guess_json,draft_brief_md,stopped_at_ms \
             FROM meta WHERE singleton=1",
            &[],
        )?;
        let row = rows.first().ok_or("hot_meta_missing")?;
        Ok(HotMeta {
            session_uuid: cell_text(&row[0])?,
            slug: cell_text(&row[1])?,
            mode: cell_text(&row[2])?,
            status: cell_text(&row[3])?,
            created_at_ms: cell_int(&row[4])?,
            hold_until_ms: cell_opt_int(&row[5])?,
            repo_root: cell_text(&row[6])?,
            initial_guess_json: cell_text(&row[7])?,
            draft_brief_md: cell_text(&row[8])?,
            stopped_at_ms: cell_opt_int(&row[9])?,
        })
    }

    pub fn update_status(&self, status: &str) -> Result<(), String> {
        self.db.execute(
            "UPDATE meta SET status=?1 WHERE singleton=1",
            &[Param::Text(status)],
        )
    }

    pub fn set_stopped(&self, stopped_at_ms: i64) -> Result<(), String> {
        self.db.execute(
            "UPDATE meta SET status='stopped', stopped_at_ms=?1 WHERE singleton=1",
            &[Param::Integer(stopped_at_ms)],
        )
    }

    pub fn set_hold_until(&self, hold_until_ms: Option<i64>) -> Result<(), String> {
        let p = hold_until_ms.map_or(Param::Null, Param::Integer);
        self.db
            .execute("UPDATE meta SET hold_until_ms=?1 WHERE singleton=1", &[p])
    }

    pub fn set_draft_brief(&self, brief_md: &str) -> Result<(), String> {
        self.db.execute(
            "UPDATE meta SET draft_brief_md=?1 WHERE singleton=1",
            &[Param::Text(brief_md)],
        )
    }

    fn with_write_txn<T>(&self, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        if !self.db.is_autocommit() {
            return f();
        }
        self.db.execute("BEGIN IMMEDIATE", &[])?;
        match f() {
            Ok(v) => {
                self.db.execute("COMMIT", &[])?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.db.execute("ROLLBACK", &[]);
                Err(e)
            }
        }
    }

    fn with_read_txn<T>(&self, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        if !self.db.is_autocommit() {
            return f();
        }
        self.db.execute("BEGIN", &[])?;
        let res = f();
        let _ = self.db.execute("COMMIT", &[]);
        res
    }

    fn next_poll_seq(&self) -> Result<i64, String> {
        self.db.execute(
            "UPDATE meta SET poll_counter=poll_counter+1 WHERE singleton=1",
            &[],
        )?;
        cell_int(
            &self
                .db
                .scalar("SELECT poll_counter FROM meta WHERE singleton=1", &[])?,
        )
    }

    pub fn insert_frame(&self, frame: &HotFrameInsert<'_>) -> Result<i64, String> {
        self.with_write_txn(|| {
            let poll_seq = self.next_poll_seq()?;
            let dhash = frame.signature.dhash_to_bytes();
            let cx = frame
                .cursor_x
                .map_or(Param::Null, |v| Param::Integer(i64::from(v)));
            let cy = frame
                .cursor_y
                .map_or(Param::Null, |v| Param::Integer(i64::from(v)));
            let crop = frame.crop_png_bytes.map_or(Param::Null, Param::Blob);
            self.db.execute(
                "INSERT INTO hot_frames(poll_seq,ts_ms,trigger,app,bundle,window_title,url,cursor_x,cursor_y,dirty_rect_json,width,height,png_bytes,crop_png_bytes,tiled_dhash,luma_means,ax_diff,user_pinned) \
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
                &[
                    Param::Integer(poll_seq),
                    Param::Integer(frame.ts_ms),
                    Param::Text(frame.trigger),
                    Param::Text(frame.app),
                    Param::Text(frame.bundle),
                    Param::Text(frame.window_title),
                    Param::Text(frame.url),
                    cx,
                    cy,
                    Param::Text(frame.dirty_rect_json),
                    Param::Integer(i64::from(frame.width)),
                    Param::Integer(i64::from(frame.height)),
                    Param::Blob(frame.png_bytes),
                    crop,
                    Param::Blob(&dhash),
                    Param::Blob(&frame.signature.luma_means),
                    Param::Text(frame.ax_diff),
                    Param::Integer(i64::from(frame.user_pinned)),
                ],
            )?;
            cell_int(&self.db.scalar("SELECT last_insert_rowid()", &[])?)
        })
    }

    pub fn insert_event(&self, ev: &HotEventInsert<'_>) -> Result<i64, String> {
        if is_keystroke_event(ev.kind) {
            return Err("keystroke_event_rejected".into());
        }
        self.with_write_txn(|| {
            let poll_seq = self.next_poll_seq()?;
            let px = ev.x.map_or(Param::Null, |v| Param::Integer(i64::from(v)));
            let py = ev.y.map_or(Param::Null, |v| Param::Integer(i64::from(v)));
            self.db.execute(
                "INSERT INTO hot_events(poll_seq,ts_ms,kind,app,bundle,window_title,url,x,y,detail_json) \
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                &[
                    Param::Integer(poll_seq),
                    Param::Integer(ev.ts_ms),
                    Param::Text(ev.kind),
                    Param::Text(ev.app),
                    Param::Text(ev.bundle),
                    Param::Text(ev.window_title),
                    Param::Text(ev.url),
                    px,
                    py,
                    Param::Text(ev.detail_json),
                ],
            )?;
            cell_int(&self.db.scalar("SELECT last_insert_rowid()", &[])?)
        })
    }

    pub fn insert_transcript_word(
        &self,
        start_ms: i64,
        end_ms: i64,
        word: &str,
        confidence_bp: i64,
        pass: i64,
    ) -> Result<i64, String> {
        self.with_write_txn(|| {
            let poll_seq = self.next_poll_seq()?;
            self.db.execute(
                "INSERT INTO hot_transcript_words(poll_seq,start_ms,end_ms,word,confidence,pass) \
                 VALUES(?1,?2,?3,?4,?5,?6)",
                &[
                    Param::Integer(poll_seq),
                    Param::Integer(start_ms),
                    Param::Integer(end_ms),
                    Param::Text(word),
                    Param::Integer(confidence_bp.clamp(0, 10_000)),
                    Param::Integer(pass),
                ],
            )?;
            cell_int(&self.db.scalar("SELECT last_insert_rowid()", &[])?)
        })
    }

    pub fn insert_audio_chunk(
        &self,
        start_ms: i64,
        end_ms: i64,
        sample_rate: i64,
        pcm_i16_le: &[u8],
    ) -> Result<i64, String> {
        self.db.execute(
            "INSERT INTO hot_audio_chunks(start_ms,end_ms,sample_rate,pcm_i16_le) \
             VALUES(?1,?2,?3,?4)",
            &[
                Param::Integer(start_ms),
                Param::Integer(end_ms),
                Param::Integer(sample_rate),
                Param::Blob(pcm_i16_le),
            ],
        )?;
        cell_int(&self.db.scalar("SELECT last_insert_rowid()", &[])?)
    }

    pub fn insert_note(
        &self,
        scene_id: i64,
        created_at_ms: i64,
        text: &str,
    ) -> Result<i64, String> {
        self.db.execute(
            "INSERT INTO hot_notes(scene_id,created_at_ms,text) VALUES(?1,?2,?3)",
            &[
                Param::Integer(scene_id),
                Param::Integer(created_at_ms),
                Param::Text(text),
            ],
        )?;
        cell_int(&self.db.scalar("SELECT last_insert_rowid()", &[])?)
    }

    pub fn insert_turn(&self, ts_ms: i64, role: &str, text: &str) -> Result<i64, String> {
        self.with_write_txn(|| {
            let poll_seq = self.next_poll_seq()?;
            self.db.execute(
                "INSERT INTO hot_turns(poll_seq,ts_ms,role,text) VALUES(?1,?2,?3,?4)",
                &[
                    Param::Integer(poll_seq),
                    Param::Integer(ts_ms),
                    Param::Text(role),
                    Param::Text(text),
                ],
            )?;
            cell_int(&self.db.scalar("SELECT last_insert_rowid()", &[])?)
        })
    }

    /// Retroactively marks any already-committed rows in `[t0_ms, t1_ms]` tainted and scrubs
    /// sensitive blobs/text in-place (`secure_delete=ON` overwrites freed pages).
    pub fn taint_range(&self, t0_ms: i64, t1_ms: i64) -> Result<(), String> {
        self.db.execute("BEGIN IMMEDIATE", &[])?;
        let res = (|| -> Result<(), String> {
            self.db.execute(
                "UPDATE hot_frames SET tainted=1, png_bytes=X'', crop_png_bytes=NULL, ax_diff='', window_title='', url='' \
                 WHERE ts_ms>=?1 AND ts_ms<=?2",
                &[Param::Integer(t0_ms), Param::Integer(t1_ms)],
            )?;
            self.db.execute(
                "DELETE FROM hot_events WHERE ts_ms>=?1 AND ts_ms<=?2",
                &[Param::Integer(t0_ms), Param::Integer(t1_ms)],
            )?;
            self.db.execute(
                "DELETE FROM hot_transcript_words WHERE end_ms>=?1 AND start_ms<=?2",
                &[Param::Integer(t0_ms), Param::Integer(t1_ms)],
            )?;
            self.db.execute(
                "DELETE FROM hot_audio_chunks WHERE end_ms>=?1 AND start_ms<=?2",
                &[Param::Integer(t0_ms), Param::Integer(t1_ms)],
            )?;
            self.db.execute(
                "DELETE FROM hot_turns WHERE ts_ms>=?1 AND ts_ms<=?2",
                &[Param::Integer(t0_ms), Param::Integer(t1_ms)],
            )
        })();
        match res {
            Ok(()) => self.db.execute("COMMIT", &[]),
            Err(e) => {
                let _ = self.db.execute("ROLLBACK", &[]);
                Err(e)
            }
        }
    }

    pub fn pin_frame(&self, seq: i64) -> Result<bool, String> {
        let exists = self.db.scalar(
            "SELECT count(*) FROM hot_frames WHERE seq=?1 AND tainted=0",
            &[Param::Integer(seq)],
        )?;
        if exists != Cell::Integer(1) {
            return Ok(false);
        }
        self.db.execute(
            "UPDATE hot_frames SET user_pinned=1 WHERE seq=?1 AND tainted=0",
            &[Param::Integer(seq)],
        )?;
        Ok(true)
    }

    pub fn pin_nearest_frame(&self, ts_ms: i64) -> Result<Option<i64>, String> {
        let rows = self.db.query(
            "SELECT seq FROM hot_frames WHERE tainted=0 ORDER BY abs(ts_ms - ?1) ASC, seq ASC LIMIT 1",
            &[Param::Integer(ts_ms)],
        )?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let seq = cell_int(&row[0])?;
        self.pin_frame(seq)?;
        Ok(Some(seq))
    }

    pub fn mark_agent_cited(&self, seq: i64) -> Result<(), String> {
        self.db.execute(
            "UPDATE hot_frames SET agent_cited=1 WHERE seq=?1 AND tainted=0",
            &[Param::Integer(seq)],
        )
    }

    pub fn update_frame_scene_and_deictic(
        &self,
        seq: i64,
        scene_id: Option<i64>,
        deictic_score: f64,
    ) -> Result<(), String> {
        let sc = scene_id.map_or(Param::Null, Param::Integer);
        let bp = (deictic_score.clamp(0.0, 1.0) * 10_000.0).round() as i64;
        self.db.execute(
            "UPDATE hot_frames SET scene_id=?1, deictic_score=?2 WHERE seq=?3",
            &[sc, Param::Integer(bp), Param::Integer(seq)],
        )
    }

    pub fn replace_scenes(&self, scenes: &[HotSceneRow]) -> Result<(), String> {
        self.db.execute("BEGIN IMMEDIATE", &[])?;
        let res = (|| -> Result<(), String> {
            self.db.execute("DELETE FROM hot_scenes", &[])?;
            for s in scenes {
                self.db.execute(
                    "INSERT INTO hot_scenes(scene_id,start_ms,end_ms,lead_app,title,summary,frame_count,word_count) \
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                    &[
                        Param::Integer(s.scene_id),
                        Param::Integer(s.start_ms),
                        Param::Integer(s.end_ms),
                        Param::Text(&s.lead_app),
                        Param::Text(&s.title),
                        Param::Text(&s.summary),
                        Param::Integer(s.frame_count),
                        Param::Integer(s.word_count),
                    ],
                )?;
            }
            Ok(())
        })();
        match res {
            Ok(()) => self.db.execute("COMMIT", &[]),
            Err(e) => {
                let _ = self.db.execute("ROLLBACK", &[]);
                Err(e)
            }
        }
    }

    /// Lists all untainted frame metadata (paginated past SQLite Connection's 1000-row query cap).
    pub fn frames(
        &self,
        scene_id: Option<i64>,
        after_seq: i64,
    ) -> Result<Vec<HotFrameRow>, String> {
        let mut out = Vec::new();
        let mut cursor = after_seq;
        loop {
            let rows = match scene_id {
                Some(sid) => self.db.query(
                    "SELECT seq,ts_ms,trigger,app,bundle,window_title,url,cursor_x,cursor_y,dirty_rect_json,\
                            width,height,length(png_bytes),crop_png_bytes IS NOT NULL,ax_diff,tainted,\
                            user_pinned,agent_cited,deictic_score,scene_id \
                     FROM hot_frames WHERE tainted=0 AND scene_id=?1 AND seq>?2 ORDER BY seq ASC LIMIT 500",
                    &[Param::Integer(sid), Param::Integer(cursor)],
                )?,
                None => self.db.query(
                    "SELECT seq,ts_ms,trigger,app,bundle,window_title,url,cursor_x,cursor_y,dirty_rect_json,\
                            width,height,length(png_bytes),crop_png_bytes IS NOT NULL,ax_diff,tainted,\
                            user_pinned,agent_cited,deictic_score,scene_id \
                     FROM hot_frames WHERE tainted=0 AND seq>?1 ORDER BY seq ASC LIMIT 500",
                    &[Param::Integer(cursor)],
                )?,
            };
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let seq = cell_int(&r[0])?;
                cursor = seq;
                out.push(HotFrameRow {
                    seq,
                    ts_ms: cell_int(&r[1])?,
                    trigger: cell_text(&r[2])?,
                    app: cell_text(&r[3])?,
                    bundle: cell_text(&r[4])?,
                    window_title: cell_text(&r[5])?,
                    url: cell_text(&r[6])?,
                    cursor_x: cell_opt_int(&r[7])?.map(|v| v as i32),
                    cursor_y: cell_opt_int(&r[8])?.map(|v| v as i32),
                    dirty_rect_json: cell_text(&r[9])?,
                    width: cell_int(&r[10])? as u32,
                    height: cell_int(&r[11])? as u32,
                    png_len: cell_int(&r[12])? as usize,
                    has_crop: cell_int(&r[13])? != 0,
                    ax_diff: cell_text(&r[14])?,
                    tainted: cell_int(&r[15])? != 0,
                    user_pinned: cell_int(&r[16])? != 0,
                    agent_cited: cell_int(&r[17])? != 0,
                    deictic_score: cell_int(&r[18])? as f64 / 10_000.0,
                    scene_id: cell_opt_int(&r[19])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }
        Ok(out)
    }

    pub fn frame_signatures(&self) -> Result<Vec<(i64, FrameSignature)>, String> {
        let mut out = Vec::new();
        let mut cursor = 0i64;
        loop {
            let rows = self.db.query(
                "SELECT seq,tiled_dhash,luma_means FROM hot_frames WHERE tainted=0 AND seq>?1 ORDER BY seq ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let seq = cell_int(&r[0])?;
                cursor = seq;
                let Cell::Blob(dhash) = &r[1] else {
                    return Err("invalid_dhash_blob".into());
                };
                let Cell::Blob(luma) = &r[2] else {
                    return Err("invalid_luma_blob".into());
                };
                if dhash.len() != DHASH_BYTES || luma.len() != LUMA_CELLS {
                    return Err("invalid_signature_bytes".into());
                }
                out.push((seq, FrameSignature::from_bytes(dhash, luma)?));
            }
            if rows.len() < 500 {
                break;
            }
        }
        Ok(out)
    }

    pub fn frame_by_seq(&self, seq: i64) -> Result<Option<HotFrameRow>, String> {
        let rows = self.db.query(
            "SELECT seq,ts_ms,trigger,app,bundle,window_title,url,cursor_x,cursor_y,dirty_rect_json,\
                    width,height,length(png_bytes),crop_png_bytes IS NOT NULL,ax_diff,tainted,\
                    user_pinned,agent_cited,deictic_score,scene_id \
             FROM hot_frames WHERE seq=?1 AND tainted=0",
            &[Param::Integer(seq)],
        )?;
        let Some(r) = rows.first() else {
            return Ok(None);
        };
        Ok(Some(HotFrameRow {
            seq: cell_int(&r[0])?,
            ts_ms: cell_int(&r[1])?,
            trigger: cell_text(&r[2])?,
            app: cell_text(&r[3])?,
            bundle: cell_text(&r[4])?,
            window_title: cell_text(&r[5])?,
            url: cell_text(&r[6])?,
            cursor_x: cell_opt_int(&r[7])?.map(|v| v as i32),
            cursor_y: cell_opt_int(&r[8])?.map(|v| v as i32),
            dirty_rect_json: cell_text(&r[9])?,
            width: cell_int(&r[10])? as u32,
            height: cell_int(&r[11])? as u32,
            png_len: cell_int(&r[12])? as usize,
            has_crop: cell_int(&r[13])? != 0,
            ax_diff: cell_text(&r[14])?,
            tainted: cell_int(&r[15])? != 0,
            user_pinned: cell_int(&r[16])? != 0,
            agent_cited: cell_int(&r[17])? != 0,
            deictic_score: cell_int(&r[18])? as f64 / 10_000.0,
            scene_id: cell_opt_int(&r[19])?,
        }))
    }

    /// Reads encrypted PNG bytes (or crop PNG bytes if `crop == true`) into `Zeroizing`.
    pub fn frame_png(&self, seq: i64, crop: bool) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let sql = if crop {
            "SELECT crop_png_bytes FROM hot_frames WHERE seq=?1 AND tainted=0"
        } else {
            "SELECT png_bytes FROM hot_frames WHERE seq=?1 AND tainted=0"
        };
        match self.db.scalar(sql, &[Param::Integer(seq)])? {
            Cell::Blob(bytes) if !bytes.is_empty() => Ok(Some(Zeroizing::new(bytes))),
            Cell::Blob(_) | Cell::Null => Ok(None),
            _ => Err("invalid_frame_blob".into()),
        }
    }

    pub fn events(&self, after_seq: i64) -> Result<Vec<HotEventRow>, String> {
        let mut out = Vec::new();
        let mut cursor = after_seq;
        loop {
            let rows = self.db.query(
                "SELECT seq,ts_ms,kind,app,bundle,window_title,url,x,y,detail_json \
                 FROM hot_events WHERE seq>?1 ORDER BY seq ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let seq = cell_int(&r[0])?;
                cursor = seq;
                out.push(HotEventRow {
                    seq,
                    ts_ms: cell_int(&r[1])?,
                    kind: cell_text(&r[2])?,
                    app: cell_text(&r[3])?,
                    bundle: cell_text(&r[4])?,
                    window_title: cell_text(&r[5])?,
                    url: cell_text(&r[6])?,
                    x: cell_opt_int(&r[7])?.map(|v| v as i32),
                    y: cell_opt_int(&r[8])?.map(|v| v as i32),
                    detail_json: cell_text(&r[9])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }
        Ok(out)
    }

    pub fn transcript_words(&self, after_seq: i64) -> Result<Vec<HotWordRow>, String> {
        let mut out = Vec::new();
        let mut cursor = after_seq;
        loop {
            let rows = self.db.query(
                "SELECT seq,start_ms,end_ms,word,confidence,pass \
                 FROM hot_transcript_words WHERE seq>?1 ORDER BY seq ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let seq = cell_int(&r[0])?;
                cursor = seq;
                out.push(HotWordRow {
                    seq,
                    start_ms: cell_int(&r[1])?,
                    end_ms: cell_int(&r[2])?,
                    word: cell_text(&r[3])?,
                    confidence: cell_int(&r[4])? as f64 / 10_000.0,
                    pass: cell_int(&r[5])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }
        out.sort_by_key(|w| (w.start_ms, w.seq));
        Ok(out)
    }

    pub fn poll_since(&self, after_poll_seq: i64) -> Result<PollDelta, String> {
        self.with_read_txn(|| self.poll_since_inner(after_poll_seq))
    }

    fn poll_since_inner(&self, after_poll_seq: i64) -> Result<PollDelta, String> {
        let mut latest = after_poll_seq;
        let mut frames = Vec::new();
        let mut cursor = after_poll_seq;
        loop {
            let rows = self.db.query(
                "SELECT seq,poll_seq,ts_ms,trigger,app,bundle,window_title,url,cursor_x,cursor_y,dirty_rect_json,\
                        width,height,length(png_bytes),crop_png_bytes IS NOT NULL,ax_diff,tainted,\
                        user_pinned,agent_cited,deictic_score,scene_id \
                 FROM hot_frames WHERE tainted=0 AND poll_seq>?1 ORDER BY poll_seq ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let pseq = cell_int(&r[1])?;
                cursor = pseq;
                latest = latest.max(pseq);
                frames.push(HotFrameRow {
                    seq: cell_int(&r[0])?,
                    ts_ms: cell_int(&r[2])?,
                    trigger: cell_text(&r[3])?,
                    app: cell_text(&r[4])?,
                    bundle: cell_text(&r[5])?,
                    window_title: cell_text(&r[6])?,
                    url: cell_text(&r[7])?,
                    cursor_x: cell_opt_int(&r[8])?.map(|v| v as i32),
                    cursor_y: cell_opt_int(&r[9])?.map(|v| v as i32),
                    dirty_rect_json: cell_text(&r[10])?,
                    width: cell_int(&r[11])? as u32,
                    height: cell_int(&r[12])? as u32,
                    png_len: cell_int(&r[13])? as usize,
                    has_crop: cell_int(&r[14])? != 0,
                    ax_diff: cell_text(&r[15])?,
                    tainted: cell_int(&r[16])? != 0,
                    user_pinned: cell_int(&r[17])? != 0,
                    agent_cited: cell_int(&r[18])? != 0,
                    deictic_score: cell_int(&r[19])? as f64 / 10_000.0,
                    scene_id: cell_opt_int(&r[20])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }

        let mut events = Vec::new();
        let mut cursor = after_poll_seq;
        loop {
            let rows = self.db.query(
                "SELECT seq,poll_seq,ts_ms,kind,app,bundle,window_title,url,x,y,detail_json \
                 FROM hot_events WHERE poll_seq>?1 ORDER BY poll_seq ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let pseq = cell_int(&r[1])?;
                cursor = pseq;
                latest = latest.max(pseq);
                events.push(HotEventRow {
                    seq: cell_int(&r[0])?,
                    ts_ms: cell_int(&r[2])?,
                    kind: cell_text(&r[3])?,
                    app: cell_text(&r[4])?,
                    bundle: cell_text(&r[5])?,
                    window_title: cell_text(&r[6])?,
                    url: cell_text(&r[7])?,
                    x: cell_opt_int(&r[8])?.map(|v| v as i32),
                    y: cell_opt_int(&r[9])?.map(|v| v as i32),
                    detail_json: cell_text(&r[10])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }

        let mut words = Vec::new();
        let mut cursor = after_poll_seq;
        loop {
            let rows = self.db.query(
                "SELECT seq,poll_seq,start_ms,end_ms,word,confidence,pass \
                 FROM hot_transcript_words WHERE poll_seq>?1 ORDER BY poll_seq ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let pseq = cell_int(&r[1])?;
                cursor = pseq;
                latest = latest.max(pseq);
                words.push(HotWordRow {
                    seq: cell_int(&r[0])?,
                    start_ms: cell_int(&r[2])?,
                    end_ms: cell_int(&r[3])?,
                    word: cell_text(&r[4])?,
                    confidence: cell_int(&r[5])? as f64 / 10_000.0,
                    pass: cell_int(&r[6])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }
        words.sort_by_key(|w| (w.start_ms, w.seq));

        let mut turns = Vec::new();
        let mut cursor = after_poll_seq;
        loop {
            let rows = self.db.query(
                "SELECT seq,poll_seq,ts_ms,role,text \
                 FROM hot_turns WHERE poll_seq>?1 ORDER BY poll_seq ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let pseq = cell_int(&r[1])?;
                cursor = pseq;
                latest = latest.max(pseq);
                turns.push(HotTurnRow {
                    seq: cell_int(&r[0])?,
                    ts_ms: cell_int(&r[2])?,
                    role: cell_text(&r[3])?,
                    text: cell_text(&r[4])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }

        Ok((frames, events, words, turns, latest))
    }

    pub fn scenes(&self) -> Result<Vec<HotSceneRow>, String> {
        let mut out = Vec::new();
        let mut cursor = 0i64;
        loop {
            let rows = self.db.query(
                "SELECT scene_id,start_ms,end_ms,lead_app,title,summary,frame_count,word_count \
                 FROM hot_scenes WHERE scene_id>?1 ORDER BY scene_id ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let sid = cell_int(&r[0])?;
                cursor = sid;
                out.push(HotSceneRow {
                    scene_id: sid,
                    start_ms: cell_int(&r[1])?,
                    end_ms: cell_int(&r[2])?,
                    lead_app: cell_text(&r[3])?,
                    title: cell_text(&r[4])?,
                    summary: cell_text(&r[5])?,
                    frame_count: cell_int(&r[6])?,
                    word_count: cell_int(&r[7])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }
        Ok(out)
    }

    pub fn scene_by_id(&self, scene_id: i64) -> Result<Option<HotSceneRow>, String> {
        let rows = self.db.query(
            "SELECT scene_id,start_ms,end_ms,lead_app,title,summary,frame_count,word_count \
             FROM hot_scenes WHERE scene_id=?1",
            &[Param::Integer(scene_id)],
        )?;
        let Some(r) = rows.first() else {
            return Ok(None);
        };
        Ok(Some(HotSceneRow {
            scene_id: cell_int(&r[0])?,
            start_ms: cell_int(&r[1])?,
            end_ms: cell_int(&r[2])?,
            lead_app: cell_text(&r[3])?,
            title: cell_text(&r[4])?,
            summary: cell_text(&r[5])?,
            frame_count: cell_int(&r[6])?,
            word_count: cell_int(&r[7])?,
        }))
    }

    pub fn notes(&self, scene_id: Option<i64>) -> Result<Vec<HotNoteRow>, String> {
        let mut out = Vec::new();
        let mut cursor = 0i64;
        loop {
            let rows = match scene_id {
                Some(sid) => self.db.query(
                    "SELECT id,scene_id,created_at_ms,text FROM hot_notes \
                     WHERE scene_id=?1 AND id>?2 ORDER BY id ASC LIMIT 500",
                    &[Param::Integer(sid), Param::Integer(cursor)],
                )?,
                None => self.db.query(
                    "SELECT id,scene_id,created_at_ms,text FROM hot_notes \
                     WHERE id>?1 ORDER BY id ASC LIMIT 500",
                    &[Param::Integer(cursor)],
                )?,
            };
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let id = cell_int(&r[0])?;
                cursor = id;
                out.push(HotNoteRow {
                    id,
                    scene_id: cell_int(&r[1])?,
                    created_at_ms: cell_int(&r[2])?,
                    text: cell_text(&r[3])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }
        out.sort_by_key(|n| (n.scene_id, n.id));
        Ok(out)
    }

    pub fn turns(&self, after_seq: i64) -> Result<Vec<HotTurnRow>, String> {
        let mut out = Vec::new();
        let mut cursor = after_seq;
        loop {
            let rows = self.db.query(
                "SELECT seq,ts_ms,role,text FROM hot_turns WHERE seq>?1 ORDER BY seq ASC LIMIT 500",
                &[Param::Integer(cursor)],
            )?;
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                let seq = cell_int(&r[0])?;
                cursor = seq;
                out.push(HotTurnRow {
                    seq,
                    ts_ms: cell_int(&r[1])?,
                    role: cell_text(&r[2])?,
                    text: cell_text(&r[3])?,
                });
            }
            if rows.len() < 500 {
                break;
            }
        }
        Ok(out)
    }

    pub fn audio_chunk_count(&self) -> Result<i64, String> {
        cell_int(
            &self
                .db
                .scalar("SELECT count(*) FROM hot_audio_chunks", &[])?,
        )
    }

    pub fn total_untainted_frames(&self) -> Result<i64, String> {
        cell_int(
            &self
                .db
                .scalar("SELECT count(*) FROM hot_frames WHERE tainted=0", &[])?,
        )
    }

    pub fn checkpoint(&self) -> Result<(), String> {
        let _ = self.db.query("PRAGMA wal_checkpoint(TRUNCATE)", &[])?;
        Ok(())
    }
}

/// Writes a `0600` PNG view file atomically inside the verified `0700` private views dir
/// `<onboard_root>/views/<session_uuid>/<filename>`.
pub fn export_view_png(
    onboard_root: &Path,
    session_uuid: &str,
    filename: &str,
    png_bytes: &[u8],
) -> Result<PathBuf, String> {
    validate_session_uuid(session_uuid)?;
    if filename.is_empty() || filename.contains(['/', '\\']) || filename == "." || filename == ".."
    {
        return Err("invalid_view_filename".into());
    }
    let root = ensure_private_dir(onboard_root)?;
    let views_dir = ensure_private_dir(&root.join("views"))?;
    let session_views = ensure_private_dir(&views_dir.join(session_uuid))?;
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce)?;
    let tmp = session_views.join(format!(
        ".tmp.{}.{}",
        std::process::id(),
        u64::from_ne_bytes(nonce)
    ));
    let dest = session_views.join(filename);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|_| "view_write_failed")?;
    let wrote = file.write_all(png_bytes).and_then(|()| file.sync_all());
    drop(file);
    if wrote.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("view_write_failed".into());
    }
    if fs::rename(&tmp, &dest).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("view_write_failed".into());
    }
    Ok(dest)
}

/// Removes all exported view PNGs for a specific session (or all sessions if `session_uuid` is `None`).
pub fn cleanup_views(onboard_root: &Path, session_uuid: Option<&str>) -> Result<(), String> {
    let root = super::canonical_parent_join(onboard_root)?;
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("onboard_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&root)?,
    }
    let views = root.join("views");
    match fs::symlink_metadata(&views) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("views_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&views)?,
    }
    match session_uuid {
        Some(uuid) => {
            validate_session_uuid(uuid)?;
            let dir = views.join(uuid);
            match fs::symlink_metadata(&dir) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("views_dir_unreadable".into()),
                Ok(_) => {
                    verify_private_dir(&dir)?;
                    fs::remove_dir_all(&dir).map_err(|_| "views_cleanup_failed")?;
                }
            }
        }
        None => {
            fs::remove_dir_all(&views).map_err(|_| "views_cleanup_failed")?;
        }
    }
    Ok(())
}

/// Cryptographically shreds a hot session in `< 50 ms`:
/// 1. Verifies `onboard_root` and `<session_uuid>` are private non-symlink `0700` dirs,
/// 2. Zero-overwrites, fsyncs, and unlinks `salt.bin` FIRST (failing closed if any step fails),
/// 3. Unlinks `hot.db`, `hot.db-wal`, `hot.db-shm`, `hot.db-journal` and removes `<session_uuid>`,
/// 4. Removes exported view PNGs for this session.
pub fn shred_hot_session(onboard_root: &Path, session_uuid: &str) -> Result<ShredReport, String> {
    let start = Instant::now();
    validate_session_uuid(session_uuid)?;
    let root = super::canonical_parent_join(onboard_root)?;
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ShredReport {
                session_uuid: session_uuid.to_owned(),
                elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                files_removed: 0,
            });
        }
        Err(_) => return Err("onboard_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&root)?,
    }

    let session_dir = root.join(session_uuid);
    let mut files_removed = 0usize;

    match fs::symlink_metadata(&session_dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("hot_session_dir_unreadable".into()),
        Ok(_) => {
            verify_private_dir(&session_dir)?;

            // Step 1: overwrite + fsync + unlink salt.bin FIRST (fail-closed O(1) crypto erasure).
            let salt_path = session_dir.join("salt.bin");
            match fs::symlink_metadata(&salt_path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("hot_shred_salt_unreadable".into()),
                Ok(_) => {
                    verify_private_file(&salt_path)?;
                    let mut zeros = Zeroizing::new([0u8; 32]);
                    let mut f = OpenOptions::new()
                        .write(true)
                        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                        .open(&salt_path)
                        .map_err(|_| "hot_shred_salt_open_failed")?;
                    f.write_all(&*zeros)
                        .and_then(|()| f.sync_all())
                        .map_err(|_| "hot_shred_salt_wipe_failed")?;
                    drop(f);
                    zeros.zeroize();
                    fs::remove_file(&salt_path).map_err(|_| "hot_shred_salt_unlink_failed")?;
                    files_removed += 1;
                }
            }

            // Step 2: unlink SQLCipher database and WAL sidecars.
            for name in ["hot.db", "hot.db-wal", "hot.db-shm", "hot.db-journal"] {
                let p = session_dir.join(name);
                match fs::remove_file(&p) {
                    Ok(()) => files_removed += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err("hot_shred_unlink_failed".into()),
                }
            }
            match fs::remove_dir_all(&session_dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("hot_shred_dir_remove_failed".into()),
            }
        }
    }

    // Step 3: wipe exported views for this session and fsync parent dir.
    cleanup_views(&root, Some(session_uuid))?;
    let _ = File::open(&root).and_then(|d| d.sync_all());

    Ok(ShredReport {
        session_uuid: session_uuid.to_owned(),
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        files_removed,
    })
}

/// Auto-shreds sessions past `hold_until_ms`, committed/discarded without hold, or orphaned > 24h,
/// and sweeps stale view PNGs older than 15 minutes.
pub fn sweep_expired_sessions(
    onboard_root: &Path,
    agents_key: &[u8; 32],
    now_ms: i64,
) -> Result<usize, String> {
    let root = super::canonical_parent_join(onboard_root)?;
    if !root.exists() {
        return Ok(0);
    }
    verify_private_dir(&root)?;
    let mut shredded = 0usize;
    for entry in fs::read_dir(&root).map_err(|_| "onboard_dir_unreadable")? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(uuid) = name.to_str() else { continue };
        if validate_session_uuid(uuid).is_err() {
            continue;
        }
        let should_shred = match HotStore::open(&root, agents_key, uuid, true) {
            Ok(store) => match store.meta() {
                Ok(meta) => {
                    if let Some(until) = meta.hold_until_ms {
                        now_ms >= until
                    } else if matches!(meta.status.as_str(), "committed" | "discarded" | "expired")
                    {
                        true
                    } else {
                        now_ms.saturating_sub(meta.created_at_ms) >= ORPHAN_TTL_MS
                    }
                }
                Err(_) => is_older_than(&entry.path(), ORPHAN_TTL_MS),
            },
            Err(_) => {
                // Missing salt.bin (partial shred) or corrupt orphan older than 24h.
                !entry.path().join("salt.bin").exists()
                    || is_older_than(&entry.path(), ORPHAN_TTL_MS)
            }
        };
        if should_shred && shred_hot_session(&root, uuid).is_ok() {
            shredded += 1;
        }
    }
    let _ = sweep_stale_views(&root, VIEW_TTL_SECS);
    Ok(shredded)
}

pub fn sweep_stale_views(onboard_root: &Path, max_age_secs: u64) -> Result<usize, String> {
    let root = super::canonical_parent_join(onboard_root)?;
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err("onboard_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&root)?,
    }
    let views = root.join("views");
    match fs::symlink_metadata(&views) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err("views_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&views)?,
    }
    let mut removed = 0usize;
    let now = SystemTime::now();
    let max_age = Duration::from_secs(max_age_secs);
    for entry in fs::read_dir(&views).map_err(|_| "views_dir_unreadable")? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let expired = meta
            .modified()
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age >= max_age);
        if expired {
            let ok = if meta.file_type().is_dir() {
                fs::remove_dir_all(&path).is_ok()
            } else {
                fs::remove_file(&path).is_ok()
            };
            if ok {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

fn is_older_than(path: &Path, ttl_ms: i64) -> bool {
    fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age.as_millis() as i64 >= ttl_ms)
}

fn cell_text(cell: &Cell) -> Result<String, String> {
    match cell {
        Cell::Text(s) => Ok(s.clone()),
        _ => Err("hot_column_type".into()),
    }
}

fn cell_int(cell: &Cell) -> Result<i64, String> {
    match cell {
        Cell::Integer(v) => Ok(*v),
        _ => Err("hot_column_type".into()),
    }
}

fn cell_opt_int(cell: &Cell) -> Result<Option<i64>, String> {
    match cell {
        Cell::Integer(v) => Ok(Some(*v)),
        Cell::Null => Ok(None),
        _ => Err("hot_column_type".into()),
    }
}
