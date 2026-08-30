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

    let salutation = module_configuration("greeting")
        .and_then(configured_salutation)
        .unwrap_or("hello from external module");
    output.write_line(salutation);
    Ok(())
}

fn configured_salutation(configuration: &'static str) -> Option<&'static str> {
    configuration.lines().find_map(|line| {
        line.strip_prefix("salutation = \"")
            .and_then(|value| value.strip_suffix('"'))
    })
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
        configuration_schema: "salutation: string (default: hello from external module)",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::configured_salutation;

    #[test]
    fn reads_the_host_validated_salutation() {
        assert_eq!(
            configured_salutation("salutation = \"hello from configuration\"\n"),
            Some("hello from configuration")
        );
        assert_eq!(configured_salutation("other = \"value\"\n"), None);
    }
}
