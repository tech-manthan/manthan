---
title: Docker Compose
description: Run Manthan Server on one machine with Docker Compose - Caddy for HTTPS, Postgres, Valkey, and a small model on the CPU or vLLM on an NVIDIA GPU.
sidebar:
  order: 3
---

The files are in `deploy/compose` of the repository. The stack:

| Service | Image | What it does |
|---|---|---|
| `caddy` | `caddy` | the only published ports (80 and 443): HTTPS with an automatic certificate, streaming-friendly proxying to the server |
| `server-cpu` (profile `cpu`) | `manthan-server` | the server, running a GGUF model with llama.cpp on the CPU |
| `server-gpu` (profile `gpu`) | `manthan-server` slim | the server, with the model served by `vllm` |
| `vllm` (profile `gpu`) | `manthan-worker` | vLLM on an NVIDIA GPU, registered with the server as a worker |
| `postgres` | `postgres` | the database, on an internal network with no route out |
| `valkey` | `valkey` | shared rate limits and sign-in state, so the server can run as several replicas |
| `cloudflared` (profile `tunnel`) | `cloudflare/cloudflared` | optional [Cloudflare Tunnel](../cloudflare-tunnel/) |

Postgres and Valkey are never published on the host. Secrets are files in `deploy/compose/secrets`,
mounted at `/run/secrets` inside the containers; neither `compose.yaml` nor `.env` holds one.

## What you need

- Docker Engine 24 or newer with Compose v2 (`docker compose version`), or Docker Desktop.
- `openssl` (for the secrets).
- For the `cpu` profile: a GGUF model file. 4 GB of memory is enough for a model of about
  1 billion parameters; a 4-8B model in Q4 needs 8 GB or more.
- For the `gpu` profile: Linux with an NVIDIA card, the NVIDIA driver and the
  [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html)
  (`docker run --rm --gpus all ubuntu nvidia-smi` must work).
- To serve a domain: its DNS record pointing at this machine, and ports 80 and 443 reachable
  from the internet. Without that, use `localhost` to try it, or the Cloudflare Tunnel.

## Step 1: settings

```bash
cd deploy/compose
cp .env.example .env
```

Edit `.env`. The lines that matter first:

| Variable | Example | What it is |
|---|---|---|
| `MANTHAN_PUBLIC_URL` | `https://llm.example.com` | the URL people use. Every link the server makes is built from it |
| `MANTHAN_SITE_ADDRESS` | `llm.example.com` | what Caddy serves. A domain gets a Let's Encrypt certificate; `localhost` gets Caddy's own local one |
| `MANTHAN_PUBLISH_ADDRESS` | `0.0.0.0` | host address of the published ports; `127.0.0.1` keeps them on this machine |
| `MANTHAN_HTTP_PORT`, `MANTHAN_HTTPS_PORT` | `80`, `443` | the published ports (a domain certificate needs 80 and 443) |
| `MANTHAN_CPU_MODEL_FILE` | `/srv/models/model-q4_k_m.gguf` | the GGUF file for the `cpu` profile, mounted read-only |
| `MANTHAN_GPU_MODEL` | `Qwen/Qwen3-4B` | the Hugging Face model vLLM downloads, for the `gpu` profile |

To try it on your own computer first, keep the example values: `https://localhost:8443`,
Caddy on `127.0.0.1` ports 8088 and 8443.

The model's name, context size and the flag defaults are in `config/cpu.toml` and
`config/gpu.toml` (models cannot be set through variables). Change `name` there to the model id
clients should ask for; for the `gpu` profile it must equal `MANTHAN_GPU_MODEL_NAME`.

## Step 2: secrets

```bash
./init-secrets.sh
```

It makes, once, in `secrets/`: the Postgres and Valkey passwords and the URLs that contain
them, the JWT signing key, the sealing key, the proxy secret Caddy sends to the server, a worker
token and the engine key. Running it again keeps every existing file. The folder is 0700 and
the files 0600. On Linux run it with `sudo` (`sudo ./init-secrets.sh`): Docker mounts the files
with their real owner there, so the script gives each one to the user of the container that
reads it (server 10001, Postgres 70, Valkey 999, cloudflared 65532). Without `sudo` on Linux it
makes them 0644 inside the 0700 folder and says so; `doctor` then reports them. Docker Desktop
(macOS, Windows) needs neither. **Back up `secrets/`**: without `jwt_key` everyone signs in again, and without
`sealing_key` authenticator apps and stored provider secrets cannot be opened.

## Step 3: start

```bash
docker compose --profile cpu up -d --build      # or: --profile gpu
docker compose ps
```

`--build` builds the images from the repository the first time (see
[Container images](../docker/)); with images from a registry, set `MANTHAN_SERVER_IMAGE` (and
`MANTHAN_SERVER_IMAGE_SLIM`, `MANTHAN_WORKER_IMAGE`) in `.env` and leave `--build` out.

Wait until `docker compose ps` shows the server and Caddy as `healthy`. The server applies the
database migrations at start (`MANTHAN_AUTO_MIGRATE=true`). In the `gpu` profile the first start
downloads the model; follow it with `docker compose logs -f vllm`.

## Step 4: first admin

```bash
docker compose exec -T server-cpu manthan-server admin create-user \
  --email <you@example.com> --admin --password-stdin <<< '<a long password>'
```

(`server-gpu` in the `gpu` profile.) Open the public URL and sign in. For `localhost` your browser
warns about Caddy's local certificate the first time; that is expected. Then make an API key on
the **API keys** page and try it:

```bash
curl -s "$MANTHAN_PUBLIC_URL/v1/chat/completions" \
  -H "Authorization: Bearer $API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"cpu-chat","messages":[{"role":"user","content":"Say hello"}]}'
```

(`MANTHAN_PUBLIC_URL` and `API_KEY` are your shell's variables here; add `-k` for the `localhost`
certificate, or pass Caddy's local root certificate:
`docker compose cp caddy:/data/caddy/pki/authorities/local/root.crt caddy-root.crt` and
`curl --cacert caddy-root.crt ...`.)

## How the pieces fit

- Caddy sends every request to the server with the header `X-Manthan-Proxy-Secret` from
  `secrets/proxy_secret`. The server believes the client address Caddy forwards
  (`X-Forwarded-For`) only with that header and only from Caddy's fixed address
  (`MANTHAN_CADDY_ADDRESS`), so per-address limits and the audit log see real addresses.
- Streams are passed on token by token (`flush_interval -1`); there is no time limit on a
  response, so long answers are not cut.
- Paths under `/internal/` (worker registration) are not served on the public ports. The `vllm`
  service registers through a second Caddy listener that only containers of the stack reach
  (`MANTHAN_WORKER_LISTEN_PORT`). A GPU machine elsewhere
  registers over a private network instead ([GPU worker](../../admin/gpu-worker/)).
- `MANTHAN_CLUSTER_MODE=cluster` keeps shared state in Valkey, so more server replicas work:
  `docker compose --profile cpu up -d --scale server-cpu=2`. Caddy looks the replicas up by name
  every few seconds and sends each request to the least busy one. Each replica of `server-cpu` runs its
  own llama.cpp, so it needs memory for its own copy of the model.

## Everyday commands

| Task | Command |
|---|---|
| Logs | `docker compose logs -f server-cpu` |
| Health of everything | `docker compose ps` |
| Server checks | `docker compose exec server-cpu manthan-server doctor --offline` |
| A flag | `docker compose exec server-cpu manthan-server flags set auth.signup.mode open` |
| Stop, keep data | `docker compose --profile cpu down` |
| Stop and **delete all data** | `docker compose --profile cpu down -v` |

Updating and backing up: [Upgrades and backups with containers](../upgrades-and-backups/).

## Troubleshooting

- **`set MANTHAN_PUBLIC_URL in .env`**: `.env` is missing or not in `deploy/compose`.
- **The server restarts with "secret … file":** run `./init-secrets.sh`; check that `secrets/`
  has the files.
- **Caddy cannot get a certificate:** the domain must point at this machine and ports 80 and
  443 must be reachable from the internet (`docker compose logs caddy`).
- **`Pool overlaps with other one on this address space`:** the stack's network collides with
  one of yours; set `MANTHAN_EDGE_SUBNET` and `MANTHAN_CADDY_ADDRESS` to another range.
- **`model_unavailable` in the `gpu` profile:** vLLM is still loading (`docker compose logs vllm`),
  or `MANTHAN_GPU_MODEL_NAME` is not the `name` in `config/gpu.toml`.
