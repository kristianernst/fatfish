//! `fatfish status` (BRA-183 v1.4): continuity from the journal's own gap
//! records, and each feeder's last retained event. The binary renders it.

use std::path::PathBuf;

use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Engine, Error, agents, second, source, wall_utc};
use crate::policy::ids::Feeder;
use crate::runtime::sink::Sink;

/// A source is live while its last event is this recent; idle after.
const LIVE: Duration = Duration::hours(24);

pub enum State {
    Live,
    Idle,
    /// An open gap record names this feeder.
    Failed,
    /// No retained item.
    NotConnected,
}

pub struct Source {
    pub feeder: Feeder,
    pub state: State,
    /// Distinct locators among the retained items.
    pub locators: u64,
    pub last_event_at: Option<String>,
    pub failed_at: Option<String>,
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
    /// Git, then note.
    pub sources: [Source; 2],
    /// An upgrade marker that outlived a successful open (`upgrade_marker_stuck` in
    /// `Journal::inspect`).
    pub upgrade_marker: Option<PathBuf>,
}

impl Engine {
    pub fn status(&self) -> Result<Health, Error> {
        let journal = self.runtime.sink();
        let now = time(&wall_utc(journal.wall_now_ns()))?;
        let inspection = journal.inspect(&agents())?;
        let mut last = Vec::new();
        for feeder in [Feeder::Git, Feeder::Note] {
            let (at, locators) = journal.activity(&agents(), &source(feeder))?;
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
        let failed_at = |f: Feeder| open.iter().find(|(_, of, _)| *of == Some(f)).map(|o| o.0);
        let sources = last.iter().map(|&(feeder, at, locators)| {
            let failed = failed_at(feeder);
            let state = match (failed, at) {
                (Some(_), _) => State::Failed,
                (None, None) => State::NotConnected,
                (None, Some(at)) if now - at <= LIVE => State::Live,
                (None, Some(_)) => State::Idle,
            };
            Source {
                feeder,
                state,
                locators,
                last_event_at: at.map(format),
                failed_at: failed.map(format),
            }
        });
        let sources: Vec<Source> = sources.collect();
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
                    None => (inspection.oldest_evidence_utc.as_deref())
                        .map_or(Ok(newest), time)
                        .map(format)?,
                },
            },
        };
        let [git, note] = <[Source; 2]>::try_from(sources).map_err(|_| Error::of("internal"))?;
        Ok(Health {
            generated_at: format(now),
            continuity,
            sources: [git, note],
            upgrade_marker: journal.upgrade_marker(),
        })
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
    serde_json::from_value(serde_json::json!(name)).map_err(|_| Error::of("internal"))
}
