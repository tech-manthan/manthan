#!/bin/sh
# Starts the inference engine (vLLM or SGLang) and the registration script side by side, and
# stops the container when either of them stops, so the orchestrator restarts it.
#
# Settings (environment):
#   ENGINE            vllm (default) or sglang
#   MODEL             Hugging Face repo id or a path inside the container (required)
#   SERVED_MODEL_NAME the model's name in Manthan Server (default: the first of MODELS)
#   ENGINE_PORT       port the engine listens on (default 8000)
#   ENGINE_HOST       address it listens on (default 0.0.0.0, the container's network)
#   ENGINE_KEY_FILE   file with the engine key (cluster.workers.engine_key on the server);
#                     ENGINE_KEY works too but is visible in the environment
#   ENGINE_ARGS       extra engine arguments, split on spaces (no quoting)
#   REGISTER          1 (default) runs manthan-worker; 0 runs only the engine (fixed url models)
# plus the settings of manthan-worker (SERVER_URL, WORKER_TOKEN_FILE, WORKER_NAME, WORKER_URL,
# MODELS, LORAS).
set -eu

ENGINE="${ENGINE:-vllm}"
ENGINE_PORT="${ENGINE_PORT:-8000}"
ENGINE_HOST="${ENGINE_HOST:-0.0.0.0}"
: "${MODEL:?set MODEL to a Hugging Face repo id or a path}"
SERVED_MODEL_NAME="${SERVED_MODEL_NAME:-${MODELS%%,*}}"
: "${SERVED_MODEL_NAME:?set SERVED_MODEL_NAME or MODELS}"
export ENGINE ENGINE_PORT

if [ -n "${ENGINE_KEY_FILE:-}" ]; then
  ENGINE_KEY=$(tr -d '\r\n' < "$ENGINE_KEY_FILE")
fi
: "${ENGINE_KEY:?set ENGINE_KEY_FILE: the engine must not run without a key}"

# shellcheck disable=SC2086 # ENGINE_ARGS is split on purpose
case "$ENGINE" in
  vllm)
    VLLM_API_KEY="$ENGINE_KEY"; export VLLM_API_KEY   # read by vLLM, not on the command line
    unset ENGINE_KEY
    vllm serve "$MODEL" --served-model-name "$SERVED_MODEL_NAME" \
      --host "$ENGINE_HOST" --port "$ENGINE_PORT" ${ENGINE_ARGS:-} &
    ;;
  sglang)
    # The key goes into a private config file, never on the command line.
    umask 077
    cfg=$(mktemp)
    printf 'api-key: "%s"\n' "$ENGINE_KEY" > "$cfg"
    unset ENGINE_KEY
    python3 -m sglang.launch_server --config "$cfg" --model-path "$MODEL" \
      --served-model-name "$SERVED_MODEL_NAME" --host "$ENGINE_HOST" --port "$ENGINE_PORT" \
      ${ENGINE_ARGS:-} &
    ;;
  *) echo "ENGINE must be vllm or sglang, not $ENGINE" >&2; exit 2 ;;
esac
engine_pid=$!

worker_pid=
if [ "${REGISTER:-1}" = 1 ]; then
  # Register only once the engine answers, so the server never routes to a loading engine.
  until curl -fsS -o /dev/null "http://127.0.0.1:$ENGINE_PORT/health"; do
    kill -0 "$engine_pid" 2>/dev/null || { wait "$engine_pid" || exit $?; exit 1; }
    sleep 5
  done
  /usr/local/bin/manthan-worker &
  worker_pid=$!
fi

stop() { kill -TERM "$engine_pid" $worker_pid 2>/dev/null || true; }
trap stop TERM INT

# Wait for the first of the two to end, then stop the other.
while kill -0 "$engine_pid" 2>/dev/null && { [ -z "$worker_pid" ] || kill -0 "$worker_pid" 2>/dev/null; }; do
  sleep 2
done
stop
wait "$engine_pid" 2>/dev/null || true
exit 1
