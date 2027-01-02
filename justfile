# Manthan task runner. `just --list` shows all recipes.
# Recipes read their arguments as "$@", so the shell never parses them (R3-4).
set positional-arguments
set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# fmt check, clippy (-D warnings), tests, cargo-deny, tooling checks. Must be green before merging.
check: fmt-check clippy test deny tooling clients-unit app-server-schema-check agent-sdk-unit

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all -- --check

clippy:
    cargo clippy --workspace --all-targets -- -D warnings

test:
    cargo test --workspace

# manthan-db tests against Postgres, then a server moved from SQLite to Postgres with `db copy`.
# Needs MANTHAN_TEST_POSTGRES_URL: a throwaway server, role with CREATEDB.
test-pg:
    cargo test -p manthan-db --features pg-tests
    cargo test -p manthan-server --features pg-tests --test db_copy

# Cluster mode: the Valkey client and the S3 store against a local valkey-server, then two server
# replicas on one Postgres and one Valkey. Needs MANTHAN_TEST_POSTGRES_URL (as test-pg) and
# valkey-server on PATH.
test-cluster:
    cargo test -p manthan-cluster --features valkey-tests
    cargo test -p manthan-server --features cluster-tests --test cluster -- --nocapture

deny:
    cargo deny check

# Replay the red-team attacks on our own scripts (R3). No network.
tooling:
    scripts/test-tooling.sh

# Run the server (Phase 1 adds `serve`). Extra args are passed through.
run *ARGS:
    cargo run -p manthan-server -- "$@"

# Apply DB migrations (needs sqlx-cli; DATABASE_URL from env/.env).
migrate:
    sqlx migrate run --source crates/manthan-db/migrations

# Render Mermaid blocks in Markdown files to PNG and embed them.
diagrams +FILES:
    python3 scripts/render_diagrams.py "$@"

# Agent evals against a model: `just eval --model <id> --base-url <url> [--api-key-env VAR]`; see evals/README.md.
eval *ARGS:
    evals/run.sh {{ARGS}}

# Build the admin UI (web/admin) and the web chat (web/chat) into their dist folders, which the
# gateway embeds.
web:
    if [ -f web/admin/package.json ]; then cd web/admin && npm ci --ignore-scripts && npm run build; else echo "web/admin not created yet (Phase 1)"; fi
    cd web/chat && npm ci --ignore-scripts && npm run build

# Admin UI and web chat checks as CI runs them: source lint, typecheck, vitest, build + bundle
# check, licences.
web-check:
    cd web/admin && npm ci --ignore-scripts && npm run ci
    cd web/chat && npm ci --ignore-scripts && npm run ci

# Build the documentation site (docs/site) into docs/site/dist, which the gateway embeds at /docs.
docs:
    cd docs/site && npm ci --ignore-scripts && npm run build

# Docs site checks as CI runs them: source check, build + dist check, link check, licences.
docs-check:
    cd docs/site && npm ci --ignore-scripts && npm run ci

# Build the product website (web/site) into web/site/dist.
site:
    cd web/site && npm ci --ignore-scripts && npm run build

# Website checks as CI runs them: source check, build, dist check, link check, licences.
site-check:
    cd web/site && npm ci --ignore-scripts && npm run ci

# The end-to-end test uses MANTHAN_BIN or target/debug/manthan when there is one; the VS Code
# integration tests are left to CI (they download VS Code).
# VS Code extension checks: source lint, typecheck, vitest, packing test, licences.
vscode-check:
    cd extensions/vscode && npm ci --ignore-scripts --no-audit --no-fund && npm run ci

# Writes extensions/vscode/dist-vsix/; see extensions/vscode/scripts/pack.mjs for --binaries and
# --universal. Publishes nothing. Example: --target darwin-arm64 --binary target/release/manthan
# Pack the VS Code extension with a manthan binary for one platform.
vscode-pack *ARGS:
    cd extensions/vscode && npm ci --ignore-scripts --no-audit --no-fund
    node extensions/vscode/scripts/pack.mjs {{ARGS}}

# Regenerate the reference pages (flags, settings, HTTP API) from the code. `just test` fails
# while they are stale (test `docs_reference_is_current`).
docs-gen:
    cargo run -q -p manthan-server -- docs gen docs/site/src/content/docs

# Install the lefthook pre-commit hook (rustfmt + clippy on changed crates). Needs `brew install lefthook`.
hooks:
    lefthook install

# Install/check the Mac toolchain (llama.cpp, just, sqlx-cli, oha, node). Idempotent.
setup-mac *ARGS:
    scripts/setup-mac.sh "$@"

# Download test models with SHA-256 verification (default set: main, vision-mmproj, embed, tiny).
models *NAMES:
    scripts/download-models.sh "$@"

# Benchmark llama-server with a GGUF model, e.g. `just bench models/x.gguf --parallel 4`.
bench MODEL *ARGS:
    python3 scripts/bench_llama_server.py --model "$@"

# Install the OpenAI SDKs (Python venv, Node modules) for `sdk-test`, project-local in tests/sdk (git-ignored).
sdk-setup:
    python3 tests/sdk/run.py --setup

# OpenAI Python + Node SDK suites against a scratch server with the tiny model. Skips without models/SDKs.
sdk-test *ARGS:
    python3 tests/sdk/run.py "$@"

# One load-test scenario (concurrency|mixed|disconnect|overflow) on a scratch server; results in loadtest/results/.
loadtest SCENARIO *ARGS:
    python3 loadtest/loadtest.py "$@"

# Rewrite the client libraries' OpenAPI snapshot and generated code from the server's code.
# `just test` fails while they are stale (test `snapshots_and_generated_code_are_current`).
clients-gen:
    UPDATE_CLIENT_SNAPSHOT=1 cargo test -q -p manthan-client --test generated

# Client library unit tests with a mocked HTTP layer: Python (standard library) and TypeScript
# (Node 22.18+ runs the sources directly). Offline, nothing to install. The Rust ones run in `just test`.
clients-unit:
    python3 -m unittest discover -s sdk/clients/python/tests -p 'test_unit.py'
    if command -v node >/dev/null 2>&1; then node --test --test-timeout=20000 sdk/clients/typescript/test/unit.test.ts; else echo "SKIP TypeScript unit tests: node not found"; fi

# Rewrite the app-server's JSON Schema and the TypeScript, Kotlin and Python types generated from
# it (sdk/agent). `just check` fails while they are stale.
app-server-schema:
    cargo run -q -p manthan-app-server --bin app-server-schema

# Fails when the committed app-server schema or generated types differ from what the code writes.
app-server-schema-check:
    cargo run -q -p manthan-app-server --bin app-server-schema -- --check

# Agent SDK tests without the binary: Python (standard library) and TypeScript unit and fixture
# tests. Offline, nothing to install.
agent-sdk-unit:
    python3 -m unittest discover -s sdk/agent/python/tests -p 'test_unit.py'
    if command -v node >/dev/null 2>&1; then node --test --test-timeout=20000 sdk/agent/typescript/test/unit.test.ts sdk/agent/typescript/test/fixtures.test.ts; else echo "SKIP TypeScript agent SDK tests: node not found"; fi

# Agent SDK checks as CI runs them, including a full turn against the real `manthan app-server`
# with a local mock model. Builds the binary first.
agent-sdk-check:
    cargo build -q -p manthan-cli
    cd sdk/agent/python && python3 -m unittest discover -s tests -p 'test_*.py'
    cd sdk/agent/typescript && npm ci --ignore-scripts --no-audit --no-fund && npm run ci

# TypeScript client checks as CI should run them: typecheck, unit tests, build, licences.
clients-ts-check:
    cd sdk/clients/typescript && npm ci --ignore-scripts --no-audit --no-fund && npm run ci

# The Python, TypeScript and Rust clients against a scratch server with the tiny model, e.g.
# `just clients-live --models-dir <dir>`. Skips without the model, llama-server or the server binary.
clients-live *ARGS:
    python3 sdk/clients/tests/live.py "$@"

# Build the server container image for this machine (target `server` or `server-slim`); see deploy/docker.
image TARGET="server" TAG="manthan-server:local":
    docker buildx build -f deploy/docker/Dockerfile --target "$1" -t "$2" --load .

# Build the sandbox image of the web chat's run_code tool (set the same tag in chat.run_code.image).
sandbox-image TAG="manthan-sandbox:latest":
    docker build -t "$1" deploy/docker/sandbox

# Packaging checks without building (Dockerfile lint, bake plan, compose file, Helm chart); needs docker and helm.
deploy-check:
    docker buildx build --check -f deploy/docker/Dockerfile .
    docker buildx build --check -f deploy/docker/worker.Dockerfile .
    docker buildx bake -f deploy/docker/docker-bake.hcl --print default workers > /dev/null
    cd deploy/compose && docker compose --env-file .env.example --profile cpu --profile gpu --profile tunnel config -q
    for f in deploy/helm/manthan/ci/*.yaml; do helm lint deploy/helm/manthan --strict -f "$f" && helm template t deploy/helm/manthan -f "$f" > /dev/null; done
    deploy/monitoring/check.sh
