#![no_std]
#![forbid(unsafe_code)]

use custom_os_module_sdk::{
    Capability, CommandOutput, CommandResult, InitPhase, InitializationContext, ModuleKind,
    ModuleMetadata, ModuleRegistration, ModuleResult, ShellCommand,
};

fn init(_context: &InitializationContext) -> ModuleResult {
    Ok(())
}

fn run(_arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    output.write_line("{{MODULE_NAME}} command executed");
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
        description: "User-defined {{MODULE_NAME}} shell command.",
        kind: ModuleKind::ShellCommand,
        dependencies: &["shell"],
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
    fn command_is_registered_and_executable() {
        let mut output = Output::default();
        (COMMANDS[0].handler)(&[], &mut output).unwrap();
        assert!(output.0.contains("command executed"));
    }
}
