use std::time::Duration;

use prometheus::{
    Gauge, Histogram, HistogramVec, IntCounterVec, IntGauge, IntGaugeVec, Registry, TextEncoder,
    histogram_opts, opts,
};

#[derive(Clone)]
pub struct Metrics {
    registry: Registry,
    requests: IntCounterVec,
    unavailable: IntCounterVec,
    thumbnails: IntCounterVec,
    request_time: HistogramVec,
    pool_wait: HistogramVec,
    sql_time: HistogramVec,
    pub inflight: IntGauge,
    pub waiting: IntGauge,
    pub pool_size: IntGauge,
    pub pool_idle: IntGauge,
    pub pool_limit: IntGauge,
    scan_events: IntCounterVec,
    scan_duration: HistogramVec,
    scan_wait: Histogram,
    scan_oldest: Gauge,
    scan_jobs: IntGaugeVec,
    scan_limits: IntGaugeVec,
    scan_work: IntCounterVec,
    pub(crate) scan_backlog: IntGaugeVec,
    scan_probes: IntGauge,
    derived_jobs: IntGaugeVec,
    derived_cache: IntGaugeVec,
}

impl Metrics {
    pub fn new() -> anyhow::Result<Self> {
        let registry = Registry::new();
        let buckets = vec![
            0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0,
        ];
        let metrics = Self {
            registry,
            requests: IntCounterVec::new(
                opts!("ab_http_requests_total", "Completed HTTP requests"),
                &["route", "result"],
            )?,
            unavailable: IntCounterVec::new(
                opts!(
                    "ab_http_unavailable_total",
                    "HTTP 503 responses by internal failure category"
                ),
                &["cause"],
            )?,
            thumbnails: IntCounterVec::new(
                opts!(
                    "ab_cover_requests_total",
                    "Authorized thumbnail cache lookups"
                ),
                &["result"],
            )?,
            request_time: HistogramVec::new(
                histogram_opts!(
                    "ab_http_request_seconds",
                    "HTTP duration including admission wait",
                    buckets.clone()
                ),
                &["route", "result"],
            )?,
            pool_wait: HistogramVec::new(
                histogram_opts!(
                    "ab_pg_acquire_seconds",
                    "SQLx connection acquisition duration",
                    buckets.clone()
                ),
                &["result"],
            )?,
            sql_time: HistogramVec::new(
                histogram_opts!(
                    "ab_pg_operation_seconds",
                    "PostgreSQL operation or transaction duration",
                    buckets
                ),
                &["operation", "result"],
            )?,
            inflight: IntGauge::new("ab_http_inflight", "Requests holding admission permits")?,
            waiting: IntGauge::new("ab_http_waiting", "Requests awaiting admission")?,
            pool_size: IntGauge::new("ab_pg_connections", "Open SQLx connections")?,
            pool_idle: IntGauge::new("ab_pg_idle_connections", "Idle SQLx connections")?,
            pool_limit: IntGauge::new("ab_pg_connection_limit", "SQLx connection limit")?,
            scan_events: IntCounterVec::new(
                opts!("ab_scan_events_total", "Scan scheduler transitions"),
                &["event"],
            )?,
            scan_duration: HistogramVec::new(
                histogram_opts!(
                    "ab_scan_run_seconds",
                    "Locally settled scan duration",
                    vec![0.1, 0.5, 1.0, 3.0, 10.0, 30.0, 120.0, 600.0]
                ),
                &["state"],
            )?,
            scan_wait: Histogram::with_opts(histogram_opts!(
                "ab_scan_ready_wait_seconds",
                "Wait from eligibility to claim",
                vec![0.1, 0.5, 1.0, 3.0, 10.0, 30.0, 120.0, 600.0]
            ))?,
            scan_oldest: Gauge::new(
                "ab_scan_oldest_waiting_seconds",
                "Age of oldest waiting scan",
            )?,
            scan_jobs: IntGaugeVec::new(
                opts!("ab_scan_jobs", "Database-wide scan counts"),
                &["state"],
            )?,
            scan_limits: IntGaugeVec::new(
                opts!("ab_scan_limit", "Database-wide scan limits"),
                &["resource"],
            )?,
            scan_backlog: IntGaugeVec::new(
                opts!(
                    "ab_scan_backlog",
                    "Pending paths and terminal inventories awaiting cleanup"
                ),
                &["unit"],
            )?,
            scan_work: IntCounterVec::new(
                opts!("ab_scan_work_total", "Scan work observed locally"),
                &["unit"],
            )?,
            derived_jobs: IntGaugeVec::new(
                opts!("ab_derived_jobs", "Database-wide derived job counts"),
                &["kind", "state"],
            )?,
            derived_cache: IntGaugeVec::new(
                opts!(
                    "ab_derived_cache",
                    "Published storage and stage reservations"
                ),
                &["resource"],
            )?,
            scan_probes: IntGauge::new(
                "ab_scan_probe_supervisors",
                "Local authorized probe supervisors",
            )?,
        };
        metrics
            .registry
            .register(Box::new(metrics.requests.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.unavailable.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.thumbnails.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.request_time.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.pool_wait.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.sql_time.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.inflight.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.waiting.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.pool_size.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.pool_idle.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.pool_limit.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_events.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_duration.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_wait.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_oldest.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_jobs.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_limits.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_backlog.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_work.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.scan_probes.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.derived_jobs.clone()))?;
        metrics
            .registry
            .register(Box::new(metrics.derived_cache.clone()))?;
        Ok(metrics)
    }

    pub fn request(&self, route: &str, result: &str, duration: Duration) {
        self.requests.with_label_values(&[route, result]).inc();
        self.request_time
            .with_label_values(&[route, result])
            .observe(duration.as_secs_f64());
    }

    pub(crate) fn unavailable(&self, cause: &'static str) {
        self.unavailable.with_label_values(&[cause]).inc();
    }

    pub(crate) fn thumbnail(&self, result: &'static str) {
        self.thumbnails.with_label_values(&[result]).inc();
    }

    pub fn acquire(&self, result: &str, duration: Duration) {
        self.pool_wait
            .with_label_values(&[result])
            .observe(duration.as_secs_f64());
    }

    pub fn sql(&self, operation: &str, result: &str, duration: Duration) {
        self.sql_time
            .with_label_values(&[operation, result])
            .observe(duration.as_secs_f64());
    }

    pub fn scan_event(&self, event: &'static str, count: u64) {
        self.scan_events.with_label_values(&[event]).inc_by(count);
    }

    pub fn scan_claimed(&self, wait: f64) {
        self.scan_event("claimed", 1);
        self.scan_wait.observe(wait.max(0.0));
    }

    pub fn scan_finished(&self, state: &str, duration: Duration) {
        self.scan_events.with_label_values(&[state]).inc();
        self.scan_duration
            .with_label_values(&[state])
            .observe(duration.as_secs_f64());
    }

    pub fn scan_queue(
        &self,
        queued: i64,
        retry: i64,
        active: i64,
        age: f64,
        slots: i64,
        delayed: i64,
    ) {
        for (state, count) in [
            ("queued", queued),
            ("retry_wait", retry),
            ("active", active),
        ] {
            self.scan_jobs.with_label_values(&[state]).set(count);
        }
        self.scan_oldest.set(age.max(0.0));
        self.scan_limits.with_label_values(&["active"]).set(slots);
        self.scan_limits
            .with_label_values(&["retry_wait"])
            .set(delayed);
    }

    pub fn scan_work(&self, work: impl IntoIterator<Item = (&'static str, i64)>) {
        for (unit, count) in work {
            self.scan_work
                .with_label_values(&[unit])
                .inc_by(count as u64);
        }
    }

    pub fn probe_started(&self) -> ProbeGauge<'_> {
        self.scan_probes.inc();
        ProbeGauge(&self.scan_probes)
    }

    pub fn derived_queue(&self, jobs: Vec<(String, String, i64)>, usage: [(&'static str, i64); 4]) {
        for kind in ["on_demand", "prebuild", "cleanup"] {
            for state in ["queued", "retry_wait", "running", "cancel_requested"] {
                let count = jobs
                    .iter()
                    .find(|(k, s, _)| k == kind && s == state)
                    .map_or(0, |row| row.2);
                self.derived_jobs
                    .with_label_values(&[kind, state])
                    .set(count);
            }
        }
        for (resource, value) in usage {
            self.derived_cache.with_label_values(&[resource]).set(value);
        }
    }

    pub(crate) fn operation_requests(&self) -> serde_json::Value {
        let routes = [
            ("playback_create", "/api/v1/playback/sessions"),
            (
                "playback_target",
                "/api/v1/playback/sessions/{session_id}/playback",
            ),
            ("sync", "/api/v1/sync/batches"),
        ];
        let counters = routes.map(|(label, route)| {
            let reads = ["success", "client_error", "rejected", "error"].map(|status| {
                self.requests.get_metric_with_label_values(&[route,status]).map_or(0, |metric| metric.get())
            });
            (label.to_owned(),serde_json::json!({"success":reads[0],"client_error":reads[1],"rejected":reads[2],"error":reads[3]}))
        });
        serde_json::json!({"scope":"current_api_process_since_start","routes":counters.into_iter().collect::<serde_json::Map<_,_>>()})
    }

    pub fn render(&self) -> Result<String, prometheus::Error> {
        TextEncoder::new().encode_to_string(&self.registry.gather())
    }
}

pub struct ProbeGauge<'a>(&'a IntGauge);

impl Drop for ProbeGauge<'_> {
    fn drop(&mut self) {
        self.0.dec();
    }
}
