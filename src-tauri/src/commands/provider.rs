use indexmap::IndexMap;
use tauri::{Emitter, Manager, State};

use super::run_db_task;
use crate::app_config::AppType;

use crate::error::AppError;
use crate::provider::{Provider, ProviderMeta};
use crate::services::provider::{EditorSave, EditorView};
use crate::services::{
    EndpointLatency, ProviderService, ProviderSortUpdate, SpeedtestService, SwitchResult,
};
use crate::store::AppState;
use std::str::FromStr;

#[tauri::command]
pub async fn get_providers(
    state: State<'_, AppState>,
    app: String,
) -> Result<IndexMap<String, Provider>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    // 启动会话同步也使用同一个数据库连接，等待它的锁不能占住 UI 线程。
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        ProviderService::list(&state, app_type).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("读取供应商列表任务失败: {e}"))?
}

/// Explicit native-file reconciliation; ordinary get_providers remains read-only.
#[tauri::command]
pub async fn refresh_providers(
    state: State<'_, AppState>,
    app: String,
) -> Result<IndexMap<String, Provider>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        ProviderService::refresh(state, app_type).map_err(|e| e.to_string())
    })
    .await
}

/// 库里读不出来的供应商（只给界面展示、删除）。
#[tauri::command]
pub async fn get_unreadable_providers(
    state: State<'_, AppState>,
    app: String,
) -> Result<Vec<crate::database::UnreadableEntry>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        ProviderService::list_unreadable(&state, app_type).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("读取供应商列表任务失败: {e}"))?
}

#[tauri::command]
pub async fn get_current_provider(
    state: State<'_, AppState>,
    app: String,
) -> Result<String, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        ProviderService::current(&state, app_type).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("读取当前供应商任务失败: {e}"))?
}

#[tauri::command]
pub async fn add_provider(
    app_handle: tauri::AppHandle,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] addToLive: Option<bool>,
    #[allow(non_snake_case)] editorSave: Option<EditorSave>,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let add_to_live = addToLive.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        ProviderService::add_from_editor(state.inner(), app_type, provider, add_to_live, editorSave)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("供应商添加任务执行失败: {e}"))?
}

#[tauri::command]
pub async fn update_provider(
    app_handle: tauri::AppHandle,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] originalId: Option<String>,
    #[allow(non_snake_case)] editorSave: Option<EditorSave>,
    #[allow(non_snake_case)] expectedProvider: Option<Provider>,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        ProviderService::update_from_editor_checked(
            state.inner(),
            app_type,
            originalId.as_deref(),
            provider,
            editorSave,
            expectedProvider.as_ref(),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("供应商更新任务执行失败: {e}"))?
}

/// 供应商编辑器底部 JSON 的显示内容：切到这个供应商之后配置文件会是什么样。
/// `settingsConfig` 是供应商的行（新增时传空对象）。
/// Codex draft metadata wins over the stored provider's metadata when supplied.
#[tauri::command]
pub async fn get_provider_editor_view(
    app_handle: tauri::AppHandle,
    app: String,
    #[allow(non_snake_case)] settingsConfig: serde_json::Value,
    category: Option<String>,
    #[allow(non_snake_case)] providerId: Option<String>,
    meta: Option<ProviderMeta>,
) -> Result<EditorView, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        let category = ProviderService::editor_category(
            state.inner(),
            &app_type,
            providerId.as_deref(),
            category,
        )
        .map_err(|e| e.to_string())?;
        ProviderService::editor_view_with_meta(
            state.inner(),
            app_type,
            &settingsConfig,
            category.as_deref(),
            providerId.as_deref(),
            meta.as_ref(),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("读取编辑器内容失败: {e}"))?
}

#[tauri::command]
pub async fn delete_provider(
    state: State<'_, AppState>,
    app: String,
    id: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        ProviderService::delete(&state, app_type, &id)
            .map(|_| true)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("供应商删除任务失败: {e}"))?
}

#[tauri::command]
pub async fn remove_provider_from_live_config(
    state: tauri::State<'_, AppState>,
    app: String,
    id: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        ProviderService::remove_from_live_config(&state, app_type, &id)
            .map(|_| true)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("供应商从应用移除任务失败: {e}"))?
}

fn switch_provider_internal(
    state: &AppState,
    app_type: AppType,
    id: &str,
) -> Result<SwitchResult, AppError> {
    ProviderService::switch(state, app_type, id)
}

#[cfg_attr(not(feature = "test-hooks"), doc(hidden))]
pub fn switch_provider_test_hook(
    state: &AppState,
    app_type: AppType,
    id: &str,
) -> Result<SwitchResult, AppError> {
    switch_provider_internal(state, app_type, id)
}

#[tauri::command]
pub async fn switch_provider(
    app_handle: tauri::AppHandle,
    app: String,
    id: String,
) -> Result<SwitchResult, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let handle = app_handle.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let state = handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        switch_provider_internal(state.inner(), app_type, &id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("供应商切换任务执行失败: {e}"))??;
    Ok(result)
}

fn import_default_config_internal(state: &AppState, app_type: AppType) -> Result<bool, AppError> {
    let imported = ProviderService::import_default_config(state, app_type.clone())?;

    if imported {
        // Extract common config snippet (mirrors old startup logic in lib.rs)
        if state
            .db
            .should_auto_extract_config_snippet(app_type.as_str())?
        {
            match ProviderService::extract_common_config_snippet(state, app_type.clone()) {
                Ok(snippet) if !snippet.is_empty() && snippet != "{}" => {
                    let _ = state
                        .db
                        .set_config_snippet(app_type.as_str(), Some(snippet));
                    let _ = state
                        .db
                        .set_config_snippet_cleared(app_type.as_str(), false);
                }
                _ => {}
            }
        }

        ProviderService::migrate_legacy_common_config_usage_if_needed(state, app_type.clone())?;
    }

    Ok(imported)
}

#[cfg_attr(not(feature = "test-hooks"), doc(hidden))]
pub fn import_default_config_test_hook(
    state: &AppState,
    app_type: AppType,
) -> Result<bool, AppError> {
    import_default_config_internal(state, app_type)
}

#[tauri::command]
pub async fn import_default_config(
    state: State<'_, AppState>,
    app: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        import_default_config_internal(state, app_type).map_err(Into::into)
    })
    .await
}

#[tauri::command]
pub async fn ensure_codex_official_provider(state: State<'_, AppState>) -> Result<bool, String> {
    run_db_task(&state, |state| {
        state
            .db
            .ensure_official_seed_by_id(crate::database::CODEX_OFFICIAL_PROVIDER_ID, AppType::Codex)
            .map_err(|e| e.to_string())
    })
    .await
}

#[allow(non_snake_case)]
#[tauri::command]
pub async fn queryProviderUsage(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,

    #[allow(non_snake_case)] providerId: String, // 使用 camelCase 匹配前端
    app: String,
) -> Result<crate::provider::UsageResult, String> {
    crate::services::usage_refresh::provider_usage(&app_handle, &state, providerId, app).await
}

#[allow(non_snake_case)]
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn testUsageScript(
    state: State<'_, AppState>,
    #[allow(non_snake_case)] providerId: String,
    app: String,
    #[allow(non_snake_case)] scriptCode: String,
    timeout: Option<u64>,
    #[allow(non_snake_case)] apiKey: Option<String>,
    #[allow(non_snake_case)] baseUrl: Option<String>,
    #[allow(non_snake_case)] accessToken: Option<String>,
    #[allow(non_snake_case)] userId: Option<String>,
    #[allow(non_snake_case)] templateType: Option<String>,
) -> Result<crate::provider::UsageResult, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::test_usage_script(
        state.inner(),
        app_type,
        &providerId,
        &scriptCode,
        timeout.unwrap_or(10),
        apiKey.as_deref(),
        baseUrl.as_deref(),
        accessToken.as_deref(),
        userId.as_deref(),
        templateType.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn read_live_provider_settings(app: String) -> Result<serde_json::Value, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        ProviderService::read_live_settings(app_type).map_err(|e| e.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn test_api_endpoints(
    urls: Vec<String>,
    #[allow(non_snake_case)] timeoutSecs: Option<u64>,
) -> Result<Vec<EndpointLatency>, String> {
    SpeedtestService::test_endpoints(urls, timeoutSecs)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_custom_endpoints(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
) -> Result<Vec<crate::settings::CustomEndpoint>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        ProviderService::get_custom_endpoints(state, app_type, &providerId)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn add_custom_endpoint(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    url: String,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        ProviderService::add_custom_endpoint(state, app_type, &providerId, url)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn remove_custom_endpoint(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    url: String,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        ProviderService::remove_custom_endpoint(state, app_type, &providerId, url)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn update_endpoint_last_used(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    url: String,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        ProviderService::update_endpoint_last_used(state, app_type, &providerId, url)
            .map_err(|e| e.to_string())
    })
    .await
}

/// 排序就是故障转移队列的优先级（`sort_index` 共用）：列表拖拽与队列上下移都会改
/// P1→P2 顺序，属当前产品契约，不是两个独立字段。聚合名单先随 DB 顺序重排，再重建
/// 托盘菜单，这样托盘故障转移队列与界面一致。sync 失败时排序已入库，仍会刷新托盘以
/// 反映 DB；错误再返回给前端。
///
/// 整段串行：异步命令不再在主线程排队，两次拖动的逐行写入会交错成哪次都不是的顺序。
/// 聚合名单发布失败时报错（排序已经存下），再拖一次就会重试发布。
#[tauri::command]
pub async fn update_providers_sort_order(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
    app: String,
    updates: Vec<ProviderSortUpdate>,
) -> Result<bool, String> {
    static SORT_ORDER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let serial = SORT_ORDER_LOCK.lock().await;
    run_db_task(&state, move |state| {
        let _serial = serial;
        let changed = ProviderService::update_sort_order(state, app_type.clone(), updates)
            .map_err(|e| e.to_string())?;
        let synced = cc_switch_core::block_on(crate::mode::controller::sync_stack_order(state, &app_type));
        crate::tray::refresh_tray_menu(&app_handle);
        synced.map_err(|error| {
            format!("排序已保存，但聚合模型顺序没能更新: {error} (Sort order saved, but the aggregated model order could not be updated)")
        })?;
        Ok(changed)
    })
    .await
}

use crate::provider::UniversalProvider;
use std::collections::HashMap;
use tauri::AppHandle;

#[derive(Clone, serde::Serialize)]
pub struct UniversalProviderSyncedEvent {
    pub action: String,
    pub id: String,
}

fn emit_universal_provider_synced(app: &AppHandle, action: &str, id: &str) {
    let _ = app.emit(
        "universal-provider-synced",
        UniversalProviderSyncedEvent {
            action: action.to_string(),
            id: id.to_string(),
        },
    );
}

#[tauri::command]
pub async fn get_universal_providers(
    state: State<'_, AppState>,
) -> Result<HashMap<String, UniversalProvider>, String> {
    run_db_task(&state, |state| {
        ProviderService::list_universal(state).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn get_universal_provider(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<UniversalProvider>, String> {
    run_db_task(&state, move |state| {
        ProviderService::get_universal(state, &id).map_err(|e| e.to_string())
    })
    .await
}

/// 保存 / 删除是读整份映射再写回，同步按映射重写子供应商：主线程不再替它们排队，
/// 连点「复制」会读到同一份旧映射、后写者覆盖前者，同步与删除交错会留下孤儿子供应商。
pub(super) static UNIVERSAL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) async fn universal_mutation<T, F>(
    state: &State<'_, AppState>,
    task: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> Result<T, String> + Send + 'static,
{
    let serial = UNIVERSAL_LOCK.lock().await;
    run_db_task(state, move |state| {
        let _serial = serial;
        task(state)
    })
    .await
}

#[tauri::command]
pub async fn upsert_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: UniversalProvider,
) -> Result<bool, String> {
    let id = provider.id.clone();
    let result = universal_mutation(&state, move |state| {
        ProviderService::upsert_universal(state, provider).map_err(|e| e.to_string())
    })
    .await?;

    emit_universal_provider_synced(&app, "upsert", &id);

    Ok(result)
}

#[tauri::command]
pub async fn delete_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let target = id.clone();
    let result = universal_mutation(&state, move |state| {
        ProviderService::delete_universal(state, &target).map_err(|e| e.to_string())
    })
    .await;

    // A later child may fail after earlier children have already been deleted.
    emit_universal_provider_synced(&app, "delete", &id);

    result
}

#[tauri::command]
pub async fn sync_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let target = id.clone();
    let result = universal_mutation(&state, move |state| {
        ProviderService::sync_universal_to_apps(state, &target).map_err(|e| e.to_string())
    })
    .await;

    // Synchronization is best-effort; errors can still leave persisted changes.
    emit_universal_provider_synced(&app, "sync", &id);

    result
}

#[tauri::command]
pub async fn import_opencode_providers_from_live(
    state: State<'_, AppState>,
) -> Result<usize, String> {
    run_db_task(&state, |state| {
        crate::services::provider::import_opencode_providers_from_live(state)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn get_opencode_live_provider_ids() -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        crate::opencode_config::get_providers()
            .map(|providers| providers.keys().cloned().collect())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// OpenCode 顶层 `model`（`<provider>/<model>`）
#[tauri::command]
pub async fn get_opencode_default_model() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        crate::opencode_config::get_default_model().map_err(|e| e.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn set_opencode_default_model(model: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::opencode_config::set_default_model(&model).map_err(|e| e.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}
