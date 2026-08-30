#![cfg_attr(not(test), no_std)]

use core::fmt;

use module_api::{
    Capability, InitPhase, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand,
};
use spin::Mutex;

const GLYPH_WIDTH: usize = 5;
const GLYPH_HEIGHT: usize = 7;
const CELL_WIDTH: usize = GLYPH_WIDTH + 1;
const CELL_HEIGHT: usize = GLYPH_HEIGHT + 1;
const FOREGROUND: RgbColor = RgbColor::new(0xe8, 0xea, 0xed);
const BACKGROUND: RgbColor = RgbColor::new(0x10, 0x14, 0x1a);

static CONSOLE: Mutex<Console> = Mutex::new(Console::empty());

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PixelFormat {
    Rgb,
    Bgr,
    U8,
    Unknown,
}

/// Description of a bootloader-owned framebuffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FramebufferConfig {
    pub address: usize,
    pub byte_len: usize,
    pub width: usize,
    pub height: usize,
    /// Number of pixels between the start of adjacent scanlines.
    pub stride: usize,
    pub bytes_per_pixel: usize,
    pub pixel_format: PixelFormat,
}

/// Attaches the global console to the bootloader framebuffer.
///
/// # Safety
///
/// `config.address..config.address + config.byte_len` must remain mapped,
/// writable, and exclusively owned by the console for the rest of execution.
///
/// # Errors
///
/// Returns an error when dimensions, stride, pixel width, address arithmetic,
/// or the described buffer length cannot contain the complete framebuffer.
pub unsafe fn init(config: FramebufferConfig) -> Result<(), ConsoleError> {
    Framebuffer::validate(config)?;
    let mut console = CONSOLE.lock();
    console.framebuffer = Some(Framebuffer { config });
    console.cursor = Cursor::new(config.width / CELL_WIDTH, config.height / CELL_HEIGHT);
    console.clear();
    Ok(())
}

#[must_use]
pub fn is_initialized() -> bool {
    CONSOLE.lock().framebuffer.is_some()
}

pub fn write(args: fmt::Arguments<'_>) {
    let _ = fmt::write(&mut *CONSOLE.lock(), args);
}

/// Best-effort framebuffer output that never waits for a lock held by the
/// interrupted code. Serial remains the authoritative panic sink.
pub fn panic_write(args: fmt::Arguments<'_>) {
    if let Some(mut console) = CONSOLE.try_lock() {
        let _ = fmt::write(&mut *console, args);
    }
}

pub fn clear() {
    CONSOLE.lock().clear();
}

#[macro_export]
macro_rules! console_print {
    ($($arg:tt)*) => {
        $crate::write(core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! console_println {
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
    // A framebuffer is optional in headless boots; serial remains available.
    Ok(())
}

fn commands() -> &'static [ShellCommand] {
    &[]
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "console",
        version: env!("CARGO_PKG_VERSION"),
        description: "framebuffer-backed text console with scrolling",
        kind: ModuleKind::Driver,
        dependencies: &[],
        optional_dependencies: &["serial"],
        provides: &[Capability::ConsoleOutput],
        requires: &[],
        phase: InitPhase::EarlyBoot,
        configuration_schema: "bootloader framebuffer supplied at runtime",
    },
    init: module_init,
    commands,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsoleError {
    ZeroDimensions,
    InvalidStride,
    InvalidPixelWidth,
    BufferTooSmall,
    AddressOverflow,
}

struct Console {
    framebuffer: Option<Framebuffer>,
    cursor: Cursor,
}

impl Console {
    const fn empty() -> Self {
        Self {
            framebuffer: None,
            cursor: Cursor::new(0, 0),
        }
    }

    fn clear(&mut self) {
        if let Some(framebuffer) = &mut self.framebuffer {
            framebuffer.fill(BACKGROUND);
        }
        self.cursor.home();
    }

    fn write_character(&mut self, character: char) {
        let Some(framebuffer) = &mut self.framebuffer else {
            return;
        };

        match character {
            '\n' => self.cursor.new_line(),
            '\r' => self.cursor.carriage_return(),
            '\t' => {
                let spaces = 4 - (self.cursor.column % 4);
                for _ in 0..spaces {
                    self.cursor.advance();
                }
            }
            '\u{8}' => {
                if self.cursor.backspace() {
                    let x = self.cursor.column * CELL_WIDTH;
                    let y = self.cursor.row * CELL_HEIGHT;
                    framebuffer.clear_cell(x, y);
                }
            }
            character => {
                if self.cursor.needs_scroll() {
                    framebuffer.scroll_up(CELL_HEIGHT);
                    self.cursor.after_scroll();
                }
                let x = self.cursor.column * CELL_WIDTH;
                let y = self.cursor.row * CELL_HEIGHT;
                framebuffer.draw_glyph(x, y, glyph(character), FOREGROUND, BACKGROUND);
                self.cursor.advance();
            }
        }

        if self.cursor.needs_scroll() {
            framebuffer.scroll_up(CELL_HEIGHT);
            self.cursor.after_scroll();
        }
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        for character in value.chars() {
            self.write_character(character);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Framebuffer {
    config: FramebufferConfig,
}

impl Framebuffer {
    fn validate(config: FramebufferConfig) -> Result<(), ConsoleError> {
        if config.width == 0 || config.height == 0 {
            return Err(ConsoleError::ZeroDimensions);
        }
        if config.stride < config.width {
            return Err(ConsoleError::InvalidStride);
        }
        if !(1..=4).contains(&config.bytes_per_pixel) {
            return Err(ConsoleError::InvalidPixelWidth);
        }
        let required = config
            .stride
            .checked_mul(config.height)
            .and_then(|pixels| pixels.checked_mul(config.bytes_per_pixel))
            .ok_or(ConsoleError::AddressOverflow)?;
        if config.byte_len < required {
            return Err(ConsoleError::BufferTooSmall);
        }
        config
            .address
            .checked_add(config.byte_len)
            .ok_or(ConsoleError::AddressOverflow)?;
        Ok(())
    }

    fn draw_glyph(
        &mut self,
        origin_x: usize,
        origin_y: usize,
        glyph: [u8; GLYPH_HEIGHT],
        foreground: RgbColor,
        background: RgbColor,
    ) {
        for (cell_y, row_bits) in glyph.into_iter().chain(core::iter::once(0)).enumerate() {
            for cell_x in 0..CELL_WIDTH {
                let foreground_pixel = cell_y < GLYPH_HEIGHT
                    && cell_x < GLYPH_WIDTH
                    && row_bits & (1 << (GLYPH_WIDTH - 1 - cell_x)) != 0;
                let color = if foreground_pixel {
                    foreground
                } else {
                    background
                };
                self.write_pixel(origin_x + cell_x, origin_y + cell_y, color);
            }
        }
    }

    fn clear_cell(&mut self, origin_x: usize, origin_y: usize) {
        for y in origin_y..origin_y.saturating_add(CELL_HEIGHT).min(self.config.height) {
            for x in origin_x..origin_x.saturating_add(CELL_WIDTH).min(self.config.width) {
                self.write_pixel(x, y, BACKGROUND);
            }
        }
    }

    fn fill(&mut self, color: RgbColor) {
        for y in 0..self.config.height {
            for x in 0..self.config.width {
                self.write_pixel(x, y, color);
            }
        }
    }

    fn scroll_up(&mut self, rows: usize) {
        let rows = rows.min(self.config.height);
        let row_bytes = self.config.stride * self.config.bytes_per_pixel;
        let source_offset = rows * row_bytes;
        let copy_bytes = (self.config.height - rows) * row_bytes;
        // SAFETY: Initialization validates the complete scanline span. `copy`
        // supports overlap and both byte ranges remain inside the framebuffer.
        unsafe {
            core::ptr::copy(
                (self.config.address + source_offset) as *const u8,
                self.config.address as *mut u8,
                copy_bytes,
            );
        }
        for y in self.config.height - rows..self.config.height {
            for x in 0..self.config.width {
                self.write_pixel(x, y, BACKGROUND);
            }
        }
    }

    fn write_pixel(&mut self, x: usize, y: usize, color: RgbColor) {
        if x >= self.config.width || y >= self.config.height {
            return;
        }
        let pixel_index = y * self.config.stride + x;
        let offset = pixel_index * self.config.bytes_per_pixel;
        let bytes = match self.config.pixel_format {
            PixelFormat::Rgb => [color.red, color.green, color.blue, 0],
            PixelFormat::Bgr => [color.blue, color.green, color.red, 0],
            PixelFormat::U8 | PixelFormat::Unknown => {
                let intensity = color.luminance();
                [intensity, intensity, intensity, 0]
            }
        };
        for (byte_offset, byte) in bytes
            .iter()
            .copied()
            .take(self.config.bytes_per_pixel)
            .enumerate()
        {
            // SAFETY: Initialization validates framebuffer size, and the bounds
            // checks above keep this volatile write within the mapped buffer.
            unsafe {
                ((self.config.address + offset + byte_offset) as *mut u8).write_volatile(byte);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct RgbColor {
    red: u8,
    green: u8,
    blue: u8,
}

impl RgbColor {
    const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    fn luminance(self) -> u8 {
        let weighted =
            u16::from(self.red) * 54 + u16::from(self.green) * 183 + u16::from(self.blue) * 19;
        (weighted / 256) as u8
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Cursor {
    column: usize,
    row: usize,
    columns: usize,
    rows: usize,
}

impl Cursor {
    const fn new(columns: usize, rows: usize) -> Self {
        Self {
            column: 0,
            row: 0,
            columns,
            rows,
        }
    }

    fn home(&mut self) {
        self.column = 0;
        self.row = 0;
    }

    fn advance(&mut self) {
        if self.columns == 0 {
            return;
        }
        self.column += 1;
        if self.column >= self.columns {
            self.new_line();
        }
    }

    fn new_line(&mut self) {
        self.column = 0;
        self.row = self.row.saturating_add(1);
    }

    fn carriage_return(&mut self) {
        self.column = 0;
    }

    fn backspace(&mut self) -> bool {
        if self.column == 0 {
            return false;
        }
        self.column -= 1;
        true
    }

    fn needs_scroll(self) -> bool {
        self.rows > 0 && self.row >= self.rows
    }

    fn after_scroll(&mut self) {
        self.row = self.rows.saturating_sub(1);
    }
}

fn glyph(character: char) -> [u8; GLYPH_HEIGHT] {
    let ascii = if character.is_ascii_lowercase() {
        character.to_ascii_uppercase()
    } else {
        character
    };
    match ascii {
        'A' => [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'B' => [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e],
        'C' => [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e],
        'D' => [0x1e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1e],
        'E' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f],
        'F' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10],
        'G' => [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0f],
        'H' => [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'I' => [0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0c],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f],
        'M' => [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'P' => [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10],
        'Q' => [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d],
        'R' => [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11],
        'S' => [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e],
        'T' => [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0a],
        'X' => [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0a, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f],
        '0' => [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
        '1' => [0x04, 0x0c, 0x14, 0x04, 0x04, 0x04, 0x1f],
        '2' => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
        '3' => [0x1e, 0x01, 0x01, 0x0e, 0x01, 0x01, 0x1e],
        '4' => [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
        '5' => [0x1f, 0x10, 0x10, 0x1e, 0x01, 0x01, 0x1e],
        '6' => [0x0e, 0x10, 0x10, 0x1e, 0x11, 0x11, 0x0e],
        '7' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
        '9' => [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x01, 0x0e],
        ' ' => [0; GLYPH_HEIGHT],
        '-' => [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x0c],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x0c, 0x04, 0x08],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '\\' => [0x10, 0x08, 0x08, 0x04, 0x02, 0x02, 0x01],
        '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        '<' => [0x01, 0x02, 0x04, 0x08, 0x04, 0x02, 0x01],
        '=' => [0x00, 0x00, 0x1f, 0x00, 0x1f, 0x00, 0x00],
        '[' => [0x0e, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0e],
        ']' => [0x0e, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0e],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '+' => [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00],
        '*' => [0x00, 0x15, 0x0e, 0x1f, 0x0e, 0x15, 0x00],
        '"' => [0x0a, 0x0a, 0x0a, 0x00, 0x00, 0x00, 0x00],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        _ => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
    }
}

#[cfg(test)]
mod tests {
    use super::{ConsoleError, Cursor, Framebuffer, FramebufferConfig, PixelFormat};

    #[test]
    fn cursor_wraps_and_scrolls_deterministically() {
        let mut cursor = Cursor::new(2, 2);
        cursor.advance();
        cursor.advance();
        assert_eq!((cursor.column, cursor.row), (0, 1));
        cursor.advance();
        cursor.advance();
        assert!(cursor.needs_scroll());
        cursor.after_scroll();
        assert_eq!((cursor.column, cursor.row), (0, 1));
    }

    #[test]
    fn framebuffer_validation_rejects_short_buffers() {
        let config = FramebufferConfig {
            address: 0x1000,
            byte_len: 10,
            width: 10,
            height: 10,
            stride: 10,
            bytes_per_pixel: 4,
            pixel_format: PixelFormat::Rgb,
        };
        assert_eq!(
            Framebuffer::validate(config),
            Err(ConsoleError::BufferTooSmall)
        );
    }
}
