use crate::{services::profile::ProfileScope, store::AppState};
use tauri::Emitter;

/// 项目的写入口（这里的命令和托盘的两项）互相串行：主线程不再替它们排队。`apply` 收尾才写
/// 当前项目指针、自动保存会整行回写旧项目，期间的清除 / 重命名 / 删除会被盖掉；新建的快照会
/// 拍到切到一半的状态。
pub(crate) static PROFILE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Profile 应用结束后的统一收尾：成功或部分失败都刷新实际状态。
///
/// 只对项目所属分组内的应用发 provider-switched。UI 与托盘两个入口必须
/// 共用此函数，保证事件 payload 形状一致（前端 App.tsx 的
/// provider-switched 监听依赖该形状）。
pub(crate) fn emit_profile_apply_events(
    app: &tauri::AppHandle,
    state: &AppState,
    profile_id: Option<&str>,
    scope: ProfileScope,
    change_id: &str,
) {
    for app_type in scope.apps().iter() {
        let (_, auto_failover_enabled) = state.db.get_proxy_flags_sync(app_type);
        let proxy_enabled = match crate::mode::current::is_proxy(app_type) {
            Ok(proxy_enabled) => proxy_enabled,
            Err(error) => {
                log::warn!(
                    "读取 {} 模式失败，跳过供应商切换事件: {error}",
                    app_type.as_str()
                );
                continue;
            }
        };
        let provider_id = crate::mode::current::provider_for(
            &state.db,
            app_type,
            crate::mode::current::Purpose::InUse,
        )
        .ok()
        .flatten()
        .unwrap_or_default();
        let event_data = serde_json::json!({
            "appType": app_type.as_str(),
            "proxyEnabled": proxy_enabled,
            "autoFailoverEnabled": auto_failover_enabled,
            "providerId": provider_id,
            "profileScope": scope.as_str(),
            "profileChangeId": change_id,
        });
        if let Err(e) = app.emit("provider-switched", event_data) {
            log::error!("发射 provider-switched 事件失败: {e}");
        }
    }
    if let Err(e) = app.emit(
        "profile-applied",
        serde_json::json!({ "profileId": profile_id, "scope": scope.as_str(), "changeId": change_id }),
    ) {
        log::error!("发射 profile-applied 事件失败: {e}");
    }
}
