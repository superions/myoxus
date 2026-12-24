// SPDX-License-Identifier: AGPL-3.0-or-later
//! W3C Trace Context carrier helpers for propagating distributed traces across
//! queued [`crate::Job`] boundaries without coupling `myoxus-worker` to any
//! exporter or SDK implementation.

use std::collections::BTreeMap;

use opentelemetry::propagation::{Extractor, Injector};
use opentelemetry::trace::TraceContextExt as _;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

struct BTreeMapInjector<'a>(&'a mut BTreeMap<String, String>);

impl Injector for BTreeMapInjector<'_> {
  fn set(&mut self, key: &str, value: String) {
    self.0.insert(key.to_ascii_lowercase(), value);
  }
}

struct BTreeMapExtractor<'a>(&'a BTreeMap<String, String>);

impl Extractor for BTreeMapExtractor<'_> {
  fn get(&self, key: &str) -> Option<&str> {
    self
      .0
      .get(key)
      .or_else(|| self.0.get(&key.to_ascii_lowercase()))
      .map(String::as_str)
  }

  fn keys(&self) -> Vec<&str> {
    self.0.keys().map(String::as_str).collect()
  }
}

/// Capture the current tracing span's W3C trace context into a serializable map.
///
/// Returns `None` whenever no active propagator or valid OpenTelemetry span
/// context is installed (the default when OTLP tracing is disabled), avoiding
/// extra fields on queued Redis job hashes.
pub fn capture_current_trace_context() -> Option<BTreeMap<String, String>> {
  let context = tracing::Span::current().context();
  let mut carrier = BTreeMap::new();
  opentelemetry::global::get_text_map_propagator(|propagator| {
    propagator.inject_context(&context, &mut BTreeMapInjector(&mut carrier));
  });
  if carrier.is_empty() { None } else { Some(carrier) }
}

/// Attach a previously captured W3C trace context as the parent of `span`.
///
/// Silently no-ops when `trace_context` is absent, empty, or does not decode to
/// a valid remote span context (for example when OTLP tracing is disabled or a
/// job was enqueued by an older binary).
pub fn attach_job_parent_context(span: &tracing::Span, trace_context: Option<&BTreeMap<String, String>>) {
  let Some(carrier) = trace_context.filter(|map| !map.is_empty()) else {
    return;
  };
  let parent_context =
    opentelemetry::global::get_text_map_propagator(|propagator| propagator.extract(&BTreeMapExtractor(carrier)));
  if parent_context.span().span_context().is_valid() {
    let _ = span.set_parent(parent_context);
  }
}
