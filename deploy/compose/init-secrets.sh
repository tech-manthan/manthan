#!/bin/sh
# Makes the secret files compose.yaml mounts, under ./secrets next to this script. Runs once:
# a file that exists is kept, so running it again never changes a password or key in use.
# Needs openssl. The Cloudflare Tunnel token is not made here: paste it into
# secrets/cloudflare_tunnel_token yourself (documentation: Deploy > Cloudflare Tunnel).
#
# Permissions: the directory is 0700 (only you), the files 0644, because each container reads
# its secret as its own user (server 10001, Postgres 70, Valkey 999), and Docker mounts the file
# with the permissions it has here.
set -eu
cd "$(dirname "$0")"
command -v openssl >/dev/null 2>&1 || { echo "init-secrets: openssl is needed" >&2; exit 1; }
umask 022
mkdir -p secrets
chmod 700 secrets


put() { # put NAME: write standard input to secrets/NAME unless it exists
  if [ -e "secrets/$1" ]; then
    cat > /dev/null
    echo "kept   secrets/$1"
  else
    cat > "secrets/$1.tmp" && chmod 644 "secrets/$1.tmp" && mv "secrets/$1.tmp" "secrets/$1"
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
[ -e secrets/cloudflare_tunnel_token ] || { : > secrets/cloudflare_tunnel_token; chmod 644 secrets/cloudflare_tunnel_token; }

echo "init-secrets: done; files are in ./secrets"
