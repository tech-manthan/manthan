---
title: Uptime checks and a status page
description: What to watch on Manthan Server (/healthz, /readyz, /metrics), free uptime checkers and status pages, and which alerts to set up.
sidebar:
  order: 28
---

This page sets up three things: a check from outside that tells you when the server cannot be
reached, alerts from the server's own metrics, and a status page your users can look at. Every
option here has a free plan; free plans change, so confirm the limits on the provider's site.

When something does go wrong, follow the [incident runbook](../incidents/). For a ready-made
Prometheus, Alertmanager and Grafana setup with tested alert rules, see
[Monitoring and alerts](../monitoring/).

## What the server offers

| Endpoint | Who can call it | What it says |
|---|---|---|
| `GET /healthz` | anyone | `200` while the process is up. Use it for "is it alive" |
| `GET /readyz` | anyone | `200 {"status":"ready"}` when the database answers, every always-loaded model is ready and at least one model is usable; else `503` with only the name of the failing check (`database`, `models`, `valkey`). Cached for 2 s |
| `GET /metrics` | the separate metrics listener (`telemetry.metrics.bind`, default `127.0.0.1:9464`, not public), or an admin on the main listener | Prometheus text: requests, latency, queue, models, workers, mail, sign-ins, sign-ups, readiness, version and start time |
| `GET /public/status` | anyone, once you turn on `ops.status_page.enabled` | overall state and one state per public model, for a status page (below) |
| `GET /admin/stats` | admins | the detail behind `/readyz` |
| `manthan-server doctor` | you, on the server machine | a read-only check of config, database, files, models, memory, disk, listener, exposure, public URL and an SSE stream |

`/readyz` currently reports *not ready* when a model is served only by GPU workers and no local
model is loaded. Until that is fixed, point outside checks at `/healthz` plus a check that a model
answers (below), or keep one small local model loaded.

## 1. An outside check (is it reachable?)

Check the **public URL** from outside your network, so the check also covers the tunnel
(Tailscale Funnel or Cloudflare Tunnel), TLS and DNS.

Free options:

- **UptimeRobot**: HTTP checks every 5 minutes on the free plan, email and app alerts, and a
  simple public status page.
- **Better Stack (Uptime)**: free plan with a few monitors, a status page and email alerts.
- **Upptime**: open source (MIT); runs checks with GitHub Actions and publishes a status page on
  GitHub Pages from a repository you own. No server of yours involved.
- **Uptime Kuma**: open source (MIT) and self-hosted. Run it on **another** machine (a cheap VPS
  or a Raspberry Pi), never on the server it watches.
- **Healthchecks.io**: the other way round: your machine pings it on a schedule, and it alerts when
  the pings stop. Good for the backup job.

Set up two monitors:

1. `GET {public_url}/healthz`, expect status 200, every 5 minutes. Alert after 2 failures.
2. `GET {public_url}/readyz`, expect status 200 and the body to contain `ready`. Alert after 2
   failures.

Optional third monitor, a real answer from a model: a keyword check that sends
`POST {public_url}/v1/chat/completions` with a small prompt and `max_tokens: 1`. It needs an API
key: make a dedicated user on a small plan for the monitor, give its key a short expiry, and
rotate it. Most free plans only allow GET checks; Upptime and Uptime Kuma can send a POST.

## 2. Alerts from metrics

Read the metrics on the server machine:

```bash
curl -s http://127.0.0.1:9464/metrics | grep '^manthan_'
```

(use your `telemetry.metrics.bind` address). The ones worth an alert:

| Metric | Alert when | Means |
|---|---|---|
| `manthan_backend_up` | `0` for a model that should be loaded, for 2 min | a model sidecar is down |
| `manthan_backend_restarts_total` | rises by more than 3 in 10 min | a sidecar keeps crashing |
| `manthan_worker_up` | `0` for 2 min | a GPU worker missed its heartbeats |
| `manthan_queue_depth` | above your slots × 2 for 5 min | more load than capacity |
| `manthan_ttft_seconds` (p95) | above your target for 10 min | answers start slowly |
| `manthan_rate_limited_total` | sudden jump | one user or bot hitting limits |
| `manthan_auth_failures_total` | sudden jump | a broken client or someone guessing API keys |
| `manthan_login_failures_total` | more than 50 in 10 min with reason `invalid_credentials` | password guessing, by method (`password`, `totp`, `passkey`, `email_code`, `magic_link`, `ldap`, `sso`) |
| `manthan_signups_total` | many `open` or `sso` in an hour | bots signing up |
| `manthan_captcha_checks_total` | `unavailable` rises | the CAPTCHA provider cannot be reached, so sign-ups fail |
| `manthan_ready` | `0` for 5 min | a readiness check (`database`, `models`, `valkey`) fails; works also behind a Unix socket |
| `manthan_process_start_time_seconds` | changes more than twice in an hour | the server keeps restarting |
| `manthan_mail_failed_total` | any rise | sign-up and reset emails are failing |
| `manthan_audit_failures_total`, `manthan_usage_events_dropped_total` | any rise | the database is refusing writes (disk full, locked) |

The ready-made way is [Monitoring and alerts](../monitoring/): Prometheus, Alertmanager and
Grafana on the server machine (Homebrew on a Mac, docker compose on Linux), with these alerts and
more already written and tested. Two lighter ways:

- **Grafana Cloud free tier**: run Grafana Alloy (or the Prometheus agent) on the server machine,
  scrape the loopback metrics address and send them out; alert rules and email are in Grafana
  Cloud. The metrics listener stays on loopback.
- **A small script** on the server machine, run every minute by launchd or cron, that reads the
  metrics, checks the table above and pings a Healthchecks.io check (or sends nothing, so the
  check alerts) when something is wrong.

Never expose the metrics listener to the internet. If you must scrape it from another machine,
set `telemetry.metrics.token` and reach it over your tailnet, not over Funnel.

## 3. A status page

Use the status page of the uptime service you picked (UptimeRobot, Better Stack and Upptime all
have one). Put its link in the footer of your terms and on the front page, and post incidents there
by hand. A status page outside your server keeps working when the server is down; that is the
main reason to have one.

The server also has a small built-in status summary, off by default. Turn on the flag
`ops.status_page.enabled` (**Settings → Feature flags**, or
`manthan-server flags set ops.status_page.enabled true`) and anyone can read:

```bash
curl -s {public_url}/public/status
```

```json
{"object":"status","state":"operational",
 "models":[{"name":"qwen3-4b","state":"operational"}],"updated_at":1766880000}
```

- `state` is `operational`, `degraded`, `down` or `maintenance` (while `ops.maintenance.enabled`
  is on). Each model of the sign-up plan is listed by its public name with its own state.
- Put a note on it with `ops.status_page.message`, for example the latest incident
  (`"Slow answers since 10:00 while we add a GPU."`); one line, at most 200 characters. Clear it
  when the incident is over. During maintenance without a note, the maintenance message is shown.
- It says nothing internal: no failing check names, hosts, queue numbers or errors.
- Answers may be cached for 15 seconds, and each address may ask 60 times a minute.

An outside status page or a monitor can read this endpoint: for example an Uptime Kuma or
UptimeRobot keyword monitor that expects `"state":"operational"`. Remember it cannot answer when
the server itself is down, so keep the `/healthz` monitor too.

## Checklist

- [ ] Monitor on `/healthz` of the public URL, alerting by email to you.
- [ ] Monitor on `/readyz` of the public URL.
- [ ] Optional: a monitor that gets a real answer from a model.
- [ ] Metric alerts for `manthan_backend_up`, `manthan_worker_up` and the mail and audit failures
  ([Monitoring and alerts](../monitoring/) has them all).
- [ ] A status page, linked from your terms (an outside one; optionally also
  `ops.status_page.enabled`).
- [ ] Healthchecks.io (or similar) on the backup job: see [Backups](../backups/).
