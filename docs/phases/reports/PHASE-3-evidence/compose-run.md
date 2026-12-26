# Docker Compose stack, cpu profile, on the test Mac (2026-12-26)

Packaging workstream (3.E). Machine: MacBook Air M4, Docker Desktop 29.7.2 (Linux VM aarch64,
10 CPUs, 8 GB), Docker Compose v5.5.0. Image built locally for `linux/arm64`; nothing pushed.
Host ports 18088/18443 on 127.0.0.1 only (8080 and 5432 untouched; the compose Postgres has no
published port). Model: the tiny test model `Qwen3.5-0.8B-Q4_K_M.gguf` from the repository's
`models/` folder, mounted read-only into the container (not copied into an image).

## 1. Image build

```text
$ docker buildx build --platform linux/arm64 -f deploy/docker/Dockerfile --target server \
    -t manthan-server:local --load .
...
#33 346.7     Finished `release` profile [optimized] target(s) in 5m 46s
exit 0                                    # whole build about 10 minutes, cold cache

$ docker images manthan-server
IMAGE                       DISK USAGE   CONTENT SIZE
manthan-server:local        341MB        86.5MB     # with llama.cpp (CPU build b13709)
manthan-server:local-slim   288MB        70.4MB     # without

$ docker image inspect manthan-server:local --format '{{.Architecture}} {{.Os}} {{.Config.User}}'
arm64 linux 10001:10001
```

First run found that `llama-server` could not load its libraries (the server starts sidecars
with an empty environment, so `LD_LIBRARY_PATH` cannot help); fixed by listing
`/opt/llama.cpp` in `/etc/ld.so.conf.d` and running `ldconfig`. After the fix:

```text
$ docker run --rm --entrypoint env manthan-server:local -i /opt/llama.cpp/llama-server --version
version: 1.2.0-dev (build 13709, commit 4d2408eae)
built with GNU 15.2.0 for Linux aarch64
```

Single container, SQLite in the volume:

```text
$ docker run -d -p 127.0.0.1:18090:8080 -e MANTHAN_EXPOSURE__PUBLIC_URL=http://localhost:18090 \
    -e MANTHAN_DATABASE__AUTO_MIGRATE=true manthan-server:local
$ curl -s http://127.0.0.1:18090/healthz
{"status":"ok"}
$ docker inspect -f '{{.State.Health.Status}}' <container>
healthy
```

## 2. Stack up

```text
$ cd deploy/compose
$ cp .env.example .env   # then: public URL https://localhost:18443, ports 18088/18443,
                         # MANTHAN_CPU_MODEL_FILE=<repo>/models/unsloth__Qwen3.5-0.8B-GGUF__Qwen3.5-0.8B-Q4_K_M.gguf,
                         # COMPOSE_PROJECT_NAME=manthan-packaging-test
$ ./init-secrets.sh
made   secrets/postgres_password
...
init-secrets: done; files are in ./secrets
$ docker compose --profile cpu up -d
 Container manthan-packaging-test-valkey-1 Healthy
 Container manthan-packaging-test-postgres-1 Healthy
 Container manthan-packaging-test-server-cpu-1 Healthy
 Container manthan-packaging-test-caddy-1 Started
$ docker compose --profile cpu ps
SERVICE      STATUS                    PORTS
caddy        Up 15 seconds (healthy)   127.0.0.1:18088->80/tcp, 127.0.0.1:18443->443/tcp, 127.0.0.1:18443->443/udp
postgres     Up 26 seconds (healthy)   5432/tcp
server-cpu   Up 20 seconds (healthy)   8080/tcp
valkey       Up 26 seconds (healthy)   6379/tcp
```

Server log: migrations applied on Postgres, cluster mode with Valkey, `manthan-server is ready`
with `public_url: https://localhost:18443/`. The llama.cpp sidecar inside the container:

```text
/opt/llama.cpp/llama-server --host 127.0.0.1 --port 46361 -m /models/cpu-model.gguf --alias cpu-chat
  --no-webui --metrics --fit off --ctx-size 8192 --parallel 2 --n-gpu-layers 0 --jinja
```

## 3. Admin, sign-in, API key, chat through Caddy

```text
$ docker compose exec -T server-cpu manthan-server admin create-user --email admin@example.com \
    --name Admin --admin --password-stdin < <password file>
created usr_01mas6y8z0enhaqee6sydws682 <admin@example.com> as Admin

$ curl -sk https://localhost:18443/healthz        -> 200
$ curl -sk https://localhost:18443/readyz         -> 200 {"status":"ready"}
$ curl -sk -X POST https://localhost:18443/internal/workers/register   -> 404 (closed at Caddy)
$ POST https://localhost:18443/auth/login (token_delivery body)        -> 200
$ POST https://localhost:18443/v1/me/api-keys                          -> 201
$ GET  https://localhost:18443/v1/models                               -> ['cpu-chat']

$ curl -sk https://localhost:18443/v1/chat/completions -H "Authorization: Bearer $KEY" \
    -d '{"model":"cpu-chat","max_tokens":1500,"messages":[{"role":"user","content":"What is the capital of France? Answer in one short sentence."}]}'
chat: 200 in 17.6s
content: 'Paris is the capital of France.'        # plus 3,825 characters of reasoning_content
finish: stop

$ curl -skN ... '"stream":true,"max_tokens":60'
stream: 200 first byte 0.009s total 0.83s; 60 data: lines ending with data: [DONE]
```

(A first try with `max_tokens: 200` returned an empty `content`: the thinking model spent all
200 tokens on `reasoning_content`. That is the model, not the stack.)

## 4. Client address and the proxy secret

```text
audit_log after the requests above:
auth.login.success|172.30.250.1      # the client as Caddy saw it (Docker Desktop's port forward),
api_key.create|172.30.250.1          # not Caddy's own 172.30.250.10

# Spoofed headers through Caddy (X-Forwarded-For 203.0.113.8, CF-Connecting-IP 203.0.113.9):
auth.login.failure|172.30.250.1      # ignored: Caddy replaces X-Forwarded-For, drops CF-Connecting-IP

# From another container straight to the server (Host "manthan:8080"), without the proxy secret:
wget: server returned error: HTTP/1.1 421 Misdirected Request
```

The 421 is the server's host check (it answers only for the public URL's host and loopback
names), found again on Kubernetes (see helm-kind-run.md). It meant the `vllm` worker of the
`gpu` profile, which called `http://manthan:8080`, would have been refused too; it now registers
through an internal Caddy listener that sets `Host: localhost` (section 8).

## 5. Two replicas

```text
$ docker compose --profile cpu up -d --scale server-cpu=2
server-cpu-1 Up (healthy), server-cpu-2 Up (healthy)
10 parallel chat requests: 200 x4, 429 x6 (the plan's concurrency limit)
requests seen: server-cpu-1 14, server-cpu-2 5
```

The first try sent everything to replica 1 (Caddy kept one upstream address); the Caddyfile now
uses `dynamic a` upstreams with `least_conn`, which gave the spread above.

## 6. Secret file permissions and doctor

The first version of `init-secrets.sh` made the files 0644; `doctor` failed `jwt_key` and
`sealing_key` (expected 0600). The script now makes them 0600 (on Linux with `sudo` it gives each
file to its container's user). After `chmod 600 secrets/*` and `up -d --force-recreate`:

```text
$ docker compose exec -T server-cpu manthan-server doctor --offline
[ok  ] database: the Postgres database: reachable (read-only), migrations current
[ok  ] llama-server: /opt/llama.cpp/llama-server: 1.2.0-dev (build 13709, commit 4d2408eae)
[ok  ] cluster: cluster mode: Postgres, Valkey and a shared JWT key are set
[ok  ] exposure: reverse-proxy with server.proxy_secret_file (the proxy's own state is not read)
[warn] files.store = "local" with cluster mode (expected for this test), no sha256 on the model,
       memory budget over 75% of the VM's RAM, data dir owned by uid 10001
doctor: 12 ok, 5 warn, 0 fail, 6 skipped

# after the recreate, data kept in the volumes, the same API key:
chat after recreate: 200 in 18.7s
content: 'Jupiter is the largest planet in the solar system.'
```

## 7. Down

```text
$ docker compose --profile cpu --profile gpu --profile tunnel down -v
 Volume manthan-packaging-test_server-data Removed
 Volume manthan-packaging-test_postgres-data Removed
 Volume manthan-packaging-test_valkey-data Removed
 Volume manthan-packaging-test_caddy-data Removed
 Volume manthan-packaging-test_caddy-config Removed
 Network manthan-packaging-test_data Removed
 Network manthan-packaging-test_edge Removed
```

The test `.env`, `secrets/` and the temporary password and key files were deleted afterwards.

## Not run here

- The `gpu` profile (no NVIDIA GPU on the Mac): `docker compose --profile gpu config -q` passes;
  the worker Dockerfile passes `docker buildx build --check`; the worker images were not built
  (the engine images are 10 GB and more).
- The `tunnel` profile: needs a Cloudflare account and token from the user; no Cloudflare traffic
  was made.
- `linux/amd64` cross-compilation of the server image: the Dockerfile path exists and is checked
  by `--check`; it runs in the images workflow on pull requests.

## 8. Second run after the Caddyfile changes

The same steps again with the final `Caddyfile` (replica balancing, internal worker listener)
and `init-secrets.sh` (0600 files):

```text
caddy healthy, postgres healthy, server-cpu healthy, valkey healthy
public  https://localhost:18443/healthz                      -> 200
worker listener (inside the stack) POST /internal/workers/register {}  -> 400 (reaches the
       server's body check; no longer 421)
worker listener GET /readyz                                  -> {"status":"ready"}
admin, sign-in, API key, chat through Caddy                  -> 200 in 9.7s,
       content: 'On a clear day, the sky is blue.'
docker compose --profile cpu --profile gpu --profile tunnel down -v   -> volumes and networks removed
```
