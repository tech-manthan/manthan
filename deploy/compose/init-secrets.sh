#!/bin/sh
# Makes the secret files compose.yaml mounts, under ./secrets next to this script. Runs once:
# a file that exists is kept, so running it again never changes a password or key in use.
# Needs openssl. The Cloudflare Tunnel token is not made here: paste it into
# secrets/cloudflare_tunnel_token yourself (documentation: Deploy > Cloudflare Tunnel).
#
# Permissions: the folder is 0700 and every file 0600. Each container reads its secret as its own
# user (server 10001, Postgres 70, Valkey 999, cloudflared 65532). Docker Desktop (macOS,
# Windows) lets them read your files as they are. On Linux, Docker mounts the files with their
# real owner, so run this script with sudo there: it then gives each file to the user of the
# container that reads it. Without sudo on Linux the files are made 0644 instead (still inside
# the 0700 folder) and the script says so.
set -eu
cd "$(dirname "$0")"
command -v openssl >/dev/null 2>&1 || { echo "init-secrets: openssl is needed" >&2; exit 1; }
umask 077
mkdir -p secrets
chmod 700 secrets

# Which container user reads each file, for Linux.
owner_of() {
  case "$1" in
    postgres_password) echo 70 ;;
    valkey_password) echo 999 ;;
    cloudflare_tunnel_token) echo 65532 ;;
    worker_token) echo 0 ;;
    *) echo 10001 ;;
  esac
}
fix_mode() { # fix_mode FILE NAME
  if [ "$(uname -s)" = Linux ]; then
    if [ "$(id -u)" = 0 ]; then
      chown "$(owner_of "$2"):$(owner_of "$2")" "$1" && chmod 600 "$1"
    else
      chmod 644 "$1"
    fi
  else
    chmod 600 "$1"
  fi
}


put() { # put NAME: write standard input to secrets/NAME unless it exists
  if [ -e "secrets/$1" ]; then
    cat > /dev/null
    echo "kept   secrets/$1"
  else
    cat > "secrets/$1.tmp" && fix_mode "secrets/$1.tmp" "$1" && mv "secrets/$1.tmp" "secrets/$1"
    echo "made   secrets/$1"
  fi
}
hex() { openssl rand -hex 32; }

hex | put postgres_password
hex | put valkey_password
hex | put proxy_secret
hex | put engine_key
openssl rand -base64 32 | put sealing_key
openssl genpkey -algorithm ed25519 2>/dev/null | put jwt_key
# One token for the vllm service; worker_tokens is the server's list (comma separated).
hex | put worker_token
tr -d '\n' < secrets/worker_token | put worker_tokens

# Addresses that hold a password are made from the passwords above.
printf 'postgres://manthan:%s@postgres:5432/manthan\n' "$(cat secrets/postgres_password)" | put database_url
printf 'redis://:%s@valkey:6379/0\n' "$(cat secrets/valkey_password)" | put valkey_url
# An empty placeholder, so compose can start without the tunnel profile.
[ -e secrets/cloudflare_tunnel_token ] || { : > secrets/cloudflare_tunnel_token; fix_mode secrets/cloudflare_tunnel_token cloudflare_tunnel_token; }

if [ "$(uname -s)" = Linux ] && [ "$(id -u)" != 0 ]; then
  echo "init-secrets: new files are 0644 (readable inside the 0700 folder) because this is Linux" >&2
  echo "  without sudo; run 'sudo $0' on a fresh secrets folder to give each file to its container user." >&2
fi
echo "init-secrets: done; files are in ./secrets"
