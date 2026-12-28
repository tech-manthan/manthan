# ADR-0027: Media pipeline in Rust crates, pdfium loaded at run time, ffmpeg and whisper as programs

- **Status:** Accepted
- **Date:** 2026-12-29
- **Deciders:** coordinator (Phase 4.0 contract step), within ARCHITECTURE-PLAN §7.1

## Context

The agent should read images, PDFs, Office files, audio and video and pass them to vision
models, or to a text description when the model has no vision. Licences must stay permissive
and the binary should not grow with codecs.

## Decision

- `image` (png, jpeg, gif, webp) to decode and resize; `calamine` for spreadsheets; `zip` +
  `quick-xml` for docx/pptx text; `pdfium-render` with pdfium loaded from a path or the system
  at run time (not shipped, not linked); `ffmpeg` and `whisper.cpp` run as external programs
  under the sandbox. Each missing piece degrades to a clear `MissingTool` message.
- Vision fallback: a configured vision model describes images for text-only models (off by default).
- Crate `manthan-media` with no dependency on the agent crates.

## Consequences

- New duplicate `miniz_oxide` (png) skipped in deny.toml; build scripts reviewed.
- PDF needs a pdfium library on the machine; the docs say where to get one.

## Alternatives considered

- **pdf-extract / lopdf:** text only and weak on real-world PDFs; no page images.
- **Linking ffmpeg:** LGPL/GPL builds and a large binary.
