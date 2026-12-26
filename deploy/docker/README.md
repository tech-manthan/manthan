# deploy/docker

Container images of Manthan Server and of the GPU workers. Step-by-step guide: the docs site,
**Deploy with containers > Container images** (`docs/site/src/content/docs/deploy/docker.md`).

| File | Purpose |
|---|---|
| `Dockerfile` | Server images. Targets `server` (with llama.cpp's `llama-server`, CPU build) and `server-slim`. Web console, web chat and docs are built in a Node stage and embedded; the Rust binary is cross-compiled on the build platform, so `linux/amd64` + `linux/arm64` builds need no emulation for the slow parts. Runs as user 10001, health check on `/healthz` |
| `Dockerfile.dockerignore` | Build context for `Dockerfile`: only the sources it copies, never `.env`, keys, models or build output |
| `worker.Dockerfile` | GPU worker images: an official vLLM or SGLang image (`ENGINE_IMAGE`) plus the registration scripts |
| `worker.Dockerfile.dockerignore` | Build context for `worker.Dockerfile`: only `worker/` |
| `worker/manthan-worker.sh` | Registers an engine with the server and sends heartbeats (the script of the GPU worker guide, plus `*_FILE` secrets and `WORKER_TOKEN_INDEX`) |
| `worker/entrypoint.sh` | Starts the engine, waits for `/health`, starts the registration; stops the container when either ends |
| `docker-bake.hcl` | All variants for `docker buildx bake` (`server`, `server-slim`, `workers`); the registry comes from `REGISTRY` |

```bash
docker buildx build -f deploy/docker/Dockerfile --target server -t manthan-server:local --load .
docker buildx bake -f deploy/docker/docker-bake.hcl --print          # every variant
docker buildx build --check -f deploy/docker/worker.Dockerfile .      # lint only
```

Publishing is done by `.github/workflows/images.yml` on version tags, to the registry in the
repository variable `IMAGE_REGISTRY`, with an SBOM, provenance and a cosign signature.
The set-up steps (registry, token, variables, checking the signature) are in the docs site page
`docs/site/src/content/docs/deploy/image-registry.md`.
