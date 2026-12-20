//! The process-wide setup. The only test here, because it can happen once per process.

use manthan_config::TelemetryConfig;
use manthan_telemetry::{Metrics, Telemetry, TelemetryError};

#[test]
fn init_installs_once_and_needs_no_runtime_without_otlp() {
    let config = TelemetryConfig::default();
    assert!(matches!(
        Telemetry::init(&config, "a=b=c"),
        Err(TelemetryError::Filter(_))
    ));
    let telemetry = Telemetry::init(&config, "warn").unwrap();
    assert!(!tracing::enabled!(tracing::Level::INFO));
    telemetry.set_log_level("debug").unwrap();
    assert!(tracing::enabled!(tracing::Level::DEBUG));
    assert!(!tracing::enabled!(target: "hyper::proto", tracing::Level::DEBUG));
    assert!(matches!(
        Telemetry::init(&config, "info"),
        Err(TelemetryError::AlreadyInstalled)
    ));

    let metrics = Metrics::new([]);
    assert!(metrics.install());
    assert!(!Metrics::new([]).install());
    metrics::gauge!("manthan_queue_depth", "model" => "tiny").set(2);
    let text = metrics.render();
    assert!(
        text.contains(r#"manthan_queue_depth{model="tiny"} 2"#),
        "{text}"
    );
}
