---
title: Container images
description: Build the Manthan Server and GPU worker images, run one container, and the settings, volumes and secrets the images expect.
sidebar:
  order: 2
---

The images are built from the repository with Docker's `buildx`. Nothing secret is built in:
the configuration file, the secrets and the models are mounted when the container starts.

## Build the images

From the root of the repository:

```bash
# The server with llama.cpp, for this machine's architecture
docker buildx build -f deploy/docker/Dockerfile --target server -t manthan-server:local --load .

# The server without llama.cpp
docker buildx build -f deploy/docker/Dockerfile --target server-slim -t manthan-server:local-slim --load .

# Both, for linux/amd64 and linux/arm64 (to push, add --push and set REGISTRY)
docker buildx bake -f deploy/docker/docker-bake.hcl server server-slim
```

The release workflow builds, pushes and signs these images on version tags; to set up the
registry it pushes to, see [Publish images to a registry](../image-registry/).

The first build compiles the server in release mode and takes a while (on an 8-core machine
about 15 to 30 minutes); later builds reuse Docker's build cache. The build needs about
6 GB of free disk inside Docker. A multi-arch build does not run the slow parts under emulation:
the web apps and the Rust binary are built on the build machine's own architecture, and the
binary is cross-compiled for the other one.

| Build argument | Default | What it is |
|---|---|---|
| `RUST_IMAGE` | the Rust version of `rust-toolchain.toml` | image for the Rust build |
| `NODE_IMAGE` | Node 24 | image for the web apps |
| `RUNTIME_IMAGE` | Ubuntu 26.04 | base of the final image (must match llama.cpp's C library) |
| `LLAMA_CPP_IMAGE` | a pinned `ghcr.io/ggml-org/llama.cpp:server-b<build>` | where `llama-server` comes from; raise the build number on purpose |
| `CARGO_BUILD_JOBS` | all CPUs | fewer jobs need less memory |
| `VERSION`, `REVISION`, `SOURCE` | `dev`, `unknown`, empty | written into the image labels |

### GPU worker images

```bash
docker buildx bake -f deploy/docker/docker-bake.hcl --print workers   # what would be built
docker buildx bake -f deploy/docker/docker-bake.hcl worker-vllm-cuda --load
```

Each worker image is an official engine image (`vllm/vllm-openai`, `rocm/vllm`,
`lmsysorg/sglang`) plus two scripts: `manthan-worker` (registration and heartbeats, the same
script as on [GPU worker](../../admin/gpu-worker/#step-6-run-the-worker-script-on-the-gpu-machine))
and an entrypoint that starts the engine, waits until it answers, then registers it. The engine
images are large (10 GB and more) and built for `linux/amd64` only. Override the engine image
with `--set worker-vllm-cuda.args.ENGINE_IMAGE=<image>` or the bake variables
`VLLM_CUDA_IMAGE`, `VLLM_ROCM_IMAGE`, `SGLANG_CUDA_IMAGE`, `SGLANG_ROCM_IMAGE`.

## Run one container

The server needs a public URL and, for anything but a quick try, a database you back up. A try
on this machine with SQLite inside the data volume:

```bash
docker volume create manthan-data
docker run -d --name manthan \
  -p 127.0.0.1:<host port>:8080 \
  -e MANTHAN_EXPOSURE__PUBLIC_URL=http://localhost:<host port> \
  -e MANTHAN_DATABASE__AUTO_MIGRATE=true \
  -v manthan-data:/var/lib/manthan/data \
  manthan-server:local
```

To move such a try to PostgreSQL later, keep its data: stop the container and run `db copy`
from the volume, as in [Move from SQLite to PostgreSQL](../../admin/sqlite-to-postgres/).

Then make the first admin (the password is read from standard input, never from an argument):

```bash
docker exec -i manthan manthan-server admin create-user --email <you@example.com> --admin --password-stdin
```

and open `http://localhost:<host port>`. An `http` public URL is only allowed for `localhost`; for
anything reachable from other machines put a TLS proxy in front, as [Docker Compose](../compose/)
does with Caddy.

## What the image expects

| Path or variable | Default in the image | What it is |
|---|---|---|
| `MANTHAN_CONFIG` | `/etc/manthan/manthan.toml` | the settings file; mount one read-only. It may be missing (then the defaults and variables apply) |
| `MANTHAN_SERVER__BIND` | `0.0.0.0:8080` | the listener inside the container. The health check uses its port |
| `MANTHAN_DATA__DIR` | `/var/lib/manthan/data` | a volume: SQLite, the generated JWT key, `mail.log`, sidecar logs |
| `MANTHAN_BACKENDS__MODELS_DIR` | `/models` | mount GGUF files here, read-only |
| `MANTHAN_BACKENDS__LLAMA_SERVER__BINARY` | `/opt/llama.cpp/llama-server` | only in the image with llama.cpp |
| `MANTHAN_TELEMETRY__LOG_FORMAT` | `json` | one JSON object per log line on standard error |
| `MANTHAN_EXPOSURE__PUBLIC_URL` | none, **required** | the URL people use |

Every other setting is a `MANTHAN_*` variable ([Settings](../../reference/settings/)): for
example `MANTHAN_DATABASE__URL_FILE=/run/secrets/database_url`. Secrets always come from a
variable or a `*_FILE` path, never from `manthan.toml`; with containers, use files (Docker or
Compose secrets, Kubernetes Secrets) so they do not show in `docker inspect`.

The server runs as user and group `10001` (`manthan`). Files it must read (secrets, config,
models) must be readable by that user; the data volume must be writable by it. The health
check calls `/healthz` with `curl` inside the container every 15 seconds; `docker ps` shows
`healthy` once the server is up.

The entrypoint is `manthan-server` (through `tini`, so the processes it starts are reaped), and
the default command is `serve`. Every other command works the same way:
`docker exec <container> manthan-server doctor --offline`, `... flags list`, `... config show`.
