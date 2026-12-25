---
title: Set up audio transcription
description: Install whisper.cpp and a Whisper model, register it, and turn on /v1/audio/transcriptions.
sidebar:
  order: 22
---

By the end of this page your server answers `POST /v1/audio/transcriptions`
(see [Audio transcription](../../connect/transcription/)) with a Whisper model running locally
through whisper.cpp's `whisper-server`. Manthan starts and stops `whisper-server` the way it does
`llama-server`: on a loopback port, on demand, within the memory budget, restarted if it fails.

## 1. Install whisper.cpp

```bash title="macOS (Homebrew)"
brew install whisper-cpp
whisper-server --help | head -3
```

```bash title="Linux"
# Build from source (MIT licence): https://github.com/ggml-org/whisper.cpp
git clone https://github.com/ggml-org/whisper.cpp && cd whisper.cpp
cmake -B build && cmake --build build -j --config Release
sudo cp build/bin/whisper-server /usr/local/bin/
```

```powershell title="Windows"
# Download a release zip of whisper.cpp from its GitHub releases page,
# unpack it, and note the full path of whisper-server.exe.
```

If `whisper-server` is not on the `PATH` of the server, set its path:

```toml
[backends.whisper]
binary = "/opt/whisper/bin/whisper-server"   # example path
```

## 2. Get a Whisper model

whisper.cpp uses its own `ggml-*.bin` model files (MIT licence). `base.en` (148 MB, English only)
is fast and good on a laptop; `small` or `medium` are better and slower; models without `.en`
know other languages too.

```bash title="macOS and Linux"
scripts/download-models.sh whisper          # ggml-base.en.bin into the models folder
```

or download `ggml-base.en.bin` from the Hugging Face repository `ggerganov/whisper.cpp` into
your models folder (`backends.models_dir`).

## 3. Register it

```toml
[[models]]
name = "my-whisper"                      # example name
backend = "llama_server"                 # local sidecar; the capability picks whisper-server
capabilities = ["transcription"]         # alone
path = "ggerganov__whisper.cpp__ggml-base.en.bin"
```

A model whose capabilities are `["transcription"]` runs on `whisper-server` instead of
`llama-server`. Settings in `[backends.whisper]` ([settings](../../reference/settings/)):

| Key | Default | What it does |
|---|---|---|
| `binary` | `"whisper-server"` | the program, by name on `PATH` or a full path |
| `startup_timeout` | `"60s"` | time to load the model |
| `threads` | `0` | CPU threads; 0 = whisper's default |
| `convert` | `false` | convert other audio types with ffmpeg first (needs ffmpeg) |
| `ffmpeg` | `"ffmpeg"` | ffmpeg, by name on `PATH` or a full path |
| `extra_args` | `[]` | extra decoding options; only an allow-list (beam size, thresholds, flash attention…) is accepted |

`whisper-server` reads wav and mp3 directly. For flac, ogg, m4a, mp4 or webm turn on
`convert` and install ffmpeg (`brew install ffmpeg`, or your Linux package manager).

### A remote engine instead

An `openai_compat` model with the `transcription` capability sends the form to
`{url}/audio/transcriptions`, for example a vLLM server running a Whisper model.

## 4. Turn the route on

```bash
manthan-server --config <config> flags set features.audio_transcriptions true
```

The size limit is the flag `files.max_bytes` (default 25 MiB). Each second of audio counts as
one prompt token in usage and quotas.

## 5. Check it

Restart the server, then:

```bash title="macOS and Linux"
curl "$MANTHAN_BASE_URL/audio/transcriptions" -H "Authorization: Bearer $MANTHAN_API_KEY" \
  -F file=@hello.wav -F model=my-whisper
```

The first request loads the model (a second or two for `base.en`). If it fails, `manthan-server
doctor` and the sidecar log in `{data.dir}/sidecars/` say why; "whisper-server is not installed"
means the `binary` was not found.
