//! Tray quota refresh planning and execution.

use super::{
    app_display_name, lock, shown_tray_apps, tray_usage_source, update_tray_usage_labels,
    TrayUsageSource,
};
use crate::app_config::AppType;
use crate::provider::Provider;
use crate::services::usage_refresh as quota;
use crate::store::AppState;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use tauri::Manager;

/// SQLite, settings and native-file reads must stay off the async executor.
async fn collect_targets<T: Send + 'static>(
    app: &tauri::AppHandle,
    collect: fn(&AppState) -> Vec<T>,
) -> Vec<T> {
    let app = app.clone();
    match tauri::async_runtime::spawn_blocking(move || {
        app.try_state::<AppState>()
            .map(|state| collect(state.inner()))
            .unwrap_or_default()
    })
    .await
    {
        Ok(targets) => targets,
        Err(error) => {
            log::warn!("[Tray] 收集额度刷新目标失败: {error}");
            Vec::new()
        }
    }
}

static LAST_TRAY_USAGE_REFRESH: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const MIN_TRAY_USAGE_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

/// 合并多次快速触发的"usage 标题软更新"：批量刷新期间多个 usage 命令
/// 同时成功时，只会产生一次就地 `set_text` 批量调用。走软更新而不是
/// `refresh_tray_menu` 整建，避免用户打开中的菜单被 macOS 系统关闭。
static TRAY_REBUILD_SCHEDULED: AtomicBool = AtomicBool::new(false);

pub fn schedule_tray_refresh(app: &tauri::AppHandle) {
    if TRAY_REBUILD_SCHEDULED.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // 50ms 合窗：让同一轮 React Query / 托盘批量刷新触发的多个写入
        // 共享一次标题更新。
        std::thread::sleep(std::time::Duration::from_millis(50));
        TRAY_REBUILD_SCHEDULED.store(false, Ordering::Release);
        update_tray_usage_labels(&app);
    });
}

/// 并行刷新每个可见应用"在用的那家"的用量；成功 / 失败结果都通过各
/// command 的 write-through 逻辑写入 `UsageCache`，单次标题更新由
/// `schedule_tray_refresh` 做合并。内部 10 秒节流防止鼠标悬停反复进出时
/// 雪崩请求；互斥锁被毒化时以上次状态为准继续推进，不会永久阻塞。
///
/// 刷新面与 `usage_view` 的展示面严格对齐 —— 每次悬停最多发
/// `TRAY_APPS.len()` 个用量查询；按供应商用量开关查询，Codex 托管账号
/// 未保存开关时与卡片一致默认启用。
pub(crate) async fn refresh_all_usage_in_tray(app: &tauri::AppHandle) {
    use futures::future::join_all;

    {
        let mut guard = lock(&LAST_TRAY_USAGE_REFRESH);
        let now = std::time::Instant::now();
        if let Some(last) = *guard {
            if now.duration_since(last) < MIN_TRAY_USAGE_REFRESH_INTERVAL {
                return;
            }
        }
        *guard = Some(now);
    }

    let mut usage_futures = Vec::new();
    for (app_type, provider_id, source) in collect_targets(app, current_usage_targets).await {
        let app_clone = app.clone();
        let state = app.state::<AppState>();
        let app_str = app_type.as_str().to_string();
        let log_name = app_display_name(&app_type);
        usage_futures.push(async move {
            let result = match source {
                TrayUsageSource::ManagedCodex(account_id) => {
                    let codex_state = app.state::<crate::account_state::CodexOAuthState>();
                    quota::codex_quota(
                        &app_clone,
                        &state,
                        Some(account_id),
                        &codex_state.0,
                        schedule_tray_refresh,
                    )
                    .await
                    .map(|_| ())
                }
                TrayUsageSource::ClaudeAccount(account_id) => {
                    quota::claude_quota(&app_clone, &state, account_id, schedule_tray_refresh)
                        .await
                        .map(|_| ())
                }
                TrayUsageSource::Subscription => quota::subscription_quota(
                    &app_clone,
                    &state,
                    app_str,
                    false,
                    schedule_tray_refresh,
                )
                .await
                .map(|_| ()),
                TrayUsageSource::Script => quota::provider_usage(
                    &app_clone,
                    &state,
                    provider_id.clone(),
                    app_str,
                    schedule_tray_refresh,
                )
                .await
                .map(|_| ()),
            };
            if let Err(e) = result {
                log::debug!("[Tray] 刷新{log_name}供应商 {provider_id} 用量失败: {e}");
            }
        });
    }
    join_all(usage_futures).await;
}

fn current_usage_targets(app_state: &AppState) -> Vec<(AppType, String, TrayUsageSource)> {
    // Hidden applications must not trigger credential reads or remote requests.
    let settings = crate::settings::get_settings();
    let mut targets = Vec::new();
    for app_type in &shown_tray_apps(&settings) {
        let log_name = app_display_name(app_type);

        // 解析在用的那家；未设置 / 出错都静默跳过，与 create_tray_menu 的行为保持一致。
        let current_id = match crate::mode::current::provider_for(
            &app_state.db,
            app_type,
            crate::mode::current::Purpose::InUse,
        ) {
            Ok(Some(id)) => id,
            Ok(None) => continue,
            Err(e) => {
                log::warn!("[Tray] 读取{log_name}当前供应商失败: {e}");
                continue;
            }
        };
        // 只需当前 provider —— by-id 查询避免把整个 app 的 provider 列表加载
        // 进内存（每次悬停的热路径）。
        let current = match app_state.db.get_provider_by_id(&current_id, app_type) {
            Ok(Some(p)) => p,
            Ok(None) => continue,
            Err(e) => {
                log::warn!("[Tray] 读取{log_name}当前供应商失败: {e}");
                continue;
            }
        };

        if let Some(source) = tray_usage_source(app_type, &current) {
            targets.push((app_type.clone(), current_id, source));
        }
    }
    targets
}

/// 托盘面板发起过的脚本额度查询：(应用, 供应商 id) → 上次查询时间。
static PANEL_SCRIPT_QUERIES: LazyLock<Mutex<HashMap<(AppType, String), std::time::Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn script_query_interval(minutes: u64) -> std::time::Duration {
    std::time::Duration::from_secs(minutes.saturating_mul(60))
}

fn panel_script_interval(
    app: &AppType,
    id: &str,
    provider: &Provider,
    current_id: Option<&str>,
) -> Option<std::time::Duration> {
    if current_id == Some(id) || tray_usage_source(app, provider) != Some(TrayUsageSource::Script) {
        return None;
    }
    provider
        .meta
        .as_ref()?
        .usage_script
        .as_ref()?
        .auto_query_interval
        .filter(|minutes| *minutes > 0)
        .map(script_query_interval)
}

/// 托盘面板弹出时：子面板里每一家都写额度，不在用的那几家也要有数据。开了自动查询的脚本
/// 供应商（余额、套餐），缓存里还没有、或距面板上次替它查已超过它自己的自动查询间隔，就在
/// 后台补查一次——和主界面供应商卡片是同一个查询，结果写进 `UsageCache` 后面板跟着刷新。
/// 自动查询间隔为 0（关掉了）的不查；在用的那家由 `refresh_all_usage_in_tray` 负责。
pub(crate) async fn refresh_panel_provider_usage(app: &tauri::AppHandle) {
    use futures::{stream, StreamExt};

    let due = collect_targets(app, panel_usage_targets).await;
    let queries = due.into_iter().map(|(app_type, provider_id)| {
        let app = app.clone();
        async move {
            let result = quota::provider_usage(
                &app,
                &app.state::<AppState>(),
                provider_id.clone(),
                app_type.as_str().to_string(),
                schedule_tray_refresh,
            )
            .await;
            if let Err(e) = result {
                log::debug!(
                    "[Tray] 刷新{}供应商 {provider_id} 用量失败: {e}",
                    app_display_name(&app_type)
                );
            }
        }
    });
    // Large provider catalogs must not launch all HTTP/script requests at once.
    stream::iter(queries)
        .buffer_unordered(4)
        .for_each(|_| async {})
        .await;
}

fn panel_usage_targets(app_state: &AppState) -> Vec<(AppType, String)> {
    let settings = crate::settings::get_settings();
    let mut due = Vec::new();
    for app_type in &shown_tray_apps(&settings) {
        let current_id = match crate::mode::current::provider_for(
            &app_state.db,
            app_type,
            crate::mode::current::Purpose::InUse,
        ) {
            Ok(id) => id,
            Err(error) => {
                log::warn!(
                    "[Tray] 读取{}当前供应商失败: {error}",
                    app_display_name(app_type)
                );
                continue;
            }
        };
        let rows = match app_state
            .db
            .get_provider_rows(&app_type)
            .map(|rows| rows.into_readable("托盘用量自动查询"))
        {
            Ok(rows) => rows,
            Err(e) => {
                log::warn!("[Tray] 读取{}供应商失败: {e}", app_display_name(app_type));
                continue;
            }
        };
        for (id, provider) in &rows {
            let Some(interval) =
                panel_script_interval(app_type, id, provider, current_id.as_deref())
            else {
                continue;
            };
            let cached = app_state
                .usage_cache
                .with_script(app_type, id, |_| ())
                .is_some();
            let key = (app_type.clone(), id.clone());
            let mut queried = lock(&PANEL_SCRIPT_QUERIES);
            let is_due = match queried.get(&key) {
                Some(at) => at.elapsed() >= interval,
                // 主界面已经查过（缓存里有）：从现在起算间隔
                None => !cached,
            };
            if is_due || !queried.contains_key(&key) {
                queried.insert(key, std::time::Instant::now());
            }
            if is_due {
                due.push((app_type.clone(), id.clone()));
            }
        }
    }

    due
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script_provider(enabled: bool, minutes: Option<u64>) -> Provider {
        serde_json::from_value(serde_json::json!({
            "id": "script", "name": "Script", "settingsConfig": {},
            "meta": { "usage_script": {
                "enabled": enabled, "language": "javascript", "code": "return {};",
                "autoQueryInterval": minutes
            }}
        }))
        .unwrap()
    }

    #[test]
    fn current_script_is_reserved_for_the_current_provider_refresh() {
        for app in [AppType::Claude, AppType::Codex] {
            let provider = script_provider(true, Some(5));
            assert!(panel_script_interval(&app, "script", &provider, Some("script")).is_none());
            for current in [None, Some("other")] {
                assert_eq!(
                    panel_script_interval(&app, "script", &provider, current),
                    Some(std::time::Duration::from_secs(300))
                );
            }
        }
    }

    #[test]
    fn panel_scripts_respect_toggles_intervals_and_official_sources() {
        for provider in [
            script_provider(false, Some(5)),
            script_provider(true, None),
            script_provider(true, Some(0)),
        ] {
            assert!(panel_script_interval(&AppType::Claude, "script", &provider, None).is_none());
        }
        let mut official = script_provider(true, Some(5));
        official
            .meta
            .as_mut()
            .unwrap()
            .usage_script
            .as_mut()
            .unwrap()
            .template_type = Some("official_subscription".into());
        assert!(panel_script_interval(&AppType::Claude, "script", &official, None).is_none());
    }

    #[test]
    fn script_query_intervals_do_not_wrap_or_panic_on_imported_values() {
        assert_eq!(script_query_interval(5).as_secs(), 300);
        assert_eq!(script_query_interval(u64::MAX).as_secs(), u64::MAX);
    }
}
