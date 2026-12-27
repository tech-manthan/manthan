# deploy/compose

Manthan Server on one machine with Docker Compose: Caddy (TLS), the server, Postgres, Valkey,
and either llama.cpp on the CPU (profile `cpu`) or vLLM on an NVIDIA GPU (profile `gpu`); a
Cloudflare Tunnel connector in profile `tunnel`. Guide: the docs site, **Deploy with containers
> Docker Compose** (`docs/site/src/content/docs/deploy/compose.md`).

```bash
cp .env.example .env && ./init-secrets.sh
docker compose --profile cpu up -d --build
docker compose exec -T server-cpu manthan-server admin create-user --email <you@example.com> --admin --password-stdin
```

| File | Purpose |
|---|---|
| `compose.yaml` | The stack. Secrets are files under `secrets/` mounted at `/run/secrets`; Postgres and Valkey are on an internal network |
| `.env.example` | Every setting of the stack, with example values |
| `init-secrets.sh` | Makes the secret files once (never overwrites) |
| `Caddyfile` | TLS, streaming, the proxy secret, `/internal/` closed, the tunnel listener |
| `config/cpu.toml`, `config/gpu.toml` | Models and flag defaults per profile |

`secrets/` and `.env` are git-ignored; back them up.

The server answers only the host of `public_url`, `exposure.extra_origins` and loopback names
(other hosts get `421 misdirected_request`). Workers inside the stack reach it through the
`Caddyfile`'s worker listener, which sets `Host: localhost`. Instead, you can list the service
name in `server.internal_hosts` (for example `internal_hosts = ["manthan"]` in `[server]`) and
call the server directly.
