//! Prometheus instrumentation. Names and labels match the Go implementation.

use prometheus::{Counter, CounterVec, Encoder, Opts, Registry, TextEncoder};

/// Process-wide metrics registry and named collectors.
#[derive(Debug, Clone)]
pub struct Metrics {
    registry: Registry,
    events_total: Counter,
    http_reqs: CounterVec,
}

impl Metrics {
    /// Creates the registry and registers the collectors.
    pub fn new() -> Self {
        let events_total = Counter::with_opts(Opts::new(
            "analytics_events_ingested_total",
            "Total number of analytics events ingested.",
        ))
        .expect("valid metrics counter");
        let http_reqs = CounterVec::new(
            Opts::new(
                "analytics_http_requests_total",
                "Total number of HTTP requests by method, route and status.",
            ),
            &["method", "route", "status"],
        )
        .expect("valid request counter labels");
        let registry = Registry::new();
        registry
            .register(Box::new(events_total.clone()))
            .expect("register event counter");
        registry
            .register(Box::new(http_reqs.clone()))
            .expect("register request counter");
        Self {
            registry,
            events_total,
            http_reqs,
        }
    }

    /// Records an ingested event batch.
    pub fn note_events(&self, count: usize) {
        self.events_total.inc_by(count as f64);
    }

    /// Records an HTTP request against a route template.
    /// A client can invent any method, and every new label stays in memory, so
    /// unknown ones share one.
    pub fn note_request(&self, method: &str, route: &str, status: u16) {
        let method = match method {
            "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS" => method,
            _ => "other",
        };
        self.http_reqs
            .with_label_values(&[method, route, &status.to_string()])
            .inc();
    }

    /// Renders the registry as Prometheus text exposition format.
    pub fn render(&self) -> String {
        let encoder = TextEncoder::new();
        let metric_families = self.registry.gather();
        let mut buffer = Vec::new();
        encoder
            .encode(&metric_families, &mut buffer)
            .expect("metrics encode into buffer");
        String::from_utf8(buffer).expect("metrics are valid utf8")
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}
