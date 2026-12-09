//! Multimodal recall media materialization helpers for `context --with-images` and multi-ID
//! `show --image`.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use crate::journal::Record;

use super::context::{PackOutcome, PackedContext};
use super::{Error, Hit, MaterializedImage, Reads};

/// Default number of images materialized by `fatfish context --with-images`.
pub const DEFAULT_CONTEXT_MAX_IMAGES: usize = 3;
/// Maximum number of images materialized by `fatfish context --with-images --max-images N`.
pub const MAX_CONTEXT_IMAGES: usize = 8;
/// Maximum number of `--id` flags accepted by `fatfish show --image`.
pub const MAX_SHOW_IMAGES: usize = 8;

/// Per-ID outcome of [`Reads::materialize_show_images`].
pub enum ShowImageItem {
    Materialized { hit: Hit, view: MaterializedImage },
    Missing { id: String, error: Error },
}

/// Computes the exact byte length (including leading `\n` separator) of the indented
/// `  image: <abs_path> (<w>x<h>, <mime>)` line for every candidate in `records` that carries a
/// live retained image, using envelope metadata only (zero disk I/O).
pub(super) fn context_image_line_costs<'a>(
    views_dir: &Path,
    records: &'a [Record],
) -> HashMap<&'a str, usize> {
    let Ok(abs_views) = std::path::absolute(views_dir) else {
        return HashMap::new();
    };
    let mut costs = HashMap::new();
    for record in records {
        if record.image_availability != "retained" {
            continue;
        }
        let Some(id) = record.envelope["observation_id"].as_str() else {
            continue;
        };
        let Some(rep) = record.envelope["representations"]
            .as_array()
            .and_then(|rs| rs.iter().find(|r| r["kind"] == "image"))
        else {
            continue;
        };
        let Some(mime) = rep["mime_type"].as_str() else {
            continue;
        };
        let ext = match mime {
            "image/png" => "png",
            "image/webp" => "webp",
            _ => continue,
        };
        let (Some(width), Some(height)) = (
            rep["stored_width"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok()),
            rep["stored_height"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok()),
        ) else {
            continue;
        };
        let path = abs_views.join(format!("{id}.{ext}"));
        let line = format!("  image: {} ({width}x{height}, {mime})", path.display());
        costs.insert(id, line.len() + 1);
    }
    costs
}

/// Formats the indented context image line beneath a bullet:
/// `  image: /abs/path/to/views/<id>.png (1568x1045, image/png)`
pub(super) fn format_context_image_line(view: &MaterializedImage) -> String {
    format!(
        "  image: {} ({}x{}, {})",
        view.path.display(),
        view.width,
        view.height,
        view.mime_type
    )
}

/// Materializes up to `max_images` live images for packed bullets and appends each indented
/// `  image: ...` line directly beneath its bullet, strictly preserving `output.len() <= budget * 4`.
pub(super) fn render_context_with_images<R: Reads + ?Sized>(
    reads: &R,
    views_dir: &Path,
    outcome: PackOutcome<'_>,
    max_images: usize,
    budget: usize,
) -> Result<String, Error> {
    let packed = match outcome {
        PackOutcome::Empty(text) => return Ok(text),
        PackOutcome::Packed(packed) => packed,
    };
    attach_context_images(reads, views_dir, packed, max_images, budget * 4)
}

fn attach_context_images<R: Reads + ?Sized>(
    reads: &R,
    views_dir: &Path,
    packed: PackedContext<'_>,
    max_images: usize,
    budget_bytes: usize,
) -> Result<String, Error> {
    let mut total_bytes = packed.header.len() + 1;
    for bullet in &packed.bullets {
        total_bytes += bullet.line.len() + 1;
    }
    if let Some(trailer) = &packed.trailer {
        total_bytes += trailer.len() + 1;
    }

    let mut out = Vec::with_capacity(
        1 + packed.bullets.len() + max_images + usize::from(packed.trailer.is_some()),
    );
    out.push(packed.header);

    let mut attached = 0usize;
    for bullet in packed.bullets {
        out.push(bullet.line);
        if !bullet.has_image || attached >= max_images {
            continue;
        }
        // Check predicted byte cost before materializing to avoid writing plaintext view files
        // whose line would overflow the context byte budget.
        if let Some(est_cost) = bullet.image_line_cost
            && total_bytes.saturating_add(est_cost) > budget_bytes
        {
            continue;
        }
        match reads.materialize_image(bullet.id, views_dir, None) {
            Ok(view) => {
                let img_line = format_context_image_line(&view);
                let added = img_line.len() + 1;
                if total_bytes.saturating_add(added) <= budget_bytes {
                    out.push(img_line);
                    total_bytes += added;
                    attached += 1;
                }
            }
            Err(err) if matches!(err.code, "image_not_found" | "not_found") => {}
            Err(err) => return Err(err),
        }
    }

    if let Some(trailer) = packed.trailer {
        out.push(trailer);
    }
    Ok(out.join("\n") + "\n")
}

/// Materializes 1 to [`MAX_SHOW_IMAGES`] requested items' images in caller order.
///
/// - Single `--id` preserves exact error propagation (`not_found`, `image_not_found`, `view_exists`,
///   `view_unsafe`) and allows optional `--out PATH`.
/// - Multiple `--id`s (`2..=8`) refuse `--out PATH` (`usage`), deduplicate IDs preserving caller
///   order, materialize every item with a retained image atomically, and report missing or
///   imageless IDs via [`ShowImageItem::Missing`] while still failing closed on `view_unsafe`.
pub(super) fn materialize_show_images<R: Reads + ?Sized>(
    reads: &R,
    ids: &[&str],
    views_dir: &Path,
    out_path: Option<&Path>,
) -> Result<Vec<ShowImageItem>, Error> {
    if ids.is_empty() || ids.len() > MAX_SHOW_IMAGES {
        return Err(Error::of("usage"));
    }
    if out_path.is_some() && ids.len() > 1 {
        return Err(Error::of("usage"));
    }
    if ids.len() == 1 {
        let id = ids[0];
        let hit = reads.show(id)?;
        let view = reads.materialize_image(id, views_dir, out_path)?;
        return Ok(vec![ShowImageItem::Materialized { hit, view }]);
    }

    let mut seen = BTreeSet::new();
    let mut results = Vec::with_capacity(ids.len());
    for &id in ids {
        if !seen.insert(id) {
            continue;
        }
        let hit = match reads.show(id) {
            Ok(hit) => hit,
            Err(err) if err.code == "not_found" => {
                results.push(ShowImageItem::Missing {
                    id: id.to_owned(),
                    error: err,
                });
                continue;
            }
            Err(err) => return Err(err),
        };
        match reads.materialize_image(id, views_dir, None) {
            Ok(view) => results.push(ShowImageItem::Materialized { hit, view }),
            Err(err) if err.code == "image_not_found" => {
                results.push(ShowImageItem::Missing {
                    id: id.to_owned(),
                    error: err,
                });
            }
            Err(err) => return Err(err),
        }
    }
    Ok(results)
}
