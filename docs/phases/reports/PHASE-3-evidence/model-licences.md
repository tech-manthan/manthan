# Model licence review (2026-12-26)

**Not legal advice.** This records what each model's Hugging Face page declares, checked on
2026-12-26, so the owner can decide what may be offered on a public service. It covers the curated
catalogue (`crates/manthan-catalog/data/curated.toml`), the models the owner serves on this Mac and
on the GPU workers, and the other models the docs tell people to install.

## How it was checked

For each repo: `GET https://huggingface.co/api/models/<owner>/<repo>` and read `cardData.license`,
`cardData.license_link` and `gated`. For the original (non-GGUF) Qwen repos the `LICENSE` file was
downloaded and its first line read (`Apache License Version 2.0, January 2004`; the Qwen3-8B file
names "Copyright 2024 Alibaba Cloud"). For Gemma the Gemma Terms of Use
(<https://ai.google.dev/gemma/terms>, "Last modified: April 1, 2026") and the Prohibited Use Policy
(<https://ai.google.dev/gemma/prohibited_use_policy>) were read.

## Results

| Model | Where it is used | Repo(s) checked | Declared licence | Commercial use | Duties | Verified |
|---|---|---|---|---|---|---|
| Qwen3 4B Instruct 2507 | Served on the Mac | `Qwen/Qwen3-4B-Instruct-2507`; GGUF `unsloth/Qwen3-4B-Instruct-2507-GGUF` | Apache-2.0 | Yes | Keep the licence and NOTICE when redistributing the weights; state changes to files you redistribute; no use of Qwen/Alibaba trademarks to endorse | Yes (API + LICENSE file) |
| Qwen3 4B Thinking 2507 | Served on the Mac | `Qwen/Qwen3-4B-Thinking-2507`; GGUF `unsloth/Qwen3-4B-Thinking-2507-GGUF` | Apache-2.0 | Yes | As above | Yes (API) |
| Qwen3.5 0.8B | Served on the Mac | `Qwen/Qwen3.5-0.8B`; GGUF `unsloth/Qwen3.5-0.8B-GGUF` | Apache-2.0 | Yes | As above | Yes (API + LICENSE file) |
| Qwen3-Embedding 0.6B | Served on the Mac; curated | `Qwen/Qwen3-Embedding-0.6B`, `Qwen/Qwen3-Embedding-0.6B-GGUF` | Apache-2.0 | Yes | As above | Yes (API; no `license_link` on the card) |
| Qwen3 8B | GPU workers (vLLM) | `Qwen/Qwen3-8B` | Apache-2.0 | Yes | As above | Yes (API + LICENSE file) |
| Qwen3 0.6B | Curated | `ggml-org/Qwen3-0.6B-GGUF`, `Qwen/Qwen3-0.6B` | Apache-2.0 | Yes | As above | Yes (API) |
| Qwen3 4B | Curated | `ggml-org/Qwen3-4B-GGUF`, `Qwen/Qwen3-4B` | Apache-2.0 | Yes | As above | Yes (API) |
| Qwen3 1.7B | GPU guide examples | `Qwen/Qwen3-1.7B` | Apache-2.0 | Yes | As above | Yes (API) |
| Qwen3.5 4B | Docs example | `unsloth/Qwen3.5-4B-GGUF`, `Qwen/Qwen3.5-4B` | Apache-2.0 | Yes | As above | Yes (API) |
| Qwen2.5 7B Instruct AWQ | GPU guide example | `Qwen/Qwen2.5-7B-Instruct-AWQ` | Apache-2.0 | Yes | As above | Yes (API) |
| Qwen3-Reranker 0.6B | Rerank guide | `ggml-org/Qwen3-Reranker-0.6B-Q8_0-GGUF`, `Qwen/Qwen3-Reranker-0.6B` | Apache-2.0 | Yes | As above | Yes (API) |
| Gemma 3 4B instruct | Curated (vision) | `ggml-org/gemma-3-4b-it-GGUF`; upstream `google/gemma-3-4b-it` (gated, manual acceptance) | Gemma Terms of Use (custom, not open source) | Yes, with conditions | See below | Yes (API + terms page) |
| Whisper (whisper.cpp models) | Transcription guide | `ggerganov/whisper.cpp`, `openai/whisper-large-v3-turbo` | MIT | Yes | Keep the copyright and licence notice when redistributing | Yes (API) |

Not verified: the exact GGUF repo of each model the owner downloaded to the Mac (this review did
not read `manthan.toml`, the database or `models/`). If a model came from another quantiser than
the ones listed, check that repo's card; quantisers normally keep the upstream licence, but the
card is what counts. Run `manthan-server models curated` and the console's model list to compare.

## Apache-2.0 models (all Qwen models above)

- Serving them as a hosted service, free or paid, is allowed. Hosting is not "redistribution",
  so the notice duties apply only if the weights themselves are handed out (for example a
  download link or a Docker image with the weights inside).
- If the weights are redistributed: include the licence text, keep any NOTICE file, and mark
  modified files.
- No trademark licence: do not present the service as made or endorsed by Alibaba/Qwen. Naming the
  model ("Qwen3 8B") to say what runs is fine.
- No use restrictions beyond the law; our own Acceptable Use Policy adds ours.
- Output: the licence claims nothing over generated text.

## Gemma 3 (curated `gemma-3-4b`)

The Gemma Terms of Use allow commercial use, including as a hosted service, on these conditions
(sections 3.1 and 3.2):
1. The use restrictions of section 3.2 (the Prohibited Use Policy) must be an **enforceable part
   of our terms** with users, and users must be told the model is subject to them. The draft
   Acceptable Use Policy (`docs/legal/acceptable-use-policy.md`, section 3) does this.
2. Users must be given a copy of (or link to) the Gemma Terms of Use.
3. Distributions other than through a hosted service need a `NOTICE` file with: "Gemma is provided
   under and subject to the Gemma Terms of Use found at gemma.ai/resources/terms".
4. Modified files must say they were modified.
5. Google may restrict use it believes breaks the terms, and may update the terms (they were last
   changed on April 1, 2026; the page says Gemma 4 has a separate licence).
6. Google claims no rights in outputs.

**Decision for the owner:** either keep Gemma out of the public service (simplest), or publish the
AUP with section 3 and link the Gemma terms on the model list before offering it.

## Recommendation

- All the models the owner serves today (Qwen3 4B Instruct 2507, Qwen3 4B Thinking 2507,
  Qwen3.5 0.8B, Qwen3-Embedding 0.6B, Qwen3 8B) are Apache-2.0 and fine for a free or paid public
  service.
- The catalogue's licence field is the repo's declared licence and is shown before install; the
  install already requires `accept_license` and records who accepted it in the audit log
  (threat T-CAT-07).
- Re-check a model's card whenever a new model is added; add a row here.
