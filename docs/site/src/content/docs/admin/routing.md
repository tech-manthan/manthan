---
title: Routing, aliases and fallbacks
description: Model aliases, fallback chains, LoRA adapters as model names, tool-call reading and the routing flags.
sidebar:
  order: 24
---

These settings decide where a request goes once its model name is known. Each feature is
behind a flag that is off by default; turn flags on in the console under **Settings → Feature
flags** or with `manthan-server flags set <flag> true`.

## Aliases

An alias is another name for a model. Requests for the alias go to the model, and the answer
says the model's real name in `x-manthan-model`.

```toml
[[models]]
name = "gpu-qwen"
aliases = ["fast", "org/fast:1"]
```

Admins can also set aliases with `PUT /admin/model-aliases/{alias}` and remove them with `DELETE`.
Names and aliases share one namespace.

## Fallbacks

With `routing.fallbacks.enabled` on, a model's `fallbacks` are tried in order when it fails
with a server error (5xx), a timeout or overload **before anything was streamed**:

```toml
[[models]]
name = "gpu-qwen"
fallbacks = ["local-qwen"]   # model names or aliases, at most 8
```

- A fallback is used only if the caller may use that model (its plans and flags).
- Errors that are the request's fault (400s) are not retried.
- Once a stream has sent its first token, an error ends the stream; nothing is retried.
- For models served by workers, the other workers are tried first, then the fallbacks.
- A fallback runs in the queue slot of the model asked for. `manthan_fallbacks_total{kind="model"}`
  counts them.

## LoRA adapters

A LoRA adapter is a small add-on to a model, for example tuned for SQL. With
`routing.lora_adapters` on, each adapter is a model name of its own:

```toml
[[models]]
name = "gpu-qwen"
backend = "openai_compat"
engine = "vllm"
lora_adapters = ["gpu-qwen-sql"]
```

- Requests for `gpu-qwen-sql` are checked, queued and counted as `gpu-qwen`, and sent to the
  engine as `gpu-qwen-sql`. `GET /v1/models` lists the adapter.
- Workers: start vLLM with `--enable-lora --lora-modules gpu-qwen-sql=/path/to/adapter` and run
  the worker script with `LORAS='gpu-qwen-sql'`. Only workers that report the adapter get its
  requests.
- A vLLM or SGLang sidecar that Manthan starts loads `<model path>.lora/<adapter name>`.

## Tool calls written as text

Small models often write a tool call as text (`<tool_call>{…}</tool_call>`, `[TOOL_CALLS]`,
`<|python_tag|>`) when the engine was not started with a tool parser. With
`api.tool_call_normalisation` on, Manthan reads them and answers with OpenAI `tool_calls`,
streamed or not. Only tools named in the request count; anything else stays text.

| `tool_call_format` | Models |
|---|---|
| `hermes` | Qwen 2.5, Hermes, many fine-tunes: `<tool_call>{"name": …, "arguments": …}</tool_call>` |
| `qwen` | Qwen 3 and Qwen3-Coder: the above, and `<function=name><parameter=…>` |
| `llama3` | Llama 3.1–3.3: `<|python_tag|>` or a bare `{"name": …, "parameters": …}` |
| `mistral` | Mistral: `[TOOL_CALLS] [{…}]` |
| `auto` (default) | tries all of these |

## Structured output

`response_format` with `{"type": "json_schema", …}` goes to the engine, which constrains its
output to the schema. llama.cpp, vLLM and SGLang models (and the `mock`) have the `json_schema`
capability without listing it. An `openai_compat` model without `engine` must list
`json_schema` in `capabilities`; otherwise the request is answered `400 unsupported_parameter`
with `param: response_format`.

## Routing over workers

`routing.prefix_affinity` and `routing.kv_admission` decide which worker of a model gets a
request: see [Several GPUs](../gpu-many-workers/#how-a-worker-is-chosen).
