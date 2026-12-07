//! Per-source consent. A missing record is not a listed source, unless that
//! source still has items: status shows those as off and does not write the row.
//! Stored ids are `Feeder::id`; the CLI says `notes` and `transcripts` for those feeders.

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

/// Slots in `Feeder::ALL` order, plus separate pixel consent for `window --images`.
/// `None` was never configured (default-deny).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Book {
    feeders: [Option<Consent>; Feeder::ALL.len()],
    window_images: Option<Consent>,
}

const WINDOW_IMAGES_KEY: &str = "window_images";

fn ix(feeder: Feeder) -> usize {
    feeder as usize
}

impl Book {
    pub fn empty() -> Self {
        Self {
            feeders: [None; Feeder::ALL.len()],
            window_images: None,
        }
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
            if key == WINDOW_IMAGES_KEY {
                let consent = match value.as_str() {
                    Some("enabled") => Consent::Enabled,
                    Some("off") => Consent::Off,
                    _ => return Err(()),
                };
                book.window_images = Some(consent);
                continue;
            }
            let feeder = Feeder::parse(key).ok_or(())?;
            let consent = match value.as_str() {
                Some("enabled") => Consent::Enabled,
                Some("paused") => Consent::Paused,
                Some("off") => Consent::Off,
                _ => return Err(()),
            };
            book.feeders[ix(feeder)] = Some(consent);
        }
        Ok(book)
    }

    /// Only sources the person has set, in `Feeder::ALL` order, followed by
    /// `window_images` only when explicitly configured.
    pub fn encode(&self) -> String {
        let mut map = Map::new();
        for feeder in Feeder::ALL {
            if let Some(consent) = self.feeders[ix(feeder)] {
                let word = match consent {
                    Consent::Enabled => "enabled",
                    Consent::Paused => "paused",
                    Consent::Off => "off",
                };
                map.insert(feeder.id().to_owned(), json!(word));
            }
        }
        if let Some(consent) = self.window_images {
            let word = match consent {
                Consent::Enabled => "enabled",
                Consent::Off | Consent::Paused => "off",
            };
            map.insert(WINDOW_IMAGES_KEY.to_owned(), json!(word));
        }
        Value::Object(map).to_string()
    }

    pub fn get(&self, feeder: Feeder) -> Option<Consent> {
        self.feeders[ix(feeder)]
    }

    /// Separate pixel consent: requires BOTH `window` enabled (not off/paused) AND
    /// explicit `window --images` opt-in. Default-deny.
    pub fn window_images_allowed(&self) -> bool {
        self.hold(Feeder::Window).is_none() && self.window_images == Some(Consent::Enabled)
    }

    /// Enable and disable work from any state, including never configured.
    /// Pause and resume need an existing enabled or paused source.
    pub fn apply(&mut self, feeder: Feeder, ask: Ask) -> Result<(Consent, bool), ()> {
        let slot = &mut self.feeders[ix(feeder)];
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
        let images_cleared = if feeder == Feeder::Window
            && matches!(ask, Ask::Disable)
            && self.window_images == Some(Consent::Enabled)
        {
            self.window_images = Some(Consent::Off);
            true
        } else {
            false
        };
        Ok((next, changed || images_cleared))
    }

    /// Enables or revokes pixel capture for `window`.
    /// - `enable = true`: enables both `window` text and `window_images`.
    /// - `enable = false`: revokes `window_images` ONLY, keeping text-only `window` capture intact.
    pub fn apply_window_images(&mut self, enable: bool) -> (Consent, bool) {
        if enable {
            let win_changed = self.feeders[ix(Feeder::Window)] != Some(Consent::Enabled);
            let img_changed = self.window_images != Some(Consent::Enabled);
            self.feeders[ix(Feeder::Window)] = Some(Consent::Enabled);
            self.window_images = Some(Consent::Enabled);
            (Consent::Enabled, win_changed || img_changed)
        } else {
            let changed = self.window_images != Some(Consent::Off);
            self.window_images = Some(Consent::Off);
            (Consent::Off, changed)
        }
    }

    pub fn hold(&self, feeder: Feeder) -> Option<Hold> {
        match self.feeders[ix(feeder)] {
            Some(Consent::Enabled) => None,
            Some(Consent::Paused) => Some(Hold::Paused),
            Some(Consent::Off) | None => Some(Hold::Off),
        }
    }

    /// Paused keeps consent, so capture is still on for that source.
    pub fn capture_enabled(&self) -> bool {
        self.feeders
            .iter()
            .any(|slot| matches!(slot, Some(Consent::Enabled | Consent::Paused)))
    }
}
