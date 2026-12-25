//! Rerank and transcription requests and answers, shared by the HTTP backends.

use manthan_protocol::openai::audio::{Transcription, TranscriptionSegment};
use manthan_protocol::openai::rerank::{RerankRequest, RerankResponse, RerankResult, RerankUsage};
use serde_json::{Value, json};

use crate::client::{Form, UpstreamRerank, UpstreamTranscription};
use crate::{BackendError, TranscriptionJob};

/// The upstream body: our model name, the query and documents; `top_n` and the texts are applied
/// by the gateway, so every score comes back.
pub(crate) fn rerank_body(req: &RerankRequest, model: &str) -> Value {
    json!({
        "model": model,
        "query": req.query,
        "documents": req.documents,
        "top_n": req.documents.len(),
        "return_documents": false,
    })
}

/// Our answer: only indexes that exist, scores that are numbers.
pub(crate) fn rerank_answer(
    upstream: UpstreamRerank,
    req: &RerankRequest,
    model: &str,
) -> Result<RerankResponse, BackendError> {
    let documents = req.documents.len();
    let mut results = Vec::with_capacity(upstream.results.len());
    for r in upstream.results {
        if r.index as usize >= documents || !r.relevance_score.is_finite() {
            return Err(crate::client::protocol_error());
        }
        results.push(RerankResult {
            index: r.index,
            relevance_score: r.relevance_score,
            document: None,
        });
    }
    let total_tokens = upstream
        .usage
        .and_then(|u| u.total_tokens.or(u.prompt_tokens))
        .unwrap_or(0);
    Ok(RerankResponse {
        id: String::new(),
        model: model.to_owned(),
        results,
        usage: RerankUsage { total_tokens },
    })
}

/// The upstream form. `verbose_json` always, so the duration (for usage) and segments (for the
/// subtitle formats) are known.
pub(crate) fn transcription_form(job: &TranscriptionJob, model: &str) -> Form {
    let mut form = Form::new()
        .file("file", &job.filename, &job.media_type, &job.audio)
        .text("model", model)
        .text("response_format", "verbose_json");
    if let Some(language) = &job.language {
        form = form.text("language", language);
    }
    if let Some(prompt) = &job.prompt {
        form = form.text("prompt", prompt);
    }
    if let Some(temperature) = job.temperature {
        form = form.text("temperature", &temperature.to_string());
    }
    form
}

pub(crate) fn transcription_answer(upstream: UpstreamTranscription) -> Transcription {
    let segments = upstream
        .segments
        .into_iter()
        .enumerate()
        .map(|(i, s)| TranscriptionSegment {
            id: s.id.unwrap_or(u32::try_from(i).unwrap_or(u32::MAX)),
            start: s.start.max(0.0),
            end: s.end.max(s.start).max(0.0),
            text: s.text,
        })
        .collect();
    Transcription {
        text: upstream.text.trim().to_owned(),
        language: upstream.language,
        duration: upstream.duration.filter(|d| d.is_finite() && *d >= 0.0),
        segments: Some(segments),
    }
}
