#![cfg_attr(not(test), no_std)]

use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use module_api::{
    Capability, InitPhase, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand,
};

static MAX_LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);
static CURRENT_TICK: AtomicU64 = AtomicU64::new(0);
static SERIAL_ENABLED: AtomicBool = AtomicBool::new(true);
static CONSOLE_ENABLED: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub enum Level {
    Off = 0,
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl Level {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

impl core::str::FromStr for Level {
    type Err = ParseLevelError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.eq_ignore_ascii_case("off") {
            Ok(Self::Off)
        } else if value.eq_ignore_ascii_case("error") {
            Ok(Self::Error)
        } else if value.eq_ignore_ascii_case("warn") || value.eq_ignore_ascii_case("warning") {
            Ok(Self::Warn)
        } else if value.eq_ignore_ascii_case("info") {
            Ok(Self::Info)
        } else if value.eq_ignore_ascii_case("debug") {
            Ok(Self::Debug)
        } else if value.eq_ignore_ascii_case("trace") {
            Ok(Self::Trace)
        } else {
            Err(ParseLevelError)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParseLevelError;

pub fn init(max_level: Level) {
    set_max_level(max_level);
}

/// Configures the maximum log level and active output sinks.
pub fn configure(max_level: Level, serial: bool, console: bool) {
    set_max_level(max_level);
    SERIAL_ENABLED.store(serial, Ordering::Release);
    CONSOLE_ENABLED.store(console, Ordering::Release);
}

pub fn set_max_level(max_level: Level) {
    MAX_LEVEL.store(max_level as u8, Ordering::Release);
}

#[must_use]
pub fn max_level() -> Level {
    match MAX_LEVEL.load(Ordering::Acquire) {
        0 => Level::Off,
        1 => Level::Error,
        2 => Level::Warn,
        3 => Level::Info,
        4 => Level::Debug,
        _ => Level::Trace,
    }
}

/// Updates the timestamp field used by subsequent log records.
///
/// The timer IRQ calls this once per tick, avoiding a dependency cycle between
/// the early logger and the timer module.
pub fn set_tick(tick: u64) {
    CURRENT_TICK.store(tick, Ordering::Release);
}

#[must_use]
pub fn tick() -> u64 {
    CURRENT_TICK.load(Ordering::Acquire)
}

#[must_use]
pub fn enabled(level: Level) -> bool {
    level != Level::Off && (level as u8) <= MAX_LEVEL.load(Ordering::Relaxed)
}

pub fn log(level: Level, module: &str, message: fmt::Arguments<'_>) {
    if !enabled(level) {
        return;
    }
    let record = Record {
        tick: tick(),
        level,
        module,
        message,
    };
    if SERIAL_ENABLED.load(Ordering::Acquire) {
        custom_os_serial::write(format_args!("{record}\n"));
    }
    if CONSOLE_ENABLED.load(Ordering::Acquire) {
        custom_os_console::write(format_args!("{record}\n"));
    }
}

/// Adapter installed behind the public module SDK logging boundary.
pub fn log_from_module_sdk(level: module_api::LogLevel, module: &str, message: fmt::Arguments<'_>) {
    log(sdk_level(level), module, message);
}

const fn sdk_level(level: module_api::LogLevel) -> Level {
    match level {
        module_api::LogLevel::Error => Level::Error,
        module_api::LogLevel::Warn => Level::Warn,
        module_api::LogLevel::Info => Level::Info,
        module_api::LogLevel::Debug => Level::Debug,
        module_api::LogLevel::Trace => Level::Trace,
    }
}

/// Panic-safe record output. Both sinks use non-blocking panic paths.
pub fn panic_log(module: &str, message: fmt::Arguments<'_>) {
    let record = Record {
        tick: tick(),
        level: Level::Error,
        module,
        message,
    };
    if SERIAL_ENABLED.load(Ordering::Acquire) {
        custom_os_serial::panic_write(format_args!("{record}\n"));
    }
    if CONSOLE_ENABLED.load(Ordering::Acquire) {
        custom_os_console::panic_write(format_args!("{record}\n"));
    }
}

struct Record<'a> {
    tick: u64,
    level: Level,
    module: &'a str,
    message: fmt::Arguments<'a>,
}

impl fmt::Display for Record<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "[{tick:010}] {level:<5} {module}: {message}",
            tick = self.tick,
            level = self.level.as_str(),
            module = self.module,
            message = self.message,
        )
    }
}

#[macro_export]
macro_rules! error {
    ($module:expr, $($arg:tt)*) => {
        $crate::log($crate::Level::Error, $module, core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! warn {
    ($module:expr, $($arg:tt)*) => {
        $crate::log($crate::Level::Warn, $module, core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! info {
    ($module:expr, $($arg:tt)*) => {
        $crate::log($crate::Level::Info, $module, core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! debug {
    ($module:expr, $($arg:tt)*) => {
        $crate::log($crate::Level::Debug, $module, core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! trace {
    ($module:expr, $($arg:tt)*) => {
        $crate::log($crate::Level::Trace, $module, core::format_args!($($arg)*))
    };
}

#[allow(clippy::unnecessary_wraps, reason = "ModuleInit requires ModuleResult")]
fn module_init(_context: &module_api::InitializationContext) -> ModuleResult {
    Ok(())
}

fn commands() -> &'static [ShellCommand] {
    &[]
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "logger",
        version: env!("CARGO_PKG_VERSION"),
        description: "level-filtered serial and framebuffer logger",
        kind: ModuleKind::KernelService,
        dependencies: &["serial"],
        optional_dependencies: &["console"],
        provides: &[Capability::Custom("log.write")],
        requires: &[Capability::SerialOutput],
        phase: InitPhase::EarlyBoot,
        configuration_schema: "level: off|error|warn|info|debug|trace",
    },
    init: module_init,
    commands,
};

#[cfg(test)]
mod tests {
    use core::fmt::Write;

    use super::{CONSOLE_ENABLED, Level, Record, SERIAL_ENABLED, configure, max_level, sdk_level};
    use core::sync::atomic::Ordering;

    #[test]
    fn formats_stable_record_shape() {
        let record = Record {
            tick: 42,
            level: Level::Info,
            module: "timer",
            message: format_args!("frequency={}Hz", 100),
        };
        let mut rendered = String::new();
        write!(&mut rendered, "{record}").unwrap();
        assert_eq!(rendered, "[0000000042] INFO  timer: frequency=100Hz");
    }

    #[test]
    fn parses_levels_case_insensitively() {
        assert_eq!("DEBUG".parse(), Ok(Level::Debug));
        assert!("verbose".parse::<Level>().is_err());
    }

    #[test]
    fn maps_every_sdk_log_level_without_changing_severity() {
        assert_eq!(sdk_level(module_api::LogLevel::Error), Level::Error);
        assert_eq!(sdk_level(module_api::LogLevel::Warn), Level::Warn);
        assert_eq!(sdk_level(module_api::LogLevel::Info), Level::Info);
        assert_eq!(sdk_level(module_api::LogLevel::Debug), Level::Debug);
        assert_eq!(sdk_level(module_api::LogLevel::Trace), Level::Trace);
    }

    #[test]
    fn configure_updates_level_and_sinks() {
        configure(Level::Trace, false, true);
        assert_eq!(max_level(), Level::Trace);
        assert!(!SERIAL_ENABLED.load(Ordering::Acquire));
        assert!(CONSOLE_ENABLED.load(Ordering::Acquire));

        configure(Level::Info, true, true);
    }
}
