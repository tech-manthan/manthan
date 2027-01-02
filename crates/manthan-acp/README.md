# manthan-acp

The agent for editors that speak the Agent Client Protocol (Zed, JetBrains IDEs, Neovim and
Emacs plugins): JSON-RPC 2.0, one message per line, on stdio. `manthan acp` starts it.

It is a second front end on the same engine as `manthan-app-server`: requests become
`manthan-agent-core` calls and `Op`s, thread events become `session/update` notifications, and
approvals become `session/request_permission` requests to the editor.

Contract: `docs/specs/acp.md` (the ACP version, every mapping, what is not supported and why).

## Parts

- `wire`: the ACP messages, written from the `agent-client-protocol-schema` release named in
  `SCHEMA_VERSION` (the official crates are not used; the spec says why).
- `translate`: prompt content to user input, tool calls to ACP tool calls with diffs and
  locations, modes and models to config options, stored history to replayed updates.
- `server`: `AcpServer::serve` over any `manthan_app_server::transport::Connection`; a worker
  runs requests in arrival order, a forwarder per session streams its events.
- `engine`: the `Engines` trait, where the caller builds an agent per session. The CLI builds
  one the way `manthan` does for that folder; the tests build one over fakes.

## Tests

`cargo test -p manthan-acp` drives the adapter through an in-process pipe with the real agent
core, a scripted model and in-memory stores. `cargo test -p manthan-cli --test acp` runs the
real `manthan acp` binary against a local mock model.
