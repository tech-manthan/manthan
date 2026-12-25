//! `POST /v1/rerank` and `POST /v1/audio/transcriptions` (api.md § Rerank, § Transcription).

use std::fmt::Write as _;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use futures::FutureExt as _;
use http::HeaderMap;
use manthan_backends::{Backend, TranscriptionJob};
use manthan_db::UsageEndpoint;
use manthan_flags::FlagsExt as _;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::openai::Usage;
use manthan_protocol::openai::audio::{Transcription, TranscriptionFormat, TranscriptionSegment};
use manthan_protocol::openai::rerank::{RerankDocument, RerankRequest, RerankResponse};

use crate::AppState;
use crate::authz::Caller;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::upload;
use crate::usage::Recorder;
use crate::v1::{Ask, admit, admit_caller, event, prepare, run_plain, with_headers};

/// Most documents in one rerank.
const MAX_DOCUMENTS: usize = 1000;

fn usage(prompt: u64) -> Usage {
    Usage {
        prompt_tokens: prompt,
        completion_tokens: 0,
        total_tokens: prompt,
        prompt_tokens_details: None,
        completion_tokens_details: None,
        extra: manthan_protocol::ExtraFields::new(),
    }
}

fn invalid(param: &str, message: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidBody)
        .param(param)
        .message(message.to_owned())
}

fn check_rerank(req: &RerankRequest) -> Result<(), ApiError> {
    if req.query.trim().is_empty() {
        return Err(invalid("query", "`query` may not be empty."));
    }
    if req.documents.is_empty() || req.documents.len() > MAX_DOCUMENTS {
        return Err(invalid(
            "documents",
            "`documents` must hold between 1 and 1000 texts.",
        ));
    }
    if req.top_n == Some(0) {
        return Err(invalid("top_n", "`top_n` must be at least 1."));
    }
    Ok(())
}

/// `POST /v1/rerank`: scores every document against the query, best first.
///
/// # Errors
/// 403 `feature_disabled` (`features.rerank`); 400 for a bad body or a model without the
/// `rerank` capability; the usual admission and backend errors.
pub async fn rerank(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiJson(req): ApiJson<RerankRequest>,
) -> Result<Response, ApiError> {
    admit_caller(&state, &caller)?;
    let (caller, scope) = crate::orgs::scope(&state, caller, &headers).await?;
    let who = admit_caller(&state, &caller)?;
    if !state.flags.features_rerank(&who) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("features.rerank"));
    }
    check_rerank(&req)?;
    // Each document is read together with the query.
    let mut text = req.documents.join("\n");
    for _ in 0..req.documents.len() {
        text.push_str(&req.query);
    }
    let model = req.model.clone();
    let ask = Ask {
        model: &model,
        capability: "rerank",
        max_tokens: Some(0),
        default_tokens: Some(0),
        prompt: &text,
        overhead: 0,
    };
    let mut prep = prepare(&state, &caller, &headers, &who, &ask)?;
    let event = event(&caller, &prep, &scope, UsageEndpoint::Rerank, false);
    let mut recorder = Recorder::new(&state, event, prep.prompt_tokens, false);
    let ticket = match admit(&state, &caller, &scope, &mut prep, &mut recorder).await {
        Ok(ticket) => ticket,
        Err(response) => return Ok(response),
    };
    recorder.prompt_estimate(prep.prompt_tokens);
    let documents = req.documents.clone();
    let (top_n, with_text) = (req.top_n, req.return_documents == Some(true));
    let mut call_req = req;
    call_req.model.clone_from(&prep.resolved.name);
    let call = move |backend: Arc<dyn Backend>, context| {
        async move { backend.rerank(call_req, context).await }.boxed()
    };
    let mut answer = match run_plain(&state, &caller, &who, ticket, &mut recorder, call).await {
        Ok(answer) => answer,
        Err(error) => return Ok(with_headers(error.into_response(), prep.headers)),
    };
    let tokens = if answer.usage.total_tokens == 0 {
        u64::from(prep.prompt_tokens)
    } else {
        answer.usage.total_tokens
    };
    recorder.usage(&usage(tokens));
    answer.usage.total_tokens = tokens;
    shape_rerank(&mut answer, &documents, top_n, with_text);
    answer.model.clone_from(&prep.resolved.name);
    answer.id = format!("rerank-{}", uuid::Uuid::now_v7().simple());
    recorder.succeeded();
    Ok(with_headers(Json(answer).into_response(), prep.headers))
}

/// Best first (ties by position), cut to `top_n`, with the texts when asked.
fn shape_rerank(
    answer: &mut RerankResponse,
    documents: &[String],
    top_n: Option<u32>,
    with_text: bool,
) {
    answer.results.sort_by(|a, b| {
        b.relevance_score
            .total_cmp(&a.relevance_score)
            .then(a.index.cmp(&b.index))
    });
    answer.results.dedup_by_key(|r| r.index);
    if let Some(n) = top_n {
        answer.results.truncate(n as usize);
    }
    for result in &mut answer.results {
        result.document = with_text
            .then(|| documents.get(result.index as usize))
            .flatten()
            .map(|text| RerankDocument { text: text.clone() });
    }
}

/// What the transcription form said.
#[derive(Default)]
struct TranscriptionForm {
    audio: Option<(bytes::Bytes, String)>,
    model: Option<String>,
    language: Option<String>,
    prompt: Option<String>,
    format: Option<TranscriptionFormat>,
    temperature: Option<f32>,
}

async fn read_transcription_form(
    state: &AppState,
    req: Request,
    max: u64,
) -> Result<TranscriptionForm, ApiError> {
    const PARAM: &str = "files.max_bytes";
    let mut form = upload::open(state, req, max, PARAM).await?;
    let mut out = TranscriptionForm::default();
    while let Some(field) = upload::next(&mut form, PARAM).await? {
        let name = field.name().unwrap_or_default().to_owned();
        match name.as_str() {
            "file" => {
                let filename = upload::clean_filename(field.file_name());
                out.audio = Some((upload::bytes(field, max, PARAM).await?, filename));
            }
            "model" => out.model = Some(upload::text(field, PARAM).await?),
            "language" => {
                let language = upload::text(field, PARAM)
                    .await?
                    .trim()
                    .to_ascii_lowercase();
                let ok = (2..=3).contains(&language.len())
                    && language.bytes().all(|b| b.is_ascii_lowercase());
                if !language.is_empty() && !ok {
                    return Err(invalid("language", "`language` must be an ISO 639-1 code."));
                }
                out.language = Some(language).filter(|l| !l.is_empty());
            }
            "prompt" => out.prompt = Some(upload::text(field, PARAM).await?),
            "response_format" => {
                let value = upload::text(field, PARAM).await?;
                let parsed = serde_json::from_value(serde_json::Value::String(value));
                out.format = Some(parsed.map_err(|_| {
                    invalid(
                        "response_format",
                        "`response_format` must be json, text, verbose_json, srt or vtt.",
                    )
                })?);
            }
            "temperature" => {
                let value = upload::text(field, PARAM).await?;
                let t = value
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|t| (0.0..=1.0).contains(t));
                out.temperature =
                    Some(t.ok_or_else(|| invalid("temperature", "`temperature` must be 0–1."))?);
            }
            "stream" => {
                if upload::text(field, PARAM).await?.trim() == "true" {
                    return Err(ApiError::new(ErrorCode::UnsupportedParameter)
                        .param("stream")
                        .message("Streaming transcriptions are not supported."));
                }
            }
            // Accepted for compatibility: segments are always timed.
            "timestamp_granularities[]" | "timestamp_granularities" | "include[]" => {
                upload::text(field, PARAM).await?;
            }
            other => {
                return Err(invalid(other, "Unknown form field."));
            }
        }
    }
    Ok(out)
}

/// Rough seconds of audio, before the engine says (about 16 kB per second).
fn estimated_seconds(bytes: usize) -> u32 {
    u32::try_from(bytes.div_ceil(16_000))
        .unwrap_or(u32::MAX)
        .max(1)
}

/// `POST /v1/audio/transcriptions` (multipart).
///
/// # Errors
/// 403 `feature_disabled` (`features.audio_transcriptions`); 413 past `files.max_bytes`; 400 for a
/// bad form or a model without the `transcription` capability; the usual admission and backend
/// errors.
pub async fn transcriptions(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    req: Request,
) -> Result<Response, ApiError> {
    admit_caller(&state, &caller)?;
    let (caller, scope) = crate::orgs::scope(&state, caller, &headers).await?;
    let who = admit_caller(&state, &caller)?;
    if !state.flags.features_audio_transcriptions(&who) {
        return Err(
            ApiError::new(ErrorCode::FeatureDisabled).param("features.audio_transcriptions")
        );
    }
    let max = u64::from(state.flags.files_max_bytes(&who));
    let timeout = state.config.server.body_read_timeout;
    let form = tokio::time::timeout(timeout, read_transcription_form(&state, req, max))
        .await
        .map_err(|_| {
            ApiError::new(ErrorCode::InvalidBody).message("The body arrived too slowly.")
        })??;
    let Some((audio, filename)) = form.audio else {
        return Err(invalid("file", "The form needs a `file`."));
    };
    let Some(model) = form.model else {
        return Err(invalid("model", "The form needs a `model`."));
    };
    let Some(media_type) = upload::sniff(&audio).filter(|t| t.starts_with("audio/")) else {
        return Err(invalid(
            "file",
            "The audio must be flac, mp3, mp4, m4a, ogg, wav or webm.",
        ));
    };
    let seconds = estimated_seconds(audio.len());
    let ask = Ask {
        model: &model,
        capability: "transcription",
        max_tokens: Some(0),
        default_tokens: Some(0),
        prompt: "",
        overhead: seconds,
    };
    let mut prep = prepare(&state, &caller, &headers, &who, &ask)?;
    let event = event(&caller, &prep, &scope, UsageEndpoint::Transcriptions, false);
    let mut recorder = Recorder::new(&state, event, prep.prompt_tokens, false);
    let ticket = match admit(&state, &caller, &scope, &mut prep, &mut recorder).await {
        Ok(ticket) => ticket,
        Err(response) => return Ok(response),
    };
    let format = form.format.unwrap_or(TranscriptionFormat::Json);
    let job = TranscriptionJob {
        audio,
        filename,
        media_type: media_type.to_owned(),
        language: form.language,
        prompt: form.prompt,
        temperature: form.temperature,
        format,
    };
    let call = move |backend: Arc<dyn Backend>, context| {
        async move { backend.transcribe(job, context).await }.boxed()
    };
    let answer = match run_plain(&state, &caller, &who, ticket, &mut recorder, call).await {
        Ok(answer) => answer,
        Err(error) => return Ok(with_headers(error.into_response(), prep.headers)),
    };
    // 1 second of audio = 1 prompt token, so quotas apply.
    let spoken = answer.duration.map_or(u64::from(seconds), seconds_of);
    recorder.usage(&usage(spoken.max(1)));
    recorder.succeeded();
    Ok(with_headers(render(answer, format), prep.headers))
}

/// The answer in the asked format.
fn render(answer: Transcription, format: TranscriptionFormat) -> Response {
    let text = |body: String, kind: &'static str| {
        ([(http::header::CONTENT_TYPE, kind)], body).into_response()
    };
    match format {
        TranscriptionFormat::Json => Json(Transcription {
            text: answer.text,
            language: None,
            duration: None,
            segments: None,
        })
        .into_response(),
        TranscriptionFormat::VerboseJson => Json(answer).into_response(),
        TranscriptionFormat::Text => {
            text(format!("{}\n", answer.text), "text/plain; charset=utf-8")
        }
        TranscriptionFormat::Srt => text(subtitles(&answer, false), "text/plain; charset=utf-8"),
        TranscriptionFormat::Vtt => text(subtitles(&answer, true), "text/vtt; charset=utf-8"),
    }
}

/// A non-negative float rounded up to a whole number (NaN and negatives are 0).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped first
fn seconds_of(value: f64) -> u64 {
    if value.is_finite() && value > 0.0 {
        value.ceil().min(1e15) as u64
    } else {
        0
    }
}

fn timestamp(seconds: f64, vtt: bool) -> String {
    let ms = seconds_of(seconds * 1000.0);
    let (h, m, s, ms) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    let sep = if vtt { '.' } else { ',' };
    format!("{h:02}:{m:02}:{s:02}{sep}{ms:03}")
}

/// SubRip or WebVTT cues; one cue over the whole audio when the engine gave no segments.
fn subtitles(answer: &Transcription, vtt: bool) -> String {
    let whole = [TranscriptionSegment {
        id: 0,
        start: 0.0,
        end: answer.duration.unwrap_or(0.0),
        text: answer.text.clone(),
    }];
    let segments = match &answer.segments {
        Some(s) if !s.is_empty() => s.as_slice(),
        _ => &whole,
    };
    let mut out = String::new();
    if vtt {
        out.push_str("WEBVTT\n\n");
    }
    for (n, segment) in segments.iter().enumerate() {
        if !vtt {
            let _ = writeln!(out, "{}", n + 1);
        }
        let _ = writeln!(
            out,
            "{} --> {}\n{}\n",
            timestamp(segment.start, vtt),
            timestamp(segment.end, vtt),
            segment.text.trim()
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use manthan_protocol::openai::rerank::{RerankResult, RerankUsage};

    use super::*;

    #[test]
    fn rerank_results_are_sorted_cut_and_filled() {
        let mut answer = RerankResponse {
            id: String::new(),
            model: "m".into(),
            results: [(0, 0.1), (1, 0.9), (2, 0.5), (3, 0.9)]
                .map(|(index, relevance_score)| RerankResult {
                    index,
                    relevance_score,
                    document: None,
                })
                .to_vec(),
            usage: RerankUsage { total_tokens: 1 },
        };
        let docs: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        shape_rerank(&mut answer, &docs, Some(3), true);
        let order: Vec<_> = answer.results.iter().map(|r| r.index).collect();
        assert_eq!(order, [1, 3, 2]);
        assert_eq!(answer.results[0].document.as_ref().unwrap().text, "b");
        shape_rerank(&mut answer, &docs, None, false);
        assert!(answer.results.iter().all(|r| r.document.is_none()));
    }

    #[test]
    fn subtitles_have_numbered_or_vtt_cues() {
        let answer = Transcription {
            text: "Hello there. General Kenobi.".into(),
            language: Some("english".into()),
            duration: Some(3725.5),
            segments: Some(vec![
                TranscriptionSegment {
                    id: 0,
                    start: 0.0,
                    end: 1.25,
                    text: " Hello there.".into(),
                },
                TranscriptionSegment {
                    id: 1,
                    start: 3600.0,
                    end: 3725.5,
                    text: " General Kenobi.".into(),
                },
            ]),
        };
        assert_eq!(
            subtitles(&answer, false),
            "1\n00:00:00,000 --> 00:00:01,250\nHello there.\n\n\
             2\n01:00:00,000 --> 01:02:05,500\nGeneral Kenobi.\n\n"
        );
        assert!(subtitles(&answer, true).starts_with("WEBVTT\n\n00:00:00.000 --> 00:00:01.250\n"));
        let bare = Transcription {
            segments: None,
            ..answer
        };
        assert!(subtitles(&bare, false).contains("00:00:00,000 --> 01:02:05,500"));
    }
}
