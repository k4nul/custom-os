#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use custom_os_module_sdk::{
    Capability, CommandOutput, CommandResult, InitPhase, InitializationContext, ModuleKind,
    ModuleMetadata, ModuleRegistration, ModuleResult, ShellCommand,
};

fn init(_context: &InitializationContext) -> ModuleResult {
    Ok(())
}

fn hello(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if arguments.is_empty() {
        output.write_line("hello from {{DISPLAY_NAME}}");
    } else {
        let mut message = String::new();
        for (index, argument) in arguments.iter().enumerate() {
            if index > 0 {
                message.push(' ');
            }
            message.push_str(argument);
        }
        output.write_line(&message);
    }
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "hello",
    usage: "hello [text...]",
    description: "Print the generated project's example greeting.",
    handler: hello,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "hello",
        version: "0.1.0",
        description: "Example user-defined shell command.",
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
    fn greeting_is_registered_and_executable() {
        let mut output = Output::default();
        (COMMANDS[0].handler)(&[], &mut output).unwrap();
        assert!(output.0.contains("hello from"));
    }
}
