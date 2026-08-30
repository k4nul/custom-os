#![cfg_attr(not(test), no_std)]
#![cfg_attr(target_os = "none", feature(alloc_error_handler))]

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use bootloader_api::config::Mapping;
use bootloader_api::info::{MemoryRegionKind, PixelFormat as BootPixelFormat};
use console_module::{FramebufferConfig, PixelFormat};
use module_api::{
    Capability, CommandOutput, ModuleConfiguration, ModuleRegistration, RuntimeInfo, ShellCommand,
    SystemMetrics,
};

pub use bootloader_api::{BootInfo, BootloaderConfig, entry_point};

pub const DEFAULT_KERNEL_STACK_BYTES: u64 = 256 * 1024;

/// Creates the bootloader configuration used by generated kernels.
#[must_use]
pub const fn bootloader_config(kernel_stack_size: u64) -> BootloaderConfig {
    let mut config = BootloaderConfig::new_default();
    config.kernel_stack_size = kernel_stack_size;
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    config
}

/// Required bootloader configuration for the heap's physical-memory mapping.
/// The final kernel ELF remains an `x86_64-unknown-none` executable; the host
/// boot-image builder selects UEFI firmware semantics.
pub const BOOTLOADER_CONFIG: BootloaderConfig = bootloader_config(DEFAULT_KERNEL_STACK_BYTES);

#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExpectedModuleContract {
    pub name: &'static str,
    pub version: &'static str,
    pub kind: &'static str,
    pub phase: &'static str,
    pub dependencies: &'static [&'static str],
    pub optional_dependencies: &'static [&'static str],
    pub provides: &'static [&'static str],
    pub requires: &'static [&'static str],
    pub commands: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KernelConfig {
    pub os_name: &'static str,
    pub version: &'static str,
    pub vendor: &'static str,
    pub profile: &'static str,
    pub banner: &'static str,
    pub prompt: &'static str,
    pub default_command: &'static str,
    pub log_level: &'static str,
    pub log_serial: bool,
    pub log_console: bool,
    pub heap_bytes: usize,
    pub heap_max_bytes: usize,
    pub physical_memory_limit_bytes: Option<u64>,
    pub kernel_features: &'static [&'static str],
    pub timer_frequency_hz: u32,
    pub keyboard_queue_capacity: usize,
    pub expected_module_contracts: &'static [ExpectedModuleContract],
    pub module_configurations: &'static [ModuleConfiguration],
    /// Each entry can be one command or a newline-delimited shell script.
    pub smoke_commands: &'static [&'static str],
    pub exit_after_smoke: bool,
}

impl KernelConfig {
    pub const DEFAULT: Self = Self {
        os_name: "custom-os",
        version: env!("CARGO_PKG_VERSION"),
        vendor: "custom-os",
        profile: "minimal",
        banner: "custom-os",
        prompt: "custom-os> ",
        default_command: "help",
        log_level: "info",
        log_serial: true,
        log_console: true,
        heap_bytes: memory_module::DEFAULT_HEAP_BYTES,
        heap_max_bytes: memory_module::DEFAULT_HEAP_BYTES,
        physical_memory_limit_bytes: None,
        kernel_features: &[],
        timer_frequency_hz: 100,
        keyboard_queue_capacity: 256,
        expected_module_contracts: &[],
        module_configurations: &[],
        smoke_commands: &[],
        exit_after_smoke: false,
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum QemuExitCode {
    Success = 0x10,
    Failure = 0x11,
}

static EXIT_ON_PANIC: AtomicBool = AtomicBool::new(false);

const FW_CFG_SIGNATURE: u16 = 0x0000;
const FW_CFG_FILE_DIRECTORY: u16 = 0x0019;
const FW_CFG_SELECTOR_PORT: u16 = 0x0510;
const FW_CFG_DATA_PORT: u16 = 0x0511;
const FW_CFG_FILE_ENTRY_BYTES: usize = 64;
const FW_CFG_FILE_NAME_OFFSET: usize = 8;
const FW_CFG_MAX_FILES: u32 = 4096;
const SMOKE_FW_CFG_NAME: &[u8] = b"opt/io.github.k4nul/custom-os/smoke";

/// Initializes bootstrap services, executes generated registrations in their
/// validated order, and enters the keyboard-driven kernel event loop.
pub fn boot(
    boot_info: &'static mut BootInfo,
    config: KernelConfig,
    registrations: &'static [&'static ModuleRegistration],
) -> ! {
    disable_interrupts();
    let execute_smoke = config.exit_after_smoke || runtime_smoke_requested();
    EXIT_ON_PANIC.store(execute_smoke, Ordering::Release);

    serial_module::init();
    initialize_framebuffer(boot_info);
    initialize_logger(config.log_level, config.log_serial, config.log_console);
    initialize_heap(
        boot_info,
        config.heap_bytes,
        config.physical_memory_limit_bytes,
    );
    configure_platform(&config);
    install_and_initialize(&config, registrations);

    let mut output = KernelOutput;
    write_boot_markers(&config, registrations, &mut output);
    if execute_smoke {
        run_smoke_commands(&config, &mut output);
        qemu_exit(QemuExitCode::Success);
    }
    event_loop(registrations, &mut output)
}

fn configure_platform(config: &KernelConfig) {
    #[cfg(not(any(feature = "timer", feature = "keyboard")))]
    let _ = config;
    #[cfg(feature = "timer")]
    if let Err(error) = timer_module::configure(config.timer_frequency_hz) {
        fatal_boot(format_args!(
            "invalid generated timer configuration: {error:?}"
        ));
    }
    #[cfg(feature = "keyboard")]
    if let Err(error) = keyboard_module::configure_queue_capacity(config.keyboard_queue_capacity) {
        fatal_boot(format_args!(
            "invalid generated keyboard configuration: {error:?}"
        ));
    }
}

fn install_and_initialize(
    config: &KernelConfig,
    registrations: &'static [&'static ModuleRegistration],
) {
    if let Err(reason) =
        validate_registration_contracts(config.expected_module_contracts, registrations)
    {
        fatal_boot(format_args!(
            "module registration differs from generated manifest: {reason}"
        ));
    }
    if let Err(reason) = validate_registration_order(registrations) {
        fatal_boot(format_args!("invalid generated module registry: {reason}"));
    }

    if module_api::install_runtime_catalog(
        RuntimeInfo {
            os_name: config.os_name,
            os_version: config.version,
            vendor: config.vendor,
            build_profile: config.profile,
            target: "x86_64-unknown-none",
            git_commit: option_env!("CUSTOM_OS_GIT_COMMIT").unwrap_or("unknown"),
        },
        registrations,
    )
    .is_err()
    {
        fatal_boot(format_args!("runtime module catalog was already installed"));
    }
    if module_api::install_module_configurations(config.module_configurations).is_err() {
        fatal_boot(format_args!(
            "generated module configurations could not be installed"
        ));
    }
    if module_api::install_log_provider(logger_module::log_from_module_sdk).is_err() {
        fatal_boot(format_args!(
            "module logging provider was already installed"
        ));
    }

    for registration in registrations {
        let context = module_api::initialization_context(
            registration.metadata.name,
            module_api::runtime_info().unwrap_or(RuntimeInfo::DEVELOPMENT),
            module_api::module_configuration(registration.metadata.name),
        );
        let result = (registration.init)(&context);
        module_api::record_init_result(registration.metadata.name, &result);
        match result {
            Ok(()) => logger_module::log(
                logger_module::Level::Info,
                registration.metadata.name,
                format_args!("initialized"),
            ),
            Err(error) => fatal_boot(format_args!(
                "module {} failed to initialize: {}",
                registration.metadata.name, error.message
            )),
        }
    }

    if module_api::install_metrics_provider(system_metrics).is_err() {
        fatal_boot(format_args!(
            "system metrics provider was already installed"
        ));
    }
    #[cfg(feature = "shell")]
    configure_shell(config, registrations);
}

#[cfg(feature = "shell")]
fn configure_shell(config: &KernelConfig, registrations: &'static [&'static ModuleRegistration]) {
    if let Err(error) = shell_module::install_commands(registrations) {
        fatal_boot(format_args!("cannot install module commands: {error:?}"));
    }
    if let Err(error) = shell_module::install_prompt(config.prompt) {
        fatal_boot(format_args!("cannot install shell prompt: {error:?}"));
    }
    if let Err(error) = shell_module::install_default_command(config.default_command) {
        fatal_boot(format_args!(
            "cannot install default shell command: {error:?}"
        ));
    }
    if let Err(error) = shell_module::install_shutdown_hook(shutdown_hook) {
        fatal_boot(format_args!("cannot install shutdown hook: {error:?}"));
    }
}

fn write_boot_markers(
    config: &KernelConfig,
    registrations: &[&ModuleRegistration],
    output: &mut dyn CommandOutput,
) {
    if !config.banner.is_empty() {
        output.write_line(config.banner);
    }
    output.write_line("CUSTOM-OS BOOT OK");
    write_prefixed_line("PROFILE: ", config.profile);
    write_module_marker(registrations);

    #[cfg(feature = "shell")]
    {
        if has_module(registrations, "shell") {
            shell_module::write_ready(output);
        }
    }
    if config.profile.eq_ignore_ascii_case("agentic") || has_module(registrations, "agent-runtime")
    {
        output.write_line("AGENTIC RUNTIME READY");
    }

    write_feature_marker(config.kernel_features);
    write_memory_marker(config.heap_bytes, config.heap_max_bytes);
    write_platform_config_marker(config);
}

fn run_smoke_commands(config: &KernelConfig, output: &mut dyn CommandOutput) {
    #[cfg(not(feature = "shell"))]
    let _ = output;
    #[cfg(feature = "shell")]
    for script in config.smoke_commands {
        match shell_module::execute_script(script, output) {
            Ok(report) => logger_module::log(
                logger_module::Level::Info,
                "smoke",
                format_args!("executed {} command(s)", report.commands_executed),
            ),
            Err(error) => fatal_boot(format_args!("smoke script failed: {error:?}")),
        }
    }
    #[cfg(not(feature = "shell"))]
    if !config.smoke_commands.is_empty() {
        fatal_boot(format_args!("smoke commands require the shell module"));
    }
}

fn event_loop(registrations: &[&ModuleRegistration], output: &mut dyn CommandOutput) -> ! {
    #[cfg(not(feature = "shell"))]
    let _ = (registrations, output);
    enable_interrupts();
    loop {
        #[cfg(feature = "shell")]
        if has_module(registrations, "shell") {
            while let Some(character) = keyboard_module::pop_char() {
                let mut encoded = [0_u8; 4];
                for byte in character.encode_utf8(&mut encoded).bytes() {
                    let _ = shell_module::feed_byte(byte, output);
                }
            }
        }
        halt();
    }
}

fn initialize_framebuffer(boot_info: &mut BootInfo) {
    let Some(framebuffer) = boot_info.framebuffer.as_mut() else {
        serial_module::write(format_args!(
            "framebuffer unavailable; continuing headless\n"
        ));
        return;
    };
    let info = framebuffer.info();
    let pixel_format = match info.pixel_format {
        BootPixelFormat::Rgb => PixelFormat::Rgb,
        BootPixelFormat::Bgr => PixelFormat::Bgr,
        BootPixelFormat::U8 => PixelFormat::U8,
        _ => PixelFormat::Unknown,
    };
    let buffer = framebuffer.buffer_mut();
    let descriptor = FramebufferConfig {
        address: buffer.as_mut_ptr() as usize,
        byte_len: info.byte_len,
        width: info.width,
        height: info.height,
        stride: info.stride,
        bytes_per_pixel: info.bytes_per_pixel,
        pixel_format,
    };
    // SAFETY: `boot_info` has a static lifetime and the bootloader grants the
    // kernel exclusive access to this writable framebuffer mapping.
    if let Err(error) = unsafe { console_module::init(descriptor) } {
        serial_module::write(format_args!("framebuffer console disabled: {error:?}\n"));
    }
}

fn initialize_logger(configured: &str, serial: bool, console: bool) {
    let level = configured.parse().unwrap_or(logger_module::Level::Info);
    logger_module::configure(level, serial, console);
    if configured.parse::<logger_module::Level>().is_err() {
        logger_module::log(
            logger_module::Level::Warn,
            "kernel",
            format_args!("invalid log level {configured:?}; using info"),
        );
    }
}

fn initialize_heap(boot_info: &BootInfo, heap_bytes: usize, physical_limit: Option<u64>) {
    let Some(physical_memory_offset) = boot_info.physical_memory_offset.into_option() else {
        fatal_boot(format_args!(
            "bootloader did not map physical memory; use kernel_core::BOOTLOADER_CONFIG"
        ));
    };
    let regions = boot_info.memory_regions.iter().filter_map(|region| {
        let end = physical_limit.map_or(region.end, |limit| region.end.min(limit));
        (region.start < end).then_some(memory_module::MemoryRegion {
            start: region.start,
            end,
            usable: region.kind == MemoryRegionKind::Usable,
        })
    });
    let Some(plan) = memory_module::plan_heap(regions, physical_memory_offset, heap_bytes) else {
        fatal_boot(format_args!(
            "no usable region can hold the {heap_bytes} byte heap"
        ));
    };
    // SAFETY: `plan_heap` selects only firmware-reported usable physical memory
    // inside the bootloader's static physical mapping and bounds the full span.
    if let Err(error) = unsafe { memory_module::init(plan.virtual_start, plan.size) } {
        fatal_boot(format_args!("kernel heap initialization failed: {error:?}"));
    }
}

fn validate_registration_order(registrations: &[&ModuleRegistration]) -> Result<(), &'static str> {
    for (index, registration) in registrations.iter().enumerate() {
        if registrations[..index]
            .iter()
            .any(|prior| prior.metadata.name == registration.metadata.name)
        {
            return Err("duplicate module name");
        }
        if index > 0 && registrations[index - 1].metadata.phase > registration.metadata.phase {
            return Err("initialization phases are not monotonic");
        }
        for dependency in registration.metadata.dependencies {
            if !registrations[..index]
                .iter()
                .any(|prior| prior.metadata.name == *dependency)
            {
                return Err("required dependency is missing or ordered after its consumer");
            }
        }
        for capability in registration.metadata.requires {
            if !registrations[..index].iter().any(|provider| {
                provider
                    .metadata
                    .provides
                    .iter()
                    .any(|provided| provided.as_str() == capability.as_str())
            }) {
                return Err("required capability has no earlier provider");
            }
        }
    }
    Ok(())
}

fn validate_registration_contracts(
    expected: &[ExpectedModuleContract],
    registrations: &[&ModuleRegistration],
) -> Result<(), &'static str> {
    if expected.iter().enumerate().any(|(index, contract)| {
        expected[..index]
            .iter()
            .any(|prior| prior.name == contract.name)
    }) {
        return Err("duplicate module name in generated manifest");
    }
    if registrations
        .iter()
        .enumerate()
        .any(|(index, registration)| {
            registrations[..index]
                .iter()
                .any(|prior| prior.metadata.name == registration.metadata.name)
        })
    {
        return Err("duplicate module name in registration list");
    }
    for contract in expected {
        validate_expected_contract_lists(contract)?;
    }
    if expected.len() != registrations.len() {
        return Err("module count mismatch");
    }
    if !expected.iter().all(|contract| {
        registrations
            .iter()
            .any(|registration| registration.metadata.name == contract.name)
    }) {
        return Err("module identity mismatch");
    }

    for (contract, registration) in expected.iter().zip(registrations) {
        let metadata = &registration.metadata;
        if contract.name != metadata.name {
            return Err("module order mismatch");
        }
        if contract.version != metadata.version {
            return Err("module version mismatch");
        }
        if contract.kind != metadata.kind.as_str() {
            return Err("module kind mismatch");
        }
        if contract.phase != metadata.phase.as_str() {
            return Err("module phase mismatch");
        }
        let commands = (registration.commands)();
        validate_registration_lists(registration, commands)?;
        if !same_string_set(contract.dependencies, metadata.dependencies) {
            return Err("required dependency mismatch");
        }
        if !same_string_set(
            contract.optional_dependencies,
            metadata.optional_dependencies,
        ) {
            return Err("optional dependency mismatch");
        }
        if !same_capability_name_set(contract.provides, metadata.provides) {
            return Err("provided capability mismatch");
        }
        if !same_capability_name_set(contract.requires, metadata.requires) {
            return Err("required capability mismatch");
        }
        if !same_command_name_set(contract.commands, commands) {
            return Err("command mismatch");
        }
    }
    Ok(())
}

fn validate_expected_contract_lists(contract: &ExpectedModuleContract) -> Result<(), &'static str> {
    if has_duplicate_strings(contract.dependencies) {
        return Err("duplicate required dependency in generated manifest");
    }
    if has_duplicate_strings(contract.optional_dependencies) {
        return Err("duplicate optional dependency in generated manifest");
    }
    if has_duplicate_strings(contract.provides) {
        return Err("duplicate provided capability in generated manifest");
    }
    if has_duplicate_strings(contract.requires) {
        return Err("duplicate required capability in generated manifest");
    }
    if has_duplicate_strings(contract.commands) {
        return Err("duplicate command in generated manifest");
    }
    Ok(())
}

fn validate_registration_lists(
    registration: &ModuleRegistration,
    commands: &[ShellCommand],
) -> Result<(), &'static str> {
    if has_duplicate_strings(registration.metadata.dependencies) {
        return Err("duplicate required dependency in module registration");
    }
    if has_duplicate_strings(registration.metadata.optional_dependencies) {
        return Err("duplicate optional dependency in module registration");
    }
    if has_duplicate_capability_names(registration.metadata.provides) {
        return Err("duplicate provided capability in module registration");
    }
    if has_duplicate_capability_names(registration.metadata.requires) {
        return Err("duplicate required capability in module registration");
    }
    if has_duplicate_command_names(commands) {
        return Err("duplicate command in module registration");
    }
    Ok(())
}

fn has_duplicate_strings(values: &[&str]) -> bool {
    values
        .iter()
        .enumerate()
        .any(|(index, value)| values[..index].contains(value))
}

fn has_duplicate_capability_names(capabilities: &[Capability]) -> bool {
    capabilities.iter().enumerate().any(|(index, capability)| {
        capabilities[..index]
            .iter()
            .any(|prior| prior.as_str() == capability.as_str())
    })
}

fn has_duplicate_command_names(commands: &[ShellCommand]) -> bool {
    commands.iter().enumerate().any(|(index, command)| {
        commands[..index]
            .iter()
            .any(|prior| prior.name == command.name)
    })
}

fn same_string_set(expected: &[&str], actual: &[&str]) -> bool {
    expected.len() == actual.len() && expected.iter().all(|value| actual.contains(value))
}

fn same_capability_name_set(expected: &[&str], actual: &[Capability]) -> bool {
    expected.len() == actual.len()
        && expected
            .iter()
            .all(|name| actual.iter().any(|capability| capability.as_str() == *name))
}

fn same_command_name_set(expected: &[&str], actual: &[ShellCommand]) -> bool {
    expected.len() == actual.len()
        && expected
            .iter()
            .all(|name| actual.iter().any(|command| command.name == *name))
}

fn has_module(registrations: &[&ModuleRegistration], name: &str) -> bool {
    registrations
        .iter()
        .any(|registration| registration.metadata.name == name)
}

fn system_metrics() -> SystemMetrics {
    let memory = memory_module::stats();
    SystemMetrics {
        uptime_ticks: system_ticks(),
        uptime_millis: system_uptime_millis(),
        memory_total_bytes: u64::try_from(memory.capacity).unwrap_or(u64::MAX),
        memory_used_bytes: u64::try_from(memory.used).unwrap_or(u64::MAX),
    }
}

#[cfg(feature = "timer")]
fn system_ticks() -> u64 {
    timer_module::ticks()
}

#[cfg(not(feature = "timer"))]
const fn system_ticks() -> u64 {
    0
}

#[cfg(feature = "timer")]
fn system_uptime_millis() -> u64 {
    timer_module::uptime_millis()
}

#[cfg(not(feature = "timer"))]
const fn system_uptime_millis() -> u64 {
    0
}

fn write_prefixed_line(prefix: &str, value: &str) {
    serial_module::write(format_args!("{prefix}{value}\n"));
    console_module::write(format_args!("{prefix}{value}\n"));
}

fn write_module_marker(registrations: &[&ModuleRegistration]) {
    serial_module::write(format_args!("MODULES: "));
    console_module::write(format_args!("MODULES: "));
    for (index, registration) in registrations.iter().enumerate() {
        if index > 0 {
            serial_module::write(format_args!(","));
            console_module::write(format_args!(","));
        }
        serial_module::write(format_args!("{}", registration.metadata.name));
        console_module::write(format_args!("{}", registration.metadata.name));
    }
    serial_module::write(format_args!("\n"));
    console_module::write(format_args!("\n"));
}

fn write_feature_marker(features: &[&str]) {
    serial_module::write(format_args!("KERNEL FEATURES: "));
    console_module::write(format_args!("KERNEL FEATURES: "));
    for (index, feature) in features.iter().enumerate() {
        if index > 0 {
            serial_module::write(format_args!(","));
            console_module::write(format_args!(","));
        }
        serial_module::write(format_args!("{feature}"));
        console_module::write(format_args!("{feature}"));
    }
    serial_module::write(format_args!("\n"));
    console_module::write(format_args!("\n"));
}

fn write_memory_marker(heap_bytes: usize, heap_max_bytes: usize) {
    serial_module::write(format_args!("MEMORY HEAP: {heap_bytes}/{heap_max_bytes}\n"));
    console_module::write(format_args!("MEMORY HEAP: {heap_bytes}/{heap_max_bytes}\n"));
}

fn write_platform_config_marker(config: &KernelConfig) {
    serial_module::write(format_args!(
        "PLATFORM CONFIG: log={} serial={} console={} timer_hz={} keyboard_queue={}\n",
        config.log_level,
        config.log_serial,
        config.log_console,
        config.timer_frequency_hz,
        config.keyboard_queue_capacity,
    ));
    console_module::write(format_args!(
        "PLATFORM CONFIG: log={} serial={} console={} timer_hz={} keyboard_queue={}\n",
        config.log_level,
        config.log_serial,
        config.log_console,
        config.timer_frequency_hz,
        config.keyboard_queue_capacity,
    ));
}

struct KernelOutput;

impl CommandOutput for KernelOutput {
    fn write_str(&mut self, text: &str) {
        serial_module::write(format_args!("{text}"));
        console_module::write(format_args!("{text}"));
    }

    fn clear(&mut self) {
        console_module::clear();
        serial_module::write(format_args!("\x1b[2J\x1b[H"));
    }
}

fn fatal_boot(message: fmt::Arguments<'_>) -> ! {
    logger_module::panic_log("kernel", message);
    if EXIT_ON_PANIC.load(Ordering::Acquire) {
        qemu_exit(QemuExitCode::Failure);
    }
    disable_interrupts();
    loop {
        halt();
    }
}

#[cfg(feature = "shell")]
fn shutdown_hook() {
    qemu_exit(QemuExitCode::Success);
}

#[cfg(target_arch = "x86_64")]
fn runtime_smoke_requested() -> bool {
    fw_cfg_select(FW_CFG_SIGNATURE);
    let mut signature = [0_u8; 4];
    fw_cfg_read(&mut signature);
    if &signature != b"QEMU" {
        return false;
    }

    fw_cfg_select(FW_CFG_FILE_DIRECTORY);
    let mut count = [0_u8; 4];
    fw_cfg_read(&mut count);
    let count = u32::from_be_bytes(count);
    if count > FW_CFG_MAX_FILES {
        return false;
    }

    for _ in 0..count {
        let mut entry = [0_u8; FW_CFG_FILE_ENTRY_BYTES];
        fw_cfg_read(&mut entry);
        if let Some(selector) = smoke_fw_cfg_selector(&entry) {
            fw_cfg_select(selector);
            return fw_cfg_read_byte() == b'1';
        }
    }
    false
}

#[cfg(not(target_arch = "x86_64"))]
const fn runtime_smoke_requested() -> bool {
    false
}

fn smoke_fw_cfg_selector(entry: &[u8; FW_CFG_FILE_ENTRY_BYTES]) -> Option<u16> {
    let size = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]);
    let name = &entry[FW_CFG_FILE_NAME_OFFSET..];
    if size != 1
        || name.get(..SMOKE_FW_CFG_NAME.len()) != Some(SMOKE_FW_CFG_NAME)
        || name.get(SMOKE_FW_CFG_NAME.len()).copied() != Some(0)
    {
        return None;
    }
    Some(u16::from_be_bytes([entry[4], entry[5]]))
}

#[cfg(target_arch = "x86_64")]
fn fw_cfg_select(selector: u16) {
    // SAFETY: The kernel is in ring 0, interrupts are disabled while fw_cfg is
    // queried, and port 0x510 is QEMU's documented x86 selector register.
    unsafe {
        core::arch::asm!(
            "out dx, ax",
            in("dx") FW_CFG_SELECTOR_PORT,
            in("ax") selector,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(target_arch = "x86_64")]
fn fw_cfg_read(bytes: &mut [u8]) {
    for byte in bytes {
        *byte = fw_cfg_read_byte();
    }
}

#[cfg(target_arch = "x86_64")]
fn fw_cfg_read_byte() -> u8 {
    let value: u8;
    // SAFETY: The kernel is in ring 0, interrupts are disabled while fw_cfg is
    // queried, and port 0x511 is QEMU's documented x86 data register.
    unsafe {
        core::arch::asm!(
            "in al, dx",
            in("dx") FW_CFG_DATA_PORT,
            out("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

pub fn qemu_exit(code: QemuExitCode) -> ! {
    // SAFETY: Port 0xf4 is the configured `isa-debug-exit` boundary in test
    // QEMU runs. On other x86_64 machines the write has no memory-safety effect.
    unsafe { outl(0xf4, code as u32) };
    disable_interrupts();
    loop {
        halt();
    }
}

#[cfg(target_arch = "x86_64")]
unsafe fn outl(port: u16, value: u32) {
    // SAFETY: The caller owns the selected emulator/hardware diagnostic port.
    unsafe {
        core::arch::asm!(
            "out dx, eax",
            in("dx") port,
            in("eax") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn outl(_port: u16, _value: u32) {}

#[cfg(feature = "interrupts")]
fn disable_interrupts() {
    interrupts_module::disable();
}

#[cfg(all(not(feature = "interrupts"), target_arch = "x86_64"))]
fn disable_interrupts() {
    // SAFETY: Generated minimal kernels intentionally keep maskable interrupts
    // disabled because no IDT/PIC module is linked.
    unsafe { core::arch::asm!("cli", options(nomem, nostack, preserves_flags)) };
}

#[cfg(all(not(feature = "interrupts"), not(target_arch = "x86_64")))]
fn disable_interrupts() {}

#[cfg(feature = "interrupts")]
fn enable_interrupts() {
    interrupts_module::enable();
}

#[cfg(not(feature = "interrupts"))]
fn enable_interrupts() {}

#[cfg(feature = "interrupts")]
fn halt() {
    interrupts_module::halt();
}

#[cfg(not(feature = "interrupts"))]
fn halt() {
    core::hint::spin_loop();
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    logger_module::panic_log("panic", format_args!("{info}"));
    if EXIT_ON_PANIC.load(Ordering::Acquire) {
        qemu_exit(QemuExitCode::Failure);
    }
    disable_interrupts();
    loop {
        halt();
    }
}

#[cfg(target_os = "none")]
#[alloc_error_handler]
fn allocation_error(layout: core::alloc::Layout) -> ! {
    logger_module::panic_log("allocator", format_args!("allocation failed: {layout:?}"));
    if EXIT_ON_PANIC.load(Ordering::Acquire) {
        qemu_exit(QemuExitCode::Failure);
    }
    disable_interrupts();
    loop {
        halt();
    }
}

#[cfg(test)]
mod tests {
    use module_api::{
        Capability, CommandResult, InitPhase, ModuleKind, ModuleMetadata, ModuleRegistration,
        ModuleResult, ShellCommand,
    };

    use super::{
        ExpectedModuleContract, FW_CFG_FILE_ENTRY_BYTES, SMOKE_FW_CFG_NAME, has_module,
        smoke_fw_cfg_selector, validate_registration_contracts, validate_registration_order,
    };

    #[test]
    fn recognizes_only_the_exact_one_byte_smoke_fw_cfg_entry() {
        let mut entry = [0_u8; FW_CFG_FILE_ENTRY_BYTES];
        entry[..4].copy_from_slice(&1_u32.to_be_bytes());
        entry[4..6].copy_from_slice(&0x42_u16.to_be_bytes());
        entry[8..8 + SMOKE_FW_CFG_NAME.len()].copy_from_slice(SMOKE_FW_CFG_NAME);

        assert_eq!(smoke_fw_cfg_selector(&entry), Some(0x42));

        entry[..4].copy_from_slice(&2_u32.to_be_bytes());
        assert_eq!(smoke_fw_cfg_selector(&entry), None);
        entry[..4].copy_from_slice(&1_u32.to_be_bytes());
        entry[8 + SMOKE_FW_CFG_NAME.len()] = b'x';
        assert_eq!(smoke_fw_cfg_selector(&entry), None);
    }

    #[allow(clippy::unnecessary_wraps, reason = "ModuleInit requires ModuleResult")]
    fn init(_context: &module_api::InitializationContext) -> ModuleResult {
        Ok(())
    }

    fn commands() -> &'static [ShellCommand] {
        &[]
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "CommandHandler requires CommandResult"
    )]
    fn command_handler(
        _arguments: &[&str],
        _output: &mut dyn module_api::CommandOutput,
    ) -> CommandResult {
        Ok(())
    }

    const LATE_COMMANDS: [ShellCommand; 2] = [
        ShellCommand {
            name: "late",
            usage: "late",
            description: "test",
            handler: command_handler,
        },
        ShellCommand {
            name: "late-status",
            usage: "late-status",
            description: "test",
            handler: command_handler,
        },
    ];

    fn late_commands() -> &'static [ShellCommand] {
        &LATE_COMMANDS
    }

    const PARTIAL_COMMANDS: [ShellCommand; 1] = [ShellCommand {
        name: "late",
        usage: "late",
        description: "test",
        handler: command_handler,
    }];

    fn partial_commands() -> &'static [ShellCommand] {
        &PARTIAL_COMMANDS
    }

    const DUPLICATE_COMMANDS: [ShellCommand; 2] = [
        ShellCommand {
            name: "late",
            usage: "late",
            description: "test",
            handler: command_handler,
        },
        ShellCommand {
            name: "late",
            usage: "late --verbose",
            description: "duplicate test",
            handler: command_handler,
        },
    ];

    fn duplicate_commands() -> &'static [ShellCommand] {
        &DUPLICATE_COMMANDS
    }

    const EARLY: ModuleRegistration = ModuleRegistration {
        metadata: ModuleMetadata {
            name: "early",
            version: "1",
            description: "test",
            kind: ModuleKind::KernelService,
            dependencies: &[],
            optional_dependencies: &[],
            provides: &[
                Capability::Custom("test.early"),
                Capability::Custom("test.bootstrap"),
            ],
            requires: &[],
            phase: InitPhase::EarlyBoot,
            configuration_schema: "none",
        },
        init,
        commands,
    };
    const LATE: ModuleRegistration = ModuleRegistration {
        metadata: ModuleMetadata {
            name: "late",
            version: "1",
            description: "test",
            kind: ModuleKind::KernelService,
            dependencies: &["early"],
            optional_dependencies: &["optional-a", "optional-b"],
            provides: &[
                Capability::Custom("test.late"),
                Capability::Custom("test.shared"),
            ],
            requires: &[
                Capability::Custom("test.early"),
                Capability::Custom("test.bootstrap"),
            ],
            phase: InitPhase::MemoryReady,
            configuration_schema: "none",
        },
        init,
        commands: late_commands,
    };

    const EXPECTED_EARLY: ExpectedModuleContract = ExpectedModuleContract {
        name: "early",
        version: "1",
        kind: "kernel-service",
        phase: "early-boot",
        dependencies: &[],
        optional_dependencies: &[],
        provides: &["test.bootstrap", "test.early"],
        requires: &[],
        commands: &[],
    };

    const EXPECTED_LATE: ExpectedModuleContract = ExpectedModuleContract {
        name: "late",
        version: "1",
        kind: "kernel-service",
        phase: "memory-ready",
        dependencies: &["early"],
        optional_dependencies: &["optional-b", "optional-a"],
        provides: &["test.shared", "test.late"],
        requires: &["test.bootstrap", "test.early"],
        commands: &["late-status", "late"],
    };
    const MISSING_CAPABILITY: ModuleRegistration = ModuleRegistration {
        metadata: ModuleMetadata {
            name: "missing-capability",
            version: "1",
            description: "test",
            kind: ModuleKind::KernelService,
            dependencies: &[],
            optional_dependencies: &[],
            provides: &[],
            requires: &[Capability::Custom("test.absent")],
            phase: InitPhase::MemoryReady,
            configuration_schema: "none",
        },
        init,
        commands,
    };

    #[test]
    fn accepts_generated_dependency_order() {
        let modules = [&EARLY, &LATE];
        assert_eq!(validate_registration_order(&modules), Ok(()));
        assert!(has_module(&modules, "late"));

        let named_provider = ModuleRegistration {
            metadata: ModuleMetadata {
                provides: &[Capability::ConsoleOutput],
                ..EARLY.metadata
            },
            ..EARLY
        };
        let named_consumer = ModuleRegistration {
            metadata: ModuleMetadata {
                requires: &[Capability::Custom("console.output")],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_order(&[&named_provider, &named_consumer]),
            Ok(())
        );
    }

    #[test]
    fn accepts_matching_generated_contract_with_unordered_sets() {
        let expected = [EXPECTED_EARLY, EXPECTED_LATE];
        let registrations = [&EARLY, &LATE];
        assert_eq!(
            validate_registration_contracts(&expected, &registrations),
            Ok(())
        );
    }

    #[test]
    fn rejects_identity_and_version_drift() {
        let renamed = ModuleRegistration {
            metadata: ModuleMetadata {
                name: "renamed",
                ..EARLY.metadata
            },
            ..EARLY
        };
        assert_eq!(
            validate_registration_contracts(&[EXPECTED_EARLY, EXPECTED_LATE], &[&renamed, &LATE]),
            Err("module identity mismatch")
        );

        let wrong_version = ModuleRegistration {
            metadata: ModuleMetadata {
                version: "2",
                ..EARLY.metadata
            },
            ..EARLY
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&wrong_version, &LATE]
            ),
            Err("module version mismatch")
        );
    }

    #[test]
    fn rejects_kind_and_phase_drift() {
        let wrong_kind = ModuleRegistration {
            metadata: ModuleMetadata {
                kind: ModuleKind::Driver,
                ..EARLY.metadata
            },
            ..EARLY
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&wrong_kind, &LATE]
            ),
            Err("module kind mismatch")
        );

        let wrong_phase = ModuleRegistration {
            metadata: ModuleMetadata {
                phase: InitPhase::InterruptsReady,
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &wrong_phase]
            ),
            Err("module phase mismatch")
        );
    }

    #[test]
    fn rejects_required_and_optional_dependency_drift() {
        let required_drift = ModuleRegistration {
            metadata: ModuleMetadata {
                dependencies: &[],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &required_drift]
            ),
            Err("required dependency mismatch")
        );

        let optional_drift = ModuleRegistration {
            metadata: ModuleMetadata {
                optional_dependencies: &["optional-a"],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &optional_drift]
            ),
            Err("optional dependency mismatch")
        );
    }

    #[test]
    fn rejects_provided_and_required_capability_drift() {
        let provided_drift = ModuleRegistration {
            metadata: ModuleMetadata {
                provides: &[Capability::Custom("test.late")],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &provided_drift]
            ),
            Err("provided capability mismatch")
        );

        let required_drift = ModuleRegistration {
            metadata: ModuleMetadata {
                requires: &[Capability::Custom("test.early")],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &required_drift]
            ),
            Err("required capability mismatch")
        );
    }

    #[test]
    fn rejects_command_drift() {
        let command_drift = ModuleRegistration {
            commands: partial_commands,
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &command_drift]
            ),
            Err("command mismatch")
        );
    }

    #[test]
    fn rejects_module_count_order_and_name_duplicates() {
        assert_eq!(
            validate_registration_contracts(&[EXPECTED_EARLY, EXPECTED_LATE], &[&EARLY]),
            Err("module count mismatch")
        );
        assert_eq!(
            validate_registration_contracts(&[EXPECTED_EARLY, EXPECTED_LATE], &[&LATE, &EARLY]),
            Err("module order mismatch")
        );
        assert_eq!(
            validate_registration_contracts(&[EXPECTED_EARLY, EXPECTED_EARLY], &[&EARLY, &LATE]),
            Err("duplicate module name in generated manifest")
        );
        assert_eq!(
            validate_registration_contracts(&[EXPECTED_EARLY, EXPECTED_LATE], &[&EARLY, &EARLY]),
            Err("duplicate module name in registration list")
        );
    }

    #[test]
    fn rejects_duplicates_in_generated_contract_sets() {
        let duplicate_required_dependency = ExpectedModuleContract {
            dependencies: &["early", "early"],
            ..EXPECTED_LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, duplicate_required_dependency],
                &[&EARLY, &LATE]
            ),
            Err("duplicate required dependency in generated manifest")
        );

        let duplicate_optional_dependency = ExpectedModuleContract {
            optional_dependencies: &["optional-a", "optional-a"],
            ..EXPECTED_LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, duplicate_optional_dependency],
                &[&EARLY, &LATE]
            ),
            Err("duplicate optional dependency in generated manifest")
        );

        let duplicate_provided_capability = ExpectedModuleContract {
            provides: &["test.late", "test.late"],
            ..EXPECTED_LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, duplicate_provided_capability],
                &[&EARLY, &LATE]
            ),
            Err("duplicate provided capability in generated manifest")
        );

        let duplicate_required_capability = ExpectedModuleContract {
            requires: &["test.early", "test.early"],
            ..EXPECTED_LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, duplicate_required_capability],
                &[&EARLY, &LATE]
            ),
            Err("duplicate required capability in generated manifest")
        );

        let duplicate_command = ExpectedModuleContract {
            commands: &["late", "late"],
            ..EXPECTED_LATE
        };
        assert_eq!(
            validate_registration_contracts(&[EXPECTED_EARLY, duplicate_command], &[&EARLY, &LATE]),
            Err("duplicate command in generated manifest")
        );
    }

    #[test]
    fn rejects_duplicates_in_registration_sets() {
        let duplicate_required_dependency = ModuleRegistration {
            metadata: ModuleMetadata {
                dependencies: &["early", "early"],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &duplicate_required_dependency]
            ),
            Err("duplicate required dependency in module registration")
        );

        let duplicate_optional_dependency = ModuleRegistration {
            metadata: ModuleMetadata {
                optional_dependencies: &["optional-a", "optional-a"],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &duplicate_optional_dependency]
            ),
            Err("duplicate optional dependency in module registration")
        );

        let duplicate_provided_capability = ModuleRegistration {
            metadata: ModuleMetadata {
                provides: &[
                    Capability::ConsoleOutput,
                    Capability::Custom("console.output"),
                ],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &duplicate_provided_capability]
            ),
            Err("duplicate provided capability in module registration")
        );

        let duplicate_required_capability = ModuleRegistration {
            metadata: ModuleMetadata {
                requires: &[
                    Capability::Custom("test.early"),
                    Capability::Custom("test.early"),
                ],
                ..LATE.metadata
            },
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &duplicate_required_capability]
            ),
            Err("duplicate required capability in module registration")
        );

        let duplicate_command = ModuleRegistration {
            commands: duplicate_commands,
            ..LATE
        };
        assert_eq!(
            validate_registration_contracts(
                &[EXPECTED_EARLY, EXPECTED_LATE],
                &[&EARLY, &duplicate_command]
            ),
            Err("duplicate command in module registration")
        );
    }

    #[test]
    fn rejects_dependency_after_consumer() {
        let modules = [&LATE, &EARLY];
        assert!(validate_registration_order(&modules).is_err());
    }

    #[test]
    fn rejects_registration_capability_drift() {
        let modules = [&MISSING_CAPABILITY];
        assert_eq!(
            validate_registration_order(&modules),
            Err("required capability has no earlier provider")
        );
    }
}
