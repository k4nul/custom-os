# Capabilities

Capabilities decouple a requirement from a concrete module name. A manifest can
still declare a direct dependency when it imports that crate, while `requires`
states the service contract that must be present in the resolved graph.

Current capabilities include:

| Capability | Provider |
| --- | --- |
| `serial.output` | serial |
| `console.output` | console |
| `log.write` | logger |
| `memory.allocate`, `memory.stats` | memory |
| `interrupts.dispatch` | interrupts |
| `timer.ticks`, `timer.uptime` | timer |
| `input.keyboard` | keyboard |
| `filesystem.read`, `filesystem.write` | ramfs |
| `shell.commands` | shell |
| `diagnostics.report` | diagnostics |
| `audit.append` | audit |
| `agent.consent` | consent |
| `agent.intent` | agent-runtime |

Resolution fails before compilation if no active provider exists. Capability
checks are necessary composition checks, not security authorization by
themselves. The agent runtime additionally calls the consent service and will
not execute a plan whose immutable decision is absent, denied, or bound to a
different plan identity.

The public SDK has typed variants for common framework capabilities and
`Capability::Custom` for another validated dotted name. Multiple non-exclusive
providers may be active; deterministic resolution selects the consumer edge.
If a manifest lists a provided capability in `exclusive_provides`, a second
active provider is an error. See [Capability resolution](CAPABILITY_RESOLUTION.md)
for selection, conflicts, ordering, and external-module behavior.
