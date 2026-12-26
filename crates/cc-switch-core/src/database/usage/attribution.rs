//! Only session placeholders can borrow a provider for display. Direct imports and
//! OAuth identities already have a canonical provider and must never be overridden.
use super::{
    strip_model_date_suffix, strip_reasoning_effort_suffix, RequestLogDetail,
    SESSION_PROXY_DEDUP_WINDOW_SECONDS,
};
use crate::database::request_traces::AttemptColumns;
use rusqlite::{params, Connection, OptionalExtension};

/// Native AGY reports fresh input. Keep the four counters together and exclude
/// responses with no usable prompt or output from cross-session matching.
pub(crate) fn agy_usage_key(input: u32, output: u32, read: u32, write: u32) -> Option<String> {
    (output > 0 && (input > 0 || read > 0 || write > 0))
        .then(|| format!("{input}:{output}:{read}:{write}"))
}

fn model_key(app: &str, model: &str) -> String {
    let model = model.trim();
    let model = if app == "dsh" {
        model.split_once(':').map_or(model, |(_, rest)| rest)
    } else {
        model
    };
    let mut key = model
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if app == "codex" {
        if let Some(base) = strip_model_date_suffix(&key) {
            // Codex normalizes YYYY-MM-DD and YYYYMMDD, never six-digit versions.
            if key.len() - base.len() >= 9 {
                key = base;
            }
        }
    } else if app == "agy" {
        if let Some((base, level)) = key.rsplit_once('@') {
            if matches!(
                level.trim_start_matches("effort-"),
                "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            ) {
                return base.to_owned();
            }
        }
        if let Some(base) = strip_reasoning_effort_suffix(&key) {
            key = base;
        }
    }
    key
}

/// A conversation may contain both routed and direct turns. Only borrow a name
/// when the usage matches in both directions. Never change billing or grouping.
pub(super) fn provider_name(
    conn: &Connection,
    columns: &AttemptColumns,
    log: &RequestLogDetail,
    session: Option<&str>,
) -> rusqlite::Result<Option<String>> {
    let app = log.app_type.as_str();
    let source = log.data_source.as_deref().unwrap_or_default();
    if !(200..300).contains(&log.status_code)
        || !matches!(
            (app, log.provider_id.as_str(), source),
            ("opencode", "_opencode_session", "opencode_session")
                | ("codex", "_codex_session", "codex_session")
                | ("agy", "_agy_session", "agy_session")
                | ("dsh", "_dsh_session", "dsh_session")
                | ("claude", "_session", "session_log")
        )
        || log.output_tokens == 0
        || (log.input_tokens == 0 && log.cache_read_tokens == 0 && log.cache_creation_tokens == 0)
    {
        return Ok(None);
    }
    let Some(session) = session.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let model = model_key(app, &log.model);
    if model.is_empty() || model == "unknown" {
        return Ok(None);
    }
    let window = SESSION_PROXY_DEDUP_WINDOW_SECONDS;
    let start = log.created_at.saturating_sub(window);
    let end = log.created_at.saturating_add(window);
    let candidate = if app == "agy" {
        // Gateway requests without a native step only have diagnostic rows.
        // Legacy databases cannot establish a match. A known cascade must agree.
        if !columns.usage_key || !columns.session_id {
            return Ok(None);
        }
        let key = agy_usage_key(
            log.input_tokens,
            log.output_tokens,
            log.cache_read_tokens,
            log.cache_creation_tokens,
        );
        let mut stmt = conn.prepare_cached(
            "SELECT provider_id, model, request_model, created_at, session_id IS NULL FROM proxy_attempt_logs
             WHERE app_type='agy' AND usage_key=?1 AND created_at BETWEEN ?2 AND ?3
               AND (session_id IS NULL OR session_id=?4)
               AND outcome='completed' AND status_code BETWEEN 200 AND 299 LIMIT 2",
        )?;
        let mut rows = stmt.query(params![key, start, end, session])?;
        unique_provider(&mut rows, app, &model)?
    } else {
        // A completed attempt without counters is insufficient. Use the retained
        // proxy usage row, including on databases predating attempt.session_id.
        let alternate = match app {
            "codex" => Some(format!("codex_{session}")),
            "dsh" => Some(match session.strip_prefix("session-") {
                Some(id) => id.to_owned(),
                None => format!("session-{session}"),
            }),
            _ => None,
        };
        // Claude/DSH proxy rows with native IDs already replace or deduplicate
        // the corresponding native row. A different native ID wins over counts.
        let mut stmt = conn.prepare_cached(
            "SELECT p.provider_id, p.model, p.request_model, p.created_at, p.session_id IS NULL
             FROM proxy_request_logs p
             WHERE p.app_type=?1 AND COALESCE(p.data_source,'proxy')='proxy'
               AND p.input_tokens=?2 AND p.output_tokens=?3 AND p.cache_read_tokens=?4
               AND p.cache_creation_tokens=?5 AND p.created_at BETWEEN ?6 AND ?7
               AND (p.session_id IN (?8,?9) OR p.session_id IS NULL)
               AND p.status_code BETWEEN 200 AND 299
               AND NOT (p.app_type='dsh' AND ?10 NOT GLOB 'dsh:compaction:?*'
                        AND (p.request_id GLOB 'dsh:*' OR p.request_id GLOB 'session:dsh:*'))
               AND NOT (p.app_type='claude' AND p.request_id GLOB 'session:*')
               AND NOT EXISTS (SELECT 1 FROM proxy_request_traces t
                               WHERE t.request_id=p.request_id AND t.outcome<>'completed')
             LIMIT 2",
        )?;
        let mut rows = stmt.query(params![
            app,
            log.input_tokens,
            log.output_tokens,
            log.cache_read_tokens,
            log.cache_creation_tokens,
            start,
            end,
            session,
            alternate,
            log.request_id
        ])?;
        unique_provider(&mut rows, app, &model)?
    };
    let Some((id, at, unlabelled)) = candidate else {
        return Ok(None);
    };
    // For OpenCode, DSH and Codex use the same native candidates as cross-source dedup.
    // Include retained steps hidden from the list, but exclude known direct cards.
    // Center the reverse window on the candidate, not the native timestamp.
    let ambiguous: bool = conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM proxy_request_logs
         WHERE app_type=?1 AND COALESCE(data_source,'proxy')=?2 AND request_id<>?3
           AND created_at BETWEEN ?4 AND ?5 AND status_code BETWEEN 200 AND 299
           AND input_tokens=?6 AND output_tokens=?7 AND cache_read_tokens=?8 AND cache_creation_tokens=?9
           AND (app_type='agy' OR ((?12 OR session_id=?10) AND provider_id=?11)))",
    )?.query_row(params![app, source, log.request_id, at.saturating_sub(window),
        at.saturating_add(window), log.input_tokens, log.output_tokens,
        log.cache_read_tokens, log.cache_creation_tokens, session, log.provider_id, unlabelled], |r| r.get(0))?;
    if ambiguous {
        return Ok(None);
    }
    let name = conn
        .prepare_cached("SELECT name FROM providers WHERE app_type=?1 AND id=?2")?
        .query_row([app, id.as_str()], |r| r.get::<_, String>(0))
        .optional()?;
    Ok(Some(name.unwrap_or(id)))
}

/// Reject repeated usage even when every candidate used the same provider.
fn unique_provider(
    rows: &mut rusqlite::Rows<'_>,
    app: &str,
    model: &str,
) -> rusqlite::Result<Option<(String, i64, bool)>> {
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let id: String = row.get(0)?;
    let upstream: String = row.get(1)?;
    let requested: Option<String> = row.get(2)?;
    let at: i64 = row.get(3)?;
    let unlabelled: bool = row.get(4)?;
    let matches = |value: &str| {
        let key = model_key(app, value);
        // Do not strip -max from unrelated models or from pricing keys.
        key == model
            || (app == "agy"
                && model.strip_suffix("-max") == Some(key.as_str())
                && value.trim().to_ascii_lowercase().ends_with("@effort-max"))
    };
    if rows.next()?.is_some() || (!matches(&upstream) && !requested.as_deref().is_some_and(matches))
    {
        return Ok(None);
    }
    Ok(Some((id, at, unlabelled)))
}
