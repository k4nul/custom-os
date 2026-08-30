#![cfg_attr(not(test), no_std)]

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use module_api::{
    Capability, InitPhase, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand,
};
use spin::Mutex;

const COM1_BASE: u16 = 0x3f8;
const LINE_STATUS_REGISTER: u16 = COM1_BASE + 5;
const TRANSMIT_READY: u8 = 1 << 5;
const MAX_READY_SPINS: usize = 100_000;

static SERIAL: Mutex<SerialPort> = Mutex::new(SerialPort::new(COM1_BASE));
static INITIALIZED: AtomicBool = AtomicBool::new(false);

/// Initializes the legacy COM1 UART for 38,400 baud, 8-N-1 operation.
pub fn init() {
    let mut serial = SERIAL.lock();
    serial.initialize();
    INITIALIZED.store(true, Ordering::Release);
}

#[must_use]
pub fn is_initialized() -> bool {
    INITIALIZED.load(Ordering::Acquire)
}

/// Writes through the synchronized serial sink.
pub fn write(args: fmt::Arguments<'_>) {
    if !is_initialized() {
        init();
    }
    let _ = fmt::write(&mut *SERIAL.lock(), args);
}

/// Writes without waiting for the normal serial lock.
///
/// This is intended for panic paths, where the interrupted code may already
/// hold the lock. Output can be interleaved, but the panic path cannot deadlock.
pub fn panic_write(args: fmt::Arguments<'_>) {
    if let Some(mut serial) = SERIAL.try_lock() {
        if !is_initialized() {
            serial.initialize();
            INITIALIZED.store(true, Ordering::Release);
        }
        let _ = fmt::write(&mut *serial, args);
        return;
    }

    let mut emergency = SerialPort::new(COM1_BASE);
    let _ = fmt::write(&mut emergency, args);
}

#[doc(hidden)]
pub fn write_str(value: &str) {
    write(format_args!("{value}"));
}

#[macro_export]
macro_rules! serial_print {
    ($($arg:tt)*) => {
        $crate::write(core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! serial_println {
    () => {
        $crate::write(core::format_args!("\n"))
    };
    ($fmt:expr) => {
        $crate::write(core::format_args!(concat!($fmt, "\n")))
    };
    ($fmt:expr, $($arg:tt)*) => {
        $crate::write(core::format_args!(concat!($fmt, "\n"), $($arg)*))
    };
}

#[allow(clippy::unnecessary_wraps, reason = "ModuleInit requires ModuleResult")]
fn module_init(_context: &module_api::InitializationContext) -> ModuleResult {
    init();
    Ok(())
}

fn commands() -> &'static [ShellCommand] {
    &[]
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "serial",
        version: env!("CARGO_PKG_VERSION"),
        description: "COM1 serial output for diagnostics, logs, and panic reporting",
        kind: ModuleKind::Driver,
        dependencies: &[],
        optional_dependencies: &[],
        provides: &[Capability::SerialOutput],
        requires: &[],
        phase: InitPhase::EarlyBoot,
        configuration_schema: "none",
    },
    init: module_init,
    commands,
};

struct SerialPort {
    base: u16,
}

impl SerialPort {
    const fn new(base: u16) -> Self {
        Self { base }
    }

    fn initialize(&mut self) {
        // SAFETY: These are the standard legacy COM1 UART ports. The kernel is
        // the sole owner of this device, and initialization is serialized.
        unsafe {
            outb(self.base + 1, 0x00);
            outb(self.base + 3, 0x80);
            outb(self.base, 0x03);
            outb(self.base + 1, 0x00);
            outb(self.base + 3, 0x03);
            outb(self.base + 2, 0xc7);
            outb(self.base + 4, 0x0b);
        }
    }

    fn write_byte(&mut self, byte: u8) {
        for _ in 0..MAX_READY_SPINS {
            // SAFETY: Reading the COM1 line-status port is side-effect free and
            // the kernel exclusively owns the configured UART.
            if unsafe { inb(LINE_STATUS_REGISTER) } & TRANSMIT_READY != 0 {
                // SAFETY: COM1 was configured before normal writes. On panic
                // paths this is still a valid legacy UART data-port access.
                unsafe { outb(self.base, byte) };
                return;
            }
            core::hint::spin_loop();
        }
    }
}

impl fmt::Write for SerialPort {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        for_each_normalized_byte(value, |byte| self.write_byte(byte));
        Ok(())
    }
}

fn for_each_normalized_byte(value: &str, mut write_byte: impl FnMut(u8)) {
    let mut previous_was_cr = false;
    for byte in value.bytes() {
        if byte == b'\n' && !previous_was_cr {
            write_byte(b'\r');
        }
        write_byte(byte);
        previous_was_cr = byte == b'\r';
    }
}

#[cfg(target_arch = "x86_64")]
unsafe fn outb(port: u16, value: u8) {
    // SAFETY: The caller establishes that `port` belongs to the device it is
    // driving and that the I/O operation is valid for the current privilege.
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(target_arch = "x86_64")]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: The caller establishes that `port` belongs to the device it is
    // reading and that the I/O operation is valid for the current privilege.
    unsafe {
        core::arch::asm!(
            "in al, dx",
            in("dx") port,
            out("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn outb(_port: u16, _value: u8) {}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn inb(_port: u16) -> u8 {
    TRANSMIT_READY
}

#[cfg(test)]
mod tests {
    use super::for_each_normalized_byte;

    #[test]
    fn normalizes_lf_without_doubling_crlf() {
        let mut bytes = Vec::new();
        for_each_normalized_byte("one\ntwo\r\nthree", |byte| bytes.push(byte));
        assert_eq!(bytes, b"one\r\ntwo\r\nthree");
    }
}
