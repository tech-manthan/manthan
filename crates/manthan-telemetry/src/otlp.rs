//! Trace export over OTLP. Off unless `telemetry.otlp.endpoint` is set; then nothing here runs and
//! no connection is made (ADR-0016).

use std::sync::Arc;
use std::time::Duration;

use manthan_config::{OtlpConfig, OtlpProtocol};
use opentelemetry::context::FutureExt;
use opentelemetry::trace::Status;
use opentelemetry::{Array, Context, KeyValue, StringValue, Value};
use opentelemetry_otlp::{SpanExporter, WithExportConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::{OTelSdkError, OTelSdkResult};
use opentelemetry_sdk::trace::{self, SdkTracerProvider, SpanData};
use tokio::runtime::Handle;

use crate::TelemetryError;
use crate::logging::clean;
use crate::redact::{REDACTED, is_sensitive};

/// Path of the trace service, added when the endpoint is only a host.
const HTTP_PATH: &str = "/v1/traces";
const EXPORT_TIMEOUT: Duration = Duration::from_secs(10);

/// The exporter, or `None` when the endpoint is empty. Needs a Tokio runtime.
pub(crate) fn provider(
    config: &OtlpConfig,
    service_name: &str,
) -> Result<Option<SdkTracerProvider>, TelemetryError> {
    let endpoint = config.endpoint.trim();
    if endpoint.is_empty() {
        return Ok(None);
    }
    let runtime = Handle::try_current().map_err(|_| TelemetryError::NoRuntime)?;
    let exporter = SpanExporter::builder();
    let exporter = match config.protocol {
        OtlpProtocol::Grpc => exporter
            .with_tonic()
            .with_endpoint(endpoint)
            .with_timeout(EXPORT_TIMEOUT)
            .build(),
        OtlpProtocol::Http => exporter
            .with_http()
            .with_endpoint(traces_url(endpoint))
            .with_timeout(EXPORT_TIMEOUT)
            .build(),
    }
    .map_err(|error| TelemetryError::Otlp(clean(&error.to_string())))?;
    Ok(Some(with_exporter(exporter, runtime, service_name)))
}

/// Batches spans and exports them through [`Cleaned`].
///
/// The provider is never freed. Freeing it logs, and the last owner can be the subscriber, which
/// `tracing-core` may free while it holds the lock that logging needs: a deadlock, seen when tests
/// replace subscribers. A server has one provider until it exits.
pub(crate) fn with_exporter<E: trace::SpanExporter + 'static>(
    exporter: E,
    runtime: Handle,
    service_name: &str,
) -> SdkTracerProvider {
    let resource = Resource::builder().with_service_name(service_name.to_owned());
    let provider = SdkTracerProvider::builder()
        .with_resource(resource.build())
        .with_batch_exporter(Cleaned {
            exporter: Arc::new(exporter),
            runtime,
        })
        .build();
    std::mem::forget(provider.clone());
    provider
}

fn traces_url(endpoint: &str) -> String {
    let endpoint = endpoint.trim_end_matches('/');
    let host = endpoint.split_once("://").map_or(endpoint, |(_, h)| h);
    if host.contains('/') {
        endpoint.to_owned()
    } else {
        format!("{endpoint}{HTTP_PATH}")
    }
}

/// Removes secrets and prompt text from spans before they leave the process (T-PRIV-03).
#[derive(Debug)]
struct Cleaned<E> {
    exporter: Arc<E>,
    /// The SDK exports from a thread of its own, but the HTTP clients need Tokio.
    runtime: Handle,
}

impl<E: trace::SpanExporter + 'static> trace::SpanExporter for Cleaned<E> {
    async fn export(&self, mut batch: Vec<SpanData>) -> OTelSdkResult {
        batch.iter_mut().for_each(clean_span);
        let exporter = self.exporter.clone();
        // The export must not trace itself.
        let quiet = Context::current().with_telemetry_suppressed();
        let export = async move { exporter.export(batch).await };
        match self.runtime.spawn(export.with_context(quiet)).await {
            Ok(result) => result,
            Err(error) => Err(OTelSdkError::InternalFailure(error.to_string())),
        }
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.exporter.shutdown_with_timeout(timeout)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.exporter.force_flush()
    }

    fn set_resource(&mut self, resource: &Resource) {
        if let Some(exporter) = Arc::get_mut(&mut self.exporter) {
            exporter.set_resource(resource);
        }
    }
}

fn clean_span(span: &mut SpanData) {
    span.name = clean(&span.name).into();
    span.attributes.iter_mut().for_each(clean_attribute);
    for event in &mut span.events.events {
        event.name = clean(&event.name).into();
        event.attributes.iter_mut().for_each(clean_attribute);
    }
    for link in &mut span.links.links {
        link.attributes.iter_mut().for_each(clean_attribute);
    }
    if let Status::Error { description } = &mut span.status {
        *description = clean(description).into();
    }
}

fn clean_attribute(attribute: &mut KeyValue) {
    let sensitive = is_sensitive(attribute.key.as_str());
    let text = |text: &StringValue| StringValue::from(clean(text.as_str()));
    let cleaned = match &attribute.value {
        Value::Bool(_) => return,
        _ if sensitive => REDACTED.into(),
        Value::String(value) => Value::String(text(value)),
        Value::Array(Array::String(values)) => {
            Value::Array(Array::String(values.iter().map(text).collect()))
        }
        _ => return,
    };
    attribute.value = cleaned;
}
