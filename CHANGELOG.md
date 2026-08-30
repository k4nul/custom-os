# Changelog

All notable release changes are recorded here. The project follows semantic
versioning for the host CLI and module manifest schema; the kernel/module API is
experimental until explicitly stabilized.

## [0.1.0] - 2026-08-30

- Add a typed host CLI for project generation, profiles, module graphs, builds,
  QEMU runs, smoke tests, diagnostics, and configuration documentation.
- Add a statically composed `no_std` x86_64 UEFI kernel with serial/framebuffer
  output, memory, interrupts, timer, keyboard, RAMFS, shell, and diagnostics.
- Add deterministic consent-bound RAMFS agent execution with fail-closed audit
  recording.
- Add minimal, developer, and agentic examples plus generated-project,
  host/kernel, artifact-integrity, and QEMU boot coverage.

[0.1.0]: https://github.com/k4nul/custom-os/releases/tag/v0.1.0
