#!/usr/bin/env bash
# Manthan: set up a macOS (Apple Silicon) development machine.
#
# Installs, via Homebrew, the tools the repo expects: llama.cpp (llama-server),
# just, sqlx-cli, oha (HTTP load testing) and node. Checks the Rust toolchain
# (rustup) and installs the toolchain pinned in rust-toolchain.toml.
#
# Idempotent: anything already on PATH is skipped. Never uses sudo.
#
# Usage: scripts/setup-mac.sh            install what is missing, print versions
#        scripts/setup-mac.sh --check    only report; install nothing (exit 1 if something is missing)
set -euo pipefail

CHECK_ONLY=0
case "${1:-}" in
  --check) CHECK_ONLY=1 ;;
  -h | --help)
    sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'
    exit 0
    ;;
  "") ;;
  *)
    echo "unknown argument: $1 (try --help)" >&2
    exit 2
    ;;
esac

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

log() { printf '==> %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "This script is for macOS. On Linux, install the same tools with your package manager." >&2
  exit 1
fi
if [[ "$(uname -m)" != "arm64" ]]; then
  warn "not Apple Silicon ($(uname -m)); llama.cpp will run without Metal acceleration."
fi
if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
  echo "Do not run this script as root or with sudo." >&2
  exit 1
fi

if ! command -v brew >/dev/null 2>&1; then
  echo "Homebrew is required: https://brew.sh (install it, then re-run this script)." >&2
  exit 1
fi

missing=0

# ensure <binary> <brew formula>
ensure() {
  local bin="$1" formula="$2"
  if command -v "$bin" >/dev/null 2>&1; then
    log "$bin: already installed ($(command -v "$bin"))"
    return 0
  fi
  if [[ "$CHECK_ONLY" -eq 1 ]]; then
    warn "$bin: missing (brew install $formula)"
    missing=1
    return 0
  fi
  log "$bin: installing Homebrew formula '$formula'"
  brew install "$formula"
}

ensure llama-server llama.cpp
ensure just just
ensure sqlx sqlx-cli
ensure oha oha
ensure node node

# Rust: rustup manages the toolchain; rust-toolchain.toml pins the channel.
if ! command -v rustup >/dev/null 2>&1; then
  if [[ "$CHECK_ONLY" -eq 1 ]]; then
    warn "rustup: missing (brew install rustup, or https://rustup.rs)"
    missing=1
  else
    log "rustup: installing Homebrew formula 'rustup'"
    brew install rustup
    # Homebrew's rustup is keg-only on some versions; make it usable for this run.
    rustup_prefix="$(brew --prefix rustup)"
    if ! command -v rustup >/dev/null 2>&1 && [[ -x "$rustup_prefix/bin/rustup" ]]; then
      export PATH="$rustup_prefix/bin:$PATH"
      warn "add $rustup_prefix/bin to your PATH"
    fi
  fi
fi

if command -v rustup >/dev/null 2>&1; then
  if [[ -f "$REPO_ROOT/rust-toolchain.toml" ]]; then
    if [[ "$CHECK_ONLY" -eq 1 ]]; then
      log "rust toolchain (from rust-toolchain.toml): $(cd "$REPO_ROOT" && rustup show active-toolchain 2>&1 || true)"
    else
      # With no arguments, rustup installs the toolchain (and components) named in
      # rust-toolchain.toml; a no-op when it is already installed.
      log "rust: ensuring the toolchain from rust-toolchain.toml"
      (cd "$REPO_ROOT" && rustup toolchain install >/dev/null)
    fi
  fi
fi

if [[ "$missing" -ne 0 ]]; then
  echo "Some tools are missing; run scripts/setup-mac.sh without --check to install them." >&2
  exit 1
fi

# Print versions (first line of each). Failures here are reported, not fatal.
version() {
  local name="$1"
  shift
  local out
  if out="$("$@" 2>&1)"; then
    printf '  %-13s %s\n' "$name" "$(printf '%s\n' "$out" | grep -m1 -v '^$')"
  else
    printf '  %-13s %s\n' "$name" "NOT WORKING: $(printf '%s\n' "$out" | head -n1)"
  fi
}

echo
log "versions"
# llama-server prints its version on stderr, after Metal device lines; keep the 'version:' line.
printf '  %-13s %s\n' "llama-server" "$(llama-server --version 2>&1 | grep -m1 '^version' || echo 'NOT WORKING')"
version just just --version
version sqlx sqlx --version
version oha oha --version
version node node --version
version rustup rustup --version
(cd "$REPO_ROOT" && version rustc rustc --version)
(cd "$REPO_ROOT" && version cargo cargo --version)

echo
log "done. Next: scripts/download-models.sh (fetches the test models into models/)"
