# manthan-agent (Python)

Client library for `manthan app-server`, the Manthan agent's JSON-RPC server
(`docs/specs/app-server.md`), on asyncio. Standard library only; Python 3.11 or later. Not
published: use it from this repository (`pip install -e sdk/agent/python`).

The app-server is off by default: set `[app_server] enabled = true` in `~/.manthan/config.toml`.

```python
import asyncio
from manthan_agent import AgentClient

async def allow(params):
    print("allow?", params["request"]["prompt"]["tool"])
    return {"decision": {"type": "allow_once"}}

async def main():
    async with await AgentClient.spawn(cwd="/path/to/project", on_approval=allow) as client:
        opened = await client.start_thread("/path/to/project")
        turn = await client.run_turn(opened["thread"]["id"], "Run the tests and fix what fails.")
        print(turn.status)

asyncio.run(main())
```

- `await client.request(method, params)`: any client method; cancelling the task sends
  `$/cancelRequest`. Error answers raise `RpcError` (`code`, `code_name`, `data`).
- `async with client.events(thread_id) as stream: async for envelope in stream: ...`.
- `on_approval` / `on_input`: async handlers for `approval/request` / `input/request`; the
  handler task is cancelled when the server withdraws the request.
- `AgentClient.connect_unix(path)` for `--listen unix:<path>`.

`manthan_agent/generated.py` (TypedDicts and constants) is written by `just app-server-schema`
from `sdk/agent/schema/app-server.v1.json`; do not edit it.

## Tests

```sh
python3 -m unittest discover -s tests -p 'test_*.py'
```

`tests/test_e2e.py` runs a full turn against the real binary with a local mock model: it uses
`MANTHAN_BIN`, else `$CARGO_TARGET_DIR/debug/manthan`, else `target/debug/manthan`. Without one
it is skipped, except under `CI`.
