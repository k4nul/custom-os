use custom_os_module_audit_stats::REGISTRATION;
use custom_os_module_sdk::{
    API_VERSION, API_VERSION_MAJOR, Capability, CommandErrorCode, CommandOutput, CommandsProvider,
    InitPhase, ModuleInit, ModuleKind, ModuleRegistration,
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
fn registration_matches_the_public_sdk_contract() {
    let _: &ModuleRegistration = &REGISTRATION;
    let _: ModuleInit = REGISTRATION.init;
    let _: CommandsProvider = REGISTRATION.commands;

    assert_eq!((API_VERSION_MAJOR, API_VERSION), (1, "1.0.0"));
    assert_eq!(REGISTRATION.metadata.name, "audit-stats");
    assert_eq!(REGISTRATION.metadata.version, "0.1.0");
    assert_eq!(REGISTRATION.metadata.kind, ModuleKind::ShellCommand);
    assert_eq!(
        REGISTRATION.metadata.requires,
        &[Capability::AuditAppend, Capability::ShellCommands]
    );
    assert_eq!(REGISTRATION.metadata.phase, InitPhase::UserInterfaceReady);
    assert_eq!((REGISTRATION.commands)()[0].name, "audit-stats");
}

#[test]
fn command_reads_public_status_without_mutating_it() {
    let command = &(REGISTRATION.commands)()[0];
    let mut output = Output::default();

    (command.handler)(&[], &mut output).unwrap();
    assert_eq!(output.0, "audit-stats: audit module state unavailable\n");

    let error = (command.handler)(&["unexpected"], &mut output).unwrap_err();
    assert_eq!(error.code, CommandErrorCode::InvalidArguments);
}
