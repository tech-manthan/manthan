#!/usr/bin/env bash
# Manthan: download the test models (GGUF) into the models directory, with
# SHA-256 verification. Files are pinned to a Hugging Face repo commit; the
# expected hashes are the LFS sha256 values Hugging Face publishes for those
# commits (see docs/specs/test-models.md).
#
# Usage: scripts/download-models.sh [all|<name>...]     (default: all)
#        scripts/download-models.sh --list
#        scripts/download-models.sh --verify            verify present files only
#
# Names: main, vision-mmproj, embed, tiny     "all" = these four (~4.6 GB)
#        smart, alt-dense                     optional alternates (5.7 GB, 2.5 GB)
#        rerank, whisper                      optional reranker and speech model (0.6 GB, 0.15 GB)
#        everything                           all eight (~13.6 GB)
#
# Environment:
#   MANTHAN_MODELS_DIR  target directory (default: <repo root>/models; git-ignored)
#   HF_ENDPOINT         Hugging Face base URL (default: https://huggingface.co)
#   HF_TOKEN            optional bearer token (not needed for these public repos)
#
# A file that is already present with the right hash is skipped. A download goes
# to a fresh temporary file in the models directory and is only renamed after the
# hash matches. Symlinks are refused, and so is a models directory that other
# users can write to. Interrupted downloads start again from the beginning.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MODELS_DIR="${MANTHAN_MODELS_DIR:-$REPO_ROOT/models}"
HF_ENDPOINT="${HF_ENDPOINT:-https://huggingface.co}"
[[ "$HF_ENDPOINT" == https://* ]] || {
  echo "error: HF_ENDPOINT must start with https:// (HF_TOKEN would travel in cleartext)" >&2
  exit 1
}

# name | repo | commit | file | bytes | sha256
# Keep in sync with docs/specs/test-models.md.
MODELS=(
  # Default chat/coding/tool-calling model (also the vision model with vision-mmproj).
  "main|unsloth/Qwen3.5-4B-GGUF|e87f176479d0855a907a41277aca2f8ee7a09523|Qwen3.5-4B-Q4_K_M.gguf|2740937888|00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4"
  # Vision projector for "main" (load with --mmproj, on demand).
  "vision-mmproj|unsloth/Qwen3.5-4B-GGUF|e87f176479d0855a907a41277aca2f8ee7a09523|mmproj-F16.gguf|672423616|cd88edcf8d031894960bb0c9c5b9b7e1fea6ebee02b9f7ce925a00d12891f864"
  "embed|Qwen/Qwen3-Embedding-0.6B-GGUF|370f27d7550e0def9b39c1f16d3fbaa13aa67728|Qwen3-Embedding-0.6B-Q8_0.gguf|639150592|06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439"
  "tiny|unsloth/Qwen3.5-0.8B-GGUF|6ab461498e2023f6e3c1baea90a8f0fe38ab64d0|Qwen3.5-0.8B-Q4_K_M.gguf|532517120|bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517"
  # Optional: higher-quality, ~2x slower alternate to "main".
  "smart|unsloth/Qwen3.5-9B-GGUF|3885219b6810b007914f3a7950a8d1b469d598a5|Qwen3.5-9B-Q4_K_M.gguf|5680522464|03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8"
  # Optional: dense-attention alternate (different chat template family; comparison).
  "alt-dense|unsloth/Qwen3-4B-Instruct-2507-GGUF|a06e946bb6b655725eafa393f4a9745d460374c9|Qwen3-4B-Instruct-2507-Q4_K_M.gguf|2497281120|3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597"
  # Optional: reranker for POST /v1/rerank (Apache-2.0; llama-server --reranking).
  "rerank|ggml-org/Qwen3-Reranker-0.6B-Q8_0-GGUF|a02f48bb4f057028298c21fa033da2b30d7742d5|qwen3-reranker-0.6b-q8_0.gguf|639153184|22c9979ce4fbcdc5acdc310c6641c32797eff1aa980b8f7a2db8a8ea23429a48"
  # Optional: English speech model for POST /v1/audio/transcriptions (MIT; whisper.cpp format, not GGUF).
  "whisper|ggerganov/whisper.cpp|5359861c739e955e79d9a303bcbc70fb988958b1|ggml-base.en.bin|147964211|a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002"
)
DEFAULT_SET=(main vision-mmproj embed tiny)

log() { printf '==> %s\n' "$*"; }
die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

# Local file name: <repo owner>__<repo name>__<file>, so files with the same
# name from different repos (e.g. mmproj-F16.gguf) never collide.
local_name() { printf '%s__%s' "${1//\//__}" "$2"; }

sha256_of() { shasum -a 256 "$1" | awk '{print $1}'; }

human() { awk -v b="$1" 'BEGIN { printf "%.2f GB", b / 1e9 }'; }

command -v curl >/dev/null 2>&1 || die "curl is required"
command -v perl >/dev/null 2>&1 || die "perl is required"
command -v shasum >/dev/null 2>&1 || die "shasum is required"

list() {
  local entry name repo rev file bytes sha
  for entry in "${MODELS[@]}"; do
    IFS='|' read -r name repo rev file bytes sha <<<"$entry"
    printf '%-14s %-32s %-34s %10s  rev %s\n' "$name" "$repo" "$file" "$(human "$bytes")" "${rev:0:12}"
  done
}

# verify_file <path> <bytes> <sha256> -> 0 if valid
# check_dir: the models dir must be a real directory that only its owner can write.
check_dir() {
  [[ ! -L "$MODELS_DIR" ]] || die "models dir is a symlink: $MODELS_DIR"
  [[ -d "$MODELS_DIR" && -O "$MODELS_DIR" ]] || die "models dir is not a directory you own: $MODELS_DIR"
  local mode
  # GNU first: GNU `stat -f` is "file system status" and prints a line before it fails.
  mode="$(stat -c %a "$MODELS_DIR" 2>/dev/null || stat -f %Lp "$MODELS_DIR")"
  (((8#$mode & 8#022) == 0)) || die "models dir is group- or world-writable (mode $mode): $MODELS_DIR"
}

# The temporary file of the download in progress, removed on any exit.
TMP_PART=""
trap '[[ -z "$TMP_PART" ]] || rm -f "$TMP_PART"' EXIT

verify_file() {
  local path="$1" bytes="$2" sha="$3" actual_size
  [[ -f "$path" ]] || return 1
  actual_size="$(stat -c %s "$path" 2>/dev/null || stat -f %z "$path")"
  [[ "$actual_size" == "$bytes" ]] || return 1
  [[ "$(sha256_of "$path")" == "$sha" ]]
}

fetch() {
  local name="$1" repo="$2" rev="$3" file="$4" bytes="$5" sha="$6"
  local dest part url actual
  dest="$MODELS_DIR/$(local_name "$repo" "$file")"
  [[ ! -L "$dest" && ! -L "$dest.part" ]] || die "$name: refusing a symlink at $dest[.part]"
  [[ ! -d "$dest" ]] || die "$name: is a directory: $dest"

  if verify_file "$dest" "$bytes" "$sha"; then
    log "$name: present and verified ($(basename "$dest"))"
    return 0
  fi
  if [[ -f "$dest" ]]; then
    log "$name: present but hash/size mismatch, re-downloading"
    rm -f "$dest"
  fi

  url="$HF_ENDPOINT/$repo/resolve/$rev/$file"
  log "$name: downloading $repo@${rev:0:12}/$file ($(human "$bytes"))"
  local -a auth=()
  if [[ -n "${HF_TOKEN:-}" ]]; then auth=(-H "Authorization: Bearer $HF_TOKEN"); fi
  # mktemp creates the file itself (O_EXCL, 0600), so nobody can plant a link there.
  part="$(mktemp "$MODELS_DIR/.download.XXXXXX")"
  TMP_PART="$part"
  curl --fail --location --retry 3 --retry-delay 2 \
    --proto '=https' --proto-redir '=https' --tlsv1.2 \
    ${auth[@]+"${auth[@]}"} -o "$part" "$url"

  actual="$(sha256_of "$part")"
  if [[ "$actual" != "$sha" ]]; then
    rm -f "$part"
    die "$name: SHA-256 mismatch (expected $sha, got $actual); partial file removed"
  fi
  # rename(2) replaces a link instead of following it; `mv` would move into a linked directory.
  perl -e 'rename($ARGV[0], $ARGV[1]) or die "rename: $!\n"' "$part" "$dest"
  TMP_PART=""
  log "$name: verified sha256 $sha"
}

verify_only() {
  local entry name repo rev file bytes sha dest bad=0
  for entry in "${MODELS[@]}"; do
    IFS='|' read -r name repo rev file bytes sha <<<"$entry"
    dest="$MODELS_DIR/$(local_name "$repo" "$file")"
    if verify_file "$dest" "$bytes" "$sha"; then
      log "$name: OK"
    elif [[ -f "$dest" ]]; then
      log "$name: BAD (size or sha256 mismatch)"
      bad=1
    else
      log "$name: missing"
    fi
  done
  return "$bad"
}

main() {
  case "${1:-all}" in
    --list)
      list
      return 0
      ;;
    --verify)
      verify_only
      return
      ;;
    -h | --help)
      sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'
      return 0
      ;;
  esac

  local -a wanted=()
  if [[ $# -eq 0 || "$1" == "all" ]]; then
    wanted=("${DEFAULT_SET[@]}")
  elif [[ "$1" == "everything" ]]; then
    local e
    for e in "${MODELS[@]}"; do wanted+=("${e%%|*}"); done
  else
    wanted=("$@")
  fi

  local want entry name repo rev file bytes sha found
  for want in "${wanted[@]}"; do
    found=0
    for entry in "${MODELS[@]}"; do [[ "${entry%%|*}" == "$want" ]] && found=1; done
    [[ "$found" -eq 1 ]] || die "unknown model name '$want' (see --list)"
  done

  [[ -e "$MODELS_DIR" || -L "$MODELS_DIR" ]] || (umask 077 && mkdir -p "$MODELS_DIR")
  check_dir
  log "models dir: $MODELS_DIR"

  for want in "${wanted[@]}"; do
    for entry in "${MODELS[@]}"; do
      IFS='|' read -r name repo rev file bytes sha <<<"$entry"
      if [[ "$name" == "$want" ]]; then
        fetch "$name" "$repo" "$rev" "$file" "$bytes" "$sha"
      fi
    done
  done
  log "done"
}

main "$@"
