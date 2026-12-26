#!/bin/sh
# Registers a vLLM or SGLang server with Manthan Server and keeps it registered: it registers
# with a worker token, then sends a heartbeat with the load it reads from the engine's /metrics.
# The same script as in the documentation (Administration > GPU worker), with two additions for
# containers: secrets may come from files (*_FILE), LOCAL_URL needs no Tailscale, and
# WORKER_TOKEN_INDEX picks one token out of a comma-separated list.
set -eu

from_file() { # from_file NAME: set NAME from the file named by NAME_FILE, when that is set.
  eval "f=\${$1_FILE:-}"
  if [ -n "$f" ]; then
    # shellcheck disable=SC2034 # read through eval
    v=$(tr -d '\r\n' < "$f")
    eval "$1=\$v"
  fi
}
from_file WORKER_TOKEN
# Several workers sharing one list of tokens (a Kubernetes StatefulSet): each takes the token at
# its own index, counted from 0, because every worker needs a token of its own.
if [ -n "${WORKER_TOKEN_INDEX:-}" ]; then
  WORKER_TOKEN=$(printf '%s' "$WORKER_TOKEN" | awk -v RS=',' -v n="$WORKER_TOKEN_INDEX" 'NR == n + 1 {gsub(/[ \n]/, ""); print}')
  [ -n "$WORKER_TOKEN" ] || { echo "no worker token at index $WORKER_TOKEN_INDEX: add one per worker" >&2; exit 1; }
fi

: "${SERVER_URL:?the address of Manthan Server}" "${WORKER_TOKEN:?or WORKER_TOKEN_FILE}" "${WORKER_NAME:?}"
: "${WORKER_URL:?the address the server uses to reach this engine, ending in /v1}" "${MODELS:?}"
ENGINE="${ENGINE:-vllm}"            # vllm or sglang
if [ -z "${LOCAL_URL:-}" ]; then
  if command -v tailscale >/dev/null 2>&1 && tailscale ip -4 >/dev/null 2>&1; then
    LOCAL_URL="http://$(tailscale ip -4):${ENGINE_PORT:-8000}"
  else
    LOCAL_URL="http://127.0.0.1:${ENGINE_PORT:-8000}"
  fi
fi
LORAS="${LORAS:-}"                  # LoRA adapter names, comma separated

list() { printf '%s' "$1" | awk -v RS=',' 'BEGIN{printf "["} {gsub(/^[ \n]+|[ \n]+$/,"")} length {printf "%s\"%s\"", (n++ ? "," : ""), $0} END{printf "]"}'; }
metric() { printf '%s\n' "$METRICS" | awk -v name="$1" 'index($0, name) == 1 {sum += $NF} END {printf "%g", sum}'; }

while :; do
  ANSWER=$(curl -fsS -X POST "$SERVER_URL/internal/workers/register" \
    -H "Authorization: Bearer $WORKER_TOKEN" -H 'Content-Type: application/json' \
    -d "{\"name\":\"$WORKER_NAME\",\"engine\":\"$ENGINE\",\"base_url\":\"$WORKER_URL\",\"models\":$(list "$MODELS")}") \
    || { echo "registration failed, trying again in 10 s" >&2; sleep 10; continue; }
  ID=$(printf '%s' "$ANSWER" | sed -n 's/.*"worker_id":"\([^"]*\)".*/\1/p')
  EVERY=$(printf '%s' "$ANSWER" | sed -n 's/.*"heartbeat_interval_secs":\([0-9]*\).*/\1/p')
  echo "registered as $ID, heartbeat every ${EVERY:-10} s"
  while :; do
    sleep "${EVERY:-10}"
    METRICS=$(curl -fsS "$LOCAL_URL/metrics" 2>/dev/null || true)
    if [ "$ENGINE" = sglang ]; then
      RUN=$(metric 'sglang:num_running_reqs'); WAIT=$(metric 'sglang:num_queue_reqs'); KV=$(metric 'sglang:token_usage')
    else
      RUN=$(metric 'vllm:num_requests_running'); WAIT=$(metric 'vllm:num_requests_waiting'); KV=$(metric 'vllm:kv_cache_usage_perc')
    fi
    STATUS=ready
    curl -fsS "$LOCAL_URL/health" >/dev/null 2>&1 || STATUS=down
    BODY="{\"worker_id\":\"$ID\",\"status\":\"$STATUS\",\"models\":$(list "$MODELS"),\"active\":${RUN%.*},\"queued\":${WAIT%.*},\"kv_cache_usage\":$KV,\"loras\":$(list "$LORAS")}"
    CODE=$(curl -s -o /dev/null -w '%{http_code}' -X POST "$SERVER_URL/internal/workers/heartbeat" \
      -H "Authorization: Bearer $WORKER_TOKEN" -H 'Content-Type: application/json' -d "$BODY")
    [ "$CODE" = 204 ] || { echo "heartbeat answered $CODE, registering again" >&2; break; }
  done
done
