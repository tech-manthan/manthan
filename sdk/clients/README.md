# Manthan client libraries

| Directory | Package | Language |
|---|---|---|
| `python/` | `manthan-client` (import `manthan`) | Python 3.10+ |
| `typescript/` | `manthan-client` | TypeScript / JavaScript |
| `rust/` | `manthan-client` (workspace crate) | Rust |

- `openapi.json`: snapshot of the server's OpenAPI description; `server-meta.json`: its error
  codes and the routes that are still placeholders. Both are written from the server's code.
- Generated from them: `python/src/manthan/types.py`, `python/src/manthan/_generated.py`,
  `typescript/src/generated/`, `rust/src/generated.rs`. The generator is
  `rust/tests/generated.rs`; `cargo test` fails when anything is stale, `just clients-gen`
  rewrites it all.
- `just clients-unit`: Python and TypeScript unit tests (mocked HTTP, offline). Rust unit tests
  run in `just test`. `just clients-ts-check`: the TypeScript CI steps.
- `just clients-live --models-dir <dir>`: all three against a scratch server with the tiny model
  (`tests/live.py`).

User guide: `docs/site/src/content/docs/clients/`.
