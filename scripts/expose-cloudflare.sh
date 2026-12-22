#!/usr/bin/env bash
# Manthan: expose the server through a named Cloudflare Tunnel on your own domain (ADR-0014,
# ARCHITECTURE-PLAN §9.3). The alternative to Tailscale Funnel; unused by default. macOS and Linux.
#
# DRY RUN BY DEFAULT. Without --yes-expose-publicly it only checks, renders the cloudflared
# config to a temporary file, validates it offline and prints what it would run.
#
# Run it, and the tunnel, as the user that runs manthan-server (for example
# `sudo -u manthan ...` on Linux), not as root: that user can open the server's 0600 socket and
# owns the tunnel credentials.
#
# Usage:
#   scripts/expose-cloudflare.sh --hostname HOST [target] [options]
#   scripts/expose-cloudflare.sh --hostname HOST [target] --yes-expose-publicly
# Target (where the server listens; see scripts/lib/ops.sh):
#   --config FILE [--bin PATH] [--workdir DIR]   read server.bind (config show, env, or the file)
#   --bind ADDR | --port N                       name it; must match the config when that is readable
# Options:
#   --hostname HOST    public name on a domain in your Cloudflare account (required, no default)
#   --tunnel NAME      tunnel name (default: manthan)
#   --cf-dir DIR       holds cert.pem (from `cloudflared tunnel login`), the tunnel credentials
#                      <NAME>.json and the config (default: $CLOUDFLARED_DIR, else ~/.cloudflared).
#                      Every path is passed to cloudflared explicitly.
#   --cf-config PATH   cloudflared config to write (default: <cf-dir>/manthan.yml)
#   --no-run           with --yes-expose-publicly: set up the tunnel but do not start it
#   -h, --help
# Env: CLOUDFLARED overrides the cloudflared binary.
#
# With --yes-expose-publicly it: checks cert.pem exists, creates the tunnel if missing (writing
# its credentials to <cf-dir>/<NAME>.json, or fetching them for an existing tunnel), routes HOST to
# it in DNS, writes the config (keeping a .bak of a changed one), validates it, then runs the
# tunnel in the foreground.
set -euo pipefail
# shellcheck source=scripts/lib/ops.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/ops.sh"

port="" bind="" config="" bin="" workdir="$PWD"
hostname="" tunnel=manthan cf_dir="${CLOUDFLARED_DIR:-$HOME/.cloudflared}" cf_config="" yes=0 run=1
need_value() { [[ $# -ge 2 && -n "$2" ]] || ops_die "$1 needs a value"; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --port) need_value "$@"; port="$2"; shift 2 ;;
    --bind) need_value "$@"; bind="$2"; shift 2 ;;
    --config) need_value "$@"; config="$2"; shift 2 ;;
    --bin) need_value "$@"; bin="$2"; shift 2 ;;
    --workdir) need_value "$@"; workdir="$2"; shift 2 ;;
    --hostname) need_value "$@"; hostname="$2"; shift 2 ;;
    --tunnel) need_value "$@"; tunnel="$2"; shift 2 ;;
    --cf-dir) need_value "$@"; cf_dir="$2"; shift 2 ;;
    --cf-config) need_value "$@"; cf_config="$2"; shift 2 ;;
    --no-run) run=0; shift ;;
    --yes-expose-publicly) yes=1; shift ;;
    -h | --help) ops_help "$0"; exit 0 ;;
    *) ops_die "unknown argument: $1 (try --help)" ;;
  esac
done
[[ -n "$hostname" ]] || ops_die "--hostname is required (the public name, e.g. llm.<your-domain>)"
[[ "$hostname" =~ ^([A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+[A-Za-z]{2,63}$ ]] ||
  ops_die "--hostname '$hostname' is not a DNS name"
[[ "$tunnel" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$ ]] || ops_die "--tunnel '$tunnel' is not a valid name"
cf_config="${cf_config:-$cf_dir/manthan.yml}"
cert="$cf_dir/cert.pem"
creds="$cf_dir/$tunnel.json"
for p in "$cf_dir" "$cf_config"; do
  [[ "$p" == /* ]] || ops_die "path must be absolute: $p"
  # These go into YAML; keep them to characters that need no quoting rules.
  [[ "$p" =~ ^[A-Za-z0-9._/+@-]+$ ]] || ops_die "path '$p' may only use letters, digits and . _ / + @ -"
done

cf="${CLOUDFLARED:-$(command -v cloudflared 2>/dev/null || true)}"
config="$(ops_config_path "$config")"
bin="$(ops_find_bin "$bin")"
ops_resolve_bind "$port" "$bind" "$config" "$bin"
ops_parse_bind "$workdir"
if [[ $OPS_KIND == unix ]]; then
  service="unix:$OPS_SOCKET"
else
  service="$(ops_tcp_origin)"
fi

render_config() {
  cat <<EOF
# cloudflared config for Manthan, written by scripts/expose-cloudflare.sh.
# Only $hostname reaches the server; every other hostname gets 404.
tunnel: $tunnel
credentials-file: "$creds"
origincert: "$cert"
ingress:
  - hostname: $hostname
    service: "$service"
  - service: http_status:404
EOF
}

problems=0
problem() {
  problems=$((problems + 1))
  ops_warn "$*"
}
if [[ -z "$cf" ]]; then
  problem "cloudflared is not installed (https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/), or set CLOUDFLARED"
else
  ops_log "cloudflared: $cf ($("$cf" --version 2>/dev/null | head -n 1 || echo 'version unknown'))"
fi
[[ -f "$cert" ]] || problem "no $cert: run 'cloudflared tunnel login' first (interactive, picks the domain) and move cert.pem there"
[[ "$(id -u)" != 0 ]] || ops_warn "running as root; run this and the tunnel as the user that runs manthan-server instead"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
render_config >"$tmp/manthan.yml"
if [[ -n "$cf" ]]; then
  if "$cf" tunnel --config "$tmp/manthan.yml" ingress validate >"$tmp/validate" 2>&1; then
    ops_log "rendered config passes 'cloudflared tunnel ingress validate'"
  else
    problem "cloudflared rejects the rendered config: $(cat "$tmp/validate")"
  fi
fi

public_url="https://$hostname"
echo
ops_log "server listens on: $OPS_BIND (from $OPS_BIND_SOURCE)"
ops_log "the tunnel would forward: $public_url -> $service"
ops_log "config file: $cf_config"
echo
render_config | sed 's/^/    /'
echo
if [[ $OPS_KIND == tcp ]]; then
  cat <<'EOF'
Note (docs/specs/config.md, R4-5): with a tunnel provider and a TCP bind, the server only trusts
cf-connecting-ip when x-manthan-proxy-secret is sent; cloudflared cannot add it. Prefer
server.bind = "unix:<path>" (cloudflared accepts unix: services).

EOF
fi
ops_print_exposure_checklist
echo
echo "Then set in $config:"
echo
echo "  [exposure]"
echo "  provider = \"cloudflare-tunnel\""
echo "  public_url = \"$public_url\""
echo

cfx="${cf:-cloudflared}"
if [[ $yes -eq 0 ]]; then
  ops_log "DRY RUN: nothing was changed. To create and start the tunnel (public internet), re-run with --yes-expose-publicly. It would run:"
  ops_show_cmd "$cfx" tunnel --origincert "$cert" info "$tunnel"
  echo "    (if the tunnel does not exist:)"
  ops_show_cmd "$cfx" tunnel --origincert "$cert" create --credentials-file "$creds" "$tunnel"
  echo "    (if it exists but $creds does not:)"
  ops_show_cmd "$cfx" tunnel --origincert "$cert" token --cred-file "$creds" "$tunnel"
  ops_show_cmd "$cfx" tunnel --origincert "$cert" route dns "$tunnel" "$hostname"
  echo "    write $cf_config (the config above)"
  ((run == 0)) || ops_show_cmd "$cfx" tunnel --config "$cf_config" run "$tunnel"
  exit 0
fi

((problems == 0)) || ops_die "$problems check(s) failed; nothing was changed"
if ! "$cf" tunnel --origincert "$cert" info "$tunnel" >/dev/null 2>&1; then
  ops_log "creating tunnel $tunnel"
  "$cf" tunnel --origincert "$cert" create --credentials-file "$creds" "$tunnel"
elif [[ ! -f "$creds" ]]; then
  ops_log "fetching credentials for the existing tunnel $tunnel"
  "$cf" tunnel --origincert "$cert" token --cred-file "$creds" "$tunnel"
fi
chmod 600 "$creds" 2>/dev/null || true
ops_log "routing $hostname to tunnel $tunnel"
"$cf" tunnel --origincert "$cert" route dns "$tunnel" "$hostname" ||
  ops_warn "DNS route failed; if a record for $hostname already exists, point it at the tunnel in the Cloudflare dashboard"
mkdir -p "$(dirname "$cf_config")"
if [[ -f "$cf_config" ]] && ! cmp -s "$tmp/manthan.yml" "$cf_config"; then
  cp -p "$cf_config" "$cf_config.bak"
  ops_log "kept the old config as $cf_config.bak"
fi
cp "$tmp/manthan.yml" "$cf_config"
"$cf" tunnel --config "$cf_config" ingress validate
ops_log "public URL: $public_url"
if ((run == 1)); then
  ops_log "starting the tunnel in the foreground (Ctrl-C stops it)"
  rm -rf "$tmp"
  exec "$cf" tunnel --config "$cf_config" run "$tunnel"
fi
ops_log "start it with: $cfx tunnel --config $cf_config run $tunnel"
