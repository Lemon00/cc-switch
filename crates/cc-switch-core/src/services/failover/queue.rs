use crate::{
    app_config::AppType, database::FailoverQueueItem, provider::Provider, store::AppState,
};
use std::str::FromStr;

fn require_failover_app(app_type: &str) -> Result<AppType, String> {
    let app = AppType::from_str(app_type).map_err(|error| format!("无效的应用类型: {error}"))?;
    if !app.supports_local_proxy() {
        return Err(format!("{} 不支持故障转移", app.as_str()));
    }
    Ok(app)
}

fn require_failover_provider(
    db: &crate::database::Database,
    app_type: &AppType,
    provider_id: &str,
) -> Result<Provider, String> {
    let provider = db
        .get_provider_by_id(provider_id, app_type)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("供应商不存在: {provider_id}"))?;
    if !crate::proxy::provider_router::provider_supports_failover(app_type, &provider) {
        return Err("Codex Official 账号卡不支持自动故障转移".to_string());
    }
    Ok(provider)
}

#[cfg(test)]
mod tests {
    use super::{require_failover_app, require_failover_provider};
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta};
    use serde_json::json;

    #[test]
    fn failover_rejects_apps_without_a_proxy_data_plane() {
        assert!(require_failover_app("claude").is_ok());
        assert!(require_failover_app("pi").is_err());
    }

    #[test]
    fn failover_rejects_codex_official_account_cards() {
        let db = Database::memory().expect("memory db");
        let mut official = Provider::with_id(
            "official-a".to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        official.category = Some("official".to_string());
        official.meta = Some(ProviderMeta {
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".to_string()),
                account_id: Some("account-a".to_string()),
            }),
            ..Default::default()
        });
        db.save_provider(&AppType::Codex, &official)
            .expect("save official");

        assert!(require_failover_provider(&db, &AppType::Codex, &official.id).is_err());
    }
}

pub async fn list(
    state: &AppState,
    app_type: &str,
) -> Result<(Vec<FailoverQueueItem>, bool), String> {
    let app_enum = require_failover_app(app_type)?;
    let _prune_guard = if app_enum == AppType::Codex {
        Some(
            crate::mode::controller::lock_settled(state, &app_enum)
                .await
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let db = state.db.clone();
    let app = app_enum.clone();
    let queue = tokio::task::spawn_blocking(move || {
        db.project_failover_queue(&app, |item, provider| {
            let unsupported = provider.is_some_and(|p| {
                !crate::proxy::provider_router::provider_supports_failover(&app, p)
            });
            (item, unsupported)
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let mut kept = Vec::with_capacity(queue.len());
    let mut pruned = false;
    for (item, unsupported) in queue {
        if !unsupported {
            kept.push(item);
            continue;
        }
        match state
            .proxy_service
            .remove_from_failover_queue(&app_enum, &item.provider_id)
            .await
        {
            Ok(()) => pruned = true,
            Err(error) => log::warn!(
                "[Failover] 清理不支持故障转移的队列项失败: app={}, provider={}, error={error}",
                app_enum.as_str(),
                item.provider_id,
            ),
        }
    }
    Ok((kept, pruned))
}

pub fn available(state: &AppState, app_type: &str) -> Result<Vec<Provider>, String> {
    let app_enum = require_failover_app(app_type)?;
    let providers = state
        .db
        .get_available_providers_for_failover(&app_enum)
        .map_err(|e| e.to_string())?;
    Ok(providers
        .into_iter()
        .filter(|provider| {
            crate::proxy::provider_router::provider_supports_failover(&app_enum, provider)
        })
        .collect())
}

pub async fn add(state: &AppState, app_type: &str, provider_id: &str) -> Result<(), String> {
    let app_enum = require_failover_app(app_type)?;
    let _guard = crate::mode::controller::lock_settled(state, &app_enum)
        .await
        .map_err(|e| e.to_string())?;
    require_failover_provider(&state.db, &app_enum, provider_id)?;
    state
        .db
        .add_to_failover_queue(&app_enum, provider_id)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn remove(state: &AppState, app_type: &str, provider_id: &str) -> Result<(), String> {
    let app_enum = require_failover_app(app_type)?;
    let _guard = crate::mode::controller::lock_settled(state, &app_enum)
        .await
        .map_err(|e| e.to_string())?;
    state
        .proxy_service
        .remove_from_failover_queue(&app_enum, provider_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn enabled(state: &AppState, app_type: &str) -> Result<bool, String> {
    let app_enum = require_failover_app(app_type)?;
    state
        .db
        .get_proxy_config_for_app(&app_enum)
        .await
        .map(|config| config.auto_failover_enabled)
        .map_err(|e| e.to_string())
}

/// Notify once, after persistence, while still holding the mode operation lock.
pub async fn set_enabled(
    state: &AppState,
    app_type: &str,
    enabled: bool,
    notify: impl FnOnce(Option<&str>),
) -> Result<(), String> {
    let app_enum = require_failover_app(app_type)?;
    log::info!(
        "[Failover] Setting auto_failover_enabled: app_type='{app_type}', enabled={enabled}"
    );

    let _guard = crate::mode::controller::lock_settled(state, &app_enum)
        .await
        .map_err(|e| e.to_string())?;
    let proxy_enabled = crate::mode::current::is_proxy(&app_enum);
    if !enabled {
        state
            .db
            .commit_failover_flags(&app_enum, proxy_enabled, None)
            .map_err(|e| e.to_string())?;
        notify(None);
        return Ok(());
    }
    if !proxy_enabled {
        return Err("需要先让该应用进入路由模式，再开启故障转移".to_string());
    }
    // Read only the queue, strictly: a corrupt member is not an empty queue,
    // and an unrelated corrupt row must not prevent enabling a healthy one.
    let members = state
        .db
        .get_strict_failover_members(&app_enum)
        .map_err(|e| e.to_string())?;
    let (p1, seed) = match members.into_values().find(|provider| {
        crate::proxy::provider_router::provider_supports_failover(&app_enum, provider)
    }) {
        Some(provider) => (provider.id, false),
        None => {
            let id = crate::mode::current::provider_for(
                &state.db,
                &app_enum,
                crate::mode::current::Purpose::InUse,
            )
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "故障转移队列为空，且未设置当前供应商，无法开启故障转移".to_string())?;
            require_failover_provider(&state.db, &app_enum, &id)?;
            (id, true)
        }
    };
    crate::mode::controller::enable_failover_locked(state, &app_enum, &p1, seed).await?;
    notify(Some(&p1));
    Ok(())
}
