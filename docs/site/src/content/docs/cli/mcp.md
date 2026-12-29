---
title: MCP servers
description: Connect the manthan agent to Model Context Protocol servers over stdio, streamable HTTP or legacy SSE, with OAuth sign-in, resources, prompts and approvals.
sidebar:
  order: 6.7
---

:::note[Early release]
MCP support is off by default. Switch it on with `[mcp] enabled = true` in `config.toml`.
:::

The agent can use the tools, resources and prompts of [Model Context
Protocol](https://modelcontextprotocol.io) servers. A server's tools show up to the model as
`mcp__<server>__<tool>` and go through the same [permission rules](../permissions/) as the
built-in tools, so `"allow": ["mcp__github__get_me"]` or `"deny": ["mcp__github"]` work.

## Adding a server

```sh
# a program the agent starts (stdio)
manthan mcp add files -- my-fs-server --root .
# with environment; ${VAR} and ${VAR:-default} are expanded when the server starts
manthan mcp add github -e 'GITHUB_TOKEN=${GITHUB_TOKEN}' -- github-mcp-server stdio
# a server on the network (streamable HTTP), with a header
manthan mcp add docs --url https://mcp.example.org/mcp -H 'X-Team: core'
# an older server that only speaks SSE
manthan mcp add legacy --url https://mcp.example.org/sse --sse
```

`--scope` (`-s`) says which file gets it:

| Scope | File | Who sees it |
|---|---|---|
| `local` (default) | `.manthan/mcp.local.json` in the project | you, in this project |
| `project` | `.manthan/mcp.json` in the project | everyone who clones it, after approval |
| `user` | `mcp.json` in the manthan home | you, in every project |

Two more scopes are read but not written by `manthan mcp add`: `managed-mcp.json` next to the
managed settings file (an administrator's servers, which always win) and servers that enabled
[plugins](../plugins/) bring (scope `plugin`). When two scopes name the same server, the first
of managed, local, project, user, plugin wins.

`manthan mcp list` shows the servers a session would start and the ones it skips, with the
reason; `manthan mcp get <name>` shows one (environment values and headers are not printed);
`manthan mcp remove <name> -s <scope>` removes one.

## Project servers need approval

Servers in a project's `.manthan/mcp.json` only start in a [trusted](../permissions/) project and
after you approve them, by name, in `settings.json`:

```json
{
  "enabledMcpjsonServers": ["github"],
  "disabledMcpjsonServers": ["experimental"],
  "enableAllProjectMcpServers": false
}
```

`allowedMcpServers` (a list: only these may start) and `deniedMcpServers` (never these) apply to
every scope but managed; an organization can set both through its policy.

## Sign-in (OAuth)

An HTTP server that answers `401` with an OAuth challenge shows as **needs sign-in**. Run

```sh
manthan mcp login <name>
```

It finds the server's authorization server, registers a client when the server allows dynamic
registration (or uses `"oauth": {"clientId": "…", "scopes": […]}` from the server's entry),
prints the address to open, and waits for the browser on a loopback port with PKCE. Tokens are
kept in `mcp-credentials.json` in the manthan home, readable only by you, and refreshed when they
expire. A server that refuses the refresh token needs sign-in again. The next turn of a running
session connects with the new token.

## What servers can do

- **Tools**, with progress and cancellation (Esc stops the call and tells the server). Results
  over `max_output_bytes` are cut and the rest saved to a file the model can read. Pictures in a
  result are passed to the model (or described, for a model without vision) and saved next to
  the session.
- **Many tools**: with more than `deferred_tools_threshold` MCP tools, the model gets their names
  and a `tool_search` tool that loads the ones it needs.
- **Resources**: mention one as `@<server>:<uri>` to attach it to your message, and the model can
  list and read them with the `mcp_resource` tool.
- **Prompts** become slash commands: `/mcp__<server>__<prompt> arg1 arg2`.
- **Questions** (elicitation): a server may ask you something during a call; the question shows
  in the interface and your answer, or a decline, goes back. `elicitation = false` declines all.
- **Sampling**: with `sampling = true` a server may ask the session's model for a completion;
  each request asks for your approval first. Off by default.
- **Roots**: servers that ask get the project folder.
- A server that changes its tool list is read again before the next model call.

## The sandbox

With the [OS sandbox](../sandbox/) on, stdio servers start inside it with the same file and
network rules as `bash`, and so do hook commands and the media programs (ffmpeg, whisper-cli).
Each server runs in its own process group and is stopped, with its children, when the session
ends.

## Settings

The `[mcp]` keys are listed on [Settings](../settings/).
