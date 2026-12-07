//! Scripted stand-in for the policy authority. Not the §5.2 evaluator.
//! Issues and spends leases so the runtime can be tested against the contract
//! surface.

use std::collections::BTreeMap;

use super::admission::{Decision, DenyReason, Request, Ticket};
use super::epoch::{Epochs, PolicyEpoch, SessionEpoch, SourceEpoch};
use super::identity::SourceIdentity;
use super::ids::{GrantId, SourceId, WorkspaceId};

enum Script {
    Closed,
    Deny(DenyReason),
    Admit,
}

struct SourceState {
    epoch: SourceEpoch,
    identity: SourceIdentity,
}

pub struct ScriptedGate {
    now_ns: u64,
    script: Script,
    paused: bool,
    session_verified: bool,
    policy_epoch: PolicyEpoch,
    session_epoch: SessionEpoch,
    sources: BTreeMap<SourceId, SourceState>,
    outstanding: BTreeMap<u64, u64>,
    next_lease: u64,
    workspace: WorkspaceId,
    grants: Vec<GrantId>,
}

impl ScriptedGate {
    pub fn closed() -> Self {
        Self::new(Script::Closed, true, false)
    }

    pub fn denying(reason: DenyReason) -> Self {
        Self::new(Script::Deny(reason), false, true)
    }

    pub fn admitting() -> Self {
        Self::new(Script::Admit, false, true)
    }

    fn new(script: Script, paused: bool, session_verified: bool) -> Self {
        Self {
            now_ns: 0,
            script,
            paused,
            session_verified,
            policy_epoch: PolicyEpoch::ZERO,
            session_epoch: SessionEpoch::ZERO,
            sources: BTreeMap::new(),
            outstanding: BTreeMap::new(),
            next_lease: 0,
            workspace: WorkspaceId::parse("personal").expect("fixture workspace"),
            grants: vec![GrantId::parse("fixture-text").expect("fixture grant")],
        }
    }

    pub fn set_now_ns(&mut self, now_ns: u64) {
        self.now_ns = now_ns;
    }

    pub fn now_ns(&self) -> u64 {
        self.now_ns
    }

    /// Pin a source at a chosen generation so the runtime can run the
    /// epoch-7 late-callback example from the contract.
    pub fn enroll(&mut self, source: SourceId, identity: SourceIdentity, epoch: SourceEpoch) {
        self.sources
            .entry(source)
            .or_insert(SourceState { epoch, identity });
    }

    pub fn source_changed(&mut self, source: &SourceId) {
        if let Some(state) = self.sources.get_mut(source)
            && let Some(next) = state.epoch.next()
        {
            state.epoch = next;
        }
    }

    pub fn policy_epoch(&self) -> PolicyEpoch {
        self.policy_epoch
    }

    pub fn source_epoch(&self, source: &SourceId) -> Option<SourceEpoch> {
        self.sources.get(source).map(|state| state.epoch)
    }

    pub fn pause(&mut self) -> PolicyEpoch {
        self.paused = true;
        self.session_verified = false;
        if let Some(next) = self.policy_epoch.next() {
            self.policy_epoch = next;
        }
        self.policy_epoch
    }

    pub fn retire_generation(&mut self) -> PolicyEpoch {
        if let Some(next) = self.policy_epoch.next() {
            self.policy_epoch = next;
        }
        self.policy_epoch
    }

    pub fn session_verified(&self) -> bool {
        self.session_verified
    }

    pub fn verify_session(&mut self) {
        self.session_verified = true;
        if let Some(next) = self.session_epoch.next() {
            self.session_epoch = next;
        }
    }

    pub fn resume(&mut self) -> Result<(), DenyReason> {
        if !self.session_verified {
            return Err(DenyReason::SessionUnverified);
        }
        if !self.paused {
            return Ok(());
        }
        let Some(nexts) = self
            .sources
            .values()
            .map(|state| state.epoch.next().filter(|next| *next != SourceEpoch::MAX))
            .collect::<Option<Vec<_>>>()
        else {
            return Err(DenyReason::EpochExhausted);
        };
        for (state, next) in self.sources.values_mut().zip(nexts) {
            state.epoch = next;
        }
        if let Some(next) = self.policy_epoch.next() {
            self.policy_epoch = next;
        }
        self.paused = false;
        Ok(())
    }

    pub fn admit(&mut self, request: &Request<'_>) -> Decision {
        match self.evaluate(request) {
            Ok(ticket) => Decision::Admit(ticket),
            Err(reason) => Decision::Deny(reason),
        }
    }

    pub fn claim(&mut self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        self.validate(ticket, identity)?;
        match self.outstanding.remove(&ticket.lease()) {
            Some(_) => Ok(()),
            None => Err(DenyReason::LeaseConsumed),
        }
    }

    pub fn cancel_lease(&mut self, ticket: &Ticket) {
        self.outstanding.remove(&ticket.lease());
    }

    pub fn outstanding_count(&self) -> usize {
        self.outstanding.len()
    }

    /// Writer recheck at commit. The lease was already spent at claim.
    pub fn recheck(&self, source: &SourceId, epochs: Epochs) -> Result<(), DenyReason> {
        if self.paused {
            return Err(DenyReason::Paused);
        }
        if !self.session_verified {
            return Err(DenyReason::SessionUnverified);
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

    pub fn validate(&self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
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
        if ticket.is_expired(self.now_ns) {
            return Err(DenyReason::TicketExpired);
        }
        Ok(())
    }

    fn evaluate(&mut self, request: &Request<'_>) -> Result<Ticket, DenyReason> {
        if matches!(self.script, Script::Closed) {
            return Err(DenyReason::NoActivePolicy);
        }
        if self.paused {
            return Err(DenyReason::Paused);
        }
        if !self.session_verified {
            return Err(DenyReason::SessionUnverified);
        }
        if let Script::Deny(reason) = self.script {
            return Err(reason);
        }
        if request.identity.validate().is_err() {
            return Err(DenyReason::InvalidIdentity);
        }
        let source_epoch = self.bind(request.source, request.identity)?;
        let Some(next_lease) = self.next_lease.checked_add(1) else {
            return Err(DenyReason::EpochExhausted);
        };
        let ticket = Ticket::issue(
            self.next_lease,
            request,
            self.workspace.clone(),
            self.grants.clone(),
            Epochs {
                policy: self.policy_epoch,
                source: source_epoch,
                session: self.session_epoch,
            },
            self.now_ns,
        );
        self.next_lease = next_lease;
        self.outstanding.retain(|_, expires| *expires > self.now_ns);
        self.outstanding.insert(ticket.lease(), ticket.expires_ns());
        Ok(ticket)
    }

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
            // A generation at the ceiling cannot be retired. Issuing under it
            // would leave a ticket that pause-by-source-epoch cannot invalidate.
            if state.epoch == SourceEpoch::MAX {
                return Err(DenyReason::EpochExhausted);
            }
            return Ok(state.epoch);
        }
        let Some(next) = state.epoch.next() else {
            return Err(DenyReason::EpochExhausted);
        };
        state.epoch = next;
        if state.identity.same_enrollment(identity) {
            state.identity = identity.clone();
            if next == SourceEpoch::MAX {
                return Err(DenyReason::EpochExhausted);
            }
            Ok(next)
        } else {
            Err(DenyReason::SourceRebound)
        }
    }
}

impl super::gate::Gate for ScriptedGate {
    fn admit(&mut self, request: &Request<'_>) -> Decision {
        ScriptedGate::admit(self, request)
    }
    fn claim(&mut self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        ScriptedGate::claim(self, ticket, identity)
    }
    fn cancel_lease(&mut self, ticket: &Ticket) {
        ScriptedGate::cancel_lease(self, ticket)
    }
    fn validate(&self, ticket: &Ticket, identity: &SourceIdentity) -> Result<(), DenyReason> {
        ScriptedGate::validate(self, ticket, identity)
    }
    fn recheck(&self, source: &SourceId, epochs: Epochs) -> Result<(), DenyReason> {
        ScriptedGate::recheck(self, source, epochs)
    }
    fn pause(&mut self) -> PolicyEpoch {
        ScriptedGate::pause(self)
    }
    fn retire_generation(&mut self) -> PolicyEpoch {
        ScriptedGate::retire_generation(self)
    }
    fn resume(&mut self) -> Result<(), DenyReason> {
        ScriptedGate::resume(self)
    }
    fn paused(&self) -> bool {
        self.paused
    }
    fn policy_epoch(&self) -> PolicyEpoch {
        ScriptedGate::policy_epoch(self)
    }
    fn session_verified(&self) -> bool {
        ScriptedGate::session_verified(self)
    }
    fn now_ns(&self) -> u64 {
        ScriptedGate::now_ns(self)
    }
}
