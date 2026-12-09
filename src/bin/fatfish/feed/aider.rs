//! Opt-in Aider `.aider.input.history` collector.
//!
//! Routes through `Feeder::Transcript` with ref `aider:<path_tag>:<ordinal>`,
//! gated behind `schema_meta['agent_adapters']` containing `"aider"` (default OFF
//! so upgrading never widens existing consent).

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fatfish::engine::Line;
use fatfish::ids::Feeder;
use time::{Date, Month, OffsetDateTime, Time};
use zeroize::Zeroizing;

use super::cache::{CacheEntry, CacheKey, FLAG_FUTURE};
use super::jsonl::{FileStat, lstat_regular};
use super::{
    DAYS, MAX_TEXT, ParseCounts, check_window, clean, cut, home, path_tag_hex, push_line,
    utc_second, window_start,
};

pub(super) const ADAPTER_NAME: &str = "aider";
const MAX_HISTORY_BYTES: u64 = 16 * 1024 * 1024;

/// Parses Aider's prompt_toolkit timestamp header `# YYYY-MM-DD HH:MM:SS[.ffffff]` (UTC).
fn parse_aider_timestamp(line: &str) -> Option<OffsetDateTime> {
    let rest = line.strip_prefix("# ")?.trim();
    let (date_s, time_s) = rest.split_once(' ')?;
    let mut dp = date_s.split('-');
    let year: i32 = dp.next()?.parse().ok()?;
    let month_u8: u8 = dp.next()?.parse().ok()?;
    let day: u8 = dp.next()?.parse().ok()?;
    if dp.next().is_some() {
        return None;
    }
    let month = Month::try_from(month_u8).ok()?;
    let date = Date::from_calendar_date(year, month, day).ok()?;

    let hms = time_s.split('.').next()?;
    let mut tp = hms.split(':');
    let hour: u8 = tp.next()?.parse().ok()?;
    let minute: u8 = tp.next()?.parse().ok()?;
    let second: u8 = tp.next()?.parse().ok()?;
    if tp.next().is_some() {
        return None;
    }
    let time = Time::from_hms(hour, minute, second).ok()?;
    Some(OffsetDateTime::new_utc(date, time))
}

/// Parses `.aider.input.history` (`# YYYY-MM-DD HH:MM:SS.ffffff` + `+prompt` lines)
/// into `Feeder::Transcript` lines with ref `aider:<path_tag>:<ordinal>`.
pub(super) fn parse_bytes(
    bytes: &[u8],
    path_tag: &str,
    locator: &str,
    now: OffsetDateTime,
) -> (Vec<Line>, ParseCounts) {
    let since = window_start(now);
    let text = String::from_utf8_lossy(bytes);
    let mut lines = Vec::new();
    let mut counts = ParseCounts::default();
    let mut current_at: Option<OffsetDateTime> = None;
    let mut current_prompt = String::new();
    let mut ordinal: u64 = 0;
    let locator_opt = (!locator.is_empty()).then_some(locator);

    let emit = |at: Option<OffsetDateTime>,
                prompt: &mut String,
                ordinal: &mut u64,
                lines: &mut Vec<Line>,
                counts: &mut ParseCounts| {
        if prompt.is_empty() {
            return;
        }
        let body = clean(cut(prompt.trim(), MAX_TEXT));
        prompt.clear();
        if body.is_empty() {
            return;
        }
        *ordinal += 1;
        let Some(at) = at else {
            return;
        };
        if !check_window(at, since, now, counts) {
            return;
        }
        let reference = format!("aider:{path_tag}:{}", *ordinal);
        push_line(
            lines,
            counts,
            Line::with_captured(
                Feeder::Transcript,
                Zeroizing::new(body),
                Some(cut(&reference, 200)),
                locator_opt,
                Some(utc_second(at)),
            ),
        );
    };

    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(at) = parse_aider_timestamp(line) {
            emit(
                current_at,
                &mut current_prompt,
                &mut ordinal,
                &mut lines,
                &mut counts,
            );
            current_at = Some(at);
        } else if let Some(body_line) = line.strip_prefix('+') {
            if !current_prompt.is_empty() {
                current_prompt.push('\n');
            }
            current_prompt.push_str(body_line);
        } else if line.trim().is_empty() {
            emit(
                current_at,
                &mut current_prompt,
                &mut ordinal,
                &mut lines,
                &mut counts,
            );
        }
    }
    emit(
        current_at,
        &mut current_prompt,
        &mut ordinal,
        &mut lines,
        &mut counts,
    );

    (lines, counts)
}

pub(super) struct AiderFileResult {
    pub lines: Vec<Line>,
    pub counts: ParseCounts,
    pub stat: FileStat,
}

pub(super) fn parse_file(
    path: &Path,
    now: OffsetDateTime,
) -> Result<AiderFileResult, &'static str> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "read_failed")?;
    let meta = file.metadata().map_err(|_| "read_failed")?;
    if !meta.file_type().is_file() {
        return Err("read_failed");
    }
    if meta.len() > MAX_HISTORY_BYTES {
        return Err("too_large");
    }
    let stat = FileStat::from_meta(&meta);
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_HISTORY_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| "read_failed")?;
    if bytes.len() as u64 > MAX_HISTORY_BYTES {
        return Err("too_large");
    }
    let tag = path_tag_hex(path);
    let locator = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(clean)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "aider".to_owned());
    let (lines, counts) = parse_bytes(&bytes, &tag, &locator, now);
    Ok(AiderFileResult {
        lines,
        counts,
        stat,
    })
}

/// Discovers `.aider.input.history` files modified in the last 30 days via `lstat`,
/// refusing symlinks: `$AIDER_INPUT_HISTORY_FILE`, `$HOME/.aider.input.history`, and
/// `<root>/.aider.input.history` inside any watched `feed_roots` folder.
pub(super) fn discover_files(
    feed_roots: &[String],
    sweep_start: SystemTime,
) -> Vec<(PathBuf, FileStat)> {
    let since = sweep_start
        .checked_sub(Duration::from_secs(DAYS as u64 * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut candidates = Vec::new();
    if let Some(env_file) = std::env::var_os("AIDER_INPUT_HISTORY_FILE").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(env_file));
    }
    if let Some(h) = home() {
        candidates.push(h.join(".aider.input.history"));
    }
    for root in feed_roots {
        candidates.push(PathBuf::from(root).join(".aider.input.history"));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in candidates {
        let Some(stat) = lstat_regular(&path) else {
            continue;
        };
        if !stat.modified_since(since) {
            continue;
        }
        let canon = fs::canonicalize(&path).unwrap_or(path);
        if seen.insert(canon.clone()) {
            out.push((canon, stat));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub(super) fn build_cache_entry(
    key: &CacheKey,
    path_tag: [u8; 16],
    stat: &FileStat,
    counts: &ParseCounts,
) -> CacheEntry {
    CacheEntry {
        path_tag,
        stat_tag: key.stat_tag(stat),
        offset: 0,
        counter: 0,
        flags: if counts.saw_future { FLAG_FUTURE } else { 0 },
        tail_tag: [0u8; 8],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::rfc3339;
    use crate::feed::test_support::{now, refs, texts};

    #[test]
    fn parses_aider_input_history_window_multiline_and_secrets() {
        let sample = concat!(
            "\n",
            "# 2026-08-01 10:00:00.000000\n",
            "+too old prompt\n",
            "\n",
            "# 2026-10-14 09:00:00.123456\n",
            "+Fix the sync cache race\n",
            "+and verify HMAC verification\n",
            "\n",
            "# 2026-10-14 09:05:00\n",
            "+use key sk-ant-secret123456\n",
            "\n",
            "# 2026-10-14 14:00:00.000000\n",
            "+future prompt\n",
            "\n",
            "# 2026-10-14 10:30:00.500000\n",
            "+Add regression tests\n",
        );
        let (lines, counts) = parse_bytes(sample.as_bytes(), "0123456789abcdef", "widgets", now());
        assert_eq!(
            texts(&lines),
            [
                "Fix the sync cache race\nand verify HMAC verification",
                "Add regression tests",
            ]
        );
        assert_eq!(
            refs(&lines),
            ["aider:0123456789abcdef:2", "aider:0123456789abcdef:5"]
        );
        assert_eq!(lines[0].feeder(), Feeder::Transcript);
        assert_eq!(lines[0].locator(), Some("widgets"));
        assert_eq!(
            rfc3339(lines[0].captured().unwrap()),
            "2026-10-14T09:00:00Z"
        );
        assert_eq!(counts.secrets, 1);
        assert!(counts.saw_future);
    }
}
