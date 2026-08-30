use custom_os_module_{{MODULE_CRATE_NAME}}::REGISTRATION;
use custom_os_module_sdk::{
    API_VERSION, API_VERSION_MAJOR, Capability, CommandsProvider, ModuleInit, ModuleRegistration,
};

#[test]
fn registration_matches_the_public_sdk_contract() {
    let _: &ModuleRegistration = &REGISTRATION;
    let _: ModuleInit = REGISTRATION.init;
    let _: CommandsProvider = REGISTRATION.commands;

    assert_eq!((API_VERSION_MAJOR, API_VERSION), (1, "1.0.0"));
    assert_eq!(REGISTRATION.metadata.name, "{{MODULE_NAME}}");
    assert_eq!(REGISTRATION.metadata.requires, &[Capability::ShellCommands]);
    assert_eq!((REGISTRATION.commands)()[0].name, "{{MODULE_NAME}}");
}
