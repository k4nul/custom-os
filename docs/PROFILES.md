# Profiles

Profiles are validated TOML manifests in `profiles/`. They provide purpose-based
module and kernel-feature defaults and may extend one parent. Inheritance cycles,
missing parents, duplicate entries, and invalid module configuration are errors.

| Profile | Inherits | Adds |
| --- | --- | --- |
| `minimal` | none | serial, logger, memory, console |
| `developer` | minimal | interrupts, timer, keyboard, ramfs, shell, diagnostics |
| `agentic` | developer | agent-runtime, consent, audit |

Select a profile with `custom-os profile use <name>`. The command updates the
typed configuration; it does not erase explicit module selections. Inspect the
result with `custom-os graph` and `custom-os module list`.

Projects may add a `profiles/` directory for their own manifests. Names share
one catalog with framework profiles, so a project cannot silently shadow an
existing name. Prefer extending a framework profile and listing only additions.

`minimal` proves only bootstrap output, not interactivity. `developer` is the
shell/RAMFS development baseline. `agentic` is a deterministic consent-state
experiment and does not turn the kernel into an AI client.

External-module integration fixtures extend these baselines without defining
new reusable profiles:

- `examples/developer-external-greeting` attaches the standalone `greeting`
  path package and requires its readiness/configured command output.
- `examples/agentic-external-audit` attaches the standalone read-only
  `audit-stats` package and requires its readiness/statistics output.

Because path sources are mutable and layout-dependent, these are repository test
fixtures. Git and offline-cache tests must separately prove portable locked
source behavior.
