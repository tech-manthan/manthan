# ADR-0004: Inference on the Mac via a managed `llama-server` sidecar process

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (PHASE-0 table; supersedes the in-process option in ARCHITECTURE-PLAN §1.1)

## Context

The test machine is a MacBook Air M4 with 16 GB. Inference must run natively with Metal; Docker on
macOS cannot use the GPU (ARCHITECTURE-PLAN §9.1). We need a small chat/coding model, an on-demand
vision model (with an `mmproj` file) and an embedding model (§9.4, PHASE-0 0.E). §1.1 listed two
ways to use llama.cpp: in-process bindings (`llama-cpp-2`, or mistral.rs) or llama.cpp's own
OpenAI-compatible server. §8.2 requires on-demand load/unload with an idle TTL.

## Decision

- Run llama.cpp's **`llama-server` as a child process managed by Manthan** (`manthan-backends`),
  one process per loaded model, behind the `Backend` trait (`docs/specs/interfaces.md`).
- The sidecar **binds `127.0.0.1` only**, on a port taken from config or picked free at start;
  it is never reachable from outside the Mac (threat model: sidecar port exposure).
- Manager duties: spawn with flags built from the model's config entry (`--host 127.0.0.1`,
  `--port`, `--ctx-size`, `--parallel`, `--jinja`, `--mmproj` for vision, `--metrics`,
  `--cache-type-k/v`, embedding mode for embedders); wait for `/health` before routing; restart
  with exponential back-off on crash; stop on idle TTL (`load = "on_demand"`, `idle_unload`) and on
  shutdown; capture stdout/stderr into `tracing`.
- The `llama-server` binary path, model paths, ports and all tuning values come from config
  (ADR-0009); model files must resolve inside the configured models directory (no path traversal)
  and match a configured SHA-256 before load.
- Manthan talks to the sidecar over its OpenAI-compatible HTTP API (`/v1/chat/completions`
  streaming, `/v1/embeddings`, `/tokenize`, `/health`, `/metrics`) using reqwest (ADR-0003).
- The exact flags we rely on and measured speeds are recorded in `docs/specs/test-models.md` (0.E).

## Consequences

- **Crash isolation:** a model crash, Metal fault or OOM kills the sidecar, not the gateway; the
  gateway returns a clean error and restarts it.
- Multimodal (`--mmproj`), tool-call templates (`--jinja`), grammar-constrained output and
  continuous upstream improvements come for free; upgrading llama.cpp means upgrading a binary,
  not rebuilding bindings.
- The same "HTTP sidecar behind `Backend`" shape fits vLLM/SGLang later (Linux GPU servers).
- Costs: an extra loopback hop (negligible next to token generation), process management code,
  and per-model process memory overhead. We must handle zombie processes and port collisions.
- `llama-server` is a runtime dependency installed by `scripts/setup-mac.sh` (Homebrew), not a
  Cargo dependency; its MIT licence is fine (ADR-0015).

## Alternatives considered

- **In-process `llama-cpp-2` bindings:** lowest latency, one process, but a C++ crash or Metal
  assert takes down the whole gateway; multimodal support in bindings lags; unsafe FFI in our tree.
  May be revisited later behind the same trait.
- **mistral.rs (pure Rust, in-process):** attractive, but smaller model/quant coverage and the same
  shared-fate problem; can be added as another `Backend`.
- **Ollama as the backend:** easy, but adds its own model store and API semantics on top of
  llama.cpp, less control over flags; can be supported as an optional remote backend.
- **MLX (`mlx-lm` server):** fast on Apple Silicon, but Python and Mac-only; not portable to the
  Linux tier.
