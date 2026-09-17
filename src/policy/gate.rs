//! Capture-runtime surface of a policy authority. Live
//! [`super::authority::PolicyAuthority`] and the scripted stand-in both
//! implement this so the runtime does not grow a second writer or lease path.

use super::admission::{Decision, DenyReason, Request, Ticket};
use super::epoch::{Epochs, PolicyEpoch};
use super::identity::SourceIdentity;
use super::ids::SourceId;

pub trait Gate {
    fn admit(&mut self, request: &Request<'_>) -> Decision;
    fn claim(&mut self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason>;
    fn cancel_lease(&mut self, ticket: &Ticket);
    fn validate(&self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason>;
    fn recheck(&self, source: &SourceId, epochs: Epochs) -> Result<(), DenyReason>;
    fn pause(&mut self) -> PolicyEpoch;
    /// Advance `policy_epoch` without closing admission. Forget and native
    /// permission drains use this so uncommitted work cannot commit under a
    /// withdrawn generation.
    fn retire_generation(&mut self) -> PolicyEpoch;
    fn resume(&mut self) -> Result<(), DenyReason>;
    fn paused(&self) -> bool;
    fn policy_epoch(&self) -> PolicyEpoch;
    fn session_verified(&self) -> bool;
    fn now_ns(&self) -> u64;
}
