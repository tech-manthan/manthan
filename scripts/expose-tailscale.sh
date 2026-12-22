#!/usr/bin/env bash
# Manthan: expose the server through Tailscale Funnel (ADR-0014). macOS and Linux.
#
# DRY RUN BY DEFAULT. Without --yes-expose-publicly it only checks and prints what it would run.
# Enabling Funnel makes the server reachable by anyone on the internet: do it only after the
# checklist it prints, and only with the owner's approval.
#
# Usage:
#   scripts/expose-tailscale.sh [target] [options]               dry run: checks + plan
#   scripts/expose-tailscale.sh [target] --yes-expose-publicly   enable Funnel (runs in background)
#   scripts/expose-tailscale.sh [target] --off [--apply]         turn Funnel off (dry run without --apply)
#   scripts/expose-tailscale.sh --status                         show `tailscale funnel status`
# Target (where the server listens; see scripts/lib/ops.sh):
#   --config FILE [--bin PATH] [--workdir DIR]   read server.bind (config show, env, or the file)
#   --bind ADDR | --port N                       name it; must match the config when that is readable
# Options:
#   --https-port P   public Funnel port: 443, 8443 or 10000 (default: Tailscale's own default)
#   -h, --help
# Env: TAILSCALE overrides the tailscale binary.
set -euo pipefail
# shellcheck source=scripts/lib/ops.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/ops.sh"

port="" bind="" config="" bin="" workdir="$PWD" https_port=""
mode=enable yes=0 apply=0
need_value() { [[ $# -ge 2 && -n "$2" ]] || ops_die "$1 needs a value"; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --port) need_value "$@"; port="$2"; shift 2 ;;
    --bind) need_value "$@"; bind="$2"; shift 2 ;;
    --config) need_value "$@"; config="$2"; shift 2 ;;
    --bin) need_value "$@"; bin="$2"; shift 2 ;;
    --workdir) need_value "$@"; workdir="$2"; shift 2 ;;
    --https-port) need_value "$@"; https_port="$2"; shift 2 ;;
    --yes-expose-publicly) yes=1; shift ;;
    --off) mode=off; shift ;;
    --apply) apply=1; shift ;;
    --status) mode=status; shift ;;
    -h | --help) ops_help "$0"; exit 0 ;;
    *) ops_die "unknown argument: $1 (try --help)" ;;
  esac
done
if [[ -n "$port" && ! "$port" =~ ^[0-9]+$ ]]; then ops_die "--port must be a number"; fi
case "$https_port" in "" | 443 | 8443 | 10000) ;; *) ops_die "--https-port must be 443, 8443 or 10000 (Funnel's allowed ports)" ;; esac
if [[ $yes -eq 1 && $mode != enable ]]; then ops_die "--yes-expose-publicly only goes with enabling"; fi
if [[ $apply -eq 1 && $mode != off ]]; then ops_die "--apply only goes with --off; enabling needs --yes-expose-publicly"; fi

ts="${TAILSCALE:-}"
if [[ -z "$ts" ]]; then
  ts="$(command -v tailscale 2>/dev/null || true)"
  mac_app=/Applications/Tailscale.app/Contents/MacOS/Tailscale
  [[ -z "$ts" && -x "$mac_app" ]] && ts="$mac_app"
fi

if [[ $mode == status ]]; then
  [[ -n "$ts" ]] || ops_die "tailscale is not installed"
  exec "$ts" funnel status
fi

config="$(ops_config_path "$config")"
bin="$(ops_find_bin "$bin")"
ops_resolve_bind "$port" "$bind" "$config" "$bin"
ops_parse_bind "$workdir"

# --- checks (read-only) ---
problems=0
problem() {
  problems=$((problems + 1))
  ops_warn "$*"
}
dns_name="" unix_ok=0
if [[ -z "$ts" ]]; then
  problem "tailscale is not installed (https://tailscale.com/download), or set TAILSCALE"
else
  ops_log "tailscale: $ts ($("$ts" version 2>/dev/null | head -n 1 || echo 'version unknown'))"
  if status_json="$("$ts" status --json 2>/dev/null)"; then
    if command -v jq >/dev/null 2>&1; then
      state="$(jq -r '.BackendState // ""' <<<"$status_json")"
      dns_name="$(jq -r '.Self.DNSName // ""' <<<"$status_json")"
    else
      state="$(sed -n 's/.*"BackendState"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' <<<"$status_json" | head -n 1)"
      dns_name="$(tr -d '\n' <<<"$status_json" | sed -n 's/.*"Self"[^}]*"DNSName"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')"
    fi
    dns_name="${dns_name%.}"
    [[ "$state" == Running ]] || problem "tailscale is not logged in or not running (state: ${state:-unknown}); run 'tailscale up'"
    [[ -n "$dns_name" ]] || problem "no MagicDNS name for this machine; enable MagicDNS and HTTPS certificates in the tailnet"
  else
    problem "'tailscale status' failed; is tailscaled running and are you logged in?"
  fi
  if "$ts" serve --help 2>&1 | grep -q 'unix:'; then unix_ok=1; fi
fi

if [[ $OPS_KIND == unix ]]; then
  target="unix:$OPS_SOCKET"
  if [[ -n "$ts" && $unix_ok -eq 0 ]]; then
    problem "this tailscale does not list unix: targets in 'tailscale serve --help'; upgrade it, or bind the server to loopback TCP"
  fi
else
  target="$(ops_tcp_origin)"
fi

public_url="https://${dns_name:-<machine>.<tailnet>.ts.net}"
[[ -n "$https_port" && "$https_port" != 443 ]] && public_url="$public_url:$https_port"

cmd=("$ts" funnel --bg)
[[ -n "$https_port" ]] && cmd+=("--https=$https_port")
cmd+=("$target")
[[ -n "$ts" ]] || cmd[0]=tailscale

echo
ops_log "server listens on: $OPS_BIND (from $OPS_BIND_SOURCE)"
ops_log "Funnel would forward: $public_url -> $target"

if [[ $mode == off ]]; then
  off_cmd=("${cmd[@]}" off)
  if [[ $apply -eq 0 ]]; then
    ops_log "dry run; to turn Funnel off, re-run with --off --apply, which runs:"
    ops_show_cmd "${off_cmd[@]}"
    exit 0
  fi
  [[ -n "$ts" ]] || ops_die "tailscale is not installed"
  "${off_cmd[@]}"
  ops_log "Funnel is off. Set exposure.provider = \"none\" if the server stays private."
  exit 0
fi

echo
if [[ $OPS_KIND == tcp ]]; then
  cat <<'EOF'
Note (docs/specs/config.md, R4-5): with a tunnel provider and a TCP bind, the server only trusts the
client IP when the proxy sends x-manthan-proxy-secret, and Tailscale Funnel cannot add headers.
Prefer server.bind = "unix:<path>" so the client IP from tailscaled is believed.

EOF
fi
ops_print_exposure_checklist
echo
echo "Then set in $config:"
echo
echo "  [exposure]"
echo "  provider = \"tailscale-funnel\""
echo "  public_url = \"$public_url\""
echo

if [[ $yes -eq 0 ]]; then
  ops_log "DRY RUN: nothing was changed. To enable Funnel (public internet), re-run with --yes-expose-publicly. It would run:"
  ops_show_cmd "${cmd[@]}"
  exit 0
fi

((problems == 0)) || ops_die "$problems check(s) failed; nothing was changed"
ops_log "enabling Tailscale Funnel:"
ops_show_cmd "${cmd[@]}"
"${cmd[@]}"
ops_log "public URL: $public_url"
ops_log "turn it off with: $0 --off --apply (same target options)"
