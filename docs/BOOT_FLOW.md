# Boot flow

```text
UEFI firmware (OVMF)
  -> bootloader 0.11.17 UEFI executable
  -> x86_64-unknown-none kernel entry
  -> COM1 serial + framebuffer descriptor
  -> physical-memory mapping + bounded heap
  -> exception IDT + remapped 8259 PIC
  -> generated module registry validation
  -> ordered module initialization
  -> shell/event loop or minimal halt loop
```

The bootloader passes `BootInfo` to the generated entry. Kernel core disables
interrupts, initializes serial first so failures are observable, maps the
framebuffer when present, initializes logging and a heap from firmware-reported
usable memory, and validates the generated registry before calling module
initializers.

Successful bootstrap prints `CUSTOM-OS BOOT OK`, `PROFILE: <name>`, and a
`MODULES:` list. An active shell additionally prints `CUSTOM-OS SHELL READY`;
the agent profile prints `AGENTIC RUNTIME READY`. External fixtures also require
the `module test` convention `EXTERNAL MODULE READY: <module.name>` and, when
commands are declared, successful execution of the first command invoked
without arguments. These are harness conventions, not manifest fields. Panic and fatal
initialization paths report to serial. Smoke mode exits QEMU through the
configured `isa-debug-exit` port; the expected host status is `33` and is
successful only after every serial marker. Interactive mode waits for keyboard
events and supports the `shutdown` command.

The initial platform is intentionally legacy-QEMU-focused: COM1, framebuffer,
8259 PIC, PIT, and PS/2 keyboard. This is not a statement of general PC hardware
support.
