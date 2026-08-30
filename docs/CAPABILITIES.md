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

Capabilities are defined as a closed enum in the initial module API. Adding one
is a framework API change: update the enum/string mapping, manifests, provider
and consumer tests, graph tests, and this table together.
