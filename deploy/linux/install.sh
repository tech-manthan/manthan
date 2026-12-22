#!/usr/bin/env bash
# Manthan: install manthan-server as a hardened systemd service on Linux (see README.md here).
#
# Idempotent: re-running with the same options changes nothing; with new options it rewrites the
# unit and restarts the service. A real install needs root and systemd; --dry-run needs neither
# (it renders and checks the unit and prints the commands, on any OS).
#
# Usage: sudo deploy/linux/install.sh [options]
#   --dry-run              print the unit and the commands; change nothing
#   --bin PATH             manthan-server binary (default: --bin, MANTHAN_BIN, PATH, else /usr/local/bin/manthan-server)
#   --config PATH          server config (default: /etc/manthan/manthan.toml)
#   --workdir DIR          working + state directory, the only writable path (default: /var/lib/manthan).
#                          Must be under /var/lib/ or /srv/; must not exist, or be empty, or be owned by --user
#   --allow-any-workdir    accept a --workdir outside /var/lib/ and /srv/ (still not / or a top-level dir)
#   --user NAME            system user to run as, created if missing (default: manthan)
#   --group NAME           its group (default: same as --user)
#   --gpu-groups "G ..."   supplementary groups for GPU access, e.g. "video render" (default: none)
#   --rust-log FILTER      RUST_LOG (default: info)
#   --path PATH            PATH for the server (default: llama-server's directory + system dirs)
#   --stop-timeout SECS    TimeoutStopSec, above server.shutdown_grace (default: 45)
#   --unit NAME            unit name (default: manthan-server)
#   --unit-dir DIR         where the unit goes (default: /etc/systemd/system)
#   --no-start             enable at boot but do not start now
# Env: SYSTEMCTL overrides systemctl.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/lib/ops.sh
. "$here/../../scripts/lib/ops.sh"

dry=0 start=1 any_workdir=0
bin="" config=/etc/manthan/manthan.toml workdir=/var/lib/manthan user=manthan group="" gpu_groups=""
rust_log=info path="" stop_timeout=45 unit=manthan-server unit_dir=/etc/systemd/system
need_value() { [[ $# -ge 2 && -n "$2" ]] || ops_die "$1 needs a value"; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) dry=1; shift ;;
    --bin) need_value "$@"; bin="$2"; shift 2 ;;
    --config) need_value "$@"; config="$2"; shift 2 ;;
    --workdir) need_value "$@"; workdir="$2"; shift 2 ;;
    --allow-any-workdir) any_workdir=1; shift ;;
    --user) need_value "$@"; user="$2"; shift 2 ;;
    --group) need_value "$@"; group="$2"; shift 2 ;;
    --gpu-groups) need_value "$@"; gpu_groups="$2"; shift 2 ;;
    --rust-log) need_value "$@"; rust_log="$2"; shift 2 ;;
    --path) need_value "$@"; path="$2"; shift 2 ;;
    --stop-timeout) need_value "$@"; stop_timeout="$2"; shift 2 ;;
    --unit) need_value "$@"; unit="$2"; shift 2 ;;
    --unit-dir) need_value "$@"; unit_dir="$2"; shift 2 ;;
    --no-start) start=0; shift ;;
    -h | --help) ops_help "$0"; exit 0 ;;
    *) ops_die "unknown argument: $1 (try --help)" ;;
  esac
done
group="${group:-$user}"
bin="$(ops_find_bin "$bin")"
bin="${bin:-/usr/local/bin/manthan-server}"
if [[ -z "$path" ]]; then
  path="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
  if llama="$(command -v llama-server 2>/dev/null)"; then
    d="$(dirname "$llama")"
    [[ ":$path:" == *":$d:"* ]] || path="$d:$path"
  fi
fi

# Values go into a unit file, where spaces split words, % starts a specifier and quotes, $ and \
# are interpreted. Allow a plain set of characters instead of escaping.
safe() { [[ "$2" =~ ^[A-Za-z0-9._/@+=,:-]+$ ]] || ops_die "$1 '$2' has characters a unit file would interpret (allowed: letters, digits, . _ / @ + = , : -)"; }
for p in "$bin" "$config" "$workdir" "$unit_dir"; do
  [[ "$p" == /* ]] || ops_die "paths must be absolute: $p"
done
safe --bin "$bin"
safe --config "$config"
safe --workdir "$workdir"
safe --path "$path"
safe --rust-log "$rust_log"
[[ "$user" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || ops_die "--user '$user' is not a valid user name"
[[ "$group" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || ops_die "--group '$group' is not a valid group name"
for g in $gpu_groups; do [[ "$g" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || ops_die "--gpu-groups: '$g' is not a group name"; done
[[ "$stop_timeout" =~ ^[0-9]+$ ]] || ops_die "--stop-timeout must be whole seconds"
[[ "$unit" =~ ^[A-Za-z0-9][A-Za-z0-9_.@-]*$ ]] || ops_die "--unit '$unit' is not a unit name"

# The working directory becomes writable by the service and, if created here, owned by it. Pin
# it down: no . or .. components, symlinks resolved where GNU realpath can, and only under
# /var/lib/ or /srv/ unless --allow-any-workdir.
normalise() {
  local out="" part parts
  IFS=/ read -r -a parts <<<"$1"
  for part in "${parts[@]}"; do
    case "$part" in
      "") ;;
      . | ..) ops_die "--workdir '$1' must not contain . or .. components" ;;
      *) out+="/$part" ;;
    esac
  done
  printf '%s\n' "${out:-/}"
}
workdir="$(normalise "$workdir")"
if real="$(realpath -m -- "$workdir" 2>/dev/null)" && [[ "$real" != "$workdir" ]]; then
  ops_log "--workdir $workdir resolves to $real"
  workdir="$real"
fi
safe --workdir "$workdir"
if ((any_workdir == 0)); then
  [[ "$workdir" =~ ^/(var/lib|srv)/[^/]+ ]] ||
    ops_die "--workdir $workdir is not under /var/lib/ or /srv/ (pass --allow-any-workdir to insist)"
else
  [[ "$workdir" =~ ^/[^/]+/[^/]+ ]] || ops_die "--workdir $workdir is too broad to make writable"
fi
workdir_exists=0
if [[ -e "$workdir" || -L "$workdir" ]]; then
  [[ -d "$workdir" && ! -L "$workdir" ]] || ops_die "--workdir $workdir exists and is not a plain directory"
  workdir_exists=1
  owner="$(stat -c %U -- "$workdir" 2>/dev/null || stat -f %Su -- "$workdir")"
  if [[ "$owner" != "$user" ]]; then
    [[ -z "$(ls -A -- "$workdir")" ]] ||
      ops_die "--workdir $workdir already exists, is not empty and is owned by $owner, not $user; pick another directory"
    ops_warn "--workdir $workdir exists (empty, owned by $owner); it is left as it is, so give it to $user yourself: chown $user:${group:-$user} $workdir && chmod 700 $workdir"
  fi
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
rendered="$tmp/$unit.service"
tpl="$(cat "$here/manthan-server.service.template")"
tpl="${tpl//@@USER@@/$user}"
tpl="${tpl//@@GROUP@@/$group}"
if [[ -n "$gpu_groups" ]]; then
  tpl="${tpl//@@SUPPLEMENTARY_GROUPS@@/SupplementaryGroups=$gpu_groups}"
else
  tpl="${tpl//@@SUPPLEMENTARY_GROUPS@@$'\n'/}"
fi
tpl="${tpl//@@WORK_DIR@@/$workdir}"
tpl="${tpl//@@MANTHAN_BIN@@/$bin}"
tpl="${tpl//@@CONFIG_FILE@@/$config}"
tpl="${tpl//@@PATH@@/$path}"
tpl="${tpl//@@RUST_LOG@@/$rust_log}"
tpl="${tpl//@@STOP_TIMEOUT@@/$stop_timeout}"
printf '%s\n' "$tpl" >"$rendered"

# Syntax: every line is blank, a comment, [Section] or Key=Value, and nothing is left unfilled.
if grep -q '@@' "$rendered"; then ops_die "template placeholder left unfilled (bug)"; fi
bad="$(grep -nvE '^([[:space:]]*(#.*)?|\[[A-Za-z]+\]|[A-Za-z]+=.*)$' "$rendered" || true)"
[[ -z "$bad" ]] || ops_die "rendered unit has malformed lines: $bad"
if command -v systemd-analyze >/dev/null 2>&1; then
  # verify resolves ExecStart, so it only passes where the binary exists.
  if out="$(systemd-analyze verify "$rendered" 2>&1)"; then
    ops_log "systemd-analyze verify: OK"
  else
    ops_warn "systemd-analyze verify: $out"
  fi
else
  ops_log "systemd-analyze not found; checked the unit syntax only"
fi

target="$unit_dir/$unit.service"
systemctl="${SYSTEMCTL:-systemctl}"
ops_log "unit: $target"
ops_log "runs as $user:$group in $workdir: $bin --config $config serve"
ops_log "logs: journalctl -u $unit"

if ((dry == 1)); then
  echo
  sed 's/^/    /' "$rendered"
  echo
  ops_log "DRY RUN: nothing was changed. Without --dry-run it would:"
  echo "    create system user $user (if missing)"
  if ((workdir_exists == 0)); then echo "    create $workdir (mode 0700, owned by $user)"; else echo "    leave the existing $workdir as it is"; fi
  echo "    write $target"
  ops_show_cmd systemctl daemon-reload
  ops_show_cmd systemctl enable "$unit.service"
  ((start == 0)) || ops_show_cmd systemctl restart "$unit.service"
  exit 0
fi

[[ "$(uname -s)" == Linux ]] || ops_die "a real install is for Linux; use --dry-run here"
[[ "$(id -u)" == 0 ]] || ops_die "run as root (sudo) to install a system service, or use --dry-run"
command -v "$systemctl" >/dev/null 2>&1 || ops_die "systemctl not found; this host does not use systemd"
[[ -x "$bin" ]] || ops_die "$bin is not an executable"
[[ -f "$config" ]] || ops_die "$config does not exist (start from docs/ops/hosting.md)"

if ! getent group "$group" >/dev/null; then groupadd --system "$group"; fi
if ! id -u "$user" >/dev/null 2>&1; then
  useradd --system --gid "$group" --home-dir "$workdir" --no-create-home --shell /usr/sbin/nologin "$user"
  ops_log "created system user $user"
fi
# Only a directory created here gets its owner and mode set.
if ((workdir_exists == 0)); then
  install -d -m 0700 -o "$user" -g "$group" "$workdir"
  ops_log "created $workdir"
fi
changed=1
if [[ -f "$target" ]] && cmp -s "$rendered" "$target"; then
  changed=0
  ops_log "unit is already up to date"
else
  install -m 0644 "$rendered" "$target"
  ops_log "wrote $target"
  "$systemctl" daemon-reload
fi
"$systemctl" enable "$unit.service" >/dev/null
if ((start == 1)); then
  if ((changed == 1)) || ! "$systemctl" is-active --quiet "$unit.service"; then
    "$systemctl" restart "$unit.service"
    ops_log "started $unit; status: systemctl status $unit"
  else
    ops_log "$unit is running; nothing to do"
  fi
fi
