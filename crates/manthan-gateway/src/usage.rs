//! One usage event per model request, whatever way it ends (streaming.md § Client disconnect).
//! A refused request is counted per minute instead of stored as a row of its own while
//! `usage.rejections.aggregate` is on.

use std::sync::Arc;
use std::time::Instant;

use manthan_db::{NewUsageEvent, UsageStatus};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::RequestId;
use manthan_protocol::openai::Usage;
use manthan_protocol::time::Clock;
use manthan_router::Lease;
use manthan_telemetry::{DisconnectPhase, Metrics, StreamGuard, UsageSink};

/// Collects what a request used and writes the event when it ends. Dropped unfinished, it
/// records `cancelled` (the client went away and the handler future was dropped).
pub struct Recorder {
    sink: Arc<dyn UsageSink>,
    metrics: Arc<Metrics>,
    clock: Arc<dyn Clock>,
    event: Option<NewUsageEvent>,
    started: Instant,
    dequeued: Option<Instant>,
    first_token: Option<Instant>,
    reported: Option<(u32, u32, u32)>,
    produced: u32,
    prompt_estimate: u32,
    lease: Option<Lease>,
    stream: Option<StreamGuard>,
    log: bool,
    /// `usage.rejections.aggregate` when the request arrived.
    count_rejections: bool,
    output: String,
    /// Runs once with the tokens used, when the request ends (monthly quotas, budgets).
    after: Option<Box<dyn FnOnce(u64) + Send>>,
}

fn small(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn millis(from: Instant, to: Instant) -> u32 {
    small(u64::try_from(to.duration_since(from).as_millis()).unwrap_or(u64::MAX))
}

impl Recorder {
    /// Starts recording; `event` has the ids, model, endpoint and priority filled in.
    pub fn new(
        state: &crate::AppState,
        event: NewUsageEvent,
        prompt_estimate: u32,
        log: bool,
    ) -> Self {
        let stream = event
            .stream
            .then(|| state.metrics.model(&event.model_name).stream());
        Self {
            sink: state.usage.clone(),
            metrics: state.metrics.clone(),
            clock: state.clock.clone(),
            event: Some(event),
            started: Instant::now(),
            dequeued: None,
            first_token: None,
            reported: None,
            produced: 0,
            prompt_estimate,
            lease: None,
            stream,
            log,
            count_rejections: state
                .flags
                .usage_rejections_aggregate(&EvalContext::default()),
            output: String::new(),
            after: None,
        }
    }

    /// The request id.
    pub fn request_id(&self) -> Option<RequestId> {
        self.event.as_ref().map(|e| e.request_id)
    }

    /// The exact prompt count, once known.
    pub fn prompt_estimate(&mut self, tokens: u32) {
        self.prompt_estimate = tokens;
    }

    /// Runs `f` with the tokens used once the request ends, however it ends.
    pub fn after(&mut self, f: Box<dyn FnOnce(u64) + Send>) {
        self.after = Some(f);
    }

    /// A slot was granted.
    pub fn dequeued(&mut self) {
        self.dequeued = Some(Instant::now());
    }

    /// Keeps the lease, so it is finished with the real usage.
    pub fn lease(&mut self, lease: Lease) {
        self.lease = Some(lease);
    }

    /// The backend's own count.
    pub fn usage(&mut self, usage: &Usage) {
        let cached = usage
            .prompt_tokens_details
            .as_ref()
            .and_then(|d| d.cached_tokens)
            .unwrap_or(0);
        self.reported = Some((
            small(usage.prompt_tokens),
            small(usage.completion_tokens),
            small(cached),
        ));
    }

    /// Output was sent to the client.
    pub fn produced(&mut self, text: &str) {
        self.first_token.get_or_insert_with(Instant::now);
        self.produced += 1;
        if let Some(stream) = &mut self.stream {
            stream.chunk();
        }
        if self.log {
            self.output.push_str(text);
        }
    }

    /// Ended normally.
    pub fn succeeded(&mut self) {
        self.finish(UsageStatus::Ok, None);
    }

    /// Ended with an error.
    pub fn failed(&mut self, code: ErrorCode) {
        self.finish(UsageStatus::Error, Some(code));
    }

    /// Refused before it was queued (429 and friends).
    pub fn rejected(&mut self, code: ErrorCode) {
        self.finish(UsageStatus::Rejected, Some(code));
    }

    /// The client left.
    pub fn disconnected(&mut self, phase: DisconnectPhase) {
        if let Some(event) = &self.event {
            self.metrics.model(&event.model_name).disconnected(phase);
        }
        self.finish(UsageStatus::Cancelled, None);
    }

    fn finish(&mut self, status: UsageStatus, code: Option<ErrorCode>) {
        let Some(mut event) = self.event.take() else {
            return;
        };
        let now = Instant::now();
        let prefill = self.dequeued.is_some() && status != UsageStatus::Rejected;
        let (prompt, completion, cached) = self.reported.unwrap_or((
            if prefill { self.prompt_estimate } else { 0 },
            self.produced,
            0,
        ));
        event.status = status;
        event.error_code = code;
        event.prompt_tokens = prompt;
        event.completion_tokens = completion;
        event.cached_tokens = cached;
        event.queue_ms = millis(self.started, self.dequeued.unwrap_or(now));
        event.ttft_ms = self
            .first_token
            .map(|t| millis(self.dequeued.unwrap_or(self.started), t));
        event.duration_ms = millis(self.started, now);
        event.created_at = self.clock.now();
        if self.log {
            manthan_telemetry::log_completion(true, &event.request_id, &self.output);
        }
        // Row 53: a lease that produced tokens is finished, also when cancelled.
        if let Some(lease) = self.lease.take() {
            lease.finish(prompt, completion);
        }
        self.stream = None;
        if let Some(after) = self.after.take() {
            let used = u64::from(prompt) + u64::from(completion);
            if used > 0 {
                after(used);
            }
        }
        if status == UsageStatus::Rejected && self.count_rejections {
            self.sink.record_rejection(event);
        } else {
            self.sink.record(event);
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.event.is_some() {
            let phase = if self.dequeued.is_some() {
                DisconnectPhase::Running
            } else {
                DisconnectPhase::Queued
            };
            self.disconnected(phase);
        }
    }
}
