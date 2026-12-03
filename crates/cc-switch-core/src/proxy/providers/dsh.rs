use crate::provider::{LocalProxyRequestOverrides, Provider, ProviderMeta};
use crate::proxy::error::ProxyError;
use serde_json::{json, Value};

pub(crate) fn dsh_responses_upstream(row: &Provider) -> Result<Provider, ProxyError> {
    let config = &row.settings_config;
    let format = match config["api"].as_str() {
        Some("anthropic-messages") => "anthropic",
        Some("openai-completions") => "openai_chat",
        Some("openai-responses") => "openai_responses",
        _ => {
            return Err(ProxyError::ConfigError(format!(
                "Unsupported API for DeepSeek Harness provider '{}'",
                row.id
            )))
        }
    };
    let url = config
        .pointer("/options/baseURL")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| ProxyError::ConfigError(format!("Missing endpoint for '{}'", row.id)))?;
    let key = config
        .pointer("/options/apiKey")
        .and_then(Value::as_str)
        .filter(|key| !key.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            std::env::var(config["apiKeyEnv"].as_str()?)
                .ok()
                .filter(|key| !key.trim().is_empty())
        })
        .ok_or_else(|| {
            ProxyError::AuthError(format!(
                "Missing credential for DeepSeek Harness provider '{}'",
                row.id
            ))
        })?;
    let mut upstream = Provider::with_id(
        row.id.clone(),
        row.name.clone(),
        json!({"baseURL":url, "apiKey":key}),
        None,
    );
    let headers = config
        .pointer("/options/headers")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
        .collect();
    upstream.meta = Some(ProviderMeta {
        api_format: Some(format.into()),
        api_key_field: (format == "anthropic").then(|| "ANTHROPIC_API_KEY".into()),
        local_proxy_request_overrides: Some(LocalProxyRequestOverrides {
            headers,
            body: None,
        }),
        ..Default::default()
    });
    Ok(upstream)
}
