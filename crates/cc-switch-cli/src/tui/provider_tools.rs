use cc_switch_core::provider::Provider;
use cc_switch_core::proxy::providers::{ClaudeAdapter, CodexAdapter, ProviderAdapter};
use cc_switch_core::services::model_fetch::{self, FetchedModel};
use cc_switch_core::services::stream_check::{HealthStatus, StreamCheckConfig, StreamCheckService};
use cc_switch_core::AppType;
use std::collections::BTreeMap;
use std::time::Instant;

fn is_official(provider: &Provider, app: &AppType) -> bool {
    match app {
        AppType::Codex => cc_switch_core::services::provider::codex_direct::is_official(provider),
        AppType::Agy => cc_switch_core::services::provider::agy_direct::is_official(provider),
        _ => provider.has_official_category(),
    }
}

// Public protocol metadata may be a single digit or a common version
// string. Keep masking arbitrary custom headers, including short credentials.
fn private_header(name: &str) -> bool {
    !matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "x-version"
            | "x-api-version"
            | "anthropic-version"
            | "content-type"
            | "accept"
            | "user-agent"
    )
}

fn redact_credentials(provider: &Provider, error: &str) -> String {
    let mut text = error.to_owned();
    let auth = CodexAdapter::new().extract_auth(provider);
    let mut secrets: Vec<&str> = auth
        .as_ref()
        .map(|a| a.api_key.as_str())
        .into_iter()
        .collect();
    let settings = provider_settings(provider);
    secrets.extend(
        [
            "/env/GEMINI_API_KEY",
            "/env/ANTHROPIC_AUTH_TOKEN",
            "/env/ANTHROPIC_API_KEY",
            "/env/OPENROUTER_API_KEY",
            "/options/apiKey",
            "/settings/apiKey",
        ]
        .into_iter()
        .filter_map(|path| settings.pointer(path).and_then(|value| value.as_str())),
    );
    for path in ["/headers", "/options/headers", "/gateway/customHeaders"] {
        if let Some(headers) = settings.pointer(path).and_then(|value| value.as_object()) {
            secrets.extend(
                headers
                    .iter()
                    .filter(|(name, _)| private_header(name))
                    .filter_map(|(_, value)| value.as_str()),
            );
        }
    }
    if let Some(headers) = provider
        .meta
        .as_ref()
        .and_then(|m| m.local_proxy_request_overrides.as_ref())
    {
        secrets.extend(
            headers
                .headers
                .iter()
                .filter(|(name, _)| private_header(name))
                .map(|(_, value)| value.as_str()),
        );
    }
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for secret in secrets.into_iter().filter(|s| !s.is_empty()) {
        text = text.replace(secret, "[REDACTED]");
    }
    text
}

fn safe_error(provider: &Provider, error: &str) -> String {
    cc_switch_core::diagnostic_text(&redact_credentials(provider, error))
}

pub(super) fn check(provider: &Provider, app: &AppType) -> Result<String, String> {
    if is_official(provider, app) {
        return Err("官方登录卡片没有独立的 API 检测地址；请选择配置了 API 地址的供应商".into());
    }
    let result = cc_switch_core::block_on(StreamCheckService::check_with_retry(
        app,
        provider,
        &StreamCheckConfig::default(),
        if *app == AppType::Dsh {
            provider_settings(provider)
                .pointer("/options/baseURL")
                .and_then(|value| value.as_str())
                .map(str::to_owned)
        } else {
            None
        },
    ))
    .map_err(|e| safe_error(provider, &e.to_string()))?;
    let label = match result.status {
        HealthStatus::Operational => "可达",
        HealthStatus::Degraded => "可达，响应较慢",
        HealthStatus::Failed => "不可达",
    };
    let text = format!("连通性：{label}\n供应商：{}\n地址：{}\n响应头耗时：{} ms\nHTTP 状态：{}\n重试次数：{}\n{}\n\n此测试仅检查地址是否可达；收到 401 / 403 / 5xx 也表示网络可达，鉴权和模型可用性需另行确认。",
        crate::provider_display::clean(&provider.name), crate::provider_display::Summary::new(provider, app).endpoint,
        result.response_time_ms.unwrap_or_default(), result.http_status.map(|s| s.to_string()).unwrap_or_else(|| "未收到响应".into()),
        result.retry_count, safe_error(provider, &result.message));
    if result.success {
        Ok(text)
    } else {
        Err(text)
    }
}

fn provider_settings(provider: &Provider) -> &serde_json::Value {
    cc_switch_core::opencode_config::provider_fragment(&provider.id, &provider.settings_config)
        .unwrap_or(&provider.settings_config)
}

async fn fetch(provider: &Provider, app: &AppType) -> Result<Vec<FetchedModel>, String> {
    if *app == AppType::Agy {
        if is_official(provider, app) {
            return cc_switch_core::services::agy_models::get_agy_models(None, None).await;
        }
        // agy models returns runtime display names. Gateways require the API's
        // model IDs, with the same protocol and default endpoint as projection.
        let settings = &provider.settings_config;
        let field = |path| {
            settings
                .pointer(path)
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let key = field("/env/GEMINI_API_KEY").ok_or("请先配置网关 API Key")?;
        let openai = field("/gateway/wireProtocol") == Some("openai");
        let base = match field("/env/GOOGLE_GEMINI_BASE_URL") {
            Some(url) => url,
            None if openai => return Err("请先配置 OpenAI 网关地址".into()),
            None => cc_switch_core::live::project::agy::GOOGLE_GEMINI_API_URL,
        };
        let headers = settings
            .pointer("/gateway/customHeaders")
            .and_then(|value| value.as_object())
            .map(|headers| {
                headers
                    .iter()
                    .filter_map(|(name, value)| {
                        Some((name.to_ascii_lowercase(), value.as_str()?.to_owned()))
                    })
                    .collect::<BTreeMap<_, _>>()
            });
        return model_fetch::fetch_models(
            base,
            key,
            false,
            None,
            None,
            (!openai).then_some("google-generative-ai"),
            headers.as_ref(),
        )
        .await;
    }
    if is_official(provider, app) {
        return Err(format!(
            "{} 官方登录卡片的模型由账号管理，请在客户端中查看；此入口获取 API 供应商模型",
            if *app == AppType::Codex {
                "Codex"
            } else {
                app.as_str()
            }
        ));
    }
    let settings = provider_settings(provider);
    let (base_url, api_key) = if app.is_additive_mode() {
        let options = settings.get(if *app == AppType::OpenCode {
            "settings"
        } else {
            "options"
        });
        let field = |key| {
            options
                .and_then(|options| options.get(key))
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let base_url = field("baseURL");
        if base_url.trim().is_empty() {
            return Err(
                "请先配置供应商的 API 地址，再获取远端模型；已声明的模型可在模型配置 JSON 中查看"
                    .into(),
            );
        }
        (base_url, field("apiKey"))
    } else {
        let adapter: Box<dyn ProviderAdapter> = if *app == AppType::Claude {
            Box::new(ClaudeAdapter::new())
        } else {
            Box::new(CodexAdapter::new())
        };
        let base_url = adapter
            .extract_base_url(provider)
            .map_err(|error| error.to_string())?;
        let api_key = adapter
            .extract_auth(provider)
            .map(|auth| auth.api_key)
            .unwrap_or_default();
        (base_url, api_key)
    };
    let meta = provider.meta.as_ref();
    let declared_format = if *app == AppType::Claude {
        Some(cc_switch_core::proxy::providers::get_claude_api_format(
            provider,
        ))
    } else {
        meta.and_then(|m| m.api_format.as_deref()).or_else(|| {
            let package = match app {
                AppType::OpenCode => settings.get("package"),
                AppType::Dsh => settings.get("api"),
                _ => None,
            };
            package.and_then(|value| value.as_str())
        })
    };
    let format = match declared_format {
        Some(
            "gemini_native"
            | "@ai-sdk/google"
            | "aisdk:@ai-sdk/google"
            | "@opencode/ai/providers/google"
            | "google-generative-ai",
        ) => Some("google-generative-ai"),
        Some(
            "anthropic"
            | "anthropic-messages"
            | "@ai-sdk/anthropic"
            | "aisdk:@ai-sdk/anthropic"
            | "@opencode/ai/providers/anthropic",
        ) => Some("anthropic-messages"),
        None if *app == AppType::Claude => Some("anthropic-messages"),
        _ => None,
    };
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    if format == Some("anthropic-messages") {
        headers.insert("anthropic-version".into(), "2023-06-01".into());
    }
    if *app == AppType::Claude {
        let adapter = ClaudeAdapter::new();
        if let Some(auth) = adapter.extract_auth(provider) {
            for (name, value) in adapter
                .get_auth_headers(&auth)
                .map_err(|error| error.to_string())?
            {
                headers.insert(
                    name.to_string(),
                    value
                        .to_str()
                        .map_err(|error| error.to_string())?
                        .to_owned(),
                );
            }
        }
    }
    if app.is_additive_mode() {
        let path = if *app == AppType::OpenCode {
            "/headers"
        } else {
            "/options/headers"
        };
        if let Some(native_headers) = settings.pointer(path).and_then(|value| value.as_object()) {
            headers.extend(native_headers.iter().filter_map(|(name, value)| {
                value
                    .as_str()
                    .map(|value| (name.trim().to_ascii_lowercase(), value.to_owned()))
            }));
        }
    }
    // HTTP names are case-insensitive; explicit overrides win over native headers.
    if let Some(overrides) = meta.and_then(|m| m.local_proxy_request_overrides.as_ref()) {
        headers.extend(
            overrides
                .headers
                .iter()
                .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.clone())),
        );
    }
    model_fetch::fetch_models(
        &base_url,
        if *app == AppType::Claude {
            ""
        } else {
            &api_key
        },
        meta.and_then(|m| m.is_full_url).unwrap_or(false),
        None,
        meta.and_then(|m| m.custom_user_agent_header().ok().flatten()),
        format,
        Some(&headers),
    )
    .await
}

pub(super) fn models(provider: &Provider, app: &AppType) -> Result<String, String> {
    let start = Instant::now();
    let mut models =
        cc_switch_core::block_on(fetch(provider, app)).map_err(|e| safe_error(provider, &e))?;
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    let mut text = format!(
        "获取到 {} 个模型 · 耗时 {} ms\n供应商：{}\n\n",
        models.len(),
        start.elapsed().as_millis(),
        crate::provider_display::clean(&provider.name)
    );
    if models.is_empty() {
        text.push_str("服务返回了空模型列表；请检查此供应商是否支持模型列表接口。\n");
    }
    for model in models {
        text.push_str(&crate::provider_display::clean(&model.id));
        if let Some(owner) = model.owned_by.filter(|owner| !owner.is_empty()) {
            text.push_str(&format!("  ·  {}", crate::provider_display::clean(&owner)));
        }
        text.push('\n');
    }
    text.push_str("\n↑↓ / PageUp / PageDown 滚动；Esc 返回，e 编辑供应商的模型字段。\n获取列表不会修改当前模型或聚合目录。");
    Ok(redact_credentials(provider, &text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    fn serve(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        let worker = std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < until =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("mock accept failed: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut data = Vec::new();
            let mut byte = [0; 1];
            while !data.ends_with(b"\r\n\r\n") {
                assert!(data.len() < 65536);
                stream.read_exact(&mut byte).unwrap();
                data.push(byte[0]);
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8(data).unwrap()
        });
        (base, worker)
    }

    fn provider(base: &str) -> Provider {
        let mut provider = Provider::with_id(
            "probe".into(),
            "Test provider".into(),
            json!({
                "auth": {"OPENAI_API_KEY": "test-private-key"},
                "config": format!("model_provider = \"custom\"\nmodel = \"original-model\"\n[model_providers.custom]\nname = \"Custom\"\nbase_url = \"{base}\"\nwire_api = \"responses\"\n")
            }),
            None,
        );
        provider.meta = Some(
            serde_json::from_value(json!({
                "customUserAgent": "tui-test-agent",
                "localProxyRequestOverrides": {"headers": {"x-gateway": "test-private-header"}}
            }))
            .unwrap(),
        );
        provider
    }

    #[test]
    fn reachability_reports_http_errors_as_reachable_without_sending_credentials() {
        let (base, worker) = serve("401 Unauthorized", "{}");
        let provider = provider(&base);
        let text = check(&provider, &AppType::Codex).unwrap();
        assert!(text.contains("连通性：可达"));
        assert!(text.contains("HTTP 状态：401"));
        let request = worker.join().unwrap().to_lowercase();
        assert!(request.starts_with("get /v1 http/1.1"));
        assert!(request.contains("user-agent: tui-test-agent"));
        assert!(!request.contains("test-private-key"));
        assert!(!request.contains("authorization:"));
        let failed = check(&provider, &AppType::Codex).unwrap_err();
        assert!(failed.contains("不可达"));
        assert!(!failed.contains("test-private-key"));
    }

    #[test]
    fn model_discovery_authenticates_sorts_deduplicates_and_redacts_errors() {
        let (base, worker) = serve(
            "200 OK",
            r#"{"data":[{"id":"z-model"},{"id":"a-model"},{"id":"z-model"}]}"#,
        );
        let provider = provider(&base);
        let before = provider.settings_config.clone();
        let text = models(&provider, &AppType::Codex).unwrap();
        assert!(text.contains("获取到 2 个模型"));
        assert!(text.find("a-model").unwrap() < text.find("z-model").unwrap());
        assert_eq!(before, provider.settings_config);
        let request = worker.join().unwrap().to_lowercase();
        assert!(request.starts_with("get /v1/models http/1.1"));
        assert!(request.contains("authorization: bearer test-private-key"));
        assert!(request.contains("x-gateway: test-private-header"));

        let (base, worker) = serve("401 Unauthorized", "test-private-key test-private-header");
        let error = models(&self::provider(&base), &AppType::Codex).unwrap_err();
        worker.join().unwrap();
        assert!(error.contains("401"));
        assert!(!error.contains("test-private-key"));
        assert!(!error.contains("test-private-header"));
    }

    #[test]
    fn official_codex_cards_report_the_supported_model_source() {
        let mut provider = provider("https://unused.invalid");
        provider.category = Some("official".into());
        provider.settings_config = json!({"auth": {}, "config": ""});
        assert!(check(&provider, &AppType::Codex)
            .unwrap_err()
            .contains("官方"));
        assert!(models(&provider, &AppType::Codex)
            .unwrap_err()
            .contains("Codex"));
    }

    #[test]
    fn native_opencode_packages_use_their_model_protocol_and_auth_headers() {
        for (package, path, header) in [
            ("anthropic", "/v1/models", "x-api-key"),
            ("google", "/v1beta/models?pagesize=1000", "x-goog-api-key"),
        ] {
            let (base, worker) = serve("200 OK", r#"{"data":[{"id":"native-model"}]}"#);
            let p = Provider::with_id(
                "native".into(),
                "Native".into(),
                json!({"package":format!("@opencode/ai/providers/{package}"),"settings":{"baseURL":base,"apiKey":"native-test"}}),
                None,
            );
            assert!(models(&p, &AppType::OpenCode)
                .unwrap()
                .contains("native-model"));
            let request = worker.join().unwrap().to_lowercase();
            assert!(
                request.starts_with(&format!("get {path} http/1.1")),
                "{request}"
            );
            assert!(request.contains(&format!("{header}: native-test")));
            assert!(!request.contains("authorization: bearer"));
        }
    }

    #[test]
    fn additional_apps_use_native_endpoints_credentials_and_model_protocols() {
        for app in [AppType::Claude, AppType::OpenCode, AppType::Dsh] {
            let (base, worker) = serve("200 OK", r#"{"data":[{"id":"native-model"}]}"#);
            let settings = match app {
                AppType::Claude => {
                    json!({"env":{"ANTHROPIC_BASE_URL":base,"ANTHROPIC_API_KEY":"native-secret"}})
                }
                AppType::OpenCode => {
                    json!({"package":"@opencode/ai/providers/openai-compatible","settings":{"baseURL":base,"apiKey":"native-secret"}})
                }
                _ => {
                    json!({"api":"openai-responses","options":{"baseURL":base,"apiKey":"native-secret"}})
                }
            };
            let provider = Provider::with_id("native".into(), "Native".into(), settings, None);
            assert!(models(&provider, &app).unwrap().contains("native-model"));
            let request = worker.join().unwrap().to_lowercase();
            assert!(
                request.starts_with("get /v1/models http/1.1"),
                "{app}: {request}"
            );
            assert!(
                request.contains(if app == AppType::Claude {
                    "x-api-key: native-secret"
                } else {
                    "authorization: bearer native-secret"
                }),
                "{app}: {request}"
            );
            assert!(
                !safe_error(&provider, "request native-secret failed").contains("native-secret")
            );
            let (base, worker) = serve("403 Forbidden", "{}");
            let mut provider = provider;
            match app {
                AppType::Claude => {
                    provider.settings_config["env"]["ANTHROPIC_BASE_URL"] = json!(base)
                }
                AppType::OpenCode => provider.settings_config["settings"]["baseURL"] = json!(base),
                _ => provider.settings_config["options"]["baseURL"] = json!(base),
            }
            assert!(check(&provider, &app).unwrap().contains("403"));
            assert!(!worker.join().unwrap().contains("native-secret"));
        }
    }

    #[test]
    fn additive_model_discovery_preserves_native_headers_overrides_and_redaction() {
        for app in [AppType::OpenCode, AppType::Dsh] {
            for overridden in [false, true] {
                let make_provider = |base: &str| {
                    let headers = json!({
                        "Authorization":"Bearer native-header-secret",
                        "x-tenant":"native-tenant-secret",
                        "User-Agent":"native-client"
                    });
                    let options = json!({
                        "baseURL":base,
                        "apiKey":if overridden { "unused-api-key" } else { "" }
                    });
                    let settings = if app == AppType::OpenCode {
                        json!({"package":"@opencode/ai/providers/openai-compatible","settings":options,"headers":headers})
                    } else {
                        let mut options = options;
                        options["headers"] = headers;
                        json!({"api":"openai-responses","options":options})
                    };
                    let mut provider =
                        Provider::with_id("native".into(), "Native".into(), settings, None);
                    if overridden {
                        provider.meta = Some(
                            serde_json::from_value(json!({
                                "localProxyRequestOverrides":{"headers":{
                                    "AUTHORIZATION":"Bearer override-header-secret",
                                    "X-Tenant":"override-tenant-secret"
                                }}
                            }))
                            .unwrap(),
                        );
                    }
                    provider
                };
                let (base, worker) = serve(
                    "200 OK",
                    r#"{"data":[{"id":"native-model","owned_by":"native-tenant-secret"}]}"#,
                );
                let text = models(&make_provider(&base), &app).unwrap();
                assert!(text.contains("native-model"));
                assert!(!text.contains("native-tenant-secret"));
                let request = worker.join().unwrap().to_lowercase();
                assert!(request.starts_with("get /v1/models http/1.1"));
                assert!(
                    request.contains(if overridden {
                        "authorization: bearer override-header-secret"
                    } else {
                        "authorization: bearer native-header-secret"
                    }),
                    "{app}: {request}"
                );
                assert!(
                    request.contains(if overridden {
                        "x-tenant: override-tenant-secret"
                    } else {
                        "x-tenant: native-tenant-secret"
                    }),
                    "{app}: {request}"
                );
                assert_eq!(request.matches("authorization:").count(), 1);
                assert_eq!(request.matches("x-tenant:").count(), 1);
                assert!(request.contains("user-agent: native-client"));
                assert!(!request.contains("unused-api-key"));
                let (base, worker) = serve(
                    "401 Unauthorized",
                    "Bearer native-header-secret native-tenant-secret Bearer override-header-secret override-tenant-secret",
                );
                let error = models(&make_provider(&base), &app).unwrap_err();
                worker.join().unwrap();
                assert!(error.contains("401"));
                assert!(!error.contains("native-header-secret"));
                assert!(!error.contains("native-tenant-secret"));
                if overridden {
                    assert!(!error.contains("override-header-secret"));
                    assert!(!error.contains("override-tenant-secret"));
                }
            }
        }
    }

    #[test]
    fn claude_token_models_use_native_bearer_auth() {
        let (base, worker) = serve("200 OK", r#"{"data":[{"id":"claude-model"}]}"#);
        let provider = Provider::with_id(
            "claude".into(),
            "Claude".into(),
            json!({"env":{"ANTHROPIC_BASE_URL":base,"ANTHROPIC_AUTH_TOKEN":"bearer-secret"}}),
            None,
        );
        assert!(models(&provider, &AppType::Claude)
            .unwrap()
            .contains("claude-model"));
        let request = worker.join().unwrap().to_lowercase();
        assert!(request.contains("authorization: bearer bearer-secret"));
        assert!(request.contains("anthropic-version: 2023-06-01"));
        assert!(!request.contains("x-api-key:"));
    }

    #[test]
    fn agy_gateway_discovery_uses_wire_protocol_and_keeps_version_digits() {
        for (wire, response, header) in [
            (
                "genai",
                r#"{"models":[{"name":"models/model-1","displayName":"Pretty Name"}]}"#,
                "x-goog-api-key: gateway-test-key",
            ),
            (
                "openai",
                r#"{"data":[{"id":"model-1"}]}"#,
                "authorization: bearer gateway-test-key",
            ),
        ] {
            let (base, worker) = serve("200 OK", response);
            let provider = Provider::with_id(
                "agy".into(),
                "Gateway".into(),
                json!({
                    "env":{"GOOGLE_GEMINI_BASE_URL":base,"GEMINI_API_KEY":"gateway-test-key"},
                    "gateway":{"wireProtocol":wire,"customHeaders":{"X-Version":"1","X-Private":"hidden-header"}}
                }),
                None,
            );
            let output = models(&provider, &AppType::Agy).unwrap();
            assert!(output.contains("model-1"));
            assert!(!output.contains("Pretty Name"));
            let request = worker.join().unwrap().to_lowercase();
            assert!(request.contains(header));
            assert!(request.contains("x-version: 1"));
            assert_eq!(
                redact_credentials(&provider, "model-1 hidden-header"),
                "model-1 [REDACTED]"
            );
        }
    }

    #[test]
    fn native_gemini_model_discovery_uses_google_auth_and_reports_empty_lists() {
        let (base, worker) = serve("200 OK", r#"{"models":[{"name":"models/gemini-test"}]}"#);
        let mut provider = provider(&base);
        provider.meta.as_mut().unwrap().api_format = Some("gemini_native".into());
        assert!(models(&provider, &AppType::Codex)
            .unwrap()
            .contains("gemini-test"));
        let request = worker.join().unwrap().to_lowercase();
        assert!(request.starts_with("get /v1beta/models?pagesize=1000 http/1.1"));
        assert!(request.contains("x-goog-api-key: test-private-key"));
        assert!(!request.contains("authorization:"));
        let (base, worker) = serve("200 OK", r#"{"data":[]}"#);
        let text = models(&self::provider(&base), &AppType::Codex).unwrap();
        worker.join().unwrap();
        assert!(text.contains("空模型列表"));
    }
}
