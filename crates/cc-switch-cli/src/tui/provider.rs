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
        validate_settings(&app, &base)?;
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
                json!({"package": "@ai-sdk/openai-compatible", "settings": {}, "models": {}})
            }
            AppType::Dsh => json!({"api": "openai-responses", "options": {}, "models": {}}),
            AppType::Agy => json!({"env": {}, "config": {}}),
        };
        let mut original = source
            .cloned()
            .unwrap_or_else(|| Provider::with_id(String::new(), String::new(), settings, None));
        if app == AppType::OpenCode && source.is_some() {
            let (settings, format) = cc_switch_core::opencode_config::provider_fragment(
                &original.id,
                &original.settings_config,
                original.opencode_config_format(),
            )
            .map_err(|error| error.to_string())?;
            original.settings_config = settings.clone();
            original
                .meta
                .get_or_insert_with(Default::default)
                .opencode_config_format = Some(format);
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
        validate_settings(&app, &base)?;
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
                    let (_, format) = cc_switch_core::opencode_config::provider_fragment(
                        &self.original.id,
                        settings,
                        self.provider.opencode_config_format(),
                    )
                    .unwrap_or((settings, cc_switch_core::provider::OpenCodeConfigFormat::V1));
                    let native = format == cc_switch_core::provider::OpenCodeConfigFormat::V2;
                    let root = if native { "providers" } else { "provider" };
                    if settings
                        .get(root)
                        .and_then(|value| value.get(&self.original.id))
                        .is_some()
                    {
                        path.extend([root, self.original.id.as_str()]);
                    }
                    native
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
                    && self
                        .provider
                        .settings_config
                        .pointer("/env/GEMINI_API_KEY")
                        .and_then(Value::as_str)
                        .is_some_and(|key| !key.trim().is_empty()) =>
                {
                    vec!["gateway", "defaultModel"]
                }
                _ => vec!["config", "model", "name"],
            },
        }
    }

    pub fn dirty(&self) -> bool {
        self.provider.name != self.original.name
            || self.provider.settings_config != self.base
            || serde_json::to_value(&self.provider.meta).unwrap()
                != serde_json::to_value(&self.original.meta).unwrap()
    }

    pub fn field_text(&self, field: usize) -> String {
        let settings = &self.provider.settings_config;
        match field {
            0 => self.provider.name.clone(),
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
                        .or_else(|| {
                            (field == 3 && self.app == AppType::Agy)
                                .then(|| {
                                    settings
                                        .pointer("/gateway/defaultModel")
                                        .and_then(Value::as_str)
                                        .or_else(|| {
                                            settings
                                                .pointer("/gateway/models/0")
                                                .and_then(Value::as_str)
                                        })
                                        .or_else(|| {
                                            settings
                                                .pointer("/config/model/name")
                                                .and_then(Value::as_str)
                                        })
                                        .or_else(|| {
                                            settings
                                                .pointer("/env/GEMINI_MODEL")
                                                .and_then(Value::as_str)
                                        })
                                })
                                .flatten()
                        })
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
                if field == 2 && self.app == AppType::Agy && !text.trim().is_empty() {
                    let legacy_model = next
                        .pointer("/config/model/name")
                        .and_then(Value::as_str)
                        .filter(|model| !model.is_empty())
                        .map(str::to_owned);
                    if let Some(model) = legacy_model {
                        let gateway = next
                            .as_object_mut()
                            .ok_or("供应商配置必须是 JSON 对象")?
                            .entry("gateway")
                            .or_insert_with(|| json!({}))
                            .as_object_mut()
                            .ok_or("网关必须是 JSON 对象")?;
                        if !gateway.contains_key("defaultModel") && !gateway.contains_key("models")
                        {
                            gateway.insert("defaultModel".into(), json!(model));
                            gateway.insert("models".into(), json!([model]));
                        }
                        if let Some(model_config) = next
                            .pointer_mut("/config/model")
                            .and_then(Value::as_object_mut)
                        {
                            model_config.remove("name");
                        }
                    }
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
                            let current_default = gateway
                                .get("defaultModel")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .or_else(|| {
                                    gateway
                                        .get("models")
                                        .and_then(Value::as_array)
                                        .and_then(|models| models.first())
                                        .and_then(Value::as_str)
                                        .map(str::to_owned)
                                });
                            gateway.remove("defaultModel");
                            // If editing created the sole model, clearing the
                            // field should remove that synthetic entry. Keep an
                            // existing multi-model catalog intact.
                            if gateway.get("models").and_then(Value::as_array).is_some_and(
                                |models| {
                                    models.len() == 1
                                        && models[0].as_str() == current_default.as_deref()
                                },
                            ) {
                                gateway.remove("models");
                            }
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
        validate_settings(&self.app, &next)?;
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
        if self.is_new {
            validate_settings(&self.app, &self.provider.settings_config)?;
            let editor = matches!(self.app, AppType::Claude | AppType::Codex).then(|| EditorSave {
                base: self.base.clone(),
                draft: Some(self.original.settings_config.clone()),
                on_conflict: Default::default(),
            });
            ProviderService::add_from_editor(
                state,
                self.app.clone(),
                self.provider.clone(),
                false,
                editor,
            )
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
        validate_settings(&self.app, &self.provider.settings_config)?;
        let editor = matches!(self.app, AppType::Claude | AppType::Codex).then(|| EditorSave {
            base: self.base.clone(),
            draft: None,
            on_conflict: Default::default(),
        });
        ProviderService::update_from_editor(
            state,
            self.app.clone(),
            None,
            self.provider.clone(),
            editor,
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

fn validate_settings(app: &AppType, settings: &Value) -> Result<(), String> {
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
        for key in ["options", "settings", "models"] {
            if settings.get(key).is_some_and(|value| !value.is_object()) {
                return Err(format!("{key} 必须是 JSON 对象"));
            }
        }
        if *app == AppType::OpenCode
            && cc_switch_core::opencode_config::provider_format(settings, None)
                == cc_switch_core::provider::OpenCodeConfigFormat::V2
        {
            cc_switch_core::opencode_config::validate_native_provider("草稿", settings)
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
