//! Desktop quota queries shared by IPC and tray refresh. Each source owns its cache write-through.
use crate::account_state::AgyAccountState;
use crate::{
    app_config::AppType,
    provider::Provider,
    proxy::providers::codex_oauth_auth::{CodexOAuthError, CodexOAuthManager},
    services::{
        agy_account::{AccountQuotaError, AgyAccountManager},
        subscription::{query_codex_quota, CredentialStatus, SubscriptionQuota},
        ProviderService,
    },
    store::AppState,
};
use std::str::FromStr;
use tauri::{Emitter, Manager};

const TEMPLATE_TYPE_TOKEN_PLAN: &str = "token_plan";
const TEMPLATE_TYPE_BALANCE: &str = "balance";
const TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION: &str = "official_subscription";

pub(crate) async fn provider_usage(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    provider_id: String,
    app: String,
    on_cached: fn(&tauri::AppHandle),
) -> Result<crate::provider::UsageResult, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let ticket = state
        .usage_cache
        .begin_script(&app_type, &provider_id)
        .ok_or_else(|| "Provider identity is changing; retry the query".to_string())?;
    let db = state.db.clone();
    let query_app = app_type.clone();
    let query_id = provider_id.clone();
    let provider =
        tauri::async_runtime::spawn_blocking(move || db.get_provider_by_id(&query_id, &query_app))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("Provider not found: {provider_id}"))?;
    let native_ticket = if provider
        .meta
        .as_ref()
        .and_then(|meta| meta.usage_script.as_ref())
        .and_then(|script| script.template_type.as_deref())
        == Some(TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION)
    {
        Some(
            state
                .usage_cache
                .begin_subscription(&app_type)
                .ok_or_else(|| "Subscription identity is changing; retry the query".to_string())?,
        )
    } else {
        None
    };
    let snapshot = query_provider_usage_inner(&app_type, &provider).await?;
    use crate::services::usage_cache::ScriptPublication;
    match state.usage_cache.finish_script_for_identity(
        &app_type,
        &provider_id,
        ticket,
        native_ticket,
        &snapshot,
    ) {
        ScriptPublication::Invalidated => {
            return Err("Provider identity changed; retry the query".into())
        }
        ScriptPublication::Superseded(newer) => return Ok(newer),
        ScriptPublication::Published => (),
    }
    let payload = serde_json::json!({
        "kind": "script", "appType": app_type.as_str(),
        "providerId": provider_id, "revision": ticket.to_string(),
    });
    if let Err(error) = app_handle.emit("usage-cache-updated", payload) {
        log::error!("emit usage-cache-updated (script) 失败: {error}");
    }
    on_cached(app_handle);
    Ok(snapshot)
}

/// Resolve `(base_url, api_key)` for native usage queries, delegating to the
/// per-app resolver on `Provider`. Missing provider → empty credentials.
fn resolve_native_credentials(app_type: &AppType, provider: Option<&Provider>) -> (String, String) {
    provider
        .map(|p| p.resolve_usage_credentials(app_type))
        .unwrap_or_default()
}

fn resolve_coding_plan_credentials(
    app_type: &AppType,
    provider: Option<&Provider>,
    usage_script: Option<&crate::provider::UsageScript>,
) -> (String, String) {
    let is_zenmux = usage_script
        .and_then(|s| s.coding_plan_provider.as_deref())
        .map(|provider| provider.eq_ignore_ascii_case("zenmux"))
        .unwrap_or(false);

    if !is_zenmux {
        return resolve_native_credentials(app_type, provider);
    }

    let script_base_url = usage_script
        .and_then(|s| s.base_url.as_deref())
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let script_api_key = usage_script
        .and_then(|s| s.api_key.as_deref())
        .unwrap_or("")
        .to_string();

    if !script_base_url.is_empty() && !script_api_key.is_empty() {
        return (script_base_url, script_api_key);
    }

    let native = resolve_native_credentials(app_type, provider);
    if !native.0.is_empty() && !native.1.is_empty() {
        native
    } else {
        (script_base_url, script_api_key)
    }
}

async fn query_provider_usage_inner(
    app_type: &AppType,
    stored_provider: &Provider,
) -> Result<crate::provider::UsageResult, String> {
    let provider = Some(stored_provider);
    let usage_script = provider
        .and_then(|p| p.meta.as_ref())
        .and_then(|m| m.usage_script.as_ref());
    let template_type = usage_script
        .and_then(|s| s.template_type.as_deref())
        .unwrap_or("");

    // ── Coding Plan 专用路径 ──
    if template_type == TEMPLATE_TYPE_TOKEN_PLAN {
        let (base_url, api_key) = resolve_coding_plan_credentials(app_type, provider, usage_script);

        // 火山方舟用账号 AK/SK 签名查询用量（存于 usage_script，与推理 api_key 分离）；
        // 其他供应商为 None，service 层沿用 api_key。
        let access_key_id = usage_script.and_then(|s| s.access_key_id.clone());
        let secret_access_key = usage_script.and_then(|s| s.secret_access_key.clone());
        // 智谱团队版：显式 provider 标识 + 组织/项目 ID（与个人版智谱 base_url 相同，
        // 靠 coding_plan_provider == "zhipu_team" 在 service 层路由）。
        let coding_plan_provider = usage_script.and_then(|s| s.coding_plan_provider.clone());
        let team_organization_id = usage_script.and_then(|s| s.team_organization_id.clone());
        let team_project_id = usage_script.and_then(|s| s.team_project_id.clone());

        let outcome = crate::services::coding_plan::query_coding_plan(
            &base_url,
            &api_key,
            access_key_id.as_deref(),
            secret_access_key.as_deref(),
            coding_plan_provider.as_deref(),
            team_organization_id.as_deref(),
            team_project_id.as_deref(),
        )
        .await
        .map_err(|e| format!("Failed to query coding plan: {e}"))?;

        // 智谱按量账户没有 Coding Plan：有套餐显示套餐，没有就显示账户余额（#8465），
        // 不再显示「查询失败」让人以为供应商坏了。卡片和托盘都按余额样式显示这条结果。
        let quota = match outcome {
            crate::services::coding_plan::CodingPlanOutcome::Quota(quota) => quota,
            crate::services::coding_plan::CodingPlanOutcome::ZhipuNoPlan(_) => {
                return crate::services::balance::query_zhipu_balance(&base_url, &api_key)
                    .await
                    .map_err(|e| format!("Failed to query balance: {e}"));
            }
        };

        // 将 SubscriptionQuota 转换为 UsageResult
        if !quota.success {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: quota.error,
            });
        }

        // ZenMux 的 tier 携带 USD 额度信息，需要编码为 JSON extra
        let has_usd = quota
            .tiers
            .first()
            .map(|t| t.used_value_usd.is_some())
            .unwrap_or(false);
        let plan_label = quota
            .credential_message
            .as_deref()
            .and_then(|msg| msg.split(' ').next())
            .map(|tier| format!("ZenMux·{}", tier.to_uppercase()));
        let mut first_tier = true;

        let data: Vec<crate::provider::UsageData> = quota
            .tiers
            .iter()
            .map(|tier| {
                let total = 100.0;
                let used = tier.utilization;
                let remaining = total - used;
                let extra = if has_usd {
                    let mut extra_json = serde_json::json!({
                        "resetsAt": tier.resets_at,
                    });
                    if let Some(v) = tier.used_value_usd {
                        extra_json["usedValueUsd"] = serde_json::json!(v);
                    }
                    if let Some(v) = tier.max_value_usd {
                        extra_json["maxValueUsd"] = serde_json::json!(v);
                    }
                    if first_tier {
                        if let Some(ref label) = plan_label {
                            extra_json["planLabel"] = serde_json::json!(label);
                        }
                        first_tier = false;
                    }
                    Some(extra_json.to_string())
                } else {
                    tier.resets_at.clone()
                };
                crate::provider::UsageData {
                    plan_name: Some(tier.name.clone()),
                    remaining: Some(remaining),
                    total: Some(total),
                    used: Some(used),
                    unit: Some("%".to_string()),
                    is_valid: Some(true),
                    invalid_message: None,
                    extra,
                }
            })
            .collect();

        return Ok(crate::provider::UsageResult {
            success: true,
            data: if data.is_empty() { None } else { Some(data) },
            error: None,
        });
    }

    // ── 官方余额查询路径 ──
    if template_type == TEMPLATE_TYPE_BALANCE {
        // 按 app 区分的凭据存储格式提取 Base URL 与 API Key
        let (base_url, api_key) = resolve_native_credentials(app_type, provider);

        return crate::services::balance::get_balance(&base_url, &api_key)
            .await
            .map_err(|e| format!("Failed to query balance: {e}"));
    }

    // ── 官方订阅额度查询路径 ──
    if template_type == TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION {
        if !usage_script.map(|s| s.enabled).unwrap_or(false) {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: Some("Usage query is disabled".to_string()),
            });
        }

        // CLI 凭据（对 codex/claude 而言 CLI 凭据是 ChatGPT/Claude 订阅，跨了
        // 订阅体系，查出来的数字张冠李戴）。
        let quota = {
            crate::services::subscription::get_subscription_quota(app_type.as_str())
                .await
                .map_err(|e| format!("Failed to query subscription quota: {e}"))?
        };

        if !quota.success {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: quota.error.or(quota.credential_message),
            });
        }

        let data: Vec<crate::provider::UsageData> = quota
            .tiers
            .iter()
            .map(|tier| crate::provider::UsageData {
                plan_name: Some(tier.name.clone()),
                remaining: Some(100.0 - tier.utilization),
                total: Some(100.0),
                used: Some(tier.utilization),
                unit: Some("%".to_string()),
                is_valid: Some(true),
                invalid_message: None,
                extra: tier.resets_at.clone(),
            })
            .collect();

        return Ok(crate::provider::UsageResult {
            success: true,
            data: if data.is_empty() { None } else { Some(data) },
            error: None,
        });
    }

    // ── 通用 JS 脚本路径 ──
    ProviderService::query_usage_for_provider(app_type, stored_provider)
        .await
        .map_err(|e| e.to_string())
}

pub(crate) async fn codex_quota(
    app: &tauri::AppHandle,
    app_state: &AppState,
    account_id: Option<String>,
    manager: &CodexOAuthManager,
    on_cached: fn(&tauri::AppHandle),
) -> Result<SubscriptionQuota, String> {
    // 解析最终使用的账号 ID：显式 > 默认账号 > 无账号 (not_found)
    let resolved = match account_id {
        Some(id) => Some(id.trim().to_string()),
        None => manager.default_account_id().await,
    };
    let Some(id) = resolved else {
        return Ok(SubscriptionQuota::not_found("codex_oauth"));
    };

    let result = query_codex_oauth_quota_for(manager, &id).await;
    // Cache by the resolved account, even if the default/binding changes while
    // the request is in flight. Transport errors retain the last good snapshot;
    // authentication/HTTP failures replace it so the tray hides invalid quotas.
    if let Ok(quota) = &result {
        app_state.usage_cache.put_codex_oauth(id, quota.clone());
        on_cached(app);
    }
    result
}

async fn query_codex_oauth_quota_for(
    manager: &CodexOAuthManager,
    id: &str,
) -> Result<SubscriptionQuota, String> {
    // 获取（必要时自动刷新）access_token
    let token = match manager.get_valid_token_for_account(id).await {
        Ok(t) => t,
        // 网络 / 刷新端点暂时失败不代表登录失效：以 Err 传播，前端 retry 并保留
        // 上次成功值，托盘缓存也不被覆盖；只有确定的凭据问题才标成过期。
        Err(e) if is_transient_token_error(&e) => {
            return Err(format!("Codex OAuth token unavailable: {e}"));
        }
        Err(e) => {
            return Ok(SubscriptionQuota::error(
                "codex_oauth",
                CredentialStatus::Expired,
                format!("Codex OAuth token unavailable: {e}"),
            ));
        }
    };
    let chatgpt_account_id = manager
        .chatgpt_account_id_for_account(id)
        .await
        .map_err(|e| e.to_string())?;

    // 瞬时传输失败以 Err 传播（前端 reject → retry + 保留上次成功值）。
    query_codex_quota(
        &token,
        Some(&chatgpt_account_id),
        "codex_oauth",
        "Codex OAuth access token expired or rejected. Please re-login via cc-switch.",
    )
    .await
}

fn is_transient_token_error(error: &CodexOAuthError) -> bool {
    matches!(
        error,
        CodexOAuthError::NetworkError(_)
            | CodexOAuthError::TokenFetchFailed(_)
            | CodexOAuthError::IoError(_)
    )
}

pub(crate) async fn claude_quota(
    app: &tauri::AppHandle,
    app_state: &AppState,
    account_id: String,
    on_cached: fn(&tauri::AppHandle),
) -> Result<crate::services::subscription::ClaudeAccountQuota, String> {
    let account_id = account_id.trim().to_string();
    let result = crate::services::subscription::get_claude_account_quota(
        crate::config::get_app_config_dir(),
        account_id.clone(),
    )
    .await;
    if let Ok(quota) = &result {
        app_state
            .usage_cache
            .put_claude_account(account_id, quota.quota.clone());
        on_cached(app);
    }
    result
}

pub(crate) async fn subscription_quota(
    app: &tauri::AppHandle,
    state: &AppState,
    tool: String,
    on_cached: fn(&tauri::AppHandle),
) -> Result<SubscriptionQuota, String> {
    let app_type = AppType::from_str(&tool).map_err(|e| e.to_string())?;
    let ticket = state
        .usage_cache
        .begin_subscription(&app_type)
        .ok_or_else(|| "Subscription identity is changing; retry the query".to_string())?;
    let snapshot = match app.try_state::<AgyAccountState>() {
        Some(agy) if tool == "agy" => agy_quota(&agy.0, None).await,
        _ => crate::services::subscription::get_subscription_quota(&tool).await,
    }?;
    use crate::services::usage_cache::SubscriptionPublication;
    match state
        .usage_cache
        .finish_subscription(&app_type, ticket, &snapshot)
    {
        SubscriptionPublication::Invalidated => {
            return Err("Subscription identity changed; retry the query".into())
        }
        SubscriptionPublication::Superseded(newer) => return Ok(newer),
        SubscriptionPublication::Published => (),
    }
    let payload =
        serde_json::json!({"kind":"subscription", "appType":tool, "revision":ticket.to_string()});
    if let Err(e) = app.emit("usage-cache-updated", payload) {
        log::error!("Subscription notification failed: {e}");
    }
    on_cached(app);
    Ok(snapshot)
}

/// Antigravity 官方登录的额度。指定账号就查它；不指定就查 agy 现在登着的号。都用 CC Switch
/// 存的令牌直接问 Google（约 1 秒），认不出 agy 的登录、或这个平台不能切号时，改问 agy 的
/// `/usage`（要先启动 agy，七八秒）。不能切号的平台忽略绑定，和打开终端一致。
pub(crate) async fn agy_quota(
    manager: &AgyAccountManager,
    account_id: Option<&str>,
) -> Result<SubscriptionQuota, String> {
    if !crate::services::agy_account::keychain::supported() {
        return crate::services::subscription_agy::get_agy_subscription_quota().await;
    }
    let result = match account_id {
        Some(account_id) => manager.quota(account_id).await,
        None => match manager.live_quota().await {
            Some(result) => result,
            None => return crate::services::subscription_agy::get_agy_subscription_quota().await,
        },
    };
    Ok(match result {
        Ok(tiers) => SubscriptionQuota {
            tool: "agy".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: None,
            success: true,
            tiers,
            extra_usage: None,
            reset_credits: None,
            credits_balance: None,
            error: None,
            queried_at: Some(chrono::Utc::now().timestamp_millis()),
        },
        Err(AccountQuotaError::NotFound) => SubscriptionQuota::not_found("agy"),
        Err(AccountQuotaError::NeedsReauth) => SubscriptionQuota::error(
            "agy",
            CredentialStatus::Expired,
            "Antigravity sign-in expired".to_string(),
        ),
        Err(AccountQuotaError::Failed(message)) => {
            SubscriptionQuota::error("agy", CredentialStatus::Valid, message)
        }
    })
}

#[cfg(test)]
mod native_query_credentials_tests {
    use super::{resolve_coding_plan_credentials, resolve_native_credentials};
    use crate::app_config::AppType;
    use crate::provider::{Provider, UsageScript};
    use serde_json::json;

    fn usage_script(
        coding_plan_provider: Option<&str>,
        base_url: Option<&str>,
        api_key: Option<&str>,
    ) -> UsageScript {
        UsageScript {
            enabled: true,
            language: "javascript".to_string(),
            code: String::new(),
            timeout: Some(10),
            api_key: api_key.map(str::to_string),
            base_url: base_url.map(str::to_string),
            access_token: None,
            user_id: None,
            template_type: Some("token_plan".to_string()),
            auto_query_interval: None,
            coding_plan_provider: coding_plan_provider.map(str::to_string),
            access_key_id: None,
            secret_access_key: None,
            team_organization_id: None,
            team_project_id: None,
        }
    }

    #[test]
    fn delegates_to_provider_for_codex() {
        let provider = Provider::with_id(
            "test".to_string(),
            "Test".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-codex" },
                "config": "model_provider = \"deepseek\"\n\
                           [model_providers.deepseek]\n\
                           base_url = \"https://api.deepseek.com\"\n",
            }),
            None,
        );
        let (base_url, api_key) = resolve_native_credentials(&AppType::Codex, Some(&provider));
        assert_eq!(base_url, "https://api.deepseek.com");
        assert_eq!(api_key, "sk-codex");
    }

    #[test]
    fn missing_provider_yields_empty() {
        let (base_url, api_key) = resolve_native_credentials(&AppType::Codex, None);
        assert!(base_url.is_empty());
        assert!(api_key.is_empty());
    }

    #[test]
    fn zenmux_coding_plan_uses_script_credentials_first() {
        let provider = Provider::with_id(
            "test".to_string(),
            "Test".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://provider.zenmux.example/v1",
                    "ANTHROPIC_AUTH_TOKEN": "sk-provider"
                }
            }),
            None,
        );
        let script = usage_script(
            Some("zenmux"),
            Some("https://script.zenmux.example/api/usage/"),
            Some("sk-script"),
        );

        let (base_url, api_key) =
            resolve_coding_plan_credentials(&AppType::Claude, Some(&provider), Some(&script));

        assert_eq!(base_url, "https://script.zenmux.example/api/usage");
        assert_eq!(api_key, "sk-script");
    }

    #[test]
    fn zenmux_coding_plan_falls_back_to_provider_credentials() {
        let provider = Provider::with_id(
            "test".to_string(),
            "Test".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://provider.zenmux.example/v1",
                    "ANTHROPIC_AUTH_TOKEN": "sk-provider"
                }
            }),
            None,
        );
        let script = usage_script(Some("zenmux"), Some("https://script.zenmux.example"), None);

        let (base_url, api_key) =
            resolve_coding_plan_credentials(&AppType::Claude, Some(&provider), Some(&script));

        assert_eq!(base_url, "https://provider.zenmux.example/v1");
        assert_eq!(api_key, "sk-provider");
    }
}
