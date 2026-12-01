use super::run_db_task;
use crate::app_config::AppType;
use tauri::State;

use crate::services::omo::{OmoLocalFileData, SLIM, STANDARD};
use crate::services::OmoService;
use crate::store::AppState;

#[tauri::command]
pub async fn read_omo_local_file() -> Result<OmoLocalFileData, String> {
    tauri::async_runtime::spawn_blocking(|| OmoService::read_local_file(&STANDARD))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_current_omo_provider_id(state: State<'_, AppState>) -> Result<String, String> {
    run_db_task(&state, |state| {
        state
            .db
            .get_current_omo_provider(&AppType::OpenCode, "omo")
            .map(|provider| provider.map(|p| p.id).unwrap_or_default())
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn disable_current_omo(state: State<'_, AppState>) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || OmoService::disable_current(&state, &STANDARD))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

// ── OMO Slim commands ───────────────────────────────────────

#[tauri::command]
pub async fn read_omo_slim_local_file() -> Result<OmoLocalFileData, String> {
    tauri::async_runtime::spawn_blocking(|| OmoService::read_local_file(&SLIM))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_current_omo_slim_provider_id(
    state: State<'_, AppState>,
) -> Result<String, String> {
    run_db_task(&state, |state| {
        state
            .db
            .get_current_omo_provider(&AppType::OpenCode, "omo-slim")
            .map(|provider| provider.map(|p| p.id).unwrap_or_default())
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn disable_current_omo_slim(state: State<'_, AppState>) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || OmoService::disable_current(&state, &SLIM))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}
