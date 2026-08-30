#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use audit_module::append;
use module_api::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase,
    ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult, ShellCommand, system_metrics,
};
use spin::Mutex;

pub const MAX_CONSENTS: usize = 128;
pub const MAX_ACTOR_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsentDecision {
    Pending,
    Approved,
    Denied,
}

impl ConsentDecision {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsentRecord {
    pub id: u64,
    pub plan_id: u64,
    pub binding: PlanBinding,
    pub decision: ConsentDecision,
    pub actor: String,
    pub time: u64,
}

/// Opaque identity allocated when the runtime registers a concrete plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanBinding {
    plan_id: u64,
    token: u64,
}

impl PlanBinding {
    #[must_use]
    pub const fn plan_id(self) -> u64 {
        self.plan_id
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsentError {
    InvalidPlanId,
    InvalidActor,
    PlanNotRegistered,
    PlanAlreadyRegistered,
    BindingMismatch,
    AlreadyDecided,
    CapacityReached,
    AuditUnavailable,
}

#[derive(Debug)]
pub struct ConsentStore {
    bindings: BTreeMap<u64, PlanBinding>,
    records: BTreeMap<u64, ConsentRecord>,
    next_id: u64,
    next_binding_token: u64,
}

impl Default for ConsentStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ConsentStore {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bindings: BTreeMap::new(),
            records: BTreeMap::new(),
            next_id: 1,
            next_binding_token: 1,
        }
    }

    /// Registers one concrete plan and allocates its unforgeable store token.
    ///
    /// # Errors
    ///
    /// Returns [`ConsentError`] for an invalid or duplicate identifier, or
    /// when the bounded registry or checked token counter is exhausted.
    pub fn register_plan(&mut self, plan_id: u64) -> Result<PlanBinding, ConsentError> {
        if plan_id == 0 {
            return Err(ConsentError::InvalidPlanId);
        }
        if self.bindings.contains_key(&plan_id) {
            return Err(ConsentError::PlanAlreadyRegistered);
        }
        if self.bindings.len() >= MAX_CONSENTS {
            return Err(ConsentError::CapacityReached);
        }
        let token = self.next_binding_token;
        self.next_binding_token = self
            .next_binding_token
            .checked_add(1)
            .ok_or(ConsentError::CapacityReached)?;
        let binding = PlanBinding { plan_id, token };
        self.bindings.insert(plan_id, binding);
        Ok(binding)
    }

    /// Removes an undecided binding while a failed plan creation rolls back.
    ///
    /// # Errors
    ///
    /// Returns [`ConsentError`] when the binding is absent, mismatched, or
    /// already has an immutable decision.
    pub fn unregister_plan(&mut self, binding: PlanBinding) -> Result<(), ConsentError> {
        if self.records.contains_key(&binding.plan_id) {
            return Err(ConsentError::AlreadyDecided);
        }
        match self.bindings.get(&binding.plan_id) {
            None => return Err(ConsentError::PlanNotRegistered),
            Some(registered) if *registered != binding => {
                return Err(ConsentError::BindingMismatch);
            }
            Some(_) => {}
        }
        self.bindings.remove(&binding.plan_id);
        Ok(())
    }

    /// Records the first terminal decision for a non-zero plan identifier.
    ///
    /// # Errors
    ///
    /// Returns [`ConsentError`] for invalid input, an existing decision, an
    /// exhausted store bound, or an exhausted checked identifier.
    pub fn decide(
        &mut self,
        plan_id: u64,
        decision: ConsentDecision,
        actor: &str,
        time: u64,
    ) -> Result<ConsentRecord, ConsentError> {
        if plan_id == 0 || decision == ConsentDecision::Pending {
            return Err(ConsentError::InvalidPlanId);
        }
        let binding = self
            .bindings
            .get(&plan_id)
            .copied()
            .ok_or(ConsentError::PlanNotRegistered)?;
        if actor.is_empty() || actor.len() > MAX_ACTOR_BYTES {
            return Err(ConsentError::InvalidActor);
        }
        if self.records.contains_key(&plan_id) {
            return Err(ConsentError::AlreadyDecided);
        }
        if self.records.len() >= MAX_CONSENTS {
            return Err(ConsentError::CapacityReached);
        }
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(ConsentError::CapacityReached)?;
        let record = ConsentRecord {
            id,
            plan_id,
            binding,
            decision,
            actor: actor.to_string(),
            time,
        };
        self.records.insert(plan_id, record.clone());
        Ok(record)
    }

    /// Reads a decision only for the exact registered plan identity.
    ///
    /// # Errors
    ///
    /// Returns [`ConsentError`] when the binding is absent or stale.
    pub fn decision(&self, binding: PlanBinding) -> Result<ConsentDecision, ConsentError> {
        match self.bindings.get(&binding.plan_id) {
            None => return Err(ConsentError::PlanNotRegistered),
            Some(registered) if *registered != binding => {
                return Err(ConsentError::BindingMismatch);
            }
            Some(_) => {}
        }
        Ok(self
            .records
            .get(&binding.plan_id)
            .map_or(ConsentDecision::Pending, |record| record.decision))
    }

    #[must_use]
    pub fn record(&self, plan_id: u64) -> Option<ConsentRecord> {
        self.records.get(&plan_id).cloned()
    }

    #[must_use]
    pub fn records(&self) -> Vec<ConsentRecord> {
        self.records.values().cloned().collect()
    }
}

static CONSENTS: Mutex<ConsentStore> = Mutex::new(ConsentStore::new());

fn decide(
    plan_id: u64,
    decision: ConsentDecision,
    actor: &str,
) -> Result<ConsentRecord, ConsentError> {
    if plan_id == 0 || decision == ConsentDecision::Pending {
        return Err(ConsentError::InvalidPlanId);
    }
    let time = system_metrics().uptime_ticks;
    let mut store = CONSENTS.lock();
    if !store.bindings.contains_key(&plan_id) {
        return Err(ConsentError::PlanNotRegistered);
    }
    if store.records.contains_key(&plan_id) {
        return Err(ConsentError::AlreadyDecided);
    }
    if store.records.len() >= MAX_CONSENTS {
        return Err(ConsentError::CapacityReached);
    }
    if store.next_id == u64::MAX {
        return Err(ConsentError::CapacityReached);
    }
    if actor.is_empty() || actor.len() > MAX_ACTOR_BYTES {
        return Err(ConsentError::InvalidActor);
    }
    let action = if decision == ConsentDecision::Approved {
        "consent approve"
    } else {
        "consent deny"
    };
    append(action, actor, decision.as_str(), time).map_err(|_| ConsentError::AuditUnavailable)?;
    store.decide(plan_id, decision, actor, time)
}

/// Records an audited approval in the global consent store.
///
/// # Errors
///
/// Returns [`ConsentError`] when validation, auditing, or storage fails.
pub fn approve(plan_id: u64, actor: &str) -> Result<ConsentRecord, ConsentError> {
    decide(plan_id, ConsentDecision::Approved, actor)
}

/// Records an audited denial in the global consent store.
///
/// # Errors
///
/// Returns [`ConsentError`] when validation, auditing, or storage fails.
pub fn deny(plan_id: u64, actor: &str) -> Result<ConsentRecord, ConsentError> {
    decide(plan_id, ConsentDecision::Denied, actor)
}

/// Registers a plan before it can receive an operator decision.
///
/// # Errors
///
/// Returns [`ConsentError`] for an invalid/duplicate plan or exhausted bound.
pub fn register_plan(plan_id: u64) -> Result<PlanBinding, ConsentError> {
    CONSENTS.lock().register_plan(plan_id)
}

/// Rolls back an undecided plan registration after plan creation fails.
///
/// # Errors
///
/// Returns [`ConsentError`] for an absent, stale, or already-decided binding.
pub fn unregister_plan(binding: PlanBinding) -> Result<(), ConsentError> {
    CONSENTS.lock().unregister_plan(binding)
}

/// Reads the decision only when the caller presents the plan's exact binding.
///
/// # Errors
///
/// Returns [`ConsentError`] for an absent or stale binding.
pub fn decision(binding: PlanBinding) -> Result<ConsentDecision, ConsentError> {
    CONSENTS.lock().decision(binding)
}

#[must_use]
pub fn record(plan_id: u64) -> Option<ConsentRecord> {
    CONSENTS.lock().record(plan_id)
}

#[must_use]
pub fn records() -> Vec<ConsentRecord> {
    CONSENTS.lock().records()
}

fn consent_command(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    let [operation, plan_id] = arguments else {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: consent <approve|deny> <plan-id>",
        ));
    };
    let plan_id = plan_id.parse::<u64>().map_err(|_| {
        CommandError::new(CommandErrorCode::InvalidInput, "plan id must be an integer")
    })?;
    let record = match *operation {
        "approve" => approve(plan_id, "operator"),
        "deny" => deny(plan_id, "operator"),
        _ => {
            return Err(CommandError::new(
                CommandErrorCode::InvalidArguments,
                "usage: consent <approve|deny> <plan-id>",
            ));
        }
    }
    .map_err(|error| match error {
        ConsentError::AlreadyDecided => CommandError::new(
            CommandErrorCode::InvalidState,
            "plan already has an immutable consent decision",
        ),
        ConsentError::CapacityReached => {
            CommandError::new(CommandErrorCode::ResourceExhausted, "consent store is full")
        }
        ConsentError::PlanNotRegistered | ConsentError::BindingMismatch => CommandError::new(
            CommandErrorCode::NotFound,
            "plan is not registered for consent",
        ),
        _ => CommandError::new(CommandErrorCode::InvalidInput, "consent decision failed"),
    })?;
    output.write_line(&format!(
        "plan {} {} by {}",
        record.plan_id,
        record.decision.as_str(),
        record.actor
    ));
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "consent",
    usage: "consent <approve|deny> <plan-id>",
    description: "record an immutable plan consent decision",
    handler: consent_command,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

#[allow(clippy::unnecessary_wraps)]
fn init(_context: &module_api::InitializationContext) -> ModuleResult {
    Ok(())
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "consent",
        version: env!("CARGO_PKG_VERSION"),
        description: "explicit immutable approval or denial decisions",
        kind: ModuleKind::Security,
        dependencies: &["audit"],
        optional_dependencies: &[],
        provides: &[Capability::AgentConsent],
        requires: &[Capability::AuditAppend],
        phase: InitPhase::RuntimeReady,
        configuration_schema: "operator decisions keyed by non-zero plan id",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_is_pending_then_immutable() {
        let mut store = ConsentStore::new();
        let binding = store.register_plan(7).unwrap();
        assert_eq!(store.decision(binding), Ok(ConsentDecision::Pending));
        let record = store
            .decide(7, ConsentDecision::Approved, "operator", 12)
            .unwrap();
        assert_eq!(record.plan_id, 7);
        assert_eq!(record.binding, binding);
        assert_eq!(store.decision(binding), Ok(ConsentDecision::Approved));
        assert_eq!(
            store.decide(7, ConsentDecision::Denied, "operator", 13),
            Err(ConsentError::AlreadyDecided)
        );
    }

    #[test]
    fn rejects_invalid_identifiers_and_actors() {
        let mut store = ConsentStore::new();
        assert_eq!(
            store.decide(0, ConsentDecision::Approved, "operator", 0),
            Err(ConsentError::InvalidPlanId)
        );
        assert_eq!(
            store.decide(1, ConsentDecision::Approved, "", 0),
            Err(ConsentError::PlanNotRegistered)
        );
        let binding = store.register_plan(1).unwrap();
        assert_eq!(
            store.decide(1, ConsentDecision::Approved, "", 0),
            Err(ConsentError::InvalidActor)
        );
        assert_eq!(store.unregister_plan(binding), Ok(()));
    }

    #[test]
    fn rejects_preapproval_and_stale_plan_bindings() {
        let mut store = ConsentStore::new();
        assert_eq!(
            store.decide(9, ConsentDecision::Approved, "operator", 1),
            Err(ConsentError::PlanNotRegistered)
        );
        let first = store.register_plan(9).unwrap();
        store.unregister_plan(first).unwrap();
        let replacement = store.register_plan(9).unwrap();
        assert_ne!(first, replacement);
        assert_eq!(store.decision(first), Err(ConsentError::BindingMismatch));
        store
            .decide(9, ConsentDecision::Approved, "operator", 2)
            .unwrap();
        assert_eq!(store.decision(replacement), Ok(ConsentDecision::Approved));
    }
}
