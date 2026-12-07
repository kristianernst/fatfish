//! Wall and monotonic clocks for stamping, reading, and expiring observations.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// A clock the caller advances; as a wall clock its value is Unix nanoseconds.
#[derive(Debug)]
pub struct ManualClock(AtomicU64);

impl ManualClock {
    pub fn new(start_ns: u64) -> Self {
        Self(AtomicU64::new(start_ns))
    }

    pub fn advance(&self, ns: u64) {
        self.0.fetch_add(ns, Ordering::SeqCst);
    }

    pub fn monotonic_ns(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Wall time in Unix nanoseconds. The engine owns one clock and passes it to
/// the journal, which stamps, reads and expires by it.
pub trait WallClock {
    fn wall_ns(&self) -> u64;
}

/// So the engine can keep the clock it hands down.
impl<C: WallClock + ?Sized> WallClock for std::rc::Rc<C> {
    fn wall_ns(&self) -> u64 {
        (**self).wall_ns()
    }
}

/// As a wall clock, its value is Unix nanoseconds, so a test can pin capture times.
impl WallClock for ManualClock {
    fn wall_ns(&self) -> u64 {
        self.monotonic_ns()
    }
}

/// The production clock: monotonic since it was made, and the system wall time.
#[derive(Debug)]
pub struct MonotonicClock(Instant);

impl MonotonicClock {
    pub fn monotonic_ns(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl WallClock for MonotonicClock {
    fn wall_ns(&self) -> u64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
    }
}
