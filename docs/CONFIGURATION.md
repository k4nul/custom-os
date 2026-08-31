# Configuration reference

`custom-os.toml` is strict TOML: unknown fields are errors. Normal v0.2 project
loading accepts `schema = 2`; schema 1 is accepted only through the explicit
`custom-os migrate` path.

## Top-level sections

| Section | Fields and constraints |
| --- | --- |
| root | `schema = 2` only. |
| `[os]` | `name`, SemVer `version`, nonempty `vendor`, optional `description`. The OS version is independent of the framework version. |
| `[target]` | `architecture = "x86_64"`, `boot = "uefi"`. |
| `[profile]` | `name`, resolved from framework or project `profiles/`. |
| `[modules]` | Unique `enabled` module names. |
| `[modules.sources]` | External module name to portable path or `git+https://` specification. |
| `[modules.features]` | Module name to unique feature names that activate declared optional dependencies. |
| `[modules.policy]` | External-source trust and resource limits. |
| `[modules.config.<name>]` | Values validated against the active module's manifest schema. |
| `[kernel]` | Unique supported features: `interrupts`, `keyboard`, `shell`, `timer`. |
| `[shell]` | Banner, bounded prompt, and single-token default command. |
| `[logging]` | Level plus serial/console switches. |
| `[memory]` | Initial/maximum heap, stack, optional physical-memory limit. |
| `[tests]` | Boot toggle/timeout, literal serial markers, shell requirement, smoke commands, exit behavior. |
| `[qemu]` | Command name, `q35`/`pc`, `auto`/`tcg`/`kvm`, memory, CPUs, headless, project-relative firmware, separate extra arguments. |

The allocator maps `heap_initial_kib` during boot and does not currently grow to
`heap_max_kib`; the latter is a validated ceiling. Bootstrap modules are
`serial`, `logger`, `memory`, and `console`. Profile values and explicit module
selections are merged; use `module graph` to see the result.

## Module sources and features

```toml
[modules]
enabled = ["serial", "logger", "memory", "console", "greeting"]

[modules.sources]
greeting = "../custom-os-module-greeting"

[modules.features]
example-provider = ["reports"]

[modules.config.greeting]
salutation = "hello from configuration"
```

A source-map key must match its manifest module name. Path strings are stored as
relative portable identities. Git strings use one `tag`, `branch`, or full
40-character `rev` selector and optional `subdir`; the lock stores the resolved
commit. See [Module sources](MODULE_SOURCES.md).

Feature names must exist in the manifest. Each feature activates only declared
optional module dependencies; features are also forwarded to the generated
Cargo dependency along with the manifest's required build features.

## Source policy

Defaults allow normalized HTTPS module fetches but deny high-risk build inputs:

```toml
[modules.policy]
allow_network = true
allow_local_git = false
allow_dirty_paths = false
allow_unlocked_builds = false
allow_build_scripts = false
allow_proc_macros = false
allow_native_dependencies = false
allow_generated_code = false
allow_unsafe_code = false
allowed_licenses = []
denied_licenses = []
max_source_bytes = 16777216
max_source_files = 4096
```

An empty allow-list accepts any valid declared license not denied; it is not a
legal review. Byte limits may be 1 byte–1 GiB and file limits 1–100,000. The
defaults are 16 MiB and 4,096 files. See
[External-module security](EXTERNAL_MODULE_SECURITY.md) before relaxing policy.

## Framework selection and lock

Generated `framework.toml` records a path checkout and expected Git `HEAD`.
`CUSTOM_OS_FRAMEWORK_ROOT` explicitly selects another checkout. `version` and
`git` fields describe distribution identity; they do not download a framework.
`workspace`/`unpublished` revisions exist only for in-tree/unpublished
development and do not provide release provenance.

`custom-os.lock` independently records the exact framework commit, source and
graph identities, SDK/manifest/toolchain/target compatibility, and every module.
External modules require it by default. See [Lock file](LOCKFILE.md).

## Module configuration

Each field is checked for declared type (`boolean`, `integer`, `string`, or
`string-list`), required/default relationship, enum, and numeric bounds. Unknown
fields and configuration for inactive modules fail. Defaults are materialized
into the generated read-only module configuration.

## Test and QEMU boundaries

`expected_serial` entries are literal required substrings. The 1–600 second
timeout starts when QEMU launches. Smoke commands run through the same static
command registry as interactive input. Test mode forces the guest success exit;
`exit_after_smoke = true` opts ordinary builds/runs into it and must not leak into
normal release images. The successful host status is `33` and is accepted only
with every marker.

`qemu.binary` is a command name, firmware overrides may not escape the project,
and `extra_args` are passed directly without a shell. Treat extra arguments as a
reviewed exposure boundary.

Use `custom-os docs` to render the effective profile, order, commands,
capabilities, memory values, and kernel features after resolution. Use
`module graph` for source/version details.
