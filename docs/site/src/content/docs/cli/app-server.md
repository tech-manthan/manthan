---
title: App-server and SDKs
description: manthan app-server serves the agent over JSON-RPC to editors, scripts and the TypeScript and Python SDKs.
sidebar:
  order: 9
---

:::note[Early release]
The protocol is version 1.0. Later 1.x versions only add things; keys may still change before
the first release.
:::

`manthan app-server` runs the agent as a JSON-RPC 2.0 server, so other programs can start
threads, run turns, stream every event and answer approvals: editor extensions, scripts and the
SDKs in `sdk/agent` of the repository. It uses the same configuration, providers, permission
rules and sessions as the interactive CLI.
The [VS Code extension](/docs/cli/vscode/) is built on it.

It is off by default. Switch it on in `~/.manthan/config.toml`:

```toml
[app_server]
enabled = true
```

## Listening

```sh
manthan app-server                            # stdio (the default)
manthan app-server --listen ws://127.0.0.1:0  # WebSocket on loopback; port 0 picks a free one
manthan app-server --listen unix:/path/to/dir/app.sock
manthan app-server --listen pipe:manthan-app  # Windows: the named pipe \\.\pipe\manthan-app
```

| `--listen` | Switch | Who can connect |
| --- | --- | --- |
| `stdio` | `enabled` | the process that started it: one message per line on stdin and stdout |
| `ws://127.0.0.1:<port>` | `websocket = true` as well | local clients sending `Authorization: Bearer <token>`; the token is in `~/.manthan/run/app-server.token`, readable by you only, new on every start and deleted on exit |
| `unix:<path>` | `local_socket = true` (the default) | you: the socket file is `0600` and its directory must be readable by you only (it is created that way if missing) |
| `pipe:<name>` (Windows) | `local_socket = true` (the default) | you: the pipe `\\.\pipe\<name>` grants access to your account only, refuses clients on other machines, and cannot start if another process already has a pipe of that name. Names use letters, digits, `-`, `_` and `.` |

The WebSocket listener accepts loopback addresses only (`127.0.0.1`, `[::1]`, `localhost`).
`unix:` is for macOS and Linux and `pipe:` for Windows; each is refused with a message on the other.

For the WebSocket, unix-socket and named-pipe listeners, the first line on stdout says where it listens,
`{"listening":"ws://127.0.0.1:52811"}`, so a parent process can read the port. With stdio,
stdout carries protocol messages only. Logs go to stderr. Ctrl+C or `SIGTERM` closes every
thread and exits with 0; with stdio, the end of input does the same.

## The protocol in short

The full contract is `docs/specs/app-server.md` in the repository; the JSON Schema of every
message is `sdk/agent/schema/app-server.v1.json`.

1. The client sends `initialize` with its name, the protocol version it speaks (`1.0`) and its
   capabilities, then the `initialized` notification.
2. `thread/start`, `thread/resume` or `thread/fork` opens a thread; `thread/list` and
   `thread/read` show stored ones.
3. `turn/start` (or `turn/steer`, `turn/interrupt`, `thread/op`) acts on it. Everything the
   agent does arrives as `thread/event` notifications, numbered from 0 without gaps per thread.
4. A client that announced `approvals` gets `approval/request` requests and answers them with a
   decision; one that announced `input_requests` gets the agent's questions the same way.
   Without these capabilities they arrive only as events, answered with `thread/op`. When the
   turn moves on (interrupted, answered elsewhere), the server withdraws the request with
   `$/cancelRequest`.
5. `shutdown` closes the threads; then the connection ends.

A client that does not read its messages fast enough is disconnected once
`max_queued_events` messages wait for it. A client may cancel its own slow request with
`$/cancelRequest`. A thread is driven by one connection at a time: opening it from another
connection moves it there (the first one gets a `thread_closed:` warning), unless a turn is
running.

## SDKs

Neither is published yet: use them from the repository.

**TypeScript** (`sdk/agent/typescript`, Node.js 22.18 or later, no dependencies):

```ts
import { AgentClient } from 'manthan-agent';

const client = await AgentClient.spawn({
  cwd: '/path/to/project',
  onApproval: async ({ request }) => ({ decision: { type: 'allow_once' } }),
});
const { thread } = await client.startThread({ cwd: '/path/to/project' });
const turn = await client.runTurn(thread.id, 'Run the tests and fix what fails.');
await client.close();
```

**Python** (`sdk/agent/python`, Python 3.11 or later, standard library only):

```python
async with await AgentClient.spawn(cwd="/path/to/project", on_approval=allow) as client:
    opened = await client.start_thread("/path/to/project")
    turn = await client.run_turn(opened["thread"]["id"], "Run the tests and fix what fails.")
```

Kotlin types for `kotlinx.serialization` are generated too (`sdk/agent/kotlin`). Rust programs
use `manthan-agent-core` directly; `sdk/agent/README.md` shows how.

## Settings

```toml
[app_server]
enabled = false                  # allow `manthan app-server` at all
websocket = false                # allow --listen ws://127.0.0.1:<port>
local_socket = true              # allow --listen unix:<path> and pipe:<name>
max_threads_per_connection = 16  # open threads per connection
max_queued_events = 10000        # messages waiting for a slow client before it is disconnected
```

## Limits

- The threads of one server share one permission engine: changing the mode in one thread
  changes it for all of them.
- `sandbox` in `thread/start` is refused until the sandbox can be chosen per thread.
- Operations the agent does not support yet (answering questions, rewinding, renaming,
  stopping background tasks) answer with an `agent_error`.
