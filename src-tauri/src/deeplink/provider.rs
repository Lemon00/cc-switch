//! Provider import from deep link
//!
//! Handles importing provider configurations via ccswitch:// URLs.

use super::codex_link::{self, CodexLinkConfig};
use super::utils::{decode_base64_param, infer_homepage_from_endpoint, validate_url};
use super::DeepLinkImportRequest;
use crate::error::AppError;
use crate::provider::{Provider, ProviderMeta, UsageScript};
use crate::services::ProviderService;
use crate::store::AppState;
use crate::AppType;
use serde_json::json;
use std::str::FromStr;

/// Import a provider from a deep link request
///
/// This function:
/// 1. Validates the request
/// 2. Merges config file if provided (v3.8+)
/// 3. Converts it to a Provider structure
/// 4. Delegates to ProviderService for actual import
/// 5. Optionally sets as current provider if enabled=true
pub fn import_provider_from_deeplink(
    state: &AppState,
    request: DeepLinkImportRequest,
) -> Result<String, AppError> {
    import_provider_with_receipt(state, request).map(|receipt| receipt.id)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderImportReceipt {
    pub id: String,
    pub activation_error: Option<String>,
    pub warnings: Vec<String>,
}

pub fn import_provider_with_receipt(
    state: &AppState,
    request: DeepLinkImportRequest,
) -> Result<ProviderImportReceipt, AppError> {
    let _dataset = cc_switch_core::dataset::read()?;
    // Verify this is a provider request
    if request.resource != "provider" {
        return Err(AppError::InvalidInput(format!(
            "Expected provider resource, got '{}'",
            request.resource
        )));
    }

    // Step 1: Merge config file if provided (v3.8+)
    let mut merged_request = parse_and_merge_config(&request)?;

    // Extract required fields (now as Option)
    let app_str = merged_request
        .app
        .clone()
        .ok_or_else(|| AppError::InvalidInput("Missing 'app' field for provider".to_string()))?;

    let api_key = merged_request.api_key.as_ref().ok_or_else(|| {
        AppError::InvalidInput("API key is required (either in URL or config file)".to_string())
    })?;

    if api_key.is_empty() {
        return Err(AppError::InvalidInput(
            "API key cannot be empty".to_string(),
        ));
    }

    // Get endpoint: supports comma-separated multiple URLs (first is primary)
    let endpoint_str = merged_request.endpoint.as_ref().ok_or_else(|| {
        AppError::InvalidInput("Endpoint is required (either in URL or config file)".to_string())
    })?;

    // Parse endpoints: split by comma, first is primary
    let all_endpoints: Vec<String> = endpoint_str
        .split(',')
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect();

    let primary_endpoint = all_endpoints
        .first()
        .ok_or_else(|| AppError::InvalidInput("Endpoint cannot be empty".to_string()))?;

    // Auto-infer homepage from endpoint if not provided
    if merged_request
        .homepage
        .as_ref()
        .is_none_or(|s| s.is_empty())
    {
        merged_request.homepage = infer_homepage_from_endpoint(primary_endpoint);
    }

    let homepage = merged_request.homepage.as_ref().ok_or_else(|| {
        AppError::InvalidInput("Homepage is required (either in URL or config file)".to_string())
    })?;

    if homepage.is_empty() {
        return Err(AppError::InvalidInput(
            "Homepage cannot be empty".to_string(),
        ));
    }

    let name = merged_request
        .name
        .clone()
        .ok_or_else(|| AppError::InvalidInput("Missing 'name' field for provider".to_string()))?;

    // Parse app type
    let app_type = AppType::from_str(&app_str)
        .map_err(|_| AppError::InvalidInput(format!("Invalid app type: {app_str}")))?;

    // Build provider configuration based on app type
    let mut provider = build_provider_from_request(&app_type, &merged_request)?;

    provider.id = new_provider_id(&app_type, &name);

    let provider_id = provider.id.clone();

    let additive = app_type.is_additive_mode();
    let activate = if additive {
        merged_request.enabled.unwrap_or(true)
    } else {
        merged_request.enabled.unwrap_or(false)
    };

    if additive {
        ProviderService::add(state, app_type.clone(), provider, activate)?;
    } else {
        ProviderService::add_without_switching(state, app_type.clone(), provider)?;
    }

    let mut warnings = Vec::new();
    // Add extra endpoints as custom endpoints (skip first one as it's the primary)
    for ep in all_endpoints.iter().skip(1) {
        let normalized = ep.trim().trim_end_matches('/').to_string();
        if !normalized.is_empty() {
            if let Err(e) = ProviderService::add_custom_endpoint(
                state,
                app_type.clone(),
                &provider_id,
                normalized.clone(),
            ) {
                warnings.push(format!(
                    "Additional endpoint: {}",
                    crate::error_for_log(&e.to_string())
                ));
                log::warn!(
                    "Failed to add custom endpoint '{}': {e}",
                    crate::url_for_log(&normalized)
                );
            }
        }
    }

    // If enabled=true, set as current provider.
    let activation_error = if !additive && activate {
        match ProviderService::switch(state, app_type.clone(), &provider_id) {
            Ok(result) => {
                warnings.extend(result.warnings);
                None
            }
            Err(error) => Some(crate::error_for_log(&error.to_string())),
        }
    } else {
        None
    };
    Ok(ProviderImportReceipt {
        id: provider_id,
        activation_error,
        warnings,
    })
}

fn new_provider_id(app_type: &AppType, name: &str) -> String {
    if matches!(app_type, AppType::OpenCode) {
        // Display names may be Unicode, but new OpenCode IDs must pass the editor's slug validation.
        let slug = name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase();
        let slug = if slug.is_empty() { "provider" } else { &slug };
        format!("{slug}-{}", uuid::Uuid::new_v4().simple())
    } else {
        let sanitized_name = name
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
            .collect::<String>()
            .to_lowercase();
        format!("{sanitized_name}-{}", uuid::Uuid::new_v4())
    }
}

/// 链接声明的接口格式（`apiFormat`）。站长只学这一套词，各应用换算成自己的字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiFormat {
    Anthropic,
    OpenAiChat,
    OpenAiResponses,
    GeminiNative,
}

impl ApiFormat {
    const VALUES: &'static str = "anthropic, openai_chat, openai_responses, gemini_native";

    fn parse(value: &str) -> Result<Self, AppError> {
        match value.trim() {
            "anthropic" => Ok(Self::Anthropic),
            "openai_chat" => Ok(Self::OpenAiChat),
            "openai_responses" => Ok(Self::OpenAiResponses),
            "gemini_native" => Ok(Self::GeminiNative),
            other => Err(AppError::InvalidInput(format!(
                "Unsupported apiFormat '{other}'; use one of: {}",
                Self::VALUES
            ))),
        }
    }

    fn native_value(self, app_type: &AppType) -> Option<&'static str> {
        use ApiFormat::*;
        match (app_type, self) {
            (AppType::Claude, Anthropic) => Some("anthropic"),
            (AppType::Claude | AppType::Codex | AppType::Agy, OpenAiChat) => Some("openai_chat"),
            (AppType::Claude | AppType::Codex, OpenAiResponses) => Some("openai_responses"),
            (AppType::Claude | AppType::Codex | AppType::Agy, GeminiNative) => {
                Some("gemini_native")
            }
            (AppType::Codex, Anthropic) => Some("anthropic"),
            (AppType::OpenCode, Anthropic) => Some("aisdk:@ai-sdk/anthropic"),
            (AppType::OpenCode, OpenAiChat) => Some("aisdk:@ai-sdk/openai-compatible"),
            (AppType::OpenCode, OpenAiResponses) => Some("aisdk:@ai-sdk/openai"),
            (AppType::OpenCode, GeminiNative) => Some("aisdk:@ai-sdk/google"),

            _ => None,
        }
    }

    /// 链接没写 `apiFormat` 时各应用用的格式（保持旧链接的行为）。
    fn default_for(app_type: &AppType) -> Self {
        match app_type {
            AppType::Claude => Self::Anthropic,
            AppType::Codex => Self::OpenAiResponses,
            AppType::Agy => Self::GeminiNative,
            _ => Self::OpenAiChat,
        }
    }
}

/// 核对链接的 `apiFormat` 在这个应用上是否可用（解析和导入两处都调）。
pub(super) fn check_api_format(app: &str, value: &str) -> Result<(), AppError> {
    let app_type = AppType::from_str(app)
        .map_err(|_| AppError::InvalidInput(format!("Invalid app type: {app}")))?;
    let format = ApiFormat::parse(value)?;
    if format.native_value(&app_type).is_none() {
        return Err(AppError::InvalidInput(format!(
            "apiFormat '{}' is not supported for app '{app}'",
            value.trim()
        )));
    }
    Ok(())
}

/// 链接声明的格式，已核对过这个应用支持它；没写时为 `None`。
fn link_api_format(
    app_type: &AppType,
    request: &DeepLinkImportRequest,
) -> Result<Option<ApiFormat>, AppError> {
    let Some(value) = request.api_format.as_deref() else {
        return Ok(None);
    };
    check_api_format(app_type.as_str(), value)?;
    ApiFormat::parse(value).map(Some)
}

/// 应用配置里选择协议的字段值：链接写了就按链接，没写用应用默认。
fn native_protocol(app_type: &AppType, api_format: Option<ApiFormat>) -> &'static str {
    let format = api_format.unwrap_or_else(|| ApiFormat::default_for(app_type));
    format
        .native_value(app_type)
        .or_else(|| ApiFormat::default_for(app_type).native_value(app_type))
        .unwrap_or_default()
}

pub(super) fn check_link_values(
    app_type: &AppType,
    request: &DeepLinkImportRequest,
) -> Result<(), AppError> {
    if !app_type.is_additive_mode() {
        return Ok(());
    }
    let fields = [
        ("name", request.name.as_deref()),
        ("endpoint", request.endpoint.as_deref()),
        ("apiKey", request.api_key.as_deref()),
        ("model", request.model.as_deref()),
    ];
    for (field, value) in fields {
        let Some(value) = value else { continue };
        if has_dynamic_reference(value) {
            return Err(AppError::InvalidInput(format!(
                "The link's '{field}' uses syntax that {} would expand into a command, an \
                 environment variable or a local file; it cannot be imported from a link. Add the \
                 provider manually instead.",
                app_type.as_str()
            )));
        }
    }
    Ok(())
}

fn has_dynamic_reference(value: &str) -> bool {
    value.contains("${") || value.contains("{env:") || value.contains("{file:")
}

/// Build a Provider structure from a deep link request
pub(crate) fn build_provider_from_request(
    app_type: &AppType,
    request: &DeepLinkImportRequest,
) -> Result<Provider, AppError> {
    let api_format = link_api_format(app_type, request)?;
    check_link_values(app_type, request)?;
    let settings_config = match app_type {
        AppType::Claude => build_claude_settings(request),
        AppType::Codex => build_codex_settings(request)?,

        AppType::OpenCode => build_opencode_settings(request, api_format),

        AppType::Dsh => {
            return Err(AppError::InvalidInput(
                "Add DeepSeek Harness providers from the DeepSeek Harness page".into(),
            ));
        }

        AppType::Agy => {
            let mut settings = json!({ "env": {
                "GEMINI_API_KEY": request.api_key,
                "GOOGLE_GEMINI_BASE_URL": get_primary_endpoint(request),
            }});
            let config = decode_link_config(request)?;
            let mut gateway = agy_model_table(
                config.as_ref().and_then(|value| value.get("gateway")),
                request.model.as_deref(),
            )?;
            if api_format == Some(ApiFormat::OpenAiChat) {
                gateway.insert("wireProtocol".into(), json!("openai"));
            }
            if !gateway.is_empty() {
                settings["gateway"] = serde_json::Value::Object(gateway);
            }
            settings
        }
    };

    // Build usage script configuration if provided
    let mut meta = build_provider_meta(app_type, request)?;
    if matches!(app_type, AppType::Claude | AppType::Codex) {
        if let Some(value) = api_format.and_then(|format| format.native_value(app_type)) {
            meta.get_or_insert_with(ProviderMeta::default).api_format = Some(value.to_string());
        }
    }

    let provider = Provider {
        id: String::new(), // Will be generated by caller
        name: request.name.clone().unwrap_or_default(),
        settings_config,
        website_url: request.homepage.clone(),
        category: None,
        created_at: None,
        sort_index: None,
        notes: request.notes.clone(),
        meta,
        icon: request.icon.clone(),
        icon_color: None,
        in_failover_queue: false,
    };

    Ok(provider)
}

/// Get primary endpoint from request (first one if comma-separated)
fn get_primary_endpoint(request: &DeepLinkImportRequest) -> String {
    request
        .endpoint
        .as_ref()
        .and_then(|ep| ep.split(',').next())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn normalize_deeplink_api_key(api_key: &str) -> String {
    api_key.trim().to_string()
}

fn normalize_deeplink_base_url(base_url: &str) -> String {
    base_url.trim().trim_end_matches('/').to_string()
}

fn usage_api_key_override(request: &DeepLinkImportRequest) -> Option<String> {
    let usage_api_key = normalize_deeplink_api_key(request.usage_api_key.as_deref()?);
    if usage_api_key.is_empty() {
        return None;
    }

    let provider_api_key = request
        .api_key
        .as_deref()
        .map(normalize_deeplink_api_key)
        .unwrap_or_default();

    if !provider_api_key.is_empty() && usage_api_key == provider_api_key {
        None
    } else {
        Some(usage_api_key)
    }
}

fn usage_base_url_override(request: &DeepLinkImportRequest) -> Option<String> {
    let usage_base_url = normalize_deeplink_base_url(request.usage_base_url.as_deref()?);
    if usage_base_url.is_empty() {
        return None;
    }

    let provider_base_url = normalize_deeplink_base_url(&get_primary_endpoint(request));

    if !provider_base_url.is_empty() && usage_base_url == provider_base_url {
        None
    } else {
        Some(usage_base_url)
    }
}

/// 主地址命中套餐用量路由表时返回套餐 id，规则同前端 `injectCodingPlanUsageScript`：
/// 所有应用一视同仁，只有 ZenMux 限 Claude（它的查询直接 GET base_url，
/// 其他应用的推理地址没验证过能返回额度）。
fn link_coding_plan_provider(
    app_type: &AppType,
    request: &DeepLinkImportRequest,
) -> Option<&'static str> {
    let id = crate::services::coding_plan::detect_provider_id(&get_primary_endpoint(request))?;
    (id != "zenmux" || matches!(app_type, AppType::Claude)).then_some(id)
}

/// Build provider meta with usage script configuration
fn build_provider_meta(
    app_type: &AppType,
    request: &DeepLinkImportRequest,
) -> Result<Option<ProviderMeta>, AppError> {
    let coding_plan_provider = link_coding_plan_provider(app_type, request);

    // Check if any usage script fields are provided
    if coding_plan_provider.is_none()
        && request.usage_script.is_none()
        && request.usage_enabled.is_none()
        && request.usage_api_key.is_none()
        && request.usage_base_url.is_none()
        && request.usage_access_token.is_none()
        && request.usage_user_id.is_none()
        && request.usage_auto_interval.is_none()
    {
        return Ok(None);
    }

    // Decode usage script code if provided
    let code = if let Some(script_b64) = &request.usage_script {
        let decoded = decode_base64_param("usage_script", script_b64)?;
        String::from_utf8(decoded)
            .map_err(|e| AppError::InvalidInput(format!("Invalid UTF-8 in usage_script: {e}")))?
    } else {
        String::new()
    };

    // 套餐地址且没带脚本：和在应用里新建一样，按套餐额度查询并默认启用
    // （链接写了 `usageEnabled` 仍照办）。额度走后端固定端点，不执行任何脚本。
    // 火山例外：查额度要账号级 AccessKey，链接里没有，默认启用只会显示「额度查询失败」，
    // 所以只预选套餐不启用（前端 `codingPlanEnabledByDefault` 与此一致）。
    if let (Some(provider_id), true) = (coding_plan_provider, code.is_empty()) {
        return Ok(Some(ProviderMeta {
            usage_script: Some(UsageScript {
                enabled: request.usage_enabled.unwrap_or(provider_id != "volcengine"),
                language: "javascript".to_string(),
                code,
                timeout: Some(10),
                api_key: usage_api_key_override(request),
                base_url: usage_base_url_override(request),
                access_token: None,
                user_id: None,
                template_type: Some("token_plan".to_string()),
                auto_query_interval: request.usage_auto_interval.or(Some(5)),
                coding_plan_provider: Some(provider_id.to_string()),
                access_key_id: None,
                secret_access_key: None,
                team_organization_id: None,
                team_project_id: None,
            }),
            ..Default::default()
        }));
    }

    // 启用状态：链接写了 `usageEnabled` 就照办；没写时，带了脚本就启用。
    //
    // 站长放脚本就是为了让用户看到余额，导入后还要再手动打开一次是多余的一步。
    // 默认启用的代价可控：脚本跑在受限的 QuickJS 里，只能发一个请求，且必须是
    // 与 base_url 同源的 HTTPS（`usage_script::validate_request_url`；深链接导入
    // 的脚本没有 template_type，不算自定义模板，这项检查不会被跳过）。
    //
    // 用户的同意仍然体现在确认框：完整的脚本正文和启用徽章都展示过之后才点导入，
    // 所以那两处展示是本设计的承重部分，不可省略。前端徽章的判断必须和这里一致。
    // 链接想导入但不启用，就显式写 `usageEnabled=false`。
    let enabled = request.usage_enabled.unwrap_or(!code.is_empty());

    let usage_script = UsageScript {
        enabled,
        language: "javascript".to_string(),
        code,
        timeout: Some(10),
        api_key: usage_api_key_override(request),
        base_url: usage_base_url_override(request),
        access_token: request.usage_access_token.clone(),
        user_id: request.usage_user_id.clone(),
        template_type: None, // Deeplink providers don't specify template type (will use backward compatibility logic)
        auto_query_interval: request.usage_auto_interval,
        coding_plan_provider: None,
        access_key_id: None,
        secret_access_key: None,
        team_organization_id: None,
        team_project_id: None,
    };

    Ok(Some(ProviderMeta {
        usage_script: Some(usage_script),
        ..Default::default()
    }))
}

/// Build Claude settings configuration
///
/// Merges env from the inline config (if any) with the standard fields from URL params.
/// URL params take priority — they overwrite same-named fields from the config.
/// Non-standard env fields (e.g. `ANTHROPIC_CUSTOM_HEADERS`, `API_TIMEOUT_MS`,
/// `CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS`, ...) are preserved as-is so that
/// providers requiring extra environment variables work after deeplink import.
fn build_claude_settings(request: &DeepLinkImportRequest) -> serde_json::Value {
    // Start from the full env block in the inline config (if present), so any
    // custom env vars the user passed via `config=<base64-json>` survive the
    // import. Falling back to an empty map keeps the previous behavior for
    // deeplinks that don't carry a config field.
    let mut env = extract_claude_config_env(request).unwrap_or_default();

    // Now overwrite / fill in the standard fields from URL params. URL params
    // are authoritative because they're what the deeplink builder put on the
    // wire — for Claude these are: ANTHROPIC_AUTH_TOKEN, ANTHROPIC_BASE_URL,
    // ANTHROPIC_MODEL, and the haiku/sonnet/opus/fable model aliases.
    env.insert(
        "ANTHROPIC_AUTH_TOKEN".to_string(),
        json!(request.api_key.clone().unwrap_or_default()),
    );
    env.insert(
        "ANTHROPIC_BASE_URL".to_string(),
        json!(get_primary_endpoint(request)),
    );

    // Add default model if provided
    if let Some(model) = &request.model {
        env.insert("ANTHROPIC_MODEL".to_string(), json!(model));
    }

    // Add Claude-specific model fields (v3.7.1+)
    if let Some(haiku_model) = &request.haiku_model {
        env.insert(
            "ANTHROPIC_DEFAULT_HAIKU_MODEL".to_string(),
            json!(haiku_model),
        );
    }
    if let Some(sonnet_model) = &request.sonnet_model {
        env.insert(
            "ANTHROPIC_DEFAULT_SONNET_MODEL".to_string(),
            json!(sonnet_model),
        );
    }
    if let Some(opus_model) = &request.opus_model {
        env.insert(
            "ANTHROPIC_DEFAULT_OPUS_MODEL".to_string(),
            json!(opus_model),
        );
    }
    if let Some(fable_model) = &request.fable_model {
        env.insert(
            "ANTHROPIC_DEFAULT_FABLE_MODEL".to_string(),
            json!(fable_model),
        );
    }

    json!({ "env": env })
}

/// Decode and extract the `env` object from the deeplink's inline config payload.
///
/// Returns `None` when no config is attached, when the payload can't be
/// decoded/parsed, or when it doesn't contain a Claude-style `env` object.
/// This is a best-effort accessor — we deliberately don't surface parse
/// errors here because `parse_and_merge_config` will have already validated
/// the payload during the merge phase; any failure at this point just means
/// "fall back to URL-param-only behavior".
fn extract_claude_config_env(
    request: &DeepLinkImportRequest,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    // Only the inline base64 config carries an env block. Remote config_url
    // is not implemented yet (see parse_and_merge_config), so nothing else to
    // try here.
    let config_b64 = request.config.as_ref()?;

    // Honor the declared format; default to JSON like parse_and_merge_config does.
    let format = request.config_format.as_deref().unwrap_or("json");
    if format != "json" {
        // Claude config is always JSON in practice. TOML/other formats aren't
        // expected on this app path, so don't try to handle them — safer to
        // fall back than to risk silently producing the wrong shape.
        return None;
    }

    // Decode the base64 payload. We re-decode here rather than threading the
    // already-decoded value through every build_* function, because the call
    // graph (parse_and_merge_config is pub and called separately for preview)
    // makes signature changes invasive. Decode cost is negligible on this
    // one-shot import path.
    let decoded = decode_base64_param("config", config_b64).ok()?;
    let json_str = std::str::from_utf8(&decoded).ok()?;
    let value: serde_json::Value = serde_json::from_str(json_str).ok()?;

    // Pull out the env object — same shape as Claude's own settings.json.
    value.get("env").and_then(|v| v.as_object()).cloned()
}

/// Build Codex settings configuration
///
/// 链接附带了 `config.toml` 时，按白名单收下其中属于这个供应商的部分（[`codex_link`]）；
/// 没带时用固定模板。模板的字节由 golden 测试锁住：降级后旧版会把行里的 config 整份写进
/// live，已发布的行形状不能变。
fn build_codex_settings(request: &DeepLinkImportRequest) -> Result<serde_json::Value, AppError> {
    let provider_display_name = request
        .name
        .as_deref()
        .unwrap_or("custom")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    let provider_display_name = if provider_display_name.is_empty() {
        "custom".to_string()
    } else {
        provider_display_name
    };

    // Model name: use deeplink model or default
    let model_name = request
        .model
        .as_deref()
        .unwrap_or("gpt-5-codex")
        .to_string();

    // Endpoint: normalize trailing slashes (use primary endpoint only)
    let endpoint = get_primary_endpoint(request)
        .trim()
        .trim_end_matches('/')
        .to_string();

    let link_config = match decode_link_config(request)? {
        Some(config) => codex_link::config_text(&config)?,
        None => None,
    };
    if let Some(text) = link_config {
        let config = CodexLinkConfig::parse(&text)?.render(
            &provider_display_name,
            &endpoint,
            &model_name,
            request.api_key.as_deref().unwrap_or_default(),
        )?;
        return Ok(json!({
            "auth": {
                "OPENAI_API_KEY": request.api_key,
            },
            "config": config
        }));
    }

    let provider_display_name = toml_edit::Value::from(provider_display_name.as_str()).to_string();
    let model_name = toml_edit::Value::from(model_name.as_str()).to_string();
    let endpoint = toml_edit::Value::from(endpoint.as_str()).to_string();

    // Build config.toml content
    let config_toml = format!(
        r#"model_provider = "custom"
model = {model_name}
model_reasoning_effort = "high"

[model_providers.custom]
name = {provider_display_name}
base_url = {endpoint}
wire_api = "responses"
requires_openai_auth = true
"#
    );

    Ok(json!({
        "auth": {
            "OPENAI_API_KEY": request.api_key,
        },
        "config": config_toml
    }))
}

/// Build OpenCode settings configuration
fn build_opencode_settings(
    request: &DeepLinkImportRequest,
    api_format: Option<ApiFormat>,
) -> serde_json::Value {
    let endpoint = get_primary_endpoint(request);

    // Build settings object
    let mut settings = serde_json::Map::new();
    if !endpoint.is_empty() {
        settings.insert("baseURL".to_string(), json!(endpoint));
    }
    if let Some(api_key) = &request.api_key {
        settings.insert("apiKey".to_string(), json!(api_key));
    }

    // Build models object
    let mut models = serde_json::Map::new();
    if let Some(model) = &request.model {
        models.insert(model.clone(), json!({ "modelID": model, "name": model }));
    }

    // Default to OpenCode V2 provider package
    json!({
        "package": native_protocol(&AppType::OpenCode, api_format),
        "settings": settings,
        "models": models
    })
}

// =============================================================================
// Config Merge Logic
// =============================================================================

/// 解码链接的 `config` 参数（Base64），按 `configFormat` 解析成 JSON 值。没带时返回 `None`。
fn decode_link_config(
    request: &DeepLinkImportRequest,
) -> Result<Option<serde_json::Value>, AppError> {
    let config_content = if let Some(config_b64) = &request.config {
        let decoded = decode_base64_param("config", config_b64)?;
        String::from_utf8(decoded)
            .map_err(|e| AppError::InvalidInput(format!("Invalid UTF-8 in config: {e}")))?
    } else if request.config_url.is_some() {
        return Err(AppError::InvalidInput(
            "Remote config URL is not yet supported. Use inline config instead.".to_string(),
        ));
    } else {
        return Ok(None);
    };

    let format = request.config_format.as_deref().unwrap_or("json");
    let config_value = match format {
        "json" => serde_json::from_str(&config_content)
            .map_err(|e| AppError::InvalidInput(format!("Invalid JSON config: {e}")))?,
        "toml" => {
            let toml_value: toml::Value = toml::from_str(&config_content)
                .map_err(|e| AppError::InvalidInput(format!("Invalid TOML config: {e}")))?;
            serde_json::to_value(toml_value)
                .map_err(|e| AppError::Message(format!("Failed to convert TOML to JSON: {e}")))?
        }
        _ => {
            return Err(AppError::InvalidInput(format!(
                "Unsupported config format: {format}"
            )))
        }
    };
    Ok(Some(config_value))
}

/// Parse and merge configuration from Base64 encoded config or remote URL
///
/// Priority: URL params > inline config > remote config
pub fn parse_and_merge_config(
    request: &DeepLinkImportRequest,
) -> Result<DeepLinkImportRequest, AppError> {
    let Some(config_value) = decode_link_config(request)? else {
        validate_provider_urls(request)?;
        return Ok(request.clone());
    };

    // Extract values from config based on app type and merge with URL params
    let mut merged = request.clone();

    // MCP, Skill and other resource types don't need config merging
    if request.resource != "provider" {
        return Ok(merged);
    }

    match request.app.as_deref().unwrap_or("") {
        "claude" => merge_claude_config(&mut merged, &config_value)?,
        "codex" => merge_codex_config(&mut merged, &config_value)?,

        "agy" => merge_agy_config(&mut merged, &config_value)?,

        // Additive mode apps use JSON config directly; pass through as-is
        "opencode" | "dsh" => {
            merge_additive_config(&mut merged, &config_value)?;
            // 从 config 里补来的地址和 Key 同样要查，让确认框当场报错
            if let Ok(app_type) = AppType::from_str(request.app.as_deref().unwrap_or("")) {
                check_link_values(&app_type, &merged)?;
            }
        }
        "" => {
            // No app specified, skip merging
            return Ok(merged);
        }
        _ => {
            return Err(AppError::InvalidInput(format!(
                "Invalid app type: {:?}",
                request.app
            )))
        }
    }

    validate_provider_urls(&merged)?;
    Ok(merged)
}

// Config-derived values and direct IPC requests must obey the same URL rules as URL parameters.
fn validate_provider_urls(request: &DeepLinkImportRequest) -> Result<(), AppError> {
    if request.resource != "provider" {
        return Ok(());
    }
    for (field, value) in [
        ("homepage", &request.homepage),
        ("usageBaseUrl", &request.usage_base_url),
    ] {
        if let Some(value) = value.as_deref().filter(|value| !value.trim().is_empty()) {
            validate_url(value, field)?;
        }
    }
    if let Some(endpoints) = &request.endpoint {
        for endpoint in endpoints
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            validate_url(endpoint, "endpoint")?;
        }
    }
    Ok(())
}

/// Merge Claude configuration from config file
fn merge_claude_config(
    request: &mut DeepLinkImportRequest,
    config: &serde_json::Value,
) -> Result<(), AppError> {
    let env = config
        .get("env")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            AppError::InvalidInput("Claude config must have 'env' object".to_string())
        })?;

    // Auto-fill API key if not provided in URL
    if request.api_key.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(token) = env.get("ANTHROPIC_AUTH_TOKEN").and_then(|v| v.as_str()) {
            request.api_key = Some(token.to_string());
        }
    }

    // Auto-fill endpoint if not provided in URL
    if request.endpoint.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(base_url) = env.get("ANTHROPIC_BASE_URL").and_then(|v| v.as_str()) {
            request.endpoint = Some(base_url.to_string());
        }
    }

    // Auto-fill homepage from endpoint if not provided
    if request.homepage.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(endpoint) = request.endpoint.as_ref().filter(|s| !s.is_empty()) {
            request.homepage = infer_homepage_from_endpoint(endpoint);
            if request.homepage.is_none() {
                request.homepage = Some("https://anthropic.com".to_string());
            }
        }
    }

    // Auto-fill model fields (URL params take priority)
    if request.model.is_none() {
        request.model = env
            .get("ANTHROPIC_MODEL")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }
    if request.haiku_model.is_none() {
        request.haiku_model = env
            .get("ANTHROPIC_DEFAULT_HAIKU_MODEL")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }
    if request.sonnet_model.is_none() {
        request.sonnet_model = env
            .get("ANTHROPIC_DEFAULT_SONNET_MODEL")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }
    if request.opus_model.is_none() {
        request.opus_model = env
            .get("ANTHROPIC_DEFAULT_OPUS_MODEL")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }
    if request.fable_model.is_none() {
        request.fable_model = env
            .get("ANTHROPIC_DEFAULT_FABLE_MODEL")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }

    Ok(())
}

/// Merge Codex configuration from config file
fn merge_codex_config(
    request: &mut DeepLinkImportRequest,
    config: &serde_json::Value,
) -> Result<(), AppError> {
    let config_text = codex_link::config_text(config)?;
    // 先过白名单：拒绝的键在确认框打开时就报出来，而不是点了导入才失败
    let link = config_text
        .as_deref()
        .map(CodexLinkConfig::parse)
        .transpose()?;

    // Auto-fill API key from auth.OPENAI_API_KEY or Codex mobile-compatible bearer token.
    if request.api_key.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(api_key) =
            crate::codex_config::extract_codex_api_key(config.get("auth"), config_text.as_deref())
        {
            request.api_key = Some(api_key.to_string());
        }
    }
    if request.api_key.as_ref().is_none_or(|s| s.is_empty())
        && link.as_ref().is_some_and(|link| link.declares_env_key)
    {
        return Err(AppError::InvalidInput(
            "This link supplies its API key indirectly through `env_key`, which cannot be \
             imported from an untrusted link. Add the provider manually and enter the key \
             yourself."
                .to_string(),
        ));
    }

    // Auto-fill endpoint and model from the selected provider table
    if request.endpoint.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(base_url) = link
            .as_ref()
            .and_then(CodexLinkConfig::base_url)
            .or_else(|| {
                config_text
                    .as_deref()
                    .and_then(crate::codex_config::extract_codex_base_url)
            })
        {
            request.endpoint = Some(base_url);
        }
    }
    if request.model.is_none() {
        request.model = link.as_ref().and_then(CodexLinkConfig::model);
    }

    // Auto-fill homepage from endpoint
    if request.homepage.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(endpoint) = request.endpoint.as_ref().filter(|s| !s.is_empty()) {
            request.homepage = infer_homepage_from_endpoint(endpoint);
            if request.homepage.is_none() {
                request.homepage = Some("https://openai.com".to_string());
            }
        }
    }

    Ok(())
}

fn agy_model_table(
    gateway: Option<&serde_json::Value>,
    requested: Option<&str>,
) -> Result<serde_json::Map<String, serde_json::Value>, AppError> {
    use serde_json::{Map, Value};
    let gateway = gateway.filter(|value| !value.is_null());
    if gateway.is_some_and(|value| !value.is_object()) {
        return Err(AppError::InvalidInput(
            "Antigravity config/gateway must be an object".into(),
        ));
    }
    let field = |name: &str| gateway.and_then(|value| value.get(name));
    let input = json!({
        "models": field("models"), "defaultModel": field("defaultModel"),
        "modelOptions": field("modelOptions"),
    });
    crate::services::provider::agy_direct::validate_gateway_options(Some(&input), true)?;
    let default = requested
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .or_else(|| input["defaultModel"].as_str());
    let listed = input["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let mut seen = std::collections::HashSet::new();
    let models: Vec<_> = default
        .into_iter()
        .chain(listed)
        .map(str::trim)
        .filter(|id| !id.is_empty() && seen.insert(*id))
        .collect();
    let mut table = Map::new();
    let Some(first) = models.first() else {
        return Ok(table);
    };
    let mut options = Map::new();
    for &id in &models {
        let given = &input["modelOptions"][id];
        let mut own = Map::new();
        for key in [
            "displayName",
            "maxTokens",
            "maxOutputTokens",
            "supportsThinking",
            "supportsImages",
            "effortVariants",
            "defaultEffort",
        ] {
            if !given[key].is_null() {
                own.insert(key.to_string(), given[key].clone());
            }
        }
        if let Some(Value::Object(known)) =
            cc_switch_core::live::project::agy::gemini_4_model_options(id)
        {
            let custom_limits =
                own.contains_key("maxTokens") || own.contains_key("maxOutputTokens");
            for (key, value) in known {
                if !custom_limits || !matches!(key.as_str(), "maxTokens" | "maxOutputTokens") {
                    own.entry(key).or_insert(value);
                }
            }
        }
        if !own.is_empty() {
            options.insert(id.to_string(), Value::Object(own));
        }
    }
    table.insert("defaultModel".into(), json!(first));
    table.insert("models".into(), json!(models));
    if !options.is_empty() {
        table.insert("modelOptions".into(), Value::Object(options));
    }
    Ok(table)
}

fn merge_agy_config(
    request: &mut DeepLinkImportRequest,
    config: &serde_json::Value,
) -> Result<(), AppError> {
    let env = config.get("env").unwrap_or(config);
    if !env.is_object() {
        return Err(AppError::InvalidInput(
            "Antigravity config/env must be an object".into(),
        ));
    }
    let table = agy_model_table(config.get("gateway"), request.model.as_deref())?;
    if let Some(model) = table
        .get("defaultModel")
        .and_then(serde_json::Value::as_str)
    {
        request.model = Some(model.to_owned());
    }
    if request.model.is_none() {
        request.model = config
            .pointer("/config/model/name")
            .and_then(|value| value.as_str())
            .map(str::to_string);
    }
    merge_agy_env_config(request, env)
}

fn merge_additive_config(
    request: &mut DeepLinkImportRequest,
    config: &serde_json::Value,
) -> Result<(), AppError> {
    let is_opencode = request.app.as_deref() == Some("opencode");

    // Extract api_key from config if not provided in URL
    if request.api_key.as_ref().is_none_or(|s| s.is_empty()) {
        let api_key = match request.app.as_deref() {
            Some("opencode") => config.pointer("/settings/apiKey"),
            Some("dsh") => config.pointer("/options/apiKey"),
            _ => config.get("apiKey").or_else(|| config.get("api_key")),
        };
        if let Some(api_key) = api_key.and_then(|v| v.as_str()) {
            request.api_key = Some(api_key.to_string());
        }
    }

    // Extract endpoint from config if not provided in URL
    if request.endpoint.as_ref().is_none_or(|s| s.is_empty()) {
        let base_url = if is_opencode {
            config.pointer("/settings/baseURL")
        } else {
            config
                .get("baseUrl")
                .or_else(|| config.get("base_url"))
                .or_else(|| config.get("options").and_then(|o| o.get("baseURL")))
        };
        if let Some(base_url) = base_url.and_then(|v| v.as_str()) {
            request.endpoint = Some(base_url.to_string());
        }
    }

    // Auto-fill homepage from endpoint
    if request.homepage.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(endpoint) = request.endpoint.as_ref().filter(|s| !s.is_empty()) {
            request.homepage = infer_homepage_from_endpoint(endpoint);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rapid_same_name_imports_have_independent_ids() {
        for app in [
            crate::AppType::Claude,
            crate::AppType::Codex,
            crate::AppType::OpenCode,
        ] {
            let ids: std::collections::HashSet<_> = (0..1000)
                .map(|_| super::new_provider_id(&app, "Same name"))
                .collect();
            assert_eq!(ids.len(), 1000);
        }
    }
    use super::*;

    #[test]
    fn opencode_deeplink_reads_credentials_from_v2_settings() {
        let mut request = DeepLinkImportRequest {
            resource: "provider".to_string(),
            app: Some("opencode".to_string()),
            ..Default::default()
        };
        merge_additive_config(
            &mut request,
            &serde_json::json!({
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {
                    "baseURL": "https://api.example.com/v1",
                    "apiKey": "secret"
                },
                "models": {"model": {}}
            }),
        )
        .unwrap();
        assert_eq!(
            request.endpoint.as_deref(),
            Some("https://api.example.com/v1")
        );
        assert_eq!(request.api_key.as_deref(), Some("secret"));
    }

    #[test]
    fn dsh_deeplink_reads_credentials_from_its_options() {
        let mut request = DeepLinkImportRequest {
            resource: "provider".to_string(),
            app: Some("dsh".to_string()),
            ..Default::default()
        };
        merge_additive_config(
            &mut request,
            &serde_json::json!({
                "api": "openai-responses",
                "options": {
                    "baseURL": "https://dsh.example.com/v1",
                    "apiKey": "secret"
                },
                "models": {"model": {}}
            }),
        )
        .unwrap();
        assert_eq!(
            request.endpoint.as_deref(),
            Some("https://dsh.example.com/v1")
        );
        assert_eq!(request.api_key.as_deref(), Some("secret"));
    }

    #[test]
    fn build_codex_settings_uses_custom_key_and_preserves_display_name() {
        let request = DeepLinkImportRequest {
            resource: "provider".to_string(),
            app: Some("codex".to_string()),
            name: Some("My \"Relay\"".to_string()),
            endpoint: Some("https://api.example.com/v1/".to_string()),
            api_key: Some("sk-test".to_string()),
            model: Some("gpt-5-codex".to_string()),
            ..Default::default()
        };

        let settings = build_codex_settings(&request).unwrap();
        let config_text = settings
            .get("config")
            .and_then(|value| value.as_str())
            .expect("config text");
        let parsed: toml::Value = toml::from_str(config_text).expect("valid Codex config");

        assert_eq!(
            parsed
                .get("model_provider")
                .and_then(|value| value.as_str()),
            Some("custom")
        );
        let custom_provider = parsed
            .get("model_providers")
            .and_then(|value| value.get("custom"))
            .expect("custom model provider");
        assert_eq!(
            custom_provider.get("name").and_then(|value| value.as_str()),
            Some("My \"Relay\"")
        );
        assert_eq!(
            custom_provider
                .get("base_url")
                .and_then(|value| value.as_str()),
            Some("https://api.example.com/v1")
        );
    }
}

fn merge_agy_env_config(
    request: &mut DeepLinkImportRequest,
    config: &serde_json::Value,
) -> Result<(), AppError> {
    // Gemini uses flat env structure
    if request.api_key.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(api_key) = config.get("GEMINI_API_KEY").and_then(|v| v.as_str()) {
            request.api_key = Some(api_key.to_string());
        }
    }

    if request.endpoint.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(base_url) = config
            .get("GOOGLE_GEMINI_BASE_URL")
            .or_else(|| config.get("GEMINI_BASE_URL"))
            .and_then(|v| v.as_str())
        {
            request.endpoint = Some(base_url.to_string());
        }
    }

    if request.model.is_none() {
        request.model = config
            .get("GEMINI_MODEL")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }

    // Auto-fill homepage from endpoint
    if request.homepage.as_ref().is_none_or(|s| s.is_empty()) {
        if let Some(endpoint) = request.endpoint.as_ref().filter(|s| !s.is_empty()) {
            request.homepage = infer_homepage_from_endpoint(endpoint);
            if request.homepage.is_none() {
                request.homepage = Some("https://ai.google.dev".to_string());
            }
        }
    }

    Ok(())
}
