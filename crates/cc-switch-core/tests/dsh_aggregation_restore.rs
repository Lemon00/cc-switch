use cc_switch_core::{
    app::AppType, database::Database, dsh_config, mode::controller, provider::Provider,
    services::ProviderService, settings, store::AppState,
};
use serde_json::json;
use std::{fs, sync::Arc};

struct IsolatedHome {
    _dir: tempfile::TempDir,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl IsolatedHome {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let saved = ["CC_SWITCH_TEST_HOME", "DSH_HOME"]
            .into_iter()
            .map(|name| {
                let old = std::env::var_os(name);
                std::env::set_var(name, dir.path().join(name));
                (name, old)
            })
            .collect();
        settings::update_settings(Default::default()).unwrap();
        Self { _dir: dir, saved }
    }
}

impl Drop for IsolatedHome {
    fn drop(&mut self) {
        for (name, old) in self.saved.drain(..) {
            match old {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
        let _ = settings::reload_settings();
    }
}

fn fixture() -> AppState {
    let db = Arc::new(Database::memory().unwrap());
    let provider = Provider::with_id(
        "route".into(),
        "Route".into(),
        json!({"name":"Route", "api":"openai-responses",
            "options":{"baseURL":"https://example.test/v1","apiKey":"old-key"},
            "models":{"shared":{"name":"Shared"}}}),
        None,
    );
    dsh_config::set_provider("route", provider.settings_config.clone()).unwrap();
    db.save_provider(&AppType::Dsh, &provider).unwrap();
    AppState::new(db)
}

#[tokio::test]
#[serial_test::serial]
async fn credential_rotation_during_aggregation_survives_exit() {
    let _home = IsolatedHome::new();
    let state = fixture();
    controller::enter_files_with_route(&state, &AppType::Dsh, true, Some("route"))
        .await
        .unwrap();
    let path = dsh_config::credentials_path();
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace("old-key", "rotated-key");
    fs::write(&path, text).unwrap();
    // Editing another field does not authorize replacing the externally rotated key.
    let mut provider = state
        .db
        .get_provider_by_id("route", &AppType::Dsh)
        .unwrap()
        .unwrap();
    provider.settings_config["models"]["new"] = json!({"name":"New"});
    ProviderService::update(&state, AppType::Dsh, None, provider).unwrap();
    ProviderService::refresh(&state, AppType::Dsh).unwrap();
    controller::enter_files_with_route(&state, &AppType::Dsh, false, Some("route"))
        .await
        .unwrap();
    let credentials: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        credentials["refs"]["CC_SWITCH_DSH_ROUTE"].as_str(),
        Some("rotated-key")
    );
    assert_eq!(
        dsh_config::get_providers().unwrap()["route"]["options"]["apiKey"],
        "rotated-key"
    );
    controller::exit(&state, &AppType::Dsh).await.unwrap();
}

#[tokio::test]
#[serial_test::serial]
async fn rejected_native_refresh_keeps_restorable_saved_row() {
    let _home = IsolatedHome::new();
    let state = fixture();
    let desktop = dsh_config::profile_path("desktop");
    let original = fs::read_to_string(&desktop).unwrap();
    controller::enter_files_with_route(&state, &AppType::Dsh, true, Some("route"))
        .await
        .unwrap();
    let saved = state
        .db
        .get_provider_by_id("route", &AppType::Dsh)
        .unwrap()
        .unwrap();
    fs::write(
        &desktop,
        original.replace("openai-responses", "unsupported-api"),
    )
    .unwrap();
    assert!(ProviderService::refresh(&state, AppType::Dsh).is_err());
    assert_eq!(
        state
            .db
            .get_provider_by_id("route", &AppType::Dsh)
            .unwrap()
            .unwrap()
            .settings_config,
        saved.settings_config
    );
    let exit = controller::exit(&state, &AppType::Dsh).await;
    assert!(
        exit.is_ok(),
        "failed to restore after rejected refresh: {exit:?}"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn profile_specific_membership_survives_round_trip() {
    let _home = IsolatedHome::new();
    let state = fixture();
    fs::write(dsh_config::profile_path("web"), "[]\n").unwrap();
    fs::write(
        dsh_config::data_dir().join(".cc-switch-profile-sync.json"),
        r#"["web","desktop"]"#,
    )
    .unwrap();
    controller::enter_files_with_route(&state, &AppType::Dsh, true, Some("route"))
        .await
        .unwrap();
    // The restore record must survive another process and a refresh with no direct nodes.
    let state = AppState::new(state.db.clone());
    ProviderService::refresh(&state, AppType::Dsh).unwrap();
    let mut provider = state
        .db
        .get_provider_by_id("route", &AppType::Dsh)
        .unwrap()
        .unwrap();
    provider.settings_config["models"]["new"] = json!({"name":"New"});
    ProviderService::update(&state, AppType::Dsh, None, provider).unwrap();
    controller::detach_app(&state, &AppType::Dsh).await.unwrap();
    controller::attach_files(&state, &AppType::Dsh)
        .await
        .unwrap();
    controller::exit(&state, &AppType::Dsh).await.unwrap();
    ProviderService::refresh(&state, AppType::Dsh).unwrap();
    let web: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(dsh_config::profile_path("web")).unwrap())
            .unwrap();
    assert!(web[0]["config"]["providers"].get("route").is_none());
    assert!(dsh_config::get_providers().unwrap()["route"]["models"]
        .get("new")
        .is_some());
}

#[tokio::test]
#[serial_test::serial]
async fn removed_native_credential_is_not_recreated_on_detach() {
    let _home = IsolatedHome::new();
    let state = fixture();
    controller::enter_files_with_route(&state, &AppType::Dsh, true, Some("route"))
        .await
        .unwrap();
    let path = dsh_config::credentials_path();
    let mut credentials: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    credentials["refs"]
        .as_mapping_mut()
        .unwrap()
        .remove(serde_yaml::Value::from("CC_SWITCH_DSH_ROUTE"));
    fs::write(&path, serde_yaml::to_string(&credentials).unwrap()).unwrap();
    controller::detach_app(&state, &AppType::Dsh).await.unwrap();
    let credentials: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert!(credentials["refs"].get("CC_SWITCH_DSH_ROUTE").is_none());
    assert!(dsh_config::get_providers().unwrap().contains_key("route"));
}

#[tokio::test]
#[serial_test::serial]
async fn explicit_key_change_and_new_accounts_restore_to_new_profiles() {
    let _home = IsolatedHome::new();
    let state = fixture();
    controller::enter_files_with_route(&state, &AppType::Dsh, true, Some("route"))
        .await
        .unwrap();
    let mut provider = state
        .db
        .get_provider_by_id("route", &AppType::Dsh)
        .unwrap()
        .unwrap();
    provider.settings_config["options"]["apiKey"] = json!("explicit-key");
    ProviderService::update(&state, AppType::Dsh, None, provider.clone()).unwrap();
    provider.id = "new-account".into();
    ProviderService::add(&state, AppType::Dsh, provider, true).unwrap();
    let headless = dsh_config::profile_path("headless");
    fs::create_dir_all(headless.parent().unwrap()).unwrap();
    fs::write(&headless, "[]\n").unwrap();
    ProviderService::refresh(&state, AppType::Dsh).unwrap();
    controller::exit(&state, &AppType::Dsh).await.unwrap();
    let native = dsh_config::get_providers().unwrap();
    assert_eq!(native["route"]["options"]["apiKey"], "explicit-key");
    assert_eq!(native["new-account"]["options"]["apiKey"], "explicit-key");
    let entries: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(headless).unwrap()).unwrap();
    assert!(entries[0]["config"]["providers"].get("route").is_some());
    assert!(entries[0]["config"]["providers"]
        .get("new-account")
        .is_some());
}

#[tokio::test]
#[serial_test::serial]
async fn conflicting_native_profiles_do_not_partially_update_the_database() {
    let _home = IsolatedHome::new();
    let state = fixture();
    let native = fs::read_to_string(dsh_config::config_path()).unwrap();
    controller::enter_files_with_route(&state, &AppType::Dsh, true, Some("route"))
        .await
        .unwrap();
    let saved = state
        .db
        .get_provider_by_id("route", &AppType::Dsh)
        .unwrap()
        .unwrap();
    fs::write(
        dsh_config::profile_path("web"),
        native.replace("example.test", "first.test"),
    )
    .unwrap();
    fs::write(
        dsh_config::profile_path("desktop"),
        native.replace("example.test", "second.test"),
    )
    .unwrap();
    assert!(ProviderService::refresh(&state, AppType::Dsh).is_err());
    assert_eq!(
        state
            .db
            .get_provider_by_id("route", &AppType::Dsh)
            .unwrap()
            .unwrap()
            .settings_config,
        saved.settings_config
    );
    controller::exit(&state, &AppType::Dsh).await.unwrap();
}
