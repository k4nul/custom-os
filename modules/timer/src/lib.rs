#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use core::time::Duration;

use module_api::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase,
    ModuleError, ModuleErrorCode, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand,
};
use spin::RwLock;

pub const DEFAULT_FREQUENCY_HZ: u32 = 100;
pub const MAX_LISTENERS: usize = 8;
const PIT_INPUT_HZ: u32 = 1_193_182;
const PIT_CHANNEL_0: u16 = 0x40;
const PIT_COMMAND: u16 = 0x43;

static TICKS: AtomicU64 = AtomicU64::new(0);
static FREQUENCY_HZ: AtomicU32 = AtomicU32::new(DEFAULT_FREQUENCY_HZ);
static REQUESTED_FREQUENCY_HZ: AtomicU32 = AtomicU32::new(DEFAULT_FREQUENCY_HZ);
type TickListener = fn(u64);
type ListenerSlots = [Option<TickListener>; MAX_LISTENERS];
static LISTENERS: RwLock<ListenerSlots> = RwLock::new([None; MAX_LISTENERS]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimerError {
    FrequencyTooLow,
    FrequencyTooHigh,
    ListenerTableFull,
}

/// Stores the PIT frequency that registration initialization will apply.
///
/// # Errors
///
/// Returns an error when `requested_hz` cannot be represented by the PIT's
/// 16-bit divisor.
pub fn configure(requested_hz: u32) -> Result<(), TimerError> {
    pit_divisor(requested_hz)?;
    REQUESTED_FREQUENCY_HZ.store(requested_hz, Ordering::Release);
    Ok(())
}

/// Programs PIT channel 0 and installs the timer IRQ callback.
///
/// # Errors
///
/// Returns an error when `requested_hz` cannot be represented by the PIT's
/// 16-bit divisor.
pub fn init(requested_hz: u32) -> Result<u32, TimerError> {
    let (divisor, actual_hz) = pit_divisor(requested_hz)?;
    // SAFETY: The kernel owns PIT channel 0, interrupts are disabled during
    // bootstrap, and `divisor` is validated to the 16-bit hardware range.
    unsafe { program_pit(divisor) };
    FREQUENCY_HZ.store(actual_hz, Ordering::Release);
    custom_os_interrupts::register_timer_callback(on_tick);
    Ok(actual_hz)
}

#[must_use]
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Acquire)
}

#[must_use]
pub fn frequency_hz() -> u32 {
    FREQUENCY_HZ.load(Ordering::Acquire)
}

#[must_use]
pub fn uptime() -> Duration {
    let frequency = u64::from(frequency_hz().max(1));
    let ticks = ticks();
    let seconds = ticks / frequency;
    let remainder = ticks % frequency;
    let nanos = remainder.saturating_mul(1_000_000_000) / frequency;
    Duration::new(seconds, u32::try_from(nanos).unwrap_or(999_999_999))
}

#[must_use]
pub fn uptime_millis() -> u64 {
    let frequency = u64::from(frequency_hz().max(1));
    ticks().saturating_mul(1_000) / frequency
}

/// Registers an idempotent fixed-table callback invoked from the timer IRQ.
///
/// # Errors
///
/// Returns [`TimerError::ListenerTableFull`] when all callback slots are used.
pub fn register_listener(listener: TickListener) -> Result<(), TimerError> {
    let mut listeners = LISTENERS.write();
    if listeners
        .iter()
        .flatten()
        .any(|current| core::ptr::fn_addr_eq(*current, listener))
    {
        return Ok(());
    }
    let slot = listeners
        .iter_mut()
        .find(|slot| slot.is_none())
        .ok_or(TimerError::ListenerTableFull)?;
    *slot = Some(listener);
    Ok(())
}

fn on_tick() {
    let mut current = TICKS.load(Ordering::Acquire);
    let tick = loop {
        let next = current.saturating_add(1);
        match TICKS.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break next,
            Err(observed) => current = observed,
        }
    };
    custom_os_logger::set_tick(tick);
    if let Some(listeners) = LISTENERS.try_read() {
        for listener in listeners.iter().flatten() {
            listener(tick);
        }
    }
}

fn pit_divisor(requested_hz: u32) -> Result<(u16, u32), TimerError> {
    if requested_hz == 0 {
        return Err(TimerError::FrequencyTooLow);
    }
    if requested_hz > PIT_INPUT_HZ {
        return Err(TimerError::FrequencyTooHigh);
    }
    let rounded = PIT_INPUT_HZ
        .saturating_add(requested_hz / 2)
        .checked_div(requested_hz)
        .unwrap_or(0);
    if rounded == 0 {
        return Err(TimerError::FrequencyTooHigh);
    }
    if rounded > u32::from(u16::MAX) {
        return Err(TimerError::FrequencyTooLow);
    }
    let divisor = u16::try_from(rounded).map_err(|_| TimerError::FrequencyTooLow)?;
    let actual_hz = PIT_INPUT_HZ / u32::from(divisor);
    Ok((divisor, actual_hz))
}

fn module_init(_context: &module_api::InitializationContext) -> ModuleResult {
    init(REQUESTED_FREQUENCY_HZ.load(Ordering::Acquire))
        .map(|_| ())
        .map_err(|_| {
            ModuleError::new(
                ModuleErrorCode::InitializationFailed,
                "PIT frequency cannot be represented",
            )
        })
}

fn uptime_command(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if !arguments.is_empty() {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: uptime",
        ));
    }

    output.write_line(&format!(
        "uptime: {} ms ({} ticks at {} Hz)",
        uptime_millis(),
        ticks(),
        frequency_hz()
    ));
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "uptime",
    usage: "uptime",
    description: "show elapsed timer ticks and uptime",
    handler: uptime_command,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "timer",
        version: env!("CARGO_PKG_VERSION"),
        description: "PIT ticks, uptime, and bounded listener callbacks",
        kind: ModuleKind::Driver,
        dependencies: &["interrupts", "logger"],
        optional_dependencies: &[],
        provides: &[Capability::TimerTicks, Capability::Custom("timer.uptime")],
        requires: &[
            Capability::Custom("interrupts.dispatch"),
            Capability::Custom("log.write"),
        ],
        phase: InitPhase::DeviceReady,
        configuration_schema: "frequency_hz: integer in 19..=1193182",
    },
    init: module_init,
    commands,
};

#[cfg(target_arch = "x86_64")]
unsafe fn program_pit(divisor: u16) {
    let [low, high] = divisor.to_le_bytes();
    // SAFETY: The caller owns PIT channel 0 and supplies a non-zero validated
    // divisor. Mode 3 with low/high byte access is supported by the 8254/QEMU.
    unsafe {
        outb(PIT_COMMAND, 0x36);
        outb(PIT_CHANNEL_0, low);
        outb(PIT_CHANNEL_0, high);
    }
}

#[cfg(target_arch = "x86_64")]
unsafe fn outb(port: u16, value: u8) {
    // SAFETY: The caller validates ownership and semantics of the I/O port.
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn program_pit(_divisor: u16) {}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_FREQUENCY_HZ, PIT_INPUT_HZ, REGISTRATION, REQUESTED_FREQUENCY_HZ, TimerError,
        configure, pit_divisor,
    };
    use alloc::string::String;
    use core::sync::atomic::Ordering;
    use module_api::{CommandErrorCode, CommandOutput};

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
    fn computes_expected_divisor_for_common_frequency() {
        let (divisor, actual) = pit_divisor(100).unwrap();
        assert_eq!(divisor, 11_932);
        assert_eq!(actual, PIT_INPUT_HZ / 11_932);
    }

    #[test]
    fn rejects_unrepresentable_frequency() {
        assert_eq!(pit_divisor(1), Err(TimerError::FrequencyTooLow));
        assert_eq!(
            pit_divisor(PIT_INPUT_HZ + 1),
            Err(TimerError::FrequencyTooHigh)
        );
    }

    #[test]
    fn configure_stores_only_representable_frequencies() {
        configure(250).unwrap();
        assert_eq!(REQUESTED_FREQUENCY_HZ.load(Ordering::Acquire), 250);
        assert_eq!(configure(1), Err(TimerError::FrequencyTooLow));
        assert_eq!(REQUESTED_FREQUENCY_HZ.load(Ordering::Acquire), 250);
        configure(DEFAULT_FREQUENCY_HZ).unwrap();
    }

    #[test]
    fn uptime_command_reports_ticks_frequency_and_elapsed_time() {
        let commands = (REGISTRATION.commands)();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "uptime");

        let mut output = Buffer::default();
        (commands[0].handler)(&[], &mut output).unwrap();
        assert_eq!(
            output.0,
            format!("uptime: 0 ms (0 ticks at {DEFAULT_FREQUENCY_HZ} Hz)\n")
        );
    }

    #[test]
    fn uptime_command_rejects_arguments() {
        let command = &(REGISTRATION.commands)()[0];
        let error = (command.handler)(&["extra"], &mut Buffer::default()).unwrap_err();
        assert_eq!(error.code, CommandErrorCode::InvalidArguments);
        assert_eq!(error.message, "usage: uptime");
    }
}
