#!/usr/bin/env bash
# Manthan: remove the systemd service installed by deploy/linux/install.sh.
#
# Idempotent. Stops and disables the service and removes the unit file. The system user, the
# working directory (data), the config and the journal are kept; it prints how to remove them.
#
# Usage: sudo deploy/linux/uninstall.sh [--dry-run] [--unit NAME] [--unit-dir DIR]
# Env: SYSTEMCTL overrides systemctl.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/lib/ops.sh
. "$here/../../scripts/lib/ops.sh"

dry=0 unit=manthan-server unit_dir=/etc/systemd/system
need_value() { [[ $# -ge 2 && -n "$2" ]] || ops_die "$1 needs a value"; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) dry=1; shift ;;
    --unit) need_value "$@"; unit="$2"; shift 2 ;;
    --unit-dir) need_value "$@"; unit_dir="$2"; shift 2 ;;
    -h | --help) sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) ops_die "unknown argument: $1 (try --help)" ;;
  esac
done
[[ "$unit" =~ ^[A-Za-z0-9][A-Za-z0-9_.@-]*$ ]] || ops_die "--unit '$unit' is not a unit name"
systemctl="${SYSTEMCTL:-systemctl}"
target="$unit_dir/$unit.service"

if [[ ! -f "$target" ]]; then
  ops_log "$target does not exist; nothing to do"
  exit 0
fi
user="$(sed -n 's/^User=//p' "$target" | head -n 1)"
workdir="$(sed -n 's/^WorkingDirectory=//p' "$target" | head -n 1)"
if ((dry == 1)); then
  ops_log "DRY RUN: nothing was changed. Without --dry-run it would:"
  ops_show_cmd systemctl disable --now "$unit.service"
  ops_show_cmd rm -- "$target"
  ops_show_cmd systemctl daemon-reload
  echo "    and keep user ${user:-?} and $workdir"
  exit 0
fi
[[ "$(id -u)" == 0 ]] || ops_die "run as root (sudo), or use --dry-run"
"$systemctl" disable --now "$unit.service" || true
rm -f -- "$target"
"$systemctl" daemon-reload
ops_log "removed $unit. Kept: user ${user:-?}, data in ${workdir:-?}, the config, the journal."
ops_log "To remove those too: userdel ${user:-<user>}; rm -rf ${workdir:-<workdir>} (back it up first)"
