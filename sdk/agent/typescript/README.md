# manthan-agent (TypeScript)

Client library for `manthan app-server`, the Manthan agent's JSON-RPC server
(`docs/specs/app-server.md`). It starts the server (or connects to a unix socket), runs the
handshake, sends typed requests, streams thread events and answers approvals and questions.
No runtime dependencies; Node.js 22.18 or later. Not published: use it from this repository.

The app-server is off by default: set `[app_server] enabled = true` in `~/.manthan/config.toml`.

```ts
import { AgentClient } from 'manthan-agent';

const client = await AgentClient.spawn({
  cwd: '/path/to/project',
  onApproval: async ({ request }) => {
    console.log('allow?', request.prompt.tool, request.prompt.summary);
    return { decision: { type: 'allow_once' } };
  },
});
const { thread } = await client.startThread({ cwd: '/path/to/project' });
const turn = await client.runTurn(thread.id, 'Run the tests and fix what fails.');
console.log(turn.status);
await client.close();
```

- `client.request(method, params, { signal })`: any client method, typed from
  `src/generated.ts`; aborting the signal sends `$/cancelRequest`.
- `client.events(threadId?)` / `client.onEvent(fn)`: every `thread/event` envelope.
- `onApproval` / `onInput`: answer `approval/request` / `input/request`; the `AbortSignal`
  aborts when the server withdraws the request (the turn moved on). Without a handler the
  capability is not announced and the prompts arrive only as events (answer with `thread/op`).
- `AgentClient.connectUnix(path)` for `manthan app-server --listen unix:<path>`, or
  `AgentClient.connect(transport)` for any other `Transport`.

`src/generated.ts` is written by `just app-server-schema` from
`sdk/agent/schema/app-server.v1.json`; do not edit it.

## Checks

```sh
npm ci
npm run ci   # type check, tests, build, licence check
```

`test/e2e.test.ts` runs a full turn against the real binary with a local mock model: it uses
`MANTHAN_BIN`, else `$CARGO_TARGET_DIR/debug/manthan`, else `target/debug/manthan` (run
`cargo build -p manthan-cli` first). Without a binary it is skipped, except under `CI`.
