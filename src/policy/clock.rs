//! Ticket expiry is measured on a monotonic clock, in the same clock domain the
//! capture it authorizes is timed in. Wall time follows corrections and cannot
//! bound a lease (§12.2).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub trait Clock {
    fn monotonic_ns(&self) -> u64;
}

/// So the clock can be held by whoever owns the clock domain while the authority
/// only reads it.
impl<C: Clock + ?Sized> Clock for &C {
    fn monotonic_ns(&self) -> u64 {
        (**self).monotonic_ns()
    }
}

/// A clock the caller advances. The real monotonic clock belongs to the capture
/// runtime.
#[derive(Debug)]
pub struct ManualClock(AtomicU64);

impl ManualClock {
    pub fn new(start_ns: u64) -> Self {
        Self(AtomicU64::new(start_ns))
    }

    pub fn advance(&self, ns: u64) {
        self.0.fetch_add(ns, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn monotonic_ns(&self) -> u64 {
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

impl Default for MonotonicClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for MonotonicClock {
    fn monotonic_ns(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
}

impl WallClock for MonotonicClock {
    fn wall_ns(&self) -> u64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
    }
}
