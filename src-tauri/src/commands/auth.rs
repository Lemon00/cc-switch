use crate::commands::agy_account::LoginSurface;
use crate::error::AppError;
use tauri::State;

use crate::account_state::AgyAccountState;
use crate::account_state::CodexOAuthState;
use crate::app_config::AppType;
use crate::commands::claude_account::ClaudeAccountState;

use crate::proxy::providers::codex_oauth_auth::{
    CodexAccountSummary, CodexDeviceCodeResponse, CodexOAuthError,
};

use crate::services::agy_account::AgyAccount;
use crate::services::claude_account::ClaudeAccount;
use crate::store::AppState;

const AUTH_PROVIDER_CODEX_OAUTH: &str = "codex_oauth";

const AUTH_PROVIDER_AGY_OAUTH: &str = "agy_oauth";
const AUTH_PROVIDER_CLAUDE_OFFICIAL: &str = "claude_official";

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedAuthAccount {
    pub id: String,
    pub provider: String,
    pub login: String,
    pub avatar_url: Option<String>,
    pub authenticated_at: i64,
    pub is_default: bool,
    /// Codex 专用：旧账号缺少写入原生 Codex auth.json 所需的 id_token。
    pub reauth_required: bool,
    pub requires_reauth: bool,
    /// Claude 官方专用：不在 Claude Code 默认登录里的账号，登录约什么时候过期（毫秒）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_expires_at: Option<i64>,
    /// Claude 官方专用：套餐（`pro` / `max` / `team` / `enterprise`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Claude 官方专用：凭据里的 `rateLimitTier`，区分 Max 5x / 20x
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limit_tier: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedAuthStatus {
    pub provider: String,
    pub authenticated: bool,
    pub default_account_id: Option<String>,
    pub migration_error: Option<String>,
    pub accounts: Vec<ManagedAuthAccount>,
    pub uncollected_login: Option<String>,
    pub switch_incomplete: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedAuthDeviceCodeResponse {
    pub provider: String,
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
    /// 登录页已经由 CLI 自己在浏览器里打开了（Claude 官方账号在 Windows 上），窗口不要再开
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub browser_opened: bool,
    pub login_surface: Option<String>,
}

fn quota_app(provider: &str) -> AppType {
    match provider {
        AUTH_PROVIDER_CODEX_OAUTH => AppType::Codex,
        AUTH_PROVIDER_AGY_OAUTH => AppType::Agy,
        AUTH_PROVIDER_CLAUDE_OFFICIAL => AppType::Claude,
        _ => unreachable!("validated auth provider"),
    }
}

fn ensure_auth_provider(auth_provider: &str) -> Result<&'static str, String> {
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => Ok(AUTH_PROVIDER_CODEX_OAUTH),

        AUTH_PROVIDER_AGY_OAUTH => Ok(AUTH_PROVIDER_AGY_OAUTH),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => Ok(AUTH_PROVIDER_CLAUDE_OFFICIAL),
        _ => Err(format!("Unsupported auth provider: {auth_provider}")),
    }
}

fn map_account(
    provider: &str,
    account: CodexAccountSummary,
    default_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: default_account_id == Some(account.id.as_str()),
        reauth_required: account.reauth_required,
        requires_reauth: false,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        id: account.id,
        provider: provider.to_string(),
        login: account.login,
        avatar_url: account.avatar_url,
        authenticated_at: account.authenticated_at,
    }
}

pub(crate) fn map_agy_account(
    account: AgyAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: current_account_id == Some(account.id.as_str()),
        login: account.label(),
        avatar_url: account.picture,
        authenticated_at: account.authenticated_at,
        reauth_required: false,
        requires_reauth: account.requires_reauth,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        provider: AUTH_PROVIDER_AGY_OAUTH.to_string(),
        id: account.id,
    }
}

/// Claude 官方账号没有「默认账号」：用哪个号由绑定它的官方卡决定。
fn map_claude_account(account: ClaudeAccount) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: false,
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.authenticated_at,
        reauth_required: false,
        requires_reauth: account.requires_reauth,
        login_expires_at: account.login_expires_at,
        plan: account.plan.clone(),
        rate_limit_tier: account.rate_limit_tier.clone(),
        provider: AUTH_PROVIDER_CLAUDE_OFFICIAL.to_string(),
        id: account.id,
    }
}

fn map_device_code_response(
    provider: &str,
    response: CodexDeviceCodeResponse,
) -> ManagedAuthDeviceCodeResponse {
    ManagedAuthDeviceCodeResponse {
        provider: provider.to_string(),
        device_code: response.device_code,
        user_code: response.user_code,
        verification_uri: response.verification_uri,
        expires_in: response.expires_in,
        interval: response.interval,
        browser_opened: false,
        login_surface: None,
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_start_login(
    app_state: State<'_, AppState>,
    auth_provider: String,
    target_account_id: Option<String>,
    login_method: Option<String>,

    codex_state: State<'_, CodexOAuthState>,

    agy_state: State<'_, AgyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<ManagedAuthDeviceCodeResponse, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let browser_login = match login_method.as_deref().unwrap_or("device_code") {
        "device_code" => false,
        "browser" if auth_provider == AUTH_PROVIDER_CODEX_OAUTH => true,
        // Claude 官方账号：只给链接、不打开浏览器（授权中心关了自动打开，用户自己选浏览器）
        "copy_link" if auth_provider == AUTH_PROVIDER_CLAUDE_OFFICIAL => false,
        _ => return Err("Unsupported login method for this auth provider".into()),
    };
    let copy_link = login_method.as_deref() == Some("copy_link");
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            let response = if browser_login {
                auth_manager
                    .start_browser_flow(target_account_id.as_deref())
                    .await
            } else {
                auth_manager
                    .start_device_flow(target_account_id.as_deref())
                    .await
            }
            .map_err(|e| e.to_string())?;
            Ok(map_device_code_response(auth_provider, response))
        }

        // 浏览器登录没有用户码：device_code 放这次登录的 id，verification_uri 放授权页地址
        AUTH_PROVIDER_AGY_OAUTH => {
            crate::agy_config::validate_gateway_launch(true).map_err(|error| error.to_string())?;
            let _identity = app_state
                .usage_cache
                .subscription_identity_change(&AppType::Agy);
            if target_account_id.is_some() {
                return Err("Targeted re-authentication is only supported for Codex OAuth".into());
            }
            let surface = crate::commands::agy_account::resolve_login_surface().await;
            let login_mode = match &surface {
                LoginSurface::Terminal(bin) => {
                    crate::services::agy_account::acp_login::resolve_in_app_login_mode(bin).await
                }
                _ => None,
            };
            let _gateway = crate::commands::agy_account::lock_native_login(
                &app_state,
                matches!(&surface, LoginSurface::Terminal(_)),
            )
            .await?;
            match surface {
                LoginSurface::Terminal(bin) => {
                    if let Some(mode) = login_mode {
                        let start = agy_state.0.start_login_in_app(&bin, mode).await.map_err(|e| e.to_string())?;
                        Ok(ManagedAuthDeviceCodeResponse {
                            provider: auth_provider.to_string(),
                            device_code: start.flow_id,
                            user_code: String::new(),
                            verification_uri: start.auth_url.unwrap_or_default(),
                            expires_in: start.expires_in,
                            interval: 1,
                            browser_opened: false,
                            login_surface: Some(
                                crate::commands::agy_account::LOGIN_SURFACE_ACP.into(),
                            ),
                        })
                    } else {
                        let start = agy_state.0.start_login().await.map_err(|e| e.to_string())?;
                        if let Err(error) = crate::commands::agy_account::open_terminal_with_bin(
                            Some(bin),
                            start.exit_status_file.clone(),
                        )
                        .await
                        {
                            agy_state.0.cancel_login(&start.flow_id).await;
                            return Err(error);
                        }
                        Ok(ManagedAuthDeviceCodeResponse {
                            provider: auth_provider.to_string(),
                            device_code: start.flow_id,
                            user_code: String::new(),
                            verification_uri: String::new(),
                            expires_in: start.expires_in,
                            interval: 2,
                            browser_opened: false,
                            login_surface: Some(
                                crate::commands::agy_account::LOGIN_SURFACE_TERMINAL.into(),
                            ),
                        })
                    }
                }
                LoginSurface::Desktop(launchable) => {
                    let start = agy_state.0.start_login_desktop().await.map_err(|e| e.to_string())?;
                    // 钥匙串里已经是没收录过的登录：第一次轮询就直接收录，不用打开桌面端
                    if !start.already_signed_in {
                        // 打开失败不取消：用户手动打开桌面端也能完成这次登录
                        if let Err(error) =
                            crate::commands::agy_account::open_desktop_with_target(launchable)
                                .await
                        {
                            log::warn!("[AgyAccount] 自动打开 Antigravity 桌面端失败: {error}");
                        }
                    }
                    Ok(ManagedAuthDeviceCodeResponse {
                        provider: auth_provider.to_string(),
                        device_code: start.flow_id,
                        user_code: String::new(),
                        verification_uri: String::new(),
                        expires_in: start.expires_in,
                        interval: 2,
                        browser_opened: false,
                        login_surface: Some(crate::commands::agy_account::LOGIN_SURFACE_DESKTOP.into()),
                    })
                }
                LoginSurface::Missing => Err(AppError::localized(
                    "agy.account.login_surface_missing",
                    "未找到 Antigravity CLI（agy），也没有检测到 Antigravity 桌面端。请先安装其中一个，再点「添加账号」。",
                    "No Antigravity CLI (agy) was found and no Antigravity desktop install was detected. Install either one and try again.",
                )
                .to_string()),
            }
        }
        // 同上：在新账号目录里跑 `claude auth login`，授权页地址是它要打开的那个
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            if target_account_id.is_some() {
                return Err("Targeted re-authentication is only supported for Codex OAuth".into());
            }
            let start = claude_state
                .0
                .start_login(!copy_link)
                .await
                .map_err(|e| e.to_string())?;
            Ok(ManagedAuthDeviceCodeResponse {
                provider: auth_provider.to_string(),
                device_code: start.flow_id,
                user_code: String::new(),
                verification_uri: start.auth_url,
                expires_in: start.expires_in,
                interval: 1,
                browser_opened: start.browser_opened,
                login_surface: None,
            })
        }
        _ => unreachable!(),
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_poll_for_account(
    auth_provider: String,
    device_code: String,
    app_state: State<'_, AppState>,

    codex_state: State<'_, CodexOAuthState>,

    agy_state: State<'_, AgyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<Option<ManagedAuthAccount>, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            match auth_manager
                .poll_for_token(&device_code, || async {
                    (
                        app_state
                            .operations
                            .lock_for_app(AppType::Codex.as_str())
                            .await,
                        app_state
                            .usage_cache
                            .subscription_identity_change(&AppType::Codex),
                    )
                })
                .await
            {
                Ok(account) => {
                    let default_account_id = auth_manager.get_status().await.default_account_id;
                    Ok(account.map(|account| {
                        map_account(auth_provider, account, default_account_id.as_deref())
                    }))
                }
                Err(CodexOAuthError::AuthorizationPending) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        }

        AUTH_PROVIDER_AGY_OAUTH => {
            // Polling can also restore the previous login on timeout or terminal
            // exit, so invalidate before it can change native credentials.
            let _identity = app_state
                .usage_cache
                .subscription_identity_change(&AppType::Agy);
            let Some(account) = agy_state
                .0
                .poll_login(&device_code)
                .await
                .map_err(|e| e.to_string())?
            else {
                return Ok(None);
            };
            let current = agy_state
                .0
                .status()
                .await
                .ok()
                .and_then(|status| status.current_account_id);
            Ok(Some(map_agy_account(account, current.as_deref())))
        }
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            let account = claude_state
                .0
                .poll_login(&device_code)
                .await
                .map_err(|e| e.to_string())?;
            if account.is_some() {
                let _identity = app_state
                    .usage_cache
                    .subscription_identity_change(&AppType::Claude);
                // 同一账号重新登录会换掉目录：正在用它的官方卡要把新目录写进 live
                crate::services::provider::claude_official::refresh_live_after_account_change(
                    app_state.inner(),
                    &claude_state.0,
                )
                .await?;
            }
            Ok(account.map(map_claude_account))
        }
        _ => unreachable!(),
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_cancel_login(
    app_state: State<'_, AppState>,
    auth_provider: String,
    device_code: String,

    codex_state: State<'_, CodexOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<bool, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => Ok(codex_state.0.cancel_device_flow(&device_code).await),
        AUTH_PROVIDER_AGY_OAUTH => {
            let _identity = app_state
                .usage_cache
                .subscription_identity_change(&AppType::Agy);
            Ok(agy_state.0.cancel_login(&device_code).await)
        }
        AUTH_PROVIDER_CLAUDE_OFFICIAL => Ok(claude_state.0.cancel_login(&device_code).await),
        _ => unreachable!(),
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_list_accounts(
    auth_provider: String,

    codex_state: State<'_, CodexOAuthState>,

    agy_state: State<'_, AgyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<Vec<ManagedAuthAccount>, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            let status = auth_manager.get_status().await;
            let default_account_id = status.default_account_id.clone();
            Ok(status
                .accounts
                .into_iter()
                .map(|account| map_account(auth_provider, account, default_account_id.as_deref()))
                .collect())
        }

        AUTH_PROVIDER_AGY_OAUTH => {
            let status = agy_state.0.status().await.map_err(|e| e.to_string())?;
            let current = status.current_account_id;
            Ok(status
                .accounts
                .into_iter()
                .map(|account| map_agy_account(account, current.as_deref()))
                .collect())
        }
        AUTH_PROVIDER_CLAUDE_OFFICIAL => Ok(claude_state
            .0
            .list()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(map_claude_account)
            .collect()),
        _ => unreachable!(),
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_get_status(
    auth_provider: String,

    codex_state: State<'_, CodexOAuthState>,

    agy_state: State<'_, AgyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<ManagedAuthStatus, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            let status = auth_manager.get_status().await;
            let default_account_id = status.default_account_id.clone();
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: status.authenticated,
                default_account_id: default_account_id.clone(),
                uncollected_login: None,
                switch_incomplete: false,
                migration_error: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| {
                        map_account(auth_provider, account, default_account_id.as_deref())
                    })
                    .collect(),
            })
        }

        // 「默认账号」在这里是 agy 当前登录的那个号
        AUTH_PROVIDER_AGY_OAUTH => {
            let status = agy_state.0.status().await.map_err(|e| e.to_string())?;
            let current = status.current_account_id;
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: !status.accounts.is_empty(),
                default_account_id: current.clone(),
                uncollected_login: status.uncollected_login,
                switch_incomplete: status.switch_incomplete,
                migration_error: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| map_agy_account(account, current.as_deref()))
                    .collect(),
            })
        }
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            let accounts = claude_state.0.list().await.map_err(|e| e.to_string())?;
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: !accounts.is_empty(),
                default_account_id: None,
                uncollected_login: None,
                switch_incomplete: false,
                migration_error: None,
                accounts: accounts.into_iter().map(map_claude_account).collect(),
            })
        }
        _ => unreachable!(),
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_remove_account(
    auth_provider: String,
    account_id: String,
    app_state: State<'_, AppState>,

    agy_state: State<'_, AgyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<(), String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let _identity = app_state
        .usage_cache
        .subscription_identity_change(&quota_app(auth_provider));
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => {
            remove_codex_oauth_account_with_switch_lock(app_state.inner(), &account_id).await
        }

        // 只删 CC Switch 里的副本，不替 agy 登出
        AUTH_PROVIDER_AGY_OAUTH => agy_state
            .0
            .remove(&account_id)
            .await
            .map_err(|e| e.to_string()),
        // 删目录和钥匙串条目（不吊销、不登出）；正在用它的官方卡退回默认登录
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            claude_state
                .0
                .remove(&account_id)
                .await
                .map_err(|e| e.to_string())?;
            crate::services::provider::claude_official::refresh_live_after_account_change(
                app_state.inner(),
                &claude_state.0,
            )
            .await
        }
        _ => unreachable!(),
    }
}

pub(crate) async fn remove_codex_oauth_account_with_switch_lock(
    app_state: &AppState,
    account_id: &str,
) -> Result<(), String> {
    // 串行化与解绑逻辑在 core（core 测试也用同一份）。
    crate::services::provider::codex_oauth_switch::remove_codex_oauth_account_with_switch_lock(
        app_state, account_id,
    )
    .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_set_default_account(
    app_state: State<'_, AppState>,
    auth_provider: String,
    account_id: String,

    codex_state: State<'_, CodexOAuthState>,

    agy_state: State<'_, AgyAccountState>,
    _claude_state: State<'_, ClaudeAccountState>,
) -> Result<(), String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let _identity = app_state
        .usage_cache
        .subscription_identity_change(&quota_app(auth_provider));
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            auth_manager
                .set_default_account(&account_id)
                .await
                .map_err(|e| e.to_string())
        }

        // 切 agy 的全局登录（写钥匙串）
        AUTH_PROVIDER_AGY_OAUTH => {
            let _gateway =
                crate::commands::agy_account::lock_native_login(&app_state, true).await?;
            agy_state
                .0
                .switch_to(&account_id)
                .await
                .map_err(|e| e.to_string())
        }
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            let _ = account_id;
            Err("Claude accounts are used through the official provider card bound to them".into())
        }
        _ => unreachable!(),
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_logout(
    auth_provider: String,
    app_state: State<'_, AppState>,

    agy_state: State<'_, AgyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<(), String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let _identity = app_state
        .usage_cache
        .subscription_identity_change(&quota_app(auth_provider));
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => logout_codex_oauth_with_switch_lock(app_state.inner()).await,

        AUTH_PROVIDER_AGY_OAUTH => agy_state
            .0
            .remove_all()
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            claude_state
                .0
                .remove_all()
                .await
                .map_err(|e| e.to_string())?;
            crate::services::provider::claude_official::refresh_live_after_account_change(
                app_state.inner(),
                &claude_state.0,
            )
            .await
        }
        _ => unreachable!(),
    }
}

pub(crate) async fn logout_codex_oauth_with_switch_lock(
    app_state: &AppState,
) -> Result<(), String> {
    // 实现已下沉到 core（core 测试也用同一份）。
    crate::services::provider::codex_oauth_switch::logout_codex_oauth_with_switch_lock(app_state)
        .await
}
