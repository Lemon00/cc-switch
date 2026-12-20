use cc_switch_core::database::usage::LogFilters;
use cc_switch_core::database::Database;
use cc_switch_core::provider::{UniversalProviderApps, UniversalProviderModels};
use cc_switch_core::services::profile::{ProfilePayload, ProfileScope};
use rusqlite::{params, Connection};
use serde_json::json;

#[test]
fn retired_fields_are_not_serialized_or_activated() {
    let apps: UniversalProviderApps = serde_json::from_value(json!({
        "claude": true, "codex": true, "gemini": true
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(apps).unwrap(),
        json!({"claude": true, "codex": true})
    );
    let models: UniversalProviderModels = serde_json::from_value(json!({
        "claude": {"model": "claude-sonnet"}, "gemini": {"model": "retired"}
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(models).unwrap(),
        json!({"claude": {"model": "claude-sonnet"}})
    );
    let payload: ProfilePayload = serde_json::from_value(json!({
        "providers": {"claude-desktop": "old-provider"}
    }))
    .unwrap();
    for scope in ProfileScope::ALL {
        assert!(!payload.scope_captured(scope));
    }
    assert!(serde_json::to_value(payload).unwrap()["providers"]
        .get("claude-desktop")
        .is_none());
}

#[test]
fn database_excludes_retired_clients_without_deleting_archived_rows() {
    let database = Database::memory().unwrap();
    let exported = database.export_sql_string().unwrap();
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(&exported).unwrap();
    let mut query = connection
        .prepare("SELECT app_type FROM proxy_config ORDER BY app_type")
        .unwrap();
    let proxy_apps = query
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(proxy_apps, ["agy", "claude", "codex", "dsh", "opencode"]);
    for table in ["mcp_servers", "skills"] {
        let mut query = connection.prepare(&format!(
            "SELECT name FROM pragma_table_info('{table}') WHERE name LIKE 'enabled_%' ORDER BY name"
        )).unwrap();
        let flags = query
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            flags,
            [
                "enabled_agy",
                "enabled_claude",
                "enabled_codex",
                "enabled_dsh",
                "enabled_opencode"
            ]
        );
    }
    let directory = tempfile::tempdir().unwrap();
    let previous = std::env::var_os("CC_SWITCH_TEST_HOME");
    std::env::set_var("CC_SWITCH_TEST_HOME", directory.path());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut fixture = exported;
        for app in [
            "claude",
            "codex",
            "opencode",
            "dsh",
            "agy",
            "gemini",
            "claude-desktop",
            "pi",
        ] {
            fixture.push_str(&format!(
                "\nINSERT INTO proxy_request_logs (request_id, provider_id, app_type, model, input_tokens, output_tokens, total_cost_usd, latency_ms, status_code, created_at, session_id, data_source) VALUES ('{app}', 'provider', '{app}', 'test-model', 10, 5, '1', 100, 200, 1700000000, 'session-a', 'session_log');"
            ));
            fixture.push_str(&format!(
                "\nINSERT INTO usage_daily_rollups (date, app_type, provider_id, model, request_count, success_count, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms) VALUES ('2023-11-13', '{app}', 'provider', 'test-model', 1, 1, 10, 5, 0, 0, '1', 100);"
            ));
        }
        database.import_sql_string(&fixture).unwrap();
        let summary = database
            .get_usage_summary(None, None, None, None, None)
            .unwrap();
        assert_eq!(summary.total_requests, 10);
        assert_eq!(summary.total_cost, "10.000000");
        let by_app = database
            .get_usage_summary_by_app(None, None, None, None)
            .unwrap();
        assert_eq!(by_app.len(), 5);
        assert!(by_app.iter().all(|entry| entry.summary.total_requests == 2));
        let logs = database
            .get_request_logs(&LogFilters::default(), 0, 100)
            .unwrap();
        assert_eq!(logs.total, 5);
        assert_eq!(logs.data.len(), 5);
        assert!(logs
            .data
            .iter()
            .all(|row| by_app.iter().any(|entry| entry.app_type == row.app_type)));
        assert_eq!(
            database
                .get_provider_stats(None, None, None, None, None)
                .unwrap()
                .len(),
            5
        );
        let sources =
            cc_switch_core::services::session_usage::get_data_source_breakdown(&database).unwrap();
        assert_eq!(
            sources
                .iter()
                .map(|source| source.request_count)
                .sum::<u32>(),
            5
        );
        for retired in ["gemini", "claude-desktop", "pi"] {
            assert_eq!(
                database
                    .get_request_logs(
                        &LogFilters {
                            app_type: Some(retired.to_string()),
                            ..Default::default()
                        },
                        0,
                        100,
                    )
                    .unwrap()
                    .total,
                0
            );
            assert_eq!(
                database
                    .get_usage_summary(None, None, Some(retired), None, None)
                    .unwrap()
                    .total_requests,
                0
            );
            assert_eq!(
                database
                    .get_session_usage_summary(retired, "session-a")
                    .unwrap()
                    .total_requests,
                0
            );
            assert!(database.get_request_detail(retired).unwrap().is_none());
            assert!(database
                .get_first_usage_date(Some(retired), None, None)
                .unwrap()
                .is_none());
        }
        assert_eq!(
            database
                .get_session_usage_summary("claude", "session-a")
                .unwrap()
                .total_requests,
            1
        );
        assert!(database.get_request_detail("claude").unwrap().is_some());
        let archived = Connection::open_in_memory().unwrap();
        archived
            .execute_batch(&database.export_sql_string().unwrap())
            .unwrap();
        let count: i64 = archived
            .query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE app_type = ?1",
                params!["claude-desktop"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }));
    match previous {
        Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
        None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
    }
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}

#[test]
fn migrations_do_not_reintroduce_retired_client_columns() {
    let exported = Database::memory().unwrap().export_sql_string().unwrap();
    for version in [0, 1, 2, 3, 9, 13, 14, 18, 19, 20, 21, 22, 23, 24, 25] {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(&exported).unwrap();
        connection
            .pragma_update(None, "user_version", version)
            .unwrap();
        Database::apply_schema_migrations_on_conn(&connection).unwrap();
        for table in ["mcp_servers", "skills"] {
            let count: i64 = connection.query_row(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name LIKE 'enabled_%' AND name NOT IN ('enabled_agy', 'enabled_claude', 'enabled_codex', 'enabled_dsh', 'enabled_opencode')"
            ), [], |row| row.get(0)).unwrap();
            assert_eq!(
                count, 0,
                "migration from {version} introduced a retired flag in {table}"
            );
        }
    }
}
