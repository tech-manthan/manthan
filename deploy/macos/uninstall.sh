#!/usr/bin/env bash
# Manthan: remove the launchd user agent installed by deploy/macos/install.sh.
#
# Idempotent: running it when nothing is installed is fine. It stops the agent and deletes the
# plist only. The data directory, config and logs are left alone; it prints where they are.
#
# Usage: deploy/macos/uninstall.sh [--dry-run] [--label LABEL] [--agents-dir DIR]
# Env: LAUNCHCTL overrides the launchctl binary (tests use a fake).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/lib/ops.sh
. "$here/../../scripts/lib/ops.sh"

dry=0 label=local.manthan.server agents_dir="$HOME/Library/LaunchAgents"
need_value() { [[ $# -ge 2 && -n "$2" ]] || ops_die "$1 needs a value"; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) dry=1; shift ;;
    --label) need_value "$@"; label="$2"; shift 2 ;;
    --agents-dir) need_value "$@"; agents_dir="$2"; shift 2 ;;
    -h | --help) sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) ops_die "unknown argument: $1 (try --help)" ;;
  esac
done
[[ "$label" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || ops_die "--label '$label' must be letters, digits, '.', '_' or '-'"
launchctl="${LAUNCHCTL:-launchctl}"
domain="gui/$(id -u)"
target="$agents_dir/$label.plist"

loaded=0
"$launchctl" print "$domain/$label" >/dev/null 2>&1 && loaded=1
if [[ -f "$target" ]]; then
  for key in WorkingDirectory StandardErrorPath; do
    ops_log "$key: $(plutil -extract "$key" raw -o - "$target" 2>/dev/null || echo '?')"
  done
  ops_log "ProgramArguments: $(plutil -extract ProgramArguments json -o - "$target" 2>/dev/null || echo '?')"
fi
if ((loaded == 0)) && [[ ! -f "$target" ]]; then
  ops_log "$label is not installed; nothing to do"
  exit 0
fi
if ((dry == 1)); then
  ops_log "DRY RUN: nothing was changed. Without --dry-run it would:"
  ((loaded == 0)) || ops_show_cmd launchctl bootout "$domain/$label"
  [[ ! -f "$target" ]] || ops_show_cmd rm -- "$target"
  exit 0
fi
if ((loaded == 1)); then
  "$launchctl" bootout "$domain/$label"
  ops_log "stopped $label"
fi
rm -f -- "$target"
ops_log "removed $target. Config, data directory and logs are kept; delete them by hand if you want them gone."
