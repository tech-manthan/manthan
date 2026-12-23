# Recorded wire formats

`anthropic/`: `stream_text.sse`, `stream_tool_use.sse`, `stream_thinking.sse`,
`error_overloaded.json` and `error_not_found.json` are copied verbatim from the Claude platform
docs (Streaming messages, Claude API errors), retrieved 2026-12-24. `stream_cached_then_overloaded.sse`
joins the docs' web-search stream start (with cache usage fields) to the docs' `error` event.
`models_list*.json` follow the docs' `GET /v1/models` response with made-up ids and values.

`openai/llama_server_reasoning_tools.sse` is constructed in llama-server's style
(`reasoning_content`, a whole tool call in one chunk, a second call without an id whose name
arrives after its first argument piece, `finish_reason: "stop"` after tool calls, usage with
`timings`). The OpenAI and Manthan Server fixtures themselves are read from
`crates/manthan-protocol/tests/fixtures/` (verbatim OpenAI reference samples and Manthan
samples), not copied.
