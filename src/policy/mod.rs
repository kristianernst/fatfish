//! Policy authority (M1.1-A): identities, epochs, leases, admission.
//!
//! The semantics these types encode are written down in
//! `contracts/policy-authority.md`, and the boundary they hand work across is
//! `contracts/journal-handoff.md`. Nothing in this module reads a source, starts
//! a timer, or writes a record. It decides, stamps a ticket, and revokes.
//!
//! Three rules hold for everything below.
//!
//! - **Default deny.** No value here can become an authorization by accident.
//!   [`admission::Ticket`] has no public constructor, no `Default`, and no
//!   deserialization, and there is no state in which an absent or unreadable
//!   policy permits capture.
//! - **Live inputs only.** Authority comes from the policy that is active now,
//!   the session state now, and the identity presented now. An epoch read back
//!   from the journal is a historical label, never an admission input.
//! - **One vocabulary.** Deny reasons collapse onto the coarse
//!   `coverage_gaps.reason` values already in `contracts/001_journal.sql`.
//!   Nothing new is invented here.

pub mod admission;
pub mod authority;
pub mod clock;
pub mod document;
pub mod epoch;
pub mod identity;
pub mod ids;
pub mod scripted;
