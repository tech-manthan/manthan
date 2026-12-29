# manthan-media

The multimodal input pipeline (ARCHITECTURE-PLAN §10.4). [`detect`] names a file's
[`MediaKind`] from its first bytes and extension; a [`MediaConverter`] turns it into
[`Converted`] parts: text, tables, and images resized to the model's limits. When the model has
no vision, a [`VisionFallback`] (a vision model on Manthan Server, `manthan-vision`) describes
the images as text first.

| Kind | How |
|---|---|
| Images | `image` crate: decode, downscale to the model's maximum side, re-encode PNG or JPEG |
| PDF | `pdfium-render` with a pdfium library found at run time (`media.pdfium_library`); text per page, pages without text rendered as images |
| docx, pptx | zip + XML (`zip`, `quick-xml`): text in reading order; slide images need LibreOffice (optional, external) |
| xlsx, csv | `calamine`; first rows plus the schema, more on request |
| Notebooks | JSON: cells, outputs, output images |
| Audio | `whisper.cpp` as an external program or Manthan Server's transcription endpoint |
| Video | `ffmpeg` as an external program: evenly spaced frames (one every `video_frame_interval_secs`, at most `video_max_frames`) plus the audio transcript |

External programs are found on `PATH` or named in `[media]`; none is bundled. Contract:
`docs/specs/agent-extensions.md` § Media. Decision record: ADR-0027.
