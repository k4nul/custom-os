#![no_std]
#![forbid(unsafe_code)]

use custom_os_module_sdk::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase,
    InitializationContext, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand, module_configuration,
};

#[allow(clippy::unnecessary_wraps, reason = "ModuleInit requires ModuleResult")]
fn init(context: &InitializationContext) -> ModuleResult {
    custom_os_module_sdk::info!(context, "EXTERNAL MODULE READY: greeting");
    if let Some(configuration) = context.configuration() {
        custom_os_module_sdk::debug!(context, "validated configuration: {configuration}");
    }
    Ok(())
}

fn greet(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if !arguments.is_empty() {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: greet",
        ));
    }

    output.write_line("hello from external module");
    if let Some(configuration) = module_configuration("greeting") {
        output.write_line("Active validated configuration:");
        output.write_line(configuration);
    }
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "greet",
    usage: "greet",
    description: "print a greeting and the active validated module configuration",
    handler: greet,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "greeting",
        version: env!("CARGO_PKG_VERSION"),
        description: "A configurable external greeting shell command.",
        kind: ModuleKind::ShellCommand,
        dependencies: &[],
        optional_dependencies: &[],
        provides: &[],
        requires: &[Capability::ShellCommands],
        phase: InitPhase::UserInterfaceReady,
        configuration_schema: "salutation: string (default: Hello)",
    },
    init,
    commands,
};
