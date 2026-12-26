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
    if *app_type == AppType::OpenCode {
        crate::mode::opencode::validate_provider(&provider)?;
    } else if !crate::proxy::provider_router::provider_supports_failover(app_type, &provider) {
        return Err(match app_type {
            AppType::Codex => "Codex Official 账号卡不支持自动故障转移".to_string(),
            AppType::Agy => "此 AGY 供应商不支持自动故障转移".to_string(),
            _ => format!("此 {} 供应商不支持自动故障转移", app_type.as_str()),
        });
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
    fn failover_reports_the_rejected_agy_card() {
        let db = Database::memory().unwrap();
        let mut card = Provider::with_id("agy-card".into(), "AGY".into(), json!({"env":{}}), None);
        card.category = Some("official".into());
        db.save_provider(&AppType::Agy, &card).unwrap();
        let message = require_failover_provider(&db, &AppType::Agy, &card.id).unwrap_err();
        assert_eq!(message, "此 AGY 供应商不支持自动故障转移");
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

    #[test]
    fn queue_reorder_is_atomic_and_rejects_stale_or_duplicate_members() {
        let db = Database::memory().unwrap();
        for id in ["a", "b"] {
            let mut row = Provider::with_id(id.into(), id.into(), json!({}), None);
            row.in_failover_queue = true;
            db.save_provider(&AppType::Claude, &row).unwrap();
        }
        db.reorder_failover_queue(&AppType::Claude, &["b".into(), "a".into()])
            .unwrap();
        for ids in [
            vec!["a".into()],
            vec!["a".into(), "a".into()],
            vec!["a".into(), "unknown".into()],
        ] {
            assert!(db.reorder_failover_queue(&AppType::Claude, &ids).is_err());
            assert_eq!(
                db.get_failover_queue(&AppType::Claude)
                    .unwrap()
                    .iter()
                    .map(|item| item.provider_id.as_str())
                    .collect::<Vec<_>>(),
                ["b", "a"]
            );
        }
    }

    #[tokio::test]
    async fn status_marks_unobserved_accounts_unknown_and_omits_notes() {
        let state = crate::AppState::new(std::sync::Arc::new(Database::memory().unwrap()));
        let mut row = Provider::with_id("a".into(), "A".into(), json!({}), None);
        row.in_failover_queue = true;
        row.notes = Some("private-note".into());
        state.db.save_provider(&AppType::Claude, &row).unwrap();
        let report = super::status(&state, &AppType::Claude).await.unwrap();
        assert!(report["health"][0]["observation"].is_null());
        assert!(!report.to_string().contains("private-note"));
        assert_eq!(report["queue"][0]["providerId"], "a");
    }
}

pub async fn list(
    state: &AppState,
    app_type: &str,
) -> Result<(Vec<FailoverQueueItem>, bool), String> {
    let app_enum = require_failover_app(app_type)?;
    let _prune_guard = if matches!(app_enum, AppType::Codex | AppType::OpenCode) {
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

pub async fn reorder(state: &AppState, app: &AppType, ids: &[String]) -> Result<(), String> {
    require_failover_app(app.as_str())?;
    let _guard = crate::mode::controller::lock_settled(state, app)
        .await
        .map_err(|e| e.to_string())?;
    for id in ids {
        require_failover_provider(&state.db, app, id)?;
    }
    state
        .db
        .reorder_failover_queue(app, ids)
        .map_err(|e| e.to_string())
}

/// Read-only, secret-free status also usable while the desktop/daemon is away.
/// Health is the persisted observation, not a live half-open permit snapshot.
pub async fn status(state: &AppState, app: &AppType) -> Result<serde_json::Value, String> {
    require_failover_app(app.as_str())?;
    let mut queue = state
        .db
        .get_failover_queue(app)
        .map_err(|e| e.to_string())?;
    let mut health = Vec::new();
    for item in &mut queue {
        item.provider_notes = None;
        let observation = state
            .db
            .get_provider_health(&item.provider_id, app)
            .await
            .map_err(|e| e.to_string())?;
        let observed =
            observation.last_success_at.is_some() || observation.last_failure_at.is_some();
        health.push(serde_json::json!({ "providerId": item.provider_id,
            "observation": observed.then(|| serde_json::json!({"isHealthy":observation.is_healthy,"consecutiveFailures":observation.consecutive_failures,"lastSuccessAt":observation.last_success_at,"lastFailureAt":observation.last_failure_at,"updatedAt":observation.updated_at})) }));
    }
    Ok(serde_json::json!({ "schemaVersion": 1, "app": app.as_str(),
        "enabled": enabled(state, app.as_str()).await?, "queue": queue, "health": health,
        "healthSource": "persisted_observation", "aggregation": crate::mode::stack::stack_mode_now(app) }))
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
    let proxy_enabled = crate::mode::current::is_proxy(&app_enum).map_err(|e| e.to_string())?;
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
    if crate::mode::stack::stack_mode_now(&app_enum) {
        return Err("聚合模式使用模型池自己的重试链；请先切换到路由模式再开启队列故障转移".into());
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
