#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::format;
use alloc::vec::Vec;
use module_api::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase, InitState,
    ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult, ShellCommand,
    initialization_records, installed_modules, runtime_info, system_metrics,
};

fn require_no_arguments(arguments: &[&str], usage: &'static str) -> CommandResult {
    if arguments.is_empty() {
        Ok(())
    } else {
        Err(CommandError::new(CommandErrorCode::InvalidArguments, usage))
    }
}

pub fn write_report(output: &mut dyn CommandOutput) {
    if let Some(info) = runtime_info() {
        output.write_line(&format!(
            "build: {} {} vendor={} profile={} target={} commit={}",
            info.os_name,
            info.os_version,
            info.vendor,
            info.build_profile,
            info.target,
            info.git_commit
        ));
    } else {
        output.write_line("build: runtime catalog not installed");
    }

    let mut module_names: Vec<_> = installed_modules()
        .unwrap_or(&[])
        .iter()
        .map(|registration| registration.metadata.name)
        .collect();
    module_names.sort_unstable();
    output.write_line(&format!("modules: {} active", module_names.len()));
    for name in module_names {
        output.write_line(&format!("  {name}"));
    }

    let records = initialization_records();
    output.write_line(&format!("initialization: {} recorded", records.len()));
    for record in records {
        match record.state {
            InitState::Succeeded => output.write_line(&format!("  {}: ok", record.module)),
            InitState::Failed(error) => {
                output.write_line(&format!("  {}: failed ({})", record.module, error.message));
            }
        }
    }

    let metrics = system_metrics();
    output.write_line(&format!(
        "timer: ticks={} uptime_ms={}",
        metrics.uptime_ticks, metrics.uptime_millis
    ));
    output.write_line(&format!(
        "memory: total={} used={} bytes",
        metrics.memory_total_bytes, metrics.memory_used_bytes
    ));
}

fn diagnostics(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    require_no_arguments(arguments, "usage: diagnostics")?;
    write_report(output);
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "diagnostics",
    usage: "diagnostics",
    description: "show build, module, initialization, timer, and memory state",
    handler: diagnostics,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

#[allow(clippy::unnecessary_wraps)]
fn init(_context: &module_api::InitializationContext) -> ModuleResult {
    Ok(())
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "diagnostics",
        version: env!("CARGO_PKG_VERSION"),
        description: "runtime module, initialization, memory, timer, and build diagnostics",
        kind: ModuleKind::Diagnostics,
        dependencies: &["memory", "timer"],
        optional_dependencies: &[],
        provides: &[Capability::Custom("diagnostics.report")],
        requires: &[Capability::MemoryAllocate, Capability::TimerTicks],
        phase: InitPhase::RuntimeReady,
        configuration_schema: "none",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    #[derive(Default)]
    struct Buffer(String);

    impl CommandOutput for Buffer {
        fn write_str(&mut self, text: &str) {
            self.0.push_str(text);
        }

        fn clear(&mut self) {
            self.0.clear();
        }
    }

    #[test]
    fn report_is_available_without_kernel_providers() {
        let mut output = Buffer::default();
        write_report(&mut output);
        assert!(output.0.contains("build:"));
        assert!(output.0.contains("timer:"));
        assert!(output.0.contains("memory:"));
    }
}
