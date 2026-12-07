//! `fatfish status` (BRA-183 v1.4): continuity from the journal's own gap
//! records, and each feeder's last retained event. The binary renders it.

use std::path::PathBuf;

use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use super::consent::{Book, Consent};
use super::{Error, agents, second, source, wall_utc};
use crate::journal::Journal;
use crate::policy::ids::Feeder;
use crate::runtime::sink::Sink;

/// A source is live while its last event is this recent; idle after.
const LIVE: Duration = Duration::hours(24);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Live,
    Idle,
    /// An open gap record names this feeder.
    Failed,
    /// Enabled, with nothing retained. JSON `enabled`.
    Enabled,
    /// Consent kept, capture held. JSON `paused`. Not a coverage gap.
    Paused,
    /// Consent revoked. JSON `off`. Not a coverage gap.
    Off,
}

pub struct Source {
    pub feeder: Feeder,
    pub state: State,
    /// Distinct locators among the retained items.
    pub locators: u64,
    pub last_event_at: Option<String>,
    pub failed_at: Option<String>,
    /// True when separate pixel consent (`window --images`) is active.
    pub images_enabled: bool,
}

pub struct Gap {
    pub gap_id: String,
    pub since: String,
    pub feeder: Option<Feeder>,
    pub reason: String,
}

pub enum Continuity {
    Healthy {
        since: String,
    },
    Gap(Gap),
    /// Set up, nothing captured yet.
    FirstRun,
}

/// Times are RFC 3339 UTC, to the whole second.
pub struct Health {
    pub generated_at: String,
    pub continuity: Continuity,
    /// True when any recorded consent is enabled or paused.
    pub capture_enabled: bool,
    /// Git, note, window, where consent was recorded, or items remain and no row does.
    pub sources: Vec<Source>,
    /// Items kept and no consent row. Listed as off. Status does not write the row.
    pub upgraded: Vec<Feeder>,
    /// An upgrade marker that outlived a successful open (`upgrade_marker_stuck` in
    /// `Journal::inspect`).
    pub upgrade_marker: Option<PathBuf>,
}

pub(super) fn status(journal: &Journal) -> Result<Health, Error> {
    let now = time(&wall_utc(journal.wall_now_ns()))?;
    let source_ids: Vec<_> = Feeder::ALL.iter().copied().map(source).collect();
    let activities = journal.activities(&agents(), &source_ids)?;
    let mut last = Vec::with_capacity(Feeder::ALL.len());
    for (feeder, (at, locators)) in Feeder::ALL.iter().copied().zip(activities) {
        last.push((feeder, at.as_deref().map(time).transpose()?, locators));
    }
    let newest = last.iter().filter_map(|(_, at, _)| *at).max();
    let gaps = journal.gaps()?;
    // A gap is open while nothing from its feeder (any feeder, when the record names none)
    // was committed after it started. Pauses are intended, never a fault.
    let mut open = Vec::new();
    for gap in gaps.iter().filter(|g| g.reason != "paused") {
        let feeder = match gap.feeder.as_deref() {
            Some(name) => Some(feeder(name)?),
            None => None,
        };
        let committed = match feeder {
            Some(f) => last.iter().find(|(l, ..)| *l == f).and_then(|l| l.1),
            None => newest,
        };
        let start = time(&gap.wall_start_utc)?;
        if committed.is_none_or(|at| start > at) {
            open.push((start, feeder, gap));
        }
    }
    let book = Book::decode(journal.read_source_consent()?.as_deref())
        .map_err(|_| Error::of("internal"))?;
    let failed_at = |f: Feeder| open.iter().find(|(_, of, _)| *of == Some(f)).map(|o| o.0);
    let mut upgraded = Vec::new();
    let mut sources = Vec::new();
    for &(feeder, at, locators) in &last {
        // An old journal has items and no consent row. Stay off, and say so.
        let consent = match book.get(feeder) {
            Some(consent) => consent,
            None if at.is_some() => {
                upgraded.push(feeder);
                Consent::Off
            }
            None => continue,
        };
        let failed = failed_at(feeder);
        let state = match consent {
            Consent::Off => State::Off,
            Consent::Paused => State::Paused,
            Consent::Enabled => match (failed, at) {
                (Some(_), _) => State::Failed,
                (None, None) => State::Enabled,
                (None, Some(at)) if now - at <= LIVE => State::Live,
                (None, Some(_)) => State::Idle,
            },
        };
        sources.push(Source {
            feeder,
            state,
            locators,
            last_event_at: at.map(format),
            failed_at: failed.map(format),
            images_enabled: feeder == Feeder::Window && book.window_images_allowed(),
        });
    }
    let continuity = match (open.first(), newest) {
        (Some((start, feeder, gap)), _) => Continuity::Gap(Gap {
            gap_id: gap.gap_id.clone(),
            since: format(*start),
            feeder: *feeder,
            reason: gap.reason.clone(),
        }),
        (None, None) => Continuity::FirstRun,
        // The journal records no creation time: continuous since the newest gap closed,
        // else since the oldest item it still holds.
        (None, Some(newest)) => Continuity::Healthy {
            since: match gaps.iter().map(|g| &g.wall_end_utc).max() {
                Some(end) => format(time(end)?),
                None => journal
                    .oldest_evidence(&agents())?
                    .as_deref()
                    .map_or(Ok(newest), time)
                    .map(format)?,
            },
        },
    };
    Ok(Health {
        generated_at: format(now),
        continuity,
        capture_enabled: book.capture_enabled(),
        sources,
        upgraded,
        upgrade_marker: journal.upgrade_marker(),
    })
}

/// Fast path for `fatfish context`: check `coverage_gaps` first, skipping `activity()` and
/// `oldest_evidence()` completely when no non-paused gap exists. Returns `(gap, generated_at)`
/// when a gap is open.
pub(super) fn open_gap(journal: &Journal) -> Result<Option<(Gap, String)>, Error> {
    let gaps = journal.gaps()?;
    let active: Vec<_> = gaps.iter().filter(|g| g.reason != "paused").collect();
    if active.is_empty() {
        return Ok(None);
    }
    let parsed: Vec<_> = active
        .into_iter()
        .map(|gap| {
            let f = gap.feeder.as_deref().map(feeder).transpose()?;
            Ok((gap, f))
        })
        .collect::<Result<_, Error>>()?;
    let mut latest: Vec<(Option<Feeder>, Option<OffsetDateTime>)> = Vec::new();
    for (gap, f) in parsed {
        let committed = match latest.iter().find(|(k, _)| *k == f) {
            Some((_, at)) => *at,
            None => {
                let src = f.map(source);
                let at = journal
                    .latest_event(&agents(), src.as_ref())?
                    .as_deref()
                    .map(time)
                    .transpose()?;
                latest.push((f, at));
                at
            }
        };
        let start = time(&gap.wall_start_utc)?;
        if committed.is_none_or(|at| start > at) {
            let now = time(&wall_utc(journal.wall_now_ns()))?;
            return Ok(Some((
                Gap {
                    gap_id: gap.gap_id.clone(),
                    since: format(start),
                    feeder: f,
                    reason: gap.reason.clone(),
                },
                format(now),
            )));
        }
    }
    Ok(None)
}

/// The status hint for sources that still have items and no consent row.
pub fn upgrade_line(feeders: &[Feeder]) -> String {
    let commands: Vec<String> = feeders
        .iter()
        .copied()
        .map(|feeder| format!("fatfish source enable {}", cli_name(feeder)))
        .collect();
    let named = match commands.as_slice() {
        [] => return String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        many => {
            let (last, rest) = many.split_last().unwrap();
            format!("{}, and {last}", rest.join(", "))
        }
    };
    format!("Sources were turned off by the consent upgrade. Run {named}")
}

fn cli_name(feeder: Feeder) -> &'static str {
    match feeder {
        Feeder::Git => "git",
        Feeder::Note => "notes",
        Feeder::Window => "window",
        Feeder::Shell => "shell",
        Feeder::Transcript => "transcripts",
        Feeder::Codex => "codex",
        Feeder::Cursor => "cursor",
    }
}

fn time(at: &str) -> Result<OffsetDateTime, Error> {
    OffsetDateTime::parse(at, &Rfc3339).map_err(|_| Error::of("internal"))
}

fn format(at: OffsetDateTime) -> String {
    at.format(&Rfc3339)
        .ok()
        .and_then(|at| second(&at))
        .unwrap_or_default()
}

fn feeder(name: &str) -> Result<Feeder, Error> {
    serde_json::from_value(serde_json::json!(name)).map_err(|_| Error {
        feeder: Some(name.to_owned()),
        ..Error::of("journal_gap_feeder_unknown")
    })
}
