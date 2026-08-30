# Configuration reference

`custom-os.toml` is strict TOML: unknown fields are errors. Schema `1` supports
the sections below. Defaults exist for many fields, but generated projects write
them explicitly so review shows the complete intent.

## Top-level sections

| Section | Fields and constraints |
| --- | --- |
| root | `schema = 1` only. |
| `[os]` | `name`, SemVer `version`, non-empty `vendor`, optional `description`. |
| `[target]` | `architecture = "x86_64"`, `boot = "uefi"`; no other target is accepted. |
| `[profile]` | `name`; must resolve from framework or project `profiles/`. |
| `[modules]` | Unique `enabled` module names and `[modules.config.<name>]` tables. |
| `[kernel]` | Unique `features`: `interrupts`, `keyboard`, `shell`, or `timer`. |
| `[shell]` | `banner`, non-empty bounded `prompt`, and single-token `default_command`. |
| `[logging]` | `level` (`trace`, `debug`, `info`, `warn`, `error`, `off`), `serial`, `console`. |
| `[memory]` | `heap_initial_kib`, `heap_max_kib`, `stack_kib`, optional `physical_memory_limit_mib`. |
| `[tests]` | `run_boot`, timeout, serial markers, shell requirement, smoke commands, exit behavior. |
| `[qemu]` | command name, `q35`/`pc`, `auto`/`tcg`/`kvm`, memory, CPUs, headless, firmware, extra args. |

The 0.1 allocator maps `heap_initial_kib` once during boot and does not grow at
runtime. `heap_max_kib` is therefore a validated forward-compatible ceiling,
not additional memory that the allocator can currently claim.

The mandatory bootstrap modules are `serial`, `logger`, `memory`, and
`console`. A profile may add modules, kernel features, and module configuration;
explicit project values are retained by the merge. Run `custom-os graph` to see
the resolved result, not merely the literal `enabled` array.

Generated Cargo features and the `KERNEL FEATURES` boot marker contain the
supported features requested by configuration plus those implied by active
platform modules and feature dependencies.

## Framework selection

For a generated project, `framework.toml` records a path to a framework
checkout plus its Git `HEAD`. The CLI verifies that 40-character revision
before loading profiles or modules. `version` and `git` are distribution
metadata; they do not download or select a checkout. The reserved revisions
`workspace` and `unpublished` skip the Git check and are intended for in-tree
examples or unpublished development.

`CUSTOM_OS_FRAMEWORK_ROOT` explicitly selects another checkout and bypasses the
`framework.toml` path/revision check. Before compiling scaffolded modules, the
CLI points the ignored `.custom-os/framework` link at that selected checkout;
tracked module manifests therefore remain portable and unchanged.

## Module configuration

Configuration is a TOML table keyed by module name:

```toml
[modules.config.logger]
level = "debug"

[modules.config.timer]
frequency_hz = 100
```

Each key is checked against the module manifest's `config_schema`. Current
manifest options are logger `level`, memory `heap_bytes`, keyboard
`queue_capacity`, shell `prompt`, and timer `frequency_hz`. Values outside a
declared type, enum, or numeric bound fail before compilation. Omitted declared
defaults are included in the generated runtime `ModuleConfiguration`. An
explicit module shell prompt overrides `[shell].prompt`; otherwise the global
prompt remains the kernel-facing fallback.

## Test and QEMU boundaries

`expected_serial` contains literal substrings that must all appear. A timeout
must be 1–600 seconds and starts after image construction, when QEMU is
launched. Smoke commands are executed through the same modular command registry
as interactive input. `custom-os test` embeds those commands and forces a
successful guest exit; `exit_after_smoke = true` opts ordinary builds/runs into
the same behavior. `qemu.binary` is a command name, not an arbitrary path; a
firmware override is project-relative and may not escape the project.
`extra_args` are passed as separate arguments without a shell.

Use `custom-os docs` to render the active profile, initialization order,
commands, capabilities, memory values, and kernel features after resolution.
