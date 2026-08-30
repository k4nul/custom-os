# Shell

The developer and agentic profiles install a bounded line editor and one
registry assembled from active modules. Commands are sorted/validated during
installation; duplicate names fail instead of being resolved by load order.
Quoted arguments and newline-delimited smoke scripts use the same parser as
interactive input.

| Module | Commands |
| --- | --- |
| shell | `help [command]`, `clear`, `echo [text...]`, `version`, `modules`, `shutdown` |
| memory | `memory` |
| timer | `uptime` |
| ramfs | `ls [path]`, `cat <path>`, `write <path> <text...>` |
| diagnostics | `diagnostics` (build, init, memory, timer, and module report) |
| audit | `audit` |
| agent-runtime | `intent create <action>`, `intent list`, `plan show <id>`, `execute <id>` |
| consent | `consent approve <id>`, `consent deny <id>` |

RAMFS paths are normalized and bounded; they cannot escape to host files or a
disk. `shutdown` uses the QEMU debug-exit device configured by the host runner.
It is an emulator integration mechanism, not ACPI power management for real
hardware.

The minimal profile does not install a shell. The prompt and banner come from
`custom-os.toml`. Serial remains the authoritative smoke-test channel even when
a framebuffer exists.
