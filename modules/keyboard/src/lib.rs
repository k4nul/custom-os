#![cfg_attr(not(test), no_std)]

use core::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};

use module_api::{
    Capability, InitPhase, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand,
};
use spin::Mutex;

pub const QUEUE_CAPACITY: usize = 256;
pub const MAX_QUEUE_CAPACITY: usize = 4096;
const CONTROLLER_DATA: u16 = 0x60;
const CONTROLLER_STATUS_COMMAND: u16 = 0x64;
const STATUS_INPUT_FULL: u8 = 1 << 1;
const IO_WAIT_SPINS: usize = 100_000;
const MODIFIER_LEFT_SHIFT: u8 = 1 << 0;
const MODIFIER_RIGHT_SHIFT: u8 = 1 << 1;
const MODIFIER_CONTROL: u8 = 1 << 2;
const MODIFIER_CAPS_LOCK: u8 = 1 << 3;

static SCANCODES: ScancodeQueue<MAX_QUEUE_CAPACITY> = ScancodeQueue::new();
static ACTIVE_QUEUE_CAPACITY: AtomicUsize = AtomicUsize::new(QUEUE_CAPACITY);
static DECODER: Mutex<Set1Decoder> = Mutex::new(Set1Decoder::new());

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueCapacityError {
    TooSmall,
    TooLarge,
    QueueNotEmpty,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyState {
    Pressed,
    Released,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyCode {
    Character,
    Escape,
    Backspace,
    Tab,
    Enter,
    LeftControl,
    LeftShift,
    RightShift,
    LeftAlt,
    CapsLock,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Delete,
    Unknown(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub state: KeyState,
    pub character: Option<char>,
}

/// A wait-free single-producer/single-consumer ring used between IRQ1 and the
/// kernel event loop. One slot remains unused to distinguish full from empty.
pub struct ScancodeQueue<const N: usize> {
    slots: [AtomicU8; N],
    head: AtomicUsize,
    tail: AtomicUsize,
    dropped: AtomicU64,
}

impl<const N: usize> ScancodeQueue<N> {
    /// Creates an empty SPSC queue with `N - 1` usable slots.
    ///
    /// # Panics
    ///
    /// Panics when instantiated with fewer than two physical slots.
    #[must_use]
    pub const fn new() -> Self {
        assert!(N >= 2, "scancode queue needs at least two slots");
        Self {
            slots: [const { AtomicU8::new(0) }; N],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    /// Enqueues one byte from the interrupt producer.
    ///
    /// # Errors
    ///
    /// Returns [`QueueFull`] when the consumer has not freed a slot.
    pub fn push(&self, scancode: u8) -> Result<(), QueueFull> {
        let head = self.head.load(Ordering::Relaxed);
        let next = (head + 1) % N;
        if next == self.tail.load(Ordering::Acquire) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return Err(QueueFull);
        }
        self.slots[head].store(scancode, Ordering::Relaxed);
        self.head.store(next, Ordering::Release);
        Ok(())
    }

    fn push_with_capacity(&self, scancode: u8, capacity: usize) -> Result<(), QueueFull> {
        let head = self.head.load(Ordering::Relaxed);
        let next = (head + 1) % capacity;
        if next == self.tail.load(Ordering::Acquire) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return Err(QueueFull);
        }
        self.slots[head].store(scancode, Ordering::Relaxed);
        self.head.store(next, Ordering::Release);
        Ok(())
    }

    fn pop_with_capacity(&self, capacity: usize) -> Option<u8> {
        let tail = self.tail.load(Ordering::Relaxed);
        if tail == self.head.load(Ordering::Acquire) {
            return None;
        }
        let scancode = self.slots[tail].load(Ordering::Relaxed);
        self.tail.store((tail + 1) % capacity, Ordering::Release);
        Some(scancode)
    }

    fn reset_empty_indices(&self) {
        self.head.store(0, Ordering::Release);
        self.tail.store(0, Ordering::Release);
    }

    #[must_use]
    pub fn pop(&self) -> Option<u8> {
        let tail = self.tail.load(Ordering::Relaxed);
        if tail == self.head.load(Ordering::Acquire) {
            return None;
        }
        let scancode = self.slots[tail].load(Ordering::Relaxed);
        self.tail.store((tail + 1) % N, Ordering::Release);
        Some(scancode)
    }

    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Acquire)
    }
}

impl<const N: usize> Default for ScancodeQueue<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueFull;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Set1Decoder {
    modifiers: u8,
    extended: bool,
}

impl Set1Decoder {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            modifiers: 0,
            extended: false,
        }
    }

    pub fn decode(&mut self, scancode: u8) -> Option<KeyEvent> {
        if scancode == 0xe0 {
            self.extended = true;
            return None;
        }
        if matches!(scancode, 0xe1 | 0xfa | 0xfe) {
            self.extended = false;
            return None;
        }

        let extended = core::mem::take(&mut self.extended);
        let pressed = scancode & 0x80 == 0;
        let base = scancode & 0x7f;
        let state = if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        };

        let code = if extended {
            match base {
                0x1c => KeyCode::Enter,
                0x1d => KeyCode::LeftControl,
                0x35 => KeyCode::Character,
                0x38 => KeyCode::LeftAlt,
                0x47 => KeyCode::Home,
                0x48 => KeyCode::Up,
                0x4b => KeyCode::Left,
                0x4d => KeyCode::Right,
                0x4f => KeyCode::End,
                0x50 => KeyCode::Down,
                0x53 => KeyCode::Delete,
                _ => KeyCode::Unknown(base),
            }
        } else {
            match base {
                0x01 => KeyCode::Escape,
                0x0e => KeyCode::Backspace,
                0x0f => KeyCode::Tab,
                0x1c => KeyCode::Enter,
                0x1d => KeyCode::LeftControl,
                0x2a => KeyCode::LeftShift,
                0x36 => KeyCode::RightShift,
                0x38 => KeyCode::LeftAlt,
                0x3a => KeyCode::CapsLock,
                value if printable(value) => KeyCode::Character,
                _ => KeyCode::Unknown(base),
            }
        };

        match code {
            KeyCode::LeftShift => self.set_modifier(MODIFIER_LEFT_SHIFT, pressed),
            KeyCode::RightShift => self.set_modifier(MODIFIER_RIGHT_SHIFT, pressed),
            KeyCode::LeftControl => self.set_modifier(MODIFIER_CONTROL, pressed),
            KeyCode::CapsLock if pressed => self.modifiers ^= MODIFIER_CAPS_LOCK,
            _ => {}
        }

        let character = if pressed {
            match code {
                KeyCode::Enter => Some('\n'),
                KeyCode::Backspace => Some('\u{8}'),
                KeyCode::Tab => Some('\t'),
                KeyCode::Character => self.character(base, extended),
                _ => None,
            }
        } else {
            None
        };
        Some(KeyEvent {
            code,
            state,
            character,
        })
    }

    fn character(self, scancode: u8, extended: bool) -> Option<char> {
        if extended {
            return (scancode == 0x35).then_some('/');
        }
        let shift = self.modifiers & (MODIFIER_LEFT_SHIFT | MODIFIER_RIGHT_SHIFT) != 0;
        let caps_lock = self.modifiers & MODIFIER_CAPS_LOCK != 0;
        let mut character = unshifted_character(scancode)?;
        if character.is_ascii_alphabetic() {
            if shift ^ caps_lock {
                character = character.to_ascii_uppercase();
            }
            if self.modifiers & MODIFIER_CONTROL != 0 {
                return char::from_u32(u32::from(character.to_ascii_uppercase() as u8 - b'A' + 1));
            }
            return Some(character);
        }
        if shift {
            character = shifted_symbol(character);
        }
        Some(character)
    }

    fn set_modifier(&mut self, modifier: u8, enabled: bool) {
        if enabled {
            self.modifiers |= modifier;
        } else {
            self.modifiers &= !modifier;
        }
    }
}

pub fn init() {
    // SAFETY: Bootstrap owns the legacy PS/2 controller while interrupts are
    // disabled. The bounded waits prevent a missing controller from hanging.
    unsafe { enable_keyboard_interface() };
    custom_os_interrupts::register_keyboard_callback(on_scancode);
}

/// Configures the maximum number of scancodes retained by the global IRQ queue.
///
/// # Errors
///
/// Returns an error unless `capacity` is in `16..=MAX_QUEUE_CAPACITY`, or when
/// scancodes are still pending under the previous capacity.
pub fn configure_queue_capacity(capacity: usize) -> Result<(), QueueCapacityError> {
    if capacity < 16 {
        return Err(QueueCapacityError::TooSmall);
    }
    if capacity > MAX_QUEUE_CAPACITY {
        return Err(QueueCapacityError::TooLarge);
    }
    if SCANCODES.head.load(Ordering::Acquire) != SCANCODES.tail.load(Ordering::Acquire) {
        return Err(QueueCapacityError::QueueNotEmpty);
    }
    SCANCODES.reset_empty_indices();
    ACTIVE_QUEUE_CAPACITY.store(capacity, Ordering::Release);
    Ok(())
}

#[must_use]
pub fn pop_event() -> Option<KeyEvent> {
    let capacity = ACTIVE_QUEUE_CAPACITY.load(Ordering::Acquire);
    while let Some(scancode) = SCANCODES.pop_with_capacity(capacity) {
        if let Some(event) = DECODER.lock().decode(scancode) {
            return Some(event);
        }
    }
    None
}

#[must_use]
pub fn pop_char() -> Option<char> {
    while let Some(event) = pop_event() {
        if event.state == KeyState::Pressed
            && let Some(character) = event.character
        {
            return Some(character);
        }
    }
    None
}

#[must_use]
pub fn dropped_scancodes() -> u64 {
    SCANCODES.dropped()
}

fn on_scancode(scancode: u8) {
    let capacity = ACTIVE_QUEUE_CAPACITY.load(Ordering::Acquire);
    let _ = SCANCODES.push_with_capacity(scancode, capacity);
}

const fn printable(scancode: u8) -> bool {
    matches!(
        scancode,
        0x02..=0x0d | 0x10..=0x1b | 0x1e..=0x29 | 0x2b..=0x35 | 0x37 | 0x39
    )
}

const fn unshifted_character(scancode: u8) -> Option<char> {
    match scancode {
        0x02 => Some('1'),
        0x03 => Some('2'),
        0x04 => Some('3'),
        0x05 => Some('4'),
        0x06 => Some('5'),
        0x07 => Some('6'),
        0x08 => Some('7'),
        0x09 => Some('8'),
        0x0a => Some('9'),
        0x0b => Some('0'),
        0x0c => Some('-'),
        0x0d => Some('='),
        0x10 => Some('q'),
        0x11 => Some('w'),
        0x12 => Some('e'),
        0x13 => Some('r'),
        0x14 => Some('t'),
        0x15 => Some('y'),
        0x16 => Some('u'),
        0x17 => Some('i'),
        0x18 => Some('o'),
        0x19 => Some('p'),
        0x1a => Some('['),
        0x1b => Some(']'),
        0x1e => Some('a'),
        0x1f => Some('s'),
        0x20 => Some('d'),
        0x21 => Some('f'),
        0x22 => Some('g'),
        0x23 => Some('h'),
        0x24 => Some('j'),
        0x25 => Some('k'),
        0x26 => Some('l'),
        0x27 => Some(';'),
        0x28 => Some('\''),
        0x29 => Some('`'),
        0x2b => Some('\\'),
        0x2c => Some('z'),
        0x2d => Some('x'),
        0x2e => Some('c'),
        0x2f => Some('v'),
        0x30 => Some('b'),
        0x31 => Some('n'),
        0x32 => Some('m'),
        0x33 => Some(','),
        0x34 => Some('.'),
        0x35 => Some('/'),
        0x37 => Some('*'),
        0x39 => Some(' '),
        _ => None,
    }
}

const fn shifted_symbol(character: char) -> char {
    match character {
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        ';' => ':',
        '\'' => '"',
        '`' => '~',
        '\\' => '|',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        other => other,
    }
}

#[cfg(target_arch = "x86_64")]
unsafe fn enable_keyboard_interface() {
    // SAFETY: The caller owns the PS/2 controller and performs each command
    // only after its bounded input-buffer readiness check.
    unsafe {
        if wait_for_input_empty() {
            outb(CONTROLLER_STATUS_COMMAND, 0xae);
        }
        if wait_for_input_empty() {
            outb(CONTROLLER_DATA, 0xf4);
        }
    }
}

#[cfg(target_arch = "x86_64")]
unsafe fn wait_for_input_empty() -> bool {
    for _ in 0..IO_WAIT_SPINS {
        // SAFETY: Port 0x64 is the PS/2 controller status register.
        if unsafe { inb(CONTROLLER_STATUS_COMMAND) } & STATUS_INPUT_FULL == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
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

#[cfg(not(target_arch = "x86_64"))]
unsafe fn enable_keyboard_interface() {}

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
        name: "keyboard",
        version: env!("CARGO_PKG_VERSION"),
        description: "PS/2 set-1 keyboard decoder with a bounded IRQ queue",
        kind: ModuleKind::Driver,
        dependencies: &["interrupts"],
        optional_dependencies: &[],
        provides: &[Capability::KeyboardInput],
        requires: &[Capability::Custom("interrupts.dispatch")],
        phase: InitPhase::DeviceReady,
        configuration_schema: "queue_capacity: integer in 16..=4096",
    },
    init: module_init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::{
        ACTIVE_QUEUE_CAPACITY, KeyCode, KeyState, MAX_QUEUE_CAPACITY, QUEUE_CAPACITY,
        QueueCapacityError, SCANCODES, ScancodeQueue, Set1Decoder, configure_queue_capacity,
        on_scancode,
    };
    use core::sync::atomic::Ordering;

    #[test]
    fn queue_is_fifo_and_reports_overflow() {
        let queue = ScancodeQueue::<4>::new();
        assert!(queue.push(1).is_ok());
        assert!(queue.push(2).is_ok());
        assert!(queue.push(3).is_ok());
        assert!(queue.push(4).is_err());
        assert_eq!(queue.dropped(), 1);
        assert_eq!(queue.pop(), Some(1));
        assert_eq!(queue.pop(), Some(2));
        assert_eq!(queue.pop(), Some(3));
        assert_eq!(queue.pop(), None);
    }

    #[test]
    fn decodes_shift_caps_release_and_extended_keys() {
        let mut decoder = Set1Decoder::new();
        assert_eq!(decoder.decode(0x2a).unwrap().code, KeyCode::LeftShift);
        let uppercase = decoder.decode(0x1e).unwrap();
        assert_eq!(uppercase.character, Some('A'));
        assert_eq!(decoder.decode(0x9e).unwrap().state, KeyState::Released);
        decoder.decode(0xaa);
        decoder.decode(0x3a);
        assert_eq!(decoder.decode(0x1e).unwrap().character, Some('A'));
        assert_eq!(decoder.decode(0xe0), None);
        assert_eq!(decoder.decode(0x4b).unwrap().code, KeyCode::Left);
    }

    #[test]
    fn maps_enter_and_backspace_for_shell_input() {
        let mut decoder = Set1Decoder::new();
        assert_eq!(decoder.decode(0x1c).unwrap().character, Some('\n'));
        assert_eq!(decoder.decode(0x0e).unwrap().character, Some('\u{8}'));
    }

    #[test]
    fn configured_capacity_bounds_the_global_irq_queue() {
        while SCANCODES.pop().is_some() {}
        let dropped_before = SCANCODES.dropped();

        assert_eq!(
            configure_queue_capacity(15),
            Err(QueueCapacityError::TooSmall)
        );
        assert_eq!(
            configure_queue_capacity(MAX_QUEUE_CAPACITY + 1),
            Err(QueueCapacityError::TooLarge)
        );
        configure_queue_capacity(16).unwrap();
        assert_eq!(ACTIVE_QUEUE_CAPACITY.load(Ordering::Acquire), 16);

        for scancode in 0..15 {
            on_scancode(scancode);
        }
        on_scancode(15);
        assert_eq!(SCANCODES.dropped(), dropped_before + 1);
        for scancode in 0..15 {
            assert_eq!(SCANCODES.pop_with_capacity(16), Some(scancode));
        }
        assert_eq!(SCANCODES.pop_with_capacity(16), None);

        configure_queue_capacity(QUEUE_CAPACITY).unwrap();
    }
}
