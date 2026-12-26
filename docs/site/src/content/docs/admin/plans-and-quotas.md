---
title: Plans and quotas
description: Set request rates, daily and monthly tokens, parallel streams, context and output limits per plan, organisation plans and budgets, and global caps.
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
- **Tokens per month** (`tokens_per_month`): prompt plus completion tokens per UTC month, `0`
  for no monthly cap. Enforced only while the flag `plans.monthly_quota.enabled` is on (off by
  default). Over it, `429 tokens_per_day_exceeded` with `param: tokens_per_month` and a
  `Retry-After` until the first of the next month.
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

## Organisation plans

An [organisation](../organisations/) can have its own plan. Requests that act in the
organisation (an API key bound to it, or the `X-Manthan-Org` header) use the organisation's plan
instead of the person's own; personal requests keep the person's plan. A server admin sets it with
`PATCH /v1/orgs/{org_id}` and `{"plan_id": "plan_…"}`. The limits still count per person.

## Organisation budgets

An organisation's admins can give it a monthly token budget shared by all its members:

```bash
curl -s -X PATCH https://<your public URL>/v1/orgs/<org_id> \
  -H "authorization: Bearer $TOKEN" -H "content-type: application/json" \
  -d '{"budget_tokens_per_month": 5000000, "budget_alert_percent": 80}'
```

- While the flag `orgs.budgets.enabled` is on, a request in the organisation that would pass the
  budget gets `429 tokens_per_day_exceeded` with `param: budget_tokens_per_month` until the next
  UTC month. Personal requests of the same people are not affected. `0` means no budget.
- The first time in a month the organisation passes `budget_alert_percent` (default 80) of its
  budget, Manthan records it once: an `org.budget.alert` entry in the audit log
  (**Settings** → **Audit log**) and a warning in the server log. Changing the budget or the
  percentage allows a new alert that month.
- With the flag `orgs.budgets.alert_email` on as well (off by default), the same alert also
  emails the organisation's owners and admins, once a month with the audit entry. Only active
  accounts with a verified address get it, and it needs a working mailer
  ([Email](../email/)). The mail says how many tokens were used, the budget and the time.

### Turn on the budget email

1. Set up email delivery and send a test mail from **Settings** → **Email** (see [Email](../email/)).
2. Make sure the owners and admins have verified their addresses.
3. Turn on `orgs.budgets.enabled` and `orgs.budgets.alert_email` (**Settings** → **Feature flags**,
   or `alert_email = true` under `[flags.orgs.budgets]` in the config file).
4. Check it works: on a test organisation set a small budget and a low percentage (for example
   `{"budget_tokens_per_month": 1000, "budget_alert_percent": 1}`), send one chat request in it
   (header `x-manthan-org: <org_id>`), and look for the `org.budget.alert` entry in the audit
   log and the mail in the owners' inboxes. Then set the real budget again.
- Admins see the month so far with `GET /v1/orgs/{org_id}/usage`, by team.

Monthly counters live in the server's memory and are rebuilt from the usage records when the
server starts, so a restart does not reset them.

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
