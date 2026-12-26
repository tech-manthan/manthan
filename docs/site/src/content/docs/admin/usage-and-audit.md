---
title: Usage and audit
description: See requests and tokens by day, user, model or API key, and who changed what in the audit log.
sidebar:
  order: 6
---

This page shows where to see how the server is used and what admins and users changed.

## Usage

**Usage** in the admin console shows today, the last 7 or 30 days, or dates you choose
(optionally for one model or one person): total tokens, requests, the typical answer time and
the share that failed, a chart by day (days are UTC, like the daily limits), and tables by
model and by person with each person's daily limit. People at their limit are named with a
link to **Plans**. Below is the list of single requests (person, model, status, tokens, time to
first token, duration) with **Load more**, and **Download CSV**.

### By organisation and team

With the flag `features.usage_dashboards` on, **Usage** also shows a table by
organisation (personal use, outside any organisation, is its own row) with each organisation's
monthly budget, and an **Organisation** choice under **Choose dates, a model or a person**.
Choosing one narrows every table to that organisation and adds a table by team. Teams show by id
for now; requests that named no team are a row of their own.

Organisation admins see their own organisation's use, by team, with
`GET /v1/orgs/{org_id}/usage` (this UTC month unless `from` and `to` are given).

The same data is at `GET /admin/usage` (grouped by `day`, `user`, `model`, `api_key`, `org` or `team`, filtered by `user`, `model`, `org` or `team`, up to 366 days) and `GET /admin/usage/events`.
Usage records are kept for `privacy.usage_retention_days` (default 90) days.

### Refused requests

A refused request (status `rejected`: over a rate limit or a quota, a full queue, a prompt
too long for the model) is counted, not stored as a record of its own. The server counts
refusals per person, API key, organisation, team, model, error and minute, and writes one
record for each of those groups. One client that sends thousands of refused requests a
second therefore adds a few records a minute, not millions an hour, and cannot fill the disk.

The totals do not change: every table, the chart, the dashboard's requests today and
`GET /admin/usage` (also with `status=rejected`) count each refused request. Records that
older versions wrote one per refusal are counted too. What changes:

- The list of single requests (`GET /admin/usage/events`) and **Download CSV** no longer
  show refused requests one by one. To see who is refused, open the table by person, or call
  `GET /admin/usage?group_by=user&status=rejected`.
- The counts are per minute, so a range that starts or ends inside a minute counts that
  minute's refusals by its start.
- When more than 10,000 groups are counted between two writes (one write a second), the
  rest are counted per model, error and minute only, without the person. They show in the
  table by person as a row with no name.
- The Prometheus metric `manthan_requests_total{status="rejected"}` still counts every request.

The flag `usage.rejections.aggregate` (on by default) controls this. Turn it off to store one
record per refused request again. The counted records are deleted with the other usage
records after `privacy.usage_retention_days`.

Usage records hold counts and timings, never prompt or reply text.

## Audit log

**Settings** → **Audit log** lists sign-ins and failed sign-ins, sign-ups, account and role changes, API keys
made and revoked, invites, waitlist decisions, device approvals, model and plan changes, flag
overrides and rules, and catalog downloads. Each entry has who did it (a user, an API key, or
`cli` for `manthan-server` commands), what it touched, the outcome, IP address and request id.
Filter by who (a user id), what (People, Keys, Models, Settings and flags, and so on) and
when, then **Show**; **Load more** pages through the same filter. **Details** opens an entry
with everything recorded, as text, and **Download CSV** saves the entries shown.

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
