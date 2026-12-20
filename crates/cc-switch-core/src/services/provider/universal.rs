//! Universal-provider CRUD and explicit child synchronization.
//! Locking, per-app partial success and live projection retain the existing service semantics.
use super::{icon, live, ProviderService};
use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::UniversalProvider;
use crate::store::AppState;
use serde_json::Value;
use std::collections::HashMap;

fn parse_codex_child_config(config: &str) -> Result<toml_edit::DocumentMut, AppError> {
    let document = config
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| AppError::Config(format!("Invalid existing Codex config: {error}")))?;
    if let Some(providers) = document.get("model_providers") {
        let providers = providers
            .as_table_like()
            .ok_or_else(|| AppError::Config("Codex model_providers must be a table".into()))?;
        if providers
            .get("custom")
            .is_some_and(|item| item.as_table_like().is_none())
        {
            return Err(AppError::Config(
                "Codex model_providers.custom must be a table".into(),
            ));
        }
    }
    Ok(document)
}

impl ProviderService {
    /// 获取所有统一供应商
    pub fn list_universal(
        state: &AppState,
    ) -> Result<HashMap<String, UniversalProvider>, AppError> {
        state.db.get_all_universal_providers()
    }

    /// 获取单个统一供应商
    pub fn get_universal(
        state: &AppState,
        id: &str,
    ) -> Result<Option<UniversalProvider>, AppError> {
        state.db.get_universal_provider(id)
    }

    /// 添加或更新统一供应商（不自动同步，需手动调用 sync_universal_to_apps）
    pub fn upsert_universal(
        state: &AppState,
        provider: UniversalProvider,
    ) -> Result<bool, AppError> {
        icon::validate_icon(provider.icon.as_deref())?;
        // 保存统一供应商
        state.db.save_universal_provider(&provider)?;

        Ok(true)
    }

    /// 删除统一供应商
    pub fn delete_universal(state: &AppState, id: &str) -> Result<bool, AppError> {
        // 按稳定生成 ID 查找实际存在的子供应商，而不是只看当前 apps flags。
        // 否则「曾同步 → 关闭某应用仅保存 → 删除父项」会留下历史子项。
        let child_targets = [
            (AppType::Claude, format!("universal-claude-{id}")),
            (AppType::Codex, format!("universal-codex-{id}")),
        ];
        let existing_children = {
            let mut found = Vec::new();
            for (app, child_id) in &child_targets {
                if state.db.provider_exists(child_id, app)? {
                    found.push((app.clone(), child_id.clone()));
                }
            }
            found
        };

        Self::ensure_universal_children_deletable(state, &existing_children)?;
        for (app, child_id) in &existing_children {
            Self::delete(state, app.clone(), child_id)?;
        }

        state.db.delete_universal_provider(id)?;
        Ok(true)
    }

    fn ensure_universal_children_deletable(
        state: &AppState,
        children: &[(AppType, String)],
    ) -> Result<(), AppError> {
        let mut blocking = Vec::new();
        for (app, child_id) in children {
            if crate::mode::current::is_referenced(&state.db, app, child_id)? {
                blocking.push(format!("{} ({})", child_id, app.as_str()));
            }
        }
        if blocking.is_empty() {
            return Ok(());
        }
        Err(AppError::Message(format!(
            "无法删除统一供应商：以下子供应商正在使用中：{}",
            blocking.join("、")
        )))
    }

    /// 同步统一供应商到各应用
    pub fn sync_universal_to_apps(state: &AppState, id: &str) -> Result<bool, AppError> {
        let provider = state
            .db
            .get_universal_provider(id)?
            .ok_or_else(|| AppError::Message(format!("统一供应商 {id} 不存在")))?;
        // 子供应商经 save_provider 直接入库，不走保存校验，图标在这里把关
        icon::validate_icon(provider.icon.as_deref())?;

        // Reject disabled children that are in use before updating any sibling.
        let disabled = [
            (AppType::Claude, provider.apps.claude),
            (AppType::Codex, provider.apps.codex),
        ]
        .into_iter()
        .filter(|(_, enabled)| !enabled)
        .map(|(app, _)| {
            let child_id = format!("universal-{}-{id}", app.as_str());
            (app, child_id)
        })
        .collect::<Vec<_>>();
        Self::ensure_universal_children_deletable(state, &disabled)?;

        // Validate the later child's stored TOML before committing its sibling.
        // Re-read and validate under the app lock below too: a concurrent editor
        // may have changed it since this preflight.
        if provider.apps.codex {
            if let Some(existing) = state
                .db
                .get_provider_by_id(&format!("universal-codex-{id}"), &AppType::Codex)?
            {
                if let Some(config) = existing
                    .settings_config
                    .get("config")
                    .and_then(Value::as_str)
                {
                    parse_codex_child_config(config)?;
                }
            }
        }

        // Keep DB and live projections in sync independently per application:
        // one broken config file must not prevent the other app from being
        // updated, but it must still be reported instead of returning success.
        let mut live_failures = Vec::new();

        // 同步到 Claude
        if let Some(mut claude_provider) = provider.to_claude_provider() {
            let _guard = crate::mode::controller::lock_settled_blocking(state, &AppType::Claude)?;
            // 合并已有配置
            if let Some(existing) = state
                .db
                .get_provider_by_id(&claude_provider.id, &AppType::Claude)?
            {
                // Updating the shared key must retain the child's selected auth
                // header. Adding AUTH_TOKEN to an API_KEY child changes it to
                // Bearer authentication and leaves the old credential behind.
                let api_key_auth = existing
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.api_key_field.as_deref())
                    .map(|field| field == "ANTHROPIC_API_KEY")
                    .unwrap_or_else(|| {
                        let env = &existing.settings_config["env"];
                        env.get("ANTHROPIC_API_KEY").is_some()
                            && env.get("ANTHROPIC_AUTH_TOKEN").is_none()
                    });
                let mut merged = existing.settings_config.clone();
                Self::merge_json(&mut merged, &claude_provider.settings_config);
                if let Some(env) = merged["env"].as_object_mut() {
                    let (selected, other) = if api_key_auth {
                        ("ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN")
                    } else {
                        ("ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY")
                    };
                    env.remove(other);
                    env.insert(selected.into(), Value::String(provider.api_key.clone()));
                }
                claude_provider.settings_config = merged;
                // 已有子供应商的应用专属配置与排序不属于统一供应商管理的字段。
                claude_provider.meta = existing.meta;
                claude_provider.created_at = existing.created_at;
                claude_provider.sort_index = existing.sort_index;
                claude_provider.in_failover_queue = existing.in_failover_queue;
            }
            state.db.save_provider(&AppType::Claude, &claude_provider)?;
            Self::project_universal_child_to_live(
                state,
                AppType::Claude,
                &claude_provider.id,
                &mut live_failures,
            );
        } else {
            // 如果禁用了 Claude，走普通删除（含引用检查与切换锁）。
            let claude_id = format!("universal-claude-{id}");
            if state
                .db
                .get_provider_by_id(&claude_id, &AppType::Claude)?
                .is_some()
                || state
                    .db
                    .get_unreadable_provider(&AppType::Claude, &claude_id)?
                    .is_some()
            {
                Self::delete(state, AppType::Claude, &claude_id)?;
            }
        }

        // 同步到 Codex
        if let Some(mut codex_provider) = provider.to_codex_provider() {
            let _guard = crate::mode::controller::lock_settled_blocking(state, &AppType::Codex)?;
            // 合并已有配置
            if let Some(existing) = state
                .db
                .get_provider_by_id(&codex_provider.id, &AppType::Codex)?
            {
                let mut merged = existing.settings_config.clone();
                Self::merge_json(&mut merged, &codex_provider.settings_config);
                if let Some(config) = existing
                    .settings_config
                    .get("config")
                    .and_then(Value::as_str)
                {
                    let mut document = parse_codex_child_config(config)?;
                    let generated = codex_provider.settings_config["config"]
                        .as_str()
                        .unwrap_or_default()
                        .parse::<toml_edit::DocumentMut>()
                        .map_err(|error| {
                            AppError::Config(format!("Invalid generated Codex config: {error}"))
                        })?;
                    for key in ["model_provider", "model", "model_reasoning_effort"] {
                        document[key] = generated[key].clone();
                    }
                    for key in ["name", "base_url", "wire_api", "requires_openai_auth"] {
                        document["model_providers"]["custom"][key] =
                            generated["model_providers"]["custom"][key].clone();
                    }
                    merged["config"] = Value::String(document.to_string());
                }
                codex_provider.settings_config = merged;
                // 已有子供应商的应用专属配置与排序不属于统一供应商管理的字段。
                codex_provider.meta = existing.meta;
                codex_provider.created_at = existing.created_at;
                codex_provider.sort_index = existing.sort_index;
                codex_provider.in_failover_queue = existing.in_failover_queue;
            }
            state.db.save_provider(&AppType::Codex, &codex_provider)?;
            Self::project_universal_child_to_live(
                state,
                AppType::Codex,
                &codex_provider.id,
                &mut live_failures,
            );
        } else {
            let codex_id = format!("universal-codex-{id}");
            if state
                .db
                .get_provider_by_id(&codex_id, &AppType::Codex)?
                .is_some()
                || state
                    .db
                    .get_unreadable_provider(&AppType::Codex, &codex_id)?
                    .is_some()
            {
                Self::delete(state, AppType::Codex, &codex_id)?;
            }
        }

        // Retired child rows remain readable; syncing supported apps does not rewrite them.

        if live_failures.is_empty() {
            Ok(true)
        } else {
            Err(AppError::Message(format!(
                "统一供应商已保存到数据库，但以下应用的配置文件未能写入，仍是旧内容：{}。请重试同步，或切换一次该应用的供应商。",
                live_failures.join("、")
            )))
        }
    }

    /// Re-project a generated universal child only when it is the effective
    /// current provider for that app. Failures are collected by the caller so
    /// the other applications can continue syncing.
    fn project_universal_child_to_live(
        state: &AppState,
        app_type: AppType,
        child_id: &str,
        failures: &mut Vec<String>,
    ) {
        // 正在用的那家（代理模式下是代理路由）才需要重投影。
        let is_current = match crate::mode::current::provider_for(
            &state.db,
            &app_type,
            crate::mode::current::Purpose::InUse,
        ) {
            Ok(current) => current.as_deref() == Some(child_id),
            Err(err) => {
                log::warn!(
                    "读取 {} 当前供应商失败，跳过统一供应商的 live 重投影: {err}",
                    app_type.as_str()
                );
                failures.push(app_type.as_str().to_string());
                return;
            }
        };
        let proxy_mode = match crate::mode::current::is_proxy(&app_type) {
            Ok(proxy_mode) => proxy_mode,
            Err(error) => {
                log::warn!(
                    "读取 {} 模式失败，跳过统一供应商的 live 重投影: {error}",
                    app_type.as_str()
                );
                failures.push(app_type.as_str().to_string());
                return;
            }
        };
        if !is_current && !proxy_mode {
            return;
        }

        // The caller owns the application lock from the old-row read through
        // publication. Also reproject non-default Stack members in proxy mode.
        let written = state
            .db
            .get_provider_by_id(child_id, &app_type)
            .and_then(|provider| {
                let provider = provider.ok_or_else(|| {
                    AppError::InvalidInput(format!("Provider not found: {child_id}"))
                })?;
                live::sync_live_for_provider_respecting_mode(state, &app_type, &provider, None)
                    .map(|_| ())
            });
        if let Err(err) = written {
            log::warn!(
                "统一供应商同步后重写 {} live 配置失败: {err}",
                app_type.as_str()
            );
            failures.push(app_type.as_str().to_string());
        }
    }

    /// 递归合并 JSON：base 为底，patch 覆盖同名字段
    pub(super) fn merge_json(base: &mut serde_json::Value, patch: &serde_json::Value) {
        use serde_json::Value;

        match (base, patch) {
            (Value::Object(base_map), Value::Object(patch_map)) => {
                for (k, v_patch) in patch_map {
                    match base_map.get_mut(k) {
                        Some(v_base) => Self::merge_json(v_base, v_patch),
                        None => {
                            base_map.insert(k.clone(), v_patch.clone());
                        }
                    }
                }
            }
            // 其它类型：直接覆盖
            (base_val, patch_val) => {
                *base_val = patch_val.clone();
            }
        }
    }
}
