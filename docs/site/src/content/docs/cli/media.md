---
title: Media
description: How the manthan agent reads pictures, PDFs, Word, PowerPoint and Excel files, notebooks, audio and video, and what to install for each.
sidebar:
  order: 6.6
---

:::note[Early release]
Media input is off by default (`[media] enabled = false`). Keys may still change before the
first release.
:::

With `[media] enabled = true` in `~/.manthan/config.toml`, the agent converts media files into
text and images the model can use. It does so when the model calls `read` on such a file, when
`web_fetch` downloads one, when you mention one with `@`, and when a client sends a pasted image.
With media input off, these files are refused as binary, as before.

## What it reads

| Kind | Files | What the model gets | Needs |
|---|---|---|---|
| Pictures | `.png`, `.jpg`, `.gif`, `.webp` | the picture, made smaller to `max_image_side` | nothing |
| PDF | `.pdf` | the text of each page; a picture of pages with figures or without text | the pdfium library |
| Word | `.docx` | headings, lists, tables as Markdown, and the pictures | nothing |
| PowerPoint | `.pptx` | each slide's text, its pictures and its speaker notes | nothing |
| Spreadsheets | `.xlsx`, `.xls`, `.ods`, `.csv`, `.tsv` | each sheet as a Markdown table with column types | nothing |
| Notebooks | `.ipynb` | the cells with their outputs, plotted images included | nothing |
| Audio | `.mp3`, `.wav`, `.m4a`, `.ogg`, `.flac`, ... | a transcript with times | `ffmpeg` and `whisper-cli`, or a server |
| Video | `.mp4`, `.mov`, `.webm`, `.mkv` | evenly spaced frames and a transcript | `ffmpeg` (and audio's needs for the transcript) |

Long files are read in parts. The result ends with a line such as
`[Not included: pages 21–80 (read with pages "21-40")]`, and the model asks for the next part
with `read`'s `pages` (pages, slides, rows or cells: `"3"` or `"21-40"`) or `seconds` (audio and
video: `"30-90"` or `"1:30-2:00"`). A `.csv` file is read as plain text unless `pages` is given.

## Models without vision

A model whose capabilities do not include vision never gets image blocks. Each image becomes a
short note instead. With `vision_fallback = true` and `vision_model = "<provider>/<model>"`, a
vision model describes each image (with any text in it) and the description goes in its place.
The server flag `agent.media.vision_model` gives a default `vision_model` for a whole
organisation; a value in your own `config.toml` wins.

Only the newest `max_images` images go into a request; older ones become a note telling the model
to read the file again.

## Installing the programs

Pictures, Office files, spreadsheets and notebooks need nothing else. For the rest:

- **pdfium** (PDF): download the prebuilt library from the pdfium-binaries project and put it in
  `~/.manthan/lib/pdfium/`, or set `pdfium_library`. The exact commands and the checksum to check
  are in `docs/ops/agent-test-setup.md` in the source repository.
- **ffmpeg** (audio and video): `brew install ffmpeg` on macOS, `apt install ffmpeg` on Debian and
  Ubuntu. It must be on `PATH`, or set `ffmpeg`.
- **whisper.cpp** (transcripts): `brew install whisper-cpp`, and a model such as
  `ggml-base.en.bin`, set as `whisper_model`. Instead, `transcription_model =
  "<provider>/<model>"` sends the audio to a server with a transcription endpoint (Manthan Server
  or any OpenAI-compatible one).

When a program is missing, the result tells the model (and you) what to install.

## Safety

The agent runs `ffmpeg`, `ffprobe` and `whisper-cli` directly, never through a shell, with the
file's absolute path as one argument, so a file name cannot become a command. Each program is
stopped after `program_timeout_secs`, its output is capped, and it is killed when you interrupt
the turn. Files larger than `max_file_bytes` are refused; Office files that would inflate past a
fixed limit are refused too. Mentions and pasted image paths are checked by the permission rules
like a `read` of the same path.

All `[media]` keys are listed on [Settings](../settings/).
