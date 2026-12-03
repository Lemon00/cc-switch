//! 故障转移队列命令
//!
//! 管理代理模式下的故障转移队列（基于 providers 表的 in_failover_queue 字段）

use crate::database::FailoverQueueItem;
use crate::provider::Provider;
use crate::store::AppState;
use cc_switch_core::services::failover::queue;
use tauri::Emitter;

#[tauri::command]
pub async fn get_failover_queue(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<FailoverQueueItem>, String> {
    let (items, refresh) = queue::list(&state, &app_type).await?;
    if refresh {
        crate::tray::refresh_tray_menu(&app);
    }
    Ok(items)
}

/// 获取可添加到故障转移队列的供应商（不在队列中的）
#[tauri::command]
pub async fn get_available_providers_for_failover(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<Provider>, String> {
    queue::available(&state, &app_type)
}

/// 添加供应商到故障转移队列。托盘的故障转移子菜单只列队列成员：队列一变就重建。
#[tauri::command]
pub async fn add_to_failover_queue(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    provider_id: String,
) -> Result<(), String> {
    queue::add(&state, &app_type, &provider_id).await?;
    crate::tray::refresh_tray_menu(&app);
    Ok(())
}

/// 从故障转移队列移除供应商
#[tauri::command]
pub async fn remove_from_failover_queue(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    provider_id: String,
) -> Result<(), String> {
    queue::remove(&state, &app_type, &provider_id).await?;
    crate::tray::refresh_tray_menu(&app);
    Ok(())
}

/// 获取指定应用的自动故障转移开关状态（从 proxy_config 表读取）
#[tauri::command]
pub async fn get_auto_failover_enabled(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<bool, String> {
    queue::enabled(&state, &app_type).await
}

/// 设置指定应用的自动故障转移开关状态（写入 proxy_config 表）
///
/// 注意：关闭故障转移时不会清除队列，队列内容会保留供下次开启时使用
#[tauri::command]
pub async fn set_auto_failover_enabled(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    enabled: bool,
) -> Result<(), String> {
    queue::set_enabled(&state, &app_type, enabled, |p1_provider_id| {
        if let Some(p1_provider_id) = p1_provider_id {
            // 发射 provider-switched 事件（让前端刷新当前供应商）
            let event_data = serde_json::json!({
                "appType": app_type,
                "providerId": p1_provider_id,
                "source": "failoverEnabled"
            });
            let _ = app.emit("provider-switched", event_data);
        }

        // 刷新托盘，确保状态同步（Linux 重建原生菜单，其它平台通知托盘面板，不挂原生菜单）
        crate::tray::refresh_tray_menu(&app);
    })
    .await
}
