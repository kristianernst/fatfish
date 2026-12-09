//! Messages: one line each, with its own next step.

use fatfish::engine::{Issue, Reject};
use fatfish::ids::Feeder;

/// Under a forget that deleted something, wrapped at 64 columns.
pub const LEFTOVERS: &str = "Leftover disk blocks stay encrypted and are unreadable
without your key. Backups made before this still contain
them, encrypted.";

/// TTY line when `journal.db` is a symlink. The code stays `journal_missing`.
pub const JOURNAL_SYMLINK: &str = "Journal file is a symlink. Replace it with the real file";

/// TTY lines when `key_permissions_too_open` is about the key's folder, not the file.
pub const KEY_DIR_OPEN: &str = "Key folder is open to others";
pub const KEY_DIR_NOT_YOURS: &str = "Key folder belongs to another user";

/// The TTY line for a v1 code. `journal_missing` and a newer journal have
/// their own lines in main.
pub fn error(code: &str) -> &'static str {
    match code {
        "batch_too_large" => "Nothing stored: over 500 lines or 8 MiB. Split the input",
        "not_initialized" => "Not set up on this machine. Run fatfish init to start",
        "key_missing" => "Journal found but no key",
        "key_permissions_too_open" => "Key file is readable by others",
        "key_invalid" => "Key file is not a 32-byte file you own. Restore the original",
        "key_unreadable" => {
            "Cannot read key file (permission denied). Check permissions on agents.key"
        }
        "wrong_key" => "This key does not open the journal. Restore the matching key",
        "storage_full" => {
            "Not enough free disk space or storage quota reached. Free space or forget old items"
        }
        "journal_read_only" => "Journal is read-only. Check directory and file permissions",
        "journal_corrupt" => {
            "Journal database appears corrupted. Restore from backup or start a new --home"
        }
        "journal_io_error" => "Disk I/O error reading or writing the journal",
        "journal_schema_version_blocked" => {
            "This build can't open this journal format. See fatfish version"
        }
        "sqlcipher_build_not_verified" => "Encryption self-check failed. Reinstall fatfish",
        "workspace_mismatch" => "Journal has data outside agents. Point --home elsewhere",
        "journal_writer_already_open" => {
            "Journal is busy with another fatfish command. Try again soon"
        }
        "journal_missing" => "Key found but no journal",
        "journal_snapshot_unavailable" => {
            "The journal needs a quick recovery. Run fatfish init, then retry."
        }
        "journal_gap_feeder_unknown" => {
            "A newer fatfish wrote part of this journal. Upgrade fatfish to read it."
        }
        "budget_invalid" => "Budget must be between 100 and 4000",
        "not_found" => "No item with that id. See fatfish recent --json",
        "appshot_excluded_app" => "That app is on the privacy denylist; nothing was stored",
        "appshot_private_window" => "Private or incognito windows are never captured",
        "window_images_disabled" => {
            "Window images are off. Run fatfish source enable window --images"
        }
        "invalid_image" => "Image failed validation (bad format, metadata or size); nothing stored",
        "ocr_required" => "Image requires verified on-device OCR before storage; kept text only",
        "ocr_timeout" => {
            "On-device OCR timed out before finishing; retry once fatfish finishes warming up"
        }
        "ocr_unavailable" => {
            "On-device OCR provider is unavailable on this machine; nothing stored"
        }
        "image_not_found" => "This item has no retained image",
        "view_exists" => "Output path already exists; choose a new --out path",
        "view_unsafe" => "Refused unsafe output path or symlink",
        "storage_quota_exceeded" => "Storage quota exceeded; free disk space or forget old items",
        _ => "fatfish hit an internal error. Run fatfish version to report it",
    }
}

/// TTY line when a source is off or paused. `feeder` is the stored id (`note`, not `notes`).
pub fn source_line(feeder: &str, paused: bool) -> String {
    if feeder == "window" {
        return match paused {
            true => "Window capture is paused. Run fatfish source resume window.".into(),
            false => "Window capture is off. Run fatfish source enable window.".into(),
        };
    }
    let name = Feeder::parse(feeder).map_or(feeder, |f| f.cli_name());
    match paused {
        true => format!("{name} is paused. Run fatfish source resume {name}"),
        false => format!("{name} is off. Run fatfish source enable {name}"),
    }
}

/// What follows `Line N not stored: `.
pub fn rejected(reject: &Reject) -> String {
    let line = match reject.code {
        "secret_detected" => "it looks like a secret. Remove it and resend",
        "text_too_large" => "text is over 32768 bytes. Split it up",
        "unknown_field" => "unknown field. See fatfish ingest --help",
        "invalid_json" => "not valid JSON. Fix the line and resend",
        "unsupported_version" => "v must be 1. Set v to 1 and resend",
        "unknown_feeder" => "feeder must be git, note, window, shell, transcript, codex or cursor",
        "empty_text" => "text is empty. Add text and resend",
        "write_failed" => "the journal couldn't store it. Retry this line",
        "source_state_unreadable" => "couldn't read whether that source is on. Retry this line",
        "appshot_excluded_app" => "app is on the privacy denylist; nothing stored",
        "appshot_private_window" => "private browser window; nothing stored",
        "window_images_disabled" => {
            "window images are off. Run fatfish source enable window --images"
        }
        "invalid_image" => "image failed validation (bad format, metadata or size)",
        "ocr_required" => "image requires verified on-device OCR before storage",
        "ocr_timeout" => "on-device OCR timed out; retry once fatfish finishes warming up",
        "ocr_unavailable" => "on-device OCR provider is unavailable on this machine",
        "storage_quota_exceeded" => "storage quota exceeded; free space or forget old items",
        _ => return reject.field.map_or_else(|| error("internal").into(), field),
    };
    line.into()
}

/// `field_invalid` and `field_too_long`, naming the field.
fn field((name, issue): (&str, Issue)) -> String {
    let reference = name.ends_with("ref");
    let fix = match (issue, name) {
        (Issue::TooLong, _) => {
            let cap = if reference { 200 } else { 512 };
            return format!("{name} is over {cap} bytes. Shorten it");
        }
        (Issue::Empty, "item") => return "item is empty. Leave it out".into(),
        (Issue::Empty, _) if reference => "is empty. Drop it or fill it in",
        (Issue::Empty, _) => "is empty. Send the folder name",
        (Issue::Control, "item.locator") => "has control characters. Cut them",
        (Issue::Control, _) => "has control characters. Remove them",
        (Issue::Dots, "item.locator") => "is \".\" or \"..\". Send the name",
        (Issue::Dots, _) => "is \".\" or \"..\". Send the folder name",
        (Issue::Path, _) => "is a path. Send the folder name",
        (Issue::Time, _) => return "captured must be a UTC time like 2026-10-08T21:16:11Z".into(),
        (Issue::Future, _) => {
            return "captured is in the future. Check this machine's clock".into();
        }
        (Issue::Expired, _) => {
            return "captured is over 30 days old. fatfish only keeps 30 days".into();
        }
    };
    format!("{name} {fix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every exit-2 refusal but `internal` has its own line.
    #[test]
    fn every_refusal_has_its_own_line() {
        let internal = error("internal");
        for code in
            "not_initialized key_missing key_permissions_too_open key_invalid key_unreadable \
            wrong_key journal_schema_version_blocked \
            sqlcipher_build_not_verified workspace_mismatch journal_missing \
            journal_snapshot_unavailable journal_gap_feeder_unknown \
            storage_full journal_read_only journal_corrupt journal_io_error"
                .split_whitespace()
        {
            assert_ne!(error(code), internal, "{code}");
        }
        assert_eq!(
            error("journal_gap_feeder_unknown"),
            "A newer fatfish wrote part of this journal. Upgrade fatfish to read it."
        );
    }

    #[test]
    fn write_failed_has_its_own_line() {
        assert_eq!(
            rejected(&Reject {
                code: "write_failed",
                field: None,
            }),
            "the journal couldn't store it. Retry this line"
        );
    }

    #[test]
    fn source_state_unreadable_has_its_own_line() {
        assert_eq!(
            rejected(&Reject {
                code: "source_state_unreadable",
                field: None,
            }),
            "couldn't read whether that source is on. Retry this line"
        );
    }

    /// The ui/space forget plates load this golden.
    #[test]
    fn leftovers_match_the_golden() {
        assert_eq!(
            format!("{LEFTOVERS}\n"),
            include_str!("../../../tests/fixtures/cli/forget-leftovers.txt")
        );
    }
}
