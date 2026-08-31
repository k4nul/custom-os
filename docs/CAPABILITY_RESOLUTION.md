# Capability resolution

A capability names a service contract without forcing a consumer to select a
specific module. Schema-2 names use lowercase dotted segments such as
`shell.commands`, `audit.append`, or `example.metrics`.

```toml
[module]
provides = ["example.metrics"]
exclusive_provides = []
requires = ["shell.commands"]
```

The public SDK provides typed variants for common framework capabilities and
`Capability::Custom` for other validated dotted names. Capability presence is a
composition check, not authorization or sandboxing.

## Provider selection

When resolving a required capability, custom-os prefers a compatible provider
already active in the graph; otherwise it selects the first compatible catalog
provider in deterministic lexical order. The provider's required-dependency
closure must not conflict with the active closure. The provider is added to the
graph and initialized before its consumer.

Multiple providers are allowed for a non-exclusive capability. The
deterministic selected provider supplies the consumer edge; other explicitly
active providers remain active. If any active provider marks the capability in
`exclusive_provides`, more than one active provider is an error. An exclusive
capability must also appear in that module's `provides` list.

Resolution fails for:

- no catalog provider;
- providers whose dependency closures conflict with the active graph;
- more than one active provider of an exclusive capability;
- a provider phase later than the consumer;
- a dependency/capability cycle; or
- manifest/runtime registration disagreement.

## Current framework capabilities

| Capability | Built-in provider |
| --- | --- |
| `serial.output` | `serial` |
| `console.output` | `console` |
| `log.write` | `logger` |
| `memory.allocate`, `memory.stats` | `memory` |
| `interrupts.dispatch` | `interrupts` |
| `timer.ticks`, `timer.uptime` | `timer` |
| `input.keyboard` | `keyboard` |
| `filesystem.read`, `filesystem.write` | `ramfs` |
| `shell.commands` | `shell` |
| `diagnostics.report` | `diagnostics` |
| `audit.append` | `audit` |
| `agent.consent` | `consent` |
| `agent.intent` | `agent-runtime` |

The agent runtime still performs its explicit plan-bound consent checks; the
presence of `agent.consent` alone grants nothing. Inspect selected providers and
edges with `custom-os module graph`, and see
[Dependency resolution](DEPENDENCY_RESOLUTION.md).
