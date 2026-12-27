---
title: Monitoring and alerts
description: A ready-to-run Prometheus, Alertmanager and Grafana setup for one Manthan Server, on a Mac with Homebrew or on Linux with docker compose, with tested alert rules and how to check that alerts arrive.
sidebar:
  order: 28
---

Set this up **before you open sign-up** to the public. It watches the server from its own
metrics and from its public URL, and sends you an email (and, for critical alerts, a webhook
message) when something breaks or someone is attacking sign-in or sign-up.

Everything is in the folder `deploy/monitoring` of the source repository. The server alert rules
and the main dashboard are the same files the Helm chart uses, so both setups stay in step.

This page is the metrics side. You still want **one check from outside your network** and a
**status page**: see [Uptime checks and a status page](../uptime-and-status/) and the last
section below. When an alert fires, the [incident runbook](../incidents/) says what to do.

## What runs where

Every part listens on `127.0.0.1` only. Nothing here is reachable from the internet, and none
of it may be put behind Funnel or a tunnel.

| Part | Address | Does |
|---|---|---|
| Prometheus | `127.0.0.1:9090` | scrapes the metrics, evaluates the alert rules |
| Alertmanager | `127.0.0.1:9093` | groups alerts and sends email and webhook messages |
| Blackbox exporter | `127.0.0.1:9115` | fetches `{public_url}/healthz` and `{public_url}/readyz`, reads the TLS certificate |
| Node exporter | `127.0.0.1:9100` | disk, memory and CPU of the machine |
| Grafana | `127.0.0.1:3000` | dashboards **Manthan Server** and **Manthan host and public URL** |
| Manthan metrics listener | your `telemetry.metrics.bind` (default `127.0.0.1:9464`) | `GET /metrics` |

Files:

| File | What it is |
|---|---|
| `deploy/helm/manthan/alerts/manthan.rules.yaml` | alert rules from the server's own metrics (shared with the Helm chart) |
| `deploy/monitoring/prometheus/rules/host.rules.yml` | alert rules for the public URL, the certificate, the disk and the monitoring itself |
| `deploy/monitoring/prometheus/prometheus.yml` | Prometheus config; paths are relative to it |
| `deploy/monitoring/prometheus/targets/*.yml.example` | the addresses you fill in |
| `deploy/monitoring/prometheus/tests/*.test.yml` | unit tests for every alert rule |
| `deploy/monitoring/alertmanager/alertmanager.yml` | where alerts go |
| `deploy/monitoring/blackbox/blackbox.yml` | how the public URL is checked |
| `deploy/monitoring/grafana/` | data source, dashboard provisioning and the host dashboard |
| `deploy/monitoring/compose.yaml` | docker compose for Linux |
| `deploy/monitoring/macos/launch-agent.sh` | makes launchd agents for the two tools Homebrew does not package |
| `deploy/monitoring/secrets/` | your secret files (git-ignored) |
| `deploy/monitoring/check.sh` | validates all of the above |

## Step 1: fill in the addresses and secrets

Work in your checkout of the source repository. Your copies of the target files and the secrets
are git-ignored.

1. Find the metrics address: the value of `telemetry.metrics.bind` in your `manthan.toml`
   (default `127.0.0.1:9464`). Check that it answers:

   ```bash
   curl -s http://127.0.0.1:9464/metrics | grep -c '^manthan_'
   ```

   A number above zero is good. If you set `telemetry.metrics.token`, add
   `-H "Authorization: Bearer $(cat <token file>)"`.

2. Copy the target files and put your values in. Replace `127.0.0.1:9464` with your metrics
   address and `https://your-server.example` with your `exposure.public_url` (no trailing
   slash):

   ```bash
   cd deploy/monitoring
   METRICS=127.0.0.1:9464
   PUBLIC_URL=https://your-server.example
   sed "s#METRICS_LISTENER_ADDRESS#$METRICS#" prometheus/targets/manthan.yml.example > prometheus/targets/manthan.yml
   sed "s#PUBLIC_URL#$PUBLIC_URL#" prometheus/targets/public.yml.example > prometheus/targets/public.yml
   ```

3. Only if you set `telemetry.metrics.token`: write the token to `secrets/metrics-token` and
   remove the `#` marks in front of the three `authorization` lines in
   `prometheus/prometheus.yml`:

   ```bash
   (umask 077; printf '%s' '<the token>' > secrets/metrics-token)
   ```

4. Pick where alerts go. Edit `alertmanager/alertmanager.yml`:
   - `smtp_smarthost`, `smtp_from`, `smtp_auth_username`: the mail account that sends the
     alerts. Any SMTP provider works; the one you set up in
     [Send email from your own domain](../own-domain-email/) is fine, or a separate mailbox so
     alerts still arrive when the server's mail is the thing that broke.
   - every `to: "you@example.com"`: where you want to read them.
   - Write the SMTP password and the webhook address to files:

   ```bash
   (umask 077; printf '%s' '<smtp password>' > secrets/smtp-password)
   (umask 077; printf '%s' 'https://ntfy.sh/<a long random topic>' > secrets/webhook-url)
   ```

   The webhook gets Alertmanager's JSON message. Services that take any POST body (ntfy, a
   Healthchecks.io-style endpoint, your own small receiver) work directly; Slack, Discord and
   Teams need their own receiver type in `alertmanager.yml` (see the Alertmanager docs) or a
   bridge. Without a webhook, delete the `webhook_configs` block and route `email-and-webhook`
   to email only.

5. Validate everything (uses the tools from Step 2, or Docker if they are missing):

   ```bash
   cd ..   # back to deploy/
   monitoring/check.sh
   ```

   It ends with `monitoring checks passed`.

## Step 2, option A: a Mac with Homebrew

Prometheus, Grafana and the node exporter are Homebrew formulae and run as `brew services`.
Alertmanager and the blackbox exporter are not in Homebrew; you download the official builds and
run them as launchd agents. Nothing here needs `sudo`.

Set two shell variables first and keep the terminal open for the whole section. The path of
your checkout must not contain spaces (the Homebrew service wrappers split on them).

```bash
MON="$(cd deploy/monitoring && pwd)"
TOOLS="$HOME/.local/manthan-monitoring"
mkdir -p "$TOOLS/bin" "$TOOLS/alertmanager"
```

### Prometheus

```bash
brew install prometheus
cat > "$(brew --prefix)/etc/prometheus.args" <<EOF
--config.file $MON/prometheus/prometheus.yml
--web.listen-address=127.0.0.1:9090
--storage.tsdb.path $(brew --prefix)/var/prometheus
--storage.tsdb.retention.time=30d
EOF
brew services start prometheus
```

### Node exporter

```bash
brew install node_exporter
echo "--web.listen-address=127.0.0.1:9100" > "$(brew --prefix)/etc/node_exporter.args"
brew services start node_exporter
```

### Alertmanager and the blackbox exporter

Download the darwin-arm64 builds from the Prometheus project's GitHub releases and check them
against the published checksums (use `darwin-amd64` on an Intel Mac):

```bash
cd "$(mktemp -d)"
get() {  # get <repo> <name> <version>
  base="https://github.com/prometheus/$1/releases/download/v$3"
  file="$2-$3.darwin-arm64.tar.gz"
  curl -fsSLO "$base/$file" && curl -fsSLO "$base/sha256sums.txt"
  grep " $file\$" sha256sums.txt | shasum -a 256 -c - && tar xzf "$file"
}
get alertmanager alertmanager 0.28.1
install -m 755 alertmanager-0.28.1.darwin-arm64/alertmanager alertmanager-0.28.1.darwin-arm64/amtool "$TOOLS/bin/"
get blackbox_exporter blackbox_exporter 0.27.0
install -m 755 blackbox_exporter-0.27.0.darwin-arm64/blackbox_exporter "$TOOLS/bin/"
cd -
```

Each `shasum` line must say `OK`. Then make the two launchd agents and start them:

```bash
"$MON/macos/launch-agent.sh" --write alertmanager -- "$TOOLS/bin/alertmanager" \
  --config.file="$MON/alertmanager/alertmanager.yml" \
  --storage.path="$TOOLS/alertmanager" \
  --web.listen-address=127.0.0.1:9093 --cluster.listen-address=
"$MON/macos/launch-agent.sh" --write blackbox -- "$TOOLS/bin/blackbox_exporter" \
  --config.file="$MON/blackbox/blackbox.yml" \
  --web.listen-address=127.0.0.1:9115
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/local.manthan.monitoring.alertmanager.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/local.manthan.monitoring.blackbox.plist
```

Without `--write` the script only prints the agent, so you can read it first. Logs go to
`~/Library/Logs/manthan-monitoring/`.

Add `$TOOLS/bin` to your `PATH` so `amtool` (and `monitoring/check.sh`) can find it:
`export PATH="$HOME/.local/manthan-monitoring/bin:$PATH"`.

### Grafana

```bash
brew install grafana
PROV="$TOOLS/grafana-provisioning"
mkdir -p "$PROV"
cp -R "$MON/grafana/provisioning/." "$PROV/"
sed -i '' "s#/srv/deploy#$(cd "$MON/.." && pwd)#" "$PROV/dashboards/manthan.yml"
sed -i '' "s#^;*provisioning = .*#provisioning = $PROV#" "$(brew --prefix)/etc/grafana/grafana.ini"
grep -n '^provisioning' "$(brew --prefix)/etc/grafana/grafana.ini"
brew services start grafana
```

The `grep` must print your `$PROV` path. Open `http://127.0.0.1:3000`, sign in as `admin` with
password `admin`, and set a new password when asked. The dashboards are in the folder
**Manthan**.

### Stop or remove (Mac)

```bash
brew services stop prometheus node_exporter grafana
launchctl bootout gui/$(id -u)/local.manthan.monitoring.alertmanager
launchctl bootout gui/$(id -u)/local.manthan.monitoring.blackbox
rm ~/Library/LaunchAgents/local.manthan.monitoring.{alertmanager,blackbox}.plist
```

## Step 2, option B: Linux with docker compose

Docker runs only the monitoring tools here; Manthan Server itself and its models run natively.
All containers use the host network and listen on `127.0.0.1`, so Prometheus reaches the
loopback metrics listener. (This does not work on macOS, where Docker has no host network: use
option A there.)

```bash
cd deploy/monitoring
mkdir -p data/prometheus data/alertmanager data/grafana
(umask 077; openssl rand -base64 24 > secrets/grafana-admin)
export MONITORING_UID="$(id -u)" MONITORING_GID="$(id -g)"
docker compose up -d
docker compose ps
```

All five services should be `running`. The Grafana password for `admin` is in
`secrets/grafana-admin`. To read Grafana from your laptop, use an SSH tunnel
(`ssh -L 3000:127.0.0.1:3000 <server>`), never a public port.

Stop with `docker compose down`; the data stays in `data/`.

## Step 3: check that it works

1. Every target is up:

   ```bash
   curl -s http://127.0.0.1:9090/api/v1/targets | python3 -c 'import json,sys; [print(t["labels"]["job"], t["health"], t["lastError"]) for t in json.load(sys.stdin)["data"]["activeTargets"]]'
   ```

   Each line should say `up`. `manthan down` with `connection refused`: the address in
   `targets/manthan.yml` is wrong or the server is not running. `401`: the metrics token is
   missing (Step 1.3). `blackbox-readyz down`: open the probe page
   `http://127.0.0.1:9115/` and read the last probe log.

2. The rules are loaded: `curl -s http://127.0.0.1:9090/api/v1/rules | grep -o '"name":"Manthan[A-Za-z]*"' | sort -u`
   lists the alert names.

3. No alert fires on a healthy server: `curl -s http://127.0.0.1:9090/api/v1/alerts` shows
   `"alerts":[]` (pending alerts on the first minutes after a start are normal).

## Step 4: make sure an alert reaches you

Do both tests once, and again after you change mail or the webhook.

**A test alert straight to Alertmanager** (checks mail and the webhook, needs nothing else):

```bash
amtool alert add ManthanTestAlert severity=critical \
  --annotation=summary="Test alert, please ignore" \
  --alertmanager.url=http://127.0.0.1:9093
```

On Linux without `amtool` installed, run it from the image:
`docker run --rm --network host --entrypoint amtool prom/alertmanager:v0.28.1 alert add ...`
with the same arguments. Within a minute you get one email and one webhook message. Nothing
arrives: read the Alertmanager log (Mac: `~/Library/Logs/manthan-monitoring/alertmanager.err.log`;
Linux: `docker compose logs alertmanager`); a wrong SMTP password shows as `535` or
`authentication failed`. The test alert clears itself after `resolve_timeout` (5 minutes).

**The whole chain, from a missing server** (checks Prometheus, the rules and routing). Do this on
a test setup or in a quiet moment, never by stopping a server people are using. The easy way is
to point Prometheus at an address where nothing listens, so the real server keeps running:

```bash
cp prometheus/targets/manthan.yml /tmp/manthan.yml.bak
sed -i.tmp 's#- ".*"#- "127.0.0.1:9"#' prometheus/targets/manthan.yml && rm prometheus/targets/manthan.yml.tmp
# wait about 3 minutes: ManthanDown goes pending, then firing, and you get an email
curl -s http://127.0.0.1:9090/api/v1/alerts | grep -o '"alertname":"ManthanDown"[^}]*'
cp /tmp/manthan.yml.bak prometheus/targets/manthan.yml
# within a few minutes you get the "resolved" email
```

## The alerts

Thresholds are starting points for one small server. Change them in the rule files, then run
`monitoring/check.sh`: the unit tests use the same numbers, so update the test series with them.
`severity: critical` goes to email and the webhook; `warning` to email only.

From the server's metrics (`manthan.rules.yaml`, also used by the Helm chart):

| Alert | Fires when | First thing to do |
|---|---|---|
| `ManthanDown` | the metrics listener cannot be scraped for 2 min | [Server down](../incidents/#server-down) |
| `ManthanMetricsMissing` | there is no target with `job="manthan"` for 10 min | fix `targets/manthan.yml` or the ServiceMonitor |
| `ManthanNoModelReady` | every model reports `manthan_backend_up` 0 for 5 min | load a model; `/readyz` is 503 meanwhile |
| `ManthanModelError` | a model is in the `error` state for 2 min (`manthan_backend_state`) | [A model crashed](../incidents/#a-model-crashed-or-will-not-load) |
| `ManthanModelRestarting` | more than 3 sidecar restarts in 10 min | read the sidecar log; often memory |
| `ManthanNotReady` | a readiness check (`manthan_ready{check}`: `database`, `models`, `valkey`) fails for 5 min | the check names the part; `doctor` runs the same checks |
| `ManthanRestarting` | the process started more than twice in an hour (`manthan_process_start_time_seconds`) | read the service log for why it stopped (often memory) |
| `ManthanWorkerDown` | a GPU worker reports `manthan_worker_up` 0 for 2 min | [GPU worker down](../incidents/#gpu-worker-down) |
| `ManthanHigh5xxRate` | more than 5% of answers are 5xx for 10 min (and more than about 6 per 5 min) | read the server log for the error |
| `ManthanSlowFirstToken` | p95 time to first token above 15 s for 10 min | more load than capacity, or a model offloaded to CPU |
| `ManthanSlowApi` | p95 of sign-in, account and admin routes above 2 s for 10 min | database or disk; run `doctor` |
| `ManthanQueueBacklog` | more than 10 requests waiting for one model for 5 min | add capacity or lower the plans' limits |
| `ManthanRequestsRejected` | more than 20 model requests rejected in 10 min | full queue or quotas; check **Usage** |
| `ManthanRateLimitSpike` | more than one 429 per second with one code for 10 min | find the user in **Usage and audit** |
| `ManthanAuthFailureSpike` | more than one refused API key or token per second for 10 min | a broken client or key guessing |
| `ManthanLoginFailureSpike` | more than 50 sign-ins refused for a wrong password, code, token or CAPTCHA in 10 min, any method (`manthan_login_failures_total`) | [An abusive user](../incidents/#an-abusive-user); consider a CAPTCHA |
| `ManthanLoginLockouts` | more than 10 sign-in lockouts (`too_many_attempts`) in 10 min | as above |
| `ManthanSignupSpike` | more than 30 self-made accounts (open, invite, waitlist, SSO; not admin or SCIM) in an hour (`manthan_signups_total`) | with open sign-up, possibly bots: switch to `invite_only` or add a CAPTCHA |
| `ManthanSignupFailureSpike` | more than 100 refused sign-ups in an hour | someone is trying hard; same as above |
| `ManthanCaptchaFailureSpike` | more than 100 CAPTCHA checks failed or without a token in an hour | a bot at the forms; keep the CAPTCHA on, consider `invite_only` |
| `ManthanCaptchaUnavailable` | a CAPTCHA check could not reach the provider in 10 min | sign-ups are refused meanwhile: check `auth.turnstile` and the network |
| `ManthanWorkerTokenFailures` | more than 20 refused calls to `/internal/workers` with one reason (`invalid`, `network`, `locked`) in 10 min | the log lines name the addresses; see `cluster.workers.allowed_networks` in [GPU workers](../workers/) |
| `ManthanAbuseReports` | more than 5 abuse reports in an hour | [Abuse reports](../abuse-reports/) |
| `ManthanModerationUnavailable` | a moderation check could not reach the endpoint in 10 min | [Moderation](../moderation/) |
| `ManthanMailFailing` | any mail given up on in 15 min (`manthan_mail_failed_total`, by reason) | [Email](../email/): password, TLS or the provider |
| `ManthanAuditWritesFailing` | any audit entry not stored in 10 min | [Disk full](../incidents/#disk-full) or a locked database |
| `ManthanUsageEventsDropped` | any usage event not stored in 10 min | as above |

From the machine and the public URL (`host.rules.yml`, single server only):

| Alert | Fires when | First thing to do |
|---|---|---|
| `ManthanPublicUrlDown` | `{public_url}/healthz` fails for 3 min | [Tunnel down](../incidents/#tunnel-down-tailscale-funnel) |
| `ManthanReadyzFailing` | `{public_url}/readyz` is not `200 ready` for 3 min | `curl {public_url}/readyz` names the failing check |
| `ManthanCertificateExpiring` | the certificate expires in less than 10 days | renewal of the tunnel's certificate is stuck |
| `HostDiskAlmostFull` | less than 10% free on a disk for 10 min | [Disk full](../incidents/#disk-full) |
| `HostDiskFillingUp` | the disk will be full within 24 h at the current rate | find what grows (logs, backups, models) |
| `MonitoringTargetDown` | node exporter, Alertmanager or blackbox exporter down for 5 min | restart it; some alerts cannot fire meanwhile |
| `AlertNotificationsFailing` | Alertmanager could not send a message in 15 min | SMTP password or webhook address in `secrets/` |

The public URL checks run from your own machine, so they see the tunnel and TLS but not your
internet connection or the machine being off. That is what the outside check is for.

### Sign-in, sign-up and readiness metrics

- `manthan_login_failures_total{method,reason}`: refused sign-ins. `method` is `password`,
  `totp`, `passkey`, `email_code`, `magic_link`, `ldap` or `sso` (OIDC, OAuth and SAML
  callbacks); `reason` is `invalid_credentials`, `invalid_token`, `captcha`, `rate_limited`,
  `disabled`, `not_allowed`, `provider_unavailable`, `bad_request`, `server_error` or `other`.
- `manthan_signups_total{method}`: new accounts by `open`, `invite`, `waitlist`, `sso`, `scim`,
  `admin` or `cli`.
- `manthan_captcha_checks_total{result}`: `passed`, `failed`, `missing` or `unavailable`.
- `manthan_ready{check}`: `1` while the readiness check passes, refreshed every 15 seconds, so
  readiness is alerted on the metrics listener also when the server listens on a Unix socket.
- `manthan_build_info{version}` and `manthan_process_start_time_seconds`: mark upgrades and
  restarts on the dashboards.
- `manthan_worker_auth_failures_total{reason}`: refused calls to the worker routes.

No label holds an email, an id, an address or a provider name. `ManthanSignupFailureSpike` still
counts refused answers of `/auth/signup`; `ManthanReadyzFailing` checks `/readyz` through the public
URL, which also covers the tunnel.
A dedicated sign-in failure counter, a CAPTCHA counter and a readiness gauge are planned.

## An outside check and a status page

Monitoring that runs on the server cannot tell you the server is off. Add one free outside
monitor (UptimeRobot, Better Stack, Upptime or Uptime Kuma on another machine; details and limits
in [Uptime checks and a status page](../uptime-and-status/)):

1. Create an HTTP monitor for `{public_url}/readyz`, every 5 minutes, expecting status `200` and
   the keyword `ready`.
2. Alert after 2 failures, by email to an address you read on your phone.
3. Test it once: add a second monitor for `{public_url}/readyz-not-there` (it answers 404),
   wait until it alerts you, then delete it.

Use the same provider's status page for your users, as described in
[Uptime checks and a status page](../uptime-and-status/#3-a-status-page).

## On Kubernetes

The Helm chart ships the same rules and dashboard. Set:

```yaml
metrics:
  enabled: true
  serviceMonitor: { enabled: true, labels: { release: kube-prometheus-stack } }
  prometheusRule: { enabled: true, labels: { release: kube-prometheus-stack } }
  grafanaDashboard: { enabled: true }
```

The ServiceMonitor sets `job="manthan"` so the rules match. The public URL, certificate and disk
rules of the single-server setup are not part of the chart; use the blackbox and node exporter
rules of your cluster's monitoring stack. Routing of alerts is your Alertmanager's
configuration.

## Licences

Prometheus, Alertmanager, the exporters (Apache-2.0) and Grafana (AGPL-3.0) run as separate
programs next to Manthan Server; nothing of them is built into Manthan.

## Checklist before opening sign-up

- [ ] `monitoring/check.sh` passes.
- [ ] All targets `up` (Step 3).
- [ ] A test alert arrived by email and webhook (Step 4).
- [ ] `ManthanDown` fired and resolved in a test (Step 4).
- [ ] An outside monitor on `{public_url}/readyz` alerts your phone.
- [ ] A status page, linked from your terms.
