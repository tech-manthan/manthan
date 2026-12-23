# manthan-agent-core

The headless agent engine: the loop of ARCHITECTURE-PLAN §2.2 (assemble context, stream, check
permissions, run tools with reads in parallel, append, repeat), context assembly with a stable
prefix, the token meter, basic compaction, interrupt and steering, and session state. Clients
see only `Agent` and `ThreadHandle`: they submit `Op`s and read `EventEnvelope`s.

Also defines `AgentConfig`, the shape of `~/.manthan/config.toml`. Fakes (`ScriptedAgent`,
`ScriptedThread`) are in `testing`, behind `test-util`; `tests/fakes.rs` wires every crate's
fakes into `AgentDeps`.

Owner: workstream 2.E. Contract: `docs/specs/agent-interfaces.md` § Agent core.
