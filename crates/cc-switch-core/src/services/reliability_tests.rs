use super::{configuration_plan as plans, diagnostics, recovery};
use crate::database::Database;
use crate::live::engine::DeviceStore;
use crate::mode::operation::failpoint;
use crate::provider::Provider;
use crate::{AppState, AppType};
use serde_json::json;
use serial_test::serial;
use std::{collections::BTreeMap, ffi::OsString, fs, path::Path, sync::Arc};

struct Home {
    directory: tempfile::TempDir,
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl Home {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let saved = ["CC_SWITCH_TEST_HOME", "DSH_HOME"]
            .into_iter()
            .map(|key| (key, std::env::var_os(key)))
            .collect();
        std::env::set_var("CC_SWITCH_TEST_HOME", directory.path());
        std::env::set_var("DSH_HOME", directory.path().join(".dsh"));
        fs::create_dir(directory.path().join(".cc-switch")).unwrap();
        fs::write(directory.path().join(".cc-switch/cc-switch.db"), []).unwrap();
        crate::settings::update_settings(Default::default()).unwrap();
        Self { directory, saved }
    }

    fn state(&self) -> AppState {
        assert!(crate::config::get_app_config_dir().starts_with(self.directory.path()));
        AppState::new(Arc::new(Database::init().unwrap()))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        failpoint::crash_at(None);
        for (key, value) in self.saved.drain(..) {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        let _ = crate::settings::refresh_settings_read_only();
    }
}

fn snapshot(root: &Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

fn provider(state: &AppState, id: &str) -> Provider {
    let provider = Provider::with_id(
        id.into(),
        id.into(),
        json!({"env": {"ANTHROPIC_BASE_URL": "https://provider.example", "ANTHROPIC_AUTH_TOKEN": "secret-fixture-key", "ANTHROPIC_MODEL": id}}),
        None,
    );
    state.db.save_provider(&AppType::Claude, &provider).unwrap();
    provider
}

fn action(id: &str) -> plans::ConfigurationAction {
    plans::ConfigurationAction::Provider {
        app: AppType::Claude,
        provider_id: id.into(),
    }
}

#[test]
#[serial]
fn diagnostic_preserves_corrupt_state_and_dangling_pointer_and_redacts_export() {
    let home = Home::new();
    let state = home.state();
    provider(&state, "kept");
    crate::settings::set_current_provider(&AppType::Claude, Some("deleted")).unwrap();
    fs::write(DeviceStore::for_device().state_path(), b"broken live state").unwrap();
    let config = crate::config::get_claude_settings_path();
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(config, b"{secret-fixture-key").unwrap();
    let before = snapshot(home.directory.path());
    let report = diagnostics::inspect(Some(&state), &AppType::Claude);
    for code in [
        "state.invalid",
        "config.invalid",
        "provider.reference_missing",
    ] {
        assert!(
            report.checks.iter().any(|check| check.code == code),
            "{code}"
        );
    }
    assert_eq!(snapshot(home.directory.path()), before);
    let exported = serde_json::to_string(&report.redacted()).unwrap();
    assert!(!exported.contains("secret-fixture-key"));
    assert!(!exported.contains(home.directory.path().to_str().unwrap()));
    assert!(!exported.contains("deleted"));
}

#[test]
#[serial]
fn diagnostic_accepts_native_dsh_yaml_sequences_and_detects_occupied_port() {
    let home = Home::new();
    let state = home.state();
    for path in crate::dsh_config::target_paths() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"[]\n").unwrap();
    }
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    crate::block_on(async {
        let mut config = state.db.get_global_proxy_config().await.unwrap();
        config.listen_port = occupied.local_addr().unwrap().port();
        state.db.update_global_proxy_config(config).await.unwrap();
    });
    let before = snapshot(home.directory.path());
    let report = diagnostics::inspect(Some(&state), &AppType::Dsh);
    assert!(
        !report
            .checks
            .iter()
            .any(|check| check.code == "config.invalid"),
        "{report:?}"
    );
    assert!(report
        .checks
        .iter()
        .any(|check| check.code == "route.port_occupied"));
    assert_eq!(snapshot(home.directory.path()), before);
}

#[test]
#[serial]
fn preview_rejects_changed_native_files_provider_rows_and_settings_without_writes() {
    let home = Home::new();
    let state = home.state();
    let mut target = provider(&state, "next");
    let native = crate::config::get_claude_settings_path();
    for change in ["native", "provider", "settings"] {
        let plan = plans::preview(&state, action("next")).unwrap();
        match change {
            "native" => {
                fs::create_dir_all(native.parent().unwrap()).unwrap();
                fs::write(&native, b"{\"unowned\":true}").unwrap();
            }
            "provider" => {
                target.name = "updated".into();
                state.db.save_provider(&AppType::Claude, &target).unwrap();
            }
            _ => {
                let mut settings = crate::settings::get_settings();
                settings.claude_config_dir =
                    Some(home.directory.path().join("custom").display().to_string());
                crate::settings::update_settings(settings).unwrap();
            }
        }
        let before = snapshot(home.directory.path());
        let report = crate::block_on(plans::apply(&state, &plan, false));
        assert_eq!(report.status, "conflict", "{change}: {report:?}");
        assert_eq!(snapshot(home.directory.path()), before);
    }
    let plan = plans::preview(&state, action("next")).unwrap();
    let report = crate::block_on(plans::apply(&state, &plan, false));
    assert!(report.succeeded(), "{report:?}");
    assert_eq!(
        crate::mode::current::stored_direct_pointer(&state.db, &AppType::Claude)
            .unwrap()
            .as_deref(),
        Some("next")
    );
    assert!(
        fs::read_to_string(crate::config::get_claude_settings_path())
            .unwrap()
            .contains("secret-fixture-key")
    );
    assert!(report
        .steps
        .iter()
        .any(|step| step.resource == "verification" && step.status == "completed"));
}

#[test]
#[serial]
fn interrupted_provider_apply_is_explicitly_recoverable_and_preserves_external_edit() {
    let home = Home::new();
    let state = home.state();
    provider(&state, "next");
    let plan = plans::preview(&state, action("next")).unwrap();
    let report = crate::block_on(async {
        failpoint::crash_at(Some("published:0"));
        let report = plans::apply(&state, &plan, false).await;
        failpoint::crash_at(None);
        report
    });
    assert_eq!(report.status, "recovery_required", "{report:?}");
    assert!(report.recovery_available);
    assert!(plans::preview(&state, action("next")).is_err());
    let native = crate::config::get_claude_settings_path();
    fs::write(&native, b"{\"external\":true}").unwrap();
    let recovery = plans::preview(
        &state,
        plans::ConfigurationAction::Recover {
            app: AppType::Claude,
        },
    )
    .unwrap();
    let report = crate::block_on(plans::apply(&state, &recovery, false));
    assert_eq!(report.status, "partial", "{report:?}");
    assert!(report.steps.iter().any(|step| step.status == "preserved"));
    assert_eq!(fs::read(&native).unwrap(), b"{\"external\":true}");
    assert!(diagnostics::read_live_state()
        .unwrap()
        .apps
        .get("claude")
        .and_then(|entry| entry.pending.as_ref())
        .is_none());
    assert_eq!(
        crate::mode::current::stored_direct_pointer(&state.db, &AppType::Claude)
            .unwrap()
            .as_deref(),
        Some("next")
    );
}

#[test]
#[serial]
fn mode_round_trip_verifies_listener_and_preserves_unowned_fields() {
    let home = Home::new();
    let state = home.state();
    provider(&state, "next");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    crate::block_on(async {
        let mut proxy = state.db.get_global_proxy_config().await.unwrap();
        proxy.listen_port = port;
        state.db.update_global_proxy_config(proxy).await.unwrap();
        let direct = plans::preview(&state, action("next")).unwrap();
        assert!(plans::apply(&state, &direct, false).await.succeeded());
        let route = plans::preview(
            &state,
            plans::ConfigurationAction::Mode {
                app: AppType::Claude,
                target: plans::TargetMode::Route,
                provider_id: None,
            },
        )
        .unwrap();
        let report = plans::apply(&state, &route, false).await;
        assert!(report.succeeded(), "{report:?}");
        assert!(state.proxy_service.listener_ready().await.unwrap());
        let direct = plans::preview(
            &state,
            plans::ConfigurationAction::Mode {
                app: AppType::Claude,
                target: plans::TargetMode::Direct,
                provider_id: None,
            },
        )
        .unwrap();
        let report = plans::apply(&state, &direct, false).await;
        assert!(report.succeeded(), "{report:?}");
        assert!(!state.proxy_service.is_running().await);
    });
    assert!(
        fs::read_to_string(crate::config::get_claude_settings_path())
            .unwrap()
            .contains("https://provider.example")
    );
}

#[test]
#[serial]
fn backup_preview_restore_keeps_source_and_safety_backup_and_reports_projection_failure() {
    let home = Home::new();
    let state = home.state();
    provider(&state, "original");
    crate::ProviderService::switch(&state, AppType::Claude, "original").unwrap();
    let source = state.db.backup_database_file().unwrap().unwrap();
    let filename = source.file_name().unwrap().to_str().unwrap();
    provider(&state, "newer");
    fs::write(crate::config::get_claude_settings_path(), b"invalid config").unwrap();
    let before = fs::read(&source).unwrap();
    let plan = recovery::preview(&state, filename).unwrap();
    assert_eq!(plan.backup.providers, 1);
    assert!(state
        .db
        .get_provider_by_id("newer", &AppType::Claude)
        .unwrap()
        .is_some());
    let report = recovery::restore(&state, &plan);
    assert_eq!(report.status, "partial", "{report:?}");
    assert!(report
        .steps
        .iter()
        .any(|step| step.resource == "database" && step.status == "completed"));
    assert!(report
        .steps
        .iter()
        .any(|step| step.resource == "client_configuration" && step.status == "failed"));
    assert_eq!(fs::read(&source).unwrap(), before);
    assert!(source
        .parent()
        .unwrap()
        .join(report.safety_backup.unwrap())
        .is_file());
    assert!(state
        .db
        .get_provider_by_id("newer", &AppType::Claude)
        .unwrap()
        .is_none());
    assert!(!recovery::generation().is_empty());
}

#[test]
#[serial]
fn restore_rejects_stale_database_modified_backup_and_future_schema() {
    let home = Home::new();
    let state = home.state();
    provider(&state, "original");
    let source = state.db.backup_database_file().unwrap().unwrap();
    let filename = source.file_name().unwrap().to_str().unwrap();
    let plan = recovery::preview(&state, filename).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(
        recovery::preview(&state, filename).unwrap().revision,
        plan.revision
    );
    provider(&state, "newer");
    assert_eq!(recovery::restore(&state, &plan).status, "conflict");
    let plan = recovery::preview(&state, filename).unwrap();
    let original = fs::read(&source).unwrap();
    fs::write(&source, b"invalid database").unwrap();
    assert!(!recovery::restore(&state, &plan).succeeded());
    assert!(state
        .db
        .get_provider_by_id("newer", &AppType::Claude)
        .unwrap()
        .is_some());
    fs::write(&source, original).unwrap();
    let backup = rusqlite::Connection::open(&source).unwrap();
    backup.pragma_update(None, "user_version", 999).unwrap();
    drop(backup);
    assert!(recovery::preview(&state, filename).is_err());
    assert!(state
        .db
        .get_provider_by_id("newer", &AppType::Claude)
        .unwrap()
        .is_some());
}

#[test]
#[serial]
fn restore_repairs_malformed_current_rows_and_still_rejects_changed_snapshots() {
    let home = Home::new();
    let state = home.state();
    provider(&state, "original");
    let source = state.db.backup_database_file().unwrap().unwrap();
    let filename = source.file_name().unwrap().to_str().unwrap();
    let source_bytes = fs::read(&source).unwrap();
    // Even an unrelated application's broken row must be recoverable.
    state
        .db
        .save_provider(
            &AppType::OpenCode,
            &Provider::with_id("bad".into(), "bad".into(), json!({}), None),
        )
        .unwrap();
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute("UPDATE providers SET settings_config='broken-json'", [])
        .unwrap();
    let plan = recovery::preview(&state, filename).unwrap();
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE providers SET settings_config='different-broken-json' WHERE id='bad'",
            [],
        )
        .unwrap();
    assert_eq!(recovery::restore(&state, &plan).status, "conflict");
    let plan = recovery::preview(&state, filename).unwrap();
    let report = recovery::restore(&state, &plan);
    assert!(report.succeeded(), "{report:?}");
    assert!(state
        .db
        .get_provider_by_id("original", &AppType::Claude)
        .unwrap()
        .is_some());
    assert!(state
        .db
        .get_all_providers(&AppType::OpenCode)
        .unwrap()
        .is_empty());
    assert_eq!(fs::read(&source).unwrap(), source_bytes);
    assert!(source
        .parent()
        .unwrap()
        .join(report.safety_backup.unwrap())
        .is_file());
}

#[test]
#[serial]
fn detached_provider_plan_reports_deferred_until_client_is_attached() {
    let home = Home::new();
    let state = home.state();
    provider(&state, "first");
    provider(&state, "second");
    crate::ProviderService::switch(&state, AppType::Claude, "first").unwrap();
    let native = crate::config::get_claude_settings_path();
    let original = fs::read(&native).unwrap();
    let store = DeviceStore::for_device();
    fs::write(
        store.state_path(),
        json!({"version":1,"apps":{"claude":{
            "mode":"proxy","attached":false,"proxy_route":"first","file_owner":"first"
        }}})
        .to_string(),
    )
    .unwrap();
    let plan = plans::preview(&state, action("second")).unwrap();
    assert!(plan
        .effects
        .iter()
        .any(|effect| effect.text().contains("仅记住")));
    let report = crate::block_on(plans::apply(&state, &plan, true));
    assert_eq!(report.status, "deferred", "{report:?}");
    assert!(!report.succeeded());
    assert!(report
        .steps
        .iter()
        .any(|step| step.resource == "verification" && step.status == "remembered"));
    assert_eq!(fs::read(&native).unwrap(), original);
    let live = diagnostics::read_live_state().unwrap();
    assert_eq!(live.apps["claude"].proxy_route.as_deref(), Some("second"));
    assert!(!live.apps["claude"].attached);
    // A subsequent explicit direct-mode plan applies the saved direct provider.
    let direct = plans::preview(
        &state,
        plans::ConfigurationAction::Mode {
            app: AppType::Claude,
            target: plans::TargetMode::Direct,
            provider_id: None,
        },
    )
    .unwrap();
    assert!(crate::block_on(plans::apply(&state, &direct, true)).succeeded());
    let plan = plans::preview(&state, action("second")).unwrap();
    assert!(crate::block_on(plans::apply(&state, &plan, true)).succeeded());
    assert!(fs::read_to_string(native).unwrap().contains("second"));
}

#[test]
#[serial]
fn reliability_messages_match_the_renderer_contract() {
    let home = Home::new();
    let state = home.state();
    provider(&state, "original");
    crate::ProviderService::switch(&state, AppType::Claude, "original").unwrap();
    fs::write(crate::config::get_claude_settings_path(), b"invalid config").unwrap();
    let report = diagnostics::inspect(Some(&state), &AppType::Claude);
    let invalid = &report
        .checks
        .iter()
        .find(|check| check.code == "config.invalid")
        .unwrap()
        .summary;
    let count = &report
        .checks
        .iter()
        .find(|check| check.code == "provider.configured")
        .unwrap()
        .evidence[0];
    fs::write(
        DeviceStore::for_device().state_path(),
        json!({"version":1,"apps":{"claude":{
            "mode":"proxy","attached":false,"proxy_route":"original","file_owner":"original"
        }}})
        .to_string(),
    )
    .unwrap();
    let plan = plans::preview(&state, action("original")).unwrap();
    let source = state.db.backup_database_file().unwrap().unwrap();
    let restore = recovery::preview(&state, source.file_name().unwrap().to_str().unwrap()).unwrap();
    let actual = json!({"invalid": invalid, "count": count, "field": plan.fields[1], "remember": plan.effects.last().unwrap(), "restore": restore.effects[0]});
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/reliability-messages.json"
    ))
    .unwrap();
    assert_eq!(actual, expected);
    assert!(report
        .redacted()
        .checks
        .iter()
        .all(|check| check.evidence.is_empty()));
}

#[test]
#[serial]
fn diagnostic_detects_agy_proxy_placeholder_without_false_positive_mismatch() {
    let home = Home::new();
    let state = home.state();
    let mut gateway = Provider::with_id(
        "agy-gw".into(),
        "AGY Gateway".into(),
        json!({
            "env": {
                "GEMINI_API_KEY": "sk-real-agy-key",
                "GOOGLE_GEMINI_BASE_URL": "https://relay.example.com"
            },
            "gateway": {
                "wireProtocol": "genai",
                "models": ["gemini-3.8-flash"]
            }
        }),
        None,
    );
    gateway.category = Some("third_party".into());
    crate::ProviderService::add(&state, AppType::Agy, gateway, false).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    crate::block_on(async {
        let mut proxy = state.db.get_global_proxy_config().await.unwrap();
        proxy.listen_port = port;
        state.db.update_global_proxy_config(proxy).await.unwrap();
        let provider = plans::preview(
            &state,
            plans::ConfigurationAction::Provider {
                app: AppType::Agy,
                provider_id: "agy-gw".into(),
            },
        )
        .unwrap();
        assert_eq!(provider.fields.len(), 2);
        assert!(!serde_json::to_string(&provider)
            .unwrap()
            .contains("sk-real-agy-key"));
        assert!(plans::apply(&state, &provider, false).await.succeeded());

        // Enter proxy mode for AGY -> writes PROXY_MANAGED contract to config.json.
        let mode_plan = plans::preview(
            &state,
            plans::ConfigurationAction::Mode {
                app: AppType::Agy,
                target: plans::TargetMode::Route,
                provider_id: Some("agy-gw".into()),
            },
        )
        .unwrap();
        let applied = plans::apply(&state, &mode_plan, false).await;
        assert!(applied.succeeded(), "{applied:?}");
        assert!(state
            .proxy_service
            .live_has_proxy_placeholder(&AppType::Agy));
        let report = diagnostics::inspect(Some(&state), &AppType::Agy);
        assert!(
            !report
                .checks
                .iter()
                .any(|c| c.code == "config.mode_mismatch"),
            "attached AGY proxy mode must not emit config.mode_mismatch: {report:?}"
        );

        // Switch back to direct mode, then leave stale PROXY_MANAGED in config.json -> must flag mismatch.
        let direct_plan = plans::preview(
            &state,
            plans::ConfigurationAction::Mode {
                app: AppType::Agy,
                target: plans::TargetMode::Direct,
                provider_id: None,
            },
        )
        .unwrap();
        assert!(plans::apply(&state, &direct_plan, false).await.succeeded());
        assert!(!state.proxy_service.is_running().await);
    });
    let cfg_path = crate::agy_config::gateway_config_path();
    fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    fs::write(
        &cfg_path,
        json!({"gateway": {"enabled": true, "apiKey": "PROXY_MANAGED"}}).to_string(),
    )
    .unwrap();
    let report_stale = diagnostics::inspect(Some(&state), &AppType::Agy);
    assert!(
        report_stale
            .checks
            .iter()
            .any(|c| c.code == "config.mode_mismatch"),
        "stale PROXY_MANAGED in direct mode must emit config.mode_mismatch: {report_stale:?}"
    );
}
