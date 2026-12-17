use indexmap::IndexMap;
use std::str::FromStr;

use tauri::State;

use super::run_db_task;
use crate::app_config::AppType;
use crate::prompt::Prompt;

use crate::services::prompt::PromptService;
use crate::store::AppState;

#[tauri::command]
pub async fn get_prompt_summaries(
    app: String,
    state: State<'_, AppState>,
) -> Result<IndexMap<String, cc_switch_core::prompt::PromptSummary>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        state
            .db
            .get_prompt_summaries(&app_type)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn get_prompts(
    app: String,
    state: State<'_, AppState>,
) -> Result<IndexMap<String, Prompt>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        PromptService::get_prompts(state, app_type).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn get_prompt_snapshot(
    app: String,
    state: State<'_, AppState>,
) -> Result<cc_switch_core::prompt::PromptSnapshot, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    PromptService::get_prompt_snapshot(&state, app_type)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn upsert_prompt(
    app: String,
    id: String,
    prompt: Prompt,
    expected: Option<cc_switch_core::prompt::PromptWriteExpectation>,
    state: State<'_, AppState>,
) -> Result<cc_switch_core::prompt::PromptMutationReceipt, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        PromptService::upsert_prompt_with_receipt(state, app_type, &id, prompt, expected.as_ref())
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn delete_prompt(
    app: String,
    id: String,
    expected: Option<Prompt>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        PromptService::delete_prompt_checked(state, app_type, &id, expected.as_ref())
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn enable_prompt(
    app: String,
    id: String,
    expected: Option<cc_switch_core::prompt::PromptSelectionExpectation>,
    state: State<'_, AppState>,
) -> Result<cc_switch_core::prompt::PromptMutationReceipt, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        PromptService::enable_prompt_with_receipt(state, app_type, &id, expected.as_ref())
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn import_prompt_from_file(
    app: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        PromptService::import_from_file(state, app_type).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn import_prompt_record(
    app: String,
    state: State<'_, AppState>,
) -> Result<Prompt, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    run_db_task(&state, move |state| {
        PromptService::import_record_from_file(state, app_type).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn get_current_prompt_file_content(app: String) -> Result<Option<String>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        PromptService::get_current_file_content(app_type).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("读取提示词文件任务失败: {e}"))?
}

/// 提示词目标文件的位置：`path` 是完整路径（复制用），`displayPath` 把主目录写成 `~`（显示用）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptFileLocation {
    pub path: String,
    pub display_path: String,
}

#[tauri::command]
pub async fn get_prompt_file_location(app: String) -> Result<PromptFileLocation, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let path = crate::prompt_files::prompt_file_path(&app_type).map_err(|e| e.to_string())?;
        Ok(PromptFileLocation {
            path: path.to_string_lossy().to_string(),
            display_path: crate::prompt_files::display_path(&path),
        })
    })
    .await
    .map_err(|e| format!("读取提示词位置任务失败: {e}"))?
}

#[tauri::command]
pub async fn open_prompt_folder(handle: tauri::AppHandle, app: String) -> Result<bool, String> {
    use tauri_plugin_opener::OpenerExt;
    let app = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let folder = tauri::async_runtime::spawn_blocking(move || {
        let path = crate::prompt_files::prompt_file_path(&app).map_err(|e| e.to_string())?;
        let folder = path
            .parent()
            .ok_or("Prompt file has no parent directory")?
            .to_path_buf();
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        Ok::<_, String>(folder)
    })
    .await
    .map_err(|e| e.to_string())??;
    handle
        .opener()
        .open_path(folder.to_string_lossy().to_string(), None::<String>)
        .map_err(|e| e.to_string())?;
    Ok(true)
}
