# manthan-providers

The `ModelProvider` trait (streaming chat with tools, token counting, model capabilities) and
its adapters: Manthan Server (OpenAI format, device-login token, `/tokenize`), Anthropic
Messages, OpenAI, and any OpenAI-compatible endpoint. Adapters normalise tool calls, stop
reasons, usage and errors, retry 429/5xx with backoff, and place prompt-cache breakpoints.

Base URLs and model ids come only from `[providers.<name>]` in `~/.manthan/config.toml`.
Fakes (`ScriptedProvider`) are in `testing`, behind the `test-util` feature.

Owner: workstream 2.A. Contract: `docs/specs/agent-interfaces.md` § Providers.
