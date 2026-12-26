---
title: Model licences
description: What the licences of the models in the catalogue allow when you serve them to other people, and what you must do for each.
sidebar:
  order: 27
---

Every open-weight model comes with its own licence. Serving a model to other people, free or paid,
is allowed by all the models in the built-in catalogue, but some licences add duties. This page is
a summary, **not legal advice**: the model's own licence on its Hugging Face page is what counts.
It was last checked on 2026-12-26.

## The catalogue models

| Model | Licence | Serve it to others, free or paid | What you must do |
|---|---|---|---|
| Qwen3 0.6B, Qwen3 4B, Qwen3 4B Instruct 2507, Qwen3 4B Thinking 2507, Qwen3 8B, Qwen3.5 (0.8B, 4B) | Apache-2.0 | Yes | Nothing extra for serving. If you hand out the weights, include the licence and any NOTICE file. Do not suggest that Alibaba/Qwen endorses your service |
| Qwen3-Embedding 0.6B, Qwen3-Reranker 0.6B | Apache-2.0 | Yes | As above |
| Gemma 3 4B instruct | Gemma Terms of Use | Yes, with conditions | Make the Gemma Prohibited Use Policy part of your terms, tell your users the model is subject to it, and give them the Gemma Terms of Use. See below |
| Whisper models (transcription) | MIT | Yes | Keep the copyright and licence notice if you hand out the weights |

## Gemma models

Google's [Gemma Terms of Use](https://ai.google.dev/gemma/terms) allow commercial use and hosted
services, if you:

1. put the [Gemma Prohibited Use Policy](https://ai.google.dev/gemma/prohibited_use_policy) into
   your terms of use as rules your users must follow, and tell them the model is subject to it;
2. give your users the Gemma Terms of Use (a link on your terms page or model list works);
3. when you hand out the weights or a modified copy (not when you only serve it), add a `NOTICE`
   file with the line *"Gemma is provided under and subject to the Gemma Terms of Use found at
   gemma.ai/resources/terms"* and mark changed files.

If you do not want to take that on, leave Gemma models off a public server and use a Qwen model
with vision instead.

## When you add a model

1. Open the model's page on Hugging Face and read the **License** field and the licence file. A
   quantised copy (GGUF, AWQ) normally keeps the original licence; check the original repo too.
2. The console and `manthan-server models install` ask you to accept the licence
   (`--accept-license`). Who accepted it, and when, is in the audit log.
3. Licences to look at closely before a public launch: anything that limits the number of users,
   requires a separate commercial agreement, forbids some uses (these must go into your terms), or
   says "non-commercial" or "research only".

## Where to read more

- [Add a model](../../getting-started/add-a-model/)
- [Models](../models/)
