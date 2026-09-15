//! The policy authority: the only component that can turn a request into a
//! lease, and the only one that can take it away.
//!
//! Every answer comes from live inputs — the policy active now, the session
//! state now, the identity presented now. Nothing read back from the journal is
//! an input, and no state exists in which an absent or unreadable policy
//! permits capture.

use std::collections::BTreeMap;

use super::admission::{Decision, DenyReason, Request, Ticket, Want};
use super::clock::Clock;
use super::document::{CompiledPolicy, PolicyError};
use super::epoch::{Epochs, PolicyEpoch, SessionEpoch, SourceEpoch};
use super::identity::SourceIdentity;
use super::ids::{SourceId, SourceKind};

/// OS permissions, as last observed. Both default to absent, which denies.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
}

/// The owner-visible state of §6.1. `capturing` and `degraded` are the capture
/// runtime's view of its own adapters and are not authority states.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureState {
    Disabled,
    Ready,
    Paused,
    SessionBlocked,
    PermissionBlocked,
    StorageBlocked,
}

struct SourceState {
    epoch: SourceEpoch,
    identity: SourceIdentity,
}

pub struct PolicyAuthority<C: Clock> {
    clock: C,
    policy: Option<CompiledPolicy>,
    paused: bool,
    session_verified: bool,
    permissions: Permissions,
    storage_blocked: bool,
    policy_epoch: PolicyEpoch,
    session_epoch: SessionEpoch,
    sources: BTreeMap<SourceId, SourceState>,
    /// Leases issued and not yet spent, by expiry. A lease leaves this map when
    /// it is claimed or when it expires, so a second acquisition from the same
    /// lease finds nothing to spend.
    outstanding: BTreeMap<u64, u64>,
    next_lease: u64,
    exhausted: bool,
}

impl<C: Clock> PolicyAuthority<C> {
    /// Starts with no policy, no verified session, no permissions, and paused.
    /// Before enrollment and after a restart the answer is deny, and resuming is
    /// an explicit act (§17: a persisted pause stays paused).
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            policy: None,
            paused: true,
            session_verified: false,
            permissions: Permissions::default(),
            storage_blocked: false,
            policy_epoch: PolicyEpoch::ZERO,
            session_epoch: SessionEpoch::ZERO,
            sources: BTreeMap::new(),
            outstanding: BTreeMap::new(),
            next_lease: 0,
            exhausted: false,
        }
    }

    /// Compiles and activates. On failure the previously active policy is left
    /// exactly as it was, and an authority that never had one still has none.
    pub fn activate_policy(&mut self, json: &str) -> Result<(), PolicyError> {
        let compiled = CompiledPolicy::compile(json)?;
        self.policy = Some(compiled);
        self.bump_policy_epoch();
        Ok(())
    }

    /// Closes admission and retires the generation. The returned epoch is the
    /// one the runtime drains and the writer reports `quiesced` for; the pause
    /// is acknowledged after that, not here.
    pub fn pause(&mut self) -> PolicyEpoch {
        self.paused = true;
        self.bump_policy_epoch();
        self.policy_epoch
    }

    /// Requires a session verified after the transition that blocked capture.
    /// Nothing queued before the pause is replayed (§6.5).
    pub fn resume(&mut self) -> Result<(), DenyReason> {
        if self.exhausted {
            return Err(DenyReason::EpochExhausted);
        }
        if !self.session_verified {
            return Err(DenyReason::SessionUnverified);
        }
        self.paused = false;
        self.bump_policy_epoch();
        Ok(())
    }

    /// Any observed session transition: lock, sleep, switch, wake, or an
    /// unknown state. Apparent resume is also a transition (§6.5).
    pub fn session_transition(&mut self) {
        self.session_verified = false;
        self.bump_session_epoch();
    }

    /// A freshly verified session. Leases issued before it do not survive.
    pub fn verify_session(&mut self) {
        self.session_verified = true;
        self.bump_session_epoch();
    }

    /// A permission change invalidates outstanding work authority-wide, which is
    /// stricter than the per-source rule in §6.2 and cheaper to reason about.
    /// Re-observing the same permissions is not a change: a runtime that
    /// refreshes its snapshot on a timer would otherwise revoke the read it is
    /// in the middle of.
    pub fn set_permissions(&mut self, permissions: Permissions) {
        if permissions == self.permissions {
            return;
        }
        self.permissions = permissions;
        self.bump_policy_epoch();
    }

    /// The writer cannot accept work. Entering the blocked state revokes
    /// outstanding leases (§6.1): a capture that started before the block must
    /// not commit once storage recovers, and "the writer would have rejected it
    /// anyway" is a property of the writer, not an authorization.
    pub fn set_storage_blocked(&mut self, blocked: bool) {
        if blocked && !self.storage_blocked {
            self.bump_policy_epoch();
        }
        self.storage_blocked = blocked;
    }

    /// A source change the authority cannot see in a presented identity: window
    /// replacement, workspace reassignment, or an adapter's own notification.
    /// Changes visible in the identity are detected at admission.
    pub fn source_changed(&mut self, source: &SourceId) {
        if let Some(state) = self.sources.get_mut(source) {
            match state.epoch.next() {
                Some(next) => state.epoch = next,
                None => self.exhausted = true,
            }
        }
    }

    pub fn state(&self) -> CaptureState {
        let enabled = self
            .policy
            .as_ref()
            .is_some_and(CompiledPolicy::capture_enabled);
        if self.exhausted || !enabled {
            CaptureState::Disabled
        } else if self.paused {
            CaptureState::Paused
        } else if !self.session_verified {
            CaptureState::SessionBlocked
        } else if self.storage_blocked {
            CaptureState::StorageBlocked
        } else if !self.permissions.accessibility {
            // Text is the baseline mode; losing screen recording alone shows up
            // as a per-modality deny, not as a blocked authority.
            CaptureState::PermissionBlocked
        } else {
            CaptureState::Ready
        }
    }

    /// Whether a new request can be admitted at all. Per-modality permission is
    /// still checked per request.
    pub fn admission_open(&self) -> bool {
        !self.exhausted
            && !self.paused
            && self.session_verified
            && !self.storage_blocked
            && self
                .policy
                .as_ref()
                .is_some_and(CompiledPolicy::capture_enabled)
    }

    pub fn policy_epoch(&self) -> PolicyEpoch {
        self.policy_epoch
    }

    pub fn session_epoch(&self) -> SessionEpoch {
        self.session_epoch
    }

    pub fn source_epoch(&self, source: &SourceId) -> Option<SourceEpoch> {
        self.sources.get(source).map(|state| state.epoch)
    }

    pub fn admit(&mut self, request: &Request<'_>) -> Decision {
        match self.evaluate(request) {
            Ok(ticket) => Decision::Admit(ticket),
            Err(reason) => Decision::Deny(reason),
        }
    }

    /// Spends the one read a lease authorizes, and answers whether that read may
    /// begin. `identity` is the identity the runtime is about to read: it must
    /// be the one the lease was admitted for, not merely the same enrolled
    /// source, because a source epoch only moves once the authority has observed
    /// the change.
    ///
    /// A second claim of the same lease is refused even when nothing about the
    /// policy has changed. That is what makes a lease one read.
    pub fn claim(&mut self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        self.validate(ticket, identity)?;
        match self.outstanding.remove(&ticket.lease()) {
            Some(_) => Ok(()),
            None => Err(DenyReason::LeaseConsumed),
        }
    }

    /// The recheck after reading and projection (§6.2), and the answer a late
    /// callback gets. Validity is the admitted identity, the live epoch triple
    /// and an unexpired ticket: there is no partial validity and no grace
    /// window. Idempotent, and it does not spend the lease.
    pub fn validate(&self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        if self.exhausted {
            return Err(DenyReason::EpochExhausted);
        }
        if self.paused {
            return Err(DenyReason::Paused);
        }
        if !self.session_verified {
            return Err(DenyReason::SessionUnverified);
        }
        if ticket.identity() != identity {
            return Err(if ticket.identity().same_enrollment(identity) {
                DenyReason::SourceChanged
            } else {
                DenyReason::SourceRebound
            });
        }
        let stamped = ticket.epochs();
        if stamped.policy != self.policy_epoch || stamped.session != self.session_epoch {
            return Err(DenyReason::EpochChanged);
        }
        match self.sources.get(ticket.source()) {
            Some(state) if state.epoch == stamped.source => {}
            _ => return Err(DenyReason::SourceChanged),
        }
        if ticket.is_expired(self.clock.monotonic_ns()) {
            return Err(DenyReason::TicketExpired);
        }
        Ok(())
    }

    /// §5.2 in order. The first stop wins.
    fn evaluate(&mut self, request: &Request<'_>) -> Result<Ticket, DenyReason> {
        if let Err(reason) = self.global_state(request.identity, request.want) {
            // A global permission stop skipped bind; a changed identity still retires.
            self.retire_if_identity_changed(request.source, request.identity);
            return Err(reason);
        }
        // Built-in exclusions come before identity validity, as §5.2 orders them.
        // Both answers are deny, but they are recorded under different coarse
        // reasons, and the coverage timeline is built out of those.
        //
        // Either answer is a blocking transition for that source: learning that
        // it is excluded, or that it can no longer be identified, retires
        // whatever was authorized under its old generation. Neither request
        // reaches the binding step, so the retirement is explicit.
        let before_binding = self
            .active_policy()?
            .preflight(request.identity)
            .and_then(|()| {
                request
                    .identity
                    .validate()
                    .map_err(|_| DenyReason::InvalidIdentity)
            });
        if let Err(reason) = before_binding {
            self.source_changed(request.source);
            return Err(reason);
        }
        let source_epoch = self.bind(request.source, request.identity)?;
        let policy = self.active_policy()?;
        if policy.denied(request.identity) {
            return Err(DenyReason::ExplicitDeny);
        }
        let (workspace, grants) = policy.authorize(request.identity, request.want)?;
        // A lease id is never reused, so running out of them is the same failure
        // as running out of epochs and gets the same answer.
        let Some(next_lease) = self.next_lease.checked_add(1) else {
            self.exhausted = true;
            return Err(DenyReason::EpochExhausted);
        };
        let now = self.clock.monotonic_ns();
        let ticket = Ticket::issue(
            self.next_lease,
            request,
            workspace,
            grants,
            Epochs {
                policy: self.policy_epoch,
                source: source_epoch,
                session: self.session_epoch,
            },
            now,
        );
        self.next_lease = next_lease;
        self.outstanding.retain(|_, expires| *expires > now);
        self.outstanding.insert(ticket.lease(), ticket.expires_ns());
        Ok(ticket)
    }

    fn active_policy(&self) -> Result<&CompiledPolicy, DenyReason> {
        self.policy.as_ref().ok_or(DenyReason::NoActivePolicy)
    }

    fn global_state(&self, identity: &SourceIdentity, want: Want) -> Result<(), DenyReason> {
        if self.exhausted {
            return Err(DenyReason::EpochExhausted);
        }
        if !self.active_policy()?.capture_enabled() {
            return Err(DenyReason::CaptureDisabled);
        }
        if self.paused {
            return Err(DenyReason::Paused);
        }
        if !self.session_verified {
            return Err(DenyReason::SessionUnverified);
        }
        if self.storage_blocked {
            return Err(DenyReason::StorageBlocked);
        }
        if self.os_permission_granted(identity.kind(), want) {
            Ok(())
        } else {
            Err(DenyReason::PermissionMissing)
        }
    }

    fn os_permission_granted(&self, kind: SourceKind, want: Want) -> bool {
        match want {
            Want::Text => match kind {
                SourceKind::Native => self.permissions.accessibility,
                SourceKind::Browser | SourceKind::Editor => true,
            },
            Want::Image(_) => self.permissions.screen_recording,
        }
    }

    fn retire_if_identity_changed(&mut self, source: &SourceId, identity: &SourceIdentity) {
        if self
            .sources
            .get(source)
            .is_some_and(|state| state.identity != *identity)
        {
            self.source_changed(source);
        }
    }

    /// Resolves the source epoch this request would be admitted under. Any
    /// difference from the identity last seen under this `source_id` — a new
    /// document, tab, window or process — is a new generation: the epoch moves,
    /// which invalidates every ticket already issued for the source. A
    /// difference in the enrolled part is an identity swap: the generation is
    /// retired and the request is refused.
    fn bind(
        &mut self,
        source: &SourceId,
        identity: &SourceIdentity,
    ) -> Result<SourceEpoch, DenyReason> {
        let state = self
            .sources
            .entry(source.clone())
            .or_insert_with(|| SourceState {
                epoch: SourceEpoch::ZERO,
                identity: identity.clone(),
            });
        if state.identity == *identity {
            return Ok(state.epoch);
        }
        let Some(next) = state.epoch.next() else {
            self.exhausted = true;
            return Err(DenyReason::EpochExhausted);
        };
        state.epoch = next;
        if state.identity.same_enrollment(identity) {
            state.identity = identity.clone();
            Ok(next)
        } else {
            Err(DenyReason::SourceRebound)
        }
    }

    fn bump_policy_epoch(&mut self) {
        match self.policy_epoch.next() {
            Some(next) => self.policy_epoch = next,
            None => self.exhausted = true,
        }
    }

    fn bump_session_epoch(&mut self) {
        match self.session_epoch.next() {
            Some(next) => self.session_epoch = next,
            None => self.exhausted = true,
        }
    }
}
