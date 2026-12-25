//! Tool calls that a model wrote as text, turned into OpenAI `tool_calls` (flag
//! `api.tool_call_normalisation`).
//!
//! Engines with a tool parser (vLLM `--tool-call-parser`, SGLang `--tool-call-parser`, llama-server
//! `--jinja`) already answer with `tool_calls`; then nothing here changes the answer. Without a
//! parser the call arrives as text in one of these shapes:
//!
//! - Hermes, Qwen 2.5 and Qwen 3: `<tool_call>{"name": "f", "arguments": {...}}</tool_call>`
//! - Qwen3-Coder: `<tool_call><function=f><parameter=p>value</parameter></function></tool_call>`
//! - Llama 3.1–3.3: `<|python_tag|>{"name": "f", "parameters": {...}}`, or only that JSON
//! - Mistral: `[TOOL_CALLS][{"name": "f", "arguments": {...}}]` or `[TOOL_CALLS]f[ARGS]{...}`
//!
//! A call counts only when it names one of the request's tools, so ordinary text that happens to
//! look like JSON stays text.

use std::collections::VecDeque;

use futures::StreamExt as _;
use futures::stream::BoxStream;
use manthan_config::ToolCallFormat;
use manthan_protocol::openai::{
    ChatCompletion, ChatCompletionChunk, ChatDelta, ChunkChoice, FinishReason, FunctionCall,
    FunctionCallDelta, ToolCall, ToolCallDelta,
};
use serde_json::Value;

use crate::BackendError;

const HERMES_OPEN: &str = "<tool_call>";
const HERMES_CLOSE: &str = "</tool_call>";
const QWEN_FUNCTION: &str = "<function=";
const LLAMA_TAG: &str = "<|python_tag|>";
const MISTRAL_TAG: &str = "[TOOL_CALLS]";
const MISTRAL_ARGS: &str = "[ARGS]";

/// One call found in the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCall {
    /// The function.
    pub name: String,
    /// JSON text of the arguments object.
    pub arguments: String,
}

/// The text before the calls, and the calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    /// What the model wrote before its first call, trimmed; empty when nothing.
    pub content: String,
    /// At least one.
    pub calls: Vec<ParsedCall>,
}

/// Finds tool calls in `text`. `tools` are the names the request offered; a call to any other
/// name means the text is not a tool call. `None` = plain text.
#[must_use]
pub fn parse(text: &str, format: ToolCallFormat, tools: &[String]) -> Option<Parsed> {
    let parsed = match format {
        ToolCallFormat::Hermes => hermes(text, false),
        ToolCallFormat::Qwen => hermes(text, true),
        ToolCallFormat::Llama3 => llama(text),
        ToolCallFormat::Mistral => mistral(text),
        ToolCallFormat::Auto => hermes(text, true)
            .or_else(|| mistral(text))
            .or_else(|| llama(text)),
    }?;
    let known = parsed.calls.iter().all(|c| tools.contains(&c.name));
    (!parsed.calls.is_empty() && known).then_some(parsed)
}

/// `{"name": …, "arguments" | "parameters": …}` → a call.
fn call_from_json(value: &Value) -> Option<ParsedCall> {
    let name = value.get("name")?.as_str()?.to_owned();
    let arguments = value
        .get("arguments")
        .or_else(|| value.get("parameters"))
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let arguments = match arguments {
        // Some models send the arguments as a JSON string.
        Value::String(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value @ Value::Object(_)) => value,
            _ => return None,
        },
        value @ Value::Object(_) => value,
        _ => return None,
    };
    Some(ParsedCall {
        name,
        arguments: arguments.to_string(),
    })
}

/// One JSON object or a list of them.
fn calls_from_json(text: &str) -> Option<Vec<ParsedCall>> {
    match serde_json::from_str::<Value>(text.trim()).ok()? {
        Value::Array(items) => items.iter().map(call_from_json).collect(),
        value => Some(vec![call_from_json(&value)?]),
    }
}

fn hermes(text: &str, qwen: bool) -> Option<Parsed> {
    let first = text.find(HERMES_OPEN).or_else(|| {
        // Qwen3-Coder sometimes leaves out the outer tag.
        qwen.then(|| text.find(QWEN_FUNCTION)).flatten()
    })?;
    let content = text[..first].trim().to_owned();
    let mut rest = &text[first..];
    let mut calls = Vec::new();
    while !rest.trim().is_empty() {
        let body = if let Some(after) = rest.trim_start().strip_prefix(HERMES_OPEN) {
            let end = after.find(HERMES_CLOSE).unwrap_or(after.len());
            rest = after.get(end + HERMES_CLOSE.len()..).unwrap_or("");
            &after[..end]
        } else if qwen && rest.trim_start().starts_with(QWEN_FUNCTION) {
            let body = rest.trim_start();
            rest = "";
            body
        } else {
            // Text after the calls: not a clean tool-call answer.
            return None;
        };
        let body = body.trim();
        if qwen && body.starts_with(QWEN_FUNCTION) {
            calls.extend(qwen_xml(body)?);
        } else {
            calls.extend(calls_from_json(body)?);
        }
    }
    Some(Parsed { content, calls })
}

/// `<function=f><parameter=p>value</parameter>…</function>`, possibly several.
fn qwen_xml(mut body: &str) -> Option<Vec<ParsedCall>> {
    let mut calls = Vec::new();
    while let Some(start) = body.find(QWEN_FUNCTION) {
        let after = &body[start + QWEN_FUNCTION.len()..];
        let name_end = after.find('>')?;
        let name = after[..name_end].trim().to_owned();
        let inner = &after[name_end + 1..];
        let end = inner.find("</function>").unwrap_or(inner.len());
        let mut params = &inner[..end];
        let mut arguments = serde_json::Map::new();
        while let Some(p) = params.find("<parameter=") {
            let after = &params[p + "<parameter=".len()..];
            let key_end = after.find('>')?;
            let key = after[..key_end].trim().to_owned();
            let value_text = &after[key_end + 1..];
            let value_end = value_text.find("</parameter>").unwrap_or(value_text.len());
            let raw = value_text[..value_end].trim_matches('\n');
            let value = serde_json::from_str::<Value>(raw.trim())
                .unwrap_or_else(|_| Value::String(raw.to_owned()));
            arguments.insert(key, value);
            params = value_text
                .get(value_end + "</parameter>".len()..)
                .unwrap_or("");
        }
        if name.is_empty() {
            return None;
        }
        calls.push(ParsedCall {
            name,
            arguments: Value::Object(arguments).to_string(),
        });
        body = inner.get(end + "</function>".len()..).unwrap_or("");
    }
    (!calls.is_empty()).then_some(calls)
}

fn llama(text: &str) -> Option<Parsed> {
    let (content, json) = match text.find(LLAMA_TAG) {
        Some(at) => (text[..at].trim(), &text[at + LLAMA_TAG.len()..]),
        None => ("", text),
    };
    let json = json
        .trim()
        .trim_end_matches("<|eom_id|>")
        .trim_end_matches("<|eot_id|>");
    // Several calls may be separated by `;`.
    let mut calls = Vec::new();
    match calls_from_json(json) {
        Some(found) => calls.extend(found),
        None => {
            for part in json.split(';').filter(|p| !p.trim().is_empty()) {
                calls.extend(calls_from_json(part)?);
            }
        }
    }
    Some(Parsed {
        content: content.to_owned(),
        calls,
    })
}

fn mistral(text: &str) -> Option<Parsed> {
    let first = text.find(MISTRAL_TAG)?;
    let content = text[..first].trim().to_owned();
    let mut calls = Vec::new();
    for part in text[first..]
        .split(MISTRAL_TAG)
        .filter(|p| !p.trim().is_empty())
    {
        let part = part.trim().trim_end_matches("</s>");
        match part.split_once(MISTRAL_ARGS) {
            Some((name, args)) => {
                let arguments: Value = serde_json::from_str(args.trim()).ok()?;
                if !arguments.is_object() || name.trim().is_empty() {
                    return None;
                }
                calls.push(ParsedCall {
                    name: name.trim().to_owned(),
                    arguments: arguments.to_string(),
                });
            }
            None => calls.extend(calls_from_json(part)?),
        }
    }
    Some(Parsed { content, calls })
}

/// `call_<24 random alphanumerics>`, like the gateway's own ids.
fn call_id() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let bytes: [u8; 24] = rand::random();
    let tail: String = bytes
        .iter()
        .map(|b| char::from(CHARS[usize::from(*b) % CHARS.len()]))
        .collect();
    format!("call_{tail}")
}

/// Rewrites a whole answer. `true` = tool calls were found.
pub fn normalise_completion(
    answer: &mut ChatCompletion,
    format: ToolCallFormat,
    tools: &[String],
) -> bool {
    let mut changed = false;
    for choice in &mut answer.choices {
        let message = &mut choice.message;
        if message.tool_calls.as_ref().is_some_and(|c| !c.is_empty()) {
            continue;
        }
        let Some(parsed) = message
            .content
            .as_deref()
            .and_then(|t| parse(t, format, tools))
        else {
            continue;
        };
        message.content = (!parsed.content.is_empty()).then_some(parsed.content);
        message.tool_calls = Some(
            parsed
                .calls
                .into_iter()
                .map(|c| ToolCall {
                    id: call_id(),
                    call_type: "function".to_owned(),
                    function: FunctionCall {
                        name: c.name,
                        arguments: c.arguments,
                    },
                })
                .collect(),
        );
        choice.finish_reason = Some(FinishReason::ToolCalls);
        changed = true;
    }
    if changed {
        metrics::counter!("manthan_tool_calls_normalised_total", "mode" => "whole").increment(1);
    }
    changed
}

/// Markers after which the rest of the answer is held back until it can be parsed.
fn markers(format: ToolCallFormat) -> &'static [&'static str] {
    match format {
        ToolCallFormat::Hermes => &[HERMES_OPEN],
        ToolCallFormat::Qwen => &[HERMES_OPEN, QWEN_FUNCTION],
        ToolCallFormat::Llama3 => &[LLAMA_TAG],
        ToolCallFormat::Mistral => &[MISTRAL_TAG],
        ToolCallFormat::Auto => &[HERMES_OPEN, QWEN_FUNCTION, MISTRAL_TAG, LLAMA_TAG],
    }
}

/// Rewrites a stream: text goes on at once, except from a tool-call marker on (or, for Llama
/// formats, an answer that starts with `{` or `[`), which is held until the answer ends and then
/// sent as `tool_calls`, or as the text it was if it does not parse.
struct StreamNormaliser {
    format: ToolCallFormat,
    tools: Vec<String>,
    /// Text not sent yet because it may start a marker, or because a marker was seen.
    held: String,
    /// A marker was seen (or the answer opened like bare JSON).
    holding: bool,
    /// Anything but whitespace was sent.
    sent_text: bool,
    /// The engine parses calls itself, or there are several choices: pass everything through.
    off: bool,
    /// Head of the last chunk, for the chunks made here.
    head: Option<ChatCompletionChunk>,
}

impl StreamNormaliser {
    fn new(format: ToolCallFormat, tools: Vec<String>) -> Self {
        Self {
            format,
            tools,
            held: String::new(),
            holding: false,
            sent_text: false,
            off: false,
            head: None,
        }
    }

    fn chunk_with(
        &self,
        delta: ChatDelta,
        finish: Option<FinishReason>,
    ) -> Option<ChatCompletionChunk> {
        let mut chunk = self.head.clone()?;
        chunk.usage = None;
        chunk.choices = vec![ChunkChoice {
            index: 0,
            delta,
            logprobs: None,
            finish_reason: finish,
            extra: manthan_protocol::ExtraFields::new(),
        }];
        Some(chunk)
    }

    fn text_chunk(&self, text: String) -> Option<ChatCompletionChunk> {
        self.chunk_with(
            ChatDelta {
                content: Some(text),
                ..ChatDelta::default()
            },
            None,
        )
    }

    /// The longest end of `held` that could still become a marker.
    fn unsafe_tail(&self) -> usize {
        let held = self.held.as_str();
        let mut keep = 0;
        for marker in markers(self.format) {
            for len in (1..marker.len()).rev() {
                if len <= held.len()
                    && held.is_char_boundary(held.len() - len)
                    && marker.starts_with(&held[held.len() - len..])
                {
                    keep = keep.max(len);
                    break;
                }
            }
        }
        keep
    }

    fn push(&mut self, mut chunk: ChatCompletionChunk) -> Vec<ChatCompletionChunk> {
        if self.off {
            return vec![chunk];
        }
        if chunk.choices.len() > 1
            || chunk
                .choices
                .iter()
                .any(|c| c.delta.tool_calls.as_ref().is_some_and(|t| !t.is_empty()))
        {
            self.off = true;
            let mut out = self.flush_text();
            out.push(chunk);
            return out;
        }
        if chunk.choices.is_empty() {
            // A usage chunk: it comes after the finish, so whatever is held is gone by now.
            let mut out = self.flush_text();
            out.push(chunk);
            return out;
        }
        let mut head = chunk.clone();
        head.choices.clear();
        self.head = Some(head);
        let choice = &mut chunk.choices[0];
        let text = choice.delta.content.take().unwrap_or_default();
        let finish = choice.finish_reason.take();
        let mut out = Vec::new();
        self.held.push_str(&text);
        if !self.holding {
            let starts_like_json =
                matches!(self.format, ToolCallFormat::Llama3 | ToolCallFormat::Auto)
                    && !self.sent_text
                    && self.held.trim_start().starts_with(['{', '[']);
            let marker = markers(self.format)
                .iter()
                .filter_map(|m| self.held.find(m))
                .min();
            if let Some(at) = marker {
                let before: String = self.held.drain(..at).collect();
                self.holding = true;
                out.extend(self.send_text(before));
            } else if starts_like_json {
                self.holding = true;
            } else {
                let keep = self.unsafe_tail();
                let cut = self.held.len() - keep;
                let ready: String = self.held.drain(..cut).collect();
                out.extend(self.send_text(ready));
            }
        }
        // What is left of the chunk itself (role, reasoning) goes on unchanged.
        let rest = &chunk.choices[0].delta;
        if rest.role.is_some() || rest.reasoning_content.is_some() || rest.refusal.is_some() {
            out.insert(0, chunk.clone());
        }
        if let Some(finish) = finish {
            out.extend(self.finish(Some(finish)));
        }
        out
    }

    fn send_text(&mut self, text: String) -> Option<ChatCompletionChunk> {
        if text.is_empty() {
            return None;
        }
        if !text.trim().is_empty() {
            self.sent_text = true;
        }
        self.text_chunk(text)
    }

    fn flush_text(&mut self) -> Vec<ChatCompletionChunk> {
        let held = std::mem::take(&mut self.held);
        self.holding = false;
        self.send_text(held).into_iter().collect()
    }

    /// The answer ended: parse what is held.
    fn finish(&mut self, finish: Option<FinishReason>) -> Vec<ChatCompletionChunk> {
        let held = std::mem::take(&mut self.held);
        let holding = std::mem::replace(&mut self.holding, false);
        let parsed = holding
            .then(|| parse(&held, self.format, &self.tools))
            .flatten();
        let Some(parsed) = parsed else {
            let mut out: Vec<_> = self.send_text(held).into_iter().collect();
            if let Some(finish) = finish {
                out.extend(self.chunk_with(ChatDelta::default(), Some(finish)));
            }
            return out;
        };
        metrics::counter!("manthan_tool_calls_normalised_total", "mode" => "stream").increment(1);
        let mut out: Vec<_> = self.send_text(parsed.content).into_iter().collect();
        let calls = (0..)
            .zip(parsed.calls)
            .map(|(index, call)| ToolCallDelta {
                index,
                id: Some(call_id()),
                call_type: Some("function".to_owned()),
                function: Some(FunctionCallDelta {
                    name: Some(call.name),
                    arguments: Some(call.arguments),
                }),
            })
            .collect();
        let delta = ChatDelta {
            tool_calls: Some(calls),
            ..ChatDelta::default()
        };
        out.extend(self.chunk_with(delta, Some(FinishReason::ToolCalls)));
        out
    }
}

type Chunks = BoxStream<'static, Result<ChatCompletionChunk, BackendError>>;

/// [`normalise_completion`] for a stream.
pub fn normalise_stream(stream: Chunks, format: ToolCallFormat, tools: Vec<String>) -> Chunks {
    let state = (
        stream,
        StreamNormaliser::new(format, tools),
        VecDeque::new(),
        false,
    );
    futures::stream::unfold(
        state,
        |(mut stream, mut n, mut queue, mut ended)| async move {
            loop {
                if let Some(item) = queue.pop_front() {
                    return Some((item, (stream, n, queue, ended)));
                }
                if ended {
                    return None;
                }
                match stream.next().await {
                    Some(Ok(chunk)) => queue.extend(n.push(chunk).into_iter().map(Ok)),
                    Some(Err(error)) => {
                        // Mid-stream errors end the answer; held text is dropped with it.
                        ended = true;
                        queue.push_back(Err(error));
                    }
                    None => {
                        ended = true;
                        if n.holding || !n.held.is_empty() {
                            queue.extend(n.finish(None).into_iter().map(Ok));
                        }
                    }
                }
            }
        },
    )
    .boxed()
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn tools() -> Vec<String> {
        vec!["get_weather".to_owned(), "search".to_owned()]
    }

    fn call(name: &str, arguments: &str) -> ParsedCall {
        ParsedCall {
            name: name.to_owned(),
            arguments: arguments.to_owned(),
        }
    }

    #[test]
    fn hermes_and_qwen_calls_are_found() {
        let text = "Let me check.\n<tool_call>\n{\"name\": \"get_weather\", \"arguments\": {\"city\": \"Pune\"}}\n</tool_call>\n<tool_call>{\"name\":\"search\",\"arguments\":\"{\\\"q\\\":\\\"rain\\\"}\"}</tool_call>";
        let parsed = parse(text, ToolCallFormat::Hermes, &tools()).unwrap();
        assert_eq!(parsed.content, "Let me check.");
        assert_eq!(
            parsed.calls,
            [
                call("get_weather", r#"{"city":"Pune"}"#),
                call("search", r#"{"q":"rain"}"#)
            ]
        );
        let coder = "<tool_call>\n<function=get_weather>\n<parameter=city>\nPune\n</parameter>\n<parameter=days>\n3\n</parameter>\n</function>\n</tool_call>";
        let parsed = parse(coder, ToolCallFormat::Qwen, &tools()).unwrap();
        assert_eq!(
            parsed.calls,
            [call("get_weather", r#"{"city":"Pune","days":3}"#)]
        );
        assert_eq!(parse(coder, ToolCallFormat::Hermes, &tools()), None);
    }

    #[test]
    fn llama_and_mistral_calls_are_found() {
        let tagged =
            "<|python_tag|>{\"name\": \"search\", \"parameters\": {\"q\": \"x\"}}<|eom_id|>";
        let bare = "{\"name\": \"get_weather\", \"parameters\": {\"city\": \"Pune\"}}";
        assert_eq!(
            parse(tagged, ToolCallFormat::Llama3, &tools())
                .unwrap()
                .calls,
            [call("search", r#"{"q":"x"}"#)]
        );
        assert_eq!(
            parse(bare, ToolCallFormat::Llama3, &tools()).unwrap().calls,
            [call("get_weather", r#"{"city":"Pune"}"#)]
        );
        let old = "[TOOL_CALLS] [{\"name\": \"search\", \"arguments\": {\"q\": \"x\"}}]";
        let new = "[TOOL_CALLS]search[ARGS]{\"q\": \"x\"}[TOOL_CALLS]get_weather[ARGS]{\"city\":\"Pune\"}</s>";
        assert_eq!(
            parse(old, ToolCallFormat::Mistral, &tools()).unwrap().calls,
            [call("search", r#"{"q":"x"}"#)]
        );
        assert_eq!(
            parse(new, ToolCallFormat::Mistral, &tools()).unwrap().calls,
            [
                call("search", r#"{"q":"x"}"#),
                call("get_weather", r#"{"city":"Pune"}"#)
            ]
        );
        for text in [tagged, bare, old, new] {
            assert!(
                parse(text, ToolCallFormat::Auto, &tools()).is_some(),
                "{text}"
            );
        }
    }

    #[test]
    fn plain_text_and_unknown_tools_stay_text() {
        for text in [
            "The weather is fine.",
            "{\"name\": \"rm_rf\", \"parameters\": {}}",
            "<tool_call>{\"name\": \"rm_rf\", \"arguments\": {}}</tool_call>",
            "<tool_call>not json</tool_call>",
            "[TOOL_CALLS]search[ARGS]not json",
            "{\"a\": 1}",
        ] {
            assert_eq!(parse(text, ToolCallFormat::Auto, &tools()), None, "{text}");
        }
    }
}
