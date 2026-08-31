#![no_std]
#![forbid(unsafe_code)]

use custom_os_module_sdk::{
    Capability, CommandOutput, CommandResult, InitPhase, InitializationContext, ModuleKind,
    ModuleMetadata, ModuleRegistration, ModuleResult, ShellCommand,
};

#[allow(clippy::unnecessary_wraps, reason = "ModuleInit requires ModuleResult")]
fn init(context: &InitializationContext) -> ModuleResult {
    custom_os_module_sdk::info!(context, "EXTERNAL MODULE READY: {{MODULE_NAME}}");
    Ok(())
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "CommandHandler requires CommandResult"
)]
fn run(_arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    output.write_line("hello from {{MODULE_NAME}}");
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "{{MODULE_NAME}}",
    usage: "{{MODULE_NAME}}",
    description: "Run the generated {{MODULE_NAME}} command.",
    handler: run,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "{{MODULE_NAME}}",
        version: "0.1.0",
        description: "An external {{MODULE_NAME}} shell command.",
        kind: ModuleKind::ShellCommand,
        dependencies: &[],
        optional_dependencies: &[],
        provides: &[],
        requires: &[Capability::ShellCommands],
        phase: InitPhase::UserInterfaceReady,
        configuration_schema: "none",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    extern crate alloc;

    use alloc::string::String;

    use super::*;

    #[derive(Default)]
    struct Output(String);

    impl CommandOutput for Output {
        fn write_str(&mut self, text: &str) {
            self.0.push_str(text);
        }

        fn clear(&mut self) {
            self.0.clear();
        }
    }

    #[test]
    fn sample_command_is_registered_and_executable() {
        let commands = (REGISTRATION.commands)();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "{{MODULE_NAME}}");

        let mut output = Output::default();
        (commands[0].handler)(&[], &mut output).unwrap();
        assert_eq!(output.0, "hello from {{MODULE_NAME}}\n");
    }
}
