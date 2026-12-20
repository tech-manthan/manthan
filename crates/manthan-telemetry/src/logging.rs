//! Log output: which events pass, what is removed from them, and how a line looks.
//!
//! [`LogLayer`] is the only way to the log, and it cleans every event and span field while it
//! records it, so there is no unredacted copy to leak (T-PRIV-01).

use std::error::Error;
use std::fmt::{self, Write as _};
use std::io::Write as _;

use manthan_protocol::ids::RequestId;
use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::{FormatTime, SystemTime};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::{LookupSpan, Scope};

use crate::redact::{self, Prompts, scrub};

/// Dependencies whose debug output can hold headers, bodies and bound values. `hyper_util`,
/// `sqlx_core` and the like start with the same names.
const CLAMPED: [&str; 6] = ["hyper", "h2", "reqwest", "rustls", "sqlx", "tower_http"];

/// The target of [`log_prompt`] and [`log_completion`], the only events that may hold prompt text.
const PROMPT_TARGET: &str = "manthan_telemetry::prompt";

/// Logs the prompt of a request at debug level, if `enabled`.
///
/// `enabled` is the flag `privacy.log_prompts` evaluated **for the user of the request**. Prompt
/// text in any other event is removed, whatever the flag says. Secrets are removed here too.
pub fn log_prompt(enabled: bool, request_id: &RequestId, text: &str) {
    if enabled {
        tracing::debug!(target: PROMPT_TARGET, %request_id, prompt = text, "prompt");
    }
}

/// Logs the generated text of a request at debug level, if `enabled`. See [`log_prompt`].
pub fn log_completion(enabled: bool, request_id: &RequestId, text: &str) {
    if enabled {
        tracing::debug!(target: PROMPT_TARGET, %request_id, completion = text, "completion");
    }
}

/// The span of one HTTP request. Takes the request target as received and records only its path:
/// queries can hold tokens (T-AUTH-07).
pub fn request_span(request_id: &RequestId, method: &str, target: &str) -> tracing::Span {
    let path = target.split(['?', '#']).next().unwrap_or_default();
    tracing::info_span!("request", %request_id, method, path)
}

/// Keeps dependency targets at `info`, whatever `ops.log_level` says (T-PRIV-05).
pub(crate) struct ClampDependencies;

impl<S: Subscriber> Layer<S> for ClampDependencies {
    fn enabled(&self, metadata: &Metadata<'_>, _: Context<'_, S>) -> bool {
        // More verbose levels compare greater.
        *metadata.level() <= Level::INFO
            || !CLAMPED.iter().any(|t| metadata.target().starts_with(t))
    }
}

/// How a line looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// One JSON object per line.
    Json,
    /// For people; coloured on a terminal.
    Pretty { colour: bool },
}

/// Writes events, with the fields of the spans around them.
pub(crate) struct LogLayer<W> {
    pub format: Format,
    pub writer: W,
}

/// The cleaned fields of a span, kept in its extensions.
struct SpanFields(Map<String, Value>);

impl<S, W> Layer<S> for LogLayer<W>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + 'static,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let mut fields = Cleaner::new(attrs.metadata());
        attrs.record(&mut fields);
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(SpanFields(fields.fields));
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        let mut fields = Cleaner::new(span.metadata());
        values.record(&mut fields);
        if let Some(SpanFields(known)) = span.extensions_mut().get_mut() {
            known.append(&mut fields.fields);
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let metadata = event.metadata();
        let mut cleaner = Cleaner::new(metadata);
        event.record(&mut cleaner);
        let mut fields = cleaner.fields;
        // Records of the `log` crate carry their origin in fields.
        let target = match fields.remove("log.target") {
            Some(Value::String(target)) => target,
            _ => metadata.target().to_owned(),
        };
        for name in ["log.module_path", "log.file", "log.line"] {
            fields.remove(name);
        }
        let message = match fields.remove("message") {
            Some(Value::String(message)) => message,
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let mut spans = Vec::new();
        for span in ctx
            .event_scope(event)
            .into_iter()
            .flat_map(Scope::from_root)
        {
            let extensions = span.extensions();
            let fields = extensions.get().map(|SpanFields(f)| f.clone());
            spans.push((span.name(), fields.unwrap_or_default()));
        }
        let line = Line {
            level: *metadata.level(),
            target,
            message,
            fields,
            spans,
        };
        let mut text = match self.format {
            Format::Json => line.json(),
            Format::Pretty { colour } => line.pretty(colour),
        };
        text.push('\n');
        // One write per line, so lines of different threads do not mix. There is nowhere to report
        // a failure to.
        let _ = self
            .writer
            .make_writer_for(metadata)
            .write_all(text.as_bytes());
    }
}

struct Line {
    level: Level,
    target: String,
    message: String,
    fields: Map<String, Value>,
    /// Outermost first.
    spans: Vec<(&'static str, Map<String, Value>)>,
}

impl Line {
    fn json(self) -> String {
        let spans = self.spans.into_iter().map(|(name, mut fields)| {
            fields.insert("name".to_owned(), name.into());
            Value::Object(fields)
        });
        serde_json::json!({
            "timestamp": timestamp(),
            "level": self.level.as_str(),
            "target": self.target,
            "message": self.message,
            "fields": self.fields,
            "spans": spans.collect::<Value>(),
        })
        .to_string()
    }

    fn pretty(&self, colour: bool) -> String {
        let mut out = timestamp();
        let level = match self.level {
            Level::ERROR => 31,
            Level::WARN => 33,
            Level::INFO => 32,
            Level::DEBUG => 34,
            Level::TRACE => 35,
        };
        // Writing to a String cannot fail.
        let _ = if colour {
            write!(out, " \x1b[{level}m{:>5}\x1b[0m", self.level)
        } else {
            write!(out, " {:>5}", self.level)
        };
        let _ = write!(
            out,
            " {}: {}",
            printable(&self.target),
            printable(&self.message)
        );
        push_fields(&mut out, &self.fields);
        for (name, fields) in self.spans.iter().rev() {
            let _ = write!(out, " in {name}{{");
            push_fields(&mut out, fields);
            out.push('}');
        }
        out
    }
}

fn timestamp() -> String {
    let mut now = String::new();
    let _ = SystemTime.format_time(&mut Writer::new(&mut now));
    now
}

fn push_fields(out: &mut String, fields: &Map<String, Value>) {
    for (name, value) in fields {
        if !out.ends_with('{') {
            out.push(' ');
        }
        let _ = match value {
            Value::String(text) => write!(out, "{name}={}", printable(text)),
            other => write!(out, "{name}={other}"),
        };
    }
}

/// Escapes control and text-direction characters, so that logged input cannot fake lines or drive
/// the terminal.
fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let direction = matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if c.is_control() || direction {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Collects fields, cleaned.
struct Cleaner {
    fields: Map<String, Value>,
    prompts: Prompts,
}

impl Cleaner {
    fn new(metadata: &Metadata<'_>) -> Self {
        let prompts = if metadata.target() == PROMPT_TARGET {
            Prompts::Keep
        } else {
            Prompts::Remove
        };
        Self {
            fields: Map::new(),
            prompts,
        }
    }

    fn insert(&mut self, field: &Field, value: Value) {
        let value = redact::field(field.name(), value, self.prompts);
        self.fields.insert(field.name().to_owned(), value);
    }
}

impl Visit for Cleaner {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.insert(field, value.into());
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.insert(field, value.into());
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.insert(field, value.into());
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.insert(field, value.into());
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        self.insert(field, value.into());
    }
    fn record_error(&mut self, field: &Field, value: &(dyn Error + 'static)) {
        let mut text = value.to_string();
        let mut next = value.source();
        while let Some(cause) = next {
            let _ = write!(text, ": {cause}");
            next = cause.source();
        }
        self.insert(field, text.into());
    }
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.insert(field, format!("{value:?}").into());
    }
}

/// Cleans text for other outputs than the log. Prompt text never passes.
pub(crate) fn clean(text: &str) -> String {
    scrub(text, Prompts::Remove).into_owned()
}
