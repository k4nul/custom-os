use custom_os_module_greeting::REGISTRATION;
use custom_os_module_sdk::{
    API_VERSION, API_VERSION_MAJOR, Capability, CommandErrorCode, CommandOutput, CommandsProvider,
    ModuleInit, ModuleRegistration,
};

const CARGO_MANIFEST: &str = include_str!("../Cargo.toml");
const MODULE_MANIFEST: &str = include_str!("../custom-os-module.toml");
const MODULE_SOURCE: &str = include_str!("../src/lib.rs");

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
    assert_eq!(REGISTRATION.metadata.name, "greeting");
    assert_eq!(REGISTRATION.metadata.requires, &[Capability::ShellCommands]);
    assert_eq!((REGISTRATION.commands)()[0].name, "greet");
}

#[test]
fn greet_is_read_only_and_rejects_arguments() {
    let command = (REGISTRATION.commands)()[0];
    let mut output = Output::default();
    (command.handler)(&[], &mut output).unwrap();
    assert_eq!(output.0, "hello from external module\n");

    let error = (command.handler)(&["unexpected"], &mut output).unwrap_err();
    assert_eq!(error.code, CommandErrorCode::InvalidArguments);
}

#[test]
fn source_emits_the_readiness_marker_and_reads_configuration() {
    assert!(MODULE_SOURCE.contains("EXTERNAL MODULE READY: greeting"));
    assert!(MODULE_SOURCE.contains("context.configuration()"));
    assert!(MODULE_SOURCE.contains("module_configuration(\"greeting\")"));
    assert!(!MODULE_SOURCE.contains("module_api"));
}

#[test]
fn package_is_standalone_and_schema_two() {
    assert!(CARGO_MANIFEST.contains("\n[workspace]\n"));
    let dependencies = CARGO_MANIFEST
        .split("[dependencies]")
        .nth(1)
        .unwrap()
        .split("[workspace]")
        .next()
        .unwrap();
    assert_eq!(dependencies.trim(), "custom-os-module-sdk = \"=0.2.0\"");
    assert!(MODULE_MANIFEST.contains("schema_version = 2"));
    assert!(MODULE_MANIFEST.contains("commands = [\"greet\"]"));
}
