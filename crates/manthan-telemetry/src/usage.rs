//! The usage sink: metrics at once, rows through the batching writer of `manthan-db`.

use std::sync::Arc;
use std::time::Duration;

use manthan_db::{NewUsageEvent, Repos, UsageWriter, UsageWriterOptions};
use tokio::time::timeout;

use crate::{Metrics, UsageSink};

/// Counts every usage event in [`Metrics`] and hands it to a [`UsageWriter`].
#[derive(Debug)]
pub struct DbUsageSink {
    writer: Arc<UsageWriter>,
    metrics: Arc<Metrics>,
}

impl DbUsageSink {
    /// Starts the writer's background task. Must be called inside a Tokio runtime.
    pub fn spawn(repos: &Repos, options: UsageWriterOptions, metrics: Arc<Metrics>) -> Self {
        let writer = Arc::new(UsageWriter::spawn(repos, options));
        metrics.set_usage_dropped(0);
        let lost = Arc::downgrade(&writer);
        metrics.on_render(move |metrics| {
            if let Some(writer) = lost.upgrade() {
                metrics.set_usage_dropped(writer.dropped());
            }
        });
        Self { writer, metrics }
    }

    /// Writes what is queued. Call after the last request and before closing the database. Returns
    /// `false` if that took longer than `within`; calling again continues the wait.
    pub async fn shutdown(&self, within: Duration) -> bool {
        let done = timeout(within, self.writer.shutdown()).await.is_ok();
        self.metrics.set_usage_dropped(self.writer.dropped());
        if !done {
            tracing::error!("usage events are still being written at shutdown");
        }
        done
    }
}

impl UsageSink for DbUsageSink {
    fn record(&self, event: NewUsageEvent) {
        self.metrics.usage(&event);
        self.writer.record(event);
    }

    fn record_rejection(&self, event: NewUsageEvent) {
        self.metrics.usage(&event);
        self.writer.record_rejection(&event);
    }
}

#[cfg(test)]
#[path = "tests/usage.rs"]
mod tests;
