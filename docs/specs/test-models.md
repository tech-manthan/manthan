# Test models and llama-server on the test Mac

Status: Phase 0.E result, for review at 0.X. Measured 2026-12-19.
Scope: which open-weight GGUF models we develop and test against on the
MacBook Air, how fast they run there, and which `llama-server` flags and
endpoints the sidecar manager (`manthan-backends`) can rely on.

Model choice is **configuration, never code** (ARCHITECTURE-PLAN §8.5). This
document picks defaults for development and tests; the server must work with
any GGUF chat model.

## 1. Summary

| Role | Model | Quant / file | Size | Licence | Measured on the M4 Air |
|---|---|---|---|---|---|
| **Main** chat/coding/tools | Qwen3.5-4B | Q4_K_M | 2.74 GB | Apache-2.0 | 28 tok/s generation, 280 tok/s prompt, 8/8 tool-call checks |
| **Vision** (on demand) | the main model + its projector | `mmproj-F16.gguf` | +0.67 GB | Apache-2.0 | image + text works; 27 tok/s generation |
| **Embedding** | Qwen3-Embedding-0.6B | Q8_0 | 0.64 GB | Apache-2.0 | 1024 dims, ~1,700 tokens/s embedded |
| **Tiny** (CI/integration) | Qwen3.5-0.8B | Q4_K_M | 0.53 GB | Apache-2.0 | 95 tok/s generation, 1,600 tok/s prompt, loads in <1.2 s |
| Optional "smart" | Qwen3.5-9B | Q4_K_M | 5.68 GB | Apache-2.0 | 15–17 tok/s, 8/8 tool-call checks |
| Optional **reranker** | Qwen3-Reranker-0.6B | Q8_0 | 0.64 GB | Apache-2.0 | `--reranking`: 4 documents scored in 1.3 s cold (includes load), right order |
| Optional **speech** (whisper.cpp) | Whisper base.en | `ggml-base.en.bin` | 0.15 GB | MIT | `whisper-server` 1.9.4: 3.2 s of speech transcribed in 0.17–0.8 s (wav and mp3) |

Default download (`scripts/download-models.sh`) is the first four rows,
**4.6 GB**. `smart`, `alt-dense`, `rerank` and `whisper` are optional (`... smart alt-dense`,
or `everything`, 13.6 GB).

Main findings:

1. **Concurrency does not add throughput on this Mac.** With 4 requests at once
   the total generation rate stays the same as one request (4B: ~29 tok/s
   total, ~7 tok/s per stream). `llama-batched-bench` confirms the flat curve
   for batch 1→8. Multiple users share one fixed token budget. That matches
   ARCHITECTURE-PLAN §8.1 ("llama.cpp is for 1–few users"). This Air has the
   **8-core GPU** variant of the M4.
2. **That rules out the 9B as the default.** It passes the same tool checks, but
   at 4 users each stream gets ~4 tok/s, and a 2k-token prompt takes ~15 s to
   process. The 4B is twice as fast and passes the same checks. The 9B stays
   available as an opt-in `smart` model.
3. **Qwen3.5 is a hybrid model** (3 Gated DeltaNet layers to every 1 attention
   layer), so its KV cache is about 4× smaller than a dense model's. At 32k
   total context the 4B needs 1.2 GB of context memory, against 4.6 GB for the
   dense Qwen3-4B-2507. Prefix caching across turns works with this build (§5.6).
4. **Qwen3.5 thinks by default.** Send
   `chat_template_kwargs: {"enable_thinking": false}` per request, or set
   `--chat-template-kwargs` on the sidecar, for fast agent turns. Reasoning
   arrives separately in `message.reasoning_content`.
5. **The tiny model is for plumbing tests only.** It once returned an invalid
   tool call (a repeating, truncated `arguments` string), so the gateway must
   handle tool-call arguments that are not valid JSON.

## 2. Machine and software

| Item | Value |
|---|---|
| Machine | MacBook Air, Apple M4 (4 performance + 6 efficiency CPU cores, **8-core GPU**), 16 GB unified memory, fanless |
| macOS | 26.6.2 |
| Metal working set reported by llama.cpp | 12,124 MiB (`MTL0 (Apple M4)`) |
| llama.cpp | Homebrew `llama.cpp`, `llama-server --version` → `version: 0.5.0 (build 11146, commit 7fe450e19)` |
| Other tools | just 1.59.0, sqlx-cli 0.9.1, oha 1.17.0, node v25.2.1, rustup 1.29.4, rustc/cargo 1.100.1 |

`scripts/setup-mac.sh` installs or checks all of these (`--check` only reports).

## 3. Chosen models

All repos are public (not gated). Every file is pinned to a repo commit, and its
SHA-256 is the Git LFS `sha256` that the Hugging Face API publishes for that commit
(`GET /api/models/<repo>?blobs=true` → `siblings[].lfs.sha256`).
`scripts/download-models.sh` checks size and SHA-256 after every download, and
again with `--verify`.

| Name in script | Repo @ commit | File | Bytes | SHA-256 |
|---|---|---|---|---|
| `main` | [unsloth/Qwen3.5-4B-GGUF](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF) @ `e87f176479d0855a907a41277aca2f8ee7a09523` | `Qwen3.5-4B-Q4_K_M.gguf` | 2740937888 | `00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4` |
| `vision-mmproj` | same repo @ same commit | `mmproj-F16.gguf` | 672423616 | `cd88edcf8d031894960bb0c9c5b9b7e1fea6ebee02b9f7ce925a00d12891f864` |
| `embed` | [Qwen/Qwen3-Embedding-0.6B-GGUF](https://huggingface.co/Qwen/Qwen3-Embedding-0.6B-GGUF) @ `370f27d7550e0def9b39c1f16d3fbaa13aa67728` | `Qwen3-Embedding-0.6B-Q8_0.gguf` | 639150592 | `06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439` |
| `tiny` | [unsloth/Qwen3.5-0.8B-GGUF](https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF) @ `6ab461498e2023f6e3c1baea90a8f0fe38ab64d0` | `Qwen3.5-0.8B-Q4_K_M.gguf` | 532517120 | `bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517` |
| `smart` (optional) | [unsloth/Qwen3.5-9B-GGUF](https://huggingface.co/unsloth/Qwen3.5-9B-GGUF) @ `3885219b6810b007914f3a7950a8d1b469d598a5` | `Qwen3.5-9B-Q4_K_M.gguf` | 5680522464 | `03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8` |
| `alt-dense` (optional) | [unsloth/Qwen3-4B-Instruct-2507-GGUF](https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF) @ `a06e946bb6b655725eafa393f4a9745d460374c9` | `Qwen3-4B-Instruct-2507-Q4_K_M.gguf` | 2497281120 | `3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597` |
| `rerank` (optional) | [ggml-org/Qwen3-Reranker-0.6B-Q8_0-GGUF](https://huggingface.co/ggml-org/Qwen3-Reranker-0.6B-Q8_0-GGUF) @ `a02f48bb4f057028298c21fa033da2b30d7742d5` | `qwen3-reranker-0.6b-q8_0.gguf` | 639153184 | `22c9979ce4fbcdc5acdc310c6641c32797eff1aa980b8f7a2db8a8ea23429a48` |
| `whisper` (optional) | [ggerganov/whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp) @ `5359861c739e955e79d9a303bcbc70fb988958b1` | `ggml-base.en.bin` | 147964211 | `a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002` |

Local file names are `<owner>__<repo>__<file>` (for example
`models/unsloth__Qwen3.5-4B-GGUF__Qwen3.5-4B-Q4_K_M.gguf`), so files with the
same name in different repos (`mmproj-F16.gguf`) cannot collide. The directory
is `$MANTHAN_MODELS_DIR` (default `<repo>/models/`, git-ignored).

**Licences.** Each upstream base model card declares `license: apache-2.0`
(Qwen/Qwen3.5-4B, -0.8B and -9B also ship a `LICENSE` file containing the
Apache-2.0 text). The GGUF conversions carry the same licence.

### 3.1 Why these, and the alternates

Candidates came from the Hugging Face API (GGUF repos sorted by downloads and
date, December 2026), not from memory. Newer Qwen generations (Qwen3.6, Qwen3.8,
Qwen4) exist only at 27B and larger, so they do not fit 16 GB. Qwen3.5 is the
newest Qwen family with 0.8B–9B sizes.

**Main: Qwen3.5-4B Q4_K_M.** Apache-2.0. Dense 4B hybrid (Gated DeltaNet +
gated attention), 262k native context. Image and video input come through the
mmproj file. Qwen's model card reports BFCL-V4 50.3 and TAU2-Bench 79.9 for the
4B (66.1 and 79.1 for the 9B). In this build its chat template advertises
`supports_tool_calls` and `supports_parallel_tool_calls`. It passed all 8
tool-call checks (§5.5), with thinking both on and off. It is the fastest
model we measured that passed every check, and it leaves memory to spare.
- Alt 1: **Qwen3.5-9B Q4_K_M** (`smart`, 5.68 GB, Apache-2.0). Better scores
  (BFCL-V4 66.1) and also 8/8 here, but half the speed. Use it for
  single-user quality runs.
- Alt 2: **Ministral-3-8B-Instruct-2512 Q4_K_M** (mistralai, 5.2 GB,
  Apache-2.0, has an mmproj). A different model family, useful for checking
  that the gateway does not depend on Qwen. Not downloaded or measured.
- Also measured: **Qwen3-4B-Instruct-2507** (`alt-dense`, Apache-2.0). A
  dense-attention model with no thinking mode. About as fast, but needs 4× the
  KV memory, and it refused one tool call (7/8).
- Rejected: Gemma 4 E4B. Its card says `apache-2.0` but links to a separate
  "Gemma 4 license" page; confirm the terms before using it. NVIDIA Nemotron-3.5
  Bolt and LiquidAI LFM3 have custom licences (`license: other`), so they are
  **not permissive**. IBM Granite 4.2 3B/8B (Apache-2.0) are reasonable later
  alternates.

**Vision: the main model with `mmproj-F16.gguf`.** Qwen3.5 is natively
multimodal, so "vision" is the main weights plus a 0.67 GB projector. There is
no second model file. Load it on demand, as a separate sidecar or by starting
the main sidecar with `--mmproj`, so text-only use doesn't pay the projector
memory or the image-encode time.
- Alt 1: **Qwen3-VL-4B-Instruct** (Qwen/Qwen3-VL-4B-Instruct-GGUF, Q4_K_M
  2.5 GB + mmproj 0.45–0.84 GB, Apache-2.0). A dedicated vision-language model,
  if a separate vision model is wanted.
- Alt 2: **IBM granite-vision-5.0-4b** (Q4_K_M 2.1 GB + mmproj 1.16 GB,
  Apache-2.0). Built for documents and charts.

**Embedding: Qwen3-Embedding-0.6B Q8_0.** Apache-2.0, 1024 dimensions,
last-token pooling, multilingual and code-aware, and the official Qwen GGUF.
- Alt 1: **nomic-embed-text-v1.5** (nomic-ai GGUF, Q8_0 0.15 GB, Apache-2.0).
  Much smaller and well established, but older and text-focused.
- Alt 2: **embeddinggemma-2** (ggml-org GGUF, Q8_0 0.31 GB, card says
  Apache-2.0). Small and recent. The first embeddinggemma used the Gemma
  licence, so confirm the terms before using it.

**Tiny: Qwen3.5-0.8B Q4_K_M.** Apache-2.0, 0.53 GB, loads in under 1.2 s. It
uses the same chat template and tool-call format as the main model, so CI
exercises the same parser paths. It passed 6/8 tool checks: good enough for
plumbing tests, not for quality.
- Alt 1: **IBM granite-4.0-350m** (Q4_K_M 0.24 GB, Apache-2.0). Even smaller;
  a different template, which is useful as a second format in CI.
- Alt 2: **MiniCPM5-1B** (openbmb, Q4_K_M 0.69 GB, Apache-2.0).

## 4. Measurements

### 4.1 Method

- Script: `scripts/bench_llama_server.py` (Python standard library only). It
  starts `llama-server` on `127.0.0.1` on a random free port, waits for
  `/health` = 200, sends one warm-up request, and then runs:
  - **single stream**: 3 sequential `/completion` requests, each with a
    ~764-token prompt (the prompts never share a prefix), `n_predict` 256,
    `ignore_eos: true` (so exactly 256 tokens are generated),
    `cache_prompt: false`, temperature 0;
  - **concurrent**: 3 rounds of 4 simultaneous requests of the same shape.
  - Rates come from llama-server's own per-request `timings`
    (`prompt_per_second`, `predicted_per_second`).
    *Aggregate e2e* = all generated tokens ÷ wall time of the round
    (includes the 4 prompt prefills). *Aggregate decode* = generated tokens ÷
    the longest per-request generation time.
  - **Load time** = process start → first `/health` 200. Model files are
    mmapped, so a repeat load reads from the page cache. The first load after
    download is the cold number.
  - **Memory**: `ps` RSS (includes mmapped model pages, which the OS can
    reclaim); macOS `footprint` (phys_footprint); and, with `-lv 4`,
    llama.cpp's own Metal breakdown: model + context (KV cache + recurrent
    state) + compute buffers. **Budget with the Metal "self" total.**
- Server flags for every run unless noted:
  `--host 127.0.0.1 --port <random> --ctx-size 32768 --parallel 4 --metrics --jinja --no-webui`
  (the tiny model used `--ctx-size 16384`). That gives 4 slots of 8k tokens each.
- Commands:
  ```bash
  scripts/bench_llama_server.py --model models/unsloth__Qwen3.5-4B-GGUF__Qwen3.5-4B-Q4_K_M.gguf --ctx-size 32768 --extra "-lv 4"
  scripts/bench_llama_server.py --model models/unsloth__Qwen3.5-9B-GGUF__Qwen3.5-9B-Q4_K_M.gguf --ctx-size 32768 --extra "-lv 4"
  scripts/bench_llama_server.py --model models/unsloth__Qwen3.5-0.8B-GGUF__Qwen3.5-0.8B-Q4_K_M.gguf --ctx-size 16384
  llama-batched-bench -m models/unsloth__Qwen3.5-4B-GGUF__Qwen3.5-4B-Q4_K_M.gguf -c 16384 -npp 512 -ntg 128 -npl 1,2,4,8
  ```
- Conditions: other agents were compiling Rust on this machine at the same
  time (1-minute load average 1.0–2.9). The Air is fanless and throttles under
  sustained load. Treat the numbers as slightly pessimistic. The 9B and tiny
  runs were repeated, and both runs are shown.

### 4.2 Results (medians of 3; ranges where repeated)

| Model | Load (s) | Prompt tok/s (1 stream) | Gen tok/s (1 stream) | 4 concurrent: aggregate e2e / decode tok/s | Per stream at 4 | Metal memory (model + context + compute) | RSS after load → after 4 concurrent |
|---|---|---|---|---|---|---|---|
| **Qwen3.5-4B Q4_K_M** (main) | 0.9 | 279–280 | 27.8–27.9 | 22.3 / 29.3 | 7.3 | 4,090 MiB = 2,603 + 1,225 + 261 | 3.9 → 4.1 GiB |
| Qwen3.5-9B Q4_K_M (smart) | 3.2 cold, 1.3 warm | 147 / 113 | 17.0 / 14.5 | 12.0 / 16.4 and 11.0 / 15.0 | 4.1 / 3.7 | 6,876 MiB = 5,406 + 1,225 + 244 | 6.6–6.7 GiB |
| Qwen3.5-0.8B Q4_K_M (tiny) | 0.6–1.2 | 1,577–1,613 | 92.8–97.8 | 99–101 / 123.5 | 30.4–30.8 | (16k ctx) | 0.9 → 1.9 GiB |
| Qwen3-4B-Instruct-2507 Q4_K_M (alt-dense) | 2.4 cold | 243 | 32.3 | 22.9 / 28.3 | 7.5 | 7,230 MiB = 2,375 + **4,608** + 247 | 6.9 → 6.9 GiB |

Two numbers per cell for the 9B are run 1 / run 2. Run 2 was ~15% slower, while
the machine was busier (load average 2.8).

Batch scaling, 4B (`llama-batched-bench`, 512-token prompt + 128 generated per sequence):

| Parallel sequences | 1 | 2 | 4 | 8 |
|---|---|---|---|---|
| Total generation tok/s | 27.9 | 30.9 | 29.9 | 29.8 |
| Total prompt tok/s | 284 | 243 | 269 | 265 |

Other measurements:

| Check | Result |
|---|---|
| Vision: main + `mmproj-F16`, `--parallel 2 --ctx-size 16384`, one 1224×2142 PNG diagram + question | load 2.4 s; `/props` → `modalities: {vision: true, video: true}`; image + text = 2,567 prompt tokens, processed in 18.4 s (140 tok/s including image encoding); answer generated at 27.4 tok/s; RSS 4.1 GiB. The answer described the diagram correctly. |
| Embedding: `--embedding --pooling last --ctx-size 8192 --parallel 4` | load 0.5 s; `/v1/embeddings` → 1024 dims; 64 inputs / 7,512 tokens in 4.5 s (≈1,690 tok/s); Metal 1,800 MiB = 603 + 896 + 300; RSS 2.4 GiB; cos(code, "a rust hello world program") 0.61 vs cos(code, "the weather is cold") 0.34 |
| `--cache-type-k q8_0 --cache-type-v q8_0` (4B, 32k) | accepted; KV cache 1,024 → 544 MiB; context total 1,225 → 745 MiB; output still correct |
| Multi-turn prefix cache (4B, 1,869-token system prompt) | turn 1: 1,869 tokens processed (6.9 s); turn 2: 85 processed, 1,865 reused (`cache_n`), 0.57 s; 9B: 14.5 s → 1.2 s |

### 4.3 What this means for Manthan on the Air

- **Memory budget.** The main model at `--ctx-size 32768 --parallel 4` takes
  ~4.1 GB of Metal memory (~3.6 GB with q8_0 KV). Adding the embedding
  sidecar (1.8 GB at `--ctx-size 8192`; less with a smaller context, since
  embedding inputs are short) and the projector (~0.7 GB plus encoder buffers)
  brings the total to ~6.6 GB. That fits the ~8–9 GB budget in
  ARCHITECTURE-PLAN §9.4. The 9B (~6.9 GB alone) does not leave room for
  anything else.
- **Throughput is a fixed pool.** About 28 tok/s for the 4B, shared by every
  active stream. For a usable stream (≥ ~10 tok/s) that means 2–3 concurrent
  generations on the 4B, or 1 on the 9B. The gateway's per-model queue and
  admission control matter more than `--parallel`. `--parallel 2` is a sensible
  default here. Keep 4 for queue and concurrency tests.
- **Prompt processing is slow.** An agent turn with an 8k-token context costs
  ~30 s on the 4B if nothing is cached. Keep the prompt prefix stable and route
  a session to the slot that holds its cache (§8.3 "prefix affinity"). The cache
  works (§4.2).
- **Load time** is ~1 s for the 4B when warm and ~3 s cold. On-demand loading of
  the vision or embedding sidecar is cheap.

## 5. llama-server: flags and endpoints we rely on

Build 11146 (`llama-server --help`, then each item exercised against a running
server).

### 5.1 Flags

| Flag (short) | Exists | Behaviour in this build | How Manthan should use it |
|---|---|---|---|
| `--host HOST` | yes | Comma-separated IPs or a `.sock` path. **Default `127.0.0.1`.** | Always pass `--host 127.0.0.1` explicitly. `lsof` confirmed `TCP 127.0.0.1:<port> (LISTEN)` only. |
| `--port PORT` | yes | Default 8080. | Pass a port from config, or a free port the manager allocates. Never rely on the default. |
| `--parallel N` (`-np`) | yes | Number of slots. Default `-1` = auto. `--ctx-size` is **split** across slots (`n_ctx_slot = ctx/N`, `/slots` shows 4×8192 for 32768/4). | Always set explicitly. |
| `--ctx-size N` (`-c`) | yes | **Total** context across all slots. Default 0 = the model's training context (262k for Qwen3.5: far too big). | Always set explicitly: per-slot context × parallel. |
| `--jinja` / `--no-jinja` | yes | **On by default** in this build. Uses the GGUF's chat template; needed for tool calls. | Pass `--jinja` explicitly anyway. |
| `--mmproj FILE` (`-mm`) | yes | Loads the vision projector; `/props` then reports `modalities.vision: true`. | Vision sidecar only. |
| `--metrics` | yes | Enables Prometheus `/metrics`. Off by default. | Always on; the manager scrapes it. |
| `--cache-type-k/-v TYPE` (`-ctk`/`-ctv`) | yes | `f32, f16, bf16, q8_0, q4_0, q4_1, iq4_nl, q5_0, q5_1`; default `f16`. q8_0 halves the KV cache. | Expose as a per-model setting (flag); default f16. |
| `--api-key KEY` / `--api-key-file` | yes | All endpoints except `/health` return **401** without `Authorization: Bearer <key>` (checked: `/v1/models`, `/metrics`, `/tokenize`). | **Use it, through the env var `LLAMA_API_KEY` only** (shown as `env: LLAMA_API_KEY` in `--help`): the manager generates a random per-launch key and never puts it on argv or in a file, so `--api-key` / `--api-key-file` stay reserved ([config.md § Sidecar hardening](config.md#sidecar-hardening-gap-01-gap-02)). Without a key llama-server logs `security: no API key is set and CORS allows all origins`, so any local web page could call the sidecar. |
| `--embedding` + `--pooling {none,mean,cls,last,rank}` | yes | Embedding-only server. Qwen3-Embedding uses `last`. | Embedding sidecar. |
| `--chat-template-kwargs JSON` | yes | Server-wide defaults for template variables; requests can also send `chat_template_kwargs`. | `{"enable_thinking":false}` per model or per request. |
| `--reasoning-format` | yes | `none` / `deepseek` (thoughts in `reasoning_content`) / `deepseek-legacy`. Observed default: reasoning is separated into `reasoning_content`. | Leave the default; map `reasoning_content` in the protocol layer. |
| `--alias` (`-a`) | yes | Model name(s) reported by the API. Default: the full model **path** (it appears in every response's `model` field). | Pass the registry id so local paths do not leak to clients (and rewrite `model` in the gateway anyway). |
| `--no-webui` | yes | Disables the built-in web UI. | Always. |
| `--fit [on\|off]` | yes | **Default on**: adjusts *unset* arguments to fit device memory. | Set ctx/parallel explicitly so `--fit` changes nothing, or pass `--fit off` for predictable behaviour. |
| `--kv-unified` (`-kvu`) | yes | One KV buffer shared across slots (default only when `--parallel` is auto). Made no throughput difference here. | Leave off. |
| `--sleep-idle-seconds N` | yes | Built-in idle sleep. | Not used; the manager owns idle unload. |
| `-lv N` | yes | Log verbosity; 4 prints the memory breakdown. | Diagnostics. |

### 5.2 Endpoints

| Endpoint | Result |
|---|---|
| `GET /health` | **Connection refused** before the socket opens, then **503** while the model loads, then **200** `{"status":"ok"}`. Observed sequence on a 4B start: `000` ×2 → `503` ×17 (50 ms apart) → `200`. Does not require the API key. |
| `POST /v1/chat/completions` `stream: true` | SSE `data: {...chat.completion.chunk...}` lines, a final chunk with `finish_reason`, a usage chunk when `stream_options.include_usage` is set (also carries llama.cpp `timings`), then `data: [DONE]`. |
| `POST /v1/chat/completions` with `tools` | `finish_reason: "tool_calls"`, `message.tool_calls[]` with an `id`, `function.name` and `function.arguments` (a JSON **string**). Streaming sends `delta.tool_calls[]` with `index`, and `arguments` arrives in fragments. Parallel calls work. |
| `POST /tokenize`, `POST /detokenize` | `{"content":"Hello, Manthan!"}` → `{"tokens":[9419,11,2286,51989,0]}` → round-trips. |
| `GET /metrics` | Prometheus text. 15 `llamacpp:` series, including `prompt_tokens_total`, `tokens_predicted_total`, `prompt_tokens_seconds`, `predicted_tokens_seconds`, `requests_processing`, `requests_deferred`, `n_busy_slots_per_decode`, `n_tokens_max`. |
| `POST /v1/embeddings` | OpenAI shape: `data[].embedding` (1024 floats) and `usage.prompt_tokens`. |
| `GET /slots` | One entry per slot with its `n_ctx`. |
| `GET /props` | `total_slots`, `model_path`, `build_info` (`b11146-7fe450e19`), `modalities`, `chat_template_caps` (`supports_tool_calls`, `supports_parallel_tool_calls`, ...). Useful for capability discovery. |
| `GET /v1/models` | Lists the model by path, or by alias when `--alias` is set. |

### 5.3 Streaming chat (main family, trimmed)

```text
$ curl -sN http://127.0.0.1:$PORT/v1/chat/completions -H 'Content-Type: application/json' -d '{
    "messages":[{"role":"user","content":"Say hello in five words."}],
    "stream":true,"max_tokens":40,"temperature":0,
    "stream_options":{"include_usage":true},
    "chat_template_kwargs":{"enable_thinking":false}}'
data: {"choices":[{"finish_reason":null,"index":0,"delta":{"role":"assistant","content":null}}],"created":...,"id":"chatcmpl-Fzx2...","model":"models/unsloth__Qwen3.5-9B-GGUF__Qwen3.5-9B-Q4_K_M.gguf","system_fingerprint":"b11146-7fe450e19","object":"chat.completion.chunk"}
data: {"choices":[{"finish_reason":null,"index":0,"delta":{"content":"Hello"}}],...}
data: {"choices":[{"finish_reason":null,"index":0,"delta":{"content":","}}],...}
data: {"choices":[{"finish_reason":null,"index":0,"delta":{"content":" how"}}],...}
...
data: {"choices":[{"finish_reason":"stop","index":0,"delta":{}}],...}
data: {"choices":[],...,"usage":{"completion_tokens":8,"prompt_tokens":18,"total_tokens":26,"prompt_tokens_details":{"cached_tokens":0}},"timings":{...}}
data: [DONE]
```

### 5.4 Tool call (main family, trimmed)

```text
$ curl -s http://127.0.0.1:$PORT/v1/chat/completions -H 'Content-Type: application/json' -d '{
    "messages":[{"role":"user","content":"What is the weather in Pune right now? Use the tool."}],
    "tools":[{"type":"function","function":{"name":"get_weather","description":"Get current weather for a city",
      "parameters":{"type":"object","properties":{"city":{"type":"string"},"unit":{"type":"string","enum":["c","f"]}},"required":["city"]}}}],
    "tool_choice":"auto","max_tokens":300,"temperature":0,"chat_template_kwargs":{"enable_thinking":false}}'
{
  "choices": [{
    "finish_reason": "tool_calls", "index": 0,
    "message": {"role": "assistant", "content": "",
      "tool_calls": [{"type": "function", "id": "uG5lRUalGu6heyAs9MOEHpWu7BLTPGND",
        "function": {"name": "get_weather", "arguments": "{\"city\":\"Pune\"}"}}]}
  }],
  "usage": {"completion_tokens": 27, "prompt_tokens": 301, "total_tokens": 328},
  "timings": {"prompt_per_second": 122.1, "predicted_per_second": 16.8, ...}
}

# streaming tool call: arguments arrive in fragments
data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"K5Un...","type":"function","function":{"name":"read_file","arguments":"{"}}]}}],...}
data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"path\":\""}}]}}],...}
data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"src"}}]}}],...}
```

### 5.5 Tool-call checks

Eight OpenAI-format checks, temperature 0, five tools (`read_file`,
`write_file`, `run_command`, `grep`, `get_weather`): exact path argument;
command string; boolean argument; two string arguments; **two parallel calls +
enum**; *no* tool when none is needed; integer argument; and a multi-turn case
(tool result fed back → final answer uses it). This is a sanity check of the
template and parser, not a benchmark. `manthan eval` (Phase 2) replaces it.

| Model | Thinking off | Thinking on |
|---|---|---|
| Qwen3.5-4B (main) | **8/8** (15 s) | **8/8** (34 s) |
| Qwen3.5-9B (smart) | **8/8** (26 s) | not run |
| Qwen3.5-0.8B (tiny) | 6/8: called `run_command` instead of `grep`, with a degenerate, truncated `arguments` string (invalid JSON); answered the weather question without calling the tool | not run |
| Qwen3-4B-Instruct-2507 (alt-dense) | 7/8: refused to call `run_command` | n/a |

### 5.6 Prefix cache across turns

With `cache_prompt: true` (the default), turn 2 of a conversation reuses turn
1's prompt in this build, for the hybrid Qwen3.5 too: `cache_n` 1,865 of 1,950
tokens, so prefill dropped from 6.9 s to 0.57 s on the 4B. (Some 2026 llama.cpp
builds had a bug where hybrid models re-processed the whole prompt every turn.
Re-check this whenever the llama.cpp version changes.)

## 6. Re-running

```bash
scripts/setup-mac.sh                       # tools (idempotent)
scripts/download-models.sh                 # default set, 4.6 GB, verified
scripts/download-models.sh smart alt-dense # optional alternates
scripts/download-models.sh --verify        # re-check hashes of what is present
scripts/bench_llama_server.py --model models/unsloth__Qwen3.5-4B-GGUF__Qwen3.5-4B-Q4_K_M.gguf --extra "-lv 4"
```

To change a model: pick a commit on Hugging Face, read
`GET https://huggingface.co/api/models/<repo>/revision/<commit>?blobs=true`
for the file's `size` and `lfs.sha256`, update the `MODELS` table in the
script and §3 here, and re-run the benchmark.
