//! search and recent on a terminal:
//! `<time>  <feeder>  <locator>  <snippet>`, at most 64 columns.

use fatfish::engine::{Hit, Moment, Preview, SimilarHit};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

const WIDTH: usize = 64;

/// Time, feeder, locator and snippet, as shown.
type Cells = (String, &'static str, String, String);

/// `offset` gives the local UTC offset at a Unix time.
pub fn rows(hits: &[Hit], now: OffsetDateTime, offset: &dyn Fn(i64) -> UtcOffset) -> Vec<String> {
    let local = |t: OffsetDateTime| t.to_offset(offset(t.unix_timestamp()));
    let today = local(now).date();
    let cells: Vec<Cells> = hits
        .iter()
        .map(|hit| {
            let at = OffsetDateTime::parse(&hit.at, &Rfc3339).map(local);
            let time = at.map_or_else(|_| "-".into(), |at| when(at, at.date() == today));
            let feeder = hit.feeder.id();
            let locator = match hit.locator.as_deref().map(one_line) {
                Some(loc) if !loc.is_empty() => loc,
                _ => "-".into(),
            };
            let locator = match locator.chars().count() > 16 {
                true => format!("{}...", locator.chars().take(13).collect::<String>()),
                false => locator,
            };
            (time, feeder, locator, one_line(&hit.snippet))
        })
        .collect();
    let widest = |f: &dyn Fn(&Cells) -> usize| cells.iter().map(f).max().unwrap_or(0);
    let tw = widest(&|c| c.0.chars().count());
    let fw = widest(&|c| c.1.len());
    let lw = widest(&|c| c.2.chars().count());
    cells
        .iter()
        .map(|(time, feeder, locator, snippet)| {
            let head = format!("{time:>tw$}  {feeder:<fw$}  {locator:<lw$}  ");
            let room = WIDTH.saturating_sub(head.chars().count());
            let body = match snippet.chars().count() > room {
                true => {
                    let cut: String = snippet.chars().take(room.saturating_sub(3)).collect();
                    format!("{}...", cut.trim_end())
                }
                false => snippet.clone(),
            };
            (head + &body).trim_end().to_owned()
        })
        .collect()
}

/// `recent --moments` on a terminal: calm day-grouped moments with real timestamps,
/// sentence-case titles, and stacked app labels (no 15-min buckets, no counts, no feeder jargon).
pub fn moments(moments: &[Moment]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current_day: Option<&str> = None;
    for moment in moments {
        if current_day != Some(moment.day.as_str()) {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(one_line(&moment.day));
            current_day = Some(moment.day.as_str());
        }
        let time = one_line(&moment.display_time);
        let title = one_line(&moment.title);
        lines.push(format!("  {time}  {title}"));
        if !moment.apps.is_empty() {
            let apps = moment
                .apps
                .iter()
                .map(|app| one_line(app))
                .collect::<Vec<_>>()
                .join(" · ");
            let indent = " ".repeat(time.chars().count() + 4);
            lines.push(format!("{indent}{apps}"));
        }
    }
    lines
}

/// `similar` on a terminal: distance + percentage, changed tiles (`X/16 tiles changed`),
/// local time, app/locator, sanitized title line, and full observation id.
pub fn similar_rows(
    hits: &[SimilarHit],
    now: OffsetDateTime,
    offset: &dyn Fn(i64) -> UtcOffset,
) -> Vec<String> {
    let local = |t: OffsetDateTime| t.to_offset(offset(t.unix_timestamp()));
    let today = local(now).date();
    let parsed: Vec<(String, String, String, String, String, String)> = hits
        .iter()
        .map(|item| {
            let pct = (item.distance * 100.0).round().clamp(0.0, 100.0) as u32;
            let dist = format!("{:.3} ({pct:>3}%)", item.distance);
            let tiles = format!("{:>2}/16 tiles changed", item.changed_tiles);
            let at = OffsetDateTime::parse(&item.hit.at, &Rfc3339).map(local);
            let time = at.map_or_else(|_| "-".into(), |at| when(at, at.date() == today));
            let locator = match item.hit.locator.as_deref().map(one_line) {
                Some(loc) if !loc.is_empty() => loc,
                _ => "-".into(),
            };
            let locator = if locator.chars().count() > 16 {
                format!("{}...", locator.chars().take(13).collect::<String>())
            } else {
                locator
            };
            let raw_title = item
                .hit
                .snippet
                .lines()
                .map(one_line)
                .find(|l| !l.is_empty())
                .unwrap_or_else(|| "-".into());
            let title = if raw_title.chars().count() > 40 {
                let cut: String = raw_title.chars().take(37).collect();
                format!("{}...", cut.trim_end())
            } else {
                raw_title
            };
            let id = one_line(&item.hit.id);
            (dist, tiles, time, locator, title, id)
        })
        .collect();
    let tw = parsed
        .iter()
        .map(|r| r.2.chars().count())
        .max()
        .unwrap_or(0);
    let lw = parsed
        .iter()
        .map(|r| r.3.chars().count())
        .max()
        .unwrap_or(0);
    let title_w = parsed
        .iter()
        .map(|r| r.4.chars().count())
        .max()
        .unwrap_or(0);
    parsed
        .iter()
        .map(|(dist, tiles, time, locator, title, id)| {
            format!("{dist}  {tiles}  {time:>tw$}  {locator:<lw$}  {title:<title_w$}  {id}")
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// A local time as `14:02` when it is today, else `Oct 7 14:02` (v1.3).
pub fn when(at: OffsetDateTime, today: bool) -> String {
    let clock = format!("{:02}:{:02}", at.hour(), at.minute());
    match today {
        true => clock,
        false => format!("{:.3} {} {clock}", at.month().to_string(), at.day()),
    }
}

/// An RFC 3339 time as its local day, like `Oct 7`; `-` if it doesn't parse.
pub fn day(at: &str, offset: &dyn Fn(i64) -> UtcOffset) -> String {
    OffsetDateTime::parse(at, &Rfc3339).map_or_else(
        |_| "-".into(),
        |at| {
            let at = at.to_offset(offset(at.unix_timestamp()));
            format!("{:.3} {}", at.month().to_string(), at.day())
        },
    )
}

/// `forget --dry-run` on a terminal: no trailing periods.
pub fn preview(preview: &Preview, offset: &dyn Fn(i64) -> UtcOffset) -> Vec<String> {
    let day = |at: &Option<String>| day(at.as_deref().unwrap_or(""), offset);
    let (first, last) = (day(&preview.first_at), day(&preview.last_at));
    let span = if first == last {
        first
    } else {
        format!("{first} to {last}")
    };
    let mut lines = vec![match preview.count {
        0 => "Would forget 0 items".to_owned(),
        1 => format!("Would forget 1 item, captured {span}"),
        n => format!("Would forget {n} items, captured {span}"),
    }];
    if preview.gaps > 0 {
        lines.push(format!(
            "Would also forget {}",
            some(preview.gaps, "coverage gap")
        ));
    }
    lines.push("Dry run, nothing was forgotten".to_owned());
    lines
}

/// A real forget on a terminal: what it deleted (only `--all` deletes
/// coverage gaps), then the leftovers note after any forget that deleted something.
pub fn forgot(items: u64, gaps: u64) -> String {
    let mut lines = vec![match (items, gaps) {
        (0, 0) => "Nothing matched, nothing forgotten.".to_owned(),
        (_, 0) => format!("Forgot {}.", some(items, "item")),
        (0, _) => format!("Forgot {}.", some(gaps, "coverage gap")),
        _ => format!(
            "Forgot {} and {}.",
            some(items, "item"),
            some(gaps, "coverage gap")
        ),
    }];
    if items > 0 || gaps > 0 {
        lines.push(crate::copy::LEFTOVERS.to_owned());
    }
    lines.join("\n")
}

fn some(n: u64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// C0/C1 controls, plus Unicode bidi marks/overrides, line/paragraph separators,
/// and invisible tag characters that can spoof or drive terminal output.
pub(crate) fn is_terminal_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

/// `show --image` on a terminal: `recent`'s header row, the materialized image line, a blank line,
/// then the sanitized full text.
pub fn show_image(
    hit: &mut Hit,
    path_display: &str,
    mime_type: &str,
    width: u32,
    height: u32,
    now: OffsetDateTime,
    offset: &dyn Fn(i64) -> UtcOffset,
) -> String {
    let body = std::mem::take(&mut hit.snippet);
    let head = rows(std::slice::from_ref(hit), now, offset);
    format!(
        "{}\nImage: {} ({} {}x{})\n\n{}",
        head.concat(),
        path_display,
        mime_type,
        width,
        height,
        text(&body),
    )
}

/// show's text on a terminal: every control, bidi override, and tag character
/// (except newline and tab) becomes a space, so stored text can't drive or spoof the terminal.
pub fn text(text: &str) -> String {
    let kept = |c: char| !is_terminal_hidden(c) || matches!(c, '\n' | '\t');
    text.chars()
        .map(|c| if kept(c) { c } else { ' ' })
        .collect()
}

/// Every control, bidi override, and tag character becomes a space, runs collapse, ends are trimmed.
fn one_line(text: &str) -> String {
    let spaced: String = text
        .chars()
        .map(|c| if is_terminal_hidden(c) { ' ' } else { c })
        .collect();
    spaced
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fatfish::ids::Feeder;

    fn hit(at: &str, feeder: Feeder, locator: Option<&str>, snippet: &str) -> Hit {
        Hit {
            id: "5c2a9d40-1b7e-4c3a-9f2e-8d6b0a4c7e15".into(),
            feeder,
            reference: None,
            locator: locator.map(str::to_owned),
            at: at.into(),
            snippet: snippet.into(),
            image: None,
            near_duplicate_of: None,
        }
    }

    /// Copy v1.4's examples, at 2026-10-08 09:30 in Copenhagen (UTC+2).
    #[test]
    fn rows_match_the_copy() {
        let now = OffsetDateTime::parse("2026-10-08T07:30:00Z", &Rfc3339).unwrap();
        let cest = |_| UtcOffset::from_hms(2, 0, 0).unwrap();
        let hits = [
            hit(
                "2026-10-08T07:12:00Z",
                Feeder::Git,
                Some("fatfish"),
                "Fix footer links: off-by-one when the limit is reached",
            ),
            hit(
                "2026-10-08T06:50:00Z",
                Feeder::Note,
                None,
                "Handoff: context trimming done, docs next",
            ),
            hit(
                "2026-10-07T12:02:00Z",
                Feeder::Git,
                Some("site"),
                "Rename snippet cut for clarity",
            ),
        ];
        assert_eq!(
            rows(&hits, now, &cest),
            [
                "      09:12  git   fatfish  Fix footer links: off-by-one when...",
                "      08:50  note  -        Handoff: context trimming done, d...",
                "Oct 7 14:02  git   site     Rename snippet cut for clarity",
            ]
        );
        let today = rows(&hits[..1], now, &cest);
        assert_eq!(
            today,
            ["09:12  git  fatfish  Fix footer links: off-by-one when the li..."]
        );
        let utc = rows(&hits[..1], now, &|_| UtcOffset::UTC);
        assert_eq!(
            utc[0],
            "07:12  git  fatfish  Fix footer links: off-by-one when the li..."
        );
        // Just after midnight local time is today, though still yesterday in UTC.
        let late = hit("2026-10-07T22:30:00Z", Feeder::Git, None, "x");
        assert_eq!(rows(&[late], now, &cest), ["00:30  git  -  x"]);
    }

    #[test]
    fn dry_run_lines() {
        let cest = |_| UtcOffset::from_hms(2, 0, 0).unwrap();
        let at = |s: &str| Some(s.to_owned());
        let p = |count, gaps, first_at, last_at| Preview {
            count,
            gaps,
            first_at,
            last_at,
        };
        let range = p(
            39,
            0,
            at("2026-09-12T08:00:00Z"),
            at("2026-10-07T22:30:00Z"),
        );
        assert_eq!(
            preview(&range, &|_| UtcOffset::UTC),
            [
                "Would forget 39 items, captured Sep 12 to Oct 7",
                "Dry run, nothing was forgotten",
            ]
        );
        // Local days: 22:30 UTC on Oct 7 is Oct 8 in CEST.
        let range = preview(&range, &cest);
        assert_eq!(range[0], "Would forget 39 items, captured Sep 12 to Oct 8");
        let one = p(1, 0, at("2026-10-07T09:12:00Z"), at("2026-10-07T09:12:00Z"));
        assert_eq!(
            preview(&one, &cest),
            [
                "Would forget 1 item, captured Oct 7",
                "Dry run, nothing was forgotten"
            ]
        );
        let same_day = p(2, 0, at("2026-10-07T06:00:00Z"), at("2026-10-07T21:00:00Z"));
        assert_eq!(
            preview(&same_day, &cest)[0],
            "Would forget 2 items, captured Oct 7"
        );
        let none = p(0, 0, None, None);
        assert_eq!(
            preview(&none, &cest),
            ["Would forget 0 items", "Dry run, nothing was forgotten"]
        );
        let gaps = p(0, 3, None, None);
        assert_eq!(
            preview(&gaps, &cest),
            [
                "Would forget 0 items",
                "Would also forget 3 coverage gaps",
                "Dry run, nothing was forgotten"
            ]
        );
        let mixed = p(1, 1, at("2026-10-07T09:12:00Z"), at("2026-10-07T09:12:00Z"));
        assert_eq!(
            preview(&mixed, &cest),
            [
                "Would forget 1 item, captured Oct 7",
                "Would also forget 1 coverage gap",
                "Dry run, nothing was forgotten"
            ]
        );
    }

    #[test]
    fn forgot_lines() {
        let leftovers = |line: &str| format!("{line}\n{}", crate::copy::LEFTOVERS);
        assert_eq!(forgot(0, 0), "Nothing matched, nothing forgotten.");
        assert_eq!(forgot(1, 0), leftovers("Forgot 1 item."));
        assert_eq!(forgot(2, 0), leftovers("Forgot 2 items."));
        assert_eq!(forgot(0, 1), leftovers("Forgot 1 coverage gap."));
        assert_eq!(forgot(0, 3), leftovers("Forgot 3 coverage gaps."));
        assert_eq!(
            forgot(2, 1),
            leftovers("Forgot 2 items and 1 coverage gap.")
        );
    }

    #[test]
    fn days_are_local() {
        let cest = |_| UtcOffset::from_hms(2, 0, 0).unwrap();
        assert_eq!(day("2026-10-07T22:30:00Z", &cest), "Oct 8");
        assert_eq!(day("2026-09-30T07:12:00Z", &|_| UtcOffset::UTC), "Sep 30");
        assert_eq!(day("", &cest), "-");
    }

    #[test]
    fn rows_are_one_clean_line_of_at_most_64_columns() {
        let now = OffsetDateTime::parse("2026-10-08T07:30:00Z", &Rfc3339).unwrap();
        let hits = [
            hit(
                "2026-09-30T07:12:00Z",
                Feeder::Note,
                Some("a-very-long-repo-name"),
                "\u{1b}[31mred\u{1b}[0m\tand\r\n  ünïcødé \u{85} text that runs on and on past the edge",
            ),
            hit(
                "2026-10-08T07:12:00Z",
                Feeder::Git,
                Some("sixteen-chars-ok"),
                " \n ",
            ),
            hit(
                "2026-10-08T07:12:00Z",
                Feeder::Git,
                Some("seventeen-chars-x"),
                "",
            ),
        ];
        let rows = rows(&hits, now, &|_| UtcOffset::UTC);
        assert_eq!(
            rows,
            [
                "Sep 30 07:12  note  a-very-long-r...  [31mred [0m and ünïcødé...",
                "       07:12  git   sixteen-chars-ok",
                "       07:12  git   seventeen-cha...",
            ]
        );
        assert!(
            rows.iter()
                .all(|r| r.chars().count() <= WIDTH && !r.ends_with(' '))
        );
        assert!(rows.iter().all(|r| !r.contains(char::is_control)));
    }

    #[test]
    fn moment_rows_are_day_grouped_calm_and_free_of_feeder_jargon() {
        let sample = [
            Moment {
                id: "0123456789abcdef".into(),
                day: "Today".into(),
                display_time: "14:38".into(),
                started_at: "2026-10-08T14:10:00Z".into(),
                ended_at: "2026-10-08T14:38:00Z".into(),
                title: "Fix moments clustering".into(),
                apps: vec!["fatfish".into(), "Firefox".into()],
                item_ids: vec!["a".into(), "b".into()],
                has_image: false,
            },
            Moment {
                id: "fedcba9876543210".into(),
                day: "Yesterday".into(),
                display_time: "Oct 7 23:55".into(),
                started_at: "2026-10-07T21:55:00Z".into(),
                ended_at: "2026-10-07T21:55:00Z".into(),
                title: "Late evening commit".into(),
                apps: vec![],
                item_ids: vec!["c".into()],
                has_image: false,
            },
        ];
        let rendered = moments(&sample);
        assert_eq!(
            rendered,
            [
                "Today",
                "  14:38  Fix moments clustering",
                "         fatfish · Firefox",
                "",
                "Yesterday",
                "  Oct 7 23:55  Late evening commit",
            ]
        );
        let joined = rendered.join("\n").to_ascii_lowercase();
        for forbidden in [
            "window",
            "git",
            "note",
            "transcript",
            "14:30-14:45",
            "2 items",
        ] {
            assert!(
                !joined.contains(forbidden),
                "unexpected {forbidden} in:\n{joined}"
            );
        }
    }

    #[test]
    fn terminal_sanitization_strips_bidi_overrides_separators_and_tags() {
        let now = OffsetDateTime::parse("2026-10-08T07:30:00Z", &Rfc3339).unwrap();
        let spoofed = hit(
            "2026-10-08T07:12:00Z",
            Feeder::Note,
            Some("repo\u{202E}exe"),
            "safe\u{202E}txt.exe\u{2066}hidden\u{2069}\u{061C}\u{200E}\u{200F}\u{2028}line\u{2029}end\u{E0041}tag",
        );
        let rendered = rows(&[spoofed], now, &|_| UtcOffset::UTC);
        assert_eq!(rendered.len(), 1);
        assert!(rendered[0].chars().all(|c| !is_terminal_hidden(c)));
        assert!(rendered[0].contains("repo exe"), "{}", rendered[0]);
        assert!(
            rendered[0].contains("safe txt.exe hidden"),
            "{}",
            rendered[0]
        );

        let shown = text("line1\tcol2\nspoof\u{202E}txt\u{2066}x\u{2069}\u{1b}[31m\u{E0041}");
        assert_eq!(shown, "line1\tcol2\nspoof txt x  [31m ");
        assert!(
            shown
                .chars()
                .all(|c| !is_terminal_hidden(c) || matches!(c, '\n' | '\t'))
        );

        let moment = Moment {
            id: "0123456789abcdef".into(),
            day: "Today\u{202E}".into(),
            display_time: "14:38".into(),
            started_at: "2026-10-08T14:10:00Z".into(),
            ended_at: "2026-10-08T14:38:00Z".into(),
            title: "Check\u{202E}file.rs".into(),
            apps: vec!["Term\u{2066}inal\u{2069}".into()],
            item_ids: vec!["a".into()],
            has_image: false,
        };
        let rendered_moments = moments(&[moment]);
        assert!(
            rendered_moments
                .iter()
                .all(|line| line.chars().all(|c| !is_terminal_hidden(c)))
        );
        assert_eq!(
            rendered_moments,
            ["Today", "  14:38  Check file.rs", "         Term inal"]
        );
    }

    #[test]
    fn similar_rows_format_distance_tiles_time_locator_title_and_id() {
        let now = OffsetDateTime::parse("2026-10-08T15:00:00Z", &Rfc3339).unwrap();
        let utc = |_: i64| UtcOffset::UTC;
        let items = [
            SimilarHit {
                hit: hit(
                    "2026-10-08T14:22:00Z",
                    Feeder::Window,
                    Some("Editor"),
                    "main.rs — visual similarity\nsecond line",
                ),
                distance: 0.005,
                changed_tiles: 1,
            },
            SimilarHit {
                hit: hit(
                    "2026-10-07T09:05:00Z",
                    Feeder::Window,
                    Some("Browser\u{202E}bad"),
                    "Checkout\u{1b}[31m form",
                ),
                distance: 0.137,
                changed_tiles: 12,
            },
        ];
        let lines = similar_rows(&items, now, &utc);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("0.005 (  1%)"), "{}", lines[0]);
        assert!(lines[0].contains(" 1/16 tiles changed"), "{}", lines[0]);
        assert!(lines[0].contains("14:22"), "{}", lines[0]);
        assert!(lines[0].contains("Editor"), "{}", lines[0]);
        assert!(
            lines[0].contains("main.rs — visual similarity"),
            "{}",
            lines[0]
        );
        assert!(
            lines[0].ends_with("5c2a9d40-1b7e-4c3a-9f2e-8d6b0a4c7e15"),
            "{}",
            lines[0]
        );
        assert!(lines[1].contains("0.137 ( 14%)"), "{}", lines[1]);
        assert!(lines[1].contains("12/16 tiles changed"), "{}", lines[1]);
        assert!(lines[1].contains("Oct 7 09:05"), "{}", lines[1]);
        assert!(
            lines
                .iter()
                .all(|l| l.chars().all(|c| !is_terminal_hidden(c)))
        );
    }
}
