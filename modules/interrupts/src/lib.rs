#![cfg_attr(not(test), no_std)]
#![feature(abi_x86_interrupt)]

use core::sync::atomic::{AtomicBool, Ordering};

use module_api::{
    Capability, InitPhase, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand,
};
use spin::{Mutex, Once, RwLock};
use x86_64::registers::control::Cr2;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

pub const PIC_1_OFFSET: u8 = 32;
pub const PIC_2_OFFSET: u8 = PIC_1_OFFSET + 8;
pub const TIMER_IRQ: u8 = 0;
pub const KEYBOARD_IRQ: u8 = 1;

const PIC_1_COMMAND: u16 = 0x20;
const PIC_1_DATA: u16 = 0x21;
const PIC_2_COMMAND: u16 = 0xa0;
const PIC_2_DATA: u16 = 0xa1;
const KEYBOARD_DATA: u16 = 0x60;
const END_OF_INTERRUPT: u8 = 0x20;

static IDT: Once<InterruptDescriptorTable> = Once::new();
static PICS: Mutex<ChainedPics> = Mutex::new(ChainedPics::new(PIC_1_OFFSET, PIC_2_OFFSET));
static TIMER_CALLBACK: RwLock<Option<fn()>> = RwLock::new(None);
static KEYBOARD_CALLBACK: RwLock<Option<fn(u8)>> = RwLock::new(None);
static INITIALIZED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum InterruptIndex {
    Timer = PIC_1_OFFSET,
    Keyboard = PIC_1_OFFSET + 1,
}

pub fn init() {
    if INITIALIZED.swap(true, Ordering::AcqRel) {
        return;
    }
    let idt = IDT.call_once(build_idt);
    idt.load();
    // SAFETY: Interrupts are disabled during bootstrap. The global PIC lock
    // ensures a single owner performs the hardware reprogramming sequence.
    unsafe { PICS.lock().initialize() };
}

pub fn register_timer_callback(callback: fn()) {
    *TIMER_CALLBACK.write() = Some(callback);
    unmask_irq(TIMER_IRQ);
}

pub fn register_keyboard_callback(callback: fn(u8)) {
    *KEYBOARD_CALLBACK.write() = Some(callback);
    unmask_irq(KEYBOARD_IRQ);
}

pub fn unmask_irq(irq: u8) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        // SAFETY: The PIC is initialized, local interrupts are disabled, and
        // the global PIC lock serializes the selected mask-bit update.
        unsafe { PICS.lock().set_masked(irq, false) };
    });
}

pub fn mask_irq(irq: u8) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        // SAFETY: The PIC is initialized, local interrupts are disabled, and
        // the global PIC lock serializes the selected mask-bit update.
        unsafe { PICS.lock().set_masked(irq, true) };
    });
}

pub fn enable() {
    x86_64::instructions::interrupts::enable();
}

pub fn disable() {
    x86_64::instructions::interrupts::disable();
}

#[must_use]
pub fn are_enabled() -> bool {
    x86_64::instructions::interrupts::are_enabled()
}

pub fn halt() {
    x86_64::instructions::hlt();
}

fn build_idt() -> InterruptDescriptorTable {
    let mut idt = InterruptDescriptorTable::new();
    idt.divide_error.set_handler_fn(divide_error_handler);
    idt.debug.set_handler_fn(debug_handler);
    idt.non_maskable_interrupt.set_handler_fn(nmi_handler);
    idt.breakpoint.set_handler_fn(breakpoint_handler);
    idt.overflow.set_handler_fn(overflow_handler);
    idt.bound_range_exceeded.set_handler_fn(bound_range_handler);
    idt.invalid_opcode.set_handler_fn(invalid_opcode_handler);
    idt.device_not_available
        .set_handler_fn(device_not_available_handler);
    idt.double_fault.set_handler_fn(double_fault_handler);
    idt.invalid_tss.set_handler_fn(invalid_tss_handler);
    idt.segment_not_present
        .set_handler_fn(segment_not_present_handler);
    idt.stack_segment_fault
        .set_handler_fn(stack_segment_fault_handler);
    idt.general_protection_fault
        .set_handler_fn(general_protection_fault_handler);
    idt.page_fault.set_handler_fn(page_fault_handler);
    idt.x87_floating_point
        .set_handler_fn(x87_floating_point_handler);
    idt.alignment_check.set_handler_fn(alignment_check_handler);
    idt.machine_check.set_handler_fn(machine_check_handler);
    idt.simd_floating_point
        .set_handler_fn(simd_floating_point_handler);
    idt.virtualization.set_handler_fn(virtualization_handler);
    idt[InterruptIndex::Timer as u8].set_handler_fn(timer_interrupt_handler);
    idt[InterruptIndex::Keyboard as u8].set_handler_fn(keyboard_interrupt_handler);
    idt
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
        name: "interrupts",
        version: env!("CARGO_PKG_VERSION"),
        description: "x86_64 exception IDT and remapped 8259 PIC dispatch",
        kind: ModuleKind::KernelService,
        dependencies: &["logger"],
        optional_dependencies: &[],
        provides: &[Capability::Custom("interrupts.dispatch")],
        requires: &[Capability::Custom("log.write")],
        phase: InitPhase::InterruptsReady,
        configuration_schema: "none",
    },
    init: module_init,
    commands,
};

fn log_fatal(name: &str, stack_frame: &InterruptStackFrame) {
    custom_os_logger::panic_log(
        "interrupts",
        format_args!("fatal exception {name}\n{stack_frame:#?}"),
    );
}

fn halt_forever() -> ! {
    disable();
    loop {
        halt();
    }
}

extern "x86-interrupt" fn divide_error_handler(stack_frame: InterruptStackFrame) {
    log_fatal("DIVIDE ERROR", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn debug_handler(stack_frame: InterruptStackFrame) {
    log_fatal("DEBUG", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn nmi_handler(stack_frame: InterruptStackFrame) {
    log_fatal("NON-MASKABLE INTERRUPT", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn breakpoint_handler(stack_frame: InterruptStackFrame) {
    custom_os_logger::panic_log("interrupts", format_args!("breakpoint\n{stack_frame:#?}"));
}

extern "x86-interrupt" fn overflow_handler(stack_frame: InterruptStackFrame) {
    log_fatal("OVERFLOW", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn bound_range_handler(stack_frame: InterruptStackFrame) {
    log_fatal("BOUND RANGE EXCEEDED", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn invalid_opcode_handler(stack_frame: InterruptStackFrame) {
    log_fatal("INVALID OPCODE", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn device_not_available_handler(stack_frame: InterruptStackFrame) {
    log_fatal("DEVICE NOT AVAILABLE", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn double_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) -> ! {
    custom_os_logger::panic_log(
        "interrupts",
        format_args!("fatal exception DOUBLE FAULT code={error_code:#x}\n{stack_frame:#?}"),
    );
    halt_forever();
}

macro_rules! error_code_handler {
    ($handler:ident, $name:literal) => {
        extern "x86-interrupt" fn $handler(stack_frame: InterruptStackFrame, error_code: u64) {
            custom_os_logger::panic_log(
                "interrupts",
                format_args!(
                    "fatal exception {} code={:#x}\n{:#?}",
                    $name, error_code, stack_frame
                ),
            );
            halt_forever();
        }
    };
}

error_code_handler!(invalid_tss_handler, "INVALID TSS");
error_code_handler!(segment_not_present_handler, "SEGMENT NOT PRESENT");
error_code_handler!(stack_segment_fault_handler, "STACK SEGMENT FAULT");
error_code_handler!(general_protection_fault_handler, "GENERAL PROTECTION FAULT");
error_code_handler!(alignment_check_handler, "ALIGNMENT CHECK");

extern "x86-interrupt" fn page_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: PageFaultErrorCode,
) {
    custom_os_logger::panic_log(
        "interrupts",
        format_args!(
            "fatal exception PAGE FAULT address={:?} code={error_code:?}\n{stack_frame:#?}",
            Cr2::read()
        ),
    );
    halt_forever();
}

extern "x86-interrupt" fn x87_floating_point_handler(stack_frame: InterruptStackFrame) {
    log_fatal("X87 FLOATING POINT", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn machine_check_handler(stack_frame: InterruptStackFrame) -> ! {
    log_fatal("MACHINE CHECK", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn simd_floating_point_handler(stack_frame: InterruptStackFrame) {
    log_fatal("SIMD FLOATING POINT", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn virtualization_handler(stack_frame: InterruptStackFrame) {
    log_fatal("VIRTUALIZATION", &stack_frame);
    halt_forever();
}

extern "x86-interrupt" fn timer_interrupt_handler(_stack_frame: InterruptStackFrame) {
    if let Some(callback) = TIMER_CALLBACK.try_read().and_then(|guard| *guard) {
        callback();
    }
    // SAFETY: This handler runs only for the remapped master-PIC timer vector.
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Timer as u8);
    };
}

extern "x86-interrupt" fn keyboard_interrupt_handler(_stack_frame: InterruptStackFrame) {
    // SAFETY: Port 0x60 is the PS/2 data register and this handler owns reads
    // generated by keyboard IRQ1.
    let scancode = unsafe { inb(KEYBOARD_DATA) };
    if let Some(callback) = KEYBOARD_CALLBACK.try_read().and_then(|guard| *guard) {
        callback(scancode);
    }
    // SAFETY: This handler runs only for the remapped master-PIC keyboard vector.
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Keyboard as u8);
    };
}

struct ChainedPics {
    offset_1: u8,
    offset_2: u8,
    mask_1: u8,
    mask_2: u8,
}

impl ChainedPics {
    const fn new(offset_1: u8, offset_2: u8) -> Self {
        Self {
            offset_1,
            offset_2,
            mask_1: 0xff,
            mask_2: 0xff,
        }
    }

    unsafe fn initialize(&mut self) {
        // SAFETY: The caller has disabled interrupts and holds the unique PIC
        // lock for the full 8259 initialization command sequence.
        unsafe {
            let mask_1 = inb(PIC_1_DATA);
            let mask_2 = inb(PIC_2_DATA);
            self.mask_1 = mask_1;
            self.mask_2 = mask_2;
            outb(PIC_1_COMMAND, 0x11);
            io_wait();
            outb(PIC_2_COMMAND, 0x11);
            io_wait();
            outb(PIC_1_DATA, self.offset_1);
            io_wait();
            outb(PIC_2_DATA, self.offset_2);
            io_wait();
            outb(PIC_1_DATA, 4);
            io_wait();
            outb(PIC_2_DATA, 2);
            io_wait();
            outb(PIC_1_DATA, 0x01);
            io_wait();
            outb(PIC_2_DATA, 0x01);
            io_wait();
            outb(PIC_1_DATA, mask_1);
            outb(PIC_2_DATA, mask_2);
        }
    }

    unsafe fn set_masked(&mut self, irq: u8, masked: bool) {
        let (port, bit, mask) = if irq < 8 {
            (PIC_1_DATA, irq, &mut self.mask_1)
        } else if irq < 16 {
            (PIC_2_DATA, irq - 8, &mut self.mask_2)
        } else {
            return;
        };
        // SAFETY: The caller serializes PIC access. The selected data port and
        // mask bit correspond to the validated IRQ range above.
        unsafe {
            if masked {
                *mask |= 1 << bit;
            } else {
                *mask &= !(1 << bit);
            }
            outb(port, *mask);
            if irq >= 8 && !masked {
                self.mask_1 &= !(1 << 2);
                outb(PIC_1_DATA, self.mask_1);
            }
        }
    }

    unsafe fn notify_end_of_interrupt(&mut self, interrupt_id: u8) {
        // SAFETY: The IRQ was delivered by the initialized chained PICs. Slave
        // IRQs require an EOI on both controllers, in slave-then-master order.
        unsafe {
            if interrupt_id >= self.offset_2 {
                outb(PIC_2_COMMAND, END_OF_INTERRUPT);
            }
            if interrupt_id >= self.offset_1 {
                outb(PIC_1_COMMAND, END_OF_INTERRUPT);
            }
        }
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

#[cfg(target_arch = "x86_64")]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: The caller validates ownership and semantics of the I/O port.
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

#[cfg(target_arch = "x86_64")]
unsafe fn io_wait() {
    // SAFETY: Port 0x80 is the conventional legacy delay port and the value is
    // intentionally discarded by compatible hardware and QEMU.
    unsafe { outb(0x80, 0) };
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn outb(_port: u16, _value: u8) {}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn inb(_port: u16) -> u8 {
    0xff
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn io_wait() {}

#[cfg(test)]
mod tests {
    use super::{InterruptIndex, KEYBOARD_IRQ, PIC_1_OFFSET, TIMER_IRQ};

    #[test]
    fn irq_vectors_match_pic_remap() {
        assert_eq!(InterruptIndex::Timer as u8, PIC_1_OFFSET + TIMER_IRQ);
        assert_eq!(InterruptIndex::Keyboard as u8, PIC_1_OFFSET + KEYBOARD_IRQ);
    }
}
