#!/usr/bin/env bash
# Manthan: install manthan-server as a launchd user agent on macOS (see README.md here).
#
# Idempotent: re-running with the same options changes nothing; with new options it replaces the
# plist and reloads the agent. Never uses sudo and never changes power settings (pmset): it only
# prints the current ones.
#
# Usage: deploy/macos/install.sh [options]
#   --dry-run              render and lint the plist in a temp dir, print it and the commands; change nothing
#   --bin PATH             manthan-server binary (default: --bin, MANTHAN_BIN, PATH, else <repo>/target/release/manthan-server)
#   --config PATH          server config (default: ${XDG_CONFIG_HOME:-~/.config}/manthan/manthan.toml)
#   --workdir DIR          working directory; relative paths in the config resolve here (default: <repo>)
#   --log-dir DIR          stdout/stderr logs (default: ~/Library/Logs/manthan)
#   --label LABEL          launchd label and plist name (default: local.manthan.server)
#   --rust-log FILTER      RUST_LOG for the server (default: info)
#   --path PATH            PATH for the server (default: llama-server's directory + system dirs)
#   --no-caffeinate        do not wrap the server in caffeinate (the Mac may sleep)
#   --no-load              write the plist but do not load it
#   --agents-dir DIR       where the plist goes (default: ~/Library/LaunchAgents)
# Env: LAUNCHCTL overrides the launchctl binary (tests use a fake).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
# shellcheck source=scripts/lib/ops.sh
. "$repo/scripts/lib/ops.sh"

dry=0 load=1 caffeinate=1
bin="" config="" workdir="$repo" log_dir="$HOME/Library/Logs/manthan" label=local.manthan.server
rust_log=info path="" agents_dir="$HOME/Library/LaunchAgents"
need_value() { [[ $# -ge 2 && -n "$2" ]] || ops_die "$1 needs a value"; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) dry=1; shift ;;
    --bin) need_value "$@"; bin="$2"; shift 2 ;;
    --config) need_value "$@"; config="$2"; shift 2 ;;
    --workdir) need_value "$@"; workdir="$2"; shift 2 ;;
    --log-dir) need_value "$@"; log_dir="$2"; shift 2 ;;
    --label) need_value "$@"; label="$2"; shift 2 ;;
    --rust-log) need_value "$@"; rust_log="$2"; shift 2 ;;
    --path) need_value "$@"; path="$2"; shift 2 ;;
    --no-caffeinate) caffeinate=0; shift ;;
    --no-load) load=0; shift ;;
    --agents-dir) need_value "$@"; agents_dir="$2"; shift 2 ;;
    -h | --help) ops_help "$0"; exit 0 ;;
    *) ops_die "unknown argument: $1 (try --help)" ;;
  esac
done
[[ "$(uname -s)" == Darwin ]] || ops_die "this installer is for macOS; see deploy/linux or deploy/windows"
command -v plutil >/dev/null 2>&1 || ops_die "plutil not found"
[[ "$label" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || ops_die "--label '$label' must be letters, digits, '.', '_' or '-'"
launchctl="${LAUNCHCTL:-launchctl}"

bin="$(ops_find_bin "$bin")"
bin="${bin:-$repo/target/release/manthan-server}"
config="${config:-${XDG_CONFIG_HOME:-$HOME/.config}/manthan/manthan.toml}"
for p in "$bin" "$config" "$workdir" "$log_dir" "$agents_dir"; do
  [[ "$p" == /* ]] || ops_die "paths must be absolute: $p"
done
if [[ -z "$path" ]]; then
  path="/usr/bin:/bin:/usr/sbin:/sbin"
  for d in /usr/local/bin /opt/homebrew/bin; do [[ -d "$d" ]] && path="$d:$path"; done
  if llama="$(command -v llama-server 2>/dev/null)"; then
    d="$(dirname "$llama")"
    [[ ":$path:" == *":$d:"* ]] || path="$d:$path"
  fi
fi

problems=0
problem() {
  problems=$((problems + 1))
  ops_warn "$*"
}
[[ -x "$bin" ]] || problem "$bin is not an executable (build it: cargo build --release -p manthan-server)"
[[ -f "$config" ]] || problem "$config does not exist (start from docs/ops/hosting.md)"
[[ -d "$workdir" ]] || problem "$workdir is not a directory"

# Render. plutil sets each value as data, so paths with &, | or < are safe (sed would break or
# inject). Remove, then insert: on an array index, plutil -replace adds a second item.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
plist="$tmp/$label.plist"
cp "$here/manthan-server.plist.template" "$plist"
set_value() { plutil -remove "$1" "$plist" && plutil -insert "$1" -string "$2" "$plist"; }
set_value Label "$label"
set_value ProgramArguments.4 "$bin"
set_value ProgramArguments.6 "$config"
set_value WorkingDirectory "$workdir"
set_value EnvironmentVariables.PATH "$path"
set_value EnvironmentVariables.RUST_LOG "$rust_log"
set_value StandardOutPath "$log_dir/manthan-server.out.log"
set_value StandardErrorPath "$log_dir/manthan-server.err.log"
if ((caffeinate == 0)); then
  for _ in 1 2 3 4; do plutil -remove ProgramArguments.0 "$plist"; done
fi
if grep -q '<string>.*@@' "$plist"; then ops_die "template placeholder left unfilled (bug)"; fi
plutil -lint "$plist" >/dev/null || ops_die "rendered plist is not valid"

target="$agents_dir/$label.plist"
domain="gui/$(id -u)"
ops_log "plist: $target"
ops_log "runs: $(plutil -extract ProgramArguments json -o - "$plist")"
ops_log "logs: $log_dir"
echo "Power settings now (read-only, change them in System Settings; see docs/ops/macos.md):"
if command -v pmset >/dev/null 2>&1; then
  pmset -g 2>/dev/null | grep -E '^ *(sleep|disksleep|displaysleep|powernap|womp|autorestart|standby) ' | sed 's/^ */    /' || true
fi

if ((dry == 1)); then
  echo
  sed 's/^/    /' "$plist"
  echo
  ops_log "DRY RUN: nothing was changed. Without --dry-run it would:"
  if [[ -d "$log_dir" ]]; then echo "    use the existing $log_dir as it is"; else echo "    create $log_dir (mode 0700)"; fi
  echo "    write $target"
  if ((load == 1)); then
    ops_show_cmd launchctl bootout "$domain/$label"
    echo "    (only if it is already loaded)"
    ops_show_cmd launchctl bootstrap "$domain" "$target"
  fi
  ((problems == 0)) || ops_warn "$problems check(s) would stop a real install"
  exit 0
fi

((problems == 0)) || ops_die "$problems check(s) failed; nothing was changed"
mkdir -p "$agents_dir"
# Only a log directory created here gets its mode set.
if [[ ! -d "$log_dir" ]]; then
  mkdir -p "$log_dir"
  chmod 700 "$log_dir"
fi
loaded=0
"$launchctl" print "$domain/$label" >/dev/null 2>&1 && loaded=1
if [[ -f "$target" ]] && cmp -s "$plist" "$target"; then
  ops_log "plist is already up to date"
  if ((load == 0 || loaded == 1)); then
    ops_log "nothing to do"
    exit 0
  fi
else
  cp "$plist" "$target"
  chmod 644 "$target"
  ops_log "wrote $target"
fi
if ((load == 1)); then
  if ((loaded == 1)); then
    "$launchctl" bootout "$domain/$label" || true
    # bootout returns before launchd has removed the job; bootstrap fails until it has.
    for _ in $(seq 1 20); do
      "$launchctl" print "$domain/$label" >/dev/null 2>&1 || break
      sleep 0.5
    done
  fi
  tries=0
  until "$launchctl" bootstrap "$domain" "$target"; do
    tries=$((tries + 1))
    ((tries < 5)) || ops_die "launchctl bootstrap failed $tries times; see 'launchctl print $domain/$label'"
    sleep 1
  done
  ops_log "loaded $label; status: launchctl print $domain/$label"
fi
