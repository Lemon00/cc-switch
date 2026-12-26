//! Usage rollup DAO
//!
//! Aggregates proxy_request_logs into daily rollups and prunes old detail rows.

use crate::database::sql_helpers::{fresh_input_sql, INPUT_TOKEN_SEMANTICS_FRESH};
use crate::database::usage::{
    effective_usage_log_filter, DEDUP_SESSION_SOURCES_SQL, LEGACY_DSH_IDS,
    SESSION_PROXY_DEDUP_WINDOW_SECONDS,
};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use chrono::{Duration, Local, TimeZone};
use rusqlite::{params, OptionalExtension};
use rust_decimal::Decimal;
use std::collections::HashMap;
use std::str::FromStr;

/// Compute the rollup/prune cutoff aligned to a local-day boundary.
///
/// Anything strictly older than the returned timestamp will be aggregated into
/// `usage_daily_rollups` and deleted from `proxy_request_logs`. Aligning to the
/// next local midnight after `(now - retain_days)` guarantees that the youngest
/// rollup row always represents a *complete* local day. Without this alignment
/// the cutoff falls mid-day, leaving the day half-rolled-up and half-pruned —
/// which would silently under-count any range query that touches that day
/// after `compute_rollup_date_bounds` trims partial-coverage rollup days.
fn compute_local_midnight_cutoff(
    now: chrono::DateTime<Local>,
    retain_days: i64,
) -> Result<i64, AppError> {
    let retention = Duration::try_days(retain_days)
        .filter(|_| retain_days > 0)
        .ok_or_else(|| {
            AppError::Database("retain_days must be a positive supported duration".to_string())
        })?;
    let target_day = now
        .checked_sub_signed(retention)
        .ok_or_else(|| AppError::Database("rollup cutoff overflow".to_string()))?
        .date_naive();

    // Use the *next* day's midnight so anything before it has fully been bucketed.
    let next_day = target_day
        .succ_opt()
        .ok_or_else(|| AppError::Database("rollup cutoff next-day overflow".to_string()))?;
    let naive_midnight = next_day
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| AppError::Database("rollup cutoff midnight overflow".to_string()))?;

    let local_dt = match Local.from_local_datetime(&naive_midnight) {
        chrono::LocalResult::Single(dt) => dt,
        chrono::LocalResult::Ambiguous(earliest, _) => earliest,
        chrono::LocalResult::None => {
            // DST gap: fall back to one hour later, which always exists.
            let bumped = naive_midnight + Duration::hours(1);
            match Local.from_local_datetime(&bumped) {
                chrono::LocalResult::Single(dt) => dt,
                chrono::LocalResult::Ambiguous(earliest, _) => earliest,
                chrono::LocalResult::None => {
                    return Err(AppError::Database(
                        "rollup cutoff fell into DST gap".to_string(),
                    ))
                }
            }
        }
    };

    Ok(local_dt.timestamp())
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct RollupCostKey {
    date: String,
    app_type: String,
    provider_id: String,
    model: String,
    request_model: String,
    pricing_model: String,
}

fn parse_cost_text(value: Option<&str>) -> Decimal {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| Decimal::from_str(s).ok())
        .unwrap_or(Decimal::ZERO)
}

fn merge_rollup_costs(conn: &rusqlite::Connection, effective_filter: &str) -> Result<(), AppError> {
    let detail_sql = format!(
        "SELECT date(l.created_at, 'unixepoch', 'localtime'),
                l.app_type, l.provider_id, l.model,
                COALESCE(l.request_model, ''), COALESCE(l.pricing_model, ''),
                l.total_cost_usd
         FROM proxy_request_logs l
         WHERE l.rowid IN (SELECT id FROM temp.usage_prune_batch) AND {effective_filter}"
    );
    let mut stmt = conn
        .prepare(&detail_sql)
        .map_err(|e| AppError::Database(e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                RollupCostKey {
                    date: row.get(0)?,
                    app_type: row.get(1)?,
                    provider_id: row.get(2)?,
                    model: row.get(3)?,
                    request_model: row.get(4)?,
                    pricing_model: row.get(5)?,
                },
                row.get::<_, Option<String>>(6)?,
            ))
        })
        .map_err(|e| AppError::Database(e.to_string()))?;

    let mut new_costs: HashMap<RollupCostKey, Decimal> = HashMap::new();
    for row in rows {
        let (key, cost_text) = row.map_err(|e| AppError::Database(e.to_string()))?;
        let total = new_costs.entry(key).or_insert(Decimal::ZERO);
        *total = total
            .checked_add(parse_cost_text(cost_text.as_deref()))
            .ok_or_else(|| AppError::Database("Usage rollup cost overflow".into()))?;
    }

    for (key, new_sum) in new_costs {
        let existing: Option<String> = conn
            .query_row(
                "SELECT total_cost_usd FROM usage_daily_rollups
                 WHERE date = ?1 AND app_type = ?2 AND provider_id = ?3 AND model = ?4
                   AND request_model = ?5 AND pricing_model = ?6",
                params![
                    key.date,
                    key.app_type,
                    key.provider_id,
                    key.model,
                    key.request_model,
                    key.pricing_model,
                ],
                |row| row.get(0),
            )
            .optional()?;
        let merged = parse_cost_text(existing.as_deref())
            .checked_add(new_sum)
            .ok_or_else(|| AppError::Database("Usage rollup cost overflow".into()))?;
        conn.execute(
            "UPDATE usage_daily_rollups SET total_cost_usd = ?7
             WHERE date = ?1 AND app_type = ?2 AND provider_id = ?3 AND model = ?4
               AND request_model = ?5 AND pricing_model = ?6",
            params![
                key.date,
                key.app_type,
                key.provider_id,
                key.model,
                key.request_model,
                key.pricing_model,
                merged.normalize().to_string(),
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
    }

    Ok(())
}

impl Database {
    /// Aggregate proxy_request_logs older than `retain_days` into usage_daily_rollups,
    /// then delete the aggregated detail rows.
    /// Returns the number of deleted detail rows.
    pub fn rollup_and_prune(&self, retain_days: i64) -> Result<u64, AppError> {
        let cutoff = compute_local_midnight_cutoff(Local::now(), retain_days)?;
        let mut deleted = 0;
        loop {
            let result = {
                let conn = lock_conn!(self.conn);
                Self::in_savepoint(&conn, "rollup_prune", || Self::prune_batch(&conn, cutoff))
            };
            match result {
                Ok(0) => break,
                Ok(count) => deleted += count,
                Err(error) => {
                    if deleted > 0 {
                        crate::usage_events::notify_log_recorded();
                    }
                    return Err(error);
                }
            }
            // Let foreground DAO work acquire the connection between commits.
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        if deleted > 0 {
            log::info!("Rolled up and pruned {deleted} proxy_request_logs (retain={retain_days}d)");
            crate::usage_events::notify_log_recorded();
        }
        {
            let conn = lock_conn!(self.conn);
            conn.execute(
                "DELETE FROM proxy_attempt_logs WHERE created_at < ?1",
                [cutoff],
            )?;
            conn.execute("DELETE FROM proxy_request_traces WHERE request_id NOT IN (SELECT request_id FROM proxy_request_logs) AND client_request_id NOT IN (SELECT client_request_id FROM proxy_attempt_logs)", [])?;
            conn.execute("DELETE FROM proxy_routing_decisions WHERE created_at < ?1 AND client_request_id NOT IN (SELECT client_request_id FROM proxy_request_traces) AND client_request_id NOT IN (SELECT client_request_id FROM proxy_attempt_logs)", [cutoff])?;
        }
        Ok(deleted)
    }

    fn prune_batch(conn: &rusqlite::Connection, cutoff: i64) -> Result<u64, AppError> {
        const BATCH_SIZE: i64 = 256;
        conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS usage_prune_batch (id INTEGER PRIMARY KEY);
             DELETE FROM temp.usage_prune_batch;
             CREATE TEMP TABLE IF NOT EXISTS usage_prune_visibility (id INTEGER PRIMARY KEY, visible INTEGER NOT NULL);
             DELETE FROM temp.usage_prune_visibility;",
        )?;
        // A session row can match a proxy row from a different batch. Archive
        // sessions first while their proxy counterparts are still available.
        let selected = conn.execute(
            &format!(
                "INSERT INTO temp.usage_prune_batch SELECT rowid FROM proxy_request_logs
             WHERE data_source IN ({DEDUP_SESSION_SOURCES_SQL})
               AND created_at < ?1 ORDER BY created_at LIMIT ?2"
            ),
            params![cutoff, BATCH_SIZE],
        )?;
        if selected == 0
            && conn.execute(
                "INSERT INTO temp.usage_prune_batch SELECT rowid FROM proxy_request_logs
             WHERE created_at < ?1 ORDER BY created_at LIMIT ?2",
                params![cutoff, BATCH_SIZE],
            )? == 0
        {
            return Ok(0);
        }
        // Price the selected rows before the detail is irreversibly removed.
        Self::backfill_cost_batch(
            conn,
            "rowid IN (SELECT id FROM temp.usage_prune_batch)",
            [],
            None,
        )?;
        // Aggregate old logs, merging with any pre-existing rollup rows via LEFT JOIN.
        let effective_filter = effective_usage_log_filter("l");
        let fresh_detail_input = fresh_input_sql("l");
        let fresh_old_input = fresh_input_sql("old");
        // request_model 维度保留路由接管的「客户端别名 → 真实模型」映射，
        // pricing_model 维度保留写入时的计价基准（request 计价模式下与 model 分叉）；
        // 明细行的这两列可能为 NULL（历史/手工数据），归一为 ''。
        let aggregation_sql = format!(
            "INSERT OR REPLACE INTO usage_daily_rollups
                (date, app_type, provider_id, model, request_model, pricing_model,
                 request_count, success_count,
                 input_tokens, output_tokens,
                 cache_read_tokens, cache_creation_tokens,
                 input_token_semantics, total_cost_usd, avg_latency_ms)
            SELECT
                d, a, p, m, rm, pm,
                COALESCE(old.request_count, 0) + new_req,
                COALESCE(old.success_count, 0) + new_succ,
                COALESCE({fresh_old_input}, 0) + new_in,
                COALESCE(old.output_tokens, 0) + new_out,
                COALESCE(old.cache_read_tokens, 0) + new_cr,
                COALESCE(old.cache_creation_tokens, 0) + new_cc,
                {INPUT_TOKEN_SEMANTICS_FRESH},
                COALESCE(old.total_cost_usd, '0'),
                CASE WHEN COALESCE(old.request_count, 0) + new_req > 0
                    THEN (COALESCE(old.avg_latency_ms, 0) * COALESCE(old.request_count, 0)
                          + new_lat * new_req)
                         / (COALESCE(old.request_count, 0) + new_req)
                    ELSE 0 END
            FROM (
                SELECT
                    date(l.created_at, 'unixepoch', 'localtime') as d,
                    l.app_type as a, l.provider_id as p, l.model as m,
                    COALESCE(l.request_model, '') as rm,
                    COALESCE(l.pricing_model, '') as pm,
                    COUNT(*) as new_req,
                    SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END) as new_succ,
                    COALESCE(SUM({fresh_detail_input}), 0) as new_in,
                    COALESCE(SUM(l.output_tokens), 0) as new_out,
                    COALESCE(SUM(l.cache_read_tokens), 0) as new_cr,
                    COALESCE(SUM(l.cache_creation_tokens), 0) as new_cc,
                    COALESCE(AVG(l.latency_ms), 0) as new_lat
                FROM proxy_request_logs l
                WHERE l.rowid IN (SELECT id FROM temp.usage_prune_batch) AND {effective_filter}
                GROUP BY d, a, p, m, rm, pm
            ) agg
            LEFT JOIN usage_daily_rollups old
                ON old.date = agg.d AND old.app_type = agg.a
                AND old.provider_id = agg.p AND old.model = agg.m
                AND old.request_model = agg.rm AND old.pricing_model = agg.pm"
        );

        conn.execute(&aggregation_sql, [])
            .map_err(|e| AppError::Database(format!("Rollup aggregation failed: {e}")))?;
        merge_rollup_costs(conn, &effective_filter)?;

        // A legacy proxy can straddle midnight with its hidden DSH transcript copy.
        // Remove only exact, successful duplicates, never a time/token fingerprint.
        conn.execute(
            &format!(
                "INSERT OR IGNORE INTO temp.usage_prune_batch
                 SELECT rowid FROM proxy_request_logs
                 WHERE app_type = 'dsh' AND data_source = 'dsh_session'
                   AND status_code >= 200 AND status_code < 300
                   AND request_id GLOB 'dsh:?*'
                   AND request_id IN ({LEGACY_DSH_IDS} AND rowid IN (SELECT id FROM temp.usage_prune_batch))"
            ),
            [],
        )?;

        // A deleted proxy may be the sole match or one of several matches. A
        // deleted native can also make another native look unique on the reverse
        // lookup, up to two windows away. Preserve the pre-delete decision on
        // surviving details in the same transaction, even across restarts.
        conn.execute(
            &format!("INSERT INTO temp.usage_prune_visibility
              SELECT l.rowid, ({effective_filter}) FROM proxy_request_logs AS l
              WHERE l.prune_visible IS NULL AND l.rowid NOT IN (SELECT id FROM temp.usage_prune_batch)
                AND l.rowid IN (
                  SELECT n.rowid FROM temp.usage_prune_batch b
                  CROSS JOIN proxy_request_logs removed ON removed.rowid=b.id
                  CROSS JOIN proxy_request_logs n ON n.app_type=removed.app_type
                    AND COALESCE(n.data_source,'proxy') IN ({DEDUP_SESSION_SOURCES_SQL})
                    AND n.input_tokens=removed.input_tokens AND n.output_tokens=removed.output_tokens
                    AND n.cache_read_tokens=removed.cache_read_tokens
                    AND n.created_at BETWEEN removed.created_at - ?1 AND removed.created_at + ?1
                  WHERE removed.status_code BETWEEN 200 AND 299 AND n.status_code BETWEEN 200 AND 299
                    AND (COALESCE(removed.data_source,'proxy')='proxy'
                         OR (n.data_source=removed.data_source AND n.provider_id=removed.provider_id
                             AND (n.app_type='codex' OR n.cache_creation_tokens=removed.cache_creation_tokens))))"),
            [2 * SESSION_PROXY_DEDUP_WINDOW_SECONDS],
        )?;

        // Keep identities in the same transaction as the rollup and deletion.
        // Mutable session files are reread in full; detail-only deduplication
        // would otherwise count their archived messages again.
        conn.execute(
            &format!("INSERT OR IGNORE INTO session_usage_dedup
                (data_source, request_id, semantic_id, has_entry_id)
             SELECT CASE WHEN COALESCE(data_source, 'proxy') = 'proxy' THEN 'session_log' ELSE data_source END,
                    request_id, request_id, 1 FROM proxy_request_logs
             WHERE rowid IN (SELECT id FROM temp.usage_prune_batch)
               AND (data_source IN ({DEDUP_SESSION_SOURCES_SQL})
                    OR (COALESCE(data_source, 'proxy') = 'proxy' AND app_type = 'claude'
                        AND request_id LIKE 'session:%'))
             UNION ALL SELECT 'dsh_session', native_id, native_id, 1
             FROM ({LEGACY_DSH_IDS} AND rowid IN (SELECT id FROM temp.usage_prune_batch))"),
            [],
        )?;

        // INSERT uses the effective-log filter to exclude duplicate session rows.
        // DELETE intentionally prunes all old details so those duplicates are discarded.
        let deleted = conn
            .execute(
                "DELETE FROM proxy_request_logs WHERE rowid IN (SELECT id FROM temp.usage_prune_batch)",
                [],
            )
            .map_err(|e| AppError::Database(format!("Pruning old logs failed: {e}")))?;

        // Freeze only decisions that actually changed. A nearby unrelated
        // native row must still be able to match a later proxy arrival.
        conn.execute(
            &format!(
                "UPDATE proxy_request_logs AS l SET prune_visible = v.visible
                 FROM temp.usage_prune_visibility v
                 WHERE l.rowid = v.id AND v.visible <> ({effective_filter})"
            ),
            [],
        )?;
        Ok(deleted as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::compute_local_midnight_cutoff;
    use crate::database::{lock_conn, Database};
    use crate::error::AppError;
    use chrono::{Local, TimeZone};

    #[test]
    fn overflowing_cost_rollup_preserves_details_and_database_lock() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for id in ["large-a", "large-b"] {
                conn.execute(
                    "INSERT INTO proxy_request_logs
                     (request_id, provider_id, app_type, model, input_tokens, output_tokens,
                      latency_ms, status_code, created_at, total_cost_usd)
                     VALUES (?1, 'p', 'claude', 'm', 1, 1, 0, 200, 1, ?2)",
                    rusqlite::params![id, rust_decimal::Decimal::MAX.to_string()],
                )?;
            }
        }
        assert!(db
            .rollup_and_prune(30)
            .unwrap_err()
            .to_string()
            .contains("overflow"));
        let conn = lock_conn!(db.conn);
        let details: i64 =
            conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))?;
        let rollups: i64 =
            conn.query_row("SELECT COUNT(*) FROM usage_daily_rollups", [], |r| r.get(0))?;
        assert_eq!(details, 2);
        assert_eq!(rollups, 0);
        Ok(())
    }

    #[test]
    fn invalid_retention_never_panics_or_prunes_current_data() {
        for days in [0, -1, i64::MIN, i64::MAX] {
            assert!(super::compute_local_midnight_cutoff(chrono::Local::now(), days).is_err());
        }
    }
    #[test]
    fn dsh_rollup_keeps_totals_across_prune_batches() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            // The proxy is in the first 256-row batch, the matching session is in the next.
            conn.execute_batch(
                "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<256)
                 INSERT INTO proxy_request_logs
                    (request_id, provider_id, app_type, model, input_tokens, output_tokens,
                     latency_ms, status_code, created_at, data_source, total_cost_usd)
                 SELECT 'session:dsh:p:'||i, 'p', 'dsh', 'm', i, 2, 0, 200, i, 'proxy', '1' FROM n;
                 INSERT INTO proxy_request_logs
                    (request_id, provider_id, app_type, model, input_tokens, output_tokens,
                     latency_ms, status_code, created_at, data_source, total_cost_usd)
                 VALUES ('dsh:1', 's', 'dsh', 'm', 1, 2, 0, 200, 300, 'dsh_session', '1');",
            )?;
        }
        let summary = || db.get_usage_summary(None, None, Some("dsh"), None, None);
        let before = summary()?;
        assert_eq!(before.total_requests, 256);
        assert_eq!(db.rollup_and_prune(30)?, 257);
        let after = summary()?;
        assert_eq!(after.total_requests, before.total_requests);
        assert_eq!(after.total_cost, before.total_cost);
        let conn = lock_conn!(db.conn);
        assert!(crate::database::usage::archived_session_request_exists(
            &conn,
            "dsh_session",
            "dsh:256"
        )?);
        Ok(())
    }

    #[test]
    fn dsh_rollup_does_not_reveal_duplicates_across_midnight() -> Result<(), AppError> {
        let db = Database::memory()?;
        let cutoff = super::compute_local_midnight_cutoff(chrono::Local::now(), 30)?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs
                    (request_id, provider_id, app_type, model, input_tokens, output_tokens,
                     latency_ms, status_code, created_at, data_source, total_cost_usd)
                 VALUES ('session:dsh:p:ok', 'p', 'dsh', 'm', 1, 2, 0, 200, ?1-1, 'proxy', '1'),
                        ('session:dsh:p:retry', 'p', 'dsh', 'm', 1, 2, 0, 500, ?1-1, 'proxy', '0'),
                        ('dsh:ok', 's', 'dsh', 'm', 1, 2, 0, 200, ?1, 'dsh_session', '1'),
                        ('dsh:retry', 's', 'dsh', 'm', 1, 2, 0, 200, ?1, 'dsh_session', '1'),
                        ('dsh:other', 's', 'dsh', 'm', 1, 2, 0, 200, ?1, 'dsh_session', '1')",
                [cutoff],
            )?;
        }
        let summary = || db.get_usage_summary(None, None, Some("dsh"), None, None);
        let before = summary()?;
        assert_eq!(before.total_requests, 4);
        assert_eq!(db.rollup_and_prune(30)?, 3);
        let after = summary()?;
        assert_eq!(after.total_requests, before.total_requests);
        assert_eq!(after.total_cost, before.total_cost);
        let conn = lock_conn!(db.conn);
        let retained: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id IN ('dsh:other', 'dsh:retry')",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(retained, 2);
        Ok(())
    }

    #[test]
    fn archive_receipts_and_rollup_are_committed_atomically() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for source in [
                "session_log",
                "gemini_session",
                "opencode_session",
                "codex_session",
            ] {
                conn.execute(
                    "INSERT INTO proxy_request_logs
                    (request_id, provider_id, app_type, model, input_tokens, output_tokens,
                     latency_ms, status_code, created_at, data_source)
                    VALUES (?1, 'p', 'claude', 'm', 10, 2, 0, 200, 1, ?1)",
                    [source],
                )?;
            }
            conn.execute_batch(
                "CREATE TRIGGER fail_prune BEFORE DELETE ON proxy_request_logs
                BEGIN SELECT RAISE(ABORT, 'injected prune failure'); END;",
            )?;
        }
        assert!(db.rollup_and_prune(30).is_err());
        {
            let conn = lock_conn!(db.conn);
            let receipts: i64 =
                conn.query_row("SELECT COUNT(*) FROM session_usage_dedup", [], |row| {
                    row.get(0)
                })?;
            assert_eq!(receipts, 0);
            conn.execute_batch("DROP TRIGGER fail_prune")?;
        }
        assert_eq!(db.rollup_and_prune(30)?, 4);
        let conn = lock_conn!(db.conn);
        for source in ["session_log", "opencode_session", "codex_session"] {
            assert!(crate::database::usage::archived_session_request_exists(
                &conn, source, source
            )?);
        }
        crate::database::codex_usage_reset::reset_codex_usage_on_conn(
            &conn,
            std::path::Path::new("unused"),
        )?;
        assert!(!crate::database::usage::archived_session_request_exists(
            &conn,
            "codex_session",
            "codex_session"
        )?);
        assert!(crate::database::usage::archived_session_request_exists(
            &conn,
            "opencode_session",
            "opencode_session"
        )?);
        // Retired importers no longer produce receipts, even when old detail
        // rows are pruned. Do not reintroduce their importer semantics here.
        assert!(!crate::database::usage::archived_session_request_exists(
            &conn,
            "gemini_session",
            "gemini_session"
        )?);
        Ok(())
    }

    fn local_dt(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> chrono::DateTime<Local> {
        match Local.with_ymd_and_hms(year, month, day, hour, minute, second) {
            chrono::LocalResult::Single(dt) => dt,
            chrono::LocalResult::Ambiguous(earliest, _) => earliest,
            chrono::LocalResult::None => panic!("invalid local datetime in test fixture"),
        }
    }

    #[test]
    fn cutoff_is_aligned_to_local_midnight_after_target_day() -> Result<(), AppError> {
        // now = 2026-04-16 14:32:17 local; retain_days = 30
        // target day = 2026-03-17; cutoff should be 2026-03-18 00:00 local.
        let now = local_dt(2026, 4, 16, 14, 32, 17);
        let cutoff_ts = compute_local_midnight_cutoff(now, 30)?;
        let cutoff_dt = Local.timestamp_opt(cutoff_ts, 0).single().unwrap();
        let expected = local_dt(2026, 3, 18, 0, 0, 0);
        assert_eq!(cutoff_dt, expected);
        Ok(())
    }

    #[test]
    fn cutoff_at_local_midnight_now_still_lands_on_midnight() -> Result<(), AppError> {
        // If `now` is itself local midnight, the math should not introduce drift.
        let now = local_dt(2026, 4, 16, 0, 0, 0);
        let cutoff_ts = compute_local_midnight_cutoff(now, 7)?;
        let cutoff_dt = Local.timestamp_opt(cutoff_ts, 0).single().unwrap();
        // (2026-04-16 - 7d) = 2026-04-09; cutoff = 2026-04-10 00:00 local.
        let expected = local_dt(2026, 4, 10, 0, 0, 0);
        assert_eq!(cutoff_dt, expected);
        Ok(())
    }

    #[test]
    fn test_rollup_and_prune() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400; // 40 days ago
        let recent_ts = now - 5 * 86400; // 5 days ago

        {
            let conn = crate::database::lock_conn!(db.conn);
            for i in 0..5 {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'claude-3', 100, 50, '0.01', 100, 200, ?2)",
                    rusqlite::params![format!("old-{i}"), old_ts + i as i64],
                )?;
            }
            for i in 0..3 {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'claude-3', 200, 100, '0.02', 150, 200, ?2)",
                    rusqlite::params![format!("recent-{i}"), recent_ts + i as i64],
                )?;
            }
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 5);

        // Verify rollup data
        let conn = crate::database::lock_conn!(db.conn);
        let count: i64 = conn.query_row(
            "SELECT request_count FROM usage_daily_rollups WHERE app_type = 'claude'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 5);

        // Verify recent logs untouched
        let remaining: i64 =
            conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                row.get(0)
            })?;
        assert_eq!(remaining, 3);
        Ok(())
    }

    #[test]
    fn test_rollup_uses_effective_usage_logs() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?1, 'openai', 'codex', 'gpt-5.4', 'gpt-5.4', 100, 20, 10, 0, '0.10', 100, 200, ?2, 'proxy')",
                rusqlite::params!["codex-proxy-old", old_ts],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?1, '_codex_session', 'codex', 'gpt-5.4', 'gpt-5.4', 100, 20, 10, 0, '0.10', 0, 200, ?2, 'codex_session')",
                rusqlite::params!["codex-session-old-dup", old_ts + 60],
            )?;
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 2);

        let conn = crate::database::lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT provider_id, request_count, input_tokens, output_tokens, cache_read_tokens
             FROM usage_daily_rollups WHERE app_type = 'codex'",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        assert_eq!(rows.len(), 1);
        let (provider_id, request_count, input_tokens, output_tokens, cache_read_tokens) = &rows[0];
        assert_eq!(provider_id, "openai");
        assert_eq!(*request_count, 1);
        assert_eq!(*input_tokens, 90, "rollup stores normalized fresh input");
        assert_eq!(*output_tokens, 20);
        assert_eq!(*cache_read_tokens, 10);

        let remaining: i64 =
            conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                row.get(0)
            })?;
        assert_eq!(remaining, 0);

        Ok(())
    }

    #[test]
    fn test_rollup_normalizes_total_cache_semantics_to_fresh() -> Result<(), AppError> {
        let db = Database::memory()?;
        let old_ts = chrono::Utc::now().timestamp() - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_token_semantics, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES ('total-semantics-rollup', 'p1', 'codex', 'gpt-5.5',
                          100, 5, 10, 20, 1, '0.10', 100, 200, ?1)",
                [old_ts],
            )?;
        }

        assert_eq!(db.rollup_and_prune(30)?, 1);

        let conn = crate::database::lock_conn!(db.conn);
        let row: (i64, i64, i64, i64) = conn.query_row(
            "SELECT input_tokens, cache_read_tokens, cache_creation_tokens,
                    input_token_semantics
             FROM usage_daily_rollups WHERE model = 'gpt-5.5'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        assert_eq!(row, (70, 10, 20, 2));

        Ok(())
    }

    #[test]
    fn test_rollup_preserves_request_model_dimension() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            // 路由接管行：model 是真实上游模型，request_model 是客户端别名。
            // 同 model 下两个不同别名必须各自成行，prune 后映射关系仍可审计。
            for (i, request_model) in [
                ("a", "claude-sonnet-4-6"),
                ("b", "claude-sonnet-4-6"),
                ("c", "claude-haiku-4-5"),
            ] {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'kimi-k2', ?2, 100, 50, '0.01', 100, 200, ?3)",
                    rusqlite::params![format!("takeover-{i}"), request_model, old_ts],
                )?;
            }
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 3);

        let conn = crate::database::lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT request_model, request_count FROM usage_daily_rollups
             WHERE model = 'kimi-k2' ORDER BY request_model",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        assert_eq!(
            rows,
            vec![
                ("claude-haiku-4-5".to_string(), 1),
                ("claude-sonnet-4-6".to_string(), 2),
            ]
        );
        Ok(())
    }

    #[test]
    fn test_rollup_preserves_pricing_model_dimension() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            // request 计价模式下 pricing_model 与 model 分叉，必须各自成行
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES ('pm-a', 'p1', 'claude', 'kimi-k2', 'claude-sonnet-4-6', 'kimi-k2',
                          100, 50, '0.01', 100, 200, ?1)",
                rusqlite::params![old_ts],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES ('pm-b', 'p1', 'claude', 'kimi-k2', 'claude-sonnet-4-6', 'claude-sonnet-4-6',
                          100, 50, '0.30', 100, 200, ?1)",
                rusqlite::params![old_ts],
            )?;
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 2);

        let conn = crate::database::lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT pricing_model, total_cost_usd FROM usage_daily_rollups
             WHERE model = 'kimi-k2' ORDER BY pricing_model",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "claude-sonnet-4-6");
        assert_eq!(rows[1].0, "kimi-k2");
        Ok(())
    }

    #[test]
    fn test_rollup_backfills_costs_before_pruning() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            // >30 天的 0 成本行：pricing_model（gpt-5.5）在 seed 定价表中有价。
            // 剪枝是不可逆的，rollup 必须先回填再汇总，否则按 0 永久入账。
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES ('prune-backfill', 'p1', 'codex', 'gpt-5.5', 'gpt-5.5', 'gpt-5.5',
                          1000000, 0, '0', 100, 200, ?1)",
                rusqlite::params![old_ts],
            )?;
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 1);

        let conn = crate::database::lock_conn!(db.conn);
        let total_cost: f64 = conn.query_row(
            "SELECT CAST(total_cost_usd AS REAL) FROM usage_daily_rollups
             WHERE model = 'gpt-5.5'",
            [],
            |row| row.get(0),
        )?;
        // gpt-5.5 input $5/M × 1M tokens，回填后再汇总
        assert!(
            (total_cost - 5.0).abs() < 1e-6,
            "expected backfilled cost 5.0, got {total_cost}"
        );
        Ok(())
    }

    #[test]
    fn test_rollup_noop_when_no_old_data() -> Result<(), AppError> {
        let db = Database::memory()?;
        assert_eq!(db.rollup_and_prune(30)?, 0);
        Ok(())
    }

    #[test]
    fn test_rollup_merges_with_existing() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            let date_str = Local
                .timestamp_opt(old_ts, 0)
                .single()
                .expect("old timestamp should be a valid local datetime")
                .format("%Y-%m-%d")
                .to_string();
            conn.execute(
                "INSERT INTO usage_daily_rollups
                    (date, app_type, provider_id, model, request_count, success_count,
                     input_tokens, output_tokens, total_cost_usd, avg_latency_ms)
                 VALUES (?1, 'claude', 'p1', 'claude-3', 10, 10, 1000, 500, '0.10', 100)",
                [&date_str],
            )?;
            for i in 0..3 {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'claude-3', 100, 50, '0.01', 200, 200, ?2)",
                    rusqlite::params![format!("merge-{i}"), old_ts + i as i64],
                )?;
            }
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 3);

        let conn = crate::database::lock_conn!(db.conn);
        let (count, input): (i64, i64) = conn.query_row(
            "SELECT request_count, input_tokens FROM usage_daily_rollups
             WHERE app_type = 'claude' AND provider_id = 'p1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(count, 13, "10 existing + 3 new");
        assert_eq!(input, 1300, "1000 existing + 300 new");
        Ok(())
    }
}
