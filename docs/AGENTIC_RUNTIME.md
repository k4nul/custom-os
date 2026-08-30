# Agentic runtime

The optional agentic profile demonstrates a deterministic state machine, not an
LLM, autonomous system controller, or external-agent SDK:

```text
Intent -> Task -> Plan -> Bound Consent -> Audit Reservation
       -> RAMFS Execution -> Audit Finalization
```

`intent create` accepts only a bounded `write <ramfs-path> [text...]` action.
It creates one intent, task, plan, and expected RAMFS effect with checked IDs
and fixed collection limits. The plan requires `filesystem.write`, and every
plan requires a terminal consent decision.

The runtime registers an opaque identity for each concrete plan before the
operator can decide it. Decisions for missing plans are rejected, and a stale
binding cannot authorize a replacement plan with the same numeric ID.
Execution consults that exact binding. Missing approval returns
`ConsentRequired`; denial is terminal; approval allows one RAMFS write; repeated
execution is rejected. Consent decisions are immutable and audited before they
are stored.

The audit log is a fixed-capacity append-only in-memory log. Execution reserves
an event before entering the executing state or touching RAMFS, then finalizes
that same event with the effect result. If capacity or sequencing is exhausted,
execution fails without a file write or an executed-state transition. Audit
records are not evicted to make room.

Example interactive sequence:

```text
intent create write /hello.txt hello
plan show 1
execute 1                 # rejected: consent is required
consent approve 1
execute 1                 # writes only /hello.txt in RAMFS
cat /hello.txt
audit
```

The kernel uses no network, persistent disk, API key, credential, or external
AI API. RAMFS and audit data disappear on reboot. This design demonstrates
control flow and consent enforcement; it is not process isolation or a
production authorization service. See [Security model](SECURITY_MODEL.md).
