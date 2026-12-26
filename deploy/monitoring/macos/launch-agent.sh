#!/usr/bin/env bash
# Makes a launchd agent for a monitoring tool that Homebrew does not package (Alertmanager and
# the blackbox exporter). Prints the plist; with --write it saves it to ~/Library/LaunchAgents
# and prints the launchctl command to start it. It never starts anything itself.
#
#   deploy/monitoring/macos/launch-agent.sh [--write] NAME -- PROGRAM [ARGS...]
#
# Example (from the docs page "Monitoring and alerts"):
#   deploy/monitoring/macos/launch-agent.sh --write alertmanager -- \
#     "$HOME/.local/manthan-monitoring/bin/alertmanager" \
#     --config.file="$PWD/deploy/monitoring/alertmanager/alertmanager.yml" ...
set -euo pipefail

write=0
if [[ "${1:-}" == "--write" ]]; then
  write=1
  shift
fi
name="${1:-}"
[[ "$name" =~ ^[a-z][a-z0-9-]*$ ]] || {
  echo "usage: $0 [--write] NAME -- PROGRAM [ARGS...]  (NAME: lower-case letters, digits, -)" >&2
  exit 2
}
shift
[[ "${1:-}" == "--" ]] || {
  echo "usage: $0 [--write] NAME -- PROGRAM [ARGS...]" >&2
  exit 2
}
shift
[[ $# -ge 1 && "$1" == /* ]] || {
  echo "PROGRAM must be an absolute path" >&2
  exit 2
}
command -v plutil >/dev/null || {
  echo "plutil not found: this script is for macOS" >&2
  exit 1
}

label="local.manthan.monitoring.$name"
logs="$HOME/Library/Logs/manthan-monitoring"
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
# plutil sets every value as data, so paths with &, < or spaces stay intact.
plutil -create xml1 "$tmp"
plutil -insert Label -string "$label" "$tmp"
plutil -insert ProgramArguments -array "$tmp"
i=0
for arg in "$@"; do
  plutil -insert "ProgramArguments.$i" -string "$arg" "$tmp"
  i=$((i + 1))
done
plutil -insert RunAtLoad -bool true "$tmp"
plutil -insert KeepAlive -bool true "$tmp"
plutil -insert ThrottleInterval -integer 10 "$tmp"
plutil -insert WorkingDirectory -string "$HOME" "$tmp"
plutil -insert StandardOutPath -string "$logs/$name.out.log" "$tmp"
plutil -insert StandardErrorPath -string "$logs/$name.err.log" "$tmp"
plutil -lint "$tmp" >/dev/null

if [[ "$write" == 0 ]]; then
  cat "$tmp"
  exit 0
fi
dest="$HOME/Library/LaunchAgents/$label.plist"
mkdir -p "$HOME/Library/LaunchAgents" "$logs"
install -m 644 "$tmp" "$dest"
echo "wrote $dest"
echo "start it with:  launchctl bootstrap gui/$(id -u) $dest"
echo "stop it with:   launchctl bootout gui/$(id -u)/$label"
