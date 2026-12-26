use super::*;
use cc_switch_core::{config, Database, ProviderService};
use ratatui::{backend::TestBackend, Terminal};
use serde_json::json;

#[test]
fn idle_input_needs_no_ticks_and_a_busy_worker_never_blocks_on_absent_input() {
    let read = || Ok(Event::Resize(80, 24));
    assert_eq!(
        next_event(false, |_| panic!("idle timer"), read).unwrap(),
        Some(Event::Resize(80, 24))
    );
    assert_eq!(
        next_event(
            true,
            |wait| {
                assert_eq!(wait, Duration::from_millis(120));
                Ok(false)
            },
            || panic!("blocking read")
        )
        .unwrap(),
        None
    );
    assert_eq!(
        next_event(true, |_| Ok(true), read).unwrap(),
        Some(Event::Resize(80, 24))
    );
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}
fn save_key() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)
}

#[test]
fn usage_range_resets_paging_and_only_confirmed_sync_writes() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut app = app();
    app.draft = None;
    app.page = Page::Usage;
    app.log_page = 2;
    app.key(key(KeyCode::Char('t')), &state).unwrap();
    assert_eq!(app.log_page, 0);
    assert_eq!(app.usage_range, data::UsageRange::Today);
    assert!(matches!(app.pending.take(), Some(Action::Refresh)));
    for (k, label) in [('m', "模型"), ('p', "供应商")] {
        app.key(key(KeyCode::Char(k)), &state).unwrap();
        let effect =
            actions::execute(app.pending.take().unwrap(), &state, &AppType::Codex).unwrap();
        assert_eq!(effect.view.unwrap().0, format!("今天 · {label}"));
    }
    app.key(key(KeyCode::Char('s')), &state).unwrap();
    assert!(app.pending.is_none());
    app.key(key(KeyCode::Char('y')), &state).unwrap();
    assert!(matches!(app.pending, Some(Action::SyncUsage)));
}

#[test]
fn routing_controls_open_shared_policy_and_failover_actions() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut app = app();
    app.draft = None;
    app.key(key(KeyCode::Char('v')), &state).unwrap();
    assert!(matches!(app.pending.take(), Some(Action::ModelProfiles(_))));
    app.key(key(KeyCode::Char('f')), &state).unwrap();
    assert!(matches!(
        app.pending.take(),
        Some(Action::ToggleFailoverMember(_))
    ));
    app.page = Page::Proxy;
    app.key(key(KeyCode::Char('f')), &state).unwrap();
    assert!(matches!(app.pending.take(), Some(Action::FailoverStatus)));
    app.key(
        KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT),
        &state,
    )
    .unwrap();
    assert!(app.confirm.is_some());
    app.key(key(KeyCode::Char('y')), &state).unwrap();
    assert!(matches!(app.pending.take(), Some(Action::ToggleFailover)));
    app.key(key(KeyCode::Char('o')), &state).unwrap();
    assert!(matches!(
        app.form.take().unwrap().kind,
        form::Kind::FailoverOrder(_)
    ));
    app.page = Page::Aggregation;
    app.key(key(KeyCode::Char('p')), &state).unwrap();
    let form = app.form.take().unwrap();
    assert!(
        matches!(&form.kind, form::Kind::RoutingPolicy(_, view) if view.policy == Default::default() && !view.revision.is_empty())
    );
    assert_eq!(form.fields[0].value, "round_robin");
}

#[test]
fn rescue_keys_select_backup_and_require_confirmation_before_restore() {
    let mut app = app();
    app.draft = None;
    app.page = Page::Config;
    app.data.backups = vec![cc_switch_core::database::backup::BackupEntry {
        filename: "selected.db".into(),
        size_bytes: 1,
        created_at: "2026-12-07".into(),
    }];
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    app.key(key(KeyCode::Char('d')), &state).unwrap();
    assert!(matches!(app.pending.take(), Some(Action::Diagnose)));
    app.key(key(KeyCode::Enter), &state).unwrap();
    assert!(
        matches!(app.pending.take(), Some(Action::PreviewRestore(name)) if name == "selected.db")
    );
    let plan = serde_json::from_value(json!({"schemaVersion":1,"revision":"test","backup":{"filename":"selected.db","fingerprint":"test","schemaVersion":1,"providers":1,"mcpServers":0,"prompts":0},"effects":["Create safety backup"]})).unwrap();
    app.complete(actions::Completed {
        synced: false,
        refresh: false,
        effect: Ok(actions::Effect {
            message: "preview".into(),
            discovered: None,
            view: None,
            restore_plan: Some(plan),
        }),
        data: Data::default(),
        providers: Ok((vec![], String::new())),
        saved: false,
    });
    assert!(app.pending.is_none());
    assert!(app.confirm.is_some());
    app.key(key(KeyCode::Char('y')), &state).unwrap();
    assert!(matches!(app.pending, Some(Action::Restore(_))));
    assert_eq!(app.providers.len(), 1);
}

fn row() -> Provider {
    let mut provider = Provider::with_id(
        "test".into(),
        "测试供应商".into(),
        json!({
            "auth": {"OPENAI_API_KEY": "secret", "extension": "keep"},
            "config": "# preserve comment\nmodel_provider = \"custom\"\nmodel = \"old-model\"\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://old.example/v1\"\nwire_api = \"responses\"\n",
            "extra": {"keep": true}
        }),
        None,
    );
    provider.notes = Some("keep notes".into());
    provider
}

fn draft() -> ProviderDraft {
    let original = row();
    ProviderDraft {
        provider: original.clone(),
        base: original.settings_config.clone(),
        original,
        app: AppType::Codex,
        field: 0,
        is_new: false,
    }
}

fn app() -> App {
    let mut app = App::with_apps(vec![AppType::Codex, AppType::Agy], 0);
    app.providers = vec![row()];
    app.current = "test".into();
    app.draft = Some(draft());
    app.page = Page::Providers;
    app.nav_focus = false;
    app
}

#[test]
fn text_editor_handles_unicode_multiline_paste_and_boundaries() {
    let mut editor = TextEditor::new("", true, false);
    editor.insert("中🙂\r\nmodel\t= 1\rnext");
    assert_eq!(editor.text(), "中🙂\nmodel    = 1\nnext");
    editor.key(key(KeyCode::Home));
    editor.key(key(KeyCode::Backspace));
    assert_eq!(editor.text(), "中🙂\nmodel    = 1next");
    editor.key(key(KeyCode::Up));
    editor.key(key(KeyCode::End));
    editor.key(key(KeyCode::Backspace));
    assert_eq!(editor.lines[0], "中");
    editor.key(key(KeyCode::Home));
    editor.key(key(KeyCode::Delete));
    editor.key(key(KeyCode::Delete));
    assert_eq!(editor.text(), "model    = 1next");
    let mut single = TextEditor::new("", false, true);
    single.insert("key\r\nwith\u{1b}control");
    assert_eq!(single.text(), "keywithcontrol");
}

#[test]
fn provider_fields_preserve_metadata_auth_and_toml_comments() {
    let mut draft = draft();
    draft.apply_field(1, "https://new.example/v1").unwrap();
    draft.apply_field(2, "new-key").unwrap();
    draft.apply_field(3, "模型🙂").unwrap();
    assert_eq!(draft.field_text(1), "https://new.example/v1");
    assert_eq!(draft.field_text(2), "new-key");
    assert_eq!(draft.field_text(3), "模型🙂");
    assert!(draft.field_text(5).contains("# preserve comment"));
    assert_eq!(draft.provider.settings_config["auth"]["extension"], "keep");
    assert_eq!(draft.provider.settings_config["extra"]["keep"], true);
    assert_eq!(draft.provider.notes.as_deref(), Some("keep notes"));
    let original = draft.provider.settings_config.clone();
    for invalid in [
        "{",
        "[]",
        "null",
        r#"{"auth":null}"#,
        r#"{"auth":{},"config":"[invalid"}"#,
    ] {
        assert!(draft.apply_field(4, invalid).is_err());
        assert_eq!(draft.provider.settings_config, original);
    }
    assert!(draft.apply_field(5, "model = [").is_err());
    assert_eq!(draft.provider.settings_config, original);
    assert!(draft.apply_field(0, " ").is_err());
}

#[test]
fn agy_editor_reads_model_from_gateway_and_config_shapes() {
    let mut draft = draft();
    draft.app = AppType::Agy;
    for (settings, expected) in [
        (
            json!({"gateway":{"models":["gateway-model"]}}),
            "gateway-model",
        ),
        (
            json!({"gateway":{"models":["x","gateway-default"],"defaultModel":"gateway-default"}}),
            "gateway-default",
        ),
        (json!({"gateway":{"defaultModel":"orphan"}}), ""),
    ] {
        draft.provider.settings_config = settings;
        assert_eq!(draft.field_text(3), expected);
    }
    draft.provider.category = Some("official".into());
    draft.provider.settings_config =
        json!({"config":{"model":{"name":"official"}},"gateway":{"models":["x"]}});
    assert_eq!(draft.field_text(3), "official");
    assert_eq!(
        crate::provider_display::Summary::new(&draft.provider, &draft.app).model,
        "official"
    );
}

#[test]
fn agy_invalid_gateway_default_matches_the_projection_without_editing_the_row() {
    let mut draft = draft();
    draft.app = AppType::Agy;
    draft.provider.category = None;
    let settings = json!({"env":{"GEMINI_API_KEY":"fixture"},"gateway":{"models":["x","y"],"defaultModel":"z"}});
    draft.provider.settings_config = settings.clone();
    let projection =
        cc_switch_core::services::provider::agy_direct::projection(&draft.provider).unwrap();
    let summary = crate::provider_display::Summary::new(&draft.provider, &draft.app);
    let actual = projection.top["models"]["defaultModelId"].as_str().unwrap();
    assert_eq!(actual, "x");
    assert_eq!(summary.model, actual);
    assert_eq!(draft.field_text(3), actual);
    draft.apply_field(3, actual).unwrap();
    assert_eq!(draft.provider.settings_config, settings);
}

#[test]
fn agy_model_clear_removes_legacy_fallback_and_preserves_other_settings() {
    let mut draft = draft();
    draft.app = AppType::Agy;
    draft.provider.settings_config =
        json!({"env":{"GEMINI_API_KEY":"k","GEMINI_MODEL":"old"}, "config":{"theme":"dark"}});
    draft.apply_field(3, "new").unwrap();
    assert_eq!(draft.field_text(3), "new");
    draft.apply_field(3, "").unwrap();
    // With no explicit default, the retained catalog's first model is effective.
    assert_eq!(draft.field_text(3), "new");
    assert_eq!(draft.provider.settings_config["config"]["theme"], "dark");
    assert_eq!(draft.provider.settings_config["env"]["GEMINI_API_KEY"], "k");
}

#[test]
fn agy_api_key_does_not_promote_a_display_name_to_a_gateway_id() {
    let mut draft = draft();
    draft.app = AppType::Agy;
    draft.provider.settings_config = json!({"env":{},"config":{"model":{"name":"Gemini Test"}}});
    draft.apply_field(2, "gateway-test-key").unwrap();
    assert!(draft.provider.settings_config.get("gateway").is_none());
    assert_eq!(
        draft.provider.settings_config["config"]["model"]["name"],
        "Gemini Test"
    );
    assert_eq!(draft.field_text(3), "");
    draft.apply_field(3, "gemini-test").unwrap();
    assert_eq!(
        draft.provider.settings_config["gateway"]["defaultModel"],
        "gemini-test"
    );
    draft.provider.category = Some("official".into());
    draft.apply_field(3, "Official model").unwrap();
    assert_eq!(
        draft.provider.settings_config["config"]["model"]["name"],
        "Official model"
    );
}

#[test]
fn agy_clearing_the_default_keeps_the_single_model_allowlist() {
    let mut draft = draft();
    draft.app = AppType::Agy;
    draft.provider.settings_config = json!({"env":{"GEMINI_API_KEY":"test-key"},"gateway":{"models":["only"],"defaultModel":"only"}});
    draft.apply_field(3, "").unwrap();
    assert_eq!(draft.field_text(3), "only");
    assert_eq!(
        draft.provider.settings_config["gateway"]["models"],
        json!(["only"])
    );
    assert!(draft.provider.settings_config["gateway"]
        .get("defaultModel")
        .is_none());
}

#[test]
fn list_actions_compare_hydrated_endpoints_and_detect_concurrent_edits() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let app = AppType::Codex;
    let mut saved = row();
    saved.meta = Some(Default::default());
    state.db.save_provider(&app, &saved).unwrap();
    state
        .db
        .add_custom_endpoint(&app, &saved.id, "https://custom.invalid")
        .unwrap();
    let listed = ProviderService::list(&state, app.clone()).unwrap()[&saved.id].clone();
    assert_eq!(listed.meta.as_ref().unwrap().custom_endpoints.len(), 1);
    actions::check_list_snapshot(&state, &app, &listed).unwrap();
    saved.notes = Some("updated from desktop".into());
    state.db.save_provider(&app, &saved).unwrap();
    assert!(actions::check_list_snapshot(&state, &app, &listed).is_err());
}

#[test]
fn agy_default_model_edit_preserves_gateway_models() {
    let mut draft = draft();
    draft.app = AppType::Agy;
    draft.provider.settings_config = json!({
        "env": {"GEMINI_API_KEY": "test-key"},
        "gateway": {
            "models": ["model-a", "model-b"],
            "defaultModel": "model-b",
            "wireProtocol": "openai"
        }
    });

    draft.apply_field(3, "model-c").unwrap();
    assert_eq!(
        draft.provider.settings_config["gateway"]["defaultModel"],
        "model-c"
    );
    assert_eq!(
        draft.provider.settings_config["gateway"]["models"],
        json!(["model-a", "model-b", "model-c"])
    );

    draft.apply_field(3, "model-b").unwrap();
    assert_eq!(
        draft.provider.settings_config["gateway"]["defaultModel"],
        "model-b"
    );
    assert_eq!(
        draft.provider.settings_config["gateway"]["models"],
        json!(["model-a", "model-b", "model-c"])
    );

    draft.apply_field(3, "").unwrap();
    assert_eq!(draft.field_text(3), "model-a");
    assert!(draft.provider.settings_config["gateway"]
        .get("defaultModel")
        .is_none());
    assert_eq!(
        draft.provider.settings_config["gateway"]["models"],
        json!(["model-a", "model-b", "model-c"])
    );
    assert_eq!(
        draft.provider.settings_config["gateway"]["wireProtocol"],
        "openai"
    );
}

#[test]
fn cli_settings_merge_other_fields_and_refuse_corruption() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("cli.json");
    std::fs::write(&path, r#"{"usage_recording":false,"extension":{"keep":1}}"#).unwrap();
    let mut draft = SettingsDraft::load(&path).unwrap();
    draft.values[0] = true;
    // A concurrent change to another switch must survive this save.
    std::fs::write(
        &path,
        r#"{"usage_recording":false,"proxy_log":true,"extension":{"keep":2}}"#,
    )
    .unwrap();
    draft.save(&path).unwrap();
    let saved = super::super::read_json_object_or_default(&path).unwrap();
    assert_eq!(
        saved,
        json!({"usage_recording":true,"proxy_log":true,"extension":{"keep":2}})
    );
    let mut draft = SettingsDraft::load(&path).unwrap();
    draft.values[0] = false;
    for broken in ["{", "[]", r#"{"usage_recording":"invalid"}"#] {
        std::fs::write(&path, broken).unwrap();
        assert!(draft.save(&path).is_err());
        assert!(SettingsDraft::load(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    }
}

#[test]
fn cancel_requires_confirmation_and_invalid_editor_stays_open() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut app = app();
    app.key(key(KeyCode::Enter), &state).unwrap();
    app.editor.as_mut().unwrap().insert("新");
    app.key(key(KeyCode::Esc), &state).unwrap();
    assert!(app.confirm.is_some());
    app.key(key(KeyCode::Char('n')), &state).unwrap();
    assert!(app.editor.is_some());
    app.key(key(KeyCode::Esc), &state).unwrap();
    app.key(key(KeyCode::Char('y')), &state).unwrap();
    assert!(!app.draft.as_ref().unwrap().dirty());
    app.draft.as_mut().unwrap().field = 4;
    app.key(key(KeyCode::Enter), &state).unwrap();
    app.editor = Some(TextEditor::new("{invalid", true, false));
    assert!(app.key(save_key(), &state).is_err());
    assert_eq!(app.editor.as_ref().unwrap().text(), "{invalid");
    assert!(!app.draft.as_ref().unwrap().dirty());
    app.key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &state,
    )
    .unwrap();
    assert!(!app.quit);
    app.key(key(KeyCode::Char('y')), &state).unwrap();
    assert!(app.quit);
}

#[test]
fn terminal_render_masks_keys_and_handles_small_sizes() {
    let mut app = app();
    for (width, height) in [(100, 30), (48, 12), (10, 3)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
        let output: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!output.contains("secret"));
    }
    app.draft.as_mut().unwrap().field = 2;
    app.editor = Some(TextEditor::new("secret", false, true));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
    let output: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(output.contains("******"));
    assert!(!output.contains("secret"));
}

#[test]
fn editor_cursor_matches_rendered_control_characters() {
    let mut app = app();
    app.draft.as_mut().unwrap().field = 5;
    for text in ["a\tb".to_owned(), format!("{}\tb", "中".repeat(60))] {
        let mut editor = TextEditor::new(&text, true, false);
        editor.key(key(KeyCode::End));
        app.editor = Some(editor);
        for (width, height) in [(100, 30), (48, 12)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
            let cursor = terminal.get_cursor_position().unwrap();
            assert_eq!(
                terminal.backend().buffer()[(cursor.x - 1, cursor.y)].symbol(),
                "b",
                "the cursor must follow the final visible character"
            );
        }
    }
}

#[test]
fn provider_save_roundtrip_uses_core_editor_and_preserves_live_changes() {
    // This is the only unit test that changes process-wide configuration. Restore it even on panic.
    struct Restore(Option<std::ffi::OsString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            config::clear_app_config_dir_override();
            match &self.0 {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
            let _ = cc_switch_core::settings::reload_settings();
        }
    }
    let home = tempfile::tempdir().unwrap();
    let _restore = Restore(std::env::var_os("CC_SWITCH_TEST_HOME"));
    std::env::set_var("CC_SWITCH_TEST_HOME", home.path());
    config::set_app_config_dir_override(home.path().join(".cc-switch"));
    config::write_json_file_private(&home.path().join(".cc-switch/settings.json"), &json!({}))
        .unwrap();
    cc_switch_core::settings::reload_settings().unwrap();
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let provider = row();
    state.db.save_provider(&AppType::Codex, &provider).unwrap();
    let live_path = cc_switch_core::codex_config::get_codex_config_path();
    std::fs::create_dir_all(live_path.parent().unwrap()).unwrap();
    std::fs::write(
        &live_path,
        "# live comment\nmodel = \"native\"\napproval_policy = \"on-request\"\n",
    )
    .unwrap();
    let mut draft = ProviderDraft::open(&state, AppType::Codex, &provider.id).unwrap();
    draft.apply_field(0, "新名称").unwrap();
    draft.apply_field(3, "new-model").unwrap();
    // Unedited live fields may change while the draft is open.
    std::fs::write(
        &live_path,
        "# live comment\nmodel = \"native\"\napproval_policy = \"never\"\n",
    )
    .unwrap();
    draft.save(&state).unwrap();
    let saved = state
        .db
        .get_provider_by_id(&provider.id, &AppType::Codex)
        .unwrap()
        .unwrap();
    assert_eq!(saved.name, "新名称");
    assert_eq!(saved.notes, provider.notes);
    assert!(saved.settings_config["config"]
        .as_str()
        .unwrap()
        .contains("new-model"));
    assert!(std::fs::read_to_string(&live_path)
        .unwrap()
        .contains("approval_policy = \"never\""));
    assert!(draft.save(&state).unwrap_err().contains("其他窗口修改"));
    let mut draft = ProviderDraft::open(&state, AppType::Codex, &provider.id).unwrap();
    // Global TOML conflicts must not overwrite newer native config or the saved row.
    let text = draft.field_text(5).replace("\"never\"", "\"on-request\"");
    draft.apply_field(5, &text).unwrap();
    std::fs::write(
        &live_path,
        "model = \"native\"\napproval_policy = \"untrusted\"\n",
    )
    .unwrap();
    assert!(draft.save(&state).is_err());
    assert!(std::fs::read_to_string(&live_path)
        .unwrap()
        .contains("untrusted"));
    let unchanged = state
        .db
        .get_provider_by_id(&provider.id, &AppType::Codex)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(unchanged).unwrap(),
        serde_json::to_value(saved).unwrap()
    );

    // Editing the active provider must update the native route, including its bearer key.
    ProviderService::switch(&state, AppType::Codex, &provider.id).unwrap();
    let mut draft = ProviderDraft::open(&state, AppType::Codex, &provider.id).unwrap();
    draft.apply_field(1, "https://updated.example/v1").unwrap();
    draft.apply_field(2, "updated-key").unwrap();
    draft.apply_field(3, "updated-model").unwrap();
    draft.save(&state).unwrap();
    let live = std::fs::read_to_string(&live_path).unwrap();
    assert!(live.contains("https://updated.example/v1"));
    assert!(live.contains("updated-model"));
    assert!(live.contains("untrusted"));
    let live_doc: toml_edit::DocumentMut = live.parse().unwrap();
    let route = live_doc["model_provider"].as_str().unwrap();
    assert_eq!(
        live_doc["model_providers"][route]["experimental_bearer_token"].as_str(),
        Some("updated-key")
    );
    assert!(!live_path.with_file_name("auth.json").exists());

    let agy = Provider::with_id(
        "agy-test".into(),
        "Agy".into(),
        json!({"env":{},"config":null}),
        None,
    );
    state.db.save_provider(&AppType::Agy, &agy).unwrap();
    let mut draft = ProviderDraft::open(&state, AppType::Agy, &agy.id).unwrap();
    draft.apply_field(3, "agy-model").unwrap();
    draft.apply_field(1, "https://agy.example").unwrap();
    draft.apply_field(2, "agy-key").unwrap();
    assert_eq!(draft.field_text(3), "agy-model");
    draft.save(&state).unwrap();
    let saved = state
        .db
        .get_provider_by_id(&agy.id, &AppType::Agy)
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.settings_config["gateway"]["defaultModel"],
        "agy-model"
    );
    assert_eq!(
        saved.settings_config["gateway"]["models"],
        json!(["agy-model"])
    );
    assert_eq!(saved.settings_config["env"]["GEMINI_API_KEY"], "agy-key");
    assert!(!cc_switch_core::agy_config::settings_path().exists());

    exercise_management_forms(&state);
    exercise_all_app_provider_editors(&state);
    exercise_proxy_configuration_and_members();
}

fn exercise_all_app_provider_editors(state: &AppState) {
    assert_eq!(frontend_apps::load_whitelist("tui"), AppType::SUPPORTED);
    assert_eq!(
        frontend_apps::load_whitelist("cli"),
        vec![AppType::Codex, AppType::Agy]
    );
    for app in AppType::all() {
        let mut draft = ProviderDraft::create(state, app.clone(), None).unwrap();
        draft
            .apply_field(0, &format!("{} fixture", app.as_str()))
            .unwrap();
        draft.apply_field(1, "https://fixture.invalid/v1").unwrap();
        draft.apply_field(2, "five-app-secret").unwrap();
        draft
            .apply_field(
                3,
                if app.is_additive_mode() {
                    r#"{"model-one":{},"model-two":{}}"#
                } else {
                    "model-one"
                },
            )
            .unwrap();
        assert_eq!(draft.field_multiline(3), app.is_additive_mode());
        draft.save(state).unwrap();
        let id = draft.provider.id.clone();
        let mut reopened = ProviderDraft::open(state, app.clone(), &id).unwrap();
        assert_eq!(reopened.field_text(1), "https://fixture.invalid/v1");
        assert_eq!(reopened.field_text(2), "five-app-secret");
        assert!(reopened.field_text(3).contains("model-one"));
        reopened
            .apply_field(1, "https://updated.invalid/v1")
            .unwrap();
        reopened.save(state).unwrap();
        let saved = state.db.get_provider_by_id(&id, &app).unwrap().unwrap();
        let summary = crate::provider_display::Summary::new(&saved, &app);
        assert!(summary.endpoint.contains("updated.invalid"));
        assert!(summary.model.contains("model-one"));
        assert!(!summary.endpoint.contains("five-app-secret"));
        if app.is_additive_mode() {
            assert!(saved.settings_config["models"].get("model-two").is_some());
        }
        if app == AppType::OpenCode {
            let mut reordered = saved.clone();
            reordered.settings_config["models"] = json!({"model-two":{},"model-one":{}});
            state.db.save_provider(&app, &reordered).unwrap();
            assert!(super::actions::check_list_snapshot(state, &app, &saved).is_err());
            super::actions::check_list_snapshot(state, &app, &reordered).unwrap();
        }
        if app != AppType::Agy {
            ProviderService::switch(state, app.clone(), &id).unwrap();
        }
        if app == AppType::Dsh {
            let first = ProviderService::refresh(state, app.clone()).unwrap();
            assert_eq!(first[&id].name, draft.provider.name);
            let mut edited = ProviderDraft::open(state, app.clone(), &id).unwrap();
            edited.apply_field(0, "Renamed DSH").unwrap();
            edited.save(state).unwrap();
            let synced = ProviderService::refresh(state, app.clone()).unwrap();
            assert_eq!(synced[&id].name, "Renamed DSH");
            let copied = ProviderDraft::create(state, app.clone(), Some(&synced[&id])).unwrap();
            copied.save(state).unwrap();
            assert_eq!(
                state
                    .db
                    .get_provider_by_id(&copied.provider.id, &app)
                    .unwrap()
                    .unwrap()
                    .settings_config["name"],
                copied.provider.name
            );
        }
    }
}

#[test]
fn dsh_initial_mode_uses_selected_provider_without_a_direct_pointer() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    for (shortcut, expected) in [('A', "aggregation"), ('T', "route")] {
        let mut app = App::with_apps(AppType::all().collect(), 3);
        app.page = Page::Providers;
        app.nav_focus = false;
        app.providers = vec![row()];
        app.key(key(KeyCode::Char(shortcut)), &state).unwrap();
        app.key(key(KeyCode::Char('y')), &state).unwrap();
        assert!(
            matches!(&app.pending, Some(Action::Cli(args)) if args == &["proxy", "mode", expected, "test"])
        );
    }
}

#[test]
fn dsh_mode_falls_back_only_when_remembered_providers_are_missing() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    for (route, direct, fallback) in [
        (Some("deleted"), None, true),
        (None, Some("deleted"), true),
        (Some("kept"), None, false),
        (Some("deleted"), Some("kept"), false),
    ] {
        for (shortcut, mode) in [('A', "aggregation"), ('T', "route")] {
            let mut app = App::with_apps(vec![AppType::Dsh], 0);
            app.page = Page::Providers;
            app.nav_focus = false;
            let mut kept = row();
            kept.id = "kept".into();
            app.providers = vec![kept, row()];
            // The selected provider is filtered; a valid remembered route need
            // not be visible to remain the default.
            app.filter = "test".into();
            app.data.mode = Some(cc_switch_core::mode::controller::AppModeView {
                mode: "direct",
                attached: false,
                route_provider_id: route.map(str::to_owned),
                direct_provider_id: direct.map(str::to_owned),
            });
            app.key(key(KeyCode::Char(shortcut)), &state).unwrap();
            app.key(key(KeyCode::Char('y')), &state).unwrap();
            let Some(Action::Cli(args)) = app.pending else {
                panic!("missing mode command");
            };
            let mut expected = vec!["proxy", "mode", mode];
            if fallback {
                expected.push("test");
            }
            assert_eq!(args, expected, "route={route:?}, direct={direct:?}");
        }
    }
}

#[test]
fn dsh_provider_badges_follow_route_changes_and_direct_sync_state() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut app = App::with_apps(vec![AppType::Dsh], 0);
    app.page = Page::Providers;
    app.nav_focus = false;
    app.current = ProviderService::current(&state, AppType::Dsh).unwrap();
    assert!(app.current.is_empty());
    for id in ["alpha", "beta"] {
        let mut provider = Provider::with_id(
            id.into(),
            id.into(),
            json!({"api":"openai-responses","options":{},"models":{}}),
            None,
        );
        provider.meta = Some(serde_json::from_value(json!({"liveConfigManaged":true})).unwrap());
        app.providers.push(provider);
    }
    for (mode, selected) in [("route", 0), ("route", 1), ("direct", 1)] {
        app.selected = selected;
        app.data.mode = Some(cc_switch_core::mode::controller::AppModeView {
            mode,
            attached: mode == "route",
            route_provider_id: Some(app.providers[selected].id.clone()),
            direct_provider_id: None,
        });
        let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
        terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
        let output: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        let output = output.replace(' ', "");
        // The active route appears once in the list and once in its detail.
        assert_eq!(
            output.matches("●当前").count(),
            if mode == "route" { 2 } else { 0 }
        );
        assert!(!output.contains("待同步"), "{mode}: {output}");
        if mode == "direct" {
            assert!(output.contains("●已同步"));
        }
    }
}

#[test]
fn five_app_navigation_keeps_selected_tab_visible_and_gates_native_features() {
    use keymap::Intent;
    let labels = [
        "Claude",
        "Codex",
        "OpenCode",
        "DeepSeek Harness",
        "Antigravity",
    ];
    for (index, app_type) in AppType::all().enumerate() {
        let mut app = App::with_apps(AppType::all().collect(), index);
        app.page = Page::Providers;
        app.nav_focus = false;
        for width in [48, 80, 100, 120, 160] {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
            let output: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(
                output.contains(labels[index]),
                "{width} {app_type}: {output}"
            );
            if width >= 100 {
                for label in labels {
                    assert!(output.contains(label), "{width}: {output}");
                }
            }
        }
        let providers = keymap::bindings(Page::Providers, &app_type);
        assert_eq!(
            providers
                .iter()
                .any(|binding| binding.intent == Intent::AggregateMode),
            app_type.supports_stack()
        );
        assert_eq!(
            keymap::bindings(Page::Proxy, &app_type)
                .iter()
                .any(|binding| binding.intent == Intent::StartProxy),
            app_type.supports_local_proxy()
        );
        assert_eq!(
            keymap::bindings(Page::Aggregation, &app_type)
                .iter()
                .any(|binding| binding.intent == Intent::AdoptCatalog),
            app_type == AppType::Codex
        );
        for page in [Page::Providers, Page::Mcp, Page::Prompts, Page::Skills] {
            assert!(keymap::bindings(page, &app_type)
                .iter()
                .any(|binding| binding.intent == Intent::New || binding.intent == Intent::Zip));
        }
        let command = actions::cli_command(&app_type, &["proxy".into(), "show".into()]).unwrap();
        assert_eq!(command.get_args().next().unwrap(), "__tui-action");
    }
}

fn exercise_proxy_configuration_and_members() {
    use cc_switch_core::mode::controller;
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut alpha = row();
    alpha.id = "alpha".into();
    let mut beta = row();
    beta.id = "beta".into();
    for provider in [&alpha, &beta] {
        state.db.save_provider(&AppType::Codex, provider).unwrap();
    }
    ProviderService::switch(&state, AppType::Codex, "alpha").unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    cc_switch_core::block_on(async {
        let mut config = state.db.get_global_proxy_config().await.unwrap();
        config.listen_port = port;
        state.db.update_global_proxy_config(config).await.unwrap();
    });
    let mut form = proxy::listener(&state).unwrap();
    form.fields[1].value = if port == 24001 { "24002" } else { "24001" }.into();
    assert!(form.save(&state).unwrap_err().contains("先停止代理"));
    assert_eq!(
        cc_switch_core::block_on(state.db.get_global_proxy_config())
            .unwrap()
            .listen_port,
        port
    );

    let other_app =
        cc_switch_core::block_on(state.db.get_proxy_config_for_app(&AppType::Claude)).unwrap();
    let mut parameters = proxy::parameters(&state, &AppType::Codex).unwrap();
    parameters.fields[0].value = "8".into();
    parameters.save(&state).unwrap();
    assert_eq!(
        cc_switch_core::block_on(state.db.get_proxy_config_for_app(&AppType::Codex))
            .unwrap()
            .max_retries,
        8
    );
    assert_eq!(
        serde_json::to_value(
            cc_switch_core::block_on(state.db.get_proxy_config_for_app(&AppType::Claude)).unwrap()
        )
        .unwrap(),
        serde_json::to_value(other_app).unwrap()
    );

    let mut outbound = proxy::outbound(&state).unwrap();
    outbound.fields[0].value = "ftp://invalid.example".into();
    assert!(outbound.save(&state).is_err());
    assert!(state.db.get_global_proxy_url().unwrap().is_none());
    outbound.fields[0].value = "http://127.0.0.1:1080".into();
    outbound.save(&state).unwrap();
    assert_eq!(
        state.db.get_global_proxy_url().unwrap().as_deref(),
        Some("http://127.0.0.1:1080")
    );
    assert_eq!(
        cc_switch_core::proxy::http_client::get_current_proxy_url(),
        state.db.get_global_proxy_url().unwrap()
    );
    let mut clear = proxy::outbound(&state).unwrap();
    clear.fields[0].value.clear();
    clear.save(&state).unwrap();

    for provider in [&alpha, &beta] {
        let provider = state
            .db
            .get_provider_by_id(&provider.id, &AppType::Codex)
            .unwrap()
            .unwrap();
        actions::execute(
            Action::StackMember {
                provider,
                enabled: true,
            },
            &state,
            &AppType::Codex,
        )
        .unwrap();
    }
    actions::execute(
        Action::MoveStack {
            members: vec!["alpha".into(), "beta".into()],
            provider_id: "beta".into(),
            up: true,
        },
        &state,
        &AppType::Codex,
    )
    .unwrap();
    let view = controller::stack_views(&state, &AppType::Codex).unwrap();
    assert_eq!(
        view.members
            .iter()
            .map(|m| m.provider_id.as_str())
            .collect::<Vec<_>>(),
        vec!["beta", "alpha"]
    );

    // An occupied external listener proves the controller never tries to bind in the TUI process.
    cc_switch_core::block_on(controller::enter_files_with_route(
        &state,
        &AppType::Codex,
        true,
        Some("alpha"),
    ))
    .unwrap();
    assert!(!cc_switch_core::block_on(state.proxy_service.is_running()));
    let providers = Data::load(&state, &AppType::Codex, Page::Providers, 0);
    assert!(providers.warnings.is_empty(), "{:?}", providers.warnings);
    assert_eq!(providers.mode.as_ref().unwrap().mode, "stack");
    let stack = providers.stack.as_ref().unwrap();
    assert!(stack.active);
    assert_eq!(stack.members.len(), 2);
    assert!(stack
        .members
        .iter()
        .any(|member| member.provider_id == "alpha" && member.route));
    let alpha = state
        .db
        .get_provider_by_id("alpha", &AppType::Codex)
        .unwrap()
        .unwrap();
    assert!(actions::execute(
        Action::StackMember {
            provider: alpha,
            enabled: false
        },
        &state,
        &AppType::Codex
    )
    .err()
    .unwrap()
    .contains("默认供应商不能移除"));
    let beta = state
        .db
        .get_provider_by_id("beta", &AppType::Codex)
        .unwrap()
        .unwrap();
    actions::execute(
        Action::StackMember {
            provider: beta,
            enabled: false,
        },
        &state,
        &AppType::Codex,
    )
    .unwrap();
    assert_eq!(
        controller::stack_views(&state, &AppType::Codex)
            .unwrap()
            .members
            .len(),
        1
    );
    cc_switch_core::block_on(controller::exit(&state, &AppType::Codex)).unwrap();
    drop(listener);
    form.save(&state).unwrap();
    assert_eq!(
        cc_switch_core::block_on(state.db.get_global_proxy_config())
            .unwrap()
            .listen_port
            .to_string(),
        form.fields[1].value
    );
}

fn exercise_management_forms(state: &AppState) {
    use cc_switch_core::services::{McpService, PromptService, SkillService};
    // Exercise the new flows under the same isolated home as the provider tests.
    let mut provider = ProviderDraft::create(state, AppType::Codex, None).unwrap();
    assert!(provider.save(state).unwrap_err().contains("名称"));
    provider.apply_field(0, "新增供应商").unwrap();
    provider.apply_field(1, "https://new.example/v1").unwrap();
    provider.apply_field(2, "new-provider-key").unwrap();
    provider.apply_field(3, "new-model").unwrap();
    provider.save(state).unwrap();
    let saved = state
        .db
        .get_provider_by_id(&provider.provider.id, &AppType::Codex)
        .unwrap()
        .unwrap();
    assert_eq!(saved.name, "新增供应商");
    assert!(
        provider.save(state).is_err(),
        "new IDs must not overwrite existing providers"
    );
    let copy = ProviderDraft::create(state, AppType::Codex, Some(&saved)).unwrap();
    assert_ne!(copy.provider.id, saved.id);
    copy.save(state).unwrap();
    assert_eq!(
        ProviderService::current(state, AppType::Codex).unwrap(),
        "test"
    );
    actions::execute(Action::DeleteProvider(saved), state, &AppType::Codex).unwrap();

    let mut mcp = Form::mcp(None, AppType::Codex);
    mcp.fields[1].value = "本地 MCP".into();
    mcp.fields[3].value =
        r#"{"command":"echo","args":["test"],"env":{"TOKEN":"mcp-secret"}}"#.into();
    mcp.save(state).unwrap();
    let id = mcp.fields[0].value.clone();
    let server = McpService::get_all_servers(state).unwrap()[&id].clone();
    assert!(!server.apps.codex);
    actions::execute(Action::ToggleMcp(server), state, &AppType::Codex).unwrap();
    let server = McpService::get_all_servers(state).unwrap()[&id].clone();
    assert!(server.apps.codex);
    let mut edit = Form::mcp(Some(server.clone()), AppType::Codex);
    edit.fields[3].value = "{broken".into();
    assert!(edit.save(state).is_err());
    assert_eq!(
        McpService::get_all_servers(state).unwrap()[&id].server,
        server.server
    );
    let mut edit = Form::mcp(Some(server.clone()), AppType::Codex);
    edit.fields[1].value = "新名称".into();
    edit.save(state).unwrap();
    assert!(actions::execute(Action::DeleteMcp(server), state, &AppType::Codex).is_err());
    let server = McpService::get_all_servers(state).unwrap()[&id].clone();
    actions::execute(Action::DeleteMcp(server), state, &AppType::Codex).unwrap();
    assert!(!McpService::get_all_servers(state)
        .unwrap()
        .contains_key(&id));
    let native =
        std::fs::read_to_string(cc_switch_core::codex_config::get_codex_config_path()).unwrap();
    assert!(!native.contains(&id));
    assert!(native.contains("updated-model"));

    let mut prompt = Form::prompt(None, AppType::Codex).unwrap();
    prompt.fields[0].value = "代码审查".into();
    prompt.fields[2].value = "# Review\n检查边界情况。".into();
    prompt.save(state).unwrap();
    let value = PromptService::get_prompts(state, AppType::Codex)
        .unwrap()
        .into_values()
        .find(|p| p.name == "代码审查")
        .unwrap();
    actions::execute(Action::TogglePrompt(value), state, &AppType::Codex).unwrap();
    assert_eq!(
        PromptService::get_current_file_content(AppType::Codex)
            .unwrap()
            .unwrap(),
        "# Review\n检查边界情况。"
    );
    let value = PromptService::get_prompts(state, AppType::Codex)
        .unwrap()
        .into_values()
        .find(|p| p.enabled)
        .unwrap();
    assert!(actions::execute(Action::DeletePrompt(value.clone()), state, &AppType::Codex).is_err());
    // The list may predate a native-file edit. Opening a form and changing only
    // its description must not restore the stale list's prompt content.
    let live = cc_switch_core::prompt_files::prompt_file_path(&AppType::Codex).unwrap();
    std::fs::write(&live, "External edit before opening").unwrap();
    let mut edit = Form::prompt(Some(value), AppType::Codex).unwrap();
    assert_eq!(edit.fields[2].value, "External edit before opening");
    edit.fields[1].value = "Updated description".into();
    edit.save(state).unwrap();
    assert_eq!(
        std::fs::read_to_string(&live).unwrap(),
        "External edit before opening"
    );
    let value = PromptService::get_prompts(state, AppType::Codex)
        .unwrap()
        .into_values()
        .find(|p| p.enabled)
        .unwrap();
    assert_eq!(value.content, "External edit before opening");
    let mut edit = Form::prompt(Some(value.clone()), AppType::Codex).unwrap();
    edit.fields[2].value = "My edit".into();
    std::fs::write(&live, "External edit").unwrap();
    assert!(
        edit.save(state).is_err(),
        "concurrent native prompt changes must survive"
    );
    assert_eq!(std::fs::read_to_string(&live).unwrap(), "External edit");
    assert!(actions::execute(Action::TogglePrompt(value), state, &AppType::Codex).is_err());
    assert_eq!(std::fs::read_to_string(&live).unwrap(), "External edit");
    let value = PromptService::get_prompts(state, AppType::Codex)
        .unwrap()
        .into_values()
        .find(|p| p.enabled)
        .unwrap();
    actions::execute(Action::TogglePrompt(value), state, &AppType::Codex).unwrap();
    let value = PromptService::get_prompts(state, AppType::Codex)
        .unwrap()
        .into_values()
        .find(|p| p.name == "代码审查")
        .unwrap();
    actions::execute(Action::DeletePrompt(value), state, &AppType::Codex).unwrap();

    let mut repo = Form::repo(None);
    repo.fields[0].value = "example".into();
    repo.fields[1].value = "test-skills".into();
    repo.save(state).unwrap();
    assert!(repo.save(state).is_err());
    let saved_repo = state
        .db
        .get_skill_repos()
        .unwrap()
        .into_iter()
        .find(|r| r.owner == "example")
        .unwrap();
    let mut updated_repo = saved_repo.clone();
    updated_repo.branch = "next".into();
    SkillService::upsert_repo(&state.db, &updated_repo).unwrap();
    assert!(SkillService::save_repo_checked(&state.db, &saved_repo, Some(&saved_repo)).is_err());
    assert!(actions::execute(Action::DeleteRepo(saved_repo), state, &AppType::Codex).is_err());
    actions::execute(Action::DeleteRepo(updated_repo), state, &AppType::Codex).unwrap();

    let dir = SkillService::get_installed_skill_dir("test-tui-skill").unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: Test\ndescription: Local test\n---\nTest skill",
    )
    .unwrap();
    let skill = cc_switch_core::app_config::InstalledSkill {
        id: "local:test-tui-skill".into(),
        name: "Test".into(),
        description: None,
        directory: "test-tui-skill".into(),
        repo_owner: None,
        repo_name: None,
        repo_branch: None,
        readme_url: None,
        apps: Default::default(),
        installed_at: 1,
        content_hash: None,
        updated_at: 0,
    };
    state.db.save_skill(&skill).unwrap();
    actions::execute(Action::ToggleSkill(skill.clone()), state, &AppType::Codex).unwrap();
    let native = SkillService::get_app_skills_dir(&AppType::Codex)
        .unwrap()
        .join("test-tui-skill/SKILL.md");
    assert!(native.exists());
    let viewed =
        actions::execute(Action::ReadSkill(skill.clone()), state, &AppType::Codex).unwrap();
    assert!(viewed.view.unwrap().1.contains("Test skill"));
    actions::execute(Action::DeleteSkill(skill), state, &AppType::Codex).unwrap();
    assert!(!native.exists());
    assert!(state
        .db
        .get_installed_skill("local:test-tui-skill")
        .unwrap()
        .is_none());
}

#[test]
fn navigation_filter_and_confirmation_target_visible_item() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut app = app();
    app.draft = None;
    let mut second = row();
    second.id = "second".into();
    second.name = "第二家".into();
    app.providers.push(second);
    app.key(key(KeyCode::Char('/')), &state).unwrap();
    for c in "第二".chars() {
        app.key(key(KeyCode::Char(c)), &state).unwrap();
    }
    app.key(key(KeyCode::Enter), &state).unwrap();
    assert_eq!(app.visible(), vec![1]);
    app.key(key(KeyCode::Char('d')), &state).unwrap();
    assert!(
        matches!(&app.confirm, Some(Confirm::Action(_, Action::DeleteProvider(p))) if p.id == "second")
    );
    app.key(key(KeyCode::Char('n')), &state).unwrap();
    assert!(app.pending.is_none());
    app.key(key(KeyCode::Enter), &state).unwrap();
    app.key(key(KeyCode::Char('y')), &state).unwrap();
    assert!(
        matches!(&app.pending, Some(Action::Cli(args)) if args == &vec!["provider", "switch", "second"])
    );
    app.pending = None;
    app.key(key(KeyCode::Esc), &state).unwrap();
    assert!(app.filter.is_empty());
    app.key(key(KeyCode::Char('3')), &state).unwrap();
    assert_eq!(app.page, Page::Mcp);
    app.pending = None;
    app.key(key(KeyCode::Char('a')), &state).unwrap();
    assert!(app.form.is_some());
    app.form.as_mut().unwrap().selected = 1;
    app.key(key(KeyCode::Enter), &state).unwrap();
    app.editor.as_mut().unwrap().insert("New");
    app.key(key(KeyCode::Enter), &state).unwrap();
    app.key(key(KeyCode::Esc), &state).unwrap();
    assert!(matches!(app.confirm, Some(Confirm::Discard(Discard::Form))));
    app.key(key(KeyCode::Char('n')), &state).unwrap();
    assert_eq!(app.form.as_ref().unwrap().fields[1].value, "New");
    app.status = "validation details".into();
    app.key(key(KeyCode::F(4)), &state).unwrap();
    assert_eq!(app.viewer.as_ref().unwrap().text, "validation details");
    app.key(key(KeyCode::Esc), &state).unwrap();
    app.busy = Some("保存".into());
    app.key(key(KeyCode::Char('q')), &state).unwrap();
    assert!(!app.quit);
    app.key(key(KeyCode::Char('?')), &state).unwrap();
    assert!(app.help);
}

#[test]
fn all_pages_render_at_terminal_sizes_without_exposing_credentials() {
    let mut app = app();
    app.draft = None;
    for id in ["member", "outside"] {
        let mut provider = row();
        provider.id = id.into();
        app.providers.push(provider);
    }
    app.data.mode = Some(cc_switch_core::mode::controller::AppModeView {
        mode: "stack",
        attached: true,
        route_provider_id: Some("test".into()),
        direct_provider_id: Some("test".into()),
    });
    app.data.stack = Some(cc_switch_core::mode::stack::StackView {
        active: true,
        members: ["test", "member"]
            .iter()
            .map(|id| cc_switch_core::mode::stack::StackMemberView {
                provider_id: (*id).into(),
                model_ids: vec!["group/model".into()],
                unpublished_reason: None,
                route: *id == "test",
                member_models: 1,
            })
            .collect(),
        ..Default::default()
    });
    for page in Page::NAV
        .into_iter()
        .chain([Page::Discover, Page::Repos, Page::Aggregation])
    {
        app.page = page;
        for (width, height) in [(120, 36), (88, 24), (80, 24), (48, 12), (10, 3)] {
            for nav in [true, false] {
                app.nav_focus = nav;
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
                let output: String = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|c| c.symbol())
                    .collect();
                assert!(!output.contains("secret"));
                if width >= 48 {
                    assert!(output.contains("CC-SWITCH"));
                }
                if width == 120 && height == 36 {
                    let text = output.replace(' ', "");
                    assert!(text.contains("本地路由"));
                    assert!(!text.contains("代理与聚合"));
                    if page == Page::Providers {
                        for label in ["使用模式：聚合", "聚合默认", "已加入聚合", "未加入聚合"]
                        {
                            assert!(text.contains(label), "missing {label}: {text}");
                        }
                    } else if page == Page::Aggregation {
                        assert!(text.contains("供应商›聚合成员"));
                    } else if page == Page::Proxy {
                        assert!(text.contains("全局共享"));
                        assert!(!text.contains("聚合成员") && !text.contains("出站代理"));
                    } else if page == Page::Config {
                        assert!(text.contains("出站代理"));
                    }
                }
            }
        }
    }
    app.page = Page::Mcp;
    app.form = Some(Form::mcp(None, AppType::Codex));
    app.form.as_mut().unwrap().fields[3].value = r#"{"env":{"TOKEN":"secret"}}"#.into();
    let mut terminal = Terminal::new(TestBackend::new(100, 26)).unwrap();
    terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
    let output: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(!output.contains("secret"));
}

#[test]
fn proxy_forms_validate_ranges_merge_external_changes_and_mask_credentials() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut listener = proxy::listener(&state).unwrap();
    let form::Kind::Listener(original) = listener.kind.clone() else {
        panic!()
    };
    listener.fields[1].value = "24001".into();
    let mut concurrent = original.clone();
    concurrent.enable_logging = !concurrent.enable_logging;
    concurrent.listen_address = "::1".into();
    let next = proxy::listener_value(&listener, concurrent.clone()).unwrap();
    assert_eq!(next.listen_address, "::1");
    assert_eq!(next.enable_logging, concurrent.enable_logging);
    assert_eq!(next.listen_port, 24001);
    concurrent.listen_port = 24002;
    assert!(proxy::listener_value(&listener, concurrent).is_err());
    for invalid in ["0", "65536", "abc", "-1"] {
        listener.fields[1].value = invalid.into();
        assert!(proxy::listener_value(&listener, original.clone()).is_err());
    }
    listener.fields[1].value = "24001".into();
    listener.fields[0].value = "https://localhost".into();
    assert!(proxy::listener_value(&listener, original).is_err());

    let mut params = proxy::parameters(&state, &AppType::Codex).unwrap();
    let form::Kind::ProxyParameters(original) = params.kind.clone() else {
        panic!()
    };
    let mut concurrent = original.clone();
    concurrent.circuit_failure_threshold = 17;
    concurrent.max_retries = 7;
    params.fields[2].value = "0".into();
    let next = proxy::parameter_value(&params, concurrent).unwrap();
    assert_eq!(next.max_retries, 7);
    assert_eq!(next.streaming_idle_timeout, 0);
    assert_eq!(next.circuit_failure_threshold, 17);
    for (index, invalid) in [
        (0, "11"),
        (1, "0"),
        (1, "121"),
        (2, "59"),
        (2, "601"),
        (3, "1201"),
    ] {
        let mut invalid_form = params.clone();
        invalid_form.fields[index].value = invalid.into();
        assert!(proxy::parameter_value(&invalid_form, original.clone()).is_err());
    }

    state
        .db
        .set_global_proxy_url(Some("socks5://user:secret@127.0.0.1:1080"))
        .unwrap();
    let mut app = app();
    app.draft = None;
    app.page = Page::Config;
    app.data = Data::load(&state, &AppType::Codex, Page::Config, 0);
    assert_eq!(app.data.outbound_proxy, Some(true));
    app.key(key(KeyCode::Char('o')), &state).unwrap();
    assert_eq!(app.form.as_ref().unwrap().fields.len(), 1);
    for open_editor in [false, true] {
        if open_editor {
            app.key(key(KeyCode::Enter), &state).unwrap();
        }
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
        let output: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(!output.contains("secret"));
        assert!(output.contains("********"));
    }
    app.key(key(KeyCode::F(2)), &state).unwrap();
    assert!(app.editor.as_ref().unwrap().reveal);
}

#[test]
fn aggregation_navigation_filters_members_and_confirms_mode_changes() {
    use cc_switch_core::mode::stack::{StackMemberView, StackView};
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut app = app();
    app.draft = None;
    app.key(key(KeyCode::Char('g')), &state).unwrap();
    assert_eq!(app.page, Page::Aggregation);
    assert_eq!(app.nav_index, Page::Providers.nav_index());
    app.pending = None;
    let mut other = row();
    other.id = "other".into();
    other.name = "Other member".into();
    app.providers.push(other);
    app.data.stack = Some(StackView {
        active: true,
        members: vec![StackMemberView {
            provider_id: "other".into(),
            model_ids: vec!["other/model".into()],
            unpublished_reason: None,
            route: true,
            member_models: 1,
        }],
        ..Default::default()
    });
    assert_eq!(app.visible(), vec![1, 0]);
    app.key(key(KeyCode::Char('v')), &state).unwrap();
    assert!(app.viewer.as_ref().unwrap().text.contains("other/model"));
    app.key(key(KeyCode::Esc), &state).unwrap();
    app.key(key(KeyCode::Char(' ')), &state).unwrap();
    assert!(matches!(
        &app.confirm,
        Some(Confirm::Action(
            _,
            Action::StackMember { enabled: false, .. }
        ))
    ));
    app.key(key(KeyCode::Char('n')), &state).unwrap();
    app.filter = "test".into();
    assert_eq!(app.visible(), vec![0]);
    app.key(key(KeyCode::Enter), &state).unwrap();
    app.key(key(KeyCode::Char('y')), &state).unwrap();
    assert!(
        matches!(&app.pending, Some(Action::Cli(args)) if args == &["proxy", "mode", "aggregation", "test"])
    );
    app.pending = None;
    app.key(key(KeyCode::Esc), &state).unwrap();
    app.key(key(KeyCode::Esc), &state).unwrap();
    assert_eq!(app.page, Page::Providers);
    for (page, expected) in [
        (Page::Providers, Intent::AggregateMode),
        (Page::Proxy, Intent::ProxyListener),
        (Page::Aggregation, Intent::ToggleMember),
    ] {
        assert!(keymap::bindings(page, &AppType::Agy)
            .iter()
            .any(|binding| binding.intent == expected));
    }
    let mut agy = App::with_apps(vec![AppType::Agy], 0);
    agy.page = Page::Providers;
    agy.nav_focus = false;
    agy.providers = app.providers.clone();
    agy.key(key(KeyCode::Char('u')), &state).unwrap();
    assert!(agy.confirm.is_some() && agy.pending.is_none());
    agy.key(key(KeyCode::Char('y')), &state).unwrap();
    assert!(
        matches!(&agy.pending, Some(Action::Cli(args)) if args == &["provider", "switch", agy.providers[0].id.as_str()])
    );
    app.page = Page::Providers;
    app.pending = None;
    app.selected = 1;
    app.key(key(KeyCode::Char('t')), &state).unwrap();
    assert!(
        matches!(&app.pending, Some(Action::CheckProvider(provider)) if provider.id == "other")
    );
    app.pending = None;
    app.key(key(KeyCode::Char('m')), &state).unwrap();
    assert!(matches!(&app.pending, Some(Action::FetchModels(provider)) if provider.id == "other"));
}

#[test]
fn provider_mode_keys_and_local_routing_controls_are_separate() {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let mut app = app();
    app.draft = None;
    for (code, mode) in [('A', "aggregation"), ('T', "route"), ('D', "direct")] {
        app.key(
            KeyEvent::new(KeyCode::Char(code), KeyModifiers::SHIFT),
            &state,
        )
        .unwrap();
        assert!(app.confirm.is_some());
        app.key(key(KeyCode::Char('y')), &state).unwrap();
        assert!(
            matches!(&app.pending, Some(Action::Cli(args)) if args == &["proxy", "mode", mode])
        );
        app.pending = None;
    }
    app.key(key(KeyCode::Char('d')), &state).unwrap();
    assert!(matches!(
        &app.confirm,
        Some(Confirm::Action(_, Action::DeleteProvider(_)))
    ));
    app.key(key(KeyCode::Char('n')), &state).unwrap();
    app.key(key(KeyCode::Char('6')), &state).unwrap();
    app.pending = None;
    for code in ['a', 't', 'd', 'g', 'A', 'T', 'D'] {
        app.key(key(KeyCode::Char(code)), &state).unwrap();
        assert_eq!(app.page, Page::Proxy);
        assert!(app.confirm.is_none() && app.pending.is_none() && app.form.is_none());
    }
    for (code, command) in [('s', "enable"), ('x', "disable")] {
        app.key(key(KeyCode::Char(code)), &state).unwrap();
        assert!(
            matches!(&app.confirm, Some(Confirm::Action(_, Action::Cli(args))) if args == &["proxy", command])
        );
        app.key(key(KeyCode::Char('n')), &state).unwrap();
    }
    for code in ['e', 'p', 'o'] {
        app.key(key(KeyCode::Char(code)), &state).unwrap();
        assert!(app.form.is_some());
        app.key(key(KeyCode::Esc), &state).unwrap();
    }
    app.key(key(KeyCode::Char('8')), &state).unwrap();
    app.pending = None;
    app.key(key(KeyCode::Char(']')), &state).unwrap();
    app.pending = None;
    assert_eq!(app.app(), AppType::Agy);
    app.key(key(KeyCode::Char('o')), &state).unwrap();
    assert!(matches!(
        &app.form.as_ref().unwrap().kind,
        form::Kind::Outbound(_)
    ));
    assert_eq!(app.form.as_ref().unwrap().fields.len(), 1);
}

#[test]
fn export_tui_preview_when_requested() {
    let Some(output) = std::env::var_os("CC_SWITCH_TUI_RENDER_DIR") else {
        return;
    };
    let output = std::path::PathBuf::from(output);
    std::fs::create_dir_all(&output).unwrap();
    let mut app = app();
    app.draft = None;
    app.providers[0].name = "主力供应商".into();
    for (id, name) in [
        ("backup", "备用供应商"),
        ("local", "本地开发"),
        ("official", "官方账号"),
    ] {
        let mut p = row();
        p.id = id.into();
        p.name = name.into();
        app.providers.push(p);
    }
    app.data.proxy = "监听地址       127.0.0.1:15721\n后台状态       运行中\n用量记录       关闭\n代理日志       关闭".into();
    app.data.outbound_proxy = Some(false);
    app.data.mode = Some(cc_switch_core::mode::controller::AppModeView {
        mode: "stack",
        attached: true,
        route_provider_id: Some("test".into()),
        direct_provider_id: Some("test".into()),
    });
    app.data.stack = Some(cc_switch_core::mode::stack::StackView {
        active: true,
        members: ["test", "backup"]
            .iter()
            .map(|id| cc_switch_core::mode::stack::StackMemberView {
                provider_id: (*id).into(),
                model_ids: vec!["group/shared-model".into()],
                unpublished_reason: None,
                route: *id == "test",
                member_models: 2,
            })
            .collect(),
        ..Default::default()
    });
    app.apps = AppType::all().collect();
    app.app_index = 1;
    for (name, page) in [
        ("home", Page::Home),
        ("providers", Page::Providers),
        ("proxy", Page::Proxy),
        ("aggregation", Page::Aggregation),
        ("config", Page::Config),
        ("mcp", Page::Mcp),
    ] {
        app.page = page;
        app.nav_index = page.nav_index();
        app.nav_focus = false;
        if page == Page::Mcp {
            app.form = Some(Form::mcp(None, AppType::Codex));
            app.form.as_mut().unwrap().fields[1].value = "Filesystem".into();
        }
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal.draw(|frame| ui::draw(frame, &app)).unwrap();
        let cells: Vec<_> = terminal.backend().buffer().content.iter().map(|c| json!({"text": c.symbol(), "fg": c.fg.to_string(), "bg": c.bg.to_string(), "bold": c.modifier.contains(ratatui::style::Modifier::BOLD)})).collect();
        std::fs::write(
            output.join(format!("{name}.json")),
            serde_json::to_vec(&json!({"width":120,"height":32,"cells":cells})).unwrap(),
        )
        .unwrap();
    }
}
