//! Sibling encrypted hot SQLCipher store (`<parent>/fatfish-onboard/<session-uuid>/hot.db`).
//!
//! Lives outside `fatfish/` and `fatfish/agents/` so `Journal::directory_bytes` stays untouched.
//! Keyed per-session via `DEK = HMAC-SHA256(agents_key, "fatfish/onboard/hot/v1" || uuid || salt)`
//! held in `Zeroizing<[u8; 32]>` and dropped immediately after keying SQLCipher.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::detector::{DHASH_BYTES, FrameSignature, LUMA_CELLS};
pub use super::views::{
    HOLD_24H_MS, ORPHAN_TTL_MS, ShredReport, VIEW_TTL_SECS, cleanup_views, export_view_png,
    shred_hot_session, sweep_expired_sessions, sweep_stale_views,
};
use super::{
    ensure_private_dir, is_keystroke_event, validate_session_uuid, validate_slug,
    verify_private_dir, verify_private_file,
};
use crate::engine::Paths;
use crate::storage::host::fill_random;
use crate::storage::{Cell, Connection, Param, VerifiedCipher};

const FRAME_COLS: &str = "seq,ts_ms,trigger,app,bundle,window_title,url,cursor_x,cursor_y,\
    dirty_rect_json,width,height,png_len,has_crop,ax_diff,tainted,user_pinned,agent_cited,\
    deictic_score,scene_id";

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
        png_len INTEGER NOT NULL,
        has_crop INTEGER NOT NULL CHECK(has_crop IN (0,1)),
        ax_diff TEXT NOT NULL,
        tainted INTEGER NOT NULL DEFAULT 0 CHECK(tainted IN (0,1)),
        user_pinned INTEGER NOT NULL DEFAULT 0 CHECK(user_pinned IN (0,1)),
        agent_cited INTEGER NOT NULL DEFAULT 0 CHECK(agent_cited IN (0,1)),
        deictic_score INTEGER NOT NULL DEFAULT 0,
        scene_id INTEGER,
        tiled_dhash BLOB NOT NULL CHECK(length(tiled_dhash)=512),
        luma_means BLOB NOT NULL CHECK(length(luma_means)=4608)
    ) STRICT",
    "CREATE TABLE hot_frame_px (
        seq INTEGER PRIMARY KEY,
        png_bytes BLOB NOT NULL,
        crop_png_bytes BLOB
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

        let store = Self {
            db,
            session_dir,
            session_uuid: meta.session_uuid.clone(),
        };
        store.with_write_txn(|| {
            for stmt in HOT_SCHEMA {
                store.db.execute(stmt, &[])?;
            }
            let hold = meta.hold_until_ms.map_or(Param::Null, Param::Integer);
            let stopped = meta.stopped_at_ms.map_or(Param::Null, Param::Integer);
            store.db.execute(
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
        })?;
        Ok(store)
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
        let dek = derive_hot_dek(agents_key, session_uuid, &salt);
        drop(salt);
        let mut db = cipher.open_hot(&db_path, dek.as_ref(), readonly)?;
        if !has_hot_frame_px(&db)? {
            if readonly {
                drop(db);
                let rw = cipher.open_hot(&db_path, dek.as_ref(), false)?;
                migrate_v1_to_v2(&rw)?;
                drop(rw);
                db = cipher.open_hot(&db_path, dek.as_ref(), true)?;
            } else {
                migrate_v1_to_v2(&db)?;
            }
        }
        drop(dek);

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
        let mut best: Option<(i64, String, Option<Self>)> = None;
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
                let better = match &best {
                    None => true,
                    Some((best_ts, best_uuid, _)) => {
                        meta.created_at_ms > *best_ts
                            || (meta.created_at_ms == *best_ts && uuid < best_uuid.as_str())
                    }
                };
                if better {
                    best = Some((
                        meta.created_at_ms,
                        uuid.to_owned(),
                        readonly.then_some(store),
                    ));
                }
            }
        }
        let Some((_, uuid, cached)) = best else {
            return Err("session_not_found".into());
        };
        match cached {
            Some(store) => Ok(store),
            None => Self::open(&root, agents_key, &uuid, false),
        }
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
        with_write_txn_conn(&self.db, f)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn write_batch<T>(
        &self,
        f: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        self.with_write_txn(f)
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

    fn page_by_key<T>(
        &self,
        mut cursor: i64,
        mut fetch: impl FnMut(i64) -> Result<Vec<Vec<Cell>>, String>,
        mut parse: impl FnMut(&[Cell]) -> Result<(i64, T), String>,
    ) -> Result<(Vec<T>, i64), String> {
        const PAGE_SIZE: usize = 500;
        let mut out = Vec::new();
        loop {
            let rows = fetch(cursor)?;
            let n = rows.len();
            if n == 0 {
                break;
            }
            for r in &rows {
                let (key, item) = parse(r)?;
                cursor = key;
                out.push(item);
            }
            if n < PAGE_SIZE {
                break;
            }
        }
        Ok((out, cursor))
    }

    fn next_poll_seq(&self) -> Result<i64, String> {
        cell_int(&self.db.scalar(
            "UPDATE meta SET poll_counter=poll_counter+1 WHERE singleton=1 RETURNING poll_counter",
            &[],
        )?)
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
            let seq = cell_int(&self.db.scalar(
                "INSERT INTO hot_frames(poll_seq,ts_ms,trigger,app,bundle,window_title,url,cursor_x,cursor_y,dirty_rect_json,width,height,png_len,has_crop,ax_diff,user_pinned,tiled_dhash,luma_means) \
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18) RETURNING seq",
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
                    Param::Integer(frame.png_bytes.len() as i64),
                    Param::Integer(i64::from(frame.crop_png_bytes.is_some())),
                    Param::Text(frame.ax_diff),
                    Param::Integer(i64::from(frame.user_pinned)),
                    Param::Blob(&dhash),
                    Param::Blob(&frame.signature.luma_means),
                ],
            )?)?;
            self.db.execute(
                "INSERT INTO hot_frame_px(seq,png_bytes,crop_png_bytes) VALUES(?1,?2,?3)",
                &[Param::Integer(seq), Param::Blob(frame.png_bytes), crop],
            )?;
            Ok(seq)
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
            cell_int(&self.db.scalar(
                "INSERT INTO hot_events(poll_seq,ts_ms,kind,app,bundle,window_title,url,x,y,detail_json) \
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) RETURNING seq",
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
            )?)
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
            cell_int(&self.db.scalar(
                "INSERT INTO hot_transcript_words(poll_seq,start_ms,end_ms,word,confidence,pass) \
                 VALUES(?1,?2,?3,?4,?5,?6) RETURNING seq",
                &[
                    Param::Integer(poll_seq),
                    Param::Integer(start_ms),
                    Param::Integer(end_ms),
                    Param::Text(word),
                    Param::Integer(confidence_bp.clamp(0, 10_000)),
                    Param::Integer(pass),
                ],
            )?)
        })
    }

    pub fn insert_audio_chunk(
        &self,
        start_ms: i64,
        end_ms: i64,
        sample_rate: i64,
        pcm_i16_le: &[u8],
    ) -> Result<i64, String> {
        cell_int(&self.db.scalar(
            "INSERT INTO hot_audio_chunks(start_ms,end_ms,sample_rate,pcm_i16_le) \
             VALUES(?1,?2,?3,?4) RETURNING seq",
            &[
                Param::Integer(start_ms),
                Param::Integer(end_ms),
                Param::Integer(sample_rate),
                Param::Blob(pcm_i16_le),
            ],
        )?)
    }

    pub fn insert_note(
        &self,
        scene_id: i64,
        created_at_ms: i64,
        text: &str,
    ) -> Result<i64, String> {
        cell_int(&self.db.scalar(
            "INSERT INTO hot_notes(scene_id,created_at_ms,text) VALUES(?1,?2,?3) RETURNING id",
            &[
                Param::Integer(scene_id),
                Param::Integer(created_at_ms),
                Param::Text(text),
            ],
        )?)
    }

    pub fn insert_turn(&self, ts_ms: i64, role: &str, text: &str) -> Result<i64, String> {
        self.with_write_txn(|| {
            let poll_seq = self.next_poll_seq()?;
            cell_int(&self.db.scalar(
                "INSERT INTO hot_turns(poll_seq,ts_ms,role,text) VALUES(?1,?2,?3,?4) RETURNING seq",
                &[
                    Param::Integer(poll_seq),
                    Param::Integer(ts_ms),
                    Param::Text(role),
                    Param::Text(text),
                ],
            )?)
        })
    }

    /// Retroactively marks any already-committed rows in `[t0_ms, t1_ms]` tainted and scrubs
    /// sensitive blobs/text in-place (`secure_delete=ON` overwrites freed pages).
    pub fn taint_range(&self, t0_ms: i64, t1_ms: i64) -> Result<(), String> {
        self.with_write_txn(|| {
            self.db.execute(
                "DELETE FROM hot_frame_px WHERE seq IN \
                 (SELECT seq FROM hot_frames WHERE ts_ms>=?1 AND ts_ms<=?2)",
                &[Param::Integer(t0_ms), Param::Integer(t1_ms)],
            )?;
            self.db.execute(
                "UPDATE hot_frames SET tainted=1, png_len=0, has_crop=0, ax_diff='', window_title='', url='' \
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
        })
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
            "UPDATE hot_frames SET scene_id=?1, deictic_score=?2 \
             WHERE seq=?3 AND (scene_id IS NOT ?1 OR deictic_score<>?2)",
            &[sc, Param::Integer(bp), Param::Integer(seq)],
        )
    }

    fn write_scenes_inner(&self, scenes: &[HotSceneRow]) -> Result<(), String> {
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
    }

    pub fn replace_scenes(&self, scenes: &[HotSceneRow]) -> Result<(), String> {
        self.with_write_txn(|| self.write_scenes_inner(scenes))
    }

    /// Atomically replaces scenes and updates only frames whose `scene_id` or `deictic_score`
    /// actually changed, returning the number of updated frame rows.
    pub fn apply_segmentation(
        &self,
        scenes: &[HotSceneRow],
        rows: &[(i64, Option<i64>, f64)],
    ) -> Result<usize, String> {
        self.with_write_txn(|| {
            self.write_scenes_inner(scenes)?;
            let mut updated = 0usize;
            for &(seq, scene_id, deictic_score) in rows {
                let sc = scene_id.map_or(Param::Null, Param::Integer);
                let bp = (deictic_score.clamp(0.0, 1.0) * 10_000.0).round() as i64;
                let changed = self.db.query(
                    "UPDATE hot_frames SET scene_id=?1, deictic_score=?2 \
                     WHERE seq=?3 AND (scene_id IS NOT ?1 OR deictic_score<>?2) RETURNING seq",
                    &[sc, Param::Integer(bp), Param::Integer(seq)],
                )?;
                updated += changed.len();
            }
            Ok(updated)
        })
    }

    /// Lists all untainted frame metadata (paginated past SQLite Connection's 1000-row query cap).
    pub fn frames(
        &self,
        scene_id: Option<i64>,
        after_seq: i64,
    ) -> Result<Vec<HotFrameRow>, String> {
        let sql = match scene_id {
            Some(_) => format!(
                "SELECT {FRAME_COLS} FROM hot_frames \
                 WHERE tainted=0 AND scene_id=?1 AND seq>?2 ORDER BY seq ASC LIMIT 500"
            ),
            None => format!(
                "SELECT {FRAME_COLS} FROM hot_frames \
                 WHERE tainted=0 AND seq>?1 ORDER BY seq ASC LIMIT 500"
            ),
        };
        let (out, _) = self.page_by_key(
            after_seq,
            |cursor| match scene_id {
                Some(sid) => self
                    .db
                    .query(&sql, &[Param::Integer(sid), Param::Integer(cursor)]),
                None => self.db.query(&sql, &[Param::Integer(cursor)]),
            },
            |r| {
                let row = parse_frame_row(r)?;
                Ok((row.seq, row))
            },
        )?;
        Ok(out)
    }

    pub fn frame_signatures(&self) -> Result<Vec<(i64, FrameSignature)>, String> {
        let (out, _) = self.page_by_key(
            0,
            |cursor| {
                self.db.query(
                    "SELECT seq,tiled_dhash,luma_means FROM hot_frames \
                     WHERE tainted=0 AND seq>?1 ORDER BY seq ASC LIMIT 500",
                    &[Param::Integer(cursor)],
                )
            },
            |r| {
                let seq = cell_int(&r[0])?;
                let Cell::Blob(dhash) = &r[1] else {
                    return Err("invalid_dhash_blob".into());
                };
                let Cell::Blob(luma) = &r[2] else {
                    return Err("invalid_luma_blob".into());
                };
                if dhash.len() != DHASH_BYTES || luma.len() != LUMA_CELLS {
                    return Err("invalid_signature_bytes".into());
                }
                Ok((seq, (seq, FrameSignature::from_bytes(dhash, luma)?)))
            },
        )?;
        Ok(out)
    }

    pub fn frame_by_seq(&self, seq: i64) -> Result<Option<HotFrameRow>, String> {
        let sql = format!("SELECT {FRAME_COLS} FROM hot_frames WHERE seq=?1 AND tainted=0");
        let rows = self.db.query(&sql, &[Param::Integer(seq)])?;
        rows.first().map(|r| parse_frame_row(r)).transpose()
    }

    /// Reads encrypted PNG bytes (or crop PNG bytes if `crop == true`) into `Zeroizing`.
    pub fn frame_png(&self, seq: i64, crop: bool) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let sql = if crop {
            "SELECT p.crop_png_bytes FROM hot_frame_px p \
             JOIN hot_frames f ON f.seq=p.seq WHERE p.seq=?1 AND f.tainted=0"
        } else {
            "SELECT p.png_bytes FROM hot_frame_px p \
             JOIN hot_frames f ON f.seq=p.seq WHERE p.seq=?1 AND f.tainted=0"
        };
        match self.db.scalar(sql, &[Param::Integer(seq)])? {
            Cell::Blob(bytes) if !bytes.is_empty() => Ok(Some(Zeroizing::new(bytes))),
            Cell::Blob(_) | Cell::Null => Ok(None),
            _ => Err("invalid_frame_blob".into()),
        }
    }

    pub fn events(&self, after_seq: i64) -> Result<Vec<HotEventRow>, String> {
        let (out, _) = self.page_by_key(
            after_seq,
            |cursor| {
                self.db.query(
                    "SELECT seq,ts_ms,kind,app,bundle,window_title,url,x,y,detail_json \
                     FROM hot_events WHERE seq>?1 ORDER BY seq ASC LIMIT 500",
                    &[Param::Integer(cursor)],
                )
            },
            |r| {
                let row = parse_event_row(r)?;
                Ok((row.seq, row))
            },
        )?;
        Ok(out)
    }

    pub fn transcript_words(&self, after_seq: i64) -> Result<Vec<HotWordRow>, String> {
        let (mut out, _) = self.page_by_key(
            after_seq,
            |cursor| {
                self.db.query(
                    "SELECT seq,start_ms,end_ms,word,confidence,pass \
                     FROM hot_transcript_words WHERE seq>?1 ORDER BY seq ASC LIMIT 500",
                    &[Param::Integer(cursor)],
                )
            },
            |r| {
                let row = parse_word_row(r)?;
                Ok((row.seq, row))
            },
        )?;
        out.sort_by_key(|w| (w.start_ms, w.seq));
        Ok(out)
    }

    pub fn poll_since(&self, after_poll_seq: i64) -> Result<PollDelta, String> {
        self.with_read_txn(|| self.poll_since_inner(after_poll_seq))
    }

    fn poll_since_inner(&self, after_poll_seq: i64) -> Result<PollDelta, String> {
        let frame_sql = format!(
            "SELECT {FRAME_COLS},poll_seq FROM hot_frames \
             WHERE tainted=0 AND poll_seq>?1 ORDER BY poll_seq ASC LIMIT 500"
        );
        let (frames, f_latest) = self.page_by_key(
            after_poll_seq,
            |c| self.db.query(&frame_sql, &[Param::Integer(c)]),
            |r| Ok((cell_int(&r[20])?, parse_frame_row(&r[..20])?)),
        )?;
        let (events, e_latest) = self.page_by_key(
            after_poll_seq,
            |c| {
                self.db.query(
                    "SELECT seq,ts_ms,kind,app,bundle,window_title,url,x,y,detail_json,poll_seq \
                     FROM hot_events WHERE poll_seq>?1 ORDER BY poll_seq ASC LIMIT 500",
                    &[Param::Integer(c)],
                )
            },
            |r| Ok((cell_int(&r[10])?, parse_event_row(&r[..10])?)),
        )?;
        let (mut words, w_latest) = self.page_by_key(
            after_poll_seq,
            |c| {
                self.db.query(
                    "SELECT seq,start_ms,end_ms,word,confidence,pass,poll_seq \
                     FROM hot_transcript_words WHERE poll_seq>?1 ORDER BY poll_seq ASC LIMIT 500",
                    &[Param::Integer(c)],
                )
            },
            |r| Ok((cell_int(&r[6])?, parse_word_row(&r[..6])?)),
        )?;
        words.sort_by_key(|w| (w.start_ms, w.seq));
        let (turns, t_latest) = self.page_by_key(
            after_poll_seq,
            |c| {
                self.db.query(
                    "SELECT seq,ts_ms,role,text,poll_seq \
                     FROM hot_turns WHERE poll_seq>?1 ORDER BY poll_seq ASC LIMIT 500",
                    &[Param::Integer(c)],
                )
            },
            |r| Ok((cell_int(&r[4])?, parse_turn_row(&r[..4])?)),
        )?;
        let latest = after_poll_seq
            .max(f_latest)
            .max(e_latest)
            .max(w_latest)
            .max(t_latest);
        Ok((frames, events, words, turns, latest))
    }

    pub fn scenes(&self) -> Result<Vec<HotSceneRow>, String> {
        let (out, _) = self.page_by_key(
            0,
            |cursor| {
                self.db.query(
                    "SELECT scene_id,start_ms,end_ms,lead_app,title,summary,frame_count,word_count \
                     FROM hot_scenes WHERE scene_id>?1 ORDER BY scene_id ASC LIMIT 500",
                    &[Param::Integer(cursor)],
                )
            },
            |r| {
                let row = parse_scene_row(r)?;
                Ok((row.scene_id, row))
            },
        )?;
        Ok(out)
    }

    pub fn scene_by_id(&self, scene_id: i64) -> Result<Option<HotSceneRow>, String> {
        let rows = self.db.query(
            "SELECT scene_id,start_ms,end_ms,lead_app,title,summary,frame_count,word_count \
             FROM hot_scenes WHERE scene_id=?1",
            &[Param::Integer(scene_id)],
        )?;
        rows.first().map(|r| parse_scene_row(r)).transpose()
    }

    pub fn notes(&self, scene_id: Option<i64>) -> Result<Vec<HotNoteRow>, String> {
        let (mut out, _) = self.page_by_key(
            0,
            |cursor| match scene_id {
                Some(sid) => self.db.query(
                    "SELECT id,scene_id,created_at_ms,text FROM hot_notes \
                     WHERE scene_id=?1 AND id>?2 ORDER BY id ASC LIMIT 500",
                    &[Param::Integer(sid), Param::Integer(cursor)],
                ),
                None => self.db.query(
                    "SELECT id,scene_id,created_at_ms,text FROM hot_notes \
                     WHERE id>?1 ORDER BY id ASC LIMIT 500",
                    &[Param::Integer(cursor)],
                ),
            },
            |r| {
                let id = cell_int(&r[0])?;
                Ok((
                    id,
                    HotNoteRow {
                        id,
                        scene_id: cell_int(&r[1])?,
                        created_at_ms: cell_int(&r[2])?,
                        text: cell_text(&r[3])?,
                    },
                ))
            },
        )?;
        out.sort_by_key(|n| (n.scene_id, n.id));
        Ok(out)
    }

    pub fn turns(&self, after_seq: i64) -> Result<Vec<HotTurnRow>, String> {
        let (out, _) = self.page_by_key(
            after_seq,
            |cursor| {
                self.db.query(
                    "SELECT seq,ts_ms,role,text FROM hot_turns WHERE seq>?1 ORDER BY seq ASC LIMIT 500",
                    &[Param::Integer(cursor)],
                )
            },
            |r| {
                let row = parse_turn_row(r)?;
                Ok((row.seq, row))
            },
        )?;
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

fn with_write_txn_conn<T>(
    db: &Connection,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if !db.is_autocommit() {
        return f();
    }
    db.execute("BEGIN IMMEDIATE", &[])?;
    match f() {
        Ok(v) => {
            db.execute("COMMIT", &[])?;
            Ok(v)
        }
        Err(e) => {
            let _ = db.execute("ROLLBACK", &[]);
            Err(e)
        }
    }
}

fn has_hot_frame_px(db: &Connection) -> Result<bool, String> {
    Ok(db.scalar(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name='hot_frame_px'",
        &[],
    )? == Cell::Integer(1))
}

fn migrate_v1_to_v2(db: &Connection) -> Result<(), String> {
    with_write_txn_conn(db, || {
        if has_hot_frame_px(db)? {
            return Ok(());
        }
        db.execute(
            "CREATE TABLE hot_frame_px (
                seq INTEGER PRIMARY KEY,
                png_bytes BLOB NOT NULL,
                crop_png_bytes BLOB
            ) STRICT",
            &[],
        )?;
        db.execute(
            "INSERT INTO hot_frame_px(seq, png_bytes, crop_png_bytes) \
             SELECT seq, png_bytes, crop_png_bytes FROM hot_frames WHERE tainted=0",
            &[],
        )?;
        db.execute(
            "ALTER TABLE hot_frames ADD COLUMN png_len INTEGER NOT NULL DEFAULT 0",
            &[],
        )?;
        db.execute(
            "ALTER TABLE hot_frames ADD COLUMN has_crop INTEGER NOT NULL DEFAULT 0 CHECK(has_crop IN (0,1))",
            &[],
        )?;
        db.execute(
            "UPDATE hot_frames SET \
                png_len = CASE WHEN tainted=0 THEN length(png_bytes) ELSE 0 END, \
                has_crop = CASE WHEN tainted=0 AND crop_png_bytes IS NOT NULL THEN 1 ELSE 0 END",
            &[],
        )?;
        db.execute("ALTER TABLE hot_frames DROP COLUMN png_bytes", &[])?;
        db.execute("ALTER TABLE hot_frames DROP COLUMN crop_png_bytes", &[])?;
        Ok(())
    })
}

fn parse_frame_row(r: &[Cell]) -> Result<HotFrameRow, String> {
    Ok(HotFrameRow {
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
    })
}

fn parse_event_row(r: &[Cell]) -> Result<HotEventRow, String> {
    Ok(HotEventRow {
        seq: cell_int(&r[0])?,
        ts_ms: cell_int(&r[1])?,
        kind: cell_text(&r[2])?,
        app: cell_text(&r[3])?,
        bundle: cell_text(&r[4])?,
        window_title: cell_text(&r[5])?,
        url: cell_text(&r[6])?,
        x: cell_opt_int(&r[7])?.map(|v| v as i32),
        y: cell_opt_int(&r[8])?.map(|v| v as i32),
        detail_json: cell_text(&r[9])?,
    })
}

fn parse_word_row(r: &[Cell]) -> Result<HotWordRow, String> {
    Ok(HotWordRow {
        seq: cell_int(&r[0])?,
        start_ms: cell_int(&r[1])?,
        end_ms: cell_int(&r[2])?,
        word: cell_text(&r[3])?,
        confidence: cell_int(&r[4])? as f64 / 10_000.0,
        pass: cell_int(&r[5])?,
    })
}

fn parse_scene_row(r: &[Cell]) -> Result<HotSceneRow, String> {
    Ok(HotSceneRow {
        scene_id: cell_int(&r[0])?,
        start_ms: cell_int(&r[1])?,
        end_ms: cell_int(&r[2])?,
        lead_app: cell_text(&r[3])?,
        title: cell_text(&r[4])?,
        summary: cell_text(&r[5])?,
        frame_count: cell_int(&r[6])?,
        word_count: cell_int(&r[7])?,
    })
}

fn parse_turn_row(r: &[Cell]) -> Result<HotTurnRow, String> {
    Ok(HotTurnRow {
        seq: cell_int(&r[0])?,
        ts_ms: cell_int(&r[1])?,
        role: cell_text(&r[2])?,
        text: cell_text(&r[3])?,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onboard::detector::compute_signature;
    use crate::onboard::segment::segment_and_align;

    const HOT_SCHEMA_V1: &[&str] = &[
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

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "fatfish-hot-t31-{tag}-{}-{nanos}",
            std::process::id(),
        ));
        let _ = fs::remove_dir_all(&dir);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .unwrap();
        dir
    }

    fn sample_meta(uuid: &str, slug: &str, created_at_ms: i64) -> HotMeta {
        HotMeta {
            session_uuid: uuid.to_owned(),
            slug: slug.to_owned(),
            mode: "synthetic".to_owned(),
            status: "recording".to_owned(),
            created_at_ms,
            hold_until_ms: None,
            repo_root: "/tmp/synthetic".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        }
    }

    fn build_v1_store(root: &Path, key: &[u8; 32], uuid: &str, slug: &str) -> FrameSignature {
        let session_dir = root.join(uuid);
        DirBuilder::new().mode(0o700).create(&session_dir).unwrap();
        let salt = [0x42u8; 32];
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(session_dir.join("salt.bin"))
            .unwrap()
            .write_all(&salt)
            .unwrap();
        let db_path = session_dir.join("hot.db");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&db_path)
            .unwrap();

        let cipher = VerifiedCipher::linked().unwrap();
        let dek = derive_hot_dek(key, uuid, &salt);
        let db = cipher.open_hot(&db_path, dek.as_ref(), false).unwrap();
        let sig = compute_signature(&vec![0x55u8; 32 * 32 * 4], 32, 32);
        let dhash = sig.dhash_to_bytes();

        with_write_txn_conn(&db, || {
            for stmt in HOT_SCHEMA_V1 {
                db.execute(stmt, &[])?;
            }
            db.execute(
                "INSERT INTO meta(singleton,session_uuid,slug,mode,status,created_at_ms,repo_root,initial_guess_json,draft_brief_md,poll_counter) \
                 VALUES(1,?1,?2,'synthetic','recording',1000,'/tmp','{}','',3)",
                &[Param::Text(uuid), Param::Text(slug)],
            )?;
            // Frame 1: untainted with crop.
            db.execute(
                "INSERT INTO hot_frames(poll_seq,ts_ms,trigger,app,bundle,window_title,url,dirty_rect_json,width,height,png_bytes,crop_png_bytes,tiled_dhash,luma_means,ax_diff,tainted) \
                 VALUES(1,1000,'click','Code','com.microsoft.VSCode','main.rs','','{}',100,80,?1,?2,?3,?4,'btn',0)",
                &[
                    Param::Blob(b"v1-png-one"),
                    Param::Blob(b"v1-crop-one"),
                    Param::Blob(&dhash),
                    Param::Blob(&sig.luma_means),
                ],
            )?;
            // Frame 2: untainted without crop.
            db.execute(
                "INSERT INTO hot_frames(poll_seq,ts_ms,trigger,app,bundle,window_title,url,dirty_rect_json,width,height,png_bytes,crop_png_bytes,tiled_dhash,luma_means,ax_diff,tainted) \
                 VALUES(2,2000,'visual','Code','com.microsoft.VSCode','lib.rs','','{}',100,80,?1,NULL,?2,?3,'',0)",
                &[
                    Param::Blob(b"v1-png-two-longer"),
                    Param::Blob(&dhash),
                    Param::Blob(&sig.luma_means),
                ],
            )?;
            // Frame 3: tainted.
            db.execute(
                "INSERT INTO hot_frames(poll_seq,ts_ms,trigger,app,bundle,window_title,url,dirty_rect_json,width,height,png_bytes,crop_png_bytes,tiled_dhash,luma_means,ax_diff,tainted) \
                 VALUES(3,3000,'visual','1Password','com.1password','','','{}',100,80,X'',NULL,?1,?2,'',1)",
                &[Param::Blob(&dhash), Param::Blob(&sig.luma_means)],
            )?;
            Ok(())
        })
        .unwrap();
        sig
    }

    #[test]
    fn migrates_v1_schema_on_readonly_and_readwrite_open() {
        let root = temp_root("migrate");
        let key = [0x11u8; 32];

        // Case 1: read-only open triggers one-time rw migration then reopens read-only.
        let uuid_ro = "11111111-1111-4111-8111-111111111111";
        build_v1_store(&root, &key, uuid_ro, "v1-ro");
        let store_ro = HotStore::open(&root, &key, uuid_ro, true).unwrap();
        assert!(has_hot_frame_px(&store_ro.db).unwrap());
        let frames = store_ro.frames(None, 0).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].png_len, b"v1-png-one".len());
        assert!(frames[0].has_crop);
        assert_eq!(frames[1].png_len, b"v1-png-two-longer".len());
        assert!(!frames[1].has_crop);
        assert_eq!(
            store_ro
                .frame_png(frames[0].seq, false)
                .unwrap()
                .as_deref()
                .map(Vec::as_slice),
            Some(&b"v1-png-one"[..])
        );
        assert_eq!(
            store_ro
                .frame_png(frames[0].seq, true)
                .unwrap()
                .as_deref()
                .map(Vec::as_slice),
            Some(&b"v1-crop-one"[..])
        );
        assert_eq!(
            store_ro
                .frame_png(frames[1].seq, false)
                .unwrap()
                .as_deref()
                .map(Vec::as_slice),
            Some(&b"v1-png-two-longer"[..])
        );
        assert!(store_ro.frame_png(frames[1].seq, true).unwrap().is_none());
        // Tainted frame 3 must not appear in hot_frame_px or frame_png.
        assert!(store_ro.frame_png(3, false).unwrap().is_none());
        assert_eq!(
            store_ro
                .db
                .scalar("SELECT count(*) FROM hot_frame_px", &[])
                .unwrap(),
            Cell::Integer(2)
        );
        // Must still be read-only after reopening.
        assert!(store_ro.update_status("stopped").is_err());

        // Case 2: read-write open migrates directly and supports subsequent writes.
        let uuid_rw = "22222222-2222-4222-8222-222222222222";
        let sig = build_v1_store(&root, &key, uuid_rw, "v1-rw");
        let store_rw = HotStore::open(&root, &key, uuid_rw, false).unwrap();
        assert!(has_hot_frame_px(&store_rw.db).unwrap());
        let seq4 = store_rw
            .insert_frame(&HotFrameInsert {
                ts_ms: 4000,
                trigger: "visual",
                app: "Code",
                bundle: "com.microsoft.VSCode",
                window_title: "new.rs",
                url: "",
                cursor_x: None,
                cursor_y: None,
                dirty_rect_json: "{}",
                width: 32,
                height: 32,
                png_bytes: b"v2-after-migrate",
                crop_png_bytes: None,
                signature: &sig,
                ax_diff: "",
                user_pinned: false,
            })
            .unwrap();
        assert_eq!(
            store_rw
                .frame_png(seq4, false)
                .unwrap()
                .as_deref()
                .map(Vec::as_slice),
            Some(&b"v2-after-migrate"[..])
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn segmentation_wal_stays_under_2mib_and_second_run_updates_zero_frames() {
        let root = temp_root("wal");
        let key = [0x22u8; 32];
        let uuid = "33333333-3333-4333-8333-333333333333";
        let store = HotStore::create(&root, &key, &sample_meta(uuid, "wal-bench", 1000)).unwrap();

        // Insert 40 frames with 300 KiB incompressible-looking deterministic blobs (~12 MiB total).
        let mut blob = vec![0u8; 300 * 1024];
        let mut rng = 0x9e37_79b9_7f4a_7c15u64;
        for chunk in blob.chunks_exact_mut(8) {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            chunk.copy_from_slice(&rng.to_le_bytes());
        }
        let sig = compute_signature(&vec![0x77u8; 32 * 32 * 4], 32, 32);
        store
            .write_batch(|| {
                for i in 0..40i64 {
                    // Vary first byte so each blob is distinct.
                    blob[0] = i as u8;
                    store.insert_frame(&HotFrameInsert {
                        ts_ms: 10_000 + i * 2_000,
                        trigger: if i % 5 == 0 { "click" } else { "visual" },
                        app: if i < 20 { "Code" } else { "Terminal" },
                        bundle: if i < 20 {
                            "com.microsoft.VSCode"
                        } else {
                            "com.apple.Terminal"
                        },
                        window_title: "work",
                        url: "",
                        cursor_x: Some(100),
                        cursor_y: Some(200),
                        dirty_rect_json: "{}",
                        width: 1568,
                        height: 980,
                        png_bytes: &blob,
                        crop_png_bytes: None,
                        signature: &sig,
                        ax_diff: "",
                        user_pinned: false,
                    })?;
                }
                Ok(())
            })
            .unwrap();
        store
            .insert_transcript_word(11_000, 11_400, "look", 9500, 1)
            .unwrap();
        store
            .insert_transcript_word(11_450, 11_900, "at", 9500, 1)
            .unwrap();
        store
            .insert_transcript_word(11_950, 12_300, "this", 9500, 1)
            .unwrap();

        store.checkpoint().unwrap();

        // First segmentation writes scene_id + deictic_score without rewriting PNG blobs.
        let first = segment_and_align(&store).unwrap();
        assert!(!first.scenes.is_empty());

        let wal_path = store.session_dir().join("hot.db-wal");
        let wal_len = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert!(
            wal_len < 2 * 1024 * 1024,
            "hot.db-wal after segment_and_align was {wal_len} bytes (expected < 2 MiB)"
        );

        // Attach a temporary trigger to prove the second run issues zero frame row updates.
        store
            .db
            .execute("CREATE TEMP TABLE frame_update_log(seq INTEGER)", &[])
            .unwrap();
        store
            .db
            .execute(
                "CREATE TEMP TRIGGER log_frame_updates AFTER UPDATE ON hot_frames \
                 BEGIN INSERT INTO frame_update_log(seq) VALUES(NEW.seq); END",
                &[],
            )
            .unwrap();

        let second = segment_and_align(&store).unwrap();
        assert_eq!(second.scenes.len(), first.scenes.len());
        let updates = store
            .db
            .scalar("SELECT count(*) FROM frame_update_log", &[])
            .unwrap();
        assert_eq!(
            updates,
            Cell::Integer(0),
            "second segment_and_align must issue zero hot_frames updates"
        );

        // Verify taint_range deletes hot_frame_px rows and clears png_len/has_crop.
        store.taint_range(10_000, 14_000).unwrap();
        assert_eq!(
            store
                .db
                .scalar(
                    "SELECT count(*) FROM hot_frame_px WHERE seq IN (SELECT seq FROM hot_frames WHERE tainted=1)",
                    &[]
                )
                .unwrap(),
            Cell::Integer(0)
        );
        assert!(store.frame_png(1, false).unwrap().is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn find_by_slug_reuses_readonly_store_and_picks_latest() {
        let root = temp_root("slug");
        let key = [0x33u8; 32];
        let older = "44444444-4444-4444-8444-444444444444";
        let newer = "55555555-5555-4555-8555-555555555555";
        let _s1 = HotStore::create(&root, &key, &sample_meta(older, "demo-slug", 1000)).unwrap();
        let _s2 = HotStore::create(&root, &key, &sample_meta(newer, "demo-slug", 2000)).unwrap();

        let ro = HotStore::find_by_slug(&root, &key, "demo-slug", true).unwrap();
        assert_eq!(ro.session_uuid(), newer);
        assert!(ro.update_status("stopped").is_err());

        let rw = HotStore::find_by_slug(&root, &key, "demo-slug", false).unwrap();
        assert_eq!(rw.session_uuid(), newer);
        rw.update_status("stopped").unwrap();
        assert_eq!(rw.meta().unwrap().status, "stopped");

        let _ = fs::remove_dir_all(&root);
    }
}
