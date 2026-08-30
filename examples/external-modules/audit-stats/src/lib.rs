#![no_std]
#![forbid(unsafe_code)]

use custom_os_module_sdk::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase, InitState,
    InitializationContext, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand, initialization_records,
};

#[allow(clippy::unnecessary_wraps, reason = "ModuleInit requires ModuleResult")]
fn init(context: &InitializationContext) -> ModuleResult {
    custom_os_module_sdk::info!(context, "EXTERNAL MODULE READY: audit-stats");
    Ok(())
}

fn audit_stats(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if !arguments.is_empty() {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: audit-stats",
        ));
    }

    let audit_state = initialization_records()
        .into_iter()
        .find(|record| record.module == "audit")
        .map(|record| record.state);
    match audit_state {
        Some(InitState::Succeeded) => output.write_line("audit-stats: audit module initialized"),
        Some(InitState::Failed(_)) => {
            output.write_line("audit-stats: audit module initialization failed");
        }
        None => output.write_line("audit-stats: audit module state unavailable"),
    }
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "audit-stats",
    usage: "audit-stats",
    description: "show the audit provider's initialization status",
    handler: audit_stats,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

pub static REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "audit-stats",
        version: "0.1.0",
        description: "Read-only audit provider status through the public module SDK",
        kind: ModuleKind::ShellCommand,
        dependencies: &[],
        optional_dependencies: &[],
        provides: &[],
        requires: &[Capability::AuditAppend, Capability::ShellCommands],
        phase: InitPhase::UserInterfaceReady,
        configuration_schema: "none",
    },
    init,
    commands,
};
