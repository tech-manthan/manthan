#!/usr/bin/env bash
# Validates the monitoring setup: config syntax, alert rules and their unit tests, Alertmanager
# and blackbox configs, dashboards, and the PrometheusRule the Helm chart renders from the same
# rule file. Uses promtool, amtool and blackbox_exporter from PATH when they are installed
# (Homebrew), else the official images through Docker (containers are removed after each run).
# Needs no target files and no secrets.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
deploy="$PWD"

PROMETHEUS_IMAGE="prom/prometheus:v3.5.0"
ALERTMANAGER_IMAGE="prom/alertmanager:v0.28.1"
BLACKBOX_IMAGE="prom/blackbox-exporter:v0.27.0"

# run <binary> <image> <workdir under deploy> <args...>
run() {
  local binary="$1" image="$2" dir="$3"
  shift 3
  if command -v "$binary" >/dev/null 2>&1; then
    (cd "$deploy/$dir" && "$binary" "$@")
  elif command -v docker >/dev/null 2>&1; then
    docker run --rm --network none -v "$deploy:/srv/deploy:ro" -w "/srv/deploy/$dir" \
      --entrypoint "$binary" "$image" "$@"
  else
    echo "FAIL: neither $binary nor docker is installed" >&2
    exit 1
  fi
}

python3 monitoring/check-files.py
run promtool "$PROMETHEUS_IMAGE" monitoring/prometheus check config prometheus.yml
run promtool "$PROMETHEUS_IMAGE" monitoring/prometheus/tests test rules manthan.test.yml host.test.yml
run amtool "$ALERTMANAGER_IMAGE" monitoring/alertmanager check-config alertmanager.yml
run blackbox_exporter "$BLACKBOX_IMAGE" monitoring/blackbox --config.check --config.file=blackbox.yml

# The chart must render every alert of the shared rule file into its PrometheusRule.
if command -v helm >/dev/null 2>&1; then
  rendered="$(helm template t helm/manthan -f helm/manthan/ci/full-values.yaml \
    --show-only templates/monitoring.yaml)"
  grep -q "kind: PrometheusRule" <<<"$rendered" || {
    echo "FAIL: the chart renders no PrometheusRule" >&2
    exit 1
  }
  while read -r alert; do
    grep -q -- "- alert: $alert\$" <<<"$rendered" || {
      echo "FAIL: the chart's PrometheusRule lacks $alert" >&2
      exit 1
    }
  done < <(sed -n 's/^ *- alert: \([A-Za-z0-9]*\) *$/\1/p' helm/manthan/alerts/manthan.rules.yaml)
else
  echo "helm not installed: skipped the PrometheusRule check" >&2
fi

if command -v docker >/dev/null 2>&1; then
  (cd monitoring && MONITORING_UID=1000 MONITORING_GID=1000 docker compose config -q)
fi
echo "monitoring checks passed"
