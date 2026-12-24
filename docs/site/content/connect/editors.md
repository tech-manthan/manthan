---
title: Editors and other tools
description: Point editor extensions, chat apps and agent tools that accept an OpenAI-compatible endpoint at Manthan Server.
sidebar:
  order: 5
---

By the end of this page an editor extension or other tool will use your Manthan models. Any
tool that lets you set an **OpenAI-compatible base URL** (sometimes called "OpenAI API base",
"custom endpoint" or "OpenAI-compatible provider") and an API key can use Manthan.

## Settings to enter

| Tool setting | Value |
|---|---|
| Provider type | OpenAI, or "OpenAI-compatible" |
| Base URL / API base | `https://your-server.example/v1` (your `public_url` plus `/v1`). Some tools want it without `/v1`; if requests go to `/v1/v1/...`, drop it |
| API key | an `mk_live_...` key; make one per tool so you can revoke it alone |
| Model | the exact name from `GET /v1/models` or the admin console |

Many tools also read the environment variables `OPENAI_BASE_URL` and `OPENAI_API_KEY`; set them
to the values above.

## Tips

- **Context size.** Tell the tool the model's context size if it asks. It is limited by the
  model's `ctx_size` divided by its parallel slots, and by your plan's `max_context`;
  `GET /v1/models` shows `manthan.max_context` per model.
- **Tool calling** (agent modes) needs a model with the `tools` capability.
- **Autocomplete ("fill in the middle")** tools usually call `/v1/completions` with a `suffix`;
  that works only if the model and backend support infill, otherwise the request is refused with
  `unsupported_parameter`.
- **Priority.** Tools that run many background requests can be given a key with priority
  `agent` or `batch`, so interactive chats are served first.
- Tools that need Anthropic's API (`/v1/messages`) cannot use Manthan: there is no
  Anthropic-compatible endpoint.
