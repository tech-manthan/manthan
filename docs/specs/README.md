# Specs (binding contracts)

These files are the contracts the Phase 1 and Phase 2 workstreams build against. Changing one needs a change request (`docs/phases/requests.md`), an ADR update where a decision changes, and the user's approval (`docs/phases/README.md` §1).

| File | What it fixes | Owner |
|---|---|---|
| [api.md](api.md) | Every Phase 1 HTTP endpoint: method, path, auth (bearer vs cookie, CSRF), request/response JSON, errors | 0.C |
| [streaming.md](streaming.md) | SSE framing (OpenAI-identical), keep-alives, queue-position comments, mid-stream errors, client disconnect | 0.C |
| [errors.md](errors.md) | Error body and the full `(status, type, code, when)` table | 0.C |
| [db-schema.md](db-schema.md) | Tables, portable SQL rules, id/timestamp/secret formats; source of truth is `crates/manthan-db/migrations/0001_init.sql` | 0.C |
| [flags.md](flags.md) | The Phase 1 feature-flag catalogue: key, type, default, scopes, client-visible, restart-required | 0.C |
| [config.md](config.md) | Every `manthan.toml` key, its default and `MANTHAN_*` env name; secrets list; `public_url` derivations | 0.C |
| [interfaces.md](interfaces.md) | Trait signatures (`Backend`, `Mailer`, `FlagSource`, `Clock`, repositories, router) for mocking across workstreams | 0.C |
| [threat-model.md](threat-model.md) | Assets, trust boundaries, STRIDE, mitigations and the tests that prove them | 0.D |
| [agent-interfaces.md](agent-interfaces.md) | Phase 2 agent contract: protocol types (threads, turns, items, events, ops) and the Codex mapping; `ModelProvider`, `Tool`, `PermissionEngine`, `ApprovalUi`, store and core traits; ownership per workstream; `config.toml` and `settings.json`; pre-approved dependencies | 2.0 |
| [server-v1.md](server-v1.md) | Phase 3 contract: organisations and roles, sign-in methods and challenges, SCIM, web chat, files and the extra APIs, workers, cluster mode, abuse reports; placeholder routes (api.md rows 93–203) and the traits with their fakes | 3.0 |
| [app-server.md](app-server.md) | Phase 4: JSON-RPC app-server: transports, lifecycle, methods, server requests, errors, versioning, schema and SDK generation | 4.0 |
| [agent-settings.md](agent-settings.md) | Phase 4: settings hierarchy and sources, permissions v1 and auto mode, sandbox policy per OS, new `config.toml` sections, `agent.*` server flags | 4.0 |
| [agent-extensions.md](agent-extensions.md) | Phase 4: hooks, skills, slash commands, custom agents, plugins and marketplaces, output styles, MCP config and client, media | 4.0 |
| [acp.md](acp.md) | Phase 5: the ACP adapter (`manthan acp`): pinned protocol version, capabilities, the mapping of every ACP method, update and type to the agent's ops, events and items, permissions, modes and config options, client MCP servers, what is not supported | 5.B |
| [test-models.md](test-models.md) | Chosen test models for the 16 GB M4, measured speeds, `llama-server` flags we rely on | 0.E |

Rust wire types for api/streaming/errors live in `crates/manthan-protocol`, with round-trip tests against real OpenAI-format samples in `crates/manthan-protocol/tests/fixtures/`.
