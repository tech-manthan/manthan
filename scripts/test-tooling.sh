#!/usr/bin/env bash
# Replays the red-team attacks on our own tooling (findings R3-1 to R3-5, threat T-SUP-01).
# Needs no network: curl, cargo and npx are replaced by fakes that record their arguments.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin" "$tmp/models"
for tool in curl cargo python3; do
  # shellcheck disable=SC2016
  printf '#!/bin/sh\nfor a in "$@"; do printf "[%%s]" "$a"; done >>"%s/%s.log"\nexit 1\n' "$tmp" "$tool" >"$tmp/bin/$tool"
  chmod +x "$tmp/bin/$tool"
done
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
attack() { PATH="$tmp/bin:$PATH" "$@" >"$tmp/out" 2>&1; }
download() { attack env MANTHAN_MODELS_DIR="$tmp/models" "$@" scripts/download-models.sh tiny; }

# R3-1: planted symlinks and a shared models directory
file="unsloth__Qwen3.5-0.8B-GGUF__Qwen3.5-0.8B-Q4_K_M.gguf"
echo original >"$tmp/victim"
for link in "$file" "$file.part"; do
  ln -s "$tmp/victim" "$tmp/models/$link"
  if download; then fail "download followed $link"; fi
  grep -q "refusing a symlink" "$tmp/out" || fail "$link: $(cat "$tmp/out")"
  rm -f "$tmp/models/$link"
done
[[ "$(cat "$tmp/victim")" == original ]] || fail "victim file changed"
chmod 777 "$tmp/models"
if download || ! grep -q world-writable "$tmp/out"; then fail "shared models dir accepted"; fi
chmod 700 "$tmp/models"
[[ ! -e "$tmp/curl.log" ]] || fail "curl ran before the checks"

# R3-2: https only
if download HF_ENDPOINT=http://example.test || [[ -e "$tmp/curl.log" ]]; then fail "http endpoint accepted"; fi
download || true
grep -qF -- "[--proto][=https][--proto-redir][=https][--tlsv1.2]" "$tmp/curl.log" || fail "curl may use http"
[[ -z "$(ls -A "$tmp/models")" ]] || fail "temporary file left behind"

# R3-3: a directory name must not become a cargo flag
if attack scripts/clippy-staged.sh 'crates/x --config=build.rustc-wrapper="evil"/a.rs' || [[ -e "$tmp/cargo.log" ]]; then
  fail "crafted crate name reached cargo"
fi
attack scripts/clippy-staged.sh crates/manthan-db/src/lib.rs || true
grep -qF "[clippy][--package=manthan-db][--all-targets]" "$tmp/cargo.log" || fail "clippy arguments"

# R3-4: just must not evaluate arguments
if command -v just >/dev/null 2>&1; then
  # shellcheck disable=SC2016
  attack just diagrams '$(touch '"$tmp"'/pwned).md' 'a b.md' || true
  [[ ! -e "$tmp/pwned" ]] || fail "just ran an argument as shell code"
  grep -qF "[a b.md]" "$tmp/python3.log" || fail "just split an argument"
fi

# R3-9: the macOS installer treats hostile paths as data (macOS only; launchctl is a fake)
if command -v plutil >/dev/null 2>&1; then
  home="$tmp/h&o|me<x"
  mkdir -p "$home/bin"
  printf '#!/bin/sh\n' >"$home/bin/manthan-server"
  chmod +x "$home/bin/manthan-server"
  touch "$home/manthan.toml"
  # shellcheck disable=SC2016
  printf '#!/bin/sh\nfor a in "$@"; do printf "[%%s]" "$a"; done >>"%s/launchctl.log"\necho >>"%s/launchctl.log"\n[ "$1" != print ]\n' \
    "$tmp" "$tmp" >"$tmp/bin/launchctl"
  chmod +x "$tmp/bin/launchctl"
  mac_install() {
    attack env HOME="$home" LAUNCHCTL="$tmp/bin/launchctl" deploy/macos/install.sh \
      --bin "$home/bin/manthan-server" --config "$home/manthan.toml" "$@"
  }
  mac_install --dry-run || fail "macOS dry run: $(cat "$tmp/out")"
  grep -q "DRY RUN" "$tmp/out" || fail "macOS dry run did not say so"
  plist="$home/Library/LaunchAgents/local.manthan.server.plist"
  [[ ! -e "$plist" && ! -e "$tmp/launchctl.log" ]] || fail "macOS dry run wrote a plist or called launchctl"
  mac_install || fail "macOS install: $(cat "$tmp/out")"
  plutil -lint "$plist" >/dev/null || fail "plist is not valid"
  if grep -q '<string>.*@@' "$plist"; then fail "plist still has placeholders"; fi
  [[ "$(plutil -extract ProgramArguments raw "$plist")" == 8 ]] || fail "plist argument count"
  [[ "$(plutil -extract ProgramArguments.7 raw "$plist")" == "$home/manthan.toml" ]] || fail "plist config path"
  grep -qF "[bootstrap][gui/$(id -u)][$plist]" "$tmp/launchctl.log" || fail "launchctl bootstrap: $(cat "$tmp/launchctl.log")"
  : >"$tmp/launchctl.log"
  mac_install --no-load || fail "macOS reinstall: $(cat "$tmp/out")"
  grep -q "already up to date" "$tmp/out" || fail "macOS install is not idempotent"
  attack env HOME="$home" LAUNCHCTL="$tmp/bin/launchctl" deploy/macos/uninstall.sh --dry-run || fail "uninstall dry run"
  [[ -e "$plist" ]] || fail "uninstall dry run removed the plist"
  attack env HOME="$home" LAUNCHCTL="$tmp/bin/launchctl" deploy/macos/uninstall.sh || fail "uninstall"
  [[ ! -e "$plist" ]] || fail "uninstall left the plist"
  attack env HOME="$home" LAUNCHCTL="$tmp/bin/launchctl" deploy/macos/uninstall.sh || fail "second uninstall"
  grep -q "nothing to do" "$tmp/out" || fail "uninstall is not idempotent"
fi

# Ops scripts (1.I): syntax, lint, and that nothing is exposed or installed without the explicit flag.
ops_scripts=(scripts/lib/ops.sh scripts/expose-tailscale.sh scripts/expose-cloudflare.sh
  deploy/macos/install.sh deploy/macos/uninstall.sh deploy/linux/install.sh deploy/linux/uninstall.sh)
for f in "${ops_scripts[@]}"; do bash -n "$f" || fail "bash -n $f"; done
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck -x "${ops_scripts[@]}" scripts/test-tooling.sh || fail "shellcheck"
fi
# Fakes record every call, one line each: [arg][arg]...
fake() {
  # shellcheck disable=SC2016
  printf '#!/bin/sh\nfor a in "$@"; do printf "[%%s]" "$a"; done >>"%s/%s.log"\necho >>"%s/%s.log"\n%s\n' \
    "$tmp" "$1" "$tmp" "$1" "$2" >"$tmp/bin/$1"
  chmod +x "$tmp/bin/$1"
}
# shellcheck disable=SC2016 # the fake's body is shell code for later
fake tailscale 'case "$1" in
  status) printf "{\"BackendState\":\"%s\",\"Self\":{\"DNSName\":\"box.tail0.ts.net.\"}}\n" "$(cat "'"$tmp"'/ts_state")" ;;
  serve) echo "targets: http://127.0.0.1:3000, unix:/path" ;;
esac'
echo Running >"$tmp/ts_state"
expose_ts() { attack env TAILSCALE="$tmp/bin/tailscale" scripts/expose-tailscale.sh "$@"; }
expose_ts --port 18080 || fail "tailscale dry run: $(cat "$tmp/out")"
grep -q "DRY RUN" "$tmp/out" || fail "tailscale dry run did not say so"
grep -qF 'public_url = "https://box.tail0.ts.net"' "$tmp/out" || fail "tailscale public_url: $(cat "$tmp/out")"
if grep -q '^\[funnel\]' "$tmp/tailscale.log"; then fail "tailscale dry run called funnel"; fi
expose_ts --port 18080 --off || fail "tailscale --off dry run"
if grep -q '^\[funnel\]' "$tmp/tailscale.log"; then fail "tailscale --off without --apply called funnel"; fi
if expose_ts --bind 0.0.0.0:18080 --yes-expose-publicly; then fail "tailscale accepted a non-loopback bind"; fi
if expose_ts --config "$tmp/missing.toml"; then fail "tailscale guessed a port"; fi
echo NeedsLogin >"$tmp/ts_state"
if expose_ts --port 18080 --yes-expose-publicly; then fail "tailscale enabled Funnel while logged out"; fi
if grep -q '^\[funnel\]' "$tmp/tailscale.log"; then fail "tailscale called funnel while logged out"; fi
echo Running >"$tmp/ts_state"
printf '[server]\nbind = "unix:data/run/m.sock"\n' >"$tmp/m.toml"
expose_ts --config "$tmp/m.toml" --workdir /srv/m --https-port 8443 --yes-expose-publicly ||
  fail "tailscale enable: $(cat "$tmp/out")"
grep -qxF "[funnel][--bg][--https=8443][unix:/srv/m/data/run/m.sock]" "$tmp/tailscale.log" ||
  fail "tailscale funnel arguments: $(cat "$tmp/tailscale.log")"

# shellcheck disable=SC2016
fake cloudflared '[ "$1 $2" != "tunnel info" ]'
cf_dir="$tmp/cf"
mkdir "$cf_dir"
expose_cf() { attack env CLOUDFLARED="$tmp/bin/cloudflared" CLOUDFLARED_DIR="$cf_dir" scripts/expose-cloudflare.sh "$@"; }
if expose_cf --port 18080; then fail "cloudflare ran without --hostname"; fi
expose_cf --port 18080 --hostname llm.example.test || fail "cloudflare dry run: $(cat "$tmp/out")"
grep -q "DRY RUN" "$tmp/out" || fail "cloudflare dry run did not say so"
grep -qF 'service: "http://127.0.0.1:18080"' "$tmp/out" || fail "cloudflare ingress: $(cat "$tmp/out")"
if grep -qE '^\[tunnel\]\[(create|route|run)\]|\]\[run\]' "$tmp/cloudflared.log"; then fail "cloudflare dry run changed something"; fi
if expose_cf --port 18080 --hostname llm.example.test --yes-expose-publicly; then fail "cloudflare ran without login (cert.pem)"; fi
if grep -qE '\[(create|route)\]|\]\[run\]' "$tmp/cloudflared.log"; then fail "cloudflare acted without login"; fi
if expose_cf --port 18080 --hostname 'a;b' ; then fail "cloudflare accepted a bad hostname"; fi
touch "$cf_dir/cert.pem"
expose_cf --config "$tmp/m.toml" --workdir /srv/m --hostname llm.example.test --yes-expose-publicly ||
  fail "cloudflare enable: $(cat "$tmp/out")"
for call in "[tunnel][create][manthan]" "[tunnel][route][dns][manthan][llm.example.test]" \
  "[tunnel][--config][$cf_dir/manthan.yml][run][manthan]"; do
  grep -qxF "$call" "$tmp/cloudflared.log" || fail "cloudflare missing $call: $(cat "$tmp/cloudflared.log")"
done
grep -qF 'service: "unix:/srv/m/data/run/m.sock"' "$cf_dir/manthan.yml" || fail "cloudflare config file"
if command -v cloudflared >/dev/null 2>&1 && [[ "$(command -v cloudflared)" != "$tmp/bin/cloudflared" ]]; then
  cloudflared tunnel --config "$cf_dir/manthan.yml" ingress validate >/dev/null 2>&1 || fail "real cloudflared rejects the config"
fi

# Linux unit: renders on any OS in --dry-run, refuses values a unit file would interpret.
fake systemctl 'exit 0'
linux_install() { attack env SYSTEMCTL="$tmp/bin/systemctl" deploy/linux/install.sh --dry-run "$@"; }
linux_install --gpu-groups "video render" || fail "linux dry run: $(cat "$tmp/out")"
grep -q "DRY RUN" "$tmp/out" || fail "linux dry run did not say so"
for line in "User=manthan" "SupplementaryGroups=video render" "NoNewPrivileges=yes" "ProtectSystem=strict" \
  "ExecStart=/usr/local/bin/manthan-server --config /etc/manthan/manthan.toml serve"; do
  grep -qF -- "$line" "$tmp/out" || fail "linux unit lacks $line"
done
if grep -q '@@' "$tmp/out"; then fail "linux unit has placeholders"; fi
linux_install || fail "linux dry run without gpu groups"
if grep -q 'SupplementaryGroups' "$tmp/out"; then fail "linux unit has an empty SupplementaryGroups"; fi
if linux_install --config '/etc/m%n.toml' || linux_install --workdir 'relative'; then fail "linux accepted an unsafe path"; fi
[[ ! -e "$tmp/systemctl.log" ]] || fail "linux dry run called systemctl"
attack deploy/linux/uninstall.sh --dry-run --unit-dir "$tmp/none" || fail "linux uninstall dry run"

# Windows scripts: PowerShell syntax when pwsh is installed (CI's Windows and Linux runners have it).
ps_scripts=(scripts/lib/ops.ps1 scripts/expose-tailscale.ps1 scripts/expose-cloudflare.ps1
  deploy/windows/install.ps1 deploy/windows/uninstall.ps1)
if LC_ALL=C grep -n '[^ -~]' "${ps_scripts[@]}"; then fail "PowerShell scripts must be ASCII (Windows PowerShell 5.1 reads BOM-less files as ANSI)"; fi
if command -v pwsh >/dev/null 2>&1; then
  for f in "${ps_scripts[@]}"; do
    # shellcheck disable=SC2016
    pwsh -NoProfile -NonInteractive -Command '$e = $null; [void][System.Management.Automation.Language.Parser]::ParseFile($args[0], [ref]$null, [ref]$e); if ($e) { $e | ForEach-Object { $_.ToString() }; exit 1 }' "$f" ||
      fail "PowerShell parse errors in $f"
  done
fi

# R3-5: pinned renderer
grep -qE 'mermaid-cli@[0-9]+\.[0-9]+\.[0-9]+"' scripts/render_diagrams.py || fail "mermaid-cli is not pinned"
echo "tooling checks passed"
