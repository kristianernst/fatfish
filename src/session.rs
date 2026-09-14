//! A synthetic race experiment, not the M1.1 coordinator or a source grant.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    KeyboardLock,
    AppleMenuLock,
    IdleLock,
    SessionResign,
    Sleep,
    ClosedLid,
    ScreensSleep,
    Wake,
    ScreensWake,
    SessionActive,
    RemoteChange,
    PermissionLost,
    Unknown,
}

#[derive(Clone, Copy)]
pub struct FixtureTicket {
    epoch: u64,
    source_generation: u64,
}

#[derive(Default)]
pub struct SessionProbe {
    epoch: u64,
    source_generation: u64,
    fixture_enabled: bool,
}

impl SessionProbe {
    pub fn new() -> Self {
        Self::default()
    }

    // Only the synthetic runner has an enable operation. No native event calls it.
    pub fn enable_synthetic_fixture(&mut self) {
        self.epoch += 1;
        self.fixture_enabled = true;
    }

    pub fn begin(&self) -> Option<FixtureTicket> {
        self.fixture_enabled.then_some(FixtureTicket {
            epoch: self.epoch,
            source_generation: self.source_generation,
        })
    }

    // Every observed transition, including apparent resume, invalidates work.
    pub fn signal(&mut self, _signal: Signal) -> u64 {
        self.epoch += 1;
        self.fixture_enabled = false;
        self.epoch
    }

    pub fn source_changed(&mut self) {
        self.source_generation += 1;
    }

    pub fn accepts_synthetic_callback(&self, ticket: FixtureTicket) -> bool {
        self.fixture_enabled
            && ticket.epoch == self.epoch
            && ticket.source_generation == self.source_generation
    }
}
