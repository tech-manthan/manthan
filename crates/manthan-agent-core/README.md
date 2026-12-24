# manthan-agent-core

The headless agent engine: the loop of ARCHITECTURE-PLAN §2.2 (assemble context, stream, check
permissions, run tools with reads in parallel, append, repeat), context assembly with a stable
prefix, the token meter, basic compaction, interrupt and steering, and session state. Clients
see only `Agent` and `ThreadHandle`: they submit `Op`s and read `EventEnvelope`s.

Owner: workstream 2.E. Contract: `docs/specs/agent-interfaces.md` § Agent core.

- **Entry point**: `CoreAgent::new(AgentDeps)` implements `Agent` (start, resume, fork).
  `builtin_tools(&config)` gives the built-in tools plus the `bash` shells to close per thread
  (`CoreAgent::with_thread_resources`); `open_stores(&home, &config)` opens the session index,
  transcripts and memory loader with `[store]` and `[context]` applied.
- **Loop** (`turn.rs`): every streamed item is recorded (event, transcript) as it completes;
  read-only calls of one response run in parallel, the others in order; each batch's
  permission targets are computed right before it runs; `Ask` goes to `ApprovalUi` or
  `Op::Approve`, whichever answers first. Interrupts cancel the stream and the tools and leave
  a consistent transcript (partial text kept, every call answered). Messages sent mid-turn are
  queued for the next model call. Transient model errors are retried (`[agent]`) with a
  warning event, only when nothing of the response was shown yet.
- **Context** (`context.rs`): system prompt, memory files, tool specs, the latest summary,
  then the items; a pure function of the items, so each request extends the previous one.
  Cache points after tools, system, the summary and the last message. `ToolChoice::Auto`
  always.
- **Token meter and compaction** (`compact.rs`): `count_tokens` before each call (an estimate
  if it fails) against the context window minus `reserve_output_tokens`; above
  `micro_compact_percent` old tool outputs become stubs, above `compact_percent` older turns
  are summarised (goal, decisions, files changed, state, next steps, pinned todos). `/compact`
  and `/clear` run as their own turns. The transcript keeps everything.
- **Prompts**: `prompts/v1/` (system prompt, compaction prompt, tool descriptions); a new
  version goes in a new directory (`prompts::VERSION`). No model names, nothing volatile.
- **Resume and fork** (`history.rs`): rebuilt from the transcript; a turn without
  `turn_completed` (crash, fork cut mid-turn) is closed as interrupted with a result for every
  unanswered call.

Fakes (`ScriptedAgent`, `ScriptedThread`) are in `testing`, behind `test-util`. Tests:
`tests/agent_loop.rs` (deterministic loop tests over every crate's fakes) and
`tests/end_to_end.rs` (real tools and stores in a temporary home and sample repository).
