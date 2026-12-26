---
title: MCP connectors
description: Step by step, connect the web chat to remote MCP servers, store their tokens safely, choose who may use them, and know what is confirmed and recorded.
sidebar:
  order: 33
---

A connector is a remote [MCP](https://modelcontextprotocol.io) server whose tools the chat's
model may use: your wiki's search, a ticket system, a database that answers questions. You add
connectors in the console; people turn them on in the chat's **Tools** menu.

Manthan Server talks to connectors over **Streamable HTTP** only. It never starts programs on
the server (no stdio servers).

## Before you start

- **The MCP server's address**, usually ending in `/mcp`, and how it signs callers in: nothing,
  a static token, or OAuth client credentials (a client id and secret your identity provider
  gives you for a machine account).
- **A sealing key**, when the connector needs a token or a secret. They are stored encrypted
  with `secrets.sealing_key`; see [Two-step sign-in › Turn it on](../two-step-sign-in/#turn-it-on)
  for how to make one. Without it the console refuses to store them.
- **The flag** `chat.tools.mcp.enabled`. It is off by default.

## 1. Add the connector

1. In the console, open **Settings → Connectors** and click **Add connector**.
2. **Name**: a short id such as `wiki` (lowercase letters, digits, `-` and `_`). The model sees
   each tool as `wiki__search`. **Title**: what people see, such as "Company wiki".
3. **Server URL**: the MCP endpoint.
4. **Sign-in**:
   - **None**, for a server that needs no sign-in.
   - **Bearer token**: paste the token. It is sent as `Authorization: Bearer …` on every request.
   - **OAuth client credentials**: the token URL, client id, optional scope, and the client
     secret. The server gets an access token from the token URL and reuses it until it expires.
5. **Plans** and **Roles**: who may use it. Leave both empty for everyone who has the flag.
6. Click **Add connector**.

The token or secret is never shown again, never written to logs, and never returned by the API
(the API only says whether one is stored). Type a new one under **Edit** to replace it.

## 2. Test it

Click **Test**. The server connects, reads the list of tools and stores it. The console shows
the server's name and how many tools it has, or the error. Test again whenever the MCP server
adds tools.

## 3. Choose the tools that run without asking

Click **Edit**. Under **Tools that run without asking**, tick the tools that only read, such as
a search. Every other tool shows the person a card in the chat with **Allow once** and
**Deny** and what the tool will be sent. If nobody answers within `chat.mcp.approval_timeout`
(default 5 minutes), the call is denied.

MCP servers can mark tools as read-only or destructive. The console shows those marks, but they
are hints from the server: only your ticks decide.

## 4. Turn it on

Turn on `chat.tools.mcp.enabled` for everyone or for some plans, on the **Feature flags** page
or in the config file:

```toml
[[flags.rules]]
flag = "chat.tools.mcp.enabled"
match = { plans = ["team"] }
value = true
```

People then see each connector they may use, by its title, in the chat's **Tools** menu. The
switch next to it in **Settings → Connectors** turns one connector off for everyone at once.

## Connectors on your own network

Like the chat's page reader, the server refuses addresses on private, loopback and link-local
networks, checks the address after DNS, follows no redirects and uses no proxy. To reach an MCP
server on your LAN, allow its network and restart:

```toml
[chat.mcp]
allowed_networks = ["10.20.0.0/16"]
```

## Limits

| Setting | Default | What it limits |
|---|---|---|
| `chat.mcp.timeout` | `20s` | One request to a connector |
| `chat.mcp.max_response_bytes` | 1 MiB | One answer from a connector |
| `chat.mcp.max_tools` | 32 | Connector tools offered to the model in one answer |
| `chat.mcp.max_result_chars` | 20 000 | Characters of a tool result given to the model |
| `chat.mcp.approval_timeout` | `5m` | Waiting for Allow once |

## What is recorded

Every call writes an audit row, `chat.mcp.call`, with who called which tool of which connector,
whether it was allowed, and whether it worked. The arguments are recorded only when **Keep
small tool arguments in the audit log** is ticked for the connector, and only when they are
1 KB or less. Adding, changing, testing and removing a connector are audited too
(`connector.create`, `connector.update`, `connector.test`, `connector.delete`). The metric
`manthan_chat_mcp_calls_total{result}` counts calls.

## Known limits

- Only OAuth **client credentials** are supported. Connectors that need each person to sign in
  with their own account (the OAuth authorization-code flow) cannot be added yet.
- With [several servers](../several-servers/), the person's **Allow once** must reach the
  server that runs the answer. If it reaches another one, the card stays and the call is denied
  at the timeout.
