---
title: Context and compaction
description: How manthan keeps a long session inside the model's context window, what survives a compaction, and the thresholds per model.
sidebar:
  order: 16
---

:::note[Early release]
Keys may still change before the first release.
:::

Before each model call manthan counts the request against the model's context window, minus
`reserve_output_tokens` kept free for the answer. `/context` shows the count; the status bar
shows the share.

## Two steps

1. **Micro-compaction**, above `micro_compact_percent` (60 by default): the outputs of tool calls
   older than the last `keep_recent_turns` turns are replaced by a short stub. With
   `micro_compact_inputs = true` the long text inside those old calls (the content of a
   `write`, the strings of an `edit`) is shortened too.
2. **Compaction**, above `compact_percent` (85 by default), when `[agent] auto_compact` is on:
   the older turns are summarised by the model into a structured summary (goal, decisions,
   files changed, state, next steps) and the model sees the summary instead. The
   [PreCompact hook](../hooks/) runs first.

`/compact [instructions]` compacts everything now; the instructions say what to keep
(`/compact keep the API notes`). `/clear` forgets the conversation. The transcript on disk always
keeps everything.

## What always survives

Some sections of every summary are written by manthan, not by the model, so they come through
any number of compactions word for word:

- **Original request (pinned)**: your first message since the last `/clear` (its first 2,000
  characters).
- **Files touched by edit tools**: every file `write` or `edit` changed since the last `/clear`.
- **Plan (pinned)**: the current plan list (todos).

Memory files are part of the system prompt and are never compacted.

## Settings

```toml
[context]
compact_percent = 85
micro_compact_percent = 60
reserve_output_tokens = 4096
keep_recent_turns = 2
summary_max_tokens = 2048
micro_compact_inputs = false

# A small window can compact earlier and keep fewer turns.
[context.models."local/qwen3-4b"]
compact_percent = 70
keep_recent_turns = 1
```

A `[context.models."<provider>/<model>"]` table (or `[context.models."<model>"]`, for any
provider) sets `compact_percent`, `micro_compact_percent`, `reserve_output_tokens`,
`keep_recent_turns` and `summary_max_tokens` for that model; the keys it leaves out keep the
`[context]` value. The `<provider>/<model>` key wins over the `<model>` key.
