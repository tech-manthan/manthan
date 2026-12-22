//! Lowering and raising `ops.log_level` while the subscriber is the only one in the process.
//!
//! Its own test binary: with one `Dispatch`, `tracing-core` rebuilds the interest cache against
//! the calling thread's default subscriber, so other tests' subscribers would hide the bug.

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use manthan_config::{LogFormat, TelemetryConfig};
use manthan_telemetry::Telemetry;
use tracing::dispatcher::with_default;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn raising_the_level_again_brings_verbose_events_back() {
    let config = TelemetryConfig {
        log_format: LogFormat::Json,
        ..TelemetryConfig::default()
    };
    let emit = || {
        let _span = tracing::info_span!("request").entered();
        tracing::debug!(target: "manthan_router::queue", "verbose");
    };
    for level in ["debug", "[request]=debug"] {
        let out = Captured::default();
        let writer = out.clone();
        let (dispatch, telemetry) =
            Telemetry::build(&config, level, move || writer.clone()).unwrap();
        with_default(&dispatch, emit);
        // Changed from a thread where this subscriber is not the default, like a flag watcher.
        telemetry.set_log_level("error").unwrap();
        with_default(&dispatch, emit);
        telemetry.set_log_level(level).unwrap();
        with_default(&dispatch, emit);

        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        assert_eq!(text.matches("verbose").count(), 2, "{level}: {text}");
    }
}
