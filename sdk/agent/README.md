# Agent SDKs

Libraries for driving the Manthan agent from other programs through `manthan app-server`
(JSON-RPC 2.0; contract `docs/specs/app-server.md`, decision ADR-0022). None is published.

| Folder | What | Tests |
| --- | --- | --- |
| `schema/` | `app-server.v1.json`: JSON Schema (draft 2020-12) of every payload, with the method table (`x-manthan-methods`) and error codes (`x-manthan-error-codes`); `released/` keeps each released version, and the current schema must stay compatible with all of them | `cargo test -p manthan-app-server --test schema` |
| `typescript/` | client (`AgentClient`) + generated types, no dependencies | `npm run ci` |
| `python/` | asyncio client + generated TypedDicts, standard library only | `python3 -m unittest discover -s tests` |
| `kotlin/` | generated `kotlinx.serialization` types | none yet (no Kotlin toolchain in CI) |

`just app-server-schema` rewrites the schema and all generated files from the Rust types in
`manthan-agent-protocol` and `manthan-app-server`; `just app-server-schema-check` (part of
`just check`) fails while they are stale. When a minor version is released, copy the schema to
`released/app-server.v<MAJOR>.<MINOR>.json`.

## From Rust

Rust programs do not need the JSON-RPC layer: depend on `manthan-agent-core` and drive the
`Agent` trait directly (the CLI does this). Build `AgentDeps` (providers, tools, permission
engine, approval UI, stores, memory loader, clock, home, config), then:

```rust
use futures::StreamExt as _;
use manthan_agent_core::{Agent as _, CoreAgent, ThreadOptions};
use manthan_agent_protocol::{Event, ItemDelta, Op, PermissionMode, UserContent, UserInput};

let agent = CoreAgent::new(deps);
let thread = agent
    .start_thread(ThreadOptions { cwd, project_root, model, mode: PermissionMode::Default })
    .await?;
let mut events = thread.subscribe();
thread
    .submit(Op::StartTurn {
        input: UserInput { content: vec![UserContent::Text { text: "Run the tests.".into() }] },
    })
    .await?;
while let Some(envelope) = events.next().await {
    match envelope.event {
        Event::ItemDelta { delta: ItemDelta::Text { text }, .. } => print!("{text}"),
        Event::TurnCompleted { .. } => break,
        _ => {}
    }
}
thread.shutdown().await?;
```

Approvals reach the `ApprovalUi` in `AgentDeps`, or answer `approval_requested` events with
`Op::Approve`. To offer the agent to other processes from Rust, build a
`manthan_app_server::AppServer` and call `serve_connection` with any `Connection`
(`LineConnection` over a stream pair, or `manthan_app_server::listen::serve`). Both uses are
exercised in `crates/manthan-app-server/tests/rust_use.rs`.
