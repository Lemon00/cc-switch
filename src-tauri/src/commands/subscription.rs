use tauri::State;

use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;

/// 查询官方订阅额度
///
/// 读取 CLI 工具已有的 OAuth 凭据并调用官方 API 获取使用额度。
/// `Ok`（成功或确定性失败）写入 `UsageCache`、通知托盘刷新并 emit
/// `usage-cache-updated`，让前端 React Query 与托盘共享同一份最新数据；失败
/// 快照写入后 `format_subscription_summary` 会通过 `success=false` 守卫返回
/// `None`，托盘 suffix 自然消失，避免长期滞留旧配额数字。
/// `Err`（瞬时传输失败）不写快照、不 emit：保留上一份托盘快照，与前端
/// react-query reject 保留上次 data 的语义一致。通知只携带修订号，接收方按号读取仍有效的快照。
#[tauri::command]
pub async fn get_subscription_quota(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    tool: String,
    force: Option<bool>,
) -> Result<SubscriptionQuota, String> {
    crate::services::usage_refresh::subscription_quota(
        &app,
        &state,
        tool,
        force.unwrap_or(false),
        crate::tray::schedule_tray_refresh,
    )
    .await
}

/// A delayed native quota event is not authoritative after a switch or restore.
#[tauri::command]
pub fn read_subscription_snapshot(
    state: State<'_, AppState>,
    tool: String,
    revision: String,
) -> Option<SubscriptionQuota> {
    let app = tool.parse::<crate::app_config::AppType>().ok()?;
    state
        .usage_cache
        .subscription_at(&app, revision.parse().ok()?)
}
