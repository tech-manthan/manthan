#!/usr/bin/env bash
# Replays the red-team attacks on our own tooling (findings R3-1 to R3-5, threat T-SUP-01).
# Needs no network: curl, cargo and npx are replaced by fakes that record their arguments.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin" "$tmp/models"
# Never read a real config: the repo root may hold the live manthan.toml (git-ignored).
export MANTHAN_CONFIG="$tmp/no-manthan.toml"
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

# Fakes record every call, one line each: [arg][arg]...; the second argument is the fake's body.
fake() {
  # shellcheck disable=SC2016
  printf '#!/bin/sh\nfor a in "$@"; do printf "[%%s]" "$a"; done >>"%s/%s.log"\necho >>"%s/%s.log"\n%s\n' \
    "$tmp" "$1" "$tmp" "$1" "$2" >"$tmp/bin/$1"
  chmod +x "$tmp/bin/$1"
}
called() { [[ -e "$tmp/$1.log" ]] && grep -qE "$2" "$tmp/$1.log"; }

# Ops scripts (1.I): syntax and lint.
ops_scripts=(scripts/lib/ops.sh scripts/expose-tailscale.sh scripts/expose-cloudflare.sh
  deploy/macos/install.sh deploy/macos/uninstall.sh deploy/linux/install.sh deploy/linux/uninstall.sh)
for f in "${ops_scripts[@]}"; do bash -n "$f" || fail "bash -n $f"; done
# Container scripts: checked only, never run here (the worker entrypoint starts an engine).
deploy_scripts=(deploy/compose/init-secrets.sh deploy/docker/worker/manthan-worker.sh
  deploy/docker/worker/entrypoint.sh)
for f in "${deploy_scripts[@]}"; do bash -n "$f" || fail "bash -n $f"; done
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck -x "${ops_scripts[@]}" "${deploy_scripts[@]}" scripts/test-tooling.sh || fail "shellcheck"
fi
for f in "${ops_scripts[@]:1}"; do
  "$f" --help >"$tmp/out" 2>&1 || fail "$f --help"
  if grep -qE '^(set -|# shellcheck|\. )' "$tmp/out"; then fail "$f --help prints code"; fi
done

# R3-9: the macOS installer treats hostile paths as data (macOS only; launchctl is a fake that
# keeps "loaded" state in a file)
if command -v plutil >/dev/null 2>&1; then
  home="$tmp/h&o|me<x"
  mkdir -p "$home/bin" "$home/Library/Logs/manthan"
  chmod 755 "$home/Library/Logs/manthan"
  printf '#!/bin/sh\n' >"$home/bin/manthan-server"
  chmod +x "$home/bin/manthan-server"
  touch "$home/manthan.toml"
  # shellcheck disable=SC2016
  fake launchctl 'case "$1" in print) [ -e "'"$tmp"'/loaded" ] ;; bootstrap) touch "'"$tmp"'/loaded" ;; bootout) rm -f "'"$tmp"'/loaded" ;; esac'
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
  # the global --config goes before the subcommand (1.F cli.rs)
  [[ "$(plutil -extract ProgramArguments.5 raw "$plist")" == --config ]] || fail "plist --config position"
  [[ "$(plutil -extract ProgramArguments.6 raw "$plist")" == "$home/manthan.toml" ]] || fail "plist config path"
  [[ "$(plutil -extract ProgramArguments.7 raw "$plist")" == serve ]] || fail "plist subcommand"
  called launchctl "^\[bootstrap\]\[gui/$(id -u)\]" || fail "launchctl bootstrap: $(cat "$tmp/launchctl.log")"
  [[ "$(stat -f %Lp "$home/Library/Logs/manthan")" == 755 ]] || fail "installer changed the mode of an existing log dir"
  : >"$tmp/launchctl.log"
  mac_install || fail "macOS reinstall: $(cat "$tmp/out")"
  grep -q "nothing to do" "$tmp/out" || fail "macOS install is not idempotent"
  if called launchctl '^\[boot'; then fail "an unchanged reinstall reloaded the agent"; fi
  mac_install --rust-log debug || fail "macOS reinstall with a change: $(cat "$tmp/out")"
  [[ "$(grep -oE '^\[(bootout|bootstrap)\]' "$tmp/launchctl.log" | tr -d '\n')" == "[bootout][bootstrap]" ]] ||
    fail "a changed reinstall must bootout, wait, then bootstrap: $(cat "$tmp/launchctl.log")"
  attack env HOME="$home" LAUNCHCTL="$tmp/bin/launchctl" deploy/macos/uninstall.sh --dry-run || fail "uninstall dry run"
  [[ -e "$plist" && -e "$tmp/loaded" ]] || fail "uninstall dry run changed something"
  attack env HOME="$home" LAUNCHCTL="$tmp/bin/launchctl" deploy/macos/uninstall.sh || fail "uninstall"
  [[ ! -e "$plist" && ! -e "$tmp/loaded" ]] || fail "uninstall left the plist or the agent"
  attack env HOME="$home" LAUNCHCTL="$tmp/bin/launchctl" deploy/macos/uninstall.sh || fail "second uninstall"
  grep -q "nothing to do" "$tmp/out" || fail "uninstall is not idempotent"
fi

# Exposure: nothing is exposed without the exact flag, and the target is always the server.
# shellcheck disable=SC2016 # the fake's body is shell code for later
fake tailscale 'case "$1" in
  status) printf "{\"BackendState\":\"%s\",\"Self\":{\"DNSName\":\"box.tail0.ts.net.\"}}\n" "$(cat "'"$tmp"'/ts_state")" ;;
  serve) echo "targets: http://127.0.0.1:3000, unix:/path" ;;
esac'
echo Running >"$tmp/ts_state"
expose_ts() { attack env TAILSCALE="$tmp/bin/tailscale" scripts/expose-tailscale.sh "$@"; }
no_funnel() { if called tailscale '^\[funnel\]'; then fail "$1 called tailscale funnel"; fi; }
expose_ts --port 18080 || fail "tailscale dry run: $(cat "$tmp/out")"
grep -q "DRY RUN" "$tmp/out" || fail "tailscale dry run did not say so"
grep -qF 'public_url = "https://box.tail0.ts.net"' "$tmp/out" || fail "tailscale public_url: $(cat "$tmp/out")"
no_funnel "the dry run"
expose_ts --port 18080 --off || fail "tailscale --off dry run"
no_funnel "--off without --apply"
for flag in --yes-expose-publicly=false --yes --yes-expose; do
  if expose_ts --port 18080 "$flag"; then fail "tailscale accepted $flag"; fi
done
no_funnel "a near-miss flag"
# M1: only 127.D.D.D, [::1] or localhost, with a port
for b in 0.0.0.0:18080 127.0.0.1@evil.example:443 127.evil.example:80 '127.0.0.1" # x:80' 127.0.0.256:80 \
  '127.0.0.1:80 ' localhost.evil.example:80 ::1:80 '[::1]:0' 127.0.0.1:99999 'unix:/tmp/a b' unix:@abstract; do
  if expose_ts --bind "$b" --yes-expose-publicly; then fail "tailscale accepted bind '$b'"; fi
done
no_funnel "a refused bind"
if expose_ts --config "$tmp/missing.toml"; then fail "tailscale guessed a port"; fi
echo NeedsLogin >"$tmp/ts_state"
if expose_ts --port 18080 --yes-expose-publicly; then fail "tailscale enabled Funnel while logged out"; fi
no_funnel "a logged-out run"
echo Running >"$tmp/ts_state"
# M3: --port and --bind must match the configuration when it is readable
printf '[server]\nbind = "127.0.0.1:19000"\n' >"$tmp/tcp.toml"
if expose_ts --config "$tmp/tcp.toml" --port 18080 --yes-expose-publicly; then fail "--port accepted against a different server.bind"; fi
if expose_ts --config "$tmp/tcp.toml" --bind 127.0.0.1:18080; then fail "--bind accepted against a different server.bind"; fi
if MANTHAN_SERVER__BIND=0.0.0.0:19000 expose_ts --config "$tmp/tcp.toml" --port 19000; then fail "--port hid a non-loopback env bind"; fi
no_funnel "a mismatched target"
expose_ts --config "$tmp/tcp.toml" --port 19000 || fail "--port matching server.bind: $(cat "$tmp/out")"
# M4: config show is authoritative and must be readable
mkdir -p "$tmp/fakebin"
printf '#!/bin/sh\necho "server.bind = \\"127.0.0.1:19001\\"  # file %s/tcp.toml:2"\n' "$tmp" >"$tmp/fakebin/manthan-server"
printf '#!/bin/sh\necho "bad config" >&2\nexit 2\n' >"$tmp/fakebin/broken"
printf '#!/bin/sh\necho "server.bind = 127.0.0.1:19001"\n' >"$tmp/fakebin/odd"
chmod +x "$tmp/fakebin/"*
expose_ts --config "$tmp/tcp.toml" --bin "$tmp/fakebin/manthan-server" || fail "config show: $(cat "$tmp/out")"
grep -q "127.0.0.1:19001 (from $tmp/fakebin/manthan-server config show" "$tmp/out" || fail "config show not used: $(cat "$tmp/out")"
for b in broken odd; do
  if expose_ts --config "$tmp/tcp.toml" --bin "$tmp/fakebin/$b"; then fail "a $b config show was ignored"; fi
done
printf '[server]\nbind = "unix:data/run/m.sock"\n' >"$tmp/m.toml"
expose_ts --config "$tmp/m.toml" --workdir /srv/m --https-port 8443 --yes-expose-publicly ||
  fail "tailscale enable: $(cat "$tmp/out")"
grep -qxF "[funnel][--bg][--https=8443][unix:/srv/m/data/run/m.sock]" "$tmp/tailscale.log" ||
  fail "tailscale funnel arguments: $(cat "$tmp/tailscale.log")"

# shellcheck disable=SC2016
fake cloudflared 'case " $* " in *" info "*) exit 1 ;; esac'
cf_dir="$tmp/cf"
mkdir "$cf_dir"
expose_cf() { attack env CLOUDFLARED="$tmp/bin/cloudflared" scripts/expose-cloudflare.sh --cf-dir "$cf_dir" "$@"; }
cf_changed() { called cloudflared '\]\[(create|route|run|token)\]'; }
if expose_cf --port 18080; then fail "cloudflare ran without --hostname"; fi
expose_cf --port 18080 --hostname llm.example.test || fail "cloudflare dry run: $(cat "$tmp/out")"
grep -q "DRY RUN" "$tmp/out" || fail "cloudflare dry run did not say so"
grep -qF 'service: "http://127.0.0.1:18080"' "$tmp/out" || fail "cloudflare ingress: $(cat "$tmp/out")"
grep -qF "credentials-file: \"$cf_dir/manthan.json\"" "$tmp/out" || fail "cloudflare config lacks credentials-file"
if cf_changed; then fail "cloudflare dry run changed something"; fi
for flag in --yes-expose-publicly=false --yes; do
  if expose_cf --port 18080 --hostname llm.example.test "$flag"; then fail "cloudflare accepted $flag"; fi
done
if expose_cf --port 18080 --hostname llm.example.test --yes-expose-publicly; then fail "cloudflare ran without login (cert.pem)"; fi
if expose_cf --bind 127.0.0.1@evil.example:443 --hostname llm.example.test; then fail "cloudflare accepted a smuggled host"; fi
if expose_cf --port 18080 --hostname 'a;b'; then fail "cloudflare accepted a bad hostname"; fi
if cf_changed; then fail "cloudflare acted without login or with a bad argument"; fi
touch "$cf_dir/cert.pem"
expose_cf --config "$tmp/m.toml" --workdir /srv/m --hostname llm.example.test --yes-expose-publicly ||
  fail "cloudflare enable: $(cat "$tmp/out")"
for call in "[tunnel][--origincert][$cf_dir/cert.pem][create][--credentials-file][$cf_dir/manthan.json][manthan]" \
  "[tunnel][--origincert][$cf_dir/cert.pem][route][dns][manthan][llm.example.test]" \
  "[tunnel][--config][$cf_dir/manthan.yml][run][manthan]"; do
  grep -qxF "$call" "$tmp/cloudflared.log" || fail "cloudflare missing $call: $(cat "$tmp/cloudflared.log")"
done
grep -qF 'service: "unix:/srv/m/data/run/m.sock"' "$cf_dir/manthan.yml" || fail "cloudflare config file"
if command -v cloudflared >/dev/null 2>&1 && [[ "$(command -v cloudflared)" != "$tmp/bin/cloudflared" ]]; then
  cloudflared tunnel --config "$cf_dir/manthan.yml" ingress validate >/dev/null 2>&1 || fail "real cloudflared rejects the config"
fi

# Linux unit: renders on any OS in --dry-run, refuses values a unit file would interpret and
# working directories it must not take over (H1).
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
if linux_install --config '/etc/m%n.toml'; then fail "linux accepted an unsafe path"; fi
for w in /home/ /var /var/lib /var/lib/manthan/.. /var/lib/./manthan /opt /home/alice relative /; do
  if linux_install --workdir "$w"; then fail "linux accepted --workdir $w"; fi
done
if linux_install --workdir /opt --allow-any-workdir; then fail "linux accepted --workdir /opt with the override"; fi
linux_install --workdir /srv/manthan || fail "linux refused /srv/manthan"
linux_install --workdir /opt/manthan --allow-any-workdir || fail "linux refused the override"
mkdir -p "$tmp/taken/x" "$tmp/empty"
if linux_install --workdir "$tmp/taken" --allow-any-workdir; then fail "linux took over a non-empty directory of another user"; fi
linux_install --workdir "$tmp/empty" --allow-any-workdir || fail "linux refused an empty directory"
grep -q "left as it is" "$tmp/out" || fail "linux did not say it leaves an existing directory alone"
[[ ! -e "$tmp/systemctl.log" ]] || fail "linux dry run called systemctl"
attack deploy/linux/uninstall.sh --dry-run --unit-dir "$tmp/none" || fail "linux uninstall dry run"

# Windows scripts: ASCII, and when pwsh is installed (CI's Windows and Linux runners have it)
# syntax and the exposure phrase.
ps_scripts=(scripts/lib/ops.ps1 scripts/expose-tailscale.ps1 scripts/expose-cloudflare.ps1
  scripts/test-tooling.ps1 deploy/windows/install.ps1 deploy/windows/uninstall.ps1)
if LC_ALL=C grep -n '[^ -~]' "${ps_scripts[@]}"; then fail "PowerShell scripts must be ASCII (Windows PowerShell 5.1 reads BOM-less files as ANSI)"; fi
if command -v pwsh >/dev/null 2>&1; then
  for f in "${ps_scripts[@]}"; do
    # shellcheck disable=SC2016
    # The path goes in through the environment: `-Command` does not pass extra arguments to $args.
    MANTHAN_PS_FILE="$f" pwsh -NoProfile -NonInteractive -Command '$e = $null; [void][System.Management.Automation.Language.Parser]::ParseFile($env:MANTHAN_PS_FILE, [ref]$null, [ref]$e); if ($e) { $e | ForEach-Object { $_.ToString() }; exit 1 }' ||
      fail "PowerShell parse errors in $f"
  done
  : >"$tmp/tailscale.log"
  ps_ts() { attack env TAILSCALE="$tmp/bin/tailscale" pwsh -NoProfile -NonInteractive -File scripts/expose-tailscale.ps1 "$@"; }
  ps_ts -Port 18080 || fail "pwsh tailscale dry run: $(cat "$tmp/out")"
  for args in "-Y" "-Yes" "-ExposePublicly yes" "-ExposePublicly YES-EXPOSE-PUBLICLY" "-Bind 127.0.0.1@evil.example:443 -ExposePublicly yes-expose-publicly"; do
    # shellcheck disable=SC2086 # split on purpose
    if ps_ts -Port 18080 $args; then fail "pwsh tailscale accepted $args"; fi
  done
  no_funnel "pwsh without the phrase"
  ps_ts -Port 18080 -ExposePublicly yes-expose-publicly || fail "pwsh tailscale enable: $(cat "$tmp/out")"
  grep -qxF "[funnel][--bg][http://127.0.0.1:18080]" "$tmp/tailscale.log" || fail "pwsh funnel arguments: $(cat "$tmp/tailscale.log")"
fi

# R3-5: pinned renderer
grep -qE 'mermaid-cli@[0-9]+\.[0-9]+\.[0-9]+"' scripts/render_diagrams.py || fail "mermaid-cli is not pinned"
# Applied migrations never change: sqlx refuses to start a database whose applied migration
# differs from the file, even by a comment. Every migration file must be listed, unchanged, in
# crates/migrations.sha256; a new migration adds its line there.
sha() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
(cd crates && sha -c --quiet migrations.sha256) || fail "a migration file changed; add a new migration instead (crates/migrations.sha256)"
for f in crates/*/migrations/*.sql; do
  grep -qF "  ${f#crates/}" crates/migrations.sha256 || fail "$f is not listed in crates/migrations.sha256"
done
# The worker script on the GPU worker page is the container image's script without its
# container-only parts (secrets from files, a token out of a list, no Tailscale): from the
# helpers to the end they must be the same, and so must the settings they share.
worker=deploy/docker/worker/manthan-worker.sh
page=docs/site/src/content/docs/admin/gpu-worker.md
awk '/^## Step 6/ {s = 1} s && /^```sh$/ && !b {b = 1; next} b && /^```$/ {exit} b' "$page" >"$tmp/page-worker.sh"
grep -q '^#!/bin/sh' "$tmp/page-worker.sh" || fail "no worker script found in $page"
tail_of() { sed -n '/^list() {/,$p' "$1"; }
[[ -n "$(tail_of "$worker")" ]] || fail "$worker has no list() helper"
diff <(tail_of "$tmp/page-worker.sh") <(tail_of "$worker") >"$tmp/worker.diff" ||
  fail "the worker script in $page differs from $worker: $(cat "$tmp/worker.diff")"
# shellcheck disable=SC2016 # the lines are compared as text
for line in 'ENGINE="${ENGINE:-vllm}"            # vllm or sglang' \
  'LORAS="${LORAS:-}"                  # LoRA adapter names, comma separated' \
  ': "${WORKER_URL:?the address the server uses to reach this engine, ending in /v1}" "${MODELS:?}"'; do
  grep -qxF -- "$line" "$tmp/page-worker.sh" || fail "$page lost: $line"
  grep -qxF -- "$line" "$worker" || fail "$worker lost: $line"
done

# No plan labels (workstream or request numbers, phase numbers, review and gap ids) in code,
# comments or user-facing text; they belong in docs/phases and docs/specs. Allowed: applied
# migrations (they can never change) and the docs generator, whose tests hold sample labels.
label_re='\b([Rr]equests? [0-9]{1,3}\b|[Ww]orkstreams? [0-9]|[Pp]hase [0-9]\b|GAP-[0-9]+|[0-9]\.[A-N]\b|R[1-6]-[0-9]+\b)'
label_allow='^(crates/[^/]+/migrations/[^/]+\.sql|crates/manthan-server/src/docs_gen\.rs):'
if git ls-files -z crates web sdk deploy docs/site | xargs -0 grep -nIE "$label_re" -- 2>/dev/null |
  grep -vE "$label_allow"; then
  fail "plan labels in the lines above; say what is meant in plain words"
fi
# The monitoring files: metric names exist in the code, every alert is tested and documented,
# dashboards are well formed. Offline and fast; the promtool checks run in `just deploy-check`.
python3 deploy/monitoring/check-files.py >/dev/null || fail "deploy/monitoring/check-files.py"

echo "tooling checks passed"
