//! Ticket expiry is measured on a monotonic clock, in the same clock domain the
//! capture it authorizes is timed in. Wall time follows corrections and cannot
//! bound a lease (§12.2).

use std::sync::atomic::{AtomicU64, Ordering};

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

/// A clock the caller advances. Tests and the synthetic runtime use it; the real
/// monotonic clock belongs to the capture runtime, which owns the clock domain
/// and its boot identity.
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
