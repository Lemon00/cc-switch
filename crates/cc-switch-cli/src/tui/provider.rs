use cc_switch_core::provider::Provider;
use cc_switch_core::services::provider::EditorSave;
use cc_switch_core::{AppState, AppType, ProviderService};
use serde_json::{json, Value};
use toml_edit::{value, DocumentMut, Item};

pub(super) const FIELDS: &[&str] = &[
    "名称",
    "API 地址",
    "API Key",
    "模型",
    "原始配置 JSON（含凭据）",
    "Codex config.toml",
    "代理推理参数 JSON",
];

#[derive(Clone)]
pub(super) struct ProviderDraft {
    pub original: Provider,
    pub provider: Provider,
    pub base: Value,
    pub app: AppType,
    pub field: usize,
    pub is_new: bool,
}

impl ProviderDraft {
    pub fn open(state: &AppState, app: AppType, id: &str) -> Result<Self, String> {
        let original = state
            .db
            .get_provider_by_id(id, &app)
            .map_err(|e| e.to_string())?
            .ok_or("供应商已被删除，请刷新列表")?;
        let base = if matches!(app, AppType::Claude | AppType::Codex) {
            let category =
                ProviderService::editor_category(state, &app, Some(id), original.category.clone())
                    .map_err(|e| e.to_string())?;
            ProviderService::editor_view_with_meta(
                state,
                app.clone(),
                &original.settings_config,
                category.as_deref(),
                Some(id),
                original.meta.as_ref(),
            )
            .map_err(|e| e.to_string())?
            .settings
        } else {
            original.settings_config.clone()
        };
        validate_settings(&app, &original.id, &base)?;
        let mut provider = original.clone();
        provider.settings_config = base.clone();
        Ok(Self {
            original,
            provider,
            base,
            app,
            field: 0,
            is_new: false,
        })
    }

    pub fn create(
        state: &AppState,
        app: AppType,
        source: Option<&Provider>,
    ) -> Result<Self, String> {
        let settings = match app {
            AppType::Codex => {
                json!({"auth": {}, "config": "model_provider = \"custom\"\nmodel = \"\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"\"\nwire_api = \"responses\"\n"})
            }
            AppType::Claude => json!({"env": {}}),
            AppType::OpenCode => {
                json!({"package": "aisdk:@ai-sdk/openai-compatible", "settings": {}, "models": {}})
            }
            AppType::Dsh => json!({"api": "openai-responses", "options": {}, "models": {}}),
            AppType::Agy => json!({"env": {}, "config": {}}),
        };
        let mut original = source
            .cloned()
            .unwrap_or_else(|| Provider::with_id(String::new(), String::new(), settings, None));
        if app == AppType::OpenCode && source.is_some() {
            let settings = cc_switch_core::opencode_config::provider_fragment(
                &original.id,
                &original.settings_config,
            )
            .map_err(|error| error.to_string())?;
            original.settings_config = settings.clone();
        }
        original.id = super::data::new_id();
        original.name = source
            .map(|p| format!("{} 副本", p.name))
            .unwrap_or_default();
        original.sort_index = None;
        let base = if matches!(app, AppType::Claude | AppType::Codex) {
            ProviderService::editor_view_with_meta(
                state,
                app.clone(),
                &original.settings_config,
                original.category.as_deref(),
                None,
                original.meta.as_ref(),
            )
            .map_err(|e| e.to_string())?
            .settings
        } else {
            original.settings_config.clone()
        };
        validate_settings(&app, &original.id, &base)?;
        let mut provider = original.clone();
        provider.settings_config = base.clone();
        Ok(Self {
            original,
            provider,
            base,
            app,
            field: 0,
            is_new: true,
        })
    }

    pub fn field_count(&self) -> usize {
        if self.app == AppType::Codex {
            FIELDS.len()
        } else {
            5
        }
    }

    pub fn field_label(&self, field: usize) -> &str {
        if field == 3 && self.app.is_additive_mode() {
            "模型配置 JSON"
        } else {
            FIELDS[field]
        }
    }

    pub fn field_multiline(&self, field: usize) -> bool {
        field >= 4 || (field == 3 && self.app.is_additive_mode())
    }

    fn field_path(&self, field: usize) -> Vec<&str> {
        let settings = &self.provider.settings_config;
        match self.app {
            AppType::Claude => vec![
                "env",
                match field {
                    1 => "ANTHROPIC_BASE_URL",
                    2 if settings.pointer("/env/ANTHROPIC_AUTH_TOKEN").is_some() => {
                        "ANTHROPIC_AUTH_TOKEN"
                    }
                    2 if settings.pointer("/env/ANTHROPIC_API_KEY").is_some() => {
                        "ANTHROPIC_API_KEY"
                    }
                    2 => "ANTHROPIC_AUTH_TOKEN",
                    _ => "ANTHROPIC_MODEL",
                },
            ],
            AppType::OpenCode | AppType::Dsh => {
                let mut path = Vec::new();
                let native = if self.app == AppType::OpenCode {
                    // A declaration may itself carry a providers extension. Only
                    // descend when the core parser selected a nested fragment.
                    if cc_switch_core::opencode_config::provider_fragment(
                        &self.original.id,
                        settings,
                    )
                    .is_ok_and(|fragment| !std::ptr::eq(fragment, settings))
                    {
                        path.extend(["providers", self.original.id.as_str()]);
                    }
                    true
                } else {
                    false
                };
                if field == 3 {
                    path.push("models");
                } else {
                    path.extend([
                        if native { "settings" } else { "options" },
                        if field == 1 { "baseURL" } else { "apiKey" },
                    ]);
                }
                path
            }
            _ => match field {
                1 => vec!["env", "GOOGLE_GEMINI_BASE_URL"],
                2 => vec!["env", "GEMINI_API_KEY"],
                _ if self.app == AppType::Agy
                    && !cc_switch_core::services::provider::agy_direct::is_official(
                        &self.provider,
                    ) =>
                {
                    vec!["gateway", "defaultModel"]
                }
                _ => vec!["config", "model", "name"],
            },
        }
    }

    pub fn dirty(&self) -> bool {
        self.provider.name != self.original.name
            || if self.app == AppType::OpenCode {
                !cc_switch_core::opencode_config::same_provider_settings(
                    &self.provider.id,
                    &self.provider.settings_config,
                    &self.base,
                )
            } else {
                self.provider.settings_config != self.base
            }
            || serde_json::to_value(&self.provider.meta).unwrap()
                != serde_json::to_value(&self.original.meta).unwrap()
    }

    pub fn field_text(&self, field: usize) -> String {
        let settings = &self.provider.settings_config;
        match field {
            0 => self.provider.name.clone(),
            3 if self.app == AppType::Agy => crate::provider_display::agy_model(&self.provider),
            1..=3 if self.app == AppType::Codex => {
                if field == 2 {
                    return settings
                        .pointer("/auth/OPENAI_API_KEY")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .into();
                }
                let doc = config_doc(settings).expect("validated draft TOML");
                if field == 3 {
                    doc.get("model")
                        .and_then(Item::as_str)
                        .unwrap_or_default()
                        .into()
                } else {
                    let route = doc
                        .get("model_provider")
                        .and_then(Item::as_str)
                        .unwrap_or("openai");
                    doc.get("model_providers")
                        .and_then(|p| p.get(route))
                        .and_then(|p| p.get("base_url"))
                        .and_then(Item::as_str)
                        .unwrap_or_default()
                        .into()
                }
            }
            1..=3 => {
                let field_value = self
                    .field_path(field)
                    .into_iter()
                    .try_fold(settings, |node, key| node.get(key));
                if field == 3 && self.app.is_additive_mode() {
                    serde_json::to_string_pretty(field_value.unwrap_or(&json!({})))
                        .unwrap_or_default()
                } else {
                    field_value
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .unwrap_or_default()
                        .into()
                }
            }
            4 => serde_json::to_string_pretty(settings).unwrap_or_default(),
            5 => settings
                .get("config")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into(),
            6 => serde_json::to_string_pretty(
                &serde_json::to_value(self.provider.meta.clone().unwrap_or_default()).unwrap()
                    ["codexChatReasoning"],
            )
            .unwrap_or_default(),
            _ => String::new(),
        }
    }

    pub fn apply_field(&mut self, field: usize, text: &str) -> Result<(), String> {
        // Do not rewrite untouched values (in particular native/managed auth).
        if text == self.field_text(field) {
            return Ok(());
        }
        if field == 0 {
            if text.trim().is_empty() {
                return Err("名称不能为空".into());
            }
            self.provider.name = text.trim().into();
            return Ok(());
        }
        if field == 6 {
            let reasoning = super::form::parse_json(text)?;
            if !reasoning.is_object() && !reasoning.is_null() {
                return Err("推理参数必须是 JSON 对象或 null".into());
            }
            let mut meta =
                serde_json::to_value(self.provider.meta.clone().unwrap_or_default()).unwrap();
            meta["codexChatReasoning"] = reasoning;
            self.provider.meta =
                Some(serde_json::from_value(meta).map_err(|_| "推理参数的字段类型不正确")?);
            return Ok(());
        }
        let mut next = self.provider.settings_config.clone();
        match field {
            4 => {
                next = serde_json::from_str(text).map_err(|e| {
                    format!("JSON 格式错误：第 {} 行，第 {} 列", e.line(), e.column())
                })?
            }
            5 => {
                next["config"] = json!(text);
            }
            1..=3 if self.app == AppType::Codex => {
                if field == 2 {
                    set_json_text(&mut next, &["auth", "OPENAI_API_KEY"], text)?;
                } else {
                    let mut doc = config_doc(&next)?;
                    if field == 3 {
                        if text.is_empty() {
                            doc.remove("model");
                        } else {
                            doc["model"] = value(text);
                        }
                    } else {
                        let route = doc
                            .get("model_provider")
                            .and_then(Item::as_str)
                            .ok_or("此配置未选择自定义供应商，请先在 TOML 中设置 model_provider")?
                            .to_owned();
                        let table = doc
                            .get_mut("model_providers")
                            .and_then(|p| p.get_mut(&route))
                            .and_then(Item::as_table_like_mut)
                            .ok_or("找不到所选供应商的 TOML 表，请在原始 TOML 中编辑地址")?;
                        if text.is_empty() {
                            table.remove("base_url");
                        } else {
                            table.insert("base_url", value(text));
                        }
                    }
                    next["config"] = json!(doc.to_string());
                }
            }
            1..=3 => {
                let path = self.field_path(field);
                if field == 3 && self.app.is_additive_mode() {
                    let models = super::form::parse_json(text)?;
                    if !models.is_object() {
                        return Err("模型配置必须是 JSON 对象".into());
                    }
                    let mut node = &mut next;
                    for &key in &path {
                        node = node
                            .as_object_mut()
                            .ok_or("模型配置的父节点必须是 JSON 对象")?
                            .entry(key.to_owned())
                            .or_insert_with(|| json!({}));
                    }
                    *node = models;
                } else {
                    set_json_text(&mut next, &path, text)?;
                }
                if field == 3 && self.app == AppType::Agy {
                    if path.first() == Some(&"gateway") {
                        if let Some(model) = next
                            .pointer_mut("/config/model")
                            .and_then(Value::as_object_mut)
                        {
                            model.remove("name");
                        }
                        let gateway = next["gateway"]
                            .as_object_mut()
                            .ok_or("网关必须是 JSON 对象")?;
                        if text.is_empty() {
                            // The catalog is an independent allowlist, even for a single model.
                            gateway.remove("defaultModel");
                        } else {
                            let models = gateway
                                .entry("models")
                                .or_insert_with(|| json!([]))
                                .as_array_mut()
                                .ok_or("网关模型必须是数组")?;
                            if !models.iter().any(|model| model.as_str() == Some(text)) {
                                models.push(json!(text));
                            }
                            gateway.insert("defaultModel".into(), json!(text));
                        }
                    }
                    if let Some(env) = next.get_mut("env").and_then(Value::as_object_mut) {
                        env.remove("GEMINI_MODEL");
                    }
                }
            }
            _ => return Err("未知字段".into()),
        }
        validate_settings(&self.app, &self.provider.id, &next)?;
        self.provider.settings_config = next;
        Ok(())
    }

    pub fn save(&self, state: &AppState) -> Result<(), String> {
        if !self.is_new && !self.dirty() {
            return Ok(());
        }
        if self.provider.name.trim().is_empty() {
            return Err("名称不能为空".into());
        }
        let _guard =
            super::super::lock_proxy_control(&super::super::app_dir().join("cli-control.lock"))?;
        let mut provider = self.provider.clone();
        if self.app == AppType::Dsh && (self.is_new || provider.name != self.original.name) {
            set_json_text(&mut provider.settings_config, &["name"], &provider.name)?;
        }
        if self.is_new {
            validate_settings(&self.app, &self.provider.id, &self.provider.settings_config)?;
            let editor = matches!(self.app, AppType::Claude | AppType::Codex).then(|| EditorSave {
                base: self.base.clone(),
                draft: Some(self.original.settings_config.clone()),
                on_conflict: Default::default(),
            });
            ProviderService::add_from_editor(state, self.app.clone(), provider, false, editor)
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        let current = state
            .db
            .get_provider_by_id(&self.original.id, &self.app)
            .map_err(|e| e.to_string())?
            .ok_or("供应商已被删除，无法保存")?;
        if serde_json::to_value(&current).unwrap() != serde_json::to_value(&self.original).unwrap()
        {
            return Err("供应商已被其他窗口修改；请取消草稿并重新打开后编辑".into());
        }
        validate_settings(&self.app, &self.provider.id, &self.provider.settings_config)?;
        let editor = matches!(self.app, AppType::Claude | AppType::Codex).then(|| EditorSave {
            base: self.base.clone(),
            draft: None,
            on_conflict: Default::default(),
        });
        ProviderService::update_from_editor_checked(
            state,
            self.app.clone(),
            None,
            provider,
            editor,
            Some(&self.original),
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn config_doc(settings: &Value) -> Result<DocumentMut, String> {
    settings
        .get("config")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .parse::<DocumentMut>()
        .map_err(|_| "TOML 格式错误，请修正后再保存".into())
}

fn validate_settings(app: &AppType, provider_id: &str, settings: &Value) -> Result<(), String> {
    if !settings.is_object() {
        return Err("配置必须是 JSON 对象".into());
    }
    if *app == AppType::Codex {
        if !settings.get("auth").is_some_and(Value::is_object) {
            return Err("Codex auth 必须是 JSON 对象".into());
        }
        if settings
            .get("config")
            .is_some_and(|v| !v.is_string() && !v.is_null())
        {
            return Err("Codex config 必须是 TOML 字符串".into());
        }
        config_doc(settings)?;
    } else if app.is_additive_mode() {
        let fields: &[&str] = if *app == AppType::OpenCode {
            &["settings", "models"]
        } else {
            &["options", "models"]
        };
        for key in fields {
            if settings.get(key).is_some_and(|value| !value.is_object()) {
                return Err(format!("{key} 必须是 JSON 对象"));
            }
        }
        if *app == AppType::OpenCode {
            let fragment =
                cc_switch_core::opencode_config::provider_fragment(provider_id, settings)
                    .map_err(|error| error.to_string())?;
            cc_switch_core::opencode_config::validate_native_provider(provider_id, fragment)
                .map_err(|error| error.to_string())?;
        }
    } else {
        if settings.get("env").is_some_and(|v| !v.is_object()) {
            return Err("env 必须是 JSON 对象".into());
        }
        for path in ["/config", "/config/model"] {
            if settings
                .pointer(path)
                .is_some_and(|v| !v.is_object() && !v.is_null())
            {
                return Err(format!("{path} 必须是 JSON 对象"));
            }
        }
        for path in [
            "/env/ANTHROPIC_BASE_URL",
            "/env/ANTHROPIC_AUTH_TOKEN",
            "/env/ANTHROPIC_API_KEY",
            "/env/ANTHROPIC_MODEL",
            "/env/GEMINI_API_KEY",
            "/env/GOOGLE_GEMINI_BASE_URL",
            "/env/GEMINI_MODEL",
            "/config/model/name",
        ] {
            if settings
                .pointer(path)
                .is_some_and(|v| !v.is_string() && !v.is_null())
            {
                return Err(format!("{path} 必须是字符串"));
            }
        }
    }
    Ok(())
}

fn set_json_text(root: &mut Value, path: &[&str], text: &str) -> Result<(), String> {
    let mut node = root;
    for key in &path[..path.len() - 1] {
        if node.is_null() {
            *node = json!({});
        }
        let object = node
            .as_object_mut()
            .ok_or("字段父节点必须是 JSON 对象，请编辑原始 JSON")?;
        node = object.entry((*key).to_owned()).or_insert_with(|| json!({}));
    }
    if node.is_null() {
        *node = json!({});
    }
    let object = node
        .as_object_mut()
        .ok_or("字段父节点必须是 JSON 对象，请编辑原始 JSON")?;
    let key = path[path.len() - 1];
    if text.is_empty() {
        object.remove(key);
    } else {
        object.insert(key.into(), json!(text));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_settings;
    use cc_switch_core::app_config::AppType;
    use cc_switch_core::database::Database;
    use cc_switch_core::provider::Provider;
    use serde_json::json;

    #[test]
    fn opencode_field_edits_target_the_same_declaration_as_validation() {
        let fragment = json!({"package":"aisdk:@ai-sdk/openai-compatible", "settings":{"baseURL":"old"},"providers":{"own":{"settings":{"baseURL":"extension"}}}});
        for settings in [fragment.clone(), json!({"providers":{"own":fragment}})] {
            let p = Provider::with_id("own".into(), "Provider".into(), settings.clone(), None);
            let mut draft = super::ProviderDraft {
                original: p.clone(),
                provider: p,
                base: settings,
                app: AppType::OpenCode,
                field: 1,
                is_new: false,
            };
            assert_eq!(draft.field_text(1), "old");
            draft.apply_field(1, "https://new.test/v1").unwrap();
            let saved = cc_switch_core::opencode_config::provider_fragment(
                "own",
                &draft.provider.settings_config,
            )
            .unwrap();
            assert_eq!(saved["settings"]["baseURL"], "https://new.test/v1");
            assert_eq!(
                saved["providers"]["own"]["settings"]["baseURL"],
                "extension"
            );
        }
    }

    #[test]
    fn opencode_draft_detects_model_order_in_fragments_and_full_configs() {
        let fragment = json!({"models":{"one":{},"two":{}},"settings":{"a":1,"b":2}});
        for settings in [fragment.clone(), json!({"providers":{"own":fragment}})] {
            let p = Provider::with_id("own".into(), "Provider".into(), settings.clone(), None);
            let mut draft = super::ProviderDraft {
                original: p.clone(),
                provider: p,
                base: settings,
                app: AppType::OpenCode,
                field: 3,
                is_new: false,
            };
            assert!(!draft.dirty());
            draft.apply_field(3, r#"{"two":{},"one":{}}"#).unwrap();
            assert!(draft.dirty());
            draft.apply_field(3, r#"{"one":{},"two":{}}"#).unwrap();
            assert!(!draft.dirty());
        }
    }

    #[test]
    fn opencode_validate_settings_uses_real_provider_id_and_saves_fragment() {
        let declaration = json!({
            "package": "aisdk:@ai-sdk/openai-compatible",
            "settings": {"baseURL": "https://example.test/v1"},
            "models": {"m": {"modelID": "m"}}
        });
        let full = json!({"providers": {"real-id": declaration.clone()}});

        // Full config keyed by the provider's actual ID must pass TUI pre-validation.
        validate_settings(&AppType::OpenCode, "real-id", &full).unwrap();
        validate_settings(&AppType::OpenCode, "real-id", &declaration).unwrap();

        // A full config that only contains another provider ID must not pass, and
        // the error must refer to the actual provider ID rather than a placeholder.
        let other_full = json!({"providers": {"other-id": declaration.clone()}});
        let err = validate_settings(&AppType::OpenCode, "real-id", &other_full).unwrap_err();
        assert!(err.contains("real-id"), "{err}");
        assert!(!err.contains("草稿"), "{err}");

        // Legacy V1 root remains rejected.
        let legacy = json!({"provider": {"real-id": declaration.clone()}});
        assert!(validate_settings(&AppType::OpenCode, "real-id", &legacy).is_err());

        // The backend save path accepts the same input and persists the fragment.
        let db = Database::memory().unwrap();
        let provider = Provider::with_id("real-id".into(), "Real".into(), full, None);
        db.save_provider(&AppType::OpenCode, &provider).unwrap();
        let stored = db
            .get_provider_by_id("real-id", &AppType::OpenCode)
            .unwrap()
            .expect("saved provider exists");
        assert_eq!(stored.settings_config, declaration);
    }
}
