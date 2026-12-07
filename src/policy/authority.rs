//! Live policy authority: the only component that issues or revokes a lease.

use std::collections::BTreeMap;

use super::admission::{Decision, DenyReason, Request, Ticket, Want};
use super::clock::Clock;
use super::document::{CompiledPolicy, PolicyError};
use super::epoch::{Epochs, PolicyEpoch, SessionEpoch, SourceEpoch};
use super::identity::SourceIdentity;
use super::ids::{SourceId, SourceKind};

/// Last-observed OS permissions. Both default absent, which denies.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
}

/// Owner-visible authority state. `capturing`/`degraded` belong to the runtime.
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
    session_deadline_ns: Option<u64>,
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
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            policy: None,
            paused: true,
            session_verified: false,
            session_deadline_ns: None,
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

    /// On failure the previously active policy is unchanged.
    pub fn activate_policy(&mut self, json: &str) -> Result<(), PolicyError> {
        let compiled = CompiledPolicy::compile(json)?;
        self.policy = Some(compiled);
        self.bump_policy_epoch();
        Ok(())
    }

    /// Closes admission and retires the generation. The runtime drains; this
    /// call does not acknowledge pause.
    pub fn pause(&mut self) -> PolicyEpoch {
        self.paused = true;
        self.session_verified = false;
        self.bump_policy_epoch();
        self.policy_epoch
    }

    /// Retire live tickets without pausing. Admission stays open for a fresh
    /// generation; outstanding epochs no longer recheck.
    pub fn retire_generation(&mut self) -> PolicyEpoch {
        self.bump_policy_epoch();
        self.policy_epoch
    }

    /// Requires a session verified after the blocking transition.
    pub fn resume(&mut self) -> Result<(), DenyReason> {
        if self.exhausted {
            return Err(DenyReason::EpochExhausted);
        }
        if !self.session_verified() {
            return Err(DenyReason::SessionUnverified);
        }
        if self.paused {
            if !self.retire_sources() {
                return Err(DenyReason::EpochExhausted);
            }
            self.paused = false;
        }
        self.bump_policy_epoch();
        Ok(())
    }

    /// Any observed session transition, including apparent resume.
    pub fn session_transition(&mut self) {
        self.session_verified = false;
        self.bump_session_epoch();
    }

    pub fn verify_session(&mut self) {
        self.session_verified = true;
        self.bump_session_epoch();
    }

    /// Bound a session in this authority's monotonic clock domain. A later call
    /// can shorten the bound, never extend it or revive an expired session.
    pub fn restrict_session_deadline(&mut self, deadline_ns: u64) {
        self.session_deadline_ns = Some(
            self.session_deadline_ns
                .map_or(deadline_ns, |previous| previous.min(deadline_ns)),
        );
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

    /// Entering blocked revokes outstanding leases so a pre-block capture cannot
    /// commit after recovery.
    pub fn set_storage_blocked(&mut self, blocked: bool) {
        if blocked && !self.storage_blocked {
            self.bump_policy_epoch();
        }
        self.storage_blocked = blocked;
    }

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
        } else if !self.session_verified() {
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

    pub fn admission_open(&self) -> bool {
        !self.exhausted
            && !self.paused
            && self.session_verified()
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

    pub fn session_verified(&self) -> bool {
        self.session_verified
            && self
                .session_deadline_ns
                .is_none_or(|deadline| self.clock.monotonic_ns() < deadline)
    }

    pub fn now_ns(&self) -> u64 {
        self.clock.monotonic_ns()
    }

    pub fn cancel_lease(&mut self, ticket: &Ticket) {
        self.outstanding.remove(&ticket.lease());
    }

    /// Writer recheck at commit. The lease was already spent at claim.
    pub fn recheck(&self, source: &SourceId, epochs: Epochs) -> Result<(), DenyReason> {
        if self.exhausted {
            return Err(DenyReason::EpochExhausted);
        }
        if self.paused {
            return Err(DenyReason::Paused);
        }
        if !self.session_verified() {
            return Err(DenyReason::SessionUnverified);
        }
        if self.storage_blocked {
            return Err(DenyReason::StorageBlocked);
        }
        if epochs.session != self.session_epoch {
            return Err(DenyReason::SessionUnverified);
        }
        if epochs.policy != self.policy_epoch {
            return Err(DenyReason::EpochChanged);
        }
        match self.sources.get(source) {
            Some(state) if state.epoch == epochs.source => Ok(()),
            _ => Err(DenyReason::SourceChanged),
        }
    }

    pub fn admit(&mut self, request: &Request<'_>) -> Decision {
        match self.evaluate(request) {
            Ok(ticket) => Decision::Admit(ticket),
            Err(reason) => Decision::Deny(reason),
        }
    }

    /// Spends the one read. `identity` must be the admitted identity, not merely
    /// the same enrollment: a source epoch only moves once the authority has
    /// observed the change. A second claim is refused even if policy is unchanged.
    pub fn claim(&mut self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        self.validate(ticket, identity)?;
        match self.outstanding.remove(&ticket.lease()) {
            Some(_) => Ok(()),
            None => Err(DenyReason::LeaseConsumed),
        }
    }

    /// Recheck after read/projection, and the late-callback answer. Idempotent;
    /// does not spend the lease.
    pub fn validate(&self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        if self.exhausted {
            return Err(DenyReason::EpochExhausted);
        }
        if self.paused {
            return Err(DenyReason::Paused);
        }
        if !self.session_verified() {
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
        if !self.session_verified() {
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
                SourceKind::Browser | SourceKind::Editor | SourceKind::Agent => true,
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

    /// Any difference from the last identity under this `source_id` is a new
    /// generation. A difference in the enrolled part is an identity swap: refuse.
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

    fn retire_sources(&mut self) -> bool {
        let mut nexts = Vec::with_capacity(self.sources.len());
        for state in self.sources.values() {
            match state.epoch.next() {
                Some(next) => nexts.push(next),
                None => {
                    self.exhausted = true;
                    return false;
                }
            }
        }
        for (state, next) in self.sources.values_mut().zip(nexts) {
            state.epoch = next;
        }
        true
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

impl<C: Clock> super::gate::Gate for PolicyAuthority<C> {
    fn admit(&mut self, request: &Request<'_>) -> Decision {
        PolicyAuthority::admit(self, request)
    }
    fn claim(&mut self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        PolicyAuthority::claim(self, ticket, identity)
    }
    fn cancel_lease(&mut self, ticket: &Ticket) {
        PolicyAuthority::cancel_lease(self, ticket)
    }
    fn validate(&self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        PolicyAuthority::validate(self, ticket, identity)
    }
    fn recheck(&self, source: &SourceId, epochs: Epochs) -> Result<(), DenyReason> {
        PolicyAuthority::recheck(self, source, epochs)
    }
    fn pause(&mut self) -> PolicyEpoch {
        PolicyAuthority::pause(self)
    }
    fn retire_generation(&mut self) -> PolicyEpoch {
        PolicyAuthority::retire_generation(self)
    }
    fn resume(&mut self) -> Result<(), DenyReason> {
        PolicyAuthority::resume(self)
    }
    fn paused(&self) -> bool {
        self.paused
    }
    fn policy_epoch(&self) -> PolicyEpoch {
        PolicyAuthority::policy_epoch(self)
    }
    fn session_verified(&self) -> bool {
        PolicyAuthority::session_verified(self)
    }
    fn now_ns(&self) -> u64 {
        PolicyAuthority::now_ns(self)
    }
}
