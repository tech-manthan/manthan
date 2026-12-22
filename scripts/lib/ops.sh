# shellcheck shell=bash
# shellcheck disable=SC2034 # the OPS_* variables are read by the scripts that source this file
# Shared helpers for the ops scripts (scripts/expose-*.sh, deploy/*/install.sh). Source it; do not
# run it. Nothing here changes the system: these functions only read config and print.
#
# Where the server listens comes from, in this order (same precedence as the server's loader,
# docs/specs/config.md):
#   1. --port N or --bind ADDR given to the calling script
#   2. `manthan-server --config FILE config show`, when the binary is known (--bin, MANTHAN_BIN or
#      PATH): this already merges defaults, the file and MANTHAN_* env
#   3. MANTHAN_SERVER__BIND
#   4. `[server] bind = "..."` read from the config file
# There is no built-in fallback port: if none of these gives an answer, the script stops and says
# which flag to pass.

ops_log() { printf '==> %s\n' "$*"; }
ops_warn() { printf 'warn: %s\n' "$*" >&2; }
ops_die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

# Prints the command as it would be typed, each argument shell-quoted.
ops_show_cmd() {
  local out="" a
  for a in "$@"; do out+="$(printf '%q' "$a") "; done
  printf '    %s\n' "${out% }"
}

# The config file the server would read: --config, else MANTHAN_CONFIG, else ./manthan.toml.
ops_config_path() {
  if [[ -n "${1:-}" ]]; then
    printf '%s\n' "$1"
  elif [[ -n "${MANTHAN_CONFIG:-}" ]]; then
    printf '%s\n' "$MANTHAN_CONFIG"
  else
    printf '%s\n' "./manthan.toml"
  fi
}

# The manthan-server binary: the argument, else MANTHAN_BIN, else PATH. Empty if none.
ops_find_bin() {
  if [[ -n "${1:-}" ]]; then
    printf '%s\n' "$1"
  elif [[ -n "${MANTHAN_BIN:-}" ]]; then
    printf '%s\n' "$MANTHAN_BIN"
  else
    command -v manthan-server 2>/dev/null || true
  fi
}

# `[server] bind` from a TOML file, without a TOML parser: the first `bind = "..."` (or '...')
# inside the `[server]` table. Empty if absent.
ops_toml_server_bind() {
  [[ -r "$1" ]] || return 0
  awk '
    /^[[:space:]]*\[/ {
      s = $0; gsub(/[[:space:]]/, "", s); in_server = (s == "[server]"); next
    }
    in_server && /^[[:space:]]*bind[[:space:]]*=/ {
      v = $0; sub(/^[^=]*=[[:space:]]*/, "", v)
      q = substr(v, 1, 1)
      if (q == "\"" || q == "'\''") { v = substr(v, 2); sub(q ".*$", "", v); print v; exit }
    }
  ' "$1"
}

# Sets OPS_BIND (the raw value) and OPS_BIND_SOURCE.
# Arguments: port, bind, config file, binary (each may be empty).
ops_resolve_bind() {
  local port="$1" bind="$2" config="$3" bin="$4" shown
  OPS_BIND="" OPS_BIND_SOURCE=""
  if [[ -n "$port" && -n "$bind" ]]; then ops_die "give --port or --bind, not both"; fi
  if [[ -n "$port" ]]; then
    OPS_BIND="127.0.0.1:$port" OPS_BIND_SOURCE="--port"
  elif [[ -n "$bind" ]]; then
    OPS_BIND="$bind" OPS_BIND_SOURCE="--bind"
  elif [[ -n "$bin" && -x "$bin" ]] &&
    shown="$("$bin" --config "$config" config show 2>/dev/null)"; then
    OPS_BIND="$(printf '%s\n' "$shown" | sed -n 's/^server\.bind = "\(.*\)"[[:space:]]*#.*$/\1/p' | head -n 1)"
    OPS_BIND_SOURCE="$bin config show ($config)"
  fi
  if [[ -z "$OPS_BIND" && -n "${MANTHAN_SERVER__BIND:-}" ]]; then
    OPS_BIND="$MANTHAN_SERVER__BIND" OPS_BIND_SOURCE="MANTHAN_SERVER__BIND"
  fi
  if [[ -z "$OPS_BIND" ]]; then
    OPS_BIND="$(ops_toml_server_bind "$config")"
    [[ -n "$OPS_BIND" ]] && OPS_BIND_SOURCE="$config [server] bind"
  fi
  if [[ -z "$OPS_BIND" ]]; then
    ops_die "cannot tell where the server listens: no [server] bind in $config and no manthan-server binary to ask.
       Pass --port N, --bind ADDR, or --bin PATH (so 'config show' can report the default)."
  fi
}

# Checks OPS_BIND and sets OPS_KIND (tcp|unix), OPS_HOST, OPS_PORT, OPS_SOCKET.
# A relative socket path resolves against the given working directory, as the server does.
# Refuses anything that is not loopback: tunnels must reach the server on this machine only
# (ADR-0014).
ops_parse_bind() {
  local value="$OPS_BIND" workdir="$1"
  OPS_KIND="" OPS_HOST="" OPS_PORT="" OPS_SOCKET=""
  if [[ "$value" == unix:* ]]; then
    OPS_KIND=unix OPS_SOCKET="${value#unix:}"
    [[ -n "$OPS_SOCKET" ]] || ops_die "server.bind '$value' has no socket path"
    [[ "$OPS_SOCKET" == /* ]] || OPS_SOCKET="${workdir%/}/$OPS_SOCKET"
    return 0
  fi
  OPS_KIND=tcp
  if [[ "$value" =~ ^\[([0-9A-Fa-f:.]+)\]:([0-9]+)$ || "$value" =~ ^([^:]+):([0-9]+)$ ]]; then
    OPS_HOST="${BASH_REMATCH[1]}" OPS_PORT="${BASH_REMATCH[2]}"
  else
    ops_die "server.bind '$value' is not host:port or unix:<path>"
  fi
  if ((10#$OPS_PORT < 1 || 10#$OPS_PORT > 65535)); then ops_die "port $OPS_PORT is out of range"; fi
  case "$OPS_HOST" in
    127.* | localhost | ::1) ;;
    *) ops_die "server.bind '$value' is not a loopback address; a tunnel must forward to 127.0.0.1, ::1 or a Unix socket (ADR-0014)" ;;
  esac
}

# The origin URL a tunnel forwards to, e.g. http://127.0.0.1:8080 (TCP only).
ops_tcp_origin() {
  if [[ "$OPS_HOST" == *:* ]]; then
    printf 'http://[%s]:%s\n' "$OPS_HOST" "$OPS_PORT"
  else
    printf 'http://%s:%s\n' "$OPS_HOST" "$OPS_PORT"
  fi
}

# The checks a person should have done before anything is reachable from the internet
# (ARCHITECTURE-PLAN §9.4, ADR-0014).
ops_print_exposure_checklist() {
  cat <<'EOF'
Before exposing the server, confirm (ARCHITECTURE-PLAN §9.4, ADR-0014):
  - `manthan-server doctor` passes with the new public_url in the config
  - sign-up mode is invite_only (or closed) and the first admin exists
  - API keys are required, per-key limits are low, max_tokens and body size are capped
  - the server binds to loopback or a Unix socket, never 0.0.0.0
EOF
}
