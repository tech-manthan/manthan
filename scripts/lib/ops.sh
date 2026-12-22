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

# What the configuration says about server.bind. Sets CFG_BIND and CFG_SOURCE (both empty when
# no source knows). Arguments: config file, binary (may be empty).
# When the binary is there, `config show` is authoritative: if it fails, or prints no
# server.bind line this script can read, that is an error, not a reason to guess.
ops_configured_bind() {
  local config="$1" bin="$2" shown err
  CFG_BIND="" CFG_SOURCE=""
  if [[ -n "$bin" && -x "$bin" ]]; then
    err="$(mktemp)"
    if ! shown="$("$bin" --config "$config" config show 2>"$err")"; then
      local msg
      msg="$(head -n 5 "$err")"
      rm -f "$err"
      ops_die "'$bin --config $config config show' failed: $msg"
    fi
    rm -f "$err"
    # Format (1.F, crates/manthan-server/src/commands.rs): `server.bind = "<value>"  # <source>`.
    CFG_BIND="$(printf '%s\n' "$shown" | sed -n 's/^server\.bind = "\([^"\\]*\)"  # .*$/\1/p' | head -n 1)"
    [[ -n "$CFG_BIND" ]] ||
      ops_die "'$bin config show' printed no server.bind line in the expected form (server.bind = \"...\"  # source)"
    CFG_SOURCE="$bin config show ($config)"
    return 0
  fi
  if [[ -n "${MANTHAN_SERVER__BIND:-}" ]]; then
    CFG_BIND="$MANTHAN_SERVER__BIND" CFG_SOURCE="MANTHAN_SERVER__BIND"
    return 0
  fi
  CFG_BIND="$(ops_toml_server_bind "$config")"
  [[ -z "$CFG_BIND" ]] || CFG_SOURCE="$config [server] bind"
}

# Sets OPS_BIND (the raw value) and OPS_BIND_SOURCE.
# Arguments: port, bind, config file, binary (each may be empty).
# --port/--bind name the target explicitly, but when the configuration is readable they must
# agree with it: a tunnel pointed at a port the server does not own would expose whatever
# listens there.
ops_resolve_bind() {
  local port="$1" bind="$2" config="$3" bin="$4" explicit="" how=""
  OPS_BIND="" OPS_BIND_SOURCE=""
  if [[ -n "$port" && -n "$bind" ]]; then ops_die "give --port or --bind, not both"; fi
  if [[ -n "$port" ]]; then
    [[ "$port" =~ ^[0-9]{1,5}$ ]] || ops_die "--port must be a number"
    explicit="127.0.0.1:$port" how="--port"
  elif [[ -n "$bind" ]]; then
    explicit="$bind" how="--bind"
  fi
  ops_configured_bind "$config" "$bin"
  if [[ -z "$explicit" ]]; then
    [[ -n "$CFG_BIND" ]] || ops_die "cannot tell where the server listens: no [server] bind in $config and no manthan-server binary to ask.
       Pass --bind ADDR (or --port N), or --bin PATH (so 'config show' can report the default)."
    OPS_BIND="$CFG_BIND" OPS_BIND_SOURCE="$CFG_SOURCE"
    return 0
  fi
  if [[ -z "$CFG_BIND" ]]; then
    ops_warn "$how could not be checked against the configuration (no binary, env or [server] bind in $config)"
  elif [[ -n "$port" ]]; then
    local cfg_port=""
    [[ "$CFG_BIND" =~ :([0-9]{1,5})$ && "$CFG_BIND" != unix:* ]] && cfg_port="${BASH_REMATCH[1]}"
    [[ "$cfg_port" == "$port" ]] ||
      ops_die "--port $port does not match server.bind '$CFG_BIND' (from $CFG_SOURCE)"
    explicit="$CFG_BIND"
  elif [[ "$bind" != "$CFG_BIND" ]]; then
    ops_die "--bind '$bind' does not match server.bind '$CFG_BIND' (from $CFG_SOURCE)"
  fi
  OPS_BIND="$explicit" OPS_BIND_SOURCE="$how"
}

# Checks OPS_BIND and sets OPS_KIND (tcp|unix), OPS_HOST, OPS_PORT, OPS_SOCKET.
# Accepted: unix:<path>, or 127.D.D.D, [::1] or localhost with a port 1-65535. Nothing else,
# so a value can never smuggle another host into a tunnel target (ADR-0014).
# A relative socket path resolves against the given working directory, as the server does.
ops_parse_bind() {
  local value="$OPS_BIND" workdir="$1"
  OPS_KIND="" OPS_HOST="" OPS_PORT="" OPS_SOCKET=""
  if [[ "$value" == unix:* ]]; then
    OPS_KIND=unix OPS_SOCKET="${value#unix:}"
    [[ -n "$OPS_SOCKET" ]] || ops_die "server.bind '$value' has no socket path"
    [[ "$OPS_SOCKET" =~ ^[A-Za-z0-9._/+-]+$ ]] ||
      ops_die "server.bind '$value': the socket path may only use letters, digits and . _ / + -"
    [[ "$OPS_SOCKET" == /* ]] || OPS_SOCKET="${workdir%/}/$OPS_SOCKET"
    return 0
  fi
  OPS_KIND=tcp
  if [[ "$value" =~ ^(127)\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3}):([0-9]{1,5})$ ]]; then
    local o
    for o in "${BASH_REMATCH[@]:2:3}"; do
      ((10#$o <= 255)) || ops_die "server.bind '$value' is not an IPv4 address"
    done
    OPS_HOST="127.$((10#${BASH_REMATCH[2]})).$((10#${BASH_REMATCH[3]})).$((10#${BASH_REMATCH[4]}))"
    OPS_PORT="${BASH_REMATCH[5]}"
  elif [[ "$value" =~ ^(\[::1\]|localhost):([0-9]{1,5})$ ]]; then
    OPS_HOST="${BASH_REMATCH[1]}" OPS_PORT="${BASH_REMATCH[2]}"
  else
    ops_die "server.bind '$value' is not unix:<path> or a loopback address (127.x.x.x, [::1], localhost) with a port (ADR-0014)"
  fi
  OPS_PORT="$((10#$OPS_PORT))"
  ((OPS_PORT >= 1 && OPS_PORT <= 65535)) || ops_die "port $OPS_PORT is out of range"
}

# The origin URL a tunnel forwards to, e.g. http://127.0.0.1:8080 (TCP only).
ops_tcp_origin() { printf 'http://%s:%s\n' "$OPS_HOST" "$OPS_PORT"; }

# Prints the comment block at the top of a script (after the shebang) as its --help.
ops_help() { awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$1"; }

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
