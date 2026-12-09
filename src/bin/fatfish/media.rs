//! CLI media helpers for multi-ID `show --image` and 15-minute views TTL sweeping.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use fatfish::engine::{
    Error, MAX_SHOW_IMAGES, Paths, Reader, Reads, ShowImageItem, sweep_expired_views,
};
use serde::Serialize;
use serde_json::json;
use time::OffsetDateTime;

use super::{Cli, Fail, Ordered, ShowItem, copy, emit, local_offset, rows, say, show_item, shown};

/// Periodic sweep cadence inside long-lived `fatfish rpc` sessions.
const RPC_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

/// Best-effort 15-minute TTL sweep of `<cache>/views/` (no-op if the directory does not exist).
pub(super) fn sweep_views_best_effort(views_dir: &Path) {
    if std::fs::symlink_metadata(views_dir).is_ok() {
        let _ = sweep_expired_views(views_dir, SystemTime::now());
    }
}

/// Throttled views TTL sweeper for persistent `fatfish rpc` sessions.
pub(super) struct ViewSweeper {
    last_sweep: Instant,
}

impl ViewSweeper {
    pub(super) fn new() -> Self {
        Self {
            last_sweep: Instant::now(),
        }
    }

    /// Sweeps at most once per `RPC_SWEEP_INTERVAL` across normal RPC traffic.
    pub(super) fn maybe_sweep(&mut self, views_dir: &Path) {
        if self.last_sweep.elapsed() >= RPC_SWEEP_INTERVAL {
            self.sweep_now(views_dir);
        }
    }

    /// Sweeps immediately (called on view materialization in `fatfish rpc`).
    pub(super) fn sweep_now(&mut self, views_dir: &Path) {
        self.last_sweep = Instant::now();
        sweep_views_best_effort(views_dir);
    }
}

/// Handles `fatfish show --id ID [--id ID...] --image [--out PATH]`.
pub(super) fn show_images(
    cli: &Cli,
    ids: &[&str],
    paths: &Paths,
    reader: &impl Fn() -> Result<Reader, Error>,
) -> Result<u8, Fail> {
    if ids.len() > MAX_SHOW_IMAGES {
        return Err(Fail::Usage(format!(
            "--image accepts at most {MAX_SHOW_IMAGES} --id flags. See fatfish show --help"
        )));
    }
    if cli.args.has("--out") && ids.len() > 1 {
        return Err(Fail::Usage(
            "--out takes one --id. See fatfish show --help".into(),
        ));
    }
    let r = reader()?;
    let out = cli.args.one("--out").map(Path::new);
    let items = r.materialize_show_images(ids, &paths.views, out)?;
    let now = OffsetDateTime::now_utc();
    let mut had_missing = false;
    let mut printed_tty = 0usize;
    for item in items {
        match item {
            ShowImageItem::Materialized { mut hit, view } => {
                if cli.json {
                    #[derive(Serialize)]
                    struct ShowImage<'a> {
                        #[serde(flatten)]
                        item: ShowItem<'a>,
                        image_path: &'a Path,
                        mime_type: &'a str,
                        width: u32,
                        height: u32,
                    }
                    emit(ShowImage {
                        item: show_item(&hit),
                        image_path: &view.path,
                        mime_type: &view.mime_type,
                        width: view.width,
                        height: view.height,
                    })?;
                } else {
                    if printed_tty > 0 {
                        say("")?;
                    }
                    let block = rows::show_image(
                        &mut hit,
                        &shown(&view.path, false),
                        &view.mime_type,
                        view.width,
                        view.height,
                        now,
                        &local_offset,
                    );
                    say(&block)?;
                    printed_tty += 1;
                }
            }
            ShowImageItem::Missing { id, error } => {
                had_missing = true;
                if cli.json {
                    emit(Ordered(&[
                        ("v", json!(1)),
                        ("ok", json!(false)),
                        ("id", json!(id)),
                        ("code", json!(error.code)),
                        ("retryable", json!(error.retryable())),
                    ]))?;
                } else {
                    eprintln!("{id}: {}", copy::error(error.code));
                }
            }
        }
    }
    Ok(if had_missing { 1 } else { 0 })
}
