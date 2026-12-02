//! 项目 Profile 管理命令

use crate::services::profile_events::{emit_profile_apply_events, PROFILE_LOCK};
use serde::Serialize;
use tauri::State;

use super::run_db_task;
use crate::database::Profile;
use crate::services::profile::{ProfilePayload, ProfileScope, ProfileService};
use crate::store::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDto {
    pub id: String,
    pub name: String,
    pub payload: ProfilePayload,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

impl From<Profile> for ProfileDto {
    fn from(profile: Profile) -> Self {
        // 单条 payload 损坏不应拖垮整个列表：降级为默认值并记日志
        let payload = serde_json::from_str(&profile.payload).unwrap_or_else(|e| {
            log::warn!(
                "解析 profile '{}' payload 失败，使用默认值: {e}",
                profile.id
            );
            ProfilePayload::default()
        });
        Self {
            id: profile.id,
            name: profile.name,
            payload,
            created_at: profile.created_at,
            updated_at: profile.updated_at,
        }
    }
}

/// 每个分组当前激活的项目 id（未使用项目时为 null）
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentProfileIds {
    pub claude: Option<String>,
    pub codex: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesResponse {
    pub profiles: Vec<ProfileDto>,
    pub current_ids: CurrentProfileIds,
    pub pending_ids: CurrentProfileIds,
}

#[tauri::command]
pub async fn list_profiles(state: State<'_, AppState>) -> Result<ProfilesResponse, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || list_profiles_blocking(&state))
        .await
        .map_err(|e| format!("读取项目列表任务失败: {e}"))?
}

fn list_profiles_blocking(state: &AppState) -> Result<ProfilesResponse, String> {
    let profiles = ProfileService::list(state).map_err(|e| e.to_string())?;
    let current_ids = CurrentProfileIds {
        claude: state
            .db
            .get_current_profile_id(ProfileScope::Claude.as_str())
            .map_err(|e| e.to_string())?,
        codex: state
            .db
            .get_current_profile_id(ProfileScope::Codex.as_str())
            .map_err(|e| e.to_string())?,
    };
    Ok(ProfilesResponse {
        profiles: profiles.into_iter().map(ProfileDto::from).collect(),
        current_ids,
        pending_ids: CurrentProfileIds {
            claude: state
                .db
                .get_pending_profile_id("claude")
                .map_err(|e| e.to_string())?,
            codex: state
                .db
                .get_pending_profile_id("codex")
                .map_err(|e| e.to_string())?,
        },
    })
}

async fn profile_mutation<T, F>(state: &State<'_, AppState>, task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> Result<T, String> + Send + 'static,
{
    let serial = PROFILE_LOCK.lock().await;
    run_db_task(state, move |state| {
        // The worker owns the guard even if its IPC waiter is dropped.
        let _serial = serial;
        task(state)
    })
    .await
}

#[tauri::command]
pub async fn create_profile(
    state: State<'_, AppState>,
    name: String,
    scope: String,
) -> Result<ProfileDto, String> {
    let scope = ProfileScope::parse(&scope).map_err(|e| e.to_string())?;
    profile_mutation(&state, move |state| {
        ProfileService::create(state, &name, scope)
            .map(ProfileDto::from)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn update_profile(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    resnapshot: Option<bool>,
    scope: Option<String>,
) -> Result<ProfileDto, String> {
    let scope = scope
        .map(|s| ProfileScope::parse(&s))
        .transpose()
        .map_err(|e| e.to_string())?;
    profile_mutation(&state, move |state| {
        ProfileService::update(state, &id, name, resnapshot.unwrap_or(false), scope)
            .map(ProfileDto::from)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn delete_profile(state: State<'_, AppState>, id: String) -> Result<(), String> {
    profile_mutation(&state, move |state| {
        ProfileService::delete(state, &id).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn clear_current_profile(
    state: State<'_, AppState>,
    scope: String,
) -> Result<(), String> {
    let scope = ProfileScope::parse(&scope).map_err(|e| e.to_string())?;
    profile_mutation(&state, move |state| {
        ProfileService::clear_current(state, scope).map_err(|e| e.to_string())
    })
    .await
}

/// 应用项目快照（只作用于发起页所属分组内的应用）。
///
/// `ProviderService::switch` 用 block_on 拿切换锁，整段只能在阻塞线程池里跑
/// （同托盘的「应用项目」入口）。
#[tauri::command]
pub async fn apply_profile(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    scope: String,
) -> Result<Vec<String>, String> {
    let scope = ProfileScope::parse(&scope).map_err(|e| e.to_string())?;
    profile_mutation(&state, move |state| {
        let result = ProfileService::apply(state, &id, scope).map_err(|e| e.to_string());
        // Earlier resources may already be committed when a later write fails.
        // Notify other views of the actual state, keeping the original error.
        let current_id = state
            .db
            .get_current_profile_id(scope.as_str())
            .ok()
            .flatten();
        emit_profile_apply_events(&app, state, current_id.as_deref(), scope);
        result
    })
    .await
}
