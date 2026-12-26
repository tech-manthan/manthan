# syntax=docker/dockerfile:1.12
# check=error=true
#
# Manthan Server container images. Build from the repository root:
#
#   docker buildx build -f deploy/docker/Dockerfile --target server      -t manthan-server:dev .
#   docker buildx build -f deploy/docker/Dockerfile --target server-slim -t manthan-server:dev-slim .
#
# Targets:
#   server       the server plus llama.cpp's llama-server (CPU build), for small GGUF models that
#                the server starts itself. linux/amd64 and linux/arm64.
#   server-slim  the server only, for installations whose models run on registered GPU workers
#                or other OpenAI-compatible servers.
#
# Stages: the web console, web chat and documentation site are built with Node on the build
# machine's own platform (their output does not depend on the CPU); the Rust binary is
# cross-compiled on the build machine's platform too, so a multi-arch build needs no emulation
# for the slow parts. Nothing secret is copied in: configuration and secrets are mounted at run
# time (see deploy/docker/README.md).

ARG RUST_IMAGE=rust:1.100.1-bookworm
ARG NODE_IMAGE=node:24-bookworm-slim
ARG RUNTIME_IMAGE=ubuntu:26.04
# llama.cpp's own multi-arch server image; only its files are copied. Pin a build tag (or a
# digest) so a rebuild gets the same llama-server.
ARG LLAMA_CPP_IMAGE=ghcr.io/ggml-org/llama.cpp:server-b13709

# ---------------------------------------------------------------------------------------------
# Web apps: web/admin, web/chat and docs/site, embedded into the binary at compile time.
FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS web
WORKDIR /src
COPY assets/brand assets/brand
COPY web/shared web/shared
COPY web/admin web/admin
COPY web/chat web/chat
COPY docs/site docs/site
RUN --mount=type=cache,target=/root/.npm,sharing=locked \
    set -eu; \
    for app in web/admin web/chat docs/site; do \
      (cd "$app" && npm ci --ignore-scripts --no-audit --no-fund && npm run build); \
    done

# ---------------------------------------------------------------------------------------------
# Rust: manthan-server for the target platform.
FROM --platform=$BUILDPLATFORM ${RUST_IMAGE} AS rust
ARG TARGETARCH
ARG BUILDARCH
# Empty = as many jobs as CPUs.
ARG CARGO_BUILD_JOBS=
RUN set -eu; \
    case "$TARGETARCH" in \
      amd64) triple=x86_64-unknown-linux-gnu;  gcc=x86-64-linux-gnu; libc=amd64 ;; \
      arm64) triple=aarch64-unknown-linux-gnu; gcc=aarch64-linux-gnu; libc=arm64 ;; \
      *) echo "unsupported TARGETARCH $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    pkgs="cmake clang pkg-config"; \
    if [ "$TARGETARCH" != "$BUILDARCH" ]; then pkgs="$pkgs gcc-$gcc g++-$gcc libc6-dev-$libc-cross"; fi; \
    apt-get update; \
    apt-get install -y --no-install-recommends $pkgs; \
    rm -rf /var/lib/apt/lists/*; \
    echo "$triple" > /triple
WORKDIR /src
COPY rust-toolchain.toml ./
RUN rustup show active-toolchain && rustup target add "$(cat /triple)"
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY sdk/clients/rust sdk/clients/rust
COPY tests/e2e tests/e2e
COPY evals/runner evals/runner
COPY docs/specs docs/specs
COPY --from=web /src/web/admin/dist web/admin/dist
COPY --from=web /src/web/chat/dist web/chat/dist
COPY --from=web /src/docs/site/dist docs/site/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/src/target,id=manthan-target-${TARGETARCH},sharing=locked \
    set -eu; \
    triple="$(cat /triple)"; \
    if [ "$TARGETARCH" != "$BUILDARCH" ]; then \
      case "$TARGETARCH" in amd64) gcc=x86_64-linux-gnu ;; arm64) gcc=aarch64-linux-gnu ;; esac; \
      up="$(echo "$triple" | tr 'a-z-' 'A-Z_')"; \
      low="$(echo "$triple" | tr '-' '_')"; \
      export "CARGO_TARGET_${up}_LINKER=$gcc-gcc" "CC_${low}=$gcc-gcc" "CXX_${low}=$gcc-g++" \
             "AR_${low}=$gcc-ar"; \
    fi; \
    if [ -n "$CARGO_BUILD_JOBS" ]; then export CARGO_BUILD_JOBS; else unset CARGO_BUILD_JOBS; fi; \
    cargo build --release --locked -p manthan-server --target "$triple"; \
    install -D -m 0755 "target/$triple/release/manthan-server" /out/manthan-server

# ---------------------------------------------------------------------------------------------
FROM ${LLAMA_CPP_IMAGE} AS llama

# ---------------------------------------------------------------------------------------------
# Shared runtime: a small Ubuntu with a non-root user and the binary.
FROM ${RUNTIME_IMAGE} AS runtime
ARG VERSION=dev
ARG REVISION=unknown
ARG SOURCE=
LABEL org.opencontainers.image.title="Manthan Server" \
      org.opencontainers.image.description="Self-hosted, OpenAI-compatible LLM server" \
      org.opencontainers.image.licenses="FSL-1.1-ALv2" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.source="${SOURCE}"
RUN set -eu; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates curl tini libgomp1 libssl3t64 zlib1g libzstd1; \
    rm -rf /var/lib/apt/lists/*; \
    groupadd --system --gid 10001 manthan; \
    useradd --system --uid 10001 --gid 10001 --home-dir /var/lib/manthan --shell /usr/sbin/nologin manthan; \
    install -d -o 10001 -g 10001 -m 0700 /var/lib/manthan /var/lib/manthan/data; \
    install -d -m 0755 /etc/manthan /models
COPY --from=rust /out/manthan-server /usr/local/bin/manthan-server
# Every value below is a default for a container and can be overridden with the same variable.
# MANTHAN_CONFIG names a file that need not exist (then built-in defaults and these variables
# apply). exposure.public_url has no default: set MANTHAN_EXPOSURE__PUBLIC_URL.
ENV MANTHAN_CONFIG=/etc/manthan/manthan.toml \
    MANTHAN_SERVER__BIND=0.0.0.0:8080 \
    MANTHAN_DATA__DIR=/var/lib/manthan/data \
    MANTHAN_BACKENDS__MODELS_DIR=/models \
    MANTHAN_TELEMETRY__LOG_FORMAT=json
WORKDIR /var/lib/manthan
USER 10001:10001
VOLUME ["/var/lib/manthan/data"]
EXPOSE 8080
# /healthz on the port of server.bind (a TCP bind; for a Unix socket use your own check).
HEALTHCHECK --interval=15s --timeout=5s --start-period=30s --retries=3 \
    CMD ["sh", "-c", "curl -fsS -o /dev/null \"http://127.0.0.1:${MANTHAN_SERVER__BIND##*:}/healthz\""]
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/manthan-server"]
CMD ["serve"]

# ---------------------------------------------------------------------------------------------
FROM runtime AS server-slim

# ---------------------------------------------------------------------------------------------
# With llama.cpp. The server starts llama-server with an empty environment, so LD_LIBRARY_PATH
# cannot point at its libraries: the dynamic loader's cache lists their directory instead.
FROM runtime AS server
COPY --from=llama /app/ /opt/llama.cpp/
USER root
RUN echo /opt/llama.cpp > /etc/ld.so.conf.d/llama-cpp.conf && ldconfig
USER 10001:10001
ENV MANTHAN_BACKENDS__LLAMA_SERVER__BINARY=/opt/llama.cpp/llama-server
