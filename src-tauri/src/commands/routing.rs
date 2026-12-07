use crate::store::AppState;
use cc_switch_core::services::model_profiles;
use cc_switch_core::services::routing_policy::{self, RoutingPolicy};

#[tauri::command]
pub async fn get_model_profiles(
    state: tauri::State<'_, AppState>,
    app: String,
    provider_id: String,
) -> Result<model_profiles::ProfileReport, String> {
    let app = app
        .parse()
        .map_err(|e: cc_switch_core::error::AppError| e.to_string())?;
    super::run_db_task(&state, move |state| {
        model_profiles::inspect(&state.db, &app, &provider_id)
    })
    .await
}

#[tauri::command]
pub async fn apply_model_suggestions(
    state: tauri::State<'_, AppState>,
    app: String,
    provider_id: String,
    revision: String,
) -> Result<(), String> {
    let app = app
        .parse()
        .map_err(|e: cc_switch_core::error::AppError| e.to_string())?;
    super::run_db_task(&state, move |state| {
        model_profiles::apply_suggestions(state, &app, &provider_id, &revision)
    })
    .await
}

#[tauri::command]
pub async fn verify_model_text(
    state: tauri::State<'_, AppState>,
    app: String,
    provider_id: String,
    model: String,
) -> Result<model_profiles::Verification, String> {
    let app = app
        .parse()
        .map_err(|e: cc_switch_core::error::AppError| e.to_string())?;
    model_profiles::verify_text(&state, &app, &provider_id, &model).await
}

#[tauri::command]
pub async fn get_aggregation_policy(
    state: tauri::State<'_, AppState>,
    app: String,
) -> Result<routing_policy::PolicyView, String> {
    let app = app
        .parse()
        .map_err(|e: cc_switch_core::error::AppError| e.to_string())?;
    super::run_db_task(&state, move |state| routing_policy::view(&state.db, &app)).await
}

#[tauri::command]
pub async fn set_aggregation_policy(
    state: tauri::State<'_, AppState>,
    app: String,
    policy: RoutingPolicy,
    revision: String,
) -> Result<(), String> {
    let app = app
        .parse()
        .map_err(|e: cc_switch_core::error::AppError| e.to_string())?;
    super::run_db_task(&state, move |state| {
        routing_policy::save_checked(&state.db, &app, &policy, &revision)
    })
    .await
}
