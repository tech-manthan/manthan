---
title: Usage and audit
description: See requests and tokens by day, user, model or API key, and who changed what in the audit log.
sidebar:
  order: 6
---

This page shows where to see how the server is used and what admins and users changed.

## Usage

**Usage** in the admin console shows requests and tokens over a date range, grouped by day,
user, model or API key, with errors, cancelled and rejected requests. Below the totals is the list
of single requests: user, key, model, status, tokens, time in queue, time to first token and
duration.

The same data is at `GET /admin/usage` (grouped, up to 366 days) and `GET /admin/usage/events`.
Usage records are kept for `privacy.usage_retention_days` (default 90) days.

Usage records hold counts and timings, never prompt or reply text.

## Audit log

**Audit log** lists sign-ins and failed sign-ins, sign-ups, account and role changes, API keys
made and revoked, invites, waitlist decisions, device approvals, model and plan changes, flag
overrides and rules, and catalog downloads. Each entry has who did it (a user, an API key, or
`cli` for `manthan-server` commands), what it touched, the outcome, IP address and request id.
Filter by actor, action prefix (for example `flag.`) and target.

Entries never contain passwords, tokens, keys, invite codes or prompt text. They are kept for
`privacy.audit_retention_days` (default 365) days.

## Prompt logging

By default prompts and replies are never logged anywhere. The flag `privacy.log_prompts` turns
logging of that text on at debug level, for chosen users only (it can only be targeted at
users). Turning it on is audited, and the person can see it: `GET /v1/me` shows
`"prompt_logging": true`. While it is on, treat the log files as carefully as the database.

## Metrics

Prometheus metrics are served on a separate listener, `telemetry.metrics.bind` (default
`127.0.0.1:9464`, loopback only, so tunnels do not expose it), at `/metrics`. Set
`telemetry.metrics.token` to require a bearer token. On the main listener `/metrics` needs an
admin. The flag `ops.metrics.enabled` turns metrics off. Traces can be sent to an OpenTelemetry
collector with `telemetry.otlp.endpoint`; prompts are never exported.
