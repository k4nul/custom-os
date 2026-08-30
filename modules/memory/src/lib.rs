#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use linked_list_allocator::LockedHeap;
use module_api::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase,
    ModuleError, ModuleErrorCode, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult,
    ShellCommand,
};

pub const DEFAULT_HEAP_BYTES: usize = 2 * 1024 * 1024;
pub const MINIMUM_HEAP_BYTES: usize = 64 * 1024;
const HEAP_ALIGNMENT: usize = 16;

#[cfg_attr(target_os = "none", global_allocator)]
static ALLOCATOR: LockedHeap = LockedHeap::empty();
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static HEAP_START: AtomicUsize = AtomicUsize::new(0);
static HEAP_CAPACITY: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoryRegion {
    pub start: u64,
    pub end: u64,
    pub usable: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeapPlan {
    pub physical_start: u64,
    pub virtual_start: usize,
    pub size: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoryStats {
    pub heap_start: usize,
    pub capacity: usize,
    pub used: usize,
    pub free: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemoryError {
    HeapTooSmall,
    AddressOverflow,
    AlreadyInitialized,
}

/// Selects the first usable physical region large enough for a bounded heap.
///
/// Keeping selection pure makes the bootloader-memory-map policy host-testable.
pub fn plan_heap(
    regions: impl IntoIterator<Item = MemoryRegion>,
    physical_memory_offset: u64,
    requested_bytes: usize,
) -> Option<HeapPlan> {
    if requested_bytes < MINIMUM_HEAP_BYTES {
        return None;
    }
    let requested = u64::try_from(requested_bytes).ok()?;
    for region in regions {
        if !region.usable || region.end <= region.start {
            continue;
        }
        let aligned_start = align_up_u64(region.start, HEAP_ALIGNMENT as u64)?;
        let physical_end = aligned_start.checked_add(requested)?;
        if physical_end > region.end {
            continue;
        }
        let virtual_start = aligned_start.checked_add(physical_memory_offset)?;
        let virtual_start = usize::try_from(virtual_start).ok()?;
        return Some(HeapPlan {
            physical_start: aligned_start,
            virtual_start,
            size: requested_bytes,
        });
    }
    None
}

/// Initializes the one global fixed-capacity heap.
///
/// # Safety
///
/// `heap_start..heap_start + heap_size` must be mapped writable, unused by any
/// other subsystem, and remain valid for the lifetime of the kernel.
///
/// # Errors
///
/// Returns an error for a heap below the minimum bound, address overflow, or a
/// second attempt to initialize the global allocator.
pub unsafe fn init(heap_start: usize, heap_size: usize) -> Result<(), MemoryError> {
    if heap_size < MINIMUM_HEAP_BYTES {
        return Err(MemoryError::HeapTooSmall);
    }
    heap_start
        .checked_add(heap_size)
        .ok_or(MemoryError::AddressOverflow)?;
    if INITIALIZED.swap(true, Ordering::AcqRel) {
        return Err(MemoryError::AlreadyInitialized);
    }

    // SAFETY: The caller guarantees a unique, writable, static memory range;
    // the checked addition above establishes that its end does not overflow.
    unsafe {
        ALLOCATOR.lock().init(heap_start as *mut u8, heap_size);
    }
    HEAP_START.store(heap_start, Ordering::Release);
    HEAP_CAPACITY.store(heap_size, Ordering::Release);
    Ok(())
}

#[must_use]
pub fn is_initialized() -> bool {
    INITIALIZED.load(Ordering::Acquire)
}

#[must_use]
pub fn stats() -> MemoryStats {
    if !is_initialized() {
        return MemoryStats {
            heap_start: 0,
            capacity: 0,
            used: 0,
            free: 0,
        };
    }
    let heap = ALLOCATOR.lock();
    MemoryStats {
        heap_start: HEAP_START.load(Ordering::Acquire),
        capacity: HEAP_CAPACITY.load(Ordering::Acquire),
        used: heap.used(),
        free: heap.free(),
    }
}

fn align_up_u64(value: u64, alignment: u64) -> Option<u64> {
    let mask = alignment - 1;
    value.checked_add(mask).map(|adjusted| adjusted & !mask)
}

fn module_init(_context: &module_api::InitializationContext) -> ModuleResult {
    if is_initialized() {
        Ok(())
    } else {
        Err(ModuleError::new(
            ModuleErrorCode::InitializationFailed,
            "kernel heap was not initialized during bootstrap",
        ))
    }
}

fn memory_command(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if !arguments.is_empty() {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: memory",
        ));
    }

    let memory = stats();
    output.write_line(&format!(
        "memory: heap_start=0x{:x} total={} used={} free={}",
        memory.heap_start, memory.capacity, memory.used, memory.free
    ));
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "memory",
    usage: "memory",
    description: "show kernel heap capacity and allocation statistics",
    handler: memory_command,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "memory",
        version: env!("CARGO_PKG_VERSION"),
        description: "fixed bounded kernel heap with allocation statistics",
        kind: ModuleKind::KernelService,
        dependencies: &[],
        optional_dependencies: &["logger"],
        provides: &[
            Capability::MemoryAllocate,
            Capability::Custom("memory.stats"),
        ],
        requires: &[],
        phase: InitPhase::MemoryReady,
        configuration_schema: "heap_bytes: integer >= 65536",
    },
    init: module_init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::{DEFAULT_HEAP_BYTES, MemoryRegion, REGISTRATION, plan_heap};
    use alloc::string::String;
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
    fn chooses_first_sufficient_usable_region_and_applies_mapping_offset() {
        let regions = [
            MemoryRegion {
                start: 0x1003,
                end: 0x2000,
                usable: true,
            },
            MemoryRegion {
                start: 0x20_0003,
                end: 0x60_1000,
                usable: true,
            },
        ];
        let plan = plan_heap(regions, 0x1_0000_0000, DEFAULT_HEAP_BYTES).unwrap();
        assert_eq!(plan.physical_start, 0x20_0010);
        assert_eq!(plan.virtual_start, 0x1_0020_0010);
        assert_eq!(plan.size, DEFAULT_HEAP_BYTES);
    }

    #[test]
    fn ignores_reserved_regions() {
        let regions = [MemoryRegion {
            start: 0x10_0000,
            end: 0x80_0000,
            usable: false,
        }];
        assert!(plan_heap(regions, 0, DEFAULT_HEAP_BYTES).is_none());
    }

    #[test]
    fn memory_command_reports_heap_statistics() {
        let commands = (REGISTRATION.commands)();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "memory");

        let mut output = Buffer::default();
        (commands[0].handler)(&[], &mut output).unwrap();
        assert_eq!(output.0, "memory: heap_start=0x0 total=0 used=0 free=0\n");
    }

    #[test]
    fn memory_command_rejects_arguments() {
        let command = &(REGISTRATION.commands)()[0];
        let error = (command.handler)(&["extra"], &mut Buffer::default()).unwrap_err();
        assert_eq!(error.code, CommandErrorCode::InvalidArguments);
        assert_eq!(error.message, "usage: memory");
    }
}
