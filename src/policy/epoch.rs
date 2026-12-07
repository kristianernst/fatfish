//! Authorization epochs. An epoch change invalidates outstanding work.

/// Largest epoch both boundaries can carry. `001_journal.sql` stores every epoch
/// in a STRICT `INTEGER` column, which is signed 64-bit, and
/// `observation.schema.json` matches at most 19 digits; `i64::MAX` is the
/// smaller of the two and is 19 digits long. An authority that cannot record the
/// generation it admitted under must stop rather than reuse one.
pub const MAX_EPOCH: u64 = i64::MAX as u64;

macro_rules! epoch {
    ($($(#[$attr:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$attr])*
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
        pub struct $name(u64);

        impl $name {
            pub const ZERO: Self = Self(0);
            pub const MAX: Self = Self(MAX_EPOCH);

            /// `None` at [`MAX_EPOCH`]. Exhaustion is a hard block: an authority
            /// that can no longer invalidate work must not keep issuing under a
            /// generation it cannot retire.
            pub fn next(self) -> Option<Self> {
                (self.0 < MAX_EPOCH).then_some(Self(self.0 + 1))
            }

            pub fn pred(self) -> Option<Self> {
                self.0.checked_sub(1).map(Self)
            }

            pub fn get(self) -> u64 {
                self.0
            }
        }
    )+};
}

epoch!(PolicyEpoch, SourceEpoch, SessionEpoch,);

/// Ticket-stamped triple. Equality with the live triple is the whole validity
/// test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Epochs {
    pub policy: PolicyEpoch,
    pub source: SourceEpoch,
    pub session: SessionEpoch,
}
