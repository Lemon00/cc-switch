use super::{lock_conn, Database};
use crate::error::AppError;
use rusqlite::OptionalExtension;
use rusqlite::{params, Connection};

// A query expression, not a persistent view: imported backups deliberately
// reject views and triggers, including ones in an otherwise genuine export.
const ATTEMPT_DETAILS_WITH_SESSION: &str = "(SELECT
    request_id, provider_id, app_type, model, request_model, '' AS pricing_model,
    0 AS input_tokens, 0 AS output_tokens, 0 AS cache_read_tokens, 0 AS cache_creation_tokens,
    0 AS cache_creation_1h_tokens, 0 AS input_token_semantics,
    '0' AS input_cost_usd, '0' AS output_cost_usd, '0' AS cache_read_cost_usd,
    '0' AS cache_creation_cost_usd, '0' AS total_cost_usd, latency_ms,
    NULL AS first_token_ms, NULL AS duration_ms, status_code, error_message,
    session_id, NULL AS provider_type, is_streaming, '1.0' AS cost_multiplier,
    created_at, 'attempt' AS data_source FROM proxy_attempt_logs)";

const ATTEMPT_DETAILS_LEGACY: &str = "(SELECT
    request_id, provider_id, app_type, model, request_model, '' AS pricing_model,
    0 AS input_tokens, 0 AS output_tokens, 0 AS cache_read_tokens, 0 AS cache_creation_tokens,
    0 AS cache_creation_1h_tokens, 0 AS input_token_semantics,
    '0' AS input_cost_usd, '0' AS output_cost_usd, '0' AS cache_read_cost_usd,
    '0' AS cache_creation_cost_usd, '0' AS total_cost_usd, latency_ms,
    NULL AS first_token_ms, NULL AS duration_ms, status_code, error_message,
    NULL AS session_id, NULL AS provider_type, is_streaming, '1.0' AS cost_multiplier,
    created_at, 'attempt' AS data_source FROM proxy_attempt_logs)";

pub(super) struct AttemptColumns {
    pub session_id: bool,
    pub usage_key: bool,
}

pub(super) fn attempt_columns(conn: &Connection) -> Result<AttemptColumns, AppError> {
    let columns = conn
        .prepare("PRAGMA table_info(proxy_attempt_logs)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(AttemptColumns {
        session_id: columns.iter().any(|name| name == "session_id"),
        usage_key: columns.iter().any(|name| name == "usage_key"),
    })
}

pub(super) fn attempt_details_sql(columns: &AttemptColumns) -> &'static str {
    if columns.session_id {
        ATTEMPT_DETAILS_WITH_SESSION
    } else {
        ATTEMPT_DETAILS_LEGACY
    }
}

pub(super) fn enrich(
    conn: &Connection,
    log: &mut super::usage::RequestLogDetail,
) -> Result<(), AppError> {
    if log.data_source.as_deref() == Some("attempt") {
        let (id, number, outcome, http_status): (String, u32, String, Option<u16>) = conn.query_row(
            "SELECT client_request_id,attempt_number,outcome,http_status FROM proxy_attempt_logs WHERE request_id=?1", [&log.request_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?;
        log.client_request_id = Some(id);
        log.attempt_number = Some(number);
        log.outcome = Some(outcome);
        log.http_status = http_status;
    } else {
        let trace: Option<(String, Option<u16>, String)> = conn.query_row(
            "SELECT client_request_id,http_status,outcome FROM proxy_request_traces WHERE request_id=?1 ORDER BY rowid DESC LIMIT 1", [&log.request_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).optional()?;
        if let Some((id, status, outcome)) = trace {
            log.client_request_id = Some(id);
            log.http_status = status;
            log.outcome = Some(outcome);
        }
    }
    if let Some(id) = &log.client_request_id {
        // Read-only CLI access must keep working before a writable host has
        // added the optional diagnostic table to an older database.
        let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='proxy_routing_decisions')", [], |row| row.get(0))?;
        if exists {
            let raw: Option<String> = conn
                .query_row(
                    "SELECT decision FROM proxy_routing_decisions WHERE client_request_id=?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            log.routing_decision = raw.and_then(|raw| serde_json::from_str(&raw).ok());
        }
    }
    Ok(())
}

pub struct AttemptLog {
    pub request_id: String,
    pub client_request_id: String,
    pub attempt_number: u32,
    pub app_type: String,
    pub session_id: Option<String>,
    pub provider_id: String,
    pub model: String,
    pub request_model: String,
    pub status_code: u16,
    pub http_status: Option<u16>,
    pub error_message: Option<String>,
    pub latency_ms: u64,
    pub is_streaming: bool,
    pub created_at: i64,
    pub outcome: String,
}

pub(super) fn create_tables(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS proxy_routing_decisions (
        client_request_id TEXT PRIMARY KEY, decision TEXT NOT NULL, created_at INTEGER NOT NULL);",
    )?;
    conn.execute_batch("CREATE TABLE IF NOT EXISTS proxy_attempt_logs (
        request_id TEXT PRIMARY KEY, client_request_id TEXT NOT NULL, attempt_number INTEGER NOT NULL,
        app_type TEXT NOT NULL, session_id TEXT, provider_id TEXT NOT NULL, model TEXT NOT NULL, request_model TEXT NOT NULL,
        status_code INTEGER NOT NULL, error_message TEXT, latency_ms INTEGER NOT NULL,
        is_streaming INTEGER NOT NULL, created_at INTEGER NOT NULL, outcome TEXT NOT NULL, http_status INTEGER, usage_key TEXT);
        CREATE INDEX IF NOT EXISTS idx_attempts_created ON proxy_attempt_logs(created_at);
        CREATE INDEX IF NOT EXISTS idx_attempts_request ON proxy_attempt_logs(client_request_id, attempt_number);
        CREATE TABLE IF NOT EXISTS proxy_request_traces (
        client_request_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, http_status INTEGER,
        outcome TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS idx_trace_usage ON proxy_request_traces(request_id);")?;
    let columns = attempt_columns(conn)?;
    if !columns.session_id {
        conn.execute(
            "ALTER TABLE proxy_attempt_logs ADD COLUMN session_id TEXT",
            [],
        )?;
    }
    if !columns.usage_key {
        conn.execute(
            "ALTER TABLE proxy_attempt_logs ADD COLUMN usage_key TEXT",
            [],
        )?;
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_attempts_usage_key ON proxy_attempt_logs(app_type, usage_key, created_at) WHERE usage_key IS NOT NULL",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_attempts_session ON proxy_attempt_logs(app_type, session_id, created_at)",
        [],
    )?;
    Ok(())
}

impl Database {
    pub fn save_routing_decision(
        &self,
        id: &str,
        decision: &crate::proxy::routing_decision::RoutingDecision,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT OR REPLACE INTO proxy_routing_decisions VALUES (?1,?2,?3)",
            params![
                id,
                serde_json::to_string(decision).map_err(|e| AppError::Message(e.to_string()))?,
                chrono::Utc::now().timestamp()
            ],
        )?;
        Ok(())
    }
    pub fn finish_attempt(
        &self,
        id: &str,
        attempt: u32,
        outcome: &str,
        error: Option<&str>,
        usage_key: Option<&str>,
        latency_ms: Option<u64>,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE proxy_attempt_logs SET outcome=?3, error_message=COALESCE(?4,error_message),
            usage_key=COALESCE(?5,usage_key), latency_ms=MAX(latency_ms, COALESCE(?6,0)) WHERE client_request_id=?1 AND attempt_number=?2",
            params![id, attempt, outcome, error, usage_key, latency_ms],
        )?;
        drop(conn);
        crate::usage_events::notify_log_recorded();
        Ok(())
    }
    pub fn insert_attempt(&self, log: &AttemptLog) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO proxy_attempt_logs (
                request_id,client_request_id,attempt_number,app_type,session_id,provider_id,model,
                request_model,status_code,error_message,latency_ms,is_streaming,created_at,outcome,http_status
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
            params![
                log.request_id,
                log.client_request_id,
                log.attempt_number,
                log.app_type,
                log.session_id,
                log.provider_id,
                log.model,
                log.request_model,
                log.status_code,
                log.error_message,
                log.latency_ms,
                log.is_streaming,
                log.created_at,
                log.outcome,
                log.http_status
            ],
        )?;
        drop(conn);
        crate::usage_events::notify_log_recorded();
        Ok(())
    }
    pub fn bind_request_trace(
        &self,
        id: &str,
        request: &str,
        attempt: u32,
        http_status: Option<u16>,
        outcome: &str,
        error: Option<&str>,
        latency_ms: Option<u64>,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO proxy_request_traces VALUES (?1,?2,?3,?4)",
            params![id, request, http_status, outcome],
        )?;
        tx.execute(
            "UPDATE proxy_attempt_logs SET outcome=?3, error_message=COALESCE(?4,error_message),
             latency_ms=MAX(latency_ms, COALESCE(?5,0)) WHERE client_request_id=?1 AND attempt_number=?2",
            params![id, attempt, outcome, error, latency_ms],
        )?;
        if let Some(error) = error {
            tx.execute(
                "UPDATE proxy_request_logs SET error_message=?2 WHERE request_id=?1",
                params![request, error],
            )?;
        }
        tx.commit()?;
        drop(conn);
        crate::usage_events::notify_log_recorded();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::usage::LogFilters;

    #[test]
    fn attempt_session_id_migration_preserves_legacy_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE proxy_attempt_logs (
                request_id TEXT PRIMARY KEY, client_request_id TEXT NOT NULL,
                attempt_number INTEGER NOT NULL, app_type TEXT NOT NULL,
                provider_id TEXT NOT NULL, model TEXT NOT NULL, request_model TEXT NOT NULL,
                status_code INTEGER NOT NULL, error_message TEXT, latency_ms INTEGER NOT NULL,
                is_streaming INTEGER NOT NULL, created_at INTEGER NOT NULL,
                outcome TEXT NOT NULL, http_status INTEGER
            );",
        )
        .unwrap();

        create_tables(&conn).unwrap();

        let columns = conn
            .prepare("PRAGMA table_info(proxy_attempt_logs)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(columns.iter().any(|column| column == "session_id"));
        assert!(columns.iter().any(|column| column == "usage_key"));
        assert!(columns.iter().any(|column| column == "http_status"));
    }

    #[test]
    fn legacy_attempt_table_without_session_id_remains_readable() -> Result<(), AppError> {
        let db = Database::memory().unwrap();
        {
            let conn = lock_conn!(db.conn);
            conn.execute_batch(
                "DROP TABLE proxy_attempt_logs;
                 CREATE TABLE proxy_attempt_logs (
                     request_id TEXT PRIMARY KEY, client_request_id TEXT NOT NULL,
                     attempt_number INTEGER NOT NULL, app_type TEXT NOT NULL,
                     provider_id TEXT NOT NULL, model TEXT NOT NULL, request_model TEXT NOT NULL,
                     status_code INTEGER NOT NULL, error_message TEXT, latency_ms INTEGER NOT NULL,
                     is_streaming INTEGER NOT NULL, created_at INTEGER NOT NULL,
                     outcome TEXT NOT NULL, http_status INTEGER
                 );
                 INSERT INTO proxy_attempt_logs VALUES (
                     'attempt:legacy:0001', 'legacy', 1, 'codex', 'p', 'gpt-5', 'gpt-5',
                     200, NULL, 12, 0, 1000, 'completed', 200
                 );
                 INSERT INTO proxy_request_logs (
                     request_id, provider_id, app_type, model, request_model,
                     input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                     input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                     total_cost_usd, latency_ms, status_code, is_streaming, created_at, data_source,
                     session_id
                 ) VALUES (
                     'codex-session-1', '_codex_session', 'codex', 'gpt-5', 'gpt-5',
                     10, 20, 0, 0, '0', '0', '0', '0', '0', 12, 200, 0, 1000, 'codex_session',
                     'sess-1'
                 );",
            )
            .unwrap();
            assert!(!attempt_columns(&conn).unwrap().session_id);
            assert_eq!(
                attempt_details_sql(&attempt_columns(&conn)?),
                ATTEMPT_DETAILS_LEGACY
            );
        }

        let attempts = db
            .get_request_logs(
                &LogFilters {
                    attempts: true,
                    ..Default::default()
                },
                0,
                10,
            )
            .unwrap();
        assert_eq!(attempts.total, 1);
        assert_eq!(attempts.data[0].request_id, "attempt:legacy:0001");

        let logs = db.get_request_logs(&LogFilters::default(), 0, 10).unwrap();
        assert_eq!(logs.total, 1);
        assert_eq!(
            logs.data[0].provider_name.as_deref(),
            Some("Codex (Session)")
        );

        let detail = db
            .get_request_detail("attempt:legacy:0001")
            .unwrap()
            .unwrap();
        assert_eq!(detail.client_request_id.as_deref(), Some("legacy"));
        Ok(())
    }

    #[test]
    fn binding_reused_usage_publishes_terminal_attempt_and_full_duration() -> Result<(), AppError> {
        let db = Database::memory()?;
        db.insert_attempt(&AttemptLog {
            request_id: "attempt:test:0001".into(),
            client_request_id: "test".into(),
            attempt_number: 1,
            app_type: "codex".into(),
            session_id: None,
            provider_id: "p".into(),
            model: "m".into(),
            request_model: "m".into(),
            status_code: 200,
            http_status: Some(200),
            error_message: None,
            latency_ms: 10,
            is_streaming: true,
            created_at: 1000,
            outcome: "headers_received".into(),
        })?;
        crate::usage_events::take_test_notify_count();
        db.bind_request_trace(
            "test",
            "existing",
            1,
            Some(200),
            "completed",
            None,
            Some(750),
        )?;
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);
        let log = db.get_request_detail("attempt:test:0001")?.unwrap();
        assert_eq!(log.outcome.as_deref(), Some("completed"));
        assert_eq!(log.latency_ms, 750);
        Ok(())
    }

    #[test]
    fn attempts_support_filter_page_detail_and_refresh_without_affecting_usage() {
        let db = Database::memory().unwrap();
        let filters = LogFilters {
            attempts: true,
            status_code: Some(429),
            ..Default::default()
        };
        assert_eq!(db.get_request_logs(&filters, 0, 1).unwrap().total, 0);
        for number in 1..=3 {
            db.insert_attempt(&AttemptLog {
                request_id: format!("attempt:test:{number:04}"),
                client_request_id: "test".into(),
                attempt_number: number,
                app_type: "codex".into(),
                session_id: Some("codex_test-session".into()),
                provider_id: "p".into(),
                model: "gpt-5".into(),
                request_model: "alias".into(),
                status_code: if number == 2 { 200 } else { 429 },
                http_status: Some(if number == 2 { 200 } else { 429 }),
                error_message: None,
                latency_ms: 10,
                is_streaming: false,
                created_at: number as i64,
                outcome: "failed".into(),
            })
            .unwrap();
        }
        assert!(db.has_usage_records().unwrap());
        let first = db.get_request_logs(&filters, 0, 1).unwrap();
        assert_eq!(first.total, 2);
        assert_eq!(first.data[0].attempt_number, Some(3));
        let second = db.get_request_logs(&filters, 1, 1).unwrap();
        assert_eq!(second.total, 2);
        assert_eq!(second.data[0].attempt_number, Some(1));
        // 类别筛选对尝试明细同样生效
        for (status_class, total) in [(4, 2), (2, 1), (5, 0)] {
            let class = LogFilters {
                attempts: true,
                status_class: Some(status_class),
                ..Default::default()
            };
            assert_eq!(db.get_request_logs(&class, 0, 10).unwrap().total, total);
        }
        let detail = db
            .get_request_detail(&second.data[0].request_id)
            .unwrap()
            .unwrap();
        assert_eq!(detail.client_request_id.as_deref(), Some("test"));
        assert_eq!(detail.status_code, 429);
        assert_eq!(detail.input_tokens + detail.output_tokens, 0);
        assert_eq!(detail.total_cost_usd, "0");
        assert_eq!(
            db.get_request_logs(&LogFilters::default(), 0, 10)
                .unwrap()
                .total,
            0
        );
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)
                .unwrap()
                .total_requests,
            0
        );
        // Diagnostics must remain exportable without introducing a view that
        // the restore authorizer would reject.
        assert!(!db.export_sql_string().unwrap().contains("CREATE VIEW"));
    }
}
