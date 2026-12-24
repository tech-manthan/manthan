---
title: Plans and quotas
description: Set request rates, daily tokens, parallel streams, context and output limits per plan, and global caps.
sidebar:
  order: 5
---

This page shows how to limit how much each person may use. Every account is on one **plan**;
the plan's limits apply to each person on it separately.

## Built-in plans

| Plan | Requests per minute | Tokens per day | Parallel streams | Max context | Max output |
|---|---|---|---|---|---|
| `free` | 10 | 50 000 | 1 | 8192 | 1024 |
| `member` | 30 | 300 000 | 2 | 16384 | 4096 |
| `admin` | 120 | 2 000 000 | 4 | 32768 | 8192 |

Built-in plans can be edited but not deleted. New open sign-ups get the plan named in the flag
`plans.open_signup` (default `free`); invites default to `plans.invited` (default `member`).

## What each limit means

- **Requests per minute** (`rpm`): over it, `429 rate_limit_exceeded`. `0` blocks model requests.
- **Tokens per day** (`tokens_per_day`): prompt plus completion tokens per UTC day. Over it,
  `429 tokens_per_day_exceeded` until midnight UTC.
- **Parallel streams** (`concurrent_streams`): requests in flight, queued or running, per
  person. Over it, `429 concurrency_limit_exceeded`.
- **Max context** (`max_context`): prompt tokens plus `max_tokens`.
- **Max output** (`max_output_tokens`): the `max_tokens` used when a request sends none, and the
  most it may ask for.
- **Allowed models** (`allowed_models`): model names, or `*` for all.
- **Highest priority** (`priority_max`): `interactive`, `agent` or `batch`. A higher
  `x-manthan-priority` is lowered to this, or refused when the flag
  `ops.queue.reject_priority_overreach` is on.

## Create or change a plan

**People** → **Plans** in the admin console shows the plans side by side; **New plan**, or
**Edit** on a plan. A limit of 0 blocks model requests (shown as "None"); leave a limit empty
for no limit. Changes apply from the next request. Move people between plans on **People**.
The same page sets the plans for invited people (`plans.invited`) and for open sign-up
(`plans.open_signup`). A plan that people or unexpired invites use
cannot be deleted.

## Global caps

These flags apply on top of every plan, and can be targeted at roles, plans or single users with
rules ([Feature flags](../feature-flags/)):

| Flag | Default | Caps |
|---|---|---|
| `limits.max_output_tokens` | 8192 | `max_tokens` whatever the plan says |
| `limits.max_request_bytes` | 2 MiB | request body size on `/v1/*` |
| `limits.max_concurrent_per_key` | 4 | requests in flight per API key |
| `limits.request_timeout` | 10m | total time of one model request |
| `limits.max_images` | 4 | images per request |
| `auth.api_keys.max_per_user` | 10 | active API keys per person |

People can see their own plan and today's usage with `GET /v1/me`.
