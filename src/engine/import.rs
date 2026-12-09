//! Engine ingestion path for user-provided image notes (`Feeder::Note` + `notes` consent,
//! 30-day pinned retention, zero Format 6 DDL changes).

use serde_json::json;

use crate::appshot::import::PreparedImageNote;
use crate::ids::{
    BootId, DeviceId, Feeder, GapReason, Modality, RetentionClass, SourceId, SubmissionId,
    WorkspaceId,
};
use crate::journal::{
    AppshotMeta, JournalSubmission, Outcome, SYNTHETIC_BOOT, SYNTHETIC_DEVICE, TEXT_ENCODING,
    TEXT_PROJECTION, approved_text, wall_utc,
};
use crate::storage::host::random_uuid;

use super::{
    Engine, Error, Item, Line, Reject, ResolveId, Status, agents, source, storage_write_error,
};

impl Engine {
    /// Stores a user-provided paired `[text, image]` note under `Feeder::Note`.
    ///
    /// - Enforces existing `notes` consent (`self.admit(Feeder::Note)?`) with zero new consent keys.
    /// - Writes `capture_mode = "user_provided"`, `extent = "user_image"`,
    ///   `reference_space = "image_pixels"`, `appshot_meta.pinned = true`, and 30-day image retention.
    /// - Never silently falls back to text-only if image validation or storage quota fails.
    pub fn store_image_note(&mut self, note: &PreparedImageNote) -> Result<Status, Error> {
        if let Some(hold) = self.admit(Feeder::Note)? {
            return Ok(Status::Refused {
                feeder: Feeder::Note,
                hold,
            });
        }
        let line = match Line::new(
            Feeder::Note,
            note.text.clone(),
            note.reference.as_deref(),
            note.locator.as_deref(),
        ) {
            Ok(line) => line,
            Err(reject) => return Ok(Status::Rejected(reject)),
        };
        let (workspace, src) = (agents(), source(Feeder::Note));
        let sub_id = match self.resolve_submission_id(
            &workspace,
            &src,
            Feeder::Note,
            line.item.reference(),
            false,
        )? {
            ResolveId::Write(id) => id,
            ResolveId::Dup(dup) => return Ok(dup),
            ResolveId::Tombstoned => unreachable!("store_image_note disables tombstone check"),
        };

        let submission =
            self.build_image_note_submission(workspace, src, sub_id, note, &line.item)?;
        match self.journal.store_without_image_fallback(submission) {
            Outcome::Committed { observation_id, .. } => Ok(Status::Ok(observation_id)),
            Outcome::Superseded { observation_id } => Ok(Status::Dup(Some(observation_id))),
            Outcome::WriteFailed => Err(storage_write_error(&mut self.journal)),
            Outcome::Rejected(GapReason::StorageBlocked) => {
                Ok(Status::Rejected(Reject::from("storage_quota_exceeded")))
            }
            Outcome::Rejected(_) => Ok(Status::Rejected(Reject::from("invalid_image"))),
        }
    }

    fn build_image_note_submission(
        &mut self,
        workspace: WorkspaceId,
        src: SourceId,
        sub_id: SubmissionId,
        note: &PreparedImageNote,
        item: &Item,
    ) -> Result<JournalSubmission, Error> {
        let mono_start = self.monotonic.monotonic_ns();
        let mono_end = mono_start.saturating_add(1);
        let wall_start_ns = self.journal.wall_now_ns();
        let wall_end_ns = wall_start_ns.saturating_add(1);
        let wall_start = wall_utc(wall_start_ns);
        let wall_end = wall_utc(wall_end_ns);
        let capture_group = random_uuid().map_err(|_| Error::of("internal"))?;

        let text_payload = self.journal.prepare_payload(
            &workspace,
            Modality::Text,
            TEXT_ENCODING,
            TEXT_PROJECTION,
            approved_text(&note.text),
        );
        let mut image_payload = self.journal.prepare_payload(
            &workspace,
            Modality::Image,
            note.mime_type,
            note.projection_version,
            note.image_bytes.as_slice().to_vec(),
        );
        let dhash_bytes = note.tiled_dhash.to_bytes();
        image_payload.dhash = Some(dhash_bytes.to_vec());

        let captured = json!({
            "wall_start": wall_start,
            "wall_end": wall_end,
            "monotonic_start_ns": mono_start.to_string(),
            "monotonic_end_ns": mono_end.to_string(),
            "clock_domain_id": SYNTHETIC_BOOT,
        });
        let mut metadata = json!({
            "schema_version": 1,
            "device_id": SYNTHETIC_DEVICE,
            "boot_id": SYNTHETIC_BOOT,
            "workspace_id": workspace.as_str(),
            "adapter": {
                "name": "note-image",
                "version": env!("CARGO_PKG_VERSION"),
                "submission_id": sub_id.as_str(),
            },
            "source": {
                "source_id": src.as_str(),
                "kind": "agent",
                "identity_method": "agent_feeder",
                "agent": {"feeder": "note"},
                "approved_label": null,
                "approved_locator": null,
            },
            "authorization": {
                "policy_version": 1,
                "policy_epoch": "0",
                "session_epoch": "0",
                "source_epoch": "0",
                "grant_ids": ["agents-note-text"],
            },
            "time": captured,
            "trigger": "manual",
            "actor": "unknown",
            "capture_group_id": capture_group,
            "temporal_relation": "time_adjacent",
            "representations": [
                {
                    "time": captured,
                    "projection_version": TEXT_PROJECTION,
                    "quality": {
                        "status": "complete_for_extent",
                        "reasons": [],
                        "redacted_regions": 0,
                        "limits_reached": [],
                    },
                    "kind": "text",
                    "extent": "explicit_document",
                    "approved_text_utf8_bytes": note.text.len(),
                    "editable_state": "unknown",
                },
                {
                    "time": captured,
                    "projection_version": note.projection_version,
                    "quality": {
                        "status": "complete_for_extent",
                        "reasons": [],
                        "redacted_regions": 0,
                        "limits_reached": [],
                    },
                    "kind": "image",
                    "extent": "user_image",
                    "mime_type": note.mime_type,
                    "capture_mode": "user_provided",
                    "review": null,
                    "original_width": note.original_width,
                    "original_height": note.original_height,
                    "stored_width": note.stored_width,
                    "stored_height": note.stored_height,
                    "encoded_bytes": note.image_bytes.len(),
                    "color_space": "sRGB",
                    "crop_in_source_pixels": {
                        "x": 0,
                        "y": 0,
                        "width": note.original_width,
                        "height": note.original_height,
                    },
                    "opaque_masks_in_stored_pixels": [],
                    "source_scale": {
                        "reference_space": "image_pixels",
                        "pixels_per_unit_x": 1.0,
                        "pixels_per_unit_y": 1.0,
                    },
                }
            ],
            "modality_status": {"text": "available", "image": "available"},
        });
        if let Some(item_json) = item.json() {
            metadata["item"] = item_json;
        }
        Ok(JournalSubmission {
            id: sub_id,
            workspace,
            source: src,
            device: DeviceId::parse(SYNTHETIC_DEVICE).expect("fixed device"),
            boot: BootId::parse(SYNTHETIC_BOOT).expect("fixed boot"),
            wall_start_utc: wall_start,
            wall_end_utc: wall_end,
            monotonic_start_ns: mono_start,
            monotonic_end_ns: mono_end,
            retention: RetentionClass::Text,
            metadata,
            payloads: vec![text_payload, image_payload],
            appshot_meta: Some(AppshotMeta {
                tiled_dhash: Some(dhash_bytes),
                pinned: note.pinned,
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use zeroize::Zeroizing;

    use crate::appshot::encode_stripped_png;
    use crate::appshot::import::{ImportedOcr, OcrLine, prepare_image_note_from_png};
    use crate::clock::ManualClock;
    use crate::engine::{Ask, Engine, Hold, Paths, Query, Reads, Status};
    use crate::ids::Feeder;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_home(tag: &str) -> (std::path::PathBuf, Paths) {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fatfish-engine-import-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = Paths::under(&dir).unwrap();
        (dir, paths)
    }

    #[test]
    fn store_image_note_enforces_notes_consent_pins_image_and_retains_30_days() {
        let (dir, paths) = temp_home("roundtrip");
        let start_ns = 1_789_114_500_000_000_000u64; // 2026-09-11
        let clock = Rc::new(ManualClock::new(start_ns));
        Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();
        let mut engine = Engine::open(&paths, clock.clone(), Duration::ZERO).unwrap();

        let rgba = [55u8, 110, 165, 255].repeat(24 * 16);
        let png = encode_stripped_png(&rgba, 24, 16).unwrap();
        let note = prepare_image_note_from_png(
            Zeroizing::new(png.clone()),
            Zeroizing::new("Architecture whiteboard diagram".into()),
            Some("board-v1".into()),
            Some("fatfish".into()),
            ImportedOcr {
                v: 1,
                engine: "vn-text/3".into(),
                status: "ok".into(),
                lines: vec![OcrLine {
                    t: "Token refresh flow".into(),
                    c: 0.96,
                }],
            },
        )
        .unwrap();

        // Refused while notes is off (never requires window_images).
        assert_eq!(
            engine.store_image_note(&note).unwrap(),
            Status::Refused {
                feeder: Feeder::Note,
                hold: Hold::Off,
            }
        );

        // Enable notes only; window_images stays off.
        engine.set_source(Feeder::Note, Ask::Enable).unwrap();
        assert!(!engine.window_images_enabled().unwrap());

        // Paused notes is also refused.
        engine.set_source(Feeder::Note, Ask::Pause).unwrap();
        assert_eq!(
            engine.store_image_note(&note).unwrap(),
            Status::Refused {
                feeder: Feeder::Note,
                hold: Hold::Paused,
            }
        );

        engine.set_source(Feeder::Note, Ask::Resume).unwrap();
        let Status::Ok(id) = engine.store_image_note(&note).unwrap() else {
            panic!("expected Status::Ok");
        };

        // Re-ingesting the same ref deduplicates cleanly.
        assert_eq!(
            engine.store_image_note(&note).unwrap(),
            Status::Dup(Some(id.clone()))
        );

        // Pinned image note survives zero-byte rolling ring eviction.
        assert!(engine.evict_image_ring(0).unwrap().is_empty());

        // Readable via show, show_image, recent, and search.
        let shown = engine.show(&id).unwrap();
        assert_eq!(shown.feeder, Feeder::Note);
        assert_eq!(shown.image, Some(true));
        assert!(shown.snippet.contains("Token refresh flow"));
        let stored_img = engine.show_image(&id).unwrap();
        assert_eq!(stored_img.encoding, "image/png");
        assert_eq!((stored_img.width, stored_img.height), (24, 16));
        assert_eq!(stored_img.bytes.as_slice(), png.as_slice());

        let hits = engine
            .search("refresh whiteboard", &Query::default())
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, id);
        assert_eq!(hits[0].image, Some(true));

        let recent = engine.recent(&Query::default()).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, id);

        // Survives past 7-day window screenshot limit (advance 10 days).
        clock.advance(10 * 86_400_000_000_000);
        assert!(engine.show_image(&id).is_ok());

        // Expires after 30 days.
        clock.advance(21 * 86_400_000_000_000);
        assert_eq!(engine.show(&id).err().unwrap().code, "not_found");
        assert_eq!(engine.show_image(&id).err().unwrap().code, "not_found");

        drop(engine);
        let _ = fs::remove_dir_all(&dir);
    }
}
