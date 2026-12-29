//! Media input: the media pipeline behind `read`, `web_fetch`, `@` mentions and pasted
//! images, and the images of tool results and user messages in requests (image blocks for a
//! vision model; a description from the vision fallback model, or a note, for others).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use manthan_agent_protocol::{ImagePart, ImageSource, Item, ItemId, ItemKind, UserContent};
use manthan_media::{
    Converted, MediaConverter, MediaError, MediaKind, ModelLimits, Part, Pipeline, Range, Segment,
    Transcriber, Transcript, VisionFallback,
};
use manthan_providers::{
    ChatRequest, ContentBlock, Message, ModelProvider, ProviderEvent, Role, ToolChoice,
    TranscriptionRequest,
};
use manthan_tools::media::{MediaFailure, MediaHook, MediaOutput, MediaRange};
use tokio_util::sync::CancellationToken;

use crate::config::AgentConfig;

/// Most bytes of a vision fallback answer kept.
const MAX_DESCRIPTION_CHARS: usize = 4000;

/// The media pipeline and the models it uses, shared by every thread.
pub(crate) struct MediaService {
    pipeline: Pipeline,
    fallback: Option<Arc<ProviderVision>>,
}

impl MediaService {
    /// `None` when `[media]` is off.
    pub(crate) fn new(
        config: &AgentConfig,
        home: &Path,
        providers: &std::collections::BTreeMap<String, Arc<dyn ModelProvider>>,
    ) -> Option<Self> {
        let media = &config.media;
        if !media.enabled {
            return None;
        }
        let mut pipeline = Pipeline::new(media.clone()).with_home(home);
        if let Some((provider, model)) = media
            .transcription_model
            .as_deref()
            .and_then(|m| resolve(m, providers))
        {
            pipeline = pipeline.with_transcriber(Arc::new(ProviderTranscriber { provider, model }));
        }
        let fallback = media
            .vision_fallback
            .then(|| {
                media
                    .vision_model
                    .as_deref()
                    .and_then(|m| resolve(m, providers))
            })
            .flatten()
            .map(|(provider, model)| Arc::new(ProviderVision { provider, model }));
        Some(Self { pipeline, fallback })
    }

    /// Starts the pipeline's outside programs (ffmpeg, whisper-cli) through `wrapper`.
    pub(crate) fn sandboxed(self, wrapper: Arc<dyn manthan_media::CommandWrapper>) -> Self {
        Self {
            pipeline: self.pipeline.with_command_wrapper(wrapper),
            ..self
        }
    }

    fn limits(&self) -> ModelLimits {
        let c = self.pipeline.config();
        ModelLimits {
            vision: true,
            max_image_side: c.max_image_side,
            max_images: c.max_images,
        }
    }

    /// Most images sent in one request.
    pub(crate) fn max_images(&self) -> usize {
        usize::try_from(self.pipeline.config().max_images).unwrap_or(usize::MAX)
    }

    /// The hook the tools get.
    pub(crate) fn hook(self: &Arc<Self>) -> Arc<dyn MediaHook> {
        Arc::new(Hook(Arc::clone(self)))
    }

    /// Whether a model without vision can still get descriptions.
    pub(crate) fn has_fallback(&self) -> bool {
        self.fallback.is_some()
    }

    /// The images of a pasted or attached image, resized to the limits.
    pub(crate) async fn user_image(
        &self,
        source: &ImageSource,
        cwd: &Path,
        cancel: CancellationToken,
    ) -> Result<MediaOutput, String> {
        let converted = match source {
            ImageSource::Base64 { media_type, data } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data.trim())
                    .map_err(|e| format!("the pasted image is not valid base64: {e}"))?;
                let ext = media_type.rsplit('/').next().unwrap_or("png");
                self.pipeline
                    .convert_bytes(
                        bytes,
                        &format!("pasted.{ext}"),
                        &Range::default(),
                        &self.limits(),
                        cancel,
                    )
                    .await
            }
            ImageSource::Path { path } => {
                let path = if path.is_absolute() {
                    path.clone()
                } else {
                    cwd.join(path)
                };
                self.pipeline
                    .convert(&path, &Range::default(), &self.limits(), cancel)
                    .await
            }
            ImageSource::Url { url } => {
                return Ok(MediaOutput {
                    text: format!(
                        "[Image at {url}: not downloaded; use web_fetch on the URL to see it.]"
                    ),
                    ..MediaOutput::default()
                });
            }
            _ => return Err("this kind of image is not supported".to_owned()),
        };
        converted.map(output).map_err(|e| e.to_string())
    }

    /// Describes `image` with the fallback model.
    pub(crate) async fn describe(
        &self,
        image: &ImagePart,
        cancel: CancellationToken,
    ) -> Option<Result<String, String>> {
        let fallback = self.fallback.as_ref()?;
        let part = Part::Image {
            media_type: image.media_type.clone(),
            data: image.data.clone(),
            label: image.label.clone(),
        };
        Some(
            fallback
                .describe(&part, cancel)
                .await
                .map_err(|e| e.to_string()),
        )
    }
}

/// `"<provider>/<model>"` resolved against the configured providers.
fn resolve(
    name: &str,
    providers: &std::collections::BTreeMap<String, Arc<dyn ModelProvider>>,
) -> Option<(Arc<dyn ModelProvider>, String)> {
    let (provider, model) = name.split_once('/')?;
    let p = providers.get(provider.trim())?;
    let model = model.trim();
    (!model.is_empty()).then(|| (Arc::clone(p), model.to_owned()))
}

/// Text with `[Image: label]` markers, the images, the omitted note.
fn output(converted: Converted) -> MediaOutput {
    let mut out = MediaOutput {
        omitted: converted.omitted,
        ..MediaOutput::default()
    };
    for part in converted.parts {
        match part {
            Part::Text { text } => {
                if !out.text.is_empty() && !out.text.ends_with('\n') {
                    out.text.push('\n');
                }
                out.text.push_str(&text);
            }
            Part::Image {
                media_type,
                data,
                label,
            } => {
                if !out.text.contains(&format!("[Image: {label}]")) {
                    if !out.text.is_empty() && !out.text.ends_with('\n') {
                        out.text.push('\n');
                    }
                    let _ = write!(out.text, "[Image: {label}]");
                }
                out.images.push(ImagePart {
                    media_type,
                    data,
                    label,
                });
            }
            _ => {}
        }
    }
    out
}

fn failure(e: MediaError) -> MediaFailure {
    match e {
        MediaError::Cancelled => MediaFailure::Cancelled,
        other => MediaFailure::Message(other.to_string()),
    }
}

/// The tools' view of the service.
struct Hook(Arc<MediaService>);

#[async_trait]
impl MediaHook for Hook {
    fn converts(&self, path: &Path, head: &[u8], ranged: bool) -> bool {
        match manthan_media::detect(path, head) {
            MediaKind::Csv => ranged,
            MediaKind::Other => false,
            _ => true,
        }
    }

    async fn convert_file(
        &self,
        path: &Path,
        range: MediaRange,
        cancel: CancellationToken,
    ) -> Result<MediaOutput, MediaFailure> {
        let range = Range {
            pages: range.pages,
            seconds: range.seconds,
        };
        self.0
            .pipeline
            .convert(path, &range, &self.0.limits(), cancel)
            .await
            .map(output)
            .map_err(failure)
    }

    async fn convert_body(
        &self,
        body: Vec<u8>,
        content_type: &str,
        name: &str,
        cancel: CancellationToken,
    ) -> Option<Result<MediaOutput, MediaFailure>> {
        let name = name_for(name, content_type);
        let head = &body[..body.len().min(64)];
        if matches!(
            manthan_media::detect(Path::new(&name), head),
            MediaKind::Other
        ) {
            return None;
        }
        Some(
            self.0
                .pipeline
                .convert_bytes(body, &name, &Range::default(), &self.0.limits(), cancel)
                .await
                .map(output)
                .map_err(failure),
        )
    }
}

/// A file name whose extension matches the content type, for detection.
fn name_for(name: &str, content_type: &str) -> String {
    let ext = match content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "application/pdf" => "pdf",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        _ => {
            return if name.is_empty() {
                "download".to_owned()
            } else {
                name.to_owned()
            };
        }
    };
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("download");
    format!("{stem}.{ext}")
}

/// Transcribes through a provider's transcription endpoint.
struct ProviderTranscriber {
    provider: Arc<dyn ModelProvider>,
    model: String,
}

#[async_trait]
impl Transcriber for ProviderTranscriber {
    async fn transcribe(
        &self,
        path: &Path,
        cancel: CancellationToken,
    ) -> Result<Transcript, MediaError> {
        let audio = tokio::fs::read(path)
            .await
            .map_err(|e| MediaError::Invalid(e.to_string()))?;
        let request = TranscriptionRequest {
            model: self.model.clone(),
            file_name: path.file_name().map_or_else(
                || "audio.wav".to_owned(),
                |n| n.to_string_lossy().into_owned(),
            ),
            audio,
            language: None,
        };
        let t = tokio::select! {
            r = self.provider.transcribe(request) => r,
            () = cancel.cancelled() => return Err(MediaError::Cancelled),
        }
        .map_err(|e| MediaError::Failed(format!("transcription failed: {e}")))?;
        let segments = t
            .segments
            .into_iter()
            .map(|s| Segment {
                start: s.start,
                end: s.end,
                text: s.text.trim().to_owned(),
            })
            .collect();
        Ok(Transcript {
            segments,
            text: t.text.trim().to_owned(),
        })
    }
}

/// Describes images with a vision model.
struct ProviderVision {
    provider: Arc<dyn ModelProvider>,
    model: String,
}

#[async_trait]
impl VisionFallback for ProviderVision {
    async fn describe(
        &self,
        image: &Part,
        cancel: CancellationToken,
    ) -> Result<String, MediaError> {
        let Part::Image {
            media_type, data, ..
        } = image
        else {
            return Err(MediaError::Unsupported("not an image".to_owned()));
        };
        let request = ChatRequest {
            model: self.model.clone(),
            system: vec![
                "Describe the image for a reader who cannot see it. Give every piece of text \
                 in it word for word, then the layout, charts, diagrams and anything notable. \
                 Answer with the description only."
                    .to_owned(),
            ],
            messages: vec![Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Image {
                        media_type: media_type.clone(),
                        data: data.clone(),
                    },
                    ContentBlock::Text {
                        text: "Describe this image.".to_owned(),
                    },
                ],
            }],
            tools: Vec::new(),
            tool_choice: ToolChoice::Auto,
            max_output_tokens: Some(1024),
            temperature: None,
            reasoning: None,
            cache_points: Vec::new(),
        };
        let mut stream = tokio::select! {
            r = self.provider.stream_chat(request) => r,
            () = cancel.cancelled() => return Err(MediaError::Cancelled),
        }
        .map_err(|e| MediaError::Failed(format!("the vision model failed: {e}")))?;
        let mut text = String::new();
        loop {
            let next = tokio::select! {
                n = futures::StreamExt::next(&mut stream) => n,
                () = cancel.cancelled() => return Err(MediaError::Cancelled),
            };
            match next {
                Some(Ok(ProviderEvent::TextDelta { text: t })) => {
                    if text.chars().count() < MAX_DESCRIPTION_CHARS {
                        text.push_str(&t);
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    return Err(MediaError::Failed(format!("the vision model failed: {e}")));
                }
                None => break,
            }
        }
        let text: String = text.trim().chars().take(MAX_DESCRIPTION_CHARS).collect();
        if text.is_empty() {
            return Err(MediaError::Failed(
                "the vision model gave no description".to_owned(),
            ));
        }
        Ok(text)
    }
}

/// Images kept for requests: those of user messages (mentions, pasted images) by item, and
/// descriptions for models without vision by (item, index).
#[derive(Default)]
pub(crate) struct MediaState {
    /// Images attached to user messages.
    pub user_images: HashMap<ItemId, Vec<ImagePart>>,
    /// Fallback descriptions, or the reason there is none.
    pub descriptions: HashMap<(ItemId, usize), String>,
}

/// How images go into a request.
pub(crate) struct ImagePlan<'a> {
    /// The model takes image blocks.
    pub vision: bool,
    /// Images sent at most (the newest).
    pub max_images: usize,
    /// Stored images and descriptions.
    pub state: &'a MediaState,
}

/// The images of an item, in order.
pub(crate) fn images_of<'a>(item: &'a Item, state: &'a MediaState) -> &'a [ImagePart] {
    match &item.kind {
        ItemKind::ToolResult(r) => &r.output.images,
        ItemKind::UserMessage { .. } => state.user_images.get(&item.id).map_or(&[], Vec::as_slice),
        _ => &[],
    }
}

impl ImagePlan<'_> {
    /// The blocks for the images of `item`; `kept` is how many of the newest images remain
    /// to be sent from here back (counted down from the end of the thread).
    pub(crate) fn blocks(
        &self,
        item: &Item,
        index_from_end: &HashMap<(ItemId, usize), usize>,
    ) -> Vec<ContentBlock> {
        let images = images_of(item, self.state);
        let mut out = Vec::new();
        for (i, image) in images.iter().enumerate() {
            let rank = index_from_end
                .get(&(item.id, i))
                .copied()
                .unwrap_or(usize::MAX);
            if rank >= self.max_images {
                out.push(ContentBlock::Text {
                    text: format!(
                        "[Image {}: left out to save context; read the file again to see it.]",
                        image.label
                    ),
                });
            } else if self.vision {
                out.push(ContentBlock::Image {
                    media_type: image.media_type.clone(),
                    data: image.data.clone(),
                });
            } else {
                let text = match self.state.descriptions.get(&(item.id, i)) {
                    Some(d) => format!("[Image {} (described by another model): {d}]", image.label),
                    None => format!(
                        "[Image {}: this model cannot see images. Set media.vision_model to a \
                         vision model to get descriptions.]",
                        image.label
                    ),
                };
                out.push(ContentBlock::Text { text });
            }
        }
        out
    }
}

/// Rank of each image counted from the newest (0 = newest), over `items`.
pub(crate) fn ranks(items: &[&Item], state: &MediaState) -> HashMap<(ItemId, usize), usize> {
    let mut out = HashMap::new();
    let mut rank = 0;
    for item in items.iter().rev() {
        let n = images_of(item, state).len();
        for i in (0..n).rev() {
            out.insert((item.id, i), rank);
            rank += 1;
        }
    }
    out
}

/// Fills in fallback descriptions of the images that will be sent, for a model without
/// vision. A failure is stored as the description, so it is tried once.
pub(crate) async fn describe_pending(
    service: &MediaService,
    items: &[Item],
    state: &mut MediaState,
    cancel: &CancellationToken,
) {
    if !service.has_fallback() {
        return;
    }
    let live: Vec<&Item> = crate::context::live_items(items);
    let ranks = ranks(&live, state);
    let max = service.max_images();
    let mut todo = Vec::new();
    for item in &live {
        for (i, image) in images_of(item, state).iter().enumerate() {
            let key = (item.id, i);
            if ranks.get(&key).is_some_and(|r| *r < max) && !state.descriptions.contains_key(&key) {
                todo.push((key, image.clone()));
            }
        }
    }
    for (key, image) in todo {
        if cancel.is_cancelled() {
            return;
        }
        let text = match service.describe(&image, cancel.child_token()).await {
            Some(Ok(d)) => d,
            Some(Err(e)) => format!("no description ({e})"),
            None => return,
        };
        state.descriptions.insert(key, text);
    }
}

/// Converts the media of a user message: media mentions and images. Returns the texts to
/// attach and the images.
pub(crate) async fn user_media(
    service: &MediaService,
    content: &[UserContent],
    cwd: &Path,
    allowed: impl Fn(&Path) -> Result<(), String>,
    cancel: &CancellationToken,
) -> (Vec<String>, Vec<ImagePart>) {
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for part in content {
        let UserContent::Image { source } = part else {
            continue;
        };
        if let Some(path) = image_path(source, cwd)
            && let Err(reason) = allowed(&path)
        {
            texts.push(format!(
                "<image path=\"{}\">Not attached: {reason}</image>",
                path.display()
            ));
            continue;
        }
        match service.user_image(source, cwd, cancel.child_token()).await {
            Ok(out) => {
                if !out.text.is_empty() {
                    texts.push(format!("<image>\n{}\n</image>", out.text.trim_end()));
                }
                images.extend(out.images);
            }
            Err(e) => texts.push(format!("<image>Not attached: {e}</image>")),
        }
    }
    (texts, images)
}

/// The path of a pasted image, for the permission check.
fn image_path(source: &ImageSource, cwd: &Path) -> Option<PathBuf> {
    match source {
        ImageSource::Path { path } if path.is_absolute() => Some(path.clone()),
        ImageSource::Path { path } => Some(cwd.join(path)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_content_type() {
        assert_eq!(
            name_for("report", "application/pdf; charset=binary"),
            "report.pdf"
        );
        assert_eq!(name_for("", "image/png"), "download.png");
        assert_eq!(name_for("a.bin", "application/octet-stream"), "a.bin");
    }

    #[test]
    fn provider_model_names_resolve() {
        let providers = std::collections::BTreeMap::new();
        assert!(resolve("p/m", &providers).is_none());
        assert!(resolve("no-slash", &providers).is_none());
    }

    #[test]
    fn converted_parts_become_text_and_images() {
        let out = output(Converted {
            kind: MediaKind::Pdf,
            parts: vec![
                Part::Text {
                    text: "## Page 1\n\n[Image: page 1]".into(),
                },
                Part::Image {
                    media_type: "image/png".into(),
                    data: "AA".into(),
                    label: "page 1".into(),
                },
                Part::Image {
                    media_type: "image/png".into(),
                    data: "BB".into(),
                    label: "page 2".into(),
                },
            ],
            omitted: Some("pages 3–4".into()),
        });
        assert_eq!(out.text, "## Page 1\n\n[Image: page 1]\n[Image: page 2]");
        assert_eq!(out.images.len(), 2);
        assert_eq!(out.omitted.as_deref(), Some("pages 3–4"));
    }
}
