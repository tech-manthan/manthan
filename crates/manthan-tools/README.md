# manthan-tools

The `Tool` trait and the built-in tools: `read`, `write`, `edit`, `glob`, `grep`, `bash`
(persistent PTY), `web_fetch` (HTML to markdown), `todo`. Each tool declares its kind
(read-only tools run in parallel) and computes the permission target of a call from its input.
Large outputs are spilled to a file; the model gets head + tail + a handle.

Fakes (`FakeTool`, `testing::context`) are in `testing`, behind the `test-util` feature.

Owner: workstream 2.B. Contract: `docs/specs/agent-interfaces.md` § Tools.
