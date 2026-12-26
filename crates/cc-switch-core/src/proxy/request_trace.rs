//! Attempts are diagnostics, never billable requests. Keep them out of usage
//! aggregates and link the final usage row separately.
use super::{error_mapper::map_proxy_error_to_status, ProxyError};
use crate::database::Database;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex,
};

pub struct RequestTrace {
    pub id: String,
    db: Arc<Database>,
    enabled: bool,
    next: AtomicU32,
    attempt_started: Mutex<Option<(u32, std::time::Instant)>>,
    terminal: Mutex<Option<(String, u16, String)>>,
    secrets: Mutex<Vec<String>>,
    usage_identity: Mutex<Option<String>>,
    session_id: Mutex<Option<String>>,
    routing: Mutex<Option<super::routing_decision::RoutingDecision>>,
    binding: Mutex<Option<super::routing_decision::Binding>>,
    pool_progress: Mutex<Option<super::routing_decision::PoolProgress>>,
}

/// Covers cancellation before response headers, when the response-body guard
/// does not exist yet. An upstream may already have executed the request.
pub struct AttemptCancellation {
    trace: Arc<RequestTrace>,
    number: u32,
    app: String,
    provider: String,
    model: String,
    request_model: String,
    streaming: bool,
    started: std::time::Instant,
    armed: bool,
}

impl AttemptCancellation {
    pub fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for AttemptCancellation {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.trace.fail(
            "cancelled",
            499,
            "Client cancelled before response headers; upstream execution is unknown",
        );
        let trace = self.trace.clone();
        let (number, app, provider, model, request_model, streaming, elapsed) = (
            self.number,
            self.app.clone(),
            self.provider.clone(),
            self.model.clone(),
            self.request_model.clone(),
            self.streaming,
            self.started.elapsed().as_millis() as u64,
        );
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let error = ProxyError::ForwardFailed(
                    "Client cancelled; upstream execution unknown".into(),
                );
                trace
                    .attempt(
                        number,
                        &app,
                        &provider,
                        &model,
                        &request_model,
                        499,
                        Some(&error),
                        elapsed,
                        streaming,
                    )
                    .await;
                trace.finish_number(number, None, "cancelled").await;
            });
        }
    }
}

/// Buffered bodies may be dropped while the upstream is still sending bytes.
struct BodyCancellation {
    trace: Arc<RequestTrace>,
    number: u32,
    armed: bool,
}

impl Drop for BodyCancellation {
    fn drop(&mut self) {
        if self.armed {
            self.trace.fail(
                "cancelled",
                499,
                "Client cancelled while reading the response",
            );
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                let trace = self.trace.clone();
                let number = self.number;
                runtime.spawn(async move { trace.finish_number(number, None, "cancelled").await });
            }
        }
    }
}

impl RequestTrace {
    pub fn set_usage_identity(&self, id: Option<String>) {
        *self
            .usage_identity
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = id;
    }
    pub fn set_session_id(&self, session_id: impl Into<String>) {
        *self.session_id.lock().unwrap_or_else(|e| e.into_inner()) = Some(session_id.into());
    }
    pub fn usage_identity(&self) -> Option<String> {
        self.usage_identity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn new(db: Arc<Database>, enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            id: uuid::Uuid::new_v4().to_string(),
            db,
            enabled,
            next: AtomicU32::new(0),
            attempt_started: Mutex::new(None),
            terminal: Mutex::new(None),
            secrets: Mutex::new(Vec::new()),
            usage_identity: Mutex::new(None),
            session_id: Mutex::new(None),
            routing: Mutex::new(None),
            binding: Mutex::new(None),
            pool_progress: Mutex::new(None),
        })
    }
    pub fn enabled(&self) -> bool {
        self.enabled && super::usage::logger::cli_usage_recording_enabled()
    }
    pub fn set_routing(
        &self,
        decision: super::routing_decision::RoutingDecision,
        binding: Option<super::routing_decision::Binding>,
        pool_progress: Option<super::routing_decision::PoolProgress>,
    ) {
        *self.routing.lock().unwrap_or_else(|e| e.into_inner()) = Some(decision);
        *self.binding.lock().unwrap_or_else(|e| e.into_inner()) = binding;
        *self.pool_progress.lock().unwrap_or_else(|e| e.into_inner()) = pool_progress;
    }
    pub fn retryable_provider_failure(&self, provider: &str) {
        if let Some(progress) = self
            .pool_progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            progress.retryable_failure(provider);
        }
    }
    pub fn stop_routing(&self, reason: &str) {
        if let Some(decision) = self
            .routing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            if decision.stop_reason.is_none() {
                decision.stop_reason = Some(reason.into());
            }
        }
    }
    pub fn skip_provider(&self, provider: &str) {
        if let Some(decision) = self
            .routing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            if let Some(candidate) = decision
                .candidates
                .iter_mut()
                .find(|c| c.provider_id == provider)
            {
                candidate.reason = "probe_busy_or_circuit_open".into();
            }
        }
    }
    async fn persist_routing(&self) {
        if !self.enabled() {
            return;
        }
        let decision = self
            .routing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(decision) = decision {
            let db = self.db.clone();
            let id = self.id.clone();
            match tokio::task::spawn_blocking(move || db.save_routing_decision(&id, &decision))
                .await
            {
                Ok(Ok(())) => {}
                other => log::warn!("Routing decision write failed: {other:?}"),
            }
        }
    }
    pub fn next_attempt(&self) -> u32 {
        let number = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        *self
            .attempt_started
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((number, std::time::Instant::now()));
        number
    }
    fn elapsed_ms(&self, number: u32) -> Option<u64> {
        self.attempt_started
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .filter(|(n, _)| *n == number)
            .map(|(_, started)| started.elapsed().as_millis() as u64)
    }
    pub fn cancellation(
        self: &Arc<Self>,
        number: u32,
        app: &str,
        provider: &str,
        model: &str,
        request_model: &str,
        streaming: bool,
    ) -> AttemptCancellation {
        AttemptCancellation {
            trace: self.clone(),
            number,
            app: app.into(),
            provider: provider.into(),
            model: model.into(),
            request_model: request_model.into(),
            streaming,
            started: std::time::Instant::now(),
            armed: true,
        }
    }
    pub fn remember_secrets(&self, values: &[String]) {
        let mut secrets = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
        for value in values {
            if !value.is_empty() && !secrets.contains(value) {
                secrets.push(value.clone());
            }
        }
    }
    pub fn diagnostic(&self, message: &str) -> String {
        let secrets = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
        crate::diagnostic_text(&crate::redact_known_secrets(message, &secrets))
    }
    pub async fn attempt(
        &self,
        number: u32,
        app: &str,
        provider: &str,
        model: &str,
        request_model: &str,
        status: u16,
        error: Option<&ProxyError>,
        latency_ms: u64,
        streaming: bool,
    ) {
        if let Some(binding) = self
            .binding
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            if matches!(status, 401 | 403) {
                binding.reject_account(provider);
            }
            binding.result((error.is_none() && status < 400).then_some(provider));
        }
        if let Some(decision) = self
            .routing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            decision.selected_provider = Some(provider.into());
        }
        self.persist_routing().await;
        if !self.enabled() {
            return;
        }
        let log = crate::database::request_traces::AttemptLog {
            request_id: format!("attempt:{}:{number:04}", self.id),
            client_request_id: self.id.clone(),
            attempt_number: number,
            app_type: app.into(),
            session_id: self
                .session_id
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            provider_id: provider.into(),
            model: model.into(),
            request_model: request_model.into(),
            status_code: status,
            http_status: match error {
                None => Some(status),
                Some(ProxyError::UpstreamError { status, .. }) => Some(*status),
                _ => None,
            },
            error_message: error.map(|error| self.diagnostic(&error.to_string())),
            latency_ms,
            is_streaming: streaming,
            created_at: chrono::Utc::now().timestamp(),
            outcome: if error.is_some() {
                "failed"
            } else {
                "headers_received"
            }
            .into(),
        };
        let db = self.db.clone();
        match tokio::task::spawn_blocking(move || db.insert_attempt(&log)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("Attempt log write failed: {error}"),
            Err(error) => log::warn!("Attempt log task failed: {error}"),
        }
    }
    pub fn fail(&self, outcome: &str, code: u16, message: &str) {
        self.stop_routing(outcome);
        if let Some(binding) = self
            .binding
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            binding.result(None);
        }
        let mut terminal = self.terminal.lock().unwrap_or_else(|e| e.into_inner());
        if terminal.is_none() {
            *terminal = Some((outcome.into(), code, self.diagnostic(message)));
        }
    }
    pub fn status(&self, http_status: u16) -> u16 {
        self.terminal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(http_status, |entry| entry.1)
    }
    /// Body decoding/aggregation can fail after receiving successful headers,
    /// before a usage writer or SSE collector takes ownership of the attempt.
    pub(super) async fn response_result<T>(
        self: &Arc<Self>,
        read: impl std::future::Future<Output = Result<T, ProxyError>>,
    ) -> Result<T, ProxyError> {
        let mut guard = BodyCancellation {
            trace: self.clone(),
            number: self.next.load(Ordering::Relaxed),
            armed: true,
        };
        let result = read.await;
        guard.armed = false;
        if let Err(error) = &result {
            let outcome = if matches!(error, ProxyError::Timeout(_)) {
                "timeout"
            } else {
                "failed"
            };
            self.fail(outcome, Self::error_status(error), &error.to_string());
            self.finish_number(guard.number, None, outcome).await;
        }
        result
    }
    pub async fn finish_attempt(&self) {
        self.finish_with_usage(None).await;
    }
    pub(super) async fn finish_attempt_with_status(&self, status: u16) {
        self.finish_number(
            self.next.load(Ordering::Relaxed),
            None,
            if status < 400 { "completed" } else { "failed" },
        )
        .await;
    }
    pub(super) async fn finish_with_usage(&self, usage_key: Option<String>) {
        self.finish_number(self.next.load(Ordering::Relaxed), usage_key, "completed")
            .await;
    }
    async fn finish_number(&self, number: u32, usage_key: Option<String>, default_outcome: &str) {
        let latency_ms = self.elapsed_ms(number);
        self.stop_routing(if default_outcome == "completed" {
            "response_completed"
        } else {
            "request_failed"
        });
        self.persist_routing().await;
        if !self.enabled() {
            return;
        }
        let terminal = self
            .terminal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let outcome = terminal
            .as_ref()
            .map_or(default_outcome, |entry| entry.0.as_str())
            .to_string();
        let error = terminal.map(|entry| entry.2);
        let id = self.id.clone();
        let db = self.db.clone();
        match tokio::task::spawn_blocking(move || {
            db.finish_attempt(
                &id,
                number,
                &outcome,
                error.as_deref(),
                usage_key.as_deref(),
                latency_ms,
            )
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("Attempt completion write failed: {error}"),
            Err(error) => log::warn!("Attempt completion task failed: {error}"),
        }
    }
    pub async fn bind(&self, request_id: String, status: u16, http_status: Option<u16>) {
        let number = self.next.load(Ordering::Relaxed);
        let latency_ms = self.elapsed_ms(number);
        let default_outcome = if status < 400 { "completed" } else { "failed" };
        self.stop_routing(if status < 400 {
            "response_completed"
        } else {
            "request_failed"
        });
        self.persist_routing().await;
        if !self.enabled() {
            return;
        }
        let terminal = self
            .terminal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let outcome = terminal
            .as_ref()
            .map_or(default_outcome, |entry| entry.0.as_str())
            .to_string();
        let error = terminal.map(|entry| entry.2);
        let id = self.id.clone();
        let db = self.db.clone();
        let result = tokio::task::spawn_blocking(move || {
            db.bind_request_trace(
                &id,
                &request_id,
                number,
                http_status,
                &outcome,
                error.as_deref(),
                latency_ms,
            )
        })
        .await;
        match result {
            Ok(Ok(())) => return,
            Ok(Err(error)) => log::warn!("Request trace write failed: {error}"),
            Err(error) => log::warn!("Request trace task failed: {error}"),
        }
        self.finish_number(number, None, default_outcome).await;
    }
    pub fn error_status(error: &ProxyError) -> u16 {
        map_proxy_error_to_status(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cancellation_before_headers_records_unknown_execution_without_usage() {
        let db = Arc::new(Database::memory().unwrap());
        let trace = RequestTrace::new(db.clone(), true);
        trace.set_routing(
            super::super::routing_decision::RoutingDecision {
                schema_version: 1,
                strategy: "priority".into(),
                pool: "group/m".into(),
                affinity: "disabled".into(),
                candidates: vec![],
                order: vec!["p".into()],
                selected_provider: None,
                stop_reason: None,
            },
            None,
            None,
        );
        drop(trace.cancellation(trace.next_attempt(), "agy", "p", "m", "alias", true));
        let filters = crate::database::usage::LogFilters {
            attempts: true,
            ..Default::default()
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let logs = db.get_request_logs(&filters, 0, 10).unwrap();
                if let Some(log) = logs
                    .data
                    .first()
                    .filter(|l| l.outcome.as_deref() == Some("cancelled"))
                {
                    assert_eq!(log.status_code, 499);
                    assert_eq!(log.model, "m");
                    assert_eq!(log.request_model.as_deref(), Some("alias"));
                    assert!(log.is_streaming);
                    assert_eq!(log.http_status, None);
                    assert_eq!(
                        log.routing_decision
                            .as_ref()
                            .unwrap()
                            .stop_reason
                            .as_deref(),
                        Some("cancelled")
                    );
                    assert!(log.error_message.as_ref().unwrap().contains("unknown"));
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)
                .unwrap()
                .total_requests,
            0
        );
    }
    #[tokio::test]
    async fn transport_error_has_no_upstream_http_status_and_redacts_known_secret() {
        let db = Arc::new(Database::memory().unwrap());
        let trace = RequestTrace::new(db.clone(), true);
        trace.remember_secrets(&["opaque-provider-credential".into()]);
        let error = ProxyError::ForwardFailed("rejected opaque-provider-credential".into());
        trace
            .attempt(
                trace.next_attempt(),
                "codex",
                "p",
                "model",
                "alias",
                502,
                Some(&error),
                1,
                false,
            )
            .await;
        let logs = db
            .get_request_logs(
                &crate::database::usage::LogFilters {
                    attempts: true,
                    ..Default::default()
                },
                0,
                10,
            )
            .unwrap();
        assert_eq!(logs.total, 1);
        assert_eq!(logs.data[0].http_status, None);
        assert_eq!(logs.data[0].status_code, 502);
        assert!(!logs.data[0]
            .error_message
            .as_deref()
            .unwrap()
            .contains("opaque-provider-credential"));
    }

    #[test]
    fn cli_usage_switch_disables_attempt_diagnostics() {
        if !crate::sync_utils::in_isolated_process(
            "proxy::request_trace::tests::cli_usage_switch_disables_attempt_diagnostics",
        ) {
            return;
        }
        crate::set_cli_usage_recording(false);
        crate::block_on(async {
            let db = Arc::new(Database::memory().unwrap());
            let trace = RequestTrace::new(db.clone(), true);
            trace
                .attempt(1, "codex", "p", "model", "alias", 429, None, 1, false)
                .await;
            assert!(!db.has_usage_records().unwrap());
        });
    }
    #[tokio::test]
    async fn binding_failure_preserves_failed_status_and_rolls_back_link() {
        let db = Arc::new(Database::memory().unwrap());
        let trace = RequestTrace::new(db.clone(), true);
        let error = ProxyError::UpstreamError {
            status: 503,
            body: None,
        };
        trace
            .attempt(
                trace.next_attempt(),
                "codex",
                "p",
                "m",
                "m",
                503,
                Some(&error),
                10,
                false,
            )
            .await;
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER fail_bind BEFORE INSERT ON proxy_request_traces
             BEGIN SELECT RAISE(FAIL, 'bind failed'); END;",
            )
            .unwrap();
        trace.bind("r".into(), 503, Some(503)).await;
        let log = db
            .get_request_detail(&format!("attempt:{}:0001", trace.id))
            .unwrap()
            .unwrap();
        assert_eq!(log.http_status, Some(503));
        assert_eq!(log.outcome.as_deref(), Some("failed"));
        assert!(log.error_message.is_some());
        let links: u32 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM proxy_request_traces", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(links, 0);
    }

    #[tokio::test]
    async fn disabled_request_trace_does_not_persist_attempts_or_final_links() {
        let db = Arc::new(Database::memory().unwrap());
        let trace = RequestTrace::new(db.clone(), false);
        trace
            .attempt(1, "codex", "p", "model", "alias", 429, None, 1, false)
            .await;
        trace.fail("timeout", 504, "timeout");
        trace.finish_attempt().await;
        trace.bind("final".into(), 200, Some(200)).await;
        let conn = db.conn.lock().unwrap();
        let rows: i64 = conn.query_row("SELECT (SELECT COUNT(*) FROM proxy_attempt_logs) + (SELECT COUNT(*) FROM proxy_request_traces)", [], |row| row.get(0)).unwrap();
        assert_eq!(rows, 0);
    }
}
