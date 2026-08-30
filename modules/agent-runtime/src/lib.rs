#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use audit_module::{AuditError, AuditReservation, append_now, finalize, reserve_now};
use consent_module::{
    ConsentDecision, ConsentError, PlanBinding, decision, register_plan, unregister_plan,
};
use module_api::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase,
    ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult, ShellCommand, system_metrics,
};
use ramfs_module::{FsError, normalize_path, write_file};
use spin::Mutex;

pub const MAX_WORKFLOWS: usize = 64;
pub const MAX_ACTION_BYTES: usize = 256;
pub const MAX_REQUESTER_BYTES: usize = 64;
pub const DEFAULT_WRITE_CONTENT: &str = "created by custom-os agent runtime\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

impl RiskLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntentStatus {
    AwaitingConsent,
    Denied,
    Executing,
    Executed,
    Failed,
}

impl IntentStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AwaitingConsent => "awaiting-consent",
            Self::Denied => "denied",
            Self::Executing => "executing",
            Self::Executed => "executed",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskStatus {
    Planned,
    Blocked,
    Executing,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent {
    pub id: u64,
    pub requested_action: String,
    pub requester: String,
    pub created_time: u64,
    pub risk_level: RiskLevel,
    pub status: IntentStatus,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Task {
    pub id: u64,
    pub intent_id: u64,
    pub action: String,
    pub required_capability: Capability,
    pub status: TaskStatus,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pub id: u64,
    pub task_ids: Vec<u64>,
    pub expected_effect: String,
    pub risk: RiskLevel,
    pub required_consent: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PlannedEffect {
    WriteRamFs { path: String, contents: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeError {
    InvalidAction,
    InvalidRequester,
    CapacityReached,
    IdentifierExhausted,
    PlanNotFound,
    ConsentRequired,
    ConsentDenied,
    AlreadyExecuted,
    ExecutionInProgress,
    RamFs(FsError),
    Audit(AuditError),
    Consent(ConsentError),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutionReceipt {
    pub plan_id: u64,
    pub effect: String,
}

#[derive(Debug)]
pub struct AgentRuntime {
    intents: BTreeMap<u64, Intent>,
    tasks: BTreeMap<u64, Task>,
    plans: BTreeMap<u64, Plan>,
    effects: BTreeMap<u64, PlannedEffect>,
    consent_bindings: BTreeMap<u64, PlanBinding>,
    next_id: u64,
}

impl Default for AgentRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentRuntime {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            intents: BTreeMap::new(),
            tasks: BTreeMap::new(),
            plans: BTreeMap::new(),
            effects: BTreeMap::new(),
            consent_bindings: BTreeMap::new(),
            next_id: 1,
        }
    }

    /// Builds one deterministic intent, task, plan, and RAMFS-only effect.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeError`] for unsupported or unbounded input, unsafe
    /// paths, capacity exhaustion, or checked identifier exhaustion.
    pub fn create_intent(
        &mut self,
        requested_action: &str,
        requester: &str,
        created_time: u64,
    ) -> Result<u64, RuntimeError> {
        if self.intents.len() >= MAX_WORKFLOWS {
            return Err(RuntimeError::CapacityReached);
        }
        if requested_action.is_empty() || requested_action.len() > MAX_ACTION_BYTES {
            return Err(RuntimeError::InvalidAction);
        }
        if requester.is_empty() || requester.len() > MAX_REQUESTER_BYTES {
            return Err(RuntimeError::InvalidRequester);
        }
        let effect = parse_effect(requested_action)?;
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(RuntimeError::IdentifierExhausted)?;
        let risk = RiskLevel::Medium;
        let expected_effect = match &effect {
            PlannedEffect::WriteRamFs { path, .. } => format!("write RAMFS file {path}"),
        };
        self.intents.insert(
            id,
            Intent {
                id,
                requested_action: requested_action.to_string(),
                requester: requester.to_string(),
                created_time,
                risk_level: risk,
                status: IntentStatus::AwaitingConsent,
            },
        );
        self.tasks.insert(
            id,
            Task {
                id,
                intent_id: id,
                action: requested_action.to_string(),
                required_capability: Capability::FilesystemWrite,
                status: TaskStatus::Planned,
            },
        );
        self.plans.insert(
            id,
            Plan {
                id,
                task_ids: vec![id],
                expected_effect,
                risk,
                required_consent: true,
            },
        );
        self.effects.insert(id, effect);
        Ok(id)
    }

    #[must_use]
    pub fn intents(&self) -> Vec<Intent> {
        self.intents.values().cloned().collect()
    }

    #[must_use]
    pub fn intent(&self, id: u64) -> Option<Intent> {
        self.intents.get(&id).cloned()
    }

    #[must_use]
    pub fn task(&self, id: u64) -> Option<Task> {
        self.tasks.get(&id).cloned()
    }

    #[must_use]
    pub fn plan(&self, id: u64) -> Option<Plan> {
        self.plans.get(&id).cloned()
    }

    fn effect(&self, id: u64) -> Option<PlannedEffect> {
        self.effects.get(&id).cloned()
    }

    fn bind_consent(&mut self, id: u64, binding: PlanBinding) -> Result<(), RuntimeError> {
        if !self.plans.contains_key(&id) || binding.plan_id() != id {
            return Err(RuntimeError::PlanNotFound);
        }
        self.consent_bindings.insert(id, binding);
        Ok(())
    }

    fn consent_binding(&self, id: u64) -> Result<PlanBinding, RuntimeError> {
        self.consent_bindings
            .get(&id)
            .copied()
            .ok_or(RuntimeError::PlanNotFound)
    }

    fn ensure_execution_ready(&self, id: u64) -> Result<(), RuntimeError> {
        let intent = self.intents.get(&id).ok_or(RuntimeError::PlanNotFound)?;
        match intent.status {
            IntentStatus::Executed => Err(RuntimeError::AlreadyExecuted),
            IntentStatus::Executing => Err(RuntimeError::ExecutionInProgress),
            IntentStatus::Denied => Err(RuntimeError::ConsentDenied),
            IntentStatus::AwaitingConsent | IntentStatus::Failed => Ok(()),
        }
    }

    fn reserve_execution<F>(
        &mut self,
        id: u64,
        reserve: F,
    ) -> Result<(PlannedEffect, AuditReservation), RuntimeError>
    where
        F: FnOnce() -> Result<AuditReservation, AuditError>,
    {
        self.ensure_execution_ready(id)?;
        let effect = self.effect(id).ok_or(RuntimeError::PlanNotFound)?;
        let reservation = reserve().map_err(RuntimeError::Audit)?;
        self.begin_execution(id)?;
        Ok((effect, reservation))
    }

    fn begin_execution(&mut self, id: u64) -> Result<(), RuntimeError> {
        let intent = self
            .intents
            .get_mut(&id)
            .ok_or(RuntimeError::PlanNotFound)?;
        match intent.status {
            IntentStatus::Executed => return Err(RuntimeError::AlreadyExecuted),
            IntentStatus::Executing => return Err(RuntimeError::ExecutionInProgress),
            IntentStatus::Denied => return Err(RuntimeError::ConsentDenied),
            IntentStatus::AwaitingConsent | IntentStatus::Failed => {}
        }
        intent.status = IntentStatus::Executing;
        if let Some(task) = self.tasks.get_mut(&id) {
            task.status = TaskStatus::Executing;
        }
        Ok(())
    }

    fn finish_execution(&mut self, id: u64, succeeded: bool) {
        if let Some(intent) = self.intents.get_mut(&id) {
            intent.status = if succeeded {
                IntentStatus::Executed
            } else {
                IntentStatus::Failed
            };
        }
        if let Some(task) = self.tasks.get_mut(&id) {
            task.status = if succeeded {
                TaskStatus::Completed
            } else {
                TaskStatus::Failed
            };
        }
    }

    fn mark_denied(&mut self, id: u64) {
        if let Some(intent) = self.intents.get_mut(&id) {
            intent.status = IntentStatus::Denied;
        }
        if let Some(task) = self.tasks.get_mut(&id) {
            task.status = TaskStatus::Blocked;
        }
    }

    fn remove_workflow(&mut self, id: u64) {
        self.intents.remove(&id);
        self.tasks.remove(&id);
        self.plans.remove(&id);
        self.effects.remove(&id);
        self.consent_bindings.remove(&id);
    }
}

fn parse_effect(action: &str) -> Result<PlannedEffect, RuntimeError> {
    let mut parts = action.split_whitespace();
    if parts.next() != Some("write") {
        return Err(RuntimeError::InvalidAction);
    }
    let path = parts.next().ok_or(RuntimeError::InvalidAction)?;
    let path = normalize_path(path).map_err(RuntimeError::RamFs)?;
    let remaining: Vec<_> = parts.collect();
    let contents = if remaining.is_empty() {
        DEFAULT_WRITE_CONTENT.to_string()
    } else {
        remaining.join(" ")
    };
    if contents.len() > ramfs_module::MAX_FILE_BYTES {
        return Err(RuntimeError::RamFs(FsError::FileTooLarge));
    }
    Ok(PlannedEffect::WriteRamFs { path, contents })
}

static RUNTIME: Mutex<AgentRuntime> = Mutex::new(AgentRuntime::new());

/// Creates and audits a workflow in the global deterministic runtime.
///
/// # Errors
///
/// Returns [`RuntimeError`] when planning, validation, capacity, or mandatory
/// audit recording fails.
pub fn create_intent(requested_action: &str, requester: &str) -> Result<u64, RuntimeError> {
    let time = system_metrics().uptime_ticks;
    let mut runtime = RUNTIME.lock();
    let id = runtime.create_intent(requested_action, requester, time)?;
    let binding = match register_plan(id) {
        Ok(binding) => binding,
        Err(error) => {
            runtime.remove_workflow(id);
            return Err(RuntimeError::Consent(error));
        }
    };
    if let Err(error) = runtime.bind_consent(id, binding) {
        let _ = unregister_plan(binding);
        runtime.remove_workflow(id);
        return Err(error);
    }
    if let Err(error) = append_now("intent create", requester, "planned") {
        let _ = unregister_plan(binding);
        runtime.remove_workflow(id);
        return Err(RuntimeError::Audit(error));
    }
    Ok(id)
}

#[must_use]
pub fn intents() -> Vec<Intent> {
    RUNTIME.lock().intents()
}

#[must_use]
pub fn plan(id: u64) -> Option<Plan> {
    RUNTIME.lock().plan(id)
}

#[must_use]
pub fn task(id: u64) -> Option<Task> {
    RUNTIME.lock().task(id)
}

/// Executes an explicitly approved plan whose sole effect is a RAMFS write.
///
/// # Errors
///
/// Returns [`RuntimeError`] for a missing or terminal plan, absent/denied
/// consent, RAMFS failure, or mandatory audit failure.
pub fn execute(id: u64) -> Result<ExecutionReceipt, RuntimeError> {
    let binding = RUNTIME.lock().consent_binding(id)?;
    match decision(binding).map_err(RuntimeError::Consent)? {
        ConsentDecision::Pending => {
            append_now("execute", "agent-runtime", "blocked: consent required")
                .map_err(RuntimeError::Audit)?;
            return Err(RuntimeError::ConsentRequired);
        }
        ConsentDecision::Denied => {
            append_now("execute", "agent-runtime", "blocked: consent denied")
                .map_err(RuntimeError::Audit)?;
            RUNTIME.lock().mark_denied(id);
            return Err(RuntimeError::ConsentDenied);
        }
        ConsentDecision::Approved => {}
    }

    let (effect, reservation) = RUNTIME
        .lock()
        .reserve_execution(id, || reserve_now("execute", "agent-runtime"))?;
    let execution = match &effect {
        PlannedEffect::WriteRamFs { path, contents } => {
            write_file(path, contents.as_bytes()).map_err(RuntimeError::RamFs)
        }
    };
    if let Err(error) = execution {
        let audit_result = finalize(reservation, "failed: RAMFS write");
        RUNTIME.lock().finish_execution(id, false);
        audit_result.map_err(RuntimeError::Audit)?;
        return Err(error);
    }
    if let Err(error) = finalize(reservation, "ok: RAMFS write") {
        RUNTIME.lock().finish_execution(id, false);
        return Err(RuntimeError::Audit(error));
    }
    RUNTIME.lock().finish_execution(id, true);
    let description = match effect {
        PlannedEffect::WriteRamFs { path, .. } => format!("wrote {path} in RAMFS"),
    };
    Ok(ExecutionReceipt {
        plan_id: id,
        effect: description,
    })
}

fn parse_id(value: &str) -> Result<u64, CommandError> {
    value.parse::<u64>().map_err(|_| {
        CommandError::new(
            CommandErrorCode::InvalidInput,
            "identifier must be an integer",
        )
    })
}

fn runtime_command_error(error: RuntimeError) -> CommandError {
    match error {
        RuntimeError::ConsentRequired => CommandError::new(
            CommandErrorCode::PermissionDenied,
            "execution requires explicit consent",
        ),
        RuntimeError::ConsentDenied => {
            CommandError::new(CommandErrorCode::PermissionDenied, "execution was denied")
        }
        RuntimeError::PlanNotFound => {
            CommandError::new(CommandErrorCode::NotFound, "plan was not found")
        }
        RuntimeError::AlreadyExecuted | RuntimeError::ExecutionInProgress => CommandError::new(
            CommandErrorCode::InvalidState,
            "plan is already executing or executed",
        ),
        RuntimeError::CapacityReached | RuntimeError::IdentifierExhausted => CommandError::new(
            CommandErrorCode::ResourceExhausted,
            "agent runtime capacity was reached",
        ),
        RuntimeError::RamFs(_) => CommandError::new(
            CommandErrorCode::InvalidInput,
            "RAMFS-only execution failed",
        ),
        RuntimeError::Audit(_) => {
            CommandError::new(CommandErrorCode::Internal, "mandatory audit append failed")
        }
        RuntimeError::Consent(_) => CommandError::new(
            CommandErrorCode::InvalidState,
            "plan consent binding is unavailable",
        ),
        RuntimeError::InvalidAction | RuntimeError::InvalidRequester => CommandError::new(
            CommandErrorCode::InvalidInput,
            "only bounded `write <ramfs-path> [text...]` intents are supported",
        ),
    }
}

fn intent_command(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    let Some(operation) = arguments.first() else {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: intent <create <action>|list>",
        ));
    };
    match *operation {
        "create" if arguments.len() >= 2 => {
            let action = arguments[1..].join(" ");
            let id = create_intent(&action, "operator").map_err(runtime_command_error)?;
            output.write_line(&format!("intent {id} created; plan {id} awaiting consent"));
            Ok(())
        }
        "list" if arguments.len() == 1 => {
            let intents = intents();
            if intents.is_empty() {
                output.write_line("no intents");
            }
            for intent in intents {
                output.write_line(&format!(
                    "{} requester={} risk={} status={} action={}",
                    intent.id,
                    intent.requester,
                    intent.risk_level.as_str(),
                    intent.status.as_str(),
                    intent.requested_action
                ));
            }
            Ok(())
        }
        _ => Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: intent <create <action>|list>",
        )),
    }
}

fn plan_command(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    let ["show", id] = arguments else {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: plan show <id>",
        ));
    };
    let id = parse_id(id)?;
    let plan = plan(id)
        .ok_or_else(|| CommandError::new(CommandErrorCode::NotFound, "plan was not found"))?;
    output.write_line(&format!(
        "plan {} risk={} consent={} effect={}",
        plan.id,
        plan.risk.as_str(),
        plan.required_consent,
        plan.expected_effect
    ));
    for task_id in plan.task_ids {
        if let Some(task) = task(task_id) {
            output.write_line(&format!(
                "  task {} intent={} capability={} status={:?} action={}",
                task.id,
                task.intent_id,
                task.required_capability.as_str(),
                task.status,
                task.action
            ));
        }
    }
    Ok(())
}

fn execute_command(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    let [id] = arguments else {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: execute <plan-id>",
        ));
    };
    let receipt = execute(parse_id(id)?).map_err(runtime_command_error)?;
    output.write_line(&format!(
        "plan {} executed: {}",
        receipt.plan_id, receipt.effect
    ));
    Ok(())
}

static COMMANDS: [ShellCommand; 3] = [
    ShellCommand {
        name: "execute",
        usage: "execute <plan-id>",
        description: "execute an approved RAMFS-only plan",
        handler: execute_command,
    },
    ShellCommand {
        name: "intent",
        usage: "intent <create <action>|list>",
        description: "create or list deterministic intents",
        handler: intent_command,
    },
    ShellCommand {
        name: "plan",
        usage: "plan show <id>",
        description: "show a deterministic plan",
        handler: plan_command,
    },
];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

#[allow(clippy::unnecessary_wraps)]
fn init(_context: &module_api::InitializationContext) -> ModuleResult {
    Ok(())
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "agent-runtime",
        version: env!("CARGO_PKG_VERSION"),
        description: "deterministic consent-gated RAMFS-only agent runtime",
        kind: ModuleKind::Runtime,
        dependencies: &["ramfs", "consent", "audit"],
        optional_dependencies: &[],
        provides: &[Capability::AgentIntent],
        requires: &[
            Capability::FilesystemWrite,
            Capability::AgentConsent,
            Capability::AuditAppend,
        ],
        phase: InitPhase::RuntimeReady,
        configuration_schema: "write intents only; fixed 64-workflow bound",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;
    use audit_module::AuditLog;

    #[derive(Default)]
    struct Buffer(String);

    impl CommandOutput for Buffer {
        fn write_str(&mut self, text: &str) {
            self.0.push_str(text);
        }

        fn clear(&mut self) {
            self.0.clear();
        }
    }

    #[test]
    fn creates_deterministic_intent_task_and_plan() {
        let mut runtime = AgentRuntime::new();
        let id = runtime
            .create_intent("write demo.txt hello", "tester", 42)
            .unwrap();
        assert_eq!(id, 1);
        assert_eq!(runtime.intent(id).unwrap().created_time, 42);
        assert_eq!(
            runtime.task(id).unwrap().required_capability,
            Capability::FilesystemWrite
        );
        assert_eq!(runtime.plan(id).unwrap().task_ids, [id]);
    }

    #[test]
    fn shell_workflow_requires_approval_before_ramfs_execution() {
        static MODULES: [&ModuleRegistration; 5] = [
            &shell_module::REGISTRATION,
            &ramfs_module::REGISTRATION,
            &audit_module::REGISTRATION,
            &consent_module::REGISTRATION,
            &REGISTRATION,
        ];
        for module in MODULES {
            let context = module_api::initialization_context(
                module.metadata.name,
                module_api::RuntimeInfo::DEVELOPMENT,
                None,
            );
            (module.init)(&context).unwrap();
        }
        shell_module::install_commands(&MODULES).unwrap();
        let mut output = Buffer::default();

        shell_module::execute_line("intent create \"write gated.txt\"", &mut output).unwrap();
        let denied = shell_module::execute_line("execute 1", &mut output).unwrap_err();
        assert_eq!(denied.code, CommandErrorCode::PermissionDenied);
        assert_eq!(
            ramfs_module::read_file("/gated.txt"),
            Err(FsError::NotFound)
        );

        shell_module::execute_line("plan show 1", &mut output).unwrap();
        shell_module::execute_line("consent approve 1", &mut output).unwrap();
        shell_module::execute_line("execute 1", &mut output).unwrap();
        shell_module::execute_line("intent list", &mut output).unwrap();
        shell_module::execute_line("audit", &mut output).unwrap();
        assert_eq!(
            ramfs_module::read_file("/gated.txt").unwrap(),
            DEFAULT_WRITE_CONTENT.as_bytes()
        );
        assert_eq!(
            RUNTIME.lock().intent(1).unwrap().status,
            IntentStatus::Executed
        );
        assert!(output.0.contains("awaiting consent"));
        assert!(output.0.contains("plan 1 approved"));
        assert!(output.0.contains("plan 1 executed"));
        assert!(output.0.contains("status=executed"));
        assert!(output.0.contains("action=execute"));

        shell_module::execute_line("intent create \"write denied.txt\"", &mut output).unwrap();
        shell_module::execute_line("consent deny 2", &mut output).unwrap();
        let denied = shell_module::execute_line("execute 2", &mut output).unwrap_err();
        assert_eq!(denied.code, CommandErrorCode::PermissionDenied);
        assert_eq!(
            ramfs_module::read_file("/denied.txt"),
            Err(FsError::NotFound)
        );
        assert_eq!(
            RUNTIME.lock().intent(2).unwrap().status,
            IntentStatus::Denied
        );
    }

    #[test]
    fn rejects_non_ramfs_actions_and_traversal() {
        let mut runtime = AgentRuntime::new();
        assert_eq!(
            runtime.create_intent("network fetch example.com", "tester", 0),
            Err(RuntimeError::InvalidAction)
        );
        assert_eq!(
            runtime.create_intent("write ../../host-secret", "tester", 0),
            Err(RuntimeError::RamFs(FsError::InvalidComponent))
        );
    }

    #[test]
    fn audit_capacity_failure_prevents_effect_and_state_mutation() {
        let mut runtime = AgentRuntime::new();
        let id = runtime
            .create_intent("write capacity-bound.txt must-not-exist", "tester", 0)
            .unwrap();
        let mut audit = AuditLog::new();
        for tick in 0..audit_module::MAX_EVENTS {
            audit.append("fill", "test", "ok", tick as u64).unwrap();
        }
        let mut filesystem = ramfs_module::RamFs::new();
        filesystem.initialize().unwrap();

        let reservation =
            runtime.reserve_execution(id, || audit.reserve("execute", "agent-runtime", 1));
        if let Ok((PlannedEffect::WriteRamFs { path, contents }, _)) = &reservation {
            filesystem.write_file(path, contents.as_bytes()).unwrap();
        }

        assert_eq!(
            reservation,
            Err(RuntimeError::Audit(AuditError::CapacityReached))
        );
        assert_eq!(
            filesystem.read_file("/capacity-bound.txt"),
            Err(FsError::NotFound)
        );
        assert_eq!(
            runtime.intent(id).unwrap().status,
            IntentStatus::AwaitingConsent
        );
        assert_eq!(runtime.task(id).unwrap().status, TaskStatus::Planned);
    }
}
