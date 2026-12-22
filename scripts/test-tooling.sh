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

# R3-5: pinned renderer
grep -qE 'mermaid-cli@[0-9]+\.[0-9]+\.[0-9]+"' scripts/render_diagrams.py || fail "mermaid-cli is not pinned"
echo "tooling checks passed"
