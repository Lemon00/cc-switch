use crate::store::AppState;
use cc_switch_core::services::{configuration_plan, diagnostics, recovery};
use tauri::State;

#[tauri::command]
pub async fn diagnose_configuration(
    state: State<'_, AppState>,
    app: String,
) -> Result<diagnostics::DiagnosticReport, String> {
    let app = app
        .parse()
        .map_err(|error: cc_switch_core::error::AppError| error.to_string())?;
    super::run_db_task(&state, move |state| {
        Ok(diagnostics::inspect(Some(state), &app))
    })
    .await
}

#[tauri::command]
pub async fn export_configuration_diagnostics(
    state: State<'_, AppState>,
    app: String,
) -> Result<diagnostics::DiagnosticReport, String> {
    Ok(diagnose_configuration(state, app).await?.redacted())
}

#[tauri::command]
pub async fn preview_configuration(
    state: State<'_, AppState>,
    action: configuration_plan::ConfigurationAction,
) -> Result<configuration_plan::ConfigurationPlan, String> {
    super::run_db_task(&state, move |state| {
        configuration_plan::preview(state, action)
    })
    .await
}

#[tauri::command]
pub async fn apply_configuration_plan(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
    plan: configuration_plan::ConfigurationPlan,
) -> Result<configuration_plan::OperationReport, String> {
    let state = state.inner().clone();
    let runtime = tokio::runtime::Handle::current();
    let result = tauri::async_runtime::spawn_blocking(move || {
        runtime.block_on(configuration_plan::apply(&state, &plan, false))
    })
    .await
    .map_err(|error| error.to_string());
    crate::tray::refresh_tray_menu(&app_handle);
    result
}

#[tauri::command]
pub async fn preview_backup_restore(
    state: State<'_, AppState>,
    filename: String,
) -> Result<recovery::RestorePlan, String> {
    super::run_db_task(&state, move |state| recovery::preview(state, &filename)).await
}

#[tauri::command]
pub async fn apply_backup_restore(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
    plan: recovery::RestorePlan,
) -> Result<configuration_plan::OperationReport, String> {
    let result = super::run_db_task(&state, move |state| Ok(recovery::restore(state, &plan))).await;
    crate::tray::refresh_tray_menu(&app_handle);
    result
}

#[tauri::command]
pub async fn configuration_restore_generation() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(recovery::generation)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn refresh_external_restore(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let result = super::run_db_task(&state, move |state| {
        cc_switch_core::settings::refresh_settings_read_only()
            .map_err(|error| error.to_string())?;
        cc_switch_core::startup::reload_outbound_http(&state.db)?;
        state.db.invalidate_state_after_replacement();
        state.usage_cache.invalidate_all();
        Ok(())
    })
    .await;
    crate::tray::refresh_tray_menu(&app_handle);
    result
}
