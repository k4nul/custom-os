# Unsafe inventory

Unsafe Rust is allowed only for bootloader-provided memory/framebuffer contracts
and x86 hardware I/O. Each call site has an adjacent `SAFETY` comment; ordinary
state-machine and policy modules use `#![forbid(unsafe_code)]`.

This inventory covers framework-owned code only. Third-party source may be
untrusted before review, but selecting an external module admits unsandboxed
kernel code into the trusted computing base. External modules default to
`unsafe_allowed = false`, their crate root must then place
`#![forbid(unsafe_code)]` immediately after `#![no_std]`, and the OS policy
defaults to `allow_unsafe_code = false`. Enabling both declarations expands the
trusted unsafe boundary and requires a separate source inventory/review; it does
not make the code part of this table.

| Location | Purpose and invariant | Removal path |
| --- | --- | --- |
| `crates/kernel-core/src/lib.rs` (`initialize_framebuffer`) | Converts the bootloader's unique live framebuffer descriptor to the console API. BootInfo owns the static buffer and supplies validated dimensions/stride. | A safe owned framebuffer type from the bootloader/console boundary. |
| `crates/kernel-core/src/lib.rs` (`initialize_heap`) | Passes a unique firmware-reported usable mapped range to the allocator. The selected region is aligned, bounded, and not reused. | A safe physical-memory allocator that owns region capabilities. |
| `crates/kernel-core/src/lib.rs` (`qemu_exit`, `outl`) | Writes a value to QEMU's configured port `0xf4`; no memory is accessed. | An emulator abstraction or platform shutdown service. |
| `crates/kernel-core/src/lib.rs` (`fw_cfg_select`, `fw_cfg_read_byte`) | Reads QEMU's fw_cfg selector/data ports during boot to activate an explicit test-only smoke request; the fixed-size directory is bounded before scanning. | A platform fw_cfg abstraction with typed port ownership. |
| `crates/kernel-core/src/lib.rs` (`disable_interrupts`) | Executes `cli` before halting a fatal or completed kernel so no handler resumes partially terminated state. | A platform interrupt-control abstraction. |
| `modules/serial/src/lib.rs` | Programs and polls legacy COM1 ports and emits bytes only after initialization/ready checks. | A safe UART HAL with exclusive port ownership. |
| `modules/console/src/lib.rs` | Creates a writer over the unique framebuffer, scrolls with overlap-aware copy, and performs bounded volatile pixel writes. | A bootloader-owned safe framebuffer slice abstraction. |
| `modules/memory/src/lib.rs` (`init`) | Initializes the allocator over one unique, writable, static, aligned range supplied by kernel core. | An allocator constructor that consumes an owned memory-region token. |
| `modules/interrupts/src/lib.rs` | Loads IDT state, remaps/masks the 8259 PIC, reads keyboard port `0x60`, acknowledges owned IRQs, and uses the conventional delay port. Interrupts are disabled during mutation and PIC access is locked. | APIC/HAL abstractions with safe ownership tokens; port I/O itself remains architecture-specific. |
| `modules/timer/src/lib.rs` | Programs PIT channel 0 with a validated non-zero divisor through owned legacy ports. | A safe timer HAL; raw port I/O remains at its boundary. |
| `modules/keyboard/src/lib.rs` | Enables the PS/2 interface and polls controller status before command/data port access during bootstrap. | A safe PS/2 controller state machine/HAL. |

The `serial`, `console`, `memory`, `interrupts`, `timer`, and `keyboard` manifests
set `unsafe_allowed = true`; other module manifests set it to false. Host-side
filesystem/process code uses safe Rust. Review framework code with
`rg -n "unsafe|SAFETY" crates modules` and separately inspect every locked
external source whenever unsafe policy or code changes. A clean search is source
evidence only; compile tests and QEMU behavior remain required.
