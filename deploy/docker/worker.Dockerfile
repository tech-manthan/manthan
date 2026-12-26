# syntax=docker/dockerfile:1.12
# check=error=true
#
# GPU worker images: an official vLLM or SGLang image plus the script that registers it with
# Manthan Server. Build from the repository root, choosing the engine image:
#
#   # vLLM, NVIDIA (CUDA)
#   docker buildx build -f deploy/docker/worker.Dockerfile -t manthan-worker:vllm-cuda .
#   # vLLM, AMD (ROCm)
#   docker buildx build -f deploy/docker/worker.Dockerfile -t manthan-worker:vllm-rocm \
#     --build-arg ENGINE_IMAGE=rocm/vllm:latest .
#   # SGLang, NVIDIA / AMD
#   docker buildx build -f deploy/docker/worker.Dockerfile -t manthan-worker:sglang-cuda \
#     --build-arg ENGINE_IMAGE=lmsysorg/sglang:v1.0.0 --build-arg ENGINE=sglang .
#   docker buildx build -f deploy/docker/worker.Dockerfile -t manthan-worker:sglang-rocm \
#     --build-arg ENGINE_IMAGE=lmsysorg/sglang:v1.0.0-rocm720-mi30x --build-arg ENGINE=sglang .
#
# deploy/docker/docker-bake.hcl names the same four variants. The engine images run as root
# because GPU device access usually needs it; the script itself needs no privileges.

ARG ENGINE_IMAGE=vllm/vllm-openai:v0.36.0
FROM ${ENGINE_IMAGE}
ARG ENGINE=vllm
ARG VERSION=dev
ARG REVISION=unknown
ARG SOURCE=
LABEL org.opencontainers.image.title="Manthan GPU worker (${ENGINE})" \
      org.opencontainers.image.description="Inference engine that registers itself with Manthan Server" \
      org.opencontainers.image.licenses="FSL-1.1-ALv2" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.source="${SOURCE}"
USER root
# curl for the registration script; most engine images have it already.
RUN if ! command -v curl >/dev/null 2>&1; then \
      apt-get update && apt-get install -y --no-install-recommends curl ca-certificates && \
      rm -rf /var/lib/apt/lists/*; \
    fi
COPY --chmod=0755 deploy/docker/worker/manthan-worker.sh /usr/local/bin/manthan-worker
COPY --chmod=0755 deploy/docker/worker/entrypoint.sh /usr/local/bin/manthan-worker-entrypoint
ENV ENGINE=${ENGINE} \
    ENGINE_PORT=8000
EXPOSE 8000
HEALTHCHECK --interval=30s --timeout=5s --start-period=15m --retries=3 \
    CMD ["sh", "-c", "curl -fsS -o /dev/null \"http://127.0.0.1:${ENGINE_PORT}/health\""]
ENTRYPOINT ["/usr/local/bin/manthan-worker-entrypoint"]
