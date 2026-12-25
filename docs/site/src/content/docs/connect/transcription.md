---
title: Audio transcription
description: Turn speech into text with POST /v1/audio/transcriptions, OpenAI-compatible, from curl or the OpenAI SDKs.
sidebar:
  order: 8
---

By the end of this page you will send an audio file to `POST /v1/audio/transcriptions` and get
its text back, as plain text, JSON with timings, or subtitles. The route has the shape of
OpenAI's, so the OpenAI SDKs work unchanged.

You need a model with the `transcription` capability (a whisper.cpp model) and the flag
`features.audio_transcriptions` on for you. Your admin sets them up:
[Set up audio transcription](../../admin/transcription/). The model name below (`my-whisper`)
is an example.

## The form

The body is `multipart/form-data`, not JSON.

| Field | Required | What it is |
|---|---|---|
| `file` | yes | the audio: wav or mp3 always work; flac, ogg, m4a, mp4 and webm when your admin turned on conversion. At most `files.max_bytes` (default 25 MiB) |
| `model` | yes | a model with the `transcription` capability |
| `language` | no | ISO 639-1 code such as `en`; default: detected |
| `prompt` | no | words that guide spelling, for example names |
| `response_format` | no | `json` (default), `text`, `verbose_json`, `srt` or `vtt` |
| `temperature` | no | 0 to 1 |

Answers: `json` gives `{"text": "…"}`. `verbose_json` adds `language`, `duration` (seconds) and
`segments` with `start` and `end` times. `text` is plain text. `srt` and `vtt` are subtitle files
with one cue per segment.

Each second of audio counts as one prompt token against your quota.

## curl

```bash title="macOS and Linux"
curl "$MANTHAN_BASE_URL/audio/transcriptions" \
  -H "Authorization: Bearer $MANTHAN_API_KEY" \
  -F file=@meeting.wav \
  -F model=my-whisper \
  -F response_format=verbose_json
```

```powershell title="Windows (PowerShell 7)"
$form = @{ file = Get-Item "meeting.wav"; model = "my-whisper"; response_format = "srt" }
Invoke-RestMethod -Method Post -Uri "$env:MANTHAN_BASE_URL/audio/transcriptions" `
  -Headers @{ Authorization = "Bearer $env:MANTHAN_API_KEY" } -Form $form
```

## Python (OpenAI SDK)

```python
import os
from openai import OpenAI

client = OpenAI(base_url=os.environ["MANTHAN_BASE_URL"], api_key=os.environ["MANTHAN_API_KEY"])

with open("meeting.wav", "rb") as audio:
    result = client.audio.transcriptions.create(model="my-whisper", file=audio)
print(result.text)

with open("meeting.wav", "rb") as audio:
    subtitles = client.audio.transcriptions.create(
        model="my-whisper", file=audio, response_format="srt"
    )
print(subtitles)
```

## JavaScript (OpenAI SDK)

```js
import fs from "node:fs";
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: process.env.MANTHAN_BASE_URL,
  apiKey: process.env.MANTHAN_API_KEY,
});

const result = await client.audio.transcriptions.create({
  model: "my-whisper",
  file: fs.createReadStream("meeting.wav"),
  language: "en",
});
console.log(result.text);
```

## Errors

| Status | Code | Why |
|---|---|---|
| 403 | `feature_disabled` (`param` `features.audio_transcriptions`) | transcription is off for you |
| 400 | `invalid_body` (`param` `file`) | no file, or not an audio type the server knows |
| 400 | `invalid_body` | a bad `language`, `response_format` or `temperature`, or an unknown field |
| 400 | `unsupported_parameter` | `stream=true`, or a model without `transcription` |
| 413 | `request_too_large` (`param` `files.max_bytes`) | the file is too large |
| 415 | `unsupported_media_type` | the body is not a multipart form |
| 502 | `backend_error` | the engine could not read the audio (try wav, or ask your admin to turn on conversion) |
