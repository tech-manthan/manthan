# manthan-mcp

MCP for the agent (ARCHITECTURE-PLAN §7.1, §7.3):

- **Config** (`config`): `.manthan/mcp.json` (project, committed), `~/.manthan/mcp.json`
  (user), the managed `managed-mcp.json` beside the managed settings file, and plugin-bundled
  servers. Same shape as other agents' `mcpServers` files, so existing ones can be copied.
- **Client** ([`McpConnector`], [`McpClient`]): stdio, streamable HTTP and legacy SSE; OAuth 2.1
  with dynamic client registration; tools, resources, prompts, elicitation, sampling, roots,
  progress, cancellation, list-changed. Built on the official Rust SDK, `rmcp` (ADR-0023).
- **Tools**: each MCP tool becomes an agent tool named `mcp__<server>__<tool>`, so permission
  rules and hooks match it like any other; with many tools only names go in the prompt and a
  tool-search tool loads schemas on demand.
- **Server mode**: `manthan mcp serve` exposes the agent itself over stdio.

Contract: `docs/specs/agent-extensions.md` § MCP. Fakes: `testing::FakeMcpClient`,
`testing::FakeConnector` (feature `test-util`).
