use custom_os_module_sdk::prelude::*;

#[allow(clippy::unnecessary_wraps, reason = "ModuleInit requires ModuleResult")]
fn init(context: &InitializationContext) -> ModuleResult {
    custom_os_module_sdk::info!(context, "initialized");
    Ok(())
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "CommandHandler requires CommandResult"
)]
fn run(_arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    output.write_line("external command executed");
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "external",
    usage: "external",
    description: "Exercise an SDK-authored command.",
    handler: run,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "external",
        version: "0.2.0",
        description: "Representative external module",
        kind: ModuleKind::ShellCommand,
        dependencies: &["shell"],
        optional_dependencies: &[],
        provides: &[Capability::Custom("external.command")],
        requires: &[Capability::ShellCommands],
        phase: InitPhase::UserInterfaceReady,
        configuration_schema: "message: string",
    },
    init,
    commands,
};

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
fn prelude_supports_a_complete_static_registration() {
    assert_eq!((API_VERSION_MAJOR, API_VERSION), (1, "1.0.0"));
    assert_eq!(REGISTRATION.metadata.name, "external");
    let _: ModuleInit = REGISTRATION.init;

    let mut output = Output::default();
    ((REGISTRATION.commands)()[0].handler)(&[], &mut output).unwrap();
    assert_eq!(output.0, "external command executed\n");
}

#[test]
fn read_only_runtime_queries_are_available() {
    let _: Option<RuntimeInfo> = runtime_info();
    let _: Option<&'static str> = module_configuration("external");
    let _: Vec<InitRecord> = initialization_records();
    let _: SystemMetrics = system_metrics();
}
