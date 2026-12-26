# manthan-providers

The `ModelProvider` trait (streaming chat with tools, token counting, model capabilities) and
its adapters, built with `build(name, &config, &credentials)`:

| `kind` | Wire format | Auth | Token count | Capabilities |
|---|---|---|---|---|
| `manthan-server` | OpenAI chat completions | device-login token (`Credentials::Token`, refreshed once on 401) or API key, `Authorization: Bearer` | `POST <base_url>/tokenize` (exact); estimate until the server has it (request 99) | `GET <base_url>/models` (`manthan.max_context`, `capabilities`), output cap from `GET <base_url>/me` |
| `anthropic` | Messages API, version `2026-10-21` | API key, `x-api-key` | `POST <base_url>/messages/count_tokens` (exact) | `GET <base_url>/models/<id>` (`max_input_tokens`, `max_tokens`, `capabilities`) |
| `openai` | OpenAI chat completions | API key, `Authorization: Bearer` | estimate | config |
| `openai-compatible` | OpenAI chat completions | optional API key | estimate | config |

Every adapter normalises tool calls (argument deltas per tool, numbered 0, 1, ...), stop
reasons, usage (`input_tokens` excludes cache reads) and errors into `ProviderEvent` /
`ProviderError`, retries 408/429/5xx and connection failures with exponential backoff
(`Retry-After` / `retry-after-ms` win; `x-should-retry` is obeyed; daily-quota and spend-cap 429s
are not retried), and closes the HTTP request when the stream is dropped. Anthropic gets
`cache_control` breakpoints at the request's `CachePoint`s (at most four); the OpenAI-format
servers cache prefixes by themselves, so the agent keeps the prefix byte-stable. The module
docs of `openai.rs` and `anthropic.rs` list the exact mappings.

Base URLs and model ids come only from `[providers.<name>]` in `~/.manthan/config.toml`;
`base_url` includes the version path (`.../v1`) for every kind. Settings: `api_key_env`,
`headers` (no secrets), `first_byte_timeout` (also the stall timeout between stream chunks),
`max_retries` (the one retry count: this crate retries before a stream starts, the agent
retries streams that break before anything was shown; `0` means none), `retry_initial_backoff_ms`, `retry_max_backoff_ms`, `retry_max_wait_secs`,
`prompt_cache`, and per-model `models."<id>"` overrides (`context_window`, `max_output_tokens`,
`vision`, `tool_calling`).

Fakes (`ScriptedProvider`) are in `testing`, behind the `test-util` feature.

Tests: `tests/adapters.rs` replays recorded wire formats (`tests/fixtures/`, plus the
`manthan-protocol` fixtures) through a local mock HTTP server, covering streaming, errors,
retries and token refresh. `tests/live_manthan_server.rs` starts a scratch `manthan-server` with
a small model when `MANTHAN_TEST_TINY_MODEL` points at one (and skips otherwise):

```sh
MANTHAN_TEST_TINY_MODEL=/path/to/tiny.gguf cargo test -p manthan-providers --test live_manthan_server -- --nocapture
```

Owner: workstream 2.A. Contract: `docs/specs/agent-interfaces.md` § Providers.
