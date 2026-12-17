//! Failures are requests even when the client reports no billable tokens.
//! Only native error envelopes reach this module; ordinary conversation text must not.
use crate::database::usage::{archived_session_request_exists, remember_session_request};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::sync::LazyLock;

#[derive(Debug, Clone)]
pub(super) struct SessionFailure {
    /// Zero means the client did not retain an HTTP status; never invent a 500.
    pub status: u16,
    pub message: String,
}

fn structured_status(value: &Value, depth: usize) -> Option<u16> {
    if depth == 0 {
        return None;
    }
    let object = value.as_object()?;
    for key in [
        "http_status_code",
        "httpStatusCode",
        "status_code",
        "statusCode",
        "status",
    ] {
        if let Some(status) = object
            .get(key)
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        {
            if (400..=599).contains(&status) {
                return Some(status as u16);
            }
        }
    }
    object
        .values()
        .find_map(|value| structured_status(value, depth - 1))
}

impl SessionFailure {
    pub fn from_value(error: &Value) -> Option<Self> {
        if error.is_null() || error == &Value::Bool(false) {
            return None;
        }
        let message = error
            .as_str()
            .or_else(|| error.get("message").and_then(Value::as_str))
            .or_else(|| error.pointer("/data/message").and_then(Value::as_str))
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        if message.trim().is_empty() {
            return None;
        }
        // Match explicit HTTP diagnostics, not arbitrary numbers in IDs, quotas or tool output.
        static STATUS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)(?:\b(?:http(?:/\d(?:\.\d)?)?|status(?:\s+code)?|status_code|code|api error)\s*[:=(]?\s*([45]\d{2})\b|\b([45]\d{2})\s+(?:too many requests|unauthorized|forbidden|not found|bad request|request timeout|internal server error|bad gateway|service unavailable|gateway timeout)\b)"
        ).unwrap()
        });
        let status = structured_status(error, 8)
            .or_else(|| {
                let captures = STATUS.captures(&message)?;
                captures
                    .get(1)
                    .or_else(|| captures.get(2))?
                    .as_str()
                    .parse()
                    .ok()
            })
            .unwrap_or(0);
        Some(Self {
            status,
            message: message.chars().take(4096).collect(),
        })
    }
}

#[derive(Debug)]
pub(super) struct FailureEntry {
    pub request_id: String,
    pub model: String,
    pub session_id: String,
    pub created_at: i64,
    pub failure: SessionFailure,
}

/// Native and proxy copies of a failed attempt share a key, separate from a
/// successful retry. Older imports used the bare ID: keep its tombstone or
/// retained failure, but never attach the error to a successful request.
pub(super) fn failure_key(conn: &Connection, source: &str, id: &str) -> Result<String, AppError> {
    let key = crate::database::usage::native_failure_id(id);
    if archived_session_request_exists(conn, source, &key)? {
        return Ok(key);
    }
    let legacy: bool = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM session_usage_dedup d
         LEFT JOIN proxy_request_logs l ON l.request_id=d.request_id
         WHERE d.data_source=?1 AND d.request_id=?2
         AND (l.request_id IS NULL OR l.status_code NOT BETWEEN 200 AND 299))",
        )?
        .query_row(params![source, id], |row| row.get(0))?;
    Ok(if legacy { id.to_owned() } else { key })
}

/// Keep any real usage already imported for this message. A failure without usage
/// gets zero counters/cost, and the retention receipt prevents resurrection.
pub(super) fn write_failure(
    conn: &Connection,
    app: &str,
    source: &str,
    provider: &str,
    entry: &FailureEntry,
) -> Result<bool, AppError> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT COALESCE(data_source,'proxy') FROM proxy_request_logs WHERE request_id=?1",
            [&entry.request_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(existing) = existing {
        if existing != source {
            return Ok(false);
        }
        return Ok(conn.execute(
            "UPDATE proxy_request_logs SET status_code=?2,error_message=?3 WHERE request_id=?1
             AND (status_code!=?2 OR error_message IS NOT ?3)",
            params![
                entry.request_id,
                entry.failure.status,
                entry.failure.message
            ],
        )? > 0);
    }
    if archived_session_request_exists(conn, source, &entry.request_id)? {
        return Ok(false);
    }
    // Only a retained upstream request ID proves that an error was also observed
    // by our proxy. Zero-token/time fingerprints would merge unrelated failures.
    static REQUEST_ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\brequest[ _-]id\s*[:=]\s*([a-z0-9_-]{8,})").unwrap());
    if let Some(id) = REQUEST_ID
        .captures(&entry.failure.message)
        .and_then(|c| c.get(1))
    {
        let observed: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE app_type=?1
             AND COALESCE(data_source,'proxy')='proxy' AND status_code=?2
             AND instr(error_message,?3)>0)",
            params![app, entry.failure.status, id.as_str()],
            |row| row.get(0),
        )?;
        if observed {
            remember_session_request(conn, source, &entry.request_id)?;
            return Ok(false);
        }
    }
    conn.execute(
        "INSERT INTO proxy_request_logs (request_id,provider_id,app_type,model,request_model,
         input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens,
         input_cost_usd,output_cost_usd,cache_read_cost_usd,cache_creation_cost_usd,total_cost_usd,
         latency_ms,status_code,error_message,session_id,provider_type,is_streaming,cost_multiplier,
         created_at,data_source)
         VALUES (?1,?2,?3,?4,?4,0,0,0,0,'0','0','0','0','0',0,?5,?6,?7,?8,1,'1',?9,?8)",
        params![
            entry.request_id,
            provider,
            app,
            entry.model,
            entry.failure.status,
            entry.failure.message,
            entry.session_id,
            source,
            entry.created_at
        ],
    )?;
    remember_session_request(conn, source, &entry.request_id)?;
    Ok(true)
}

/// Replay existing files once after adding failure support. Usage rows and
/// retention receipts remain intact. Preserve OpenCode's historical layout cutoff.
pub(super) fn prepare_error_backfill(db: &Database) -> Result<(), AppError> {
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    let initialized: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key='session_failure_import_v1')",
        [],
        |r| r.get(0),
    )?;
    if !initialized {
        // A previously scanned V1 database can first appear as Mixed during this
        // upgrade. Preserve its previous scan time before resetting the cursor.
        tx.execute(
            "INSERT OR IGNORE INTO session_log_sync
            (file_path,last_modified,last_line_offset,last_synced_at)
            SELECT file_path||':mixed-v1-v2-since',last_modified/1000000,0,last_synced_at
            FROM session_log_sync WHERE replace(file_path,char(92),'/') LIKE '%/opencode.db'
            AND last_modified>0",
            [],
        )?;
        tx.execute(
            "UPDATE session_log_sync SET last_modified=0,last_line_offset=0,
            last_byte_offset=NULL,parser_state=NULL WHERE file_path NOT LIKE '%:mixed-v1-v2-since'",
            [],
        )?;
        tx.execute(
            "INSERT INTO settings(key,value) VALUES ('session_failure_import_v1','1')",
            [],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn backfill_resets_cursors_once_and_preserves_layout_cutoffs_atomically() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute_batch("INSERT INTO session_log_sync(file_path,last_modified,last_line_offset,last_synced_at,last_byte_offset,parser_state)
                VALUES ('/sessions/test.jsonl',123,7,1,800,'state'),('/data/opencode.db',5000000000,0,1,NULL,NULL);
                CREATE TRIGGER fail_backfill BEFORE INSERT ON settings WHEN NEW.key='session_failure_import_v1'
                BEGIN SELECT RAISE(ABORT,'test write failure'); END;")?;
        }
        assert!(prepare_error_backfill(&db).is_err());
        {
            let conn = lock_conn!(db.conn);
            assert_eq!(conn.query_row("SELECT last_line_offset FROM session_log_sync WHERE file_path='/sessions/test.jsonl'",[],|r|r.get::<_,i64>(0))?,7);
            conn.execute("DROP TRIGGER fail_backfill", [])?;
        }
        prepare_error_backfill(&db)?;
        {
            let conn = lock_conn!(db.conn);
            assert_eq!(conn.query_row("SELECT last_modified FROM session_log_sync WHERE file_path='/data/opencode.db:mixed-v1-v2-since'",[],|r|r.get::<_,i64>(0))?,5000);
            let cursor:(i64,Option<i64>,Option<String>)=conn.query_row("SELECT last_line_offset,last_byte_offset,parser_state FROM session_log_sync WHERE file_path='/sessions/test.jsonl'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
            assert_eq!(cursor, (0, None, None));
            conn.execute("UPDATE session_log_sync SET last_line_offset=9 WHERE file_path='/sessions/test.jsonl'",[])?;
        }
        prepare_error_backfill(&db)?;
        assert_eq!(lock_conn!(db.conn).query_row("SELECT last_line_offset FROM session_log_sync WHERE file_path='/sessions/test.jsonl'",[],|r|r.get::<_,i64>(0))?,9);
        Ok(())
    }

    #[test]
    fn reads_structured_and_text_http_errors_without_guessing() {
        for status in [
            400, 401, 403, 404, 408, 413, 422, 429, 500, 502, 503, 504, 529, 530, 599,
        ] {
            assert_eq!(SessionFailure::from_value(&json!({"message":"failed", "codex_error_info":{"response_too_many_failed_attempts":{"http_status_code":status}}})).unwrap().status,status);
            assert_eq!(
                SessionFailure::from_value(&json!(format!(
                    "request failed, last status: {status}"
                )))
                .unwrap()
                .status,
                status
            );
        }
        for (message, status) in [
            ("API Error: 429 throttled", 429),
            ("server_error: amd4: 429 Too Many Requests", 429),
            ("UNAVAILABLE (code 503): capacity", 503),
            ("connection closed after 500 tokens", 0),
            ("EOF", 0),
        ] {
            assert_eq!(
                SessionFailure::from_value(&json!(message)).unwrap().status,
                status
            );
        }
        assert!(SessionFailure::from_value(&Value::Null).is_none());
    }

    #[test]
    fn failures_are_idempotent_and_respect_retention() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        let entry = FailureEntry {
            request_id: "failure:1".into(),
            model: "unknown".into(),
            session_id: "s1".into(),
            created_at: 100,
            failure: SessionFailure::from_value(&json!("status: 429")).unwrap(),
        };
        assert!(write_failure(
            &conn,
            "codex",
            "codex_session",
            "_codex_session",
            &entry
        )?);
        assert!(!write_failure(
            &conn,
            "codex",
            "codex_session",
            "_codex_session",
            &entry
        )?);
        conn.execute("DELETE FROM proxy_request_logs", [])?;
        assert!(!write_failure(
            &conn,
            "codex",
            "codex_session",
            "_codex_session",
            &entry
        )?);
        Ok(())
    }
}
