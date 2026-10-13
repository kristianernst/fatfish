//! Per-source consent. A missing record is not a listed source, unless that
//! source still has items: status shows those as off and does not write the row.
//! Stored ids are `git`, `note`, and `window`; the CLI says `notes` for the note feeder.

use serde_json::{Map, Value, json};

use crate::policy::ids::Feeder;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Consent {
    Enabled,
    Paused,
    Off,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ask {
    Enable,
    Disable,
    Pause,
    Resume,
}

/// Why an ingest line is not stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hold {
    Off,
    Paused,
}

#[derive(Debug)]
pub struct Set {
    pub state: Consent,
    pub changed: bool,
    pub capture_enabled: bool,
}

/// Slots in feeder order: git, note, window. `None` was never configured.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Book([Option<Consent>; 3]);

const FEEDERS: [Feeder; 3] = [Feeder::Git, Feeder::Note, Feeder::Window];

fn ix(feeder: Feeder) -> usize {
    match feeder {
        Feeder::Git => 0,
        Feeder::Note => 1,
        Feeder::Window => 2,
    }
}

pub fn feeder_id(feeder: Feeder) -> &'static str {
    match feeder {
        Feeder::Git => "git",
        Feeder::Note => "note",
        Feeder::Window => "window",
    }
}

impl Book {
    pub fn empty() -> Self {
        Self([None; 3])
    }

    /// Fail closed: an unknown key or value is an error, not a silent off.
    pub fn decode(json: Option<&str>) -> Result<Self, ()> {
        let Some(json) = json else {
            return Ok(Self::empty());
        };
        let value: Value = serde_json::from_str(json).map_err(|_| ())?;
        let obj = value.as_object().ok_or(())?;
        let mut book = Self::empty();
        for (key, value) in obj {
            let feeder = match key.as_str() {
                "git" => Feeder::Git,
                "note" => Feeder::Note,
                "window" => Feeder::Window,
                _ => return Err(()),
            };
            let consent = match value.as_str() {
                Some("enabled") => Consent::Enabled,
                Some("paused") => Consent::Paused,
                Some("off") => Consent::Off,
                _ => return Err(()),
            };
            book.0[ix(feeder)] = Some(consent);
        }
        Ok(book)
    }

    /// Only sources the person has set, in git, note, window order.
    pub fn encode(&self) -> String {
        let mut map = Map::new();
        for feeder in FEEDERS {
            if let Some(consent) = self.0[ix(feeder)] {
                let word = match consent {
                    Consent::Enabled => "enabled",
                    Consent::Paused => "paused",
                    Consent::Off => "off",
                };
                map.insert(feeder_id(feeder).to_owned(), json!(word));
            }
        }
        Value::Object(map).to_string()
    }

    pub fn get(&self, feeder: Feeder) -> Option<Consent> {
        self.0[ix(feeder)]
    }

    /// Enable and disable work from any state, including never configured.
    /// Pause and resume need an existing enabled or paused source.
    pub fn apply(&mut self, feeder: Feeder, ask: Ask) -> Result<(Consent, bool), ()> {
        let slot = &mut self.0[ix(feeder)];
        let next = match ask {
            Ask::Enable => Consent::Enabled,
            Ask::Disable => Consent::Off,
            Ask::Pause => match *slot {
                Some(Consent::Enabled | Consent::Paused) => Consent::Paused,
                _ => return Err(()),
            },
            Ask::Resume => match *slot {
                Some(Consent::Enabled | Consent::Paused) => Consent::Enabled,
                _ => return Err(()),
            },
        };
        let changed = *slot != Some(next);
        *slot = Some(next);
        Ok((next, changed))
    }

    pub fn hold(&self, feeder: Feeder) -> Option<Hold> {
        match self.0[ix(feeder)] {
            Some(Consent::Enabled) => None,
            Some(Consent::Paused) => Some(Hold::Paused),
            Some(Consent::Off) | None => Some(Hold::Off),
        }
    }

    /// Paused keeps consent, so capture is still on for that source.
    pub fn capture_enabled(&self) -> bool {
        self.0
            .iter()
            .any(|slot| matches!(slot, Some(Consent::Enabled | Consent::Paused)))
    }
}
