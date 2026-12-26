use super::{import_opencode_providers_from_live, ProviderService};
use crate::app_config::AppType;
use crate::database::Database;
use crate::opencode_config;
use crate::provider::Provider;
use crate::settings::{get_settings, update_settings, AppSettings};
use crate::store::AppState;
use serde_json::json;
use serial_test::serial;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

struct Fixture {
    previous_settings: AppSettings,
    previous_env: Vec<(&'static str, Option<OsString>)>,
    config_path: PathBuf,
    state: AppState,
    _dir: tempfile::TempDir,
}

#[test]
#[serial]
fn batch_sync_reports_invalid_provider_while_writing_valid_provider() {
    let fixture = Fixture::new();
    for (id, config) in [
        (
            "valid",
            json!({"package":"@opencode/ai/providers/openai-compatible", "models":{"test-model":{"modelID":"test-model","name":"Test"}}, "settings":{"baseURL":"https://example.com/v1","apiKey":"test"}}),
        ),
        ("invalid", json!({"settings":{"apiKey":"test"}})),
    ] {
        fixture
            .state
            .db
            .save_provider(
                &AppType::OpenCode,
                &Provider::with_id(id.into(), id.into(), config, None),
            )
            .unwrap();
    }
    let error =
        super::live::sync_additive_app_to_live(&fixture.state, &AppType::OpenCode).unwrap_err();
    assert!(error.to_string().contains("invalid"));
    assert!(opencode_config::get_providers()
        .unwrap()
        .contains_key("valid"));
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let previous_env = ["CC_SWITCH_TEST_HOME", "OPENCODE_DB"]
            .into_iter()
            .map(|key| (key, std::env::var_os(key)))
            .collect();
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());
        std::env::set_var("OPENCODE_DB", dir.path().join("opencode.db"));
        let previous_settings = get_settings();
        let config_dir = dir.path().join("opencode");
        fs::create_dir_all(&config_dir).unwrap();
        update_settings(AppSettings {
            opencode_config_dir: Some(config_dir.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .unwrap();
        Self {
            previous_settings,
            previous_env,
            config_path: config_dir.join("opencode.json"),
            state: AppState::new(Arc::new(Database::memory().unwrap())),
            _dir: dir,
        }
    }

    fn imported(&self) -> Provider {
        self.state
            .db
            .get_provider_by_id("opencode-go", &AppType::OpenCode)
            .unwrap()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Restore the cached settings while writes still target the temporary home.
        update_settings(self.previous_settings.clone()).unwrap();
        for (key, value) in &self.previous_env {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

const KEY_ONLY_CONFIG: &str = r#"{
  // Keep this comment and the user's formatting during import.
  "providers": {"opencode-go": {"settings": {"apiKey": "{env:OPENCODE_API_KEY}"}}}
}"#;

#[test]
#[serial]
fn legacy_v1_providers_are_ignored_on_import_and_rejected_on_add() {
    let fixture = Fixture::new();
    let legacy_file = json!({
        "provider": {
            "legacy": {
                "npm": "@ai-sdk/openai-compatible",
                "options": {"baseURL": "https://legacy.example/v1", "apiKey": "old"},
                "models": {"legacy-model": {"name": "Legacy model"}}
            }
        }
    });
    let original = legacy_file.to_string();
    fs::write(&fixture.config_path, &original).unwrap();

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), original);
    assert!(fixture
        .state
        .db
        .get_provider_by_id("legacy", &AppType::OpenCode)
        .unwrap()
        .is_none());

    let wrapped = Provider::with_id(
        "wrapped-v1".into(),
        "Wrapped V1".into(),
        legacy_file.clone(),
        None,
    );
    assert!(ProviderService::add(&fixture.state, AppType::OpenCode, wrapped, false).is_err());

    let flat = Provider::with_id(
        "flat-v1".into(),
        "Flat V1".into(),
        legacy_file["provider"]["legacy"].clone(),
        None,
    );
    assert!(ProviderService::add(&fixture.state, AppType::OpenCode, flat, false).is_err());
}

#[test]
#[serial]
fn opencode_builtin_import_is_read_only_and_existing_override_is_editable() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    let original_permissions = fs::metadata(&fixture.config_path).unwrap().permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&fixture.config_path, read_only).unwrap();

    let imported = import_opencode_providers_from_live(&fixture.state);
    fs::set_permissions(&fixture.config_path, original_permissions).unwrap();
    assert_eq!(imported.unwrap(), 1);
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    assert_eq!(
        fs::read_to_string(&fixture.config_path).unwrap(),
        KEY_ONLY_CONFIG
    );

    let mut provider = fixture.imported();
    assert!(provider.settings_config.get("package").is_none());
    assert!(provider.settings_config["settings"]
        .get("baseURL")
        .is_none());
    provider.settings_config["settings"]["apiKey"] = json!("edited-test-key");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, provider).unwrap();
    let saved = opencode_config::get_providers().unwrap();
    assert_eq!(
        saved["opencode-go"]["settings"]["apiKey"],
        "edited-test-key"
    );
    assert!(saved["opencode-go"].get("package").is_none());
    assert!(saved["opencode-go"]["settings"].get("baseURL").is_none());
}

#[test]
#[serial]
fn opencode_builtin_partial_model_override_can_omit_display_name() {
    let fixture = Fixture::new();
    opencode_config::set_provider(
        "opencode-go",
        json!({"models": {"glm-5": {"modelID":"glm-5", "limit": {"context": 100000, "output": 10000}}}}),
    )
    .unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let mut provider = fixture.imported();
    assert!(provider.settings_config["models"]["glm-5"]
        .get("name")
        .is_none());
    provider.settings_config["settings"]["apiKey"] = json!("edited-test-key");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, provider).unwrap();
    let saved = opencode_config::get_providers().unwrap();
    assert!(saved["opencode-go"]["models"]["glm-5"]
        .get("name")
        .is_none());
    assert_eq!(
        saved["opencode-go"]["models"]["glm-5"]["limit"]["context"],
        100000
    );
}

#[test]
#[serial]
fn opencode_builtin_incomplete_copies_cannot_be_added_to_live() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    for (index, config) in [
        json!({"settings": {"apiKey": "test-key"}}),
        json!({"package": "@ai-sdk/openai-compatible", "models": {}}),
        json!({"models": {"glm-5": {"modelID":"glm-5", "name": "GLM 5"}}}),
        json!({"package": "  ", "models": {"glm-5": {"modelID":"glm-5", "name": "GLM 5"}}}),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("opencode-go-copy-{index}");
        let provider = Provider::with_id(id.clone(), id.clone(), config, None);
        ProviderService::add(&fixture.state, AppType::OpenCode, provider, false).unwrap();
        let error = ProviderService::switch(&fixture.state, AppType::OpenCode, &id).unwrap_err();
        assert!(error.to_string().contains("package"));
        assert_eq!(
            fs::read_to_string(&fixture.config_path).unwrap(),
            KEY_ONLY_CONFIG
        );
        let saved = fixture
            .state
            .db
            .get_provider_by_id(&id, &AppType::OpenCode)
            .unwrap()
            .unwrap();
        assert_eq!(saved.meta.unwrap().live_config_managed, Some(false));
    }

    let complete = Provider::with_id(
        "custom-copy".into(),
        "Complete copy".into(),
        json!({"package": "@ai-sdk/openai-compatible", "models": {"glm-5": {"modelID":"glm-5", "name": "GLM 5"}}}),
        None,
    );
    ProviderService::add(&fixture.state, AppType::OpenCode, complete, false).unwrap();
    ProviderService::switch(&fixture.state, AppType::OpenCode, "custom-copy").unwrap();
    assert!(opencode_config::get_providers()
        .unwrap()
        .contains_key("custom-copy"));
}

#[test]
#[serial]
fn additive_add_rolls_back_row_when_live_config_cannot_be_parsed() {
    let fixture = Fixture::new();
    let broken = "{ \"provider\": ";
    fs::write(&fixture.config_path, broken).unwrap();
    let provider = Provider::with_id(
        "custom-new".into(),
        "New provider".into(),
        json!({"package": "@ai-sdk/openai-compatible", "models": {"glm-5": {"modelID":"glm-5", "name": "GLM 5"}}}),
        None,
    );

    ProviderService::add(&fixture.state, AppType::OpenCode, provider, true).unwrap_err();

    assert!(fixture
        .state
        .db
        .get_provider_by_id("custom-new", &AppType::OpenCode)
        .unwrap()
        .is_none());
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), broken);
}

#[test]
#[serial]
fn opencode_builtin_removed_override_cannot_reuse_live_membership() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    import_opencode_providers_from_live(&fixture.state).unwrap();
    opencode_config::remove_provider("opencode-go").unwrap();
    let previous = fs::read(&fixture.config_path).unwrap();
    let error =
        ProviderService::switch(&fixture.state, AppType::OpenCode, "opencode-go").unwrap_err();
    assert!(error.to_string().contains("package"));
    assert_eq!(fs::read(&fixture.config_path).unwrap(), previous);
}

#[test]
#[serial]
fn opencode_builtin_credential_only_import_does_not_create_config() {
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE credential (id TEXT, integration_id TEXT, label TEXT, value TEXT,
            connector_id TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go', 'opencode-go', 'default',
            '{\"type\":\"key\",\"key\":\"credential-test-key\"}', NULL, 1, 1);",
    )
    .unwrap();
    drop(db);
    let original_db = fs::read(&db_path).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    assert!(!fixture.config_path.exists());
    assert!(fixture
        .state
        .db
        .get_all_providers(&AppType::OpenCode)
        .unwrap()
        .is_empty());
    assert_eq!(fs::read(&db_path).unwrap(), original_db);
}

#[cfg(unix)]
#[test]
#[serial]
fn opencode_builtin_import_preserves_symlink() {
    let fixture = Fixture::new();
    let target = fixture.config_path.with_file_name("dotfiles.json");
    fs::write(&target, KEY_ONLY_CONFIG).unwrap();
    std::os::unix::fs::symlink(&target, &fixture.config_path).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert!(fs::symlink_metadata(&fixture.config_path)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_to_string(target).unwrap(), KEY_ONLY_CONFIG);
}

#[test]
#[serial]
fn opencode_jsonc_provider_and_mcp_workflows_preserve_comments() {
    let fixture = Fixture::new();
    let path = fixture.config_path.with_extension("jsonc");
    let other = r#"{"providers":{"ignored":{"settings":{"apiKey":"json-only"}}},"mcp":{"ignored":{"type":"local","command":["ignored"]}}}"#;
    fs::write(&fixture.config_path, other).unwrap();
    let source = r#"{
  /* 用户配置 */
  "model": "keep-this", // 默认模型
  "providers": {"opencode-go": {"settings": {"apiKey": "old"}}},
  "mcp": {"existing": {"type": "local", "command": ["npx", "old"], "enabled": true}},
}"#;
    fs::write(&path, source).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    let mut provider = fixture.imported();
    provider.settings_config["settings"]["apiKey"] = json!("updated");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, provider).unwrap();
    let added = Provider::with_id(
        "custom".into(),
        "Custom".into(),
        json!({
            "package":"@opencode/ai/providers/openai-compatible", "models":{"test":{"name":"Test"}}
        }),
        None,
    );
    ProviderService::add(&fixture.state, AppType::OpenCode, added, false).unwrap();
    ProviderService::switch(&fixture.state, AppType::OpenCode, "custom").unwrap();
    assert!(opencode_config::get_providers()
        .unwrap()
        .contains_key("custom"));
    assert_eq!(
        opencode_config::get_providers().unwrap()["opencode-go"]["settings"]["apiKey"],
        "updated"
    );
    ProviderService::remove_from_live_config(&fixture.state, AppType::OpenCode, "custom").unwrap();
    ProviderService::delete(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();
    assert!(opencode_config::get_providers().unwrap().is_empty());

    let mut config = crate::app_config::MultiAppConfig::default();
    let before_import = fs::read(&path).unwrap();
    assert_eq!(crate::mcp::import_from_opencode(&mut config).unwrap(), 1);
    assert_eq!(fs::read(&path).unwrap(), before_import);
    assert_eq!(
        config.mcp.servers.as_ref().unwrap()["existing"].server["command"],
        "npx"
    );
    for (id, spec) in [
        ("existing", json!({"command":"npx","args":["updated"]})),
        (
            "added",
            json!({"type":"http","url":"https://example.com/mcp"}),
        ),
    ] {
        crate::mcp::sync_single_server_to_opencode(id, &spec).unwrap();
    }
    let servers = opencode_config::get_mcp_servers().unwrap();
    assert_eq!(servers["existing"]["command"], json!(["npx", "updated"]));
    assert_eq!(servers["added"]["type"], "remote");
    for id in ["existing", "added"] {
        crate::mcp::remove_server_from_opencode(id).unwrap();
    }
    assert!(opencode_config::get_mcp_servers().unwrap().is_empty());
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.contains("/* 用户配置 */"));
    assert!(saved.contains("\"model\": \"keep-this\", // 默认模型"));
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), other);
}

#[test]
#[serial]
fn opencode_jsonc_omo_registration_removal_and_failure_rollback() {
    use crate::services::omo::{OmoService, STANDARD};
    let fixture = Fixture::new();
    let path = fixture.config_path.with_extension("jsonc");
    let other = "{\"plugin\":[\"ignored\"]}";
    fs::write(&fixture.config_path, other).unwrap();
    let source = "{/* OpenCode 注释 */\"model\":\"keep\",\"plugin\":[\"unrelated\"]}";
    fs::write(&path, source).unwrap();
    let unified = fixture._dir.path().join(".omo/omo.jsonc");
    fs::create_dir_all(unified.parent().unwrap()).unwrap();
    let original_omo = "{/* OMO 注释 */\"[codex]\":{\"agents\":{}},\"_migrations\":[\"keep\"]}";
    fs::write(&unified, original_omo).unwrap();
    OmoService::write_config_to_file(&fixture.state, &STANDARD).unwrap();
    assert_eq!(
        opencode_config::read_opencode_config().unwrap()["plugin"],
        json!(["unrelated", "oh-my-openagent@latest"])
    );
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains("/* OpenCode 注释 */"));
    assert!(fs::read_to_string(&unified)
        .unwrap()
        .contains("/* OMO 注释 */"));
    OmoService::delete_config_file(&STANDARD).unwrap();
    assert_eq!(
        opencode_config::read_opencode_config().unwrap()["plugin"],
        json!(["unrelated"])
    );
    let omo: serde_json::Value = json5::from_str(&fs::read_to_string(&unified).unwrap()).unwrap();
    assert!(omo.get("[opencode]").is_none());
    assert_eq!(omo["_migrations"], json!(["keep"]));

    // Plugin sync failure must restore the exact OMO bytes for both enable and disable.
    for original in [
        original_omo,
        "{/*keep*/\"[opencode]\":{\"agents\":{\"old\":{}}},\"[codex]\":{}}",
    ] {
        fs::write(&unified, original).unwrap();
        fs::write(&path, "{broken").unwrap();
        assert!(OmoService::write_config_to_file(&fixture.state, &STANDARD).is_err());
        assert_eq!(fs::read_to_string(&unified).unwrap(), original);
        assert!(OmoService::delete_config_file(&STANDARD).is_err());
        assert_eq!(fs::read_to_string(&unified).unwrap(), original);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
    }
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), other);
}

#[test]
#[serial]
fn omo_remove_keeps_current_marker_when_native_cleanup_fails() {
    let fixture = Fixture::new();
    let mut provider = Provider::with_id(
        "omo-active".into(),
        "OMO".into(),
        json!({"agents": {}}),
        None,
    );
    provider.category = Some("omo".into());
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &provider)
        .unwrap();
    fixture
        .state
        .db
        .set_omo_provider_current(&AppType::OpenCode, &provider.id, "omo")
        .unwrap();
    fs::write(&fixture.config_path, "{broken").unwrap();
    assert!(ProviderService::remove_from_live_config(
        &fixture.state,
        AppType::OpenCode,
        &provider.id
    )
    .is_err());
    assert!(fixture
        .state
        .db
        .is_omo_provider_current(&AppType::OpenCode, &provider.id, "omo")
        .unwrap());
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), "{broken");
}

#[test]
#[serial]
fn omo_import_failure_keeps_previous_selection_and_removes_new_card() {
    use crate::services::omo::{OmoService, STANDARD};
    let fixture = Fixture::new();
    let mut provider = Provider::with_id(
        "omo-previous".into(),
        "Previous".into(),
        json!({"agents": {}}),
        None,
    );
    provider.category = Some("omo".into());
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &provider)
        .unwrap();
    fixture
        .state
        .db
        .set_omo_provider_current(&AppType::OpenCode, &provider.id, "omo")
        .unwrap();
    let original_ids = fixture
        .state
        .db
        .get_provider_ids(&AppType::OpenCode)
        .unwrap();
    let unified = fixture._dir.path().join(".omo/omo.jsonc");
    fs::create_dir_all(unified.parent().unwrap()).unwrap();
    let contents = "{\"[opencode]\":{\"agents\":{}}}";
    fs::write(&unified, contents).unwrap();
    fs::write(&fixture.config_path, "{broken").unwrap();
    assert!(OmoService::import_from_local(&fixture.state, &STANDARD).is_err());
    assert_eq!(
        fixture
            .state
            .db
            .get_provider_ids(&AppType::OpenCode)
            .unwrap(),
        original_ids
    );
    assert!(fixture
        .state
        .db
        .is_omo_provider_current(&AppType::OpenCode, &provider.id, "omo")
        .unwrap());
    assert_eq!(fs::read_to_string(&unified).unwrap(), contents);
}

#[test]
#[serial]
fn opencode_duplicate_add_cannot_replace_existing_card_or_native_configuration() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    import_opencode_providers_from_live(&fixture.state).unwrap();
    let mut duplicate = fixture.imported();
    duplicate.name = "Replacement".into();
    duplicate.settings_config["settings"]["apiKey"] = json!("replacement");
    assert!(ProviderService::add(&fixture.state, AppType::OpenCode, duplicate, true).is_err());
    assert_ne!(fixture.imported().name, "Replacement");
    assert_eq!(
        fs::read_to_string(&fixture.config_path).unwrap(),
        KEY_ONLY_CONFIG
    );
}

fn chat_card(id: &str) -> Provider {
    Provider::with_id(
        id.into(),
        id.into(),
        json!({"package":"aisdk:@ai-sdk/openai-compatible","settings":{"baseURL":"https://relay.example/v1"},"models":{"m":{}}}),
        None,
    )
}

fn routed_fixture() -> Fixture {
    use crate::{live::engine::DeviceStore, mode::state};
    let fx = Fixture::new();
    for id in ["a", "b"] {
        fx.state
            .db
            .save_provider(&AppType::OpenCode, &chat_card(id))
            .unwrap();
    }
    state::update(&DeviceStore::for_device(), |live| {
        let app = live.apps.entry("opencode".into()).or_default();
        app.mode = Some(state::Mode::Proxy);
        app.attached = true;
        app.proxy_route = Some("a".into());
        app.stack.enabled = true;
        for id in ["a", "b"] {
            app.stack.members.push(id.into());
            app.stack.keys.insert(id.into(), id.into());
        }
    })
    .unwrap();
    fx
}

#[test]
#[serial]
fn routed_cards_cannot_be_orphaned_or_changed_to_a_different_protocol() {
    let fx = routed_fixture();
    let app = AppType::OpenCode;
    for id in ["a", "b"] {
        assert!(ProviderService::delete(&fx.state, app.clone(), id).is_err());
        assert!(
            ProviderService::update(&fx.state, app.clone(), Some(id), chat_card("new")).is_err()
        );
        let mut incompatible = chat_card(id);
        incompatible.settings_config["package"] = json!("@ai-sdk/anthropic");
        assert!(ProviderService::update(&fx.state, app.clone(), Some(id), incompatible).is_err());
        let stored = fx.state.db.get_provider_by_id(id, &app).unwrap().unwrap();
        assert_eq!(stored.settings_config, chat_card(id).settings_config);
    }
    assert!(!fx.state.db.provider_exists("new", &app).unwrap());
}

#[test]
#[serial]
fn edited_db_only_member_refreshes_the_managed_catalog_without_adding_a_direct_card() {
    let fx = routed_fixture();
    fs::write(&fx.config_path, "{}").unwrap();
    for id in ["b", "a"] {
        let mut p = chat_card(id);
        let model = format!("new-{id}");
        p.settings_config["models"] = json!({(model.clone()):{}});
        ProviderService::update(&fx.state, AppType::OpenCode, None, p).unwrap();
        let live = opencode_config::read_opencode_config().unwrap();
        assert!(
            live["providers"]["cc-switch"]["models"][format!("{id}/{model}")].is_object(),
            "{live}"
        );
        assert!(live["providers"].get(id).is_none());
    }
}

#[test]
#[serial]
fn catalog_conflict_rolls_back_native_and_database_changes() {
    let fx = routed_fixture();
    let config = json!({"providers":{"cc-switch":{"name":"User provider"},"b":chat_card("b").settings_config}});
    fs::write(&fx.config_path, config.to_string()).unwrap();
    let mut edited = chat_card("b");
    edited.settings_config["models"] = json!({"new":{}});
    assert!(ProviderService::update(&fx.state, AppType::OpenCode, None, edited).is_err());
    assert_eq!(
        fx.state
            .db
            .get_provider_by_id("b", &AppType::OpenCode)
            .unwrap()
            .unwrap()
            .settings_config,
        chat_card("b").settings_config
    );
    assert_eq!(opencode_config::read_opencode_config().unwrap(), config);
}

#[test]
#[serial]
fn rename_normalizes_packages_validates_fragments_and_preserves_original_on_failure() {
    let fx = Fixture::new();
    let db = &fx.state.db;
    let app = AppType::OpenCode;
    db.save_provider(&app, &chat_card("a")).unwrap();
    let mut p = chat_card("b");
    p.settings_config = json!({"providers":{"b":{"models":{"m":null}}}});
    assert!(db.replace_provider_id(&app, "a", &p).is_err());
    assert!(db.provider_exists("a", &app).unwrap());
    p.settings_config = json!({"providers":{"b":{"package":"@ai-sdk/openai-compatible","settings":{"baseURL":"https://relay.example/v1"},"models":{"m":{"package":"@ai-sdk/openai-compatible"}}}}});
    ProviderService::update(&fx.state, app.clone(), Some("a"), p).unwrap();
    let stored = db.get_provider_by_id("b", &app).unwrap().unwrap();
    crate::mode::opencode::validate_provider(&stored).unwrap();
    assert!(stored.settings_config.get("providers").is_none());
}

#[test]
#[serial]
fn additive_sync_skips_omo_and_slim_cards_without_live_flags() {
    let fx = Fixture::new();
    let app = AppType::OpenCode;
    for category in ["omo", "omo-slim"] {
        let mut p = Provider::with_id(category.into(), category.into(), json!({"agents":{}}), None);
        p.category = Some(category.into());
        fx.state.db.save_provider(&app, &p).unwrap();
    }
    fx.state
        .db
        .save_provider(&app, &chat_card("valid"))
        .unwrap();
    super::live::sync_additive_app_to_live(&fx.state, &app).unwrap();
    let providers = opencode_config::get_providers().unwrap();
    assert!(providers.contains_key("valid"));
    assert_eq!(providers.len(), 1);
}

#[test]
#[serial]
fn pre_publish_pending_failure_rolls_back_db_and_native_and_settle_stays_consistent() {
    use crate::mode::operation::failpoint;
    let fx = routed_fixture();
    let config = json!({"providers":{"b":chat_card("b").settings_config}});
    fs::write(&fx.config_path, config.to_string()).unwrap();

    let mut edited = chat_card("b");
    edited.settings_config["models"] = json!({"new":{}});
    failpoint::crash_at(Some("pending"));
    let err = ProviderService::update(&fx.state, AppType::OpenCode, None, edited);
    failpoint::crash_at(None);
    assert!(err.is_err());

    assert_eq!(
        fx.state
            .db
            .get_provider_by_id("b", &AppType::OpenCode)
            .unwrap()
            .unwrap()
            .settings_config,
        chat_card("b").settings_config
    );
    assert_eq!(opencode_config::read_opencode_config().unwrap(), config);

    crate::mode::operation::settle(&fx.state.db, AppType::OpenCode.as_str()).unwrap();
    assert_eq!(
        crate::mode::operation::pending_published(
            &crate::live::engine::DeviceStore::for_device(),
            AppType::OpenCode.as_str(),
        )
        .unwrap(),
        None
    );
    assert_eq!(opencode_config::read_opencode_config().unwrap(), config);
}

#[test]
#[serial]
fn native_import_refreshes_routed_catalog_and_rejects_protocol_change() {
    let fx = routed_fixture();
    let app = AppType::OpenCode;
    let mut updated_b = chat_card("b");
    updated_b.settings_config["models"] = json!({"n":{}});
    fs::write(
        &fx.config_path,
        json!({"providers":{"b":updated_b.settings_config}}).to_string(),
    )
    .unwrap();
    assert_eq!(import_opencode_providers_from_live(&fx.state).unwrap(), 1);
    let live = opencode_config::read_opencode_config().unwrap();
    assert!(
        live["providers"]["cc-switch"]["models"]["b/n"].is_object(),
        "{live}"
    );
    assert!(
        live["providers"]["cc-switch"]["models"]
            .get("b/m")
            .is_none(),
        "{live}"
    );

    let mut incompatible = updated_b.clone();
    incompatible.settings_config["package"] = json!("@ai-sdk/anthropic");
    opencode_config::set_provider("b", incompatible.settings_config).unwrap();
    assert!(import_opencode_providers_from_live(&fx.state).is_err());
    assert_eq!(
        fx.state
            .db
            .get_provider_by_id("b", &app)
            .unwrap()
            .unwrap()
            .settings_config,
        updated_b.settings_config
    );
    let live_after = opencode_config::read_opencode_config().unwrap();
    assert!(live_after["providers"]["cc-switch"]["models"]["b/n"].is_object());
}

#[test]
#[serial]
fn retired_opencode_card_can_be_replaced_by_add_and_import_without_inheriting_flags() {
    let fx = Fixture::new();
    let app = AppType::OpenCode;
    let retired_settings = json!({
        "package": "@ai-sdk/openai-compatible",
        "settings": {"baseURL": "https://api.moonshot.cn/v1", "apiKey": "old"},
        "models": {"m": {}}
    });
    let seed_retired = || {
        let conn = fx.state.db.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM provider_endpoints WHERE provider_id = 'relay' AND app_type = 'opencode'",
            [],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM providers WHERE id = 'relay' AND app_type = 'opencode'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta, is_current, in_failover_queue)
             VALUES ('relay', 'opencode', 'Old Kimi', ?1, '{}', 1, 1)",
            [retired_settings.to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO provider_endpoints (provider_id, app_type, url, added_at)
             VALUES ('relay', 'opencode', 'https://api.moonshot.cn/v1', 1)",
            [],
        )
        .unwrap();
    };

    // Manual add replaces the hidden retired row and does not inherit queue/current flags.
    seed_retired();
    assert!(fx
        .state
        .db
        .get_provider_by_id("relay", &app)
        .unwrap()
        .is_none());
    let valid = chat_card("relay");
    ProviderService::add(&fx.state, app.clone(), valid.clone(), false).unwrap();
    let stored = fx
        .state
        .db
        .get_provider_by_id("relay", &app)
        .unwrap()
        .unwrap();
    assert_eq!(stored.settings_config, valid.settings_config);
    assert!(!stored.in_failover_queue);
    let is_current: bool = fx
        .state
        .db
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT is_current FROM providers WHERE id = 'relay' AND app_type = 'opencode'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!is_current);

    // Native import also replaces a hidden retired row cleanly without inheriting flags.
    seed_retired();
    fs::write(
        &fx.config_path,
        json!({"providers": {"relay": valid.settings_config}}).to_string(),
    )
    .unwrap();
    assert_eq!(import_opencode_providers_from_live(&fx.state).unwrap(), 1);
    let imported = fx
        .state
        .db
        .get_provider_by_id("relay", &app)
        .unwrap()
        .unwrap();
    assert_eq!(imported.settings_config, valid.settings_config);
    assert!(!imported.in_failover_queue);
}

#[test]
#[serial]
fn rollback_pins_the_original_path_and_restores_jsonc_bytes() {
    let fx = Fixture::new();
    let source =
        r#"{"providers":{"b":{"models":{"first":{/* keep-me */"name":"first"},"second":{}}}}}"#;
    fs::write(&fx.config_path, source).unwrap();
    let changed = json!({"models":{"second":{}}});
    let edit = opencode_config::update_existing_provider("b", changed.clone())
        .unwrap()
        .unwrap();
    let higher = fx.config_path.with_extension("jsonc");
    let external = json!({"providers":{"b":changed}}).to_string();
    fs::write(&higher, &external).unwrap();
    edit.rollback().unwrap();
    assert_eq!(fs::read_to_string(&higher).unwrap(), external);
    assert_eq!(fs::read_to_string(&fx.config_path).unwrap(), source);

    let edit = opencode_config::update_existing_provider("b", json!({"models":{"third":{}}}))
        .unwrap()
        .unwrap();
    opencode_config::set_provider("other", json!({"name":"external"})).unwrap();
    edit.rollback().unwrap();
    let live = opencode_config::get_providers().unwrap();
    assert_eq!(live["b"], changed);
    assert_eq!(live["other"]["name"], "external");
}

#[test]
#[serial]
fn imported_router_is_skipped_but_user_owned_names_are_preserved() {
    let fx = routed_fixture();
    fs::write(&fx.config_path, "{}").unwrap();
    crate::block_on(crate::mode::controller::resync_route(
        &fx.state,
        &AppType::OpenCode,
    ))
    .unwrap();
    assert!(
        opencode_config::read_opencode_config().unwrap()["providers"]["cc-switch"]
            ["ccSwitchManaged"]
            == true
    );
    assert_eq!(import_opencode_providers_from_live(&fx.state).unwrap(), 0);
    assert!(!fx
        .state
        .db
        .provider_exists("cc-switch", &AppType::OpenCode)
        .unwrap());
    fs::write(
        &fx.config_path,
        r#"{"providers":{"cc-switch":{"name":"User"},"b2":{"models":{"x":null}}}}"#,
    )
    .unwrap();
    assert_eq!(import_opencode_providers_from_live(&fx.state).unwrap(), 1);
    assert_eq!(
        fx.state
            .db
            .get_provider_by_id("cc-switch", &AppType::OpenCode)
            .unwrap()
            .unwrap()
            .name,
        "User"
    );
    let before = fs::read(&fx.config_path).unwrap();
    assert!(ProviderService::add(&fx.state, AppType::OpenCode, chat_card("b2"), true).is_err());
    assert_eq!(fs::read(&fx.config_path).unwrap(), before);
    assert!(!fx
        .state
        .db
        .provider_exists("b2", &AppType::OpenCode)
        .unwrap());
    assert!(
        opencode_config::validate_native_provider("blank", &json!({"models":{"  ":{}}})).is_err()
    );
}

#[test]
#[serial]
fn mcp_import_keeps_valid_rows_and_retries_bad_rows_at_startup() {
    let fx = Fixture::new();
    let db = &fx.state.db;
    let run = || {
        crate::startup::run_startup_imports(
            db,
            "mcp-test",
            &[AppType::OpenCode],
            || Ok(db.get_all_mcp_servers()?.is_empty()),
            |app| crate::services::mcp::McpService::import_from_app(&fx.state, app),
        )
    };
    let mut config = json!({"mcp":{"servers":{"good":{"type":"local","command":["echo"]},"bad":{"type":"local","command":[]}}}});
    fs::write(&fx.config_path, config.to_string()).unwrap();
    assert!(run().is_err());
    assert!(db.get_mcp_server("good").unwrap().is_some());
    assert!(db.get_mcp_server("bad").unwrap().is_none());
    assert_eq!(
        db.get_setting("mcp-test").unwrap().as_deref(),
        Some(r#"["opencode"]"#)
    );
    config["mcp"]["servers"]["bad"]["command"] = json!(["fixed"]);
    fs::write(&fx.config_path, config.to_string()).unwrap();
    run().unwrap();
    assert_eq!(
        db.get_mcp_server("bad").unwrap().unwrap().server["command"],
        "fixed"
    );
    assert_eq!(db.get_setting("mcp-test").unwrap().as_deref(), Some("[]"));
}

#[test]
#[serial]
fn queued_cards_and_the_active_route_require_proxy_compatible_settings() {
    let fx = Fixture::new();
    let app = AppType::OpenCode;
    let db = &fx.state.db;
    let valid = chat_card("a");
    db.save_provider(&app, &valid).unwrap();
    db.add_to_failover_queue(&app, "a").unwrap();
    let revision = db.route_revision(&app);
    db.update_provider_sort_indexes(&app, &[("a".to_owned(), 1)])
        .unwrap();
    assert_ne!(db.route_revision(&app), revision);
    let mut official = valid.clone();
    official.category = Some("official".into());
    let mut no_url = valid.clone();
    no_url.settings_config["settings"] = json!({});
    let mut incompatible = valid.clone();
    incompatible.settings_config["package"] = json!("aisdk:@ai-sdk/anthropic");
    for card in [official, no_url, incompatible] {
        assert!(!crate::proxy::provider_router::provider_supports_failover(
            &app, &card
        ));
        assert!(ProviderService::update(&fx.state, app.clone(), None, card).is_err());
    }
    assert_eq!(
        db.get_provider_by_id("a", &app)
            .unwrap()
            .unwrap()
            .settings_config,
        valid.settings_config
    );
}

#[test]
#[serial]
fn stale_draft_cannot_revert_a_reordered_router_default() {
    let fx = routed_fixture();
    let app = AppType::OpenCode;
    fs::write(&fx.config_path, "{}").unwrap();
    let mut p = chat_card("a");
    let get = || fx.state.db.get_provider_by_id("a", &app).unwrap().unwrap();
    let live = || opencode_config::read_opencode_config().unwrap()["model"].clone();
    p.settings_config["models"] = json!({"first":{},"second":{}});
    ProviderService::update(&fx.state, app.clone(), None, p).unwrap();
    let expected = get();
    let one = live();
    let mut other = expected.clone();
    other.settings_config["models"] = json!({"second":{},"first":{}});
    ProviderService::update(&fx.state, app.clone(), None, other).unwrap();
    let two = live();
    let mut edited = expected.clone();
    edited.name = "new name".to_string();
    let result =
        ProviderService::update_checked(&fx.state, app.clone(), None, edited, Some(&expected));
    assert_eq!(one, "cc-switch/a/first");
    assert_eq!(two, "cc-switch/a/second");
    assert!(result.is_err());
    assert!(fx
        .state
        .db
        .save_provider_checked(&app, &expected, Some(&expected))
        .is_err());
    assert!(fx
        .state
        .db
        .rollback_provider_write(&app, &expected, None)
        .is_err());
    assert_eq!(live(), two);
    assert_eq!(
        opencode_config::published_model_ids(&get().settings_config),
        ["second", "first"]
    );
}

#[test]
#[serial]
fn native_reimport_detects_a_change_in_model_order() {
    let fx = Fixture::new();
    let mut p = chat_card("a");
    let import = |row: &Provider| {
        fs::write(
            &fx.config_path,
            json!({"providers":{"a":row.settings_config}}).to_string(),
        )
        .unwrap();
        import_opencode_providers_from_live(&fx.state).unwrap()
    };
    p.settings_config["models"] = json!({"first":{},"second":{}});
    assert_eq!(import(&p), 1);
    p.settings_config["models"] = json!({"second":{},"first":{}});
    let count = import(&p);
    let stored = fx
        .state
        .db
        .get_provider_by_id("a", &AppType::OpenCode)
        .unwrap()
        .unwrap();
    let ids = opencode_config::published_model_ids(&stored.settings_config);
    assert_eq!(count, 1);
    assert_eq!(ids, ["second", "first"]);
    assert_eq!(import(&p), 0);
}
