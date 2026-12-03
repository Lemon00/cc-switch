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
    terminal: Mutex<Option<(String, u16, String)>>,
    secrets: Mutex<Vec<String>>,
}

impl RequestTrace {
    pub fn new(db: Arc<Database>, enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            id: uuid::Uuid::new_v4().to_string(),
            db,
            enabled,
            next: AtomicU32::new(0),
            terminal: Mutex::new(None),
            secrets: Mutex::new(Vec::new()),
        })
    }
    pub fn enabled(&self) -> bool {
        self.enabled && super::usage::logger::cli_usage_recording_enabled()
    }
    pub fn next_attempt(&self) -> u32 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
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
        if !self.enabled() {
            return;
        }
        let log = crate::database::request_traces::AttemptLog {
            request_id: format!("attempt:{}:{number:04}", self.id),
            client_request_id: self.id.clone(),
            attempt_number: number,
            app_type: app.into(),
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
    pub async fn finish_attempt(&self) {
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
            .map_or("completed", |entry| entry.0.as_str())
            .to_string();
        let error = terminal.map(|entry| entry.2);
        let id = self.id.clone();
        let number = self.next.load(Ordering::Relaxed);
        let db = self.db.clone();
        match tokio::task::spawn_blocking(move || {
            db.finish_attempt(&id, number, &outcome, error.as_deref())
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("Attempt completion write failed: {error}"),
            Err(error) => log::warn!("Attempt completion task failed: {error}"),
        }
    }
    pub async fn bind(&self, request_id: String, status: u16, http_status: Option<u16>) {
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
            .map_or(if status < 400 { "completed" } else { "failed" }, |entry| {
                entry.0.as_str()
            })
            .to_string();
        let error = terminal.map(|entry| entry.2);
        let id = self.id.clone();
        let db = self.db.clone();
        let number = self.next.load(Ordering::Relaxed);
        let result = tokio::task::spawn_blocking(move || {
            db.bind_request_trace(
                &id,
                &request_id,
                number,
                http_status,
                &outcome,
                error.as_deref(),
            )
        })
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("Request trace write failed: {error}"),
            Err(error) => log::warn!("Request trace task failed: {error}"),
        }
    }
    pub fn error_status(error: &ProxyError) -> u16 {
        map_proxy_error_to_status(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
