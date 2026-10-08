//! search and recent on a terminal (copy v1.4 part 2):
//! `<time>  <feeder>  <locator>  <snippet>`, at most 64 columns.

use fatfish_spikes::engine::Hit;
use fatfish_spikes::policy::ids::Feeder;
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
            let time = at.map_or_else(
                |_| "-".into(),
                |at| {
                    let clock = format!("{:02}:{:02}", at.hour(), at.minute());
                    match at.date() == today {
                        true => clock,
                        false => format!("{:.3} {} {clock}", at.month().to_string(), at.day()),
                    }
                },
            );
            let feeder = match hit.feeder {
                Feeder::Git => "git",
                Feeder::Note => "note",
            };
            let locator = hit.locator.as_deref().unwrap_or("-");
            let locator = match locator.chars().count() > 16 {
                true => format!("{}...", locator.chars().take(13).collect::<String>()),
                false => locator.to_owned(),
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

/// Every control character becomes a space, runs collapse, ends are trimmed.
fn one_line(text: &str) -> String {
    let spaced: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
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

    fn hit(at: &str, feeder: Feeder, locator: Option<&str>, snippet: &str) -> Hit {
        Hit {
            id: "5c2a9d40-1b7e-4c3a-9f2e-8d6b0a4c7e15".into(),
            feeder,
            reference: None,
            locator: locator.map(str::to_owned),
            at: at.into(),
            snippet: snippet.into(),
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
}
