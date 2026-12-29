//! 请求处理器
//!
//! 处理各种API端点的HTTP请求
//!
//! 重构后的结构：
//! - 通用逻辑提取到 `handler_context` 和 `response_processor` 模块
//! - 各 handler 只保留独特的业务逻辑
//! - Claude 的格式转换逻辑保留在此文件（用于 OpenRouter 旧接口回退）

use super::{
    content_encoding::{
        decompress_body_with_limit, get_content_encoding, is_supported_content_encoding,
        DecompressError,
    },
    error_mapper::{get_error_message, map_proxy_error_to_status},
    forwarder::{ActiveConnectionGuard, CodexUpstreamFormat},
    handler_config::{
        claude_stream_usage_event_filter, codex_stream_usage_event_filter, CLAUDE_PARSER_CONFIG,
        CODEX_PARSER_CONFIG, GEMINI_PARSER_CONFIG, OPENAI_PARSER_CONFIG,
    },
    handler_context::RequestContext,
    providers::{
        codex_chat_common::extract_reasoning_field_text,
        codex_chat_history::record_responses_sse_stream,
        codex_responses_sse::stamp_sequence_numbers,
        get_adapter, get_claude_api_format,
        streaming::create_anthropic_sse_stream,
        streaming_codex_anthropic::{
            create_responses_sse_stream_from_anthropic_with_context,
            responses_sse_events_from_anthropic_message,
        },
        streaming_codex_chat::create_responses_sse_stream_from_chat_with_context,
        streaming_gemini::create_anthropic_sse_stream_from_gemini,
        streaming_responses::{
            create_anthropic_sse_stream_from_responses,
            create_anthropic_sse_stream_from_responses_with_web_search_options,
        },
        transform, transform_codex_anthropic, transform_codex_chat, transform_gemini,
        transform_responses,
    },
    response_processor::{
        collect_stream_usage, create_logged_passthrough_stream, create_usage_collector,
        error_event_message, process_response, read_decoded_body,
        strip_entity_headers_for_rebuilt_body, strip_hop_by_hop_response_headers,
        usage_logging_enabled, SseUsageCollector,
    },
    server::ProxyState,
    sse::{strip_sse_field, SseBlocks},
    types::*,
    usage::parser::TokenUsage,
    ProxyError,
};
use crate::app_config::AppType;
use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use bytes::Bytes;
use futures::StreamExt;
#[cfg(test)]
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;

/// 单次代理请求体上限（200 MiB），与路由层 `DefaultBodyLimit` 保持一致。
/// 主 handler 接收原始 `axum::extract::Request` 时 Axum 不会自动检查 `DefaultBodyLimit`，
/// 因此读体和解压都必须显式执行同一上限。
pub(crate) const MAX_REQUEST_BODY_BYTES: usize = 200 * 1024 * 1024;

async fn read_request_body_limited(
    body: axum::body::Body,
    limit: usize,
) -> Result<Bytes, ProxyError> {
    axum::body::to_bytes(body, limit).await.map_err(|e| {
        let mut source: Option<&dyn std::error::Error> = Some(&e);
        while let Some(err) = source {
            if err.is::<http_body_util::LengthLimitError>() {
                return ProxyError::RequestBodyTooLarge(limit);
            }
            if err.is::<tokio::time::error::Elapsed>() {
                return ProxyError::Timeout("读取请求体超时".to_string());
            }
            let msg = err.to_string();
            if msg.contains("timed out") || msg.contains("Timeout") || msg.contains("超时") {
                return ProxyError::Timeout(format!("读取请求体超时: {msg}"));
            }
            source = err.source();
        }
        ProxyError::Internal(format!("Failed to read request body: {e}"))
    })
}

// ============================================================================
// 健康检查和状态查询（简单端点）
// ============================================================================

/// 健康检查
pub async fn health_check() -> (StatusCode, Json<Value>) {
    (
        StatusCode::OK,
        Json(json!({
            "status": "healthy",
            "timestamp": chrono::Utc::now().to_rfc3339(),
        })),
    )
}

/// 获取服务状态
pub async fn get_status(State(state): State<ProxyState>) -> Result<Json<ProxyStatus>, ProxyError> {
    let status = state.status.read().await.clone();
    Ok(Json(status))
}

/// GET /v1/models — Codex model list (reachability check)
///
/// Codex CLI probes this endpoint at startup and deserializes the response as a
/// catalog with a top-level `models` field.  Return the cc-switch–managed model
/// catalog file directly so the format always matches what the current version
/// of Codex expects.
///
/// Only serves the catalog when the live config.toml still references the
/// cc-switch–owned `model_catalog_json`, using the same path ownership rules as
/// Codex live-setting import.
///
/// 没有 CC Switch 的目录、路由的是官方卡时，转给官方上游（见
/// [`super::codex_models_passthrough`]）：官方列表按账号返回，Codex 自带的列表缺账号
/// 专属的模型和 Daybreak 权限。
///
/// Claude Code 的模型发现（`CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY`）也打到这里：
/// 按 [`is_claude_model_discovery`] 认出来，返回 Anthropic 形状的 Stack 模型列表。
pub async fn handle_models(
    State(state): State<ProxyState>,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> Result<axum::response::Response, ProxyError> {
    if is_claude_model_discovery(&uri, &headers) {
        return Ok(Json(claude_model_discovery(&state)).into_response());
    }
    let config_dir = crate::codex_config::get_codex_config_dir();
    let active_catalog_path = match crate::codex_config::read_codex_config_text() {
        Ok(config_text) => {
            crate::codex_config::resolve_cc_switch_catalog_path(&config_text, &config_dir)
        }
        Err(_) => None,
    };

    let catalog = if let Some(catalog_path) =
        active_catalog_path.as_ref().filter(|path| path.exists())
    {
        match crate::codex_config::read_codex_model_catalog_text(catalog_path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or(json!({"models": []})),
            Err(error) => {
                log::warn!("[models] 拒绝读取越界或过大的目录文件: {error}");
                json!({"models": []})
            }
        }
    } else {
        if let Some(response) =
            super::codex_models_passthrough::forward_if_official_route(&state.db, &uri, &headers)
                .await
        {
            return Ok(response);
        }
        if active_catalog_path.is_none() {
            log::debug!(
                "[models] stale guard: catalog not served (model_catalog_json not set to cc-switch catalog)"
            );
        }
        json!({"models": []})
    };
    Ok(Json(catalog).into_response())
}

// ============================================================================
// Stack 模型
// ============================================================================

/// Claude Code 的模型发现请求：`GET /v1/models?limit=1000`，经 Anthropic SDK 发出，带
/// `anthropic-version`。Codex 取目录时两者都没有（它带的是 `client_version`）。
fn is_claude_model_discovery(uri: &axum::http::Uri, headers: &axum::http::HeaderMap) -> bool {
    if headers.contains_key("anthropic-version") {
        return true;
    }
    let query = uri.query().unwrap_or_default();
    let has = |name: &str| {
        query
            .split('&')
            .any(|pair| pair.split('=').next() == Some(name))
    };
    has("limit") && !has("client_version")
}

/// Claude Code 的 Stack 模型列表（Anthropic 形状）。只读数据库和 `live-state.json`，不做网络
/// 请求：客户端只等 3 秒。不在代理模式、名单为空时返回空列表。
fn claude_model_discovery(state: &ProxyState) -> Value {
    let models = crate::mode::stack::claude_published_now(&state.db).unwrap_or_else(|error| {
        log::warn!("[Claude] 读取 Stack 模型失败，返回空列表: {error}");
        Vec::new()
    });
    let data: Vec<Value> = models
        .into_iter()
        .map(|model| {
            json!({
                "type": "model",
                "id": model.id,
                "display_name": model.display_name,
                "description": model.description,
            })
        })
        .collect();
    json!({
        "data": data,
        "has_more": false,
    })
}

fn resolve_stack_target(
    state: &ProxyState,
    app_type: &AppType,
    body: &mut Value,
) -> Result<Option<crate::mode::stack::StackTarget>, Box<axum::response::Response>> {
    use crate::mode::stack::{self, Decoded, Resolved};

    let Some(model) = body.get("model").and_then(Value::as_str) else {
        return Ok(None);
    };
    if matches!(stack::decode(app_type, model), Decoded::Plain) && !model.contains('/') {
        return Ok(None);
    }
    let model = model.to_string();
    let resolved = stack::resolve(
        &state.db,
        &crate::live::engine::DeviceStore::for_device(),
        app_type,
        &model,
    )
    .map_err(|error| Box::new(ProxyError::DatabaseError(error.to_string()).into_response()))?;
    match resolved {
        Resolved::Plain => Ok(None),
        Resolved::Hit(target) => {
            body["model"] = Value::String(target.upstream_model.clone());
            Ok(Some(*target))
        }
        Resolved::Miss(miss) => {
            let message = miss.message(&model);
            log::warn!("[{}] {message}", app_type.as_str());
            let body = stack_miss_body(app_type, &message);
            Err(Box::new(
                (StatusCode::BAD_REQUEST, Json(body)).into_response(),
            ))
        }
    }
}

fn stack_miss_body(app_type: &AppType, message: &str) -> Value {
    match app_type {
        AppType::Claude => json!({
            "type": "error",
            "error": { "type": "invalid_request_error", "message": message },
        }),
        _ => json!({
            "error": {
                "message": message,
                "type": "invalid_request_error",
                "param": "model",
                "code": "model_not_found",
            }
        }),
    }
}

// ============================================================================
// Claude API 处理器（包含格式转换逻辑）
// ============================================================================

/// 处理 /v1/messages 请求（Claude API）
///
/// Claude 处理器包含独特的格式转换逻辑：
/// - 过去用于 OpenRouter 的 OpenAI Chat Completions 兼容接口（Anthropic ↔ OpenAI 转换）
/// - 现在 OpenRouter 已推出 Claude Code 兼容接口，默认不再启用该转换（逻辑保留以备回退）
pub async fn handle_messages(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_messages_for_app(state, request, AppType::Claude, "Claude", "claude", None).await
}

async fn handle_messages_for_app(
    state: ProxyState,
    request: axum::extract::Request,
    app_type: AppType,
    tag: &'static str,
    app_type_str: &'static str,
    strip_prefix: Option<&'static str>,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, body) = request.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri;
    let headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(body, MAX_REQUEST_BODY_BYTES).await?;
    let mut body: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?;
    drop(body_bytes);
    let stack = match resolve_stack_target(&state, &app_type, &mut body) {
        Ok(stack) => stack,
        Err(rejected) => return Ok(*rejected),
    };

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        app_type.clone(),
        tag,
        app_type_str,
        stack,
    )
    .await?;

    let raw_endpoint = uri
        .path_and_query()
        .map(|path_and_query| path_and_query.as_str())
        .unwrap_or(uri.path());
    let endpoint = strip_prefix
        .and_then(|prefix| raw_endpoint.strip_prefix(prefix))
        .unwrap_or(raw_endpoint);

    let is_stream = body
        .get("stream")
        .and_then(|s| s.as_bool())
        .unwrap_or(false);

    // 转发请求
    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &app_type,
            method,
            endpoint,
            &body,
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return Err(err.error);
        }
    };

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;
    let resolved_api_format = result.claude_api_format.is_some();
    let api_format = result
        .claude_api_format
        .as_deref()
        .unwrap_or_else(|| get_claude_api_format(&ctx.provider))
        .to_string();
    let response = result.response;

    // 检查是否需要格式转换（OpenRouter 等中转服务）
    let adapter = get_adapter(&app_type).ok_or_else(|| {
        ProxyError::ConfigError(format!(
            "{} does not support proxy routing",
            app_type.as_str()
        ))
    })?;
    let needs_transform = claude_response_needs_transform(
        resolved_api_format.then_some(api_format.as_str()),
        adapter.needs_transform(&ctx.provider),
    );

    // Claude 特有：格式转换处理
    if needs_transform {
        return handle_claude_transform(
            response,
            &ctx,
            &state,
            &body,
            is_stream,
            &api_format,
            connection_guard,
        )
        .await;
    }

    drop(body);

    // 通用响应处理（透传模式）
    process_response(
        response,
        &ctx,
        &state,
        &CLAUDE_PARSER_CONFIG,
        is_stream,
        connection_guard,
    )
    .await
}

fn claude_response_needs_transform(
    resolved_api_format: Option<&str>,
    provider_default: bool,
) -> bool {
    resolved_api_format.map_or(
        provider_default,
        super::providers::claude_api_format_needs_transform,
    )
}

/// One owner for the final attempt and usage of a buffered conversion. Preserve
/// the upstream HTTP status separately from the client-visible conversion error.
async fn record_conversion(
    state: &ProxyState,
    ctx: &RequestContext,
    status: StatusCode,
    fast: bool,
    usage: Option<TokenUsage>,
    error: Option<&ProxyError>,
) {
    if let Some(error) = error {
        ctx.trace.fail(
            "failed",
            map_proxy_error_to_status(error),
            &error.to_string(),
        );
    }
    let usage = usage.unwrap_or_default();
    if !usage_logging_enabled(state)
        || (!usage.has_billable_tokens() && ctx.trace.status(status.as_u16()) < 400)
    {
        ctx.trace.finish_attempt().await;
        return;
    }
    let state = state.clone();
    let trace = ctx.trace.clone();
    let provider_id = ctx.provider.id.clone();
    let app = ctx.app_type_str;
    let session = ctx.usage_session_id();
    let request_model = ctx.request_model.clone();
    let outbound = ctx
        .outbound_model
        .clone()
        .unwrap_or_else(|| request_model.clone());
    let model = usage
        .model
        .clone()
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| outbound.clone());
    let latency = ctx.latency_ms();
    let write = async move {
        log_usage(
            Some(trace),
            &state,
            &provider_id,
            fast,
            app,
            &model,
            &request_model,
            &outbound,
            usage,
            latency,
            None,
            false,
            status.as_u16(),
            session,
        )
        .await;
    };
    if error.is_some() {
        write.await;
    } else {
        tokio::spawn(write);
    }
}

async fn handle_claude_transform(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    original_body: &Value,
    is_stream: bool,
    api_format: &str,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<axum::response::Response, ProxyError> {
    let status = response.status();
    let is_codex_oauth = ctx
        .provider
        .meta
        .as_ref()
        .and_then(|meta| meta.provider_type.as_deref())
        == Some("codex_oauth");
    // Claude 的模型验证要求非流式 JSON，并直接读取 usage.input_tokens。
    // Chat/Responses 上游即使强制返回 SSE，也必须聚合后再交给非流客户端。
    // Codex OAuth 强制 SSE，但可能不标 Content-Type，保留这个额外识别条件。
    let aggregate_responses_sse =
        !is_stream && api_format == "openai_responses" && (is_codex_oauth || response.is_sse());
    let use_streaming =
        should_use_claude_transform_streaming(is_stream, response.is_sse(), api_format);
    let tool_schema_hints = transform_gemini::extract_anthropic_tool_schema_hints(original_body);
    let tool_schema_hints = (!tool_schema_hints.is_empty()).then_some(tool_schema_hints);
    let hosted_web_search_name =
        transform_responses::anthropic_web_search_tool_name(original_body).map(ToString::to_string);
    let hosted_web_search_max_uses =
        transform_responses::anthropic_web_search_max_uses(original_body);

    if use_streaming {
        // 根据 api_format 选择流式转换器
        let stream = response.bytes_stream();
        let sse_stream: Box<
            dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + Unpin,
        > = if api_format == "openai_responses" {
            if hosted_web_search_name.is_none() && hosted_web_search_max_uses.is_none() {
                Box::new(Box::pin(create_anthropic_sse_stream_from_responses(stream)))
            } else {
                Box::new(Box::pin(
                    create_anthropic_sse_stream_from_responses_with_web_search_options(
                        stream,
                        hosted_web_search_name.clone(),
                        hosted_web_search_max_uses,
                    ),
                ))
            }
        } else if api_format == "gemini_native" {
            Box::new(Box::pin(create_anthropic_sse_stream_from_gemini(
                stream,
                Some(state.gemini_shadow.clone()),
                Some(ctx.provider.id.clone()),
                Some(ctx.session_id.clone()),
                tool_schema_hints.clone(),
            )))
        } else {
            Box::new(Box::pin(create_anthropic_sse_stream(stream)))
        };

        // 创建使用量收集器；关闭 usage logging 时不要再解析转换后的 SSE。
        let usage_collector = if collect_stream_usage(ctx, state) {
            let state = state.clone();
            let provider_id = ctx.provider.id.clone();
            let request_model = ctx.request_model.clone();
            // 上游/转换层未回显模型时，优先用映射后的出站模型兜底（路由接管真值），
            // 其次才是客户端请求别名。空字符串视为缺失（转换器对无回显上游会合成 ""）。
            let fallback_model = ctx
                .outbound_model
                .clone()
                .unwrap_or_else(|| ctx.request_model.clone());
            let status_code = status.as_u16();
            let start_time = ctx.start_time;
            let session_id = ctx.usage_session_id();
            let trace = ctx.trace.clone();
            let app_type_str = ctx.app_type_str;
            // Gemini 转换出的 message_delta 是最终 usage 快照，按它记账（见 parser 注释）。
            let final_delta_authoritative = api_format == "gemini_native";

            Some(SseUsageCollector::new_for_converted_stream(
                start_time,
                Some(claude_stream_usage_event_filter),
                move |events, first_token_ms| {
                    let parsed = if final_delta_authoritative {
                        TokenUsage::from_converted_claude_stream_events(&events)
                    } else {
                        TokenUsage::from_claude_stream_events(&events)
                    };
                    if let Some(usage) = parsed
                        .or_else(|| (trace.status(status_code) >= 400).then(TokenUsage::default))
                    {
                        let model = usage
                            .model
                            .clone()
                            .filter(|m| !m.is_empty())
                            .unwrap_or_else(|| fallback_model.clone());
                        let latency_ms = start_time.elapsed().as_millis() as u64;
                        let state = state.clone();
                        let provider_id = provider_id.clone();
                        let session_id = session_id.clone();
                        let trace = trace.clone();
                        let request_model = request_model.clone();
                        let outbound_model = fallback_model.clone();

                        tokio::spawn(async move {
                            log_usage(
                                Some(trace.clone()),
                                &state,
                                &provider_id,
                                false,
                                app_type_str,
                                &model,
                                &request_model,
                                &outbound_model,
                                usage,
                                latency_ms,
                                first_token_ms,
                                true,
                                status_code,
                                session_id,
                            )
                            .await;
                        });
                    } else {
                        log::debug!("[Claude] OpenRouter 流式响应缺少 usage 统计，跳过消费记录");
                        let trace = trace.clone();
                        tokio::spawn(async move {
                            trace.finish_attempt().await;
                        });
                    }
                },
            ))
        } else {
            None
        };

        // 获取流式超时配置
        let timeout_config = ctx.streaming_timeout_config();

        let logged_stream = create_logged_passthrough_stream(
            sse_stream,
            "Claude/OpenRouter",
            usage_collector.map(|collector| collector.with_trace(ctx.trace.clone())),
            timeout_config,
            connection_guard,
        );

        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "Content-Type",
            axum::http::HeaderValue::from_static("text/event-stream"),
        );
        headers.insert(
            "Cache-Control",
            axum::http::HeaderValue::from_static("no-cache"),
        );

        let client_model = if status.is_success() {
            super::model_mapper::force_response_model_for_request(&ctx.app_type, &ctx.request_model)
                .map(str::to_string)
        } else {
            None
        };
        let logged_stream =
            super::response_processor::rewrite_claude_response_stream(logged_stream, client_model);
        let body = axum::body::Body::from_stream(logged_stream);
        return Ok((headers, body).into_response());
    }

    // 非流式响应转换 (OpenAI/Responses → Anthropic)
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let enforce_codex_web_search_limit_while_aggregating =
        aggregate_responses_sse && hosted_web_search_max_uses.is_some();
    let decoded = async {
        let (response_headers, direct_anthropic_response, upstream_response) =
            if enforce_codex_web_search_limit_while_aggregating {
                if let Some(encoding) = get_content_encoding(response.headers()) {
                    // Transformed requests advertise `accept-encoding: identity`.
                    // If an upstream ignores that contract, fail closed rather than
                    // buffering a compressed stream and losing early cancellation.
                    return Err(ProxyError::TransformError(format!(
                        "Cannot enforce Anthropic WebSearch max_uses on a compressed Codex SSE response ({encoding})"
                    )));
                }
                let response_headers = response.headers().clone();
                let message = responses_sse_stream_to_anthropic_message(
                    response.bytes_stream(),
                    hosted_web_search_name.clone(),
                    hosted_web_search_max_uses,
                    body_timeout,
                )
                .await?;
                (response_headers, Some(message), None)
            } else {
                let (response_headers, _status, body_bytes) =
                    read_decoded_body(response, ctx.tag, body_timeout).await?;
                let body_str = String::from_utf8_lossy(&body_bytes);
                let upstream_response = if aggregate_responses_sse {
                    // A gateway may aggregate SSE into JSON without updating Content-Type.
                    // Keep JSON on the normal conversion/validation path; real SSE still
                    // requires a terminal event from the existing aggregator.
                    match serde_json::from_slice(&body_bytes) {
                        Ok(value) => value,
                        Err(_) => responses_sse_to_response_value(&body_str)?,
                    }
                } else {
                    match serde_json::from_slice(&body_bytes) {
                        Ok(value) => value,
                        // 部分网关对 stream:false 强制返回 SSE，Content-Type 也可能错标。
                        // 按内容嗅探并聚合为 JSON，保持客户端请求的非流语义。
                        // gemini_native 暂无聚合器，落诊断错误。
                        Err(_)
                            if body_looks_like_sse(&body_str) && api_format != "gemini_native" =>
                        {
                            log::warn!(
                                "[Claude] 上游对非流请求返回 SSE 体（api_format={api_format}），聚合为 JSON"
                            );
                            let aggregated = if api_format == "openai_responses" {
                                responses_sse_to_response_value(&body_str)
                            } else {
                                chat_sse_to_response_value(&body_str)
                            };
                            // 聚合也失败时：服务端日志只记录长度，并给客户端错误附带同款
                            // 现场诊断（content-type/body 分类），否则命中嗅探臂的用户只拿到
                            // 裸聚合错误、丢失非嗅探臂已有的诊断增强（C7）
                            aggregated.map_err(|e| {
                                log::error!(
                                    "[Claude] SSE 聚合兜底失败: {e}, body_bytes={}",
                                    body_bytes.len()
                                );
                                aggregate_fallback_error(e, &response_headers, &body_str)
                            })?
                        }
                        Err(e) => {
                            log::error!(
                                "[Claude] 解析上游响应失败: {e}, body_bytes={}",
                                body_bytes.len()
                            );
                            return Err(upstream_body_parse_error(
                                "Failed to parse upstream response",
                                &e,
                                &response_headers,
                                &body_str,
                            ));
                        }
                    }
                };
                (response_headers, None, Some(upstream_response))
            };

        Ok((
            response_headers,
            direct_anthropic_response,
            upstream_response,
        ))
    };
    let (mut response_headers, direct_anthropic_response, upstream_response) =
        ctx.trace.response_result(decoded).await?;

    // Preserve usage so a post-upstream conversion failure still records tokens.
    // The direct Anthropic branch below is already fully transformed and cannot
    // enter the conversion-error path. Snapshot usage only for raw upstream
    // responses that still need conversion; cloning the direct message would
    // duplicate potentially large text and search-result content.
    let raw_usage = upstream_response.as_ref().and_then(|response| {
        if api_format == "gemini_native" {
            let mut usage = TokenUsage::from_gemini_response(response)?;
            // Claude stores fresh input, Gemini includes the cache hit in its prompt.
            usage.input_tokens = usage.input_tokens.saturating_sub(usage.cache_read_tokens);
            return Some(usage);
        }
        let response = transform::chat_completion_body(response);
        TokenUsage::from_claude_response(&json!({
            "id": response.get("id").cloned().unwrap_or(Value::Null),
            "model": response.get("model").cloned().unwrap_or(Value::Null),
            "usage": transform_responses::build_anthropic_usage_from_responses(
                response.get("usage")
            )
        }))
    });

    // 根据 api_format 选择非流式转换器
    let transform_result = match (direct_anthropic_response, upstream_response) {
        (Some(response), _) => Ok(response),
        (None, Some(response)) if api_format == "openai_responses" => {
            transform_responses::responses_to_anthropic_with_web_search_options(
                response,
                hosted_web_search_name.as_deref(),
                hosted_web_search_max_uses,
            )
        }
        (None, Some(response)) if api_format == "gemini_native" => {
            transform_gemini::gemini_to_anthropic_with_shadow_and_hints(
                response,
                Some(state.gemini_shadow.as_ref()),
                Some(&ctx.provider.id),
                Some(&ctx.session_id),
                tool_schema_hints.as_ref(),
            )
        }
        (None, Some(response)) => transform::openai_to_anthropic(response),
        (None, None) => Err(ProxyError::Internal(
            "Missing upstream response after Claude format conversion".to_string(),
        )),
    };
    let usage = transform_result
        .as_ref()
        .ok()
        .and_then(TokenUsage::from_claude_response)
        .or(raw_usage);
    record_conversion(
        state,
        ctx,
        status,
        false,
        usage,
        transform_result.as_ref().err(),
    )
    .await;
    let anthropic_response = transform_result?;

    // 在 usage 记账之后把响应 model 回写为客户端请求模型，保持与透传路径一致
    let mut anthropic_response = anthropic_response;
    if status.is_success() {
        if let Some(client_model) =
            super::model_mapper::force_response_model_for_request(&ctx.app_type, &ctx.request_model)
        {
            super::model_mapper::rewrite_anthropic_response_model(
                &mut anthropic_response,
                client_model,
            );
        }
    }

    // 构建响应
    let mut builder = axum::response::Response::builder().status(status);
    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    // Builder::header 是 append 语义；不先 remove 会和上游 Content-Type 双发。
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }

    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let response_body = serde_json::to_vec(&anthropic_response).map_err(|e| {
        log::error!("[Claude] 序列化响应失败: {e}");
        ProxyError::TransformError(format!("Failed to serialize response: {e}"))
    })?;

    let body = axum::body::Body::from(response_body);
    builder.body(body).map_err(|e| {
        log::error!("[Claude] 构建响应失败: {e}");
        ProxyError::Internal(format!("Failed to build response: {e}"))
    })
}

fn endpoint_with_query(uri: &axum::http::Uri, endpoint: &str) -> String {
    match uri.query() {
        Some(query) => format!("{endpoint}?{query}"),
        None => endpoint.to_string(),
    }
}

/// Codex 客户端（尤其 Desktop 登录态）可能对请求体启用 zstd 压缩，使得后续
/// `serde_json::from_slice` 直接解析失败。这里在解析前解压，并剥掉已失真的实体头
/// （content-encoding / content-length / transfer-encoding）——转发层会基于解压后的
/// 明文 JSON 重新生成正确的头。
fn decode_json_request_body(
    headers: &mut axum::http::HeaderMap,
    body_bytes: Bytes,
) -> Result<Bytes, ProxyError> {
    decode_json_request_body_with_limit(headers, body_bytes, MAX_REQUEST_BODY_BYTES)
}

fn decode_json_request_body_with_limit(
    headers: &mut axum::http::HeaderMap,
    body_bytes: Bytes,
    max_decompressed_bytes: usize,
) -> Result<Bytes, ProxyError> {
    let Some(encoding) = get_content_encoding(headers) else {
        return Ok(body_bytes);
    };

    if !is_supported_content_encoding(&encoding) {
        return Err(ProxyError::InvalidRequest(format!(
            "Unsupported request content-encoding: {encoding}"
        )));
    }

    log::debug!("解压请求体: content-encoding={encoding}");
    let decompressed =
        match decompress_body_with_limit(&encoding, &body_bytes, max_decompressed_bytes) {
            Ok(Some(decompressed)) => decompressed,
            // is_supported_content_encoding 已确保编码受支持，正常不会返回 None；
            // 防御性兜底：宁可报错，也不能把压缩字节当 JSON 透传下去。
            Ok(None) => {
                return Err(ProxyError::InvalidRequest(format!(
                    "Unsupported request content-encoding: {encoding}"
                )));
            }
            Err(DecompressError::TooLarge { limit }) => {
                log::warn!("请求体解压后超过大小上限 ({encoding}, limit={limit})");
                return Err(ProxyError::RequestBodyTooLarge(limit));
            }
            Err(e) => {
                log::warn!("请求体解压失败 ({encoding}): {e}");
                return Err(ProxyError::InvalidRequest(format!(
                    "Failed to decompress request body ({encoding}): {e}"
                )));
            }
        };

    headers.remove(axum::http::header::CONTENT_ENCODING);
    headers.remove(axum::http::header::CONTENT_LENGTH);
    headers.remove(axum::http::header::TRANSFER_ENCODING);

    Ok(Bytes::from(decompressed))
}

// ============================================================================
// Codex API 处理器
// ============================================================================

/// 处理 /v1/chat/completions 请求（OpenAI Chat Completions API - Codex CLI）
pub async fn handle_chat_completions(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_openai_chat_completions(state, request, AppType::Codex, "Codex", "codex").await
}

/// OpenCode uses the OpenAI-compatible Chat Completions API. Its dedicated local
/// path keeps requests isolated from Codex's provider pool and routing settings.
pub async fn handle_opencode_chat_completions(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_openai_chat_completions(state, request, AppType::OpenCode, "OpenCode", "opencode").await
}

async fn handle_openai_chat_completions(
    state: ProxyState,
    request: axum::extract::Request,
    app: AppType,
    app_name: &'static str,
    app_key: &'static str,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri;
    let mut headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    let body_bytes = decode_json_request_body(&mut headers, body_bytes)?;
    let mut body: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?;
    drop(body_bytes);
    let stack = match resolve_stack_target(&state, &app, &mut body) {
        Ok(stack) => stack,
        Err(rejected) => return Ok(*rejected),
    };

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        app.clone(),
        app_name,
        app_key,
        stack,
    )
    .await?;
    let endpoint = endpoint_with_query(&uri, "/chat/completions");

    let is_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &app,
            method,
            &endpoint,
            &body,
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return build_codex_proxy_error_response(&ctx, &endpoint, &err.error, is_stream);
        }
    };
    drop(body);

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;
    let response = result.response;

    process_response(
        response,
        &ctx,
        &state,
        &OPENAI_PARSER_CONFIG,
        is_stream,
        connection_guard,
    )
    .await
}

/// Responses 的 WebSocket 握手（GET 升级请求）：本地代理只讲 HTTP/SSE，回 426。Codex 内置
/// 的 openai 默认先连 WebSocket，握手拿到 426 就在本会话里改走 HTTP，其它失败要把重试
/// 用完才回退。
pub async fn handle_responses_websocket() -> (StatusCode, Json<Value>) {
    (
        StatusCode::UPGRADE_REQUIRED,
        Json(json!({
            "error": {
                "type": "invalid_request_error",
                "code": "websocket_not_supported",
                "message": "CC Switch local routing does not support Responses over WebSocket; use HTTP",
            }
        })),
    )
}

/// 处理 /v1/responses 请求（OpenAI Responses API - Codex CLI 透传）
pub async fn handle_dsh_responses(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    let mode = crate::mode::current::mode_state(&AppType::Dsh)
        .map_err(|error| ProxyError::DatabaseError(error.to_string()))?;
    if !mode.is_proxy() {
        return Err(ProxyError::InvalidRequest(
            "DeepSeek Harness routing is disabled".into(),
        ));
    }
    handle_responses_for_app(
        state,
        request,
        AppType::Dsh,
        "DeepSeek Harness",
        "dsh",
        ResponsesEndpoint::Responses,
    )
    .await
}

pub async fn handle_responses(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_responses_for_app(
        state,
        request,
        AppType::Codex,
        "Codex",
        "codex",
        ResponsesEndpoint::Responses,
    )
    .await
}

/// Responses 的两个入口：普通回合 `/responses`，和远程压缩接口 `/responses/compact`。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponsesEndpoint {
    Responses,
    Compact,
}

impl ResponsesEndpoint {
    fn path(self) -> &'static str {
        match self {
            Self::Responses => "/responses",
            Self::Compact => "/responses/compact",
        }
    }
}

async fn handle_responses_for_app(
    state: ProxyState,
    request: axum::extract::Request,
    app_type: AppType,
    tag: &'static str,
    app_type_str: &'static str,
    responses_endpoint: ResponsesEndpoint,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri;
    let mut headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    let body_bytes = decode_json_request_body(&mut headers, body_bytes)?;
    let mut body: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?;
    drop(body_bytes);
    let stack = match resolve_stack_target(&state, &app_type, &mut body) {
        Ok(stack) => stack,
        Err(rejected) => return Ok(*rejected),
    };

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        app_type.clone(),
        tag,
        app_type_str,
        stack,
    )
    .await?;
    let endpoint = endpoint_with_query(&uri, responses_endpoint.path());

    let is_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let codex_tool_context = transform_codex_chat::build_codex_tool_context_from_request(&body);
    // V2 压缩回合走的是普通 `/responses`；`/responses/compact` 原样透传。
    let compaction_request = responses_endpoint == ResponsesEndpoint::Responses
        && codex_tool_context.is_compaction_request();
    // Captured before forwarding: the flat-name →
    // {namespace, name} map used to restore the native Responses upstream's
    // function-call names (see the namespace-restore dispatch below).

    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &app_type,
            method,
            &endpoint,
            &body,
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return build_codex_proxy_error_response(&ctx, &endpoint, &err.error, is_stream);
        }
    };
    drop(body);

    let connection_guard = result.connection_guard.take();
    let codex_upstream_format = result.codex_upstream_format;
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;
    let response = result.response;

    if codex_upstream_format == Some(CodexUpstreamFormat::Gemini) {
        return handle_codex_gemini_to_responses_transform(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
            codex_tool_context,
        )
        .await;
    }
    if codex_upstream_format == Some(CodexUpstreamFormat::Anthropic) {
        return handle_codex_anthropic_to_responses_transform(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
            codex_tool_context,
        )
        .await;
    }

    if codex_upstream_format == Some(CodexUpstreamFormat::ChatCompletions) {
        return handle_codex_chat_to_responses_transform(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
            codex_tool_context,
        )
        .await;
    }

    if compaction_request
        && matches!(app_type, AppType::Codex)
        && !super::providers::is_codex_official_provider(&ctx.provider)
    {
        return handle_codex_native_compaction_response(response, &ctx, &state, connection_guard)
            .await;
    }

    // function-call names *and* rewrite whole-float tool arguments. The integer
    // rewrite must run even when the request had no namespace tools.

    if super::providers::provider_needs_responses_late_arguments_repair(&ctx.provider) {
        return handle_codex_late_arguments_repair(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
        )
        .await;
    }

    process_response(
        response,
        &ctx,
        &state,
        &CODEX_PARSER_CONFIG,
        is_stream,
        connection_guard,
    )
    .await
}

/// 在上游 SSE 里补发或改写事件的流式响应：响应体和上游的不一样长了，除了逐跳头还要去掉
/// Content-Length 等实体头，否则客户端读到上游声明的长度就停，补上的事件一个都收不到。
/// （SSE 路径请求上游时强制 `accept-encoding: identity`，去掉 Content-Encoding 也安全。）
fn rewritten_sse_response_builder(
    status: StatusCode,
    upstream_headers: &axum::http::HeaderMap,
) -> axum::http::response::Builder {
    let mut headers = upstream_headers.clone();
    strip_entity_headers_for_rebuilt_body(&mut headers);
    strip_hop_by_hop_response_headers(&mut headers);
    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in &headers {
        builder = builder.header(key, value);
    }
    builder
}

fn codex_native_responses_stream(
    response: super::hyper_client::ProxyResponse,
    _ctx: &RequestContext,
) -> std::pin::Pin<Box<dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send>> {
    Box::pin(response.bytes_stream())
}

async fn handle_codex_native_compaction_response(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<axum::response::Response, ProxyError> {
    let status = response.status();
    // 错误体和非流式响应照常透传：Codex 的压缩请求总是流式，错误交给它按原样重试。
    if !status.is_success() || !response.is_sse() {
        return process_response(
            response,
            ctx,
            state,
            &CODEX_PARSER_CONFIG,
            false,
            connection_guard,
        )
        .await;
    }

    let builder = rewritten_sse_response_builder(status, response.headers());

    let compaction_stream = super::providers::codex_compaction::create_native_compaction_sse_stream(
        codex_native_responses_stream(response, ctx),
    );
    let usage_collector = create_usage_collector(ctx, state, status.as_u16(), &CODEX_PARSER_CONFIG);
    let logged_stream = create_logged_passthrough_stream(
        compaction_stream,
        ctx.tag,
        usage_collector.map(|collector| collector.with_trace(ctx.trace.clone())),
        ctx.streaming_timeout_config(),
        connection_guard,
    );

    builder
        .body(axum::body::Body::from_stream(logged_stream))
        .map_err(|e| {
            log::error!("[{}] 构建压缩回合流式响应失败: {e}", ctx.tag);
            ProxyError::Internal(format!("Failed to build streaming response: {e}"))
        })
}

/// 处理 /v1/responses/compact 请求（OpenAI Responses Compact API - Codex CLI 透传）
pub async fn handle_responses_compact(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_responses_for_app(
        state,
        request,
        AppType::Codex,
        "Codex",
        "codex",
        ResponsesEndpoint::Compact,
    )
    .await
}

/// Handle Codex's standalone Alpha Search protocol as a semantic passthrough.
///
/// Recent Codex clients send web-search commands to a dedicated endpoint instead
/// of embedding them in a Responses request. Keep this path out of the
/// Responses-to-Chat/Anthropic bridges: those formats cannot represent the Alpha
/// Search protocol.
pub async fn handle_alpha_search(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_codex_standalone_passthrough(state, request, "/alpha/search").await
}

/// Handle Codex's legacy Images API endpoint for built-in ImageGen.
pub async fn handle_images_generations(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_codex_standalone_passthrough(state, request, "/images/generations").await
}

/// Handle Codex's legacy Images API edit endpoint for built-in ImageGen.
///
/// Codex switches from `/images/generations` to `/images/edits` whenever the
/// ImageGen tool references existing images (explicit file paths or the last N
/// generated images). The body is plain JSON with data-URL images, so it takes
/// the same standalone passthrough as generations; only the upstream path differs.
pub async fn handle_images_edits(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_codex_standalone_passthrough(state, request, "/images/edits").await
}

async fn handle_codex_standalone_passthrough(
    state: ProxyState,
    request: axum::extract::Request,
    canonical_endpoint: &'static str,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri;
    let mut headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    let body_bytes = decode_json_request_body(&mut headers, body_bytes)?;
    let mut body: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?;
    drop(body_bytes);

    let stack = if canonical_endpoint == "/alpha/search" {
        match resolve_stack_target(&state, &AppType::Codex, &mut body) {
            Ok(stack) => stack,
            Err(rejected) => return Ok(*rejected),
        }
    } else {
        None
    };
    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        AppType::Codex,
        "Codex",
        "codex",
        stack,
    )
    .await?;
    let endpoint = endpoint_with_query(&uri, canonical_endpoint);

    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &AppType::Codex,
            method,
            &endpoint,
            &body,
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, false, &err.error).await;
            return build_codex_proxy_error_response(&ctx, &endpoint, &err.error, false);
        }
    };
    drop(body);

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;

    process_response(
        result.response,
        &ctx,
        &state,
        &CODEX_PARSER_CONFIG,
        false,
        connection_guard,
    )
    .await
}

/// 原生 Responses 透传到官方以外的上游：流式响应补齐迟到的函数调用
/// 参数（`responses_late_arguments`）。错误体、非流式响应走通用透传，用量按同一套配置统计。
async fn handle_codex_late_arguments_repair(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<axum::response::Response, ProxyError> {
    let status = response.status();
    if !status.is_success() || !response.is_sse() {
        return process_response(
            response,
            ctx,
            state,
            &CODEX_PARSER_CONFIG,
            is_stream,
            connection_guard,
        )
        .await;
    }

    let builder = rewritten_sse_response_builder(status, response.headers());
    let repair_stream =
        super::providers::responses_late_arguments::create_late_arguments_repair_stream(
            codex_native_responses_stream(response, ctx),
        );
    let usage_collector = create_usage_collector(ctx, state, status.as_u16(), &CODEX_PARSER_CONFIG);
    let logged_stream = create_logged_passthrough_stream(
        repair_stream,
        ctx.tag,
        usage_collector.map(|collector| collector.with_trace(ctx.trace.clone())),
        ctx.streaming_timeout_config(),
        connection_guard,
    );
    builder
        .body(axum::body::Body::from_stream(logged_stream))
        .map_err(|e| {
            log::error!("[{}] 构建补参数流式响应失败: {e}", ctx.tag);
            ProxyError::Internal(format!("Failed to build streaming response: {e}"))
        })
}

async fn handle_codex_chat_to_responses_transform(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
    tool_context: transform_codex_chat::CodexToolContext,
) -> Result<axum::response::Response, ProxyError> {
    let status = response.status();

    if !status.is_success() {
        // 上游 Chat 错误体形状与 Responses 不一致（如 MiniMax 的 base_resp、自定义 detail 字段）；
        // 直接透传会让 Codex 客户端无法识别错误码。这里统一转换为 Responses 风格
        // `{"error": {message, type, code, param}}`。输入超限的流式请求返回
        // response.failed 以支持压缩恢复；其余错误保留原始 HTTP 状态码。
        return handle_codex_chat_error_response(response, ctx, status, is_stream).await;
    }

    // Non-stream clients must get a single JSON body even if upstream forced SSE.
    if is_stream {
        let stream = response.bytes_stream();
        let sse_stream = create_responses_sse_stream_from_chat_with_context(stream, tool_context);
        let sse_stream = stamp_sequence_numbers(sse_stream);
        let sse_stream = record_responses_sse_stream(
            sse_stream,
            state.codex_chat_history.clone(),
            ctx.session_client_provided.then(|| ctx.session_id.clone()),
        );

        let usage_collector = if collect_stream_usage(ctx, state) {
            let state = state.clone();
            let requested_fast = ctx.requested_fast;
            let provider_id = ctx.provider.id.clone();
            let request_model = ctx.request_model.clone();
            // 接管/模型覆写场景的归因兜底：出站真值优先于客户端请求别名
            let fallback_model = ctx
                .outbound_model
                .clone()
                .unwrap_or_else(|| ctx.request_model.clone());
            let app_type_str = ctx.app_type_str;
            let start_time = ctx.start_time;
            let session_id = ctx.usage_session_id();
            let trace = ctx.trace.clone();

            Some(SseUsageCollector::new_for_converted_stream(
                start_time,
                Some(codex_stream_usage_event_filter),
                move |events, first_token_ms| {
                    let fast = super::usage::codex_pricing::stream_fast(&events, requested_fast);
                    let usage =
                        TokenUsage::from_codex_stream_events_auto(&events).unwrap_or_default();
                    // 上游遵守 OpenAI 语义省略 usage 时，Chat→Responses 转换器会合成一个
                    // 全 0 的 response.completed，from_codex_response 对 input/output 字段
                    // 存在（哪怕=0）即返回 Some。缺 nonzero 闸门会让全 0 usage 也被写入：
                    // message_id=None → dedup_request_id 退化为随机 UUID，无法去重，每笔
                    // 请求插入一条无意义空行、虚增请求数。对齐 Claude transform handler 的 skip。
                    if !usage.has_billable_tokens() && trace.status(status.as_u16()) < 400 {
                        log::debug!("[Codex] 流式响应 usage 全 0 或缺失，跳过消费记录");
                        let trace = trace.clone();
                        tokio::spawn(async move {
                            trace.finish_attempt().await;
                        });
                        return;
                    }
                    let model = usage
                        .model
                        .clone()
                        .filter(|m| !m.is_empty())
                        .unwrap_or_else(|| fallback_model.clone());
                    let latency_ms = start_time.elapsed().as_millis() as u64;

                    let state = state.clone();
                    let provider_id = provider_id.clone();
                    let request_model = request_model.clone();
                    let outbound_model = fallback_model.clone();
                    let session_id = session_id.clone();
                    let trace = trace.clone();

                    tokio::spawn(async move {
                        log_usage(
                            Some(trace.clone()),
                            &state,
                            &provider_id,
                            fast,
                            app_type_str,
                            &model,
                            &request_model,
                            &outbound_model,
                            usage,
                            latency_ms,
                            first_token_ms,
                            true,
                            status.as_u16(),
                            session_id,
                        )
                        .await;
                    });
                },
            ))
        } else {
            None
        };

        let logged_stream = create_logged_passthrough_stream(
            sse_stream,
            ctx.tag,
            usage_collector.map(|collector| collector.with_trace(ctx.trace.clone())),
            ctx.streaming_timeout_config(),
            connection_guard,
        );

        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "Content-Type",
            axum::http::HeaderValue::from_static("text/event-stream"),
        );
        headers.insert(
            "Cache-Control",
            axum::http::HeaderValue::from_static("no-cache"),
        );

        let body = axum::body::Body::from_stream(logged_stream);
        return Ok((headers, body).into_response());
    }

    let _connection_guard = connection_guard;
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let decoded = async {
        let (response_headers, status, body_bytes) =
            read_decoded_body(response, ctx.tag, body_timeout).await?;
        let body_str = String::from_utf8_lossy(&body_bytes);
        let chat_response: Value = match serde_json::from_slice(&body_bytes) {
            Ok(value) => value,
            // 与 Claude 侧 handle_claude_transform 对称的兜底嗅探（#2234）：
            // 上游对 stream:false 返回未标记 Content-Type 的 SSE 体时按 SSE 聚合。
            Err(_) if body_looks_like_sse(&body_str) => {
                log::warn!("[Codex] 上游对非流请求返回未标记的 SSE 体，按 Chat SSE 聚合兜底");
                // 聚合也失败时：服务端日志只记录长度，并给客户端错误附带现场诊断（C7）
                chat_sse_to_response_value(&body_str).map_err(|e| {
                    log::error!(
                        "[Codex] SSE 聚合兜底失败: {e}, body_bytes={}",
                        body_bytes.len()
                    );
                    aggregate_fallback_error(e, &response_headers, &body_str)
                })?
            }
            Err(e) => {
                log::error!(
                    "[Codex] 解析 Chat 上游响应失败: {e}, body_bytes={}",
                    body_bytes.len()
                );
                return Err(upstream_body_parse_error(
                    "Failed to parse upstream chat response",
                    &e,
                    &response_headers,
                    &body_str,
                ));
            }
        };
        Ok((response_headers, status, chat_response))
    };
    let (mut response_headers, status, chat_response) = ctx.trace.response_result(decoded).await?;

    // Preserve billed usage even if the upstream produced no usable output.
    let chat_response = transform::unwrap_chat_completion_envelope(chat_response);
    let usage = chat_response.get("usage").and_then(|usage| {
        TokenUsage::from_codex_response(&json!({
            "id": chat_response["id"].as_str().filter(|id| !id.is_empty())
                .map(|id| transform_codex_chat::response_id_from_chat_id(Some(id))),
            "model": chat_response.get("model"),
            "usage": transform_codex_chat::chat_usage_to_responses_usage(Some(usage)),
        }))
    });
    let fast =
        super::usage::codex_pricing::response_tier(&chat_response).unwrap_or(ctx.requested_fast);
    let converted = transform_codex_chat::chat_completion_to_response_with_context(
        chat_response,
        &tool_context,
    );
    record_conversion(state, ctx, status, fast, usage, converted.as_ref().err()).await;
    let responses_response = converted.inspect_err(|error| {
        log::error!("[Codex] Chat → Responses 响应转换失败: {error}");
    })?;
    state
        .codex_chat_history
        .record_response(
            &responses_response,
            ctx.session_client_provided
                .then_some(ctx.session_id.as_str()),
        )
        .await;

    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    // Builder::header 是 append 语义；不先 remove 会和上游 Content-Type 双发。
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }
    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let response_body = serde_json::to_vec(&responses_response).map_err(|e| {
        log::error!("[Codex] 序列化 Responses 响应失败: {e}");
        ProxyError::TransformError(format!("Failed to serialize responses response: {e}"))
    })?;

    builder
        .body(axum::body::Body::from(response_body))
        .map_err(|e| {
            log::error!("[Codex] 构建 Responses 响应失败: {e}");
            ProxyError::Internal(format!("Failed to build response: {e}"))
        })
}

/// Convert Gemini to the shared message representation, then reuse the Responses
/// handler's streaming deadlines, connection guard, tool context and usage accounting.
async fn handle_codex_gemini_to_responses_transform(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
    tools: transform_codex_chat::CodexToolContext,
) -> Result<axum::response::Response, ProxyError> {
    let status = response.status();
    if !status.is_success() {
        return handle_codex_chat_error_response(response, ctx, status, is_stream).await;
    }
    let session = ctx
        .session_client_provided
        .then_some(ctx.session_id.clone());
    let converted = if response.is_json() {
        let timeout = if ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
        let decoded = async {
            let (headers, status, bytes) = read_decoded_body(response, ctx.tag, timeout).await?;
            let gemini: Value = serde_json::from_slice(&bytes)
                .map_err(|e| ProxyError::TransformError(format!("Gemini 响应解析失败: {e}")))?;
            Ok((headers, status, gemini))
        };
        let (mut headers, status, gemini) = ctx.trace.response_result(decoded).await?;
        let usage = TokenUsage::from_gemini_response(&gemini);
        let message = transform_gemini::gemini_to_anthropic_with_shadow_and_hints(
            gemini,
            Some(state.gemini_shadow.as_ref()),
            Some(&ctx.provider.id),
            session.as_deref(),
            None,
        );
        // Successful messages are billed by the Responses handler below.
        if let Err(error) = &message {
            record_conversion(state, ctx, status, false, usage, Some(error)).await;
        }
        let message = message?;
        strip_entity_headers_for_rebuilt_body(&mut headers);
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        super::hyper_client::ProxyResponse::buffered(
            status,
            headers,
            Bytes::from(
                serde_json::to_vec(&message)
                    .map_err(|e| ProxyError::TransformError(e.to_string()))?,
            ),
        )
    } else {
        let mut headers = response.headers().clone();
        strip_entity_headers_for_rebuilt_body(&mut headers);
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        let stream = super::providers::streaming_gemini::create_anthropic_sse_stream_from_gemini(
            response.bytes_stream(),
            Some(state.gemini_shadow.clone()),
            Some(ctx.provider.id.clone()),
            session,
            None,
        );
        super::hyper_client::ProxyResponse::streamed(status, headers, stream)
    };
    handle_codex_anthropic_to_responses_transform(
        converted,
        ctx,
        state,
        is_stream,
        connection_guard,
        tools,
    )
    .await
}

/// Response-transform handler for the Codex (Responses) ↔ Anthropic Messages gateway.
///
/// Parallel to `handle_codex_chat_to_responses_transform`: the upstream speaks
/// Anthropic Messages, and this converts the response back into the Responses form
/// Codex expects (both streaming and non-streaming). Error bodies reuse
/// `handle_codex_chat_error_response` (whose extraction logic also works for
/// Anthropic's `{"error":{type,message}}`). It does not involve codex_chat_history
/// (tool ids round-trip natively through Anthropic).
async fn handle_codex_anthropic_to_responses_transform(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
    codex_tool_context: transform_codex_chat::CodexToolContext,
) -> Result<axum::response::Response, ProxyError> {
    let status = response.status();

    if !status.is_success() {
        return handle_codex_chat_error_response(response, ctx, status, is_stream).await;
    }

    // Stream only when the client asked for streaming. Upstream SSE on a
    // non-stream request is aggregated below (same contract as Claude transform).
    // When streaming, preserve live SSE (or unmarked non-JSON) for conversion.
    if is_stream && (response.is_sse() || !response.is_json()) {
        let stream = response.bytes_stream();
        let sse_stream =
            create_responses_sse_stream_from_anthropic_with_context(stream, codex_tool_context);
        let sse_stream = stamp_sequence_numbers(sse_stream);
        return build_codex_anthropic_sse_response(
            sse_stream,
            ctx,
            state,
            status,
            connection_guard,
        );
    }

    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let decoded = async {
        let (response_headers, status, body_bytes) =
            read_decoded_body(response, ctx.tag, body_timeout).await?;
        let body_str = String::from_utf8_lossy(&body_bytes);
        let anthropic_response: Value = match serde_json::from_slice(&body_bytes) {
            Ok(value) => value,
            // Fallback sniffing symmetric to the chat / claude side (#2234): when the
            // upstream returns an Anthropic SSE body with an unmarked Content-Type,
            // aggregate it back into a message before continuing the conversion.
            Err(_) if body_looks_like_sse(&body_str) => {
                log::warn!("[Codex] Upstream returned an unmarked Anthropic SSE body, falling back to aggregation");
                transform_codex_anthropic::anthropic_sse_to_message_value(&body_str).map_err(
                    |e| {
                        log::error!("[Codex] Failed to aggregate Anthropic SSE body: {e}");
                        e
                    },
                )?
            }
            Err(e) => {
                log::error!(
                    "[Codex] Failed to parse Anthropic upstream response: {e}, body_bytes={}",
                    body_bytes.len()
                );
                return Err(upstream_body_parse_error(
                    "Failed to parse upstream anthropic response",
                    &e,
                    &response_headers,
                    &body_str,
                ));
            }
        };

        Ok((response_headers, status, anthropic_response))
    };
    let (mut response_headers, status, anthropic_response) =
        ctx.trace.response_result(decoded).await?;

    if is_stream {
        let events =
            responses_sse_events_from_anthropic_message(&anthropic_response, codex_tool_context);
        let sse_stream = futures::stream::iter(events.into_iter().map(Ok::<Bytes, std::io::Error>));
        let sse_stream = stamp_sequence_numbers(sse_stream);
        return build_codex_anthropic_sse_response(
            sse_stream,
            ctx,
            state,
            status,
            connection_guard,
        );
    }

    let _connection_guard = connection_guard;
    let usage = TokenUsage::from_codex_response(&json!({
        "id": anthropic_response.get("id"), "model": anthropic_response.get("model"),
        "usage": transform_codex_anthropic::build_responses_usage_from_anthropic(anthropic_response.get("usage")),
    }));
    let converted = transform_codex_anthropic::anthropic_response_to_responses_with_context(
        anthropic_response,
        &codex_tool_context,
    );
    record_conversion(state, ctx, status, false, usage, converted.as_ref().err()).await;
    let responses_response = converted?;

    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }
    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let response_body = serde_json::to_vec(&responses_response).map_err(|e| {
        log::error!("[Codex] Failed to serialize Responses response: {e}");
        ProxyError::TransformError(format!("Failed to serialize responses response: {e}"))
    })?;

    builder
        .body(axum::body::Body::from(response_body))
        .map_err(|e| {
            log::error!("[Codex] Failed to build Responses response: {e}");
            ProxyError::Internal(format!("Failed to build response: {e}"))
        })
}

fn build_codex_anthropic_sse_response(
    sse_stream: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    ctx: &RequestContext,
    state: &ProxyState,
    status: StatusCode,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<axum::response::Response, ProxyError> {
    let usage_collector = if collect_stream_usage(ctx, state) {
        let state = state.clone();
        let provider_id = ctx.provider.id.clone();
        let request_model = ctx.request_model.clone();
        let fallback_model = ctx
            .outbound_model
            .clone()
            .unwrap_or_else(|| ctx.request_model.clone());
        let app_type_str = ctx.app_type_str;
        let start_time = ctx.start_time;
        let session_id = ctx.usage_session_id();
        let trace = ctx.trace.clone();

        Some(SseUsageCollector::new_for_converted_stream(
            start_time,
            Some(codex_stream_usage_event_filter),
            move |events, first_token_ms| {
                let usage = TokenUsage::from_codex_stream_events_auto(&events).unwrap_or_default();
                if !usage.has_billable_tokens() && trace.status(status.as_u16()) < 400 {
                    log::debug!("[Codex] Anthropic streaming response usage is all-zero or missing, skipping usage recording");
                    let trace = trace.clone();
                    tokio::spawn(async move {
                        trace.finish_attempt().await;
                    });
                    return;
                }
                let model = usage
                    .model
                    .clone()
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| fallback_model.clone());
                let latency_ms = start_time.elapsed().as_millis() as u64;

                let state = state.clone();
                let provider_id = provider_id.clone();
                let request_model = request_model.clone();
                let outbound_model = fallback_model.clone();
                let session_id = session_id.clone();
                let trace = trace.clone();

                tokio::spawn(async move {
                    log_usage(
                        Some(trace.clone()),
                        &state,
                        &provider_id,
                        false,
                        app_type_str,
                        &model,
                        &request_model,
                        &outbound_model,
                        usage,
                        latency_ms,
                        first_token_ms,
                        true,
                        status.as_u16(),
                        session_id,
                    )
                    .await;
                });
            },
        ))
    } else {
        None
    };

    let logged_stream = create_logged_passthrough_stream(
        sse_stream,
        ctx.tag,
        usage_collector.map(|collector| collector.with_trace(ctx.trace.clone())),
        ctx.streaming_timeout_config(),
        connection_guard,
    );

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        "Content-Type",
        axum::http::HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(
        "Cache-Control",
        axum::http::HeaderValue::from_static("no-cache"),
    );

    let body = axum::body::Body::from_stream(logged_stream);
    Ok((headers, body).into_response())
}

/// 把上游 Chat Completions 的错误响应转换为 Responses API 错误形状。
///
/// 与正常响应分支配套：正常响应已经被改写成 Responses 形式，错误响应若仍保留
/// Chat 错误体（如 MiniMax 的 `{"base_resp": {"status_code": 2013}}`），Codex
/// 客户端的错误处理就无法对齐字段。这里读取上游 body、规整成
/// `{"error": {message, type, code, param}}`。输入超限的流式请求返回
/// `response.failed` 以支持压缩恢复；其余错误保留原始 HTTP 状态码。
async fn handle_codex_chat_error_response(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    status: axum::http::StatusCode,
    is_stream: bool,
) -> Result<axum::response::Response, ProxyError> {
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let (mut response_headers, _status, body_bytes) = ctx
        .trace
        .response_result(read_decoded_body(response, ctx.tag, body_timeout))
        .await?;
    ctx.trace.fail(
        "failed",
        status.as_u16(),
        "Upstream returned an error response",
    );
    ctx.trace.finish_attempt().await;

    // 非 JSON 上游错误体（Cloudflare HTML、纯文本 "Unauthorized" 等）若丢成 None，
    // 客户端就看不到原始诊断信息；包成 Value::String 走转换函数的字符串分支。
    let parsed_value: Value = match serde_json::from_slice::<Value>(&body_bytes) {
        Ok(value) => value,
        Err(_) => {
            const MAX_RAW_ERROR_BYTES: usize = 1024;
            let lossy = String::from_utf8_lossy(&body_bytes);
            let truncated = if lossy.len() > MAX_RAW_ERROR_BYTES {
                let mut end = MAX_RAW_ERROR_BYTES;
                while end > 0 && !lossy.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}…(truncated)", &lossy[..end])
            } else {
                lossy.into_owned()
            };
            log::warn!(
                "[Codex] Chat 错误响应不是合法 JSON，按文本透传: body_bytes={} (content omitted)",
                body_bytes.len()
            );
            Value::String(truncated)
        }
    };

    let responses_error = transform_codex_chat::chat_error_to_response_error(Some(&parsed_value));
    if let Some(response) =
        codex_context_window_sse_response(&ctx.request_model, &responses_error, status, is_stream)
    {
        return Ok(response);
    }

    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    // Builder::header 是 append 语义；不先 remove 会和上游 Content-Type 双发。
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }
    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let body = serde_json::to_vec(&responses_error).map_err(|e| {
        log::error!("[Codex] 序列化 Responses 错误体失败: {e}");
        ProxyError::TransformError(format!("Failed to serialize responses error: {e}"))
    })?;

    builder.body(axum::body::Body::from(body)).map_err(|e| {
        log::error!("[Codex] 构建 Responses 错误响应失败: {e}");
        ProxyError::Internal(format!("Failed to build response: {e}"))
    })
}

/// 把转发层（非上游响应）的失败构造成富化的 Codex 错误响应。
///
/// 与 `handle_codex_chat_error_response`（处理上游真实错误响应、复制上游头）不同，
/// 这里没有上游响应可参照，只产出一个 `application/json` 错误体。状态码走
/// `map_proxy_error_to_status`，该函数已与 `ProxyError::into_response` 对齐。
/// 输入超限的 Responses 流式请求通过 `response.failed` 交给 Codex 的压缩恢复逻辑。
///
/// 注意：`endpoint` 经 `endpoint_with_query` 可能携带 query（如 `?beta=true`）并被
/// 原样写入错误体。当前 Codex 端点不在 query 里放凭证，故安全；若将来复用到
/// query 携带密钥的端点（如 Gemini 的 `?key=`），需先脱敏再回显。
fn build_codex_proxy_error_response(
    ctx: &RequestContext,
    endpoint: &str,
    error: &ProxyError,
    is_stream: bool,
) -> Result<axum::response::Response, ProxyError> {
    let status = axum::http::StatusCode::from_u16(map_proxy_error_to_status(error))
        .unwrap_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    let body = codex_proxy_error_json(&ctx.provider.name, &ctx.request_model, endpoint, error);
    let responses_endpoint = matches!(
        endpoint.split('?').next(),
        Some("/responses" | "/v1/responses")
    );
    if let Some(response) = codex_context_window_sse_response(
        &ctx.request_model,
        &body,
        status,
        is_stream && responses_endpoint,
    ) {
        return Ok(response);
    }
    let body = serde_json::to_vec(&body).map_err(|e| {
        log::error!("[Codex] 序列化代理错误体失败: {e}");
        ProxyError::Internal(format!("Failed to serialize proxy error: {e}"))
    })?;

    axum::response::Response::builder()
        .status(status)
        .header(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        )
        .body(axum::body::Body::from(body))
        .map_err(|e| {
            log::error!("[Codex] 构建代理错误响应失败: {e}");
            ProxyError::Internal(format!("Failed to build proxy error response: {e}"))
        })
}

/// Codex recognizes context-budget failures in `response.failed` SSE events.
/// A bare HTTP 400 is an invalid request to the client, even when its JSON has
/// the right code. Return a failed stream so local compaction can trim history
/// and retry. Other HTTP errors and non-streaming callers keep their status.
fn codex_context_window_sse_response(
    model: &str,
    body: &Value,
    status: StatusCode,
    is_stream: bool,
) -> Option<axum::response::Response> {
    if !is_stream
        || status != StatusCode::BAD_REQUEST
        || body.pointer("/error/code").and_then(Value::as_str) != Some("context_length_exceeded")
    {
        return None;
    }
    let response = json!({
        "id": format!("resp_{}", uuid::Uuid::new_v4().simple()),
        "object": "response",
        "created_at": chrono::Utc::now().timestamp(),
        "status": "failed",
        "model": model,
        "output": [],
        "error": body["error"],
    });
    Some(
        (
            StatusCode::OK,
            [
                (axum::http::header::CONTENT_TYPE, "text/event-stream"),
                (axum::http::header::CACHE_CONTROL, "no-cache"),
            ],
            super::providers::codex_responses_sse::response_failed(&response),
        )
            .into_response(),
    )
}

fn codex_proxy_error_json(
    provider_name: &str,
    request_model: &str,
    endpoint: &str,
    error: &ProxyError,
) -> Value {
    let (mut body, upstream_status) = match error {
        ProxyError::UpstreamError { status, body } => {
            let parsed_body = body
                .as_deref()
                .map(|body| serde_json::from_str::<Value>(body).unwrap_or_else(|_| json!(body)));
            (
                transform_codex_chat::chat_error_to_response_error(parsed_body.as_ref()),
                Some(*status),
            )
        }
        _ => (
            json!({
                "error": {
                    "message": get_error_message(error),
                    "type": "proxy_error",
                    "code": codex_proxy_error_code(error),
                    "param": Value::Null,
                }
            }),
            None,
        ),
    };

    let Some(error_obj) = body
        .get_mut("error")
        .and_then(|value| value.as_object_mut())
    else {
        return body;
    };

    let message = if upstream_status == Some(413) {
        // 413 来自上游渠道商的网关（典型是 nginx 的 client_max_body_size），不是 CC
        // Switch 本地代理的限制（本地 DefaultBodyLimit 已放到 200MB）。上游响应体往往是
        // 一整段 nginx HTML，对用户毫无价值，这里替换成明确指向上游 + 可操作的指引，
        // 避免「以为是 CC Switch 封装了 nginx / 是本地代理的锅」这种反复出现的误解。
        format!(
            concat!(
                "Upstream provider rejected the request with HTTP 413 (Payload Too Large). ",
                "The request body exceeds the upstream gateway's size limit; this is the ",
                "provider's server-side limit, not a CC Switch limit. ",
                "Provider: {provider}; model: {model}; endpoint: {endpoint}. ",
                "To recover, shrink the request: run /compact, remove large pasted logs or ",
                "inline images, or ask the provider to raise its request body limit ",
                "(e.g. nginx client_max_body_size)."
            ),
            provider = provider_name,
            model = request_model,
            endpoint = endpoint,
        )
    } else {
        let cause = error_obj
            .get("message")
            .and_then(|value| value.as_str())
            .map(ToString::to_string)
            .filter(|message| !message.trim().is_empty())
            .unwrap_or_else(|| get_error_message(error));
        let status_fragment = upstream_status
            .map(|status| format!("; upstream_status: HTTP {status}"))
            .unwrap_or_default();
        format!(
            "CC Switch local proxy failed while handling Codex endpoint {endpoint}. Provider: {provider_name}; model: {request_model}{status_fragment}; cause: {cause}"
        )
    };

    error_obj.insert(
        "message".to_string(),
        Value::String(compact_error_message(&message, 1800)),
    );

    if error_obj
        .get("type")
        .and_then(|value| value.as_str())
        .map(|value| value.trim().is_empty())
        .unwrap_or(true)
    {
        error_obj.insert("type".to_string(), Value::String("proxy_error".to_string()));
    }

    if error_obj.get("code").map(Value::is_null).unwrap_or(true) {
        error_obj.insert(
            "code".to_string(),
            Value::String(codex_proxy_error_code(error).to_string()),
        );
    }

    if !error_obj.contains_key("param") {
        error_obj.insert("param".to_string(), Value::Null);
    }

    error_obj.insert(
        "provider".to_string(),
        Value::String(provider_name.to_string()),
    );
    error_obj.insert(
        "model".to_string(),
        Value::String(request_model.to_string()),
    );
    // 仅用于 Codex 本地路由；不要复用到 query 可能携带凭证的端点。
    error_obj.insert("endpoint".to_string(), Value::String(endpoint.to_string()));
    if let Some(status) = upstream_status {
        error_obj.insert(
            "upstream_status".to_string(),
            Value::Number(serde_json::Number::from(status)),
        );
    }

    body
}

fn codex_proxy_error_code(error: &ProxyError) -> &'static str {
    match error {
        ProxyError::CodexQuotaProtection(_) => "cc_switch_codex_quota_protection",
        ProxyError::ForwardFailed(_) => "cc_switch_forward_failed",
        ProxyError::Timeout(_) | ProxyError::StreamIdleTimeout(_) => "cc_switch_timeout",
        ProxyError::NoAvailableProvider => "cc_switch_no_available_provider",
        ProxyError::AllProvidersCircuitOpen => "cc_switch_all_providers_circuit_open",
        ProxyError::NoProvidersConfigured => "cc_switch_no_providers_configured",
        ProxyError::MaxRetriesExceeded => "cc_switch_max_retries_exceeded",
        ProxyError::ProviderUnhealthy(_) => "cc_switch_provider_unhealthy",
        ProxyError::ConfigError(_) => "cc_switch_config_error",
        ProxyError::TransformError(_) => "cc_switch_transform_error",
        ProxyError::InvalidRequest(_) => "cc_switch_invalid_request",
        ProxyError::AuthError(_) => "cc_switch_auth_error",
        ProxyError::UpstreamError { .. } => "cc_switch_upstream_error",
        ProxyError::DatabaseError(_) => "cc_switch_database_error",
        ProxyError::Internal(_) => "cc_switch_internal_error",
        ProxyError::AlreadyRunning
        | ProxyError::NotRunning
        | ProxyError::BindFailed(_)
        | ProxyError::StopTimeout
        | ProxyError::StopFailed(_)
        | ProxyError::RequestBodyTooLarge(_)
        | ProxyError::ResponseBodyTooLarge(_) => "cc_switch_proxy_error",
    }
}

fn compact_error_message(message: &str, max_chars: usize) -> String {
    let normalized = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }

    let truncated = normalized
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim_end()
        .to_string();
    format!("{truncated}…(truncated)")
}

fn should_use_claude_transform_streaming(
    requested_streaming: bool,
    upstream_is_sse: bool,
    api_format: &str,
) -> bool {
    requested_streaming
        || (upstream_is_sse && !matches!(api_format, "openai_chat" | "openai_responses"))
}

async fn responses_sse_stream_to_anthropic_message(
    stream: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    hosted_web_search_name: Option<String>,
    max_web_search_uses: Option<u64>,
    body_timeout: std::time::Duration,
) -> Result<Value, ProxyError> {
    let collect = async move {
        let converted = create_anthropic_sse_stream_from_responses_with_web_search_options(
            stream,
            hosted_web_search_name,
            max_web_search_uses,
        );
        tokio::pin!(converted);

        let mut body = Vec::new();
        while let Some(chunk) = converted.next().await {
            let chunk = chunk.map_err(|error| {
                ProxyError::ForwardFailed(format!(
                    "Failed to transform upstream Responses SSE: {error}"
                ))
            })?;
            if body.len().saturating_add(chunk.len()) > super::hyper_client::MAX_RESPONSE_BODY_BYTES
            {
                return Err(ProxyError::ResponseBodyTooLarge(
                    body.len().saturating_add(chunk.len()),
                ));
            }
            body.extend_from_slice(&chunk);
        }
        String::from_utf8(body).map_err(|error| {
            ProxyError::TransformError(format!(
                "Transformed Anthropic SSE was not valid UTF-8: {error}"
            ))
        })
    };

    let body = if body_timeout.is_zero() {
        collect.await?
    } else {
        tokio::time::timeout(body_timeout, collect)
            .await
            .map_err(|_| {
                ProxyError::Timeout(format!(
                    "响应体读取超时: {}s（上游发完响应头后 body 未到达）",
                    body_timeout.as_secs()
                ))
            })??
    };

    transform_codex_anthropic::anthropic_sse_to_message_value(&body)
}

/// 把 OpenAI Responses SSE 流聚合成一个完整的 Responses JSON 对象，供下游转成 Anthropic
/// 非流响应。用于上游把 `stream:false` 强制升级为 SSE 的场景。
///
/// 复用 `proxy::sse` 的 `SseBlocks`/`strip_sse_field`：`SseBlocks` 同时支持
/// `\n\n` 与 `\r\n\r\n` 两种分隔符，`strip_sse_field` 兼容带/不带空格的字段写法。
fn responses_sse_to_response_value(body: &str) -> Result<Value, ProxyError> {
    let mut sse_blocks = SseBlocks::new(body.trim_start_matches('\u{feff}'));
    let mut completed_response: Option<Value> = None;
    let mut output_items = Vec::new();

    // strict=false 用于残余尾块：截断的半截 JSON 忽略而非报错，避免破坏
    // 已聚合好的完整响应（codex_oauth 聚合路径也复用本函数）
    let mut process_block = |block: &str, strict: bool| -> Result<(), ProxyError> {
        // 残余尾块（strict=false）在已拿到 completed 后整体跳过——codex_oauth 聚合
        // 路径也复用本函数，已完成后再执行残余里的完整 response.failed/杂事件会把
        // 成功响应翻成 422（C8）。
        if !strict && completed_response.is_some() {
            return Ok(());
        }
        let mut event_name = "";
        let mut data_lines: Vec<&str> = Vec::new();

        for line in block.lines() {
            let line = line.trim_start();
            if let Some(evt) = strip_sse_field(line, "event") {
                event_name = evt.trim();
            } else if let Some(d) = strip_sse_field(line, "data") {
                data_lines.push(d);
            }
        }

        if data_lines.is_empty() {
            return Ok(());
        }

        let data_str = data_lines.join("\n");
        if data_str.trim() == "[DONE]" {
            return Ok(());
        }

        let data: Value = match serde_json::from_str(&data_str) {
            Ok(v) => v,
            Err(_) if !strict => return Ok(()),
            Err(e) => {
                return Err(ProxyError::TransformError(format!(
                    "Failed to parse upstream SSE event: {e}"
                )))
            }
        };

        // Compatible gateways may identify events only through the JSON payload.
        let event_name = if event_name.is_empty() {
            data.get("type").and_then(Value::as_str).unwrap_or("")
        } else {
            event_name
        };

        match event_name {
            "response.output_item.done" => {
                if let Some(item) = data.get("item") {
                    const MAX_OUTPUT_ITEMS: usize = 100_000;
                    if output_items.len() >= MAX_OUTPUT_ITEMS {
                        return Err(ProxyError::TransformError(
                            "Responses SSE aggregation exceeded output item budget".to_string(),
                        ));
                    }
                    output_items.push(item.clone());
                }
            }
            "response.completed" | "response.incomplete" => {
                completed_response = Some(data.get("response").cloned().unwrap_or(data));
            }
            "response.failed" => {
                let message = data
                    .pointer("/response/error/message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("response.failed event received");
                return Err(ProxyError::TransformError(message.to_string()));
            }
            _ => {}
        }
        Ok(())
    };

    for block in sse_blocks.by_ref() {
        process_block(block, true)?;
    }
    // 最后一个事件后可能没有空行分隔（错标 SSE 兜底/非规范上游常见）：
    // 残余 buffer 当最后一块处理，否则尾部的 response.completed 会被丢掉。
    // 已完成时的跳过判定在闭包内（C8）。
    process_block(sse_blocks.remainder(), false)?;

    let mut response = completed_response.ok_or_else(|| {
        ProxyError::TransformError(
            "No response.completed or response.incomplete event in upstream SSE".to_string(),
        )
    })?;

    if !output_items.is_empty() {
        if let Some(obj) = response.as_object_mut() {
            obj.insert("output".to_string(), Value::Array(output_items));
        } else {
            return Err(ProxyError::TransformError(
                "Terminal Responses SSE payload is not an object".to_string(),
            ));
        }
    }

    Ok(response)
}

/// 判断响应体是否"看起来像" SSE 文本（#2234 兜底嗅探）。
///
/// 仅在 JSON 解析已失败后调用：合法 JSON 不可能以这些前缀开头，误判面为零。
/// 覆盖 SSE 规范的全部四种字段行；包含 ":" 是因为 OpenRouter 等会在流前发
/// `: PROCESSING` 注释行。
fn body_looks_like_sse(body: &str) -> bool {
    let trimmed = body.trim_start_matches('\u{feff}').trim_start();
    ["data:", "event:", "id:", "retry:", ":"]
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}

/// 构造带现场诊断的上游解析错误：只附结构化分类与元数据，
/// 避免响应正文经错误链间接进入持久化日志。
fn upstream_body_parse_error(
    prefix: &str,
    err: &serde_json::Error,
    headers: &axum::http::HeaderMap,
    body: &str,
) -> ProxyError {
    ProxyError::TransformError(format!(
        "{prefix}: {err} {}",
        body_diagnostics_suffix(headers, body)
    ))
}

/// SSE 聚合兜底失败时，给聚合器内部错误附加同款现场诊断，
/// 使命中 #2234 嗅探臂的客户端也拿到根因线索，
/// 而非仅 "No chat completion choices in upstream SSE" 这类无 header/body 的裸消息。
fn aggregate_fallback_error(
    err: ProxyError,
    headers: &axum::http::HeaderMap,
    body: &str,
) -> ProxyError {
    let base = match &err {
        ProxyError::TransformError(m) => m.clone(),
        other => other.to_string(),
    };
    ProxyError::TransformError(format!("{base} {}", body_diagnostics_suffix(headers, body)))
}

/// 将正文归入有限类别，保留 HTML/SSE/乱码等关键线索而不记录正文。
fn classify_body_for_diagnostics(body: &str) -> &'static str {
    let trimmed = body.trim_start_matches('\u{feff}').trim_start();
    if trimmed.is_empty() {
        return "empty";
    }
    if body_looks_like_sse(trimmed) {
        return "sse";
    }

    // 分类只检查前 4 KiB，避免为了诊断再次线性扫描异常返回的超大正文。
    let sample = trimmed.chars().take(4096).collect::<String>();
    let prefix = sample
        .chars()
        .take(256)
        .collect::<String>()
        .to_ascii_lowercase();
    if ["<!doctype html", "<html", "<head", "<body"]
        .iter()
        .any(|marker| prefix.starts_with(marker))
    {
        return "html";
    }
    if sample.contains('\u{fffd}')
        || sample
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return "binary-or-encoded";
    }
    if prefix.starts_with('{') || prefix.starts_with('[') {
        return "json-like";
    }
    "text"
}

/// 现场诊断后缀：content-type、content-encoding、body 长度与安全分类，不含正文。
fn body_diagnostics_suffix(headers: &axum::http::HeaderMap, body: &str) -> String {
    let header_str = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("<none>")
    };
    format!(
        "(content-type: {}; content-encoding: {}; body-bytes: {}; body-kind: {}; content omitted)",
        header_str("content-type"),
        header_str("content-encoding"),
        body.len(),
        classify_body_for_diagnostics(body),
    )
}

/// 解析单个 SSE 块的 event 名与 data 负载（多行 data 按规范以 \n 连接）。
/// 行首允许前导空白后再匹配字段名——与 body_looks_like_sse 的 trim 宽容度对齐，
/// 否则缩进的 `  data:` 行被嗅探接受却在此静默丢失（C4）。返回 None 表示无 data 行。
fn sse_block_parts(block: &str) -> Option<(String, String)> {
    let mut event_name = String::new();
    let mut data_lines: Vec<&str> = Vec::new();
    for line in block.lines() {
        let line = line.trim_start();
        if let Some(evt) = strip_sse_field(line, "event") {
            event_name = evt.trim().to_string();
        } else if let Some(d) = strip_sse_field(line, "data") {
            data_lines.push(d);
        }
    }
    (!data_lines.is_empty()).then(|| (event_name, data_lines.join("\n")))
}

/// 把 Chat Completions 流式 SSE 聚合为单个 chat.completion JSON（#2234 兜底）。
///
/// 专供非流式分支使用：上游对 stream:false 返回了 SSE 体但 Content-Type 没标
/// text/event-stream，header 检查（is_sse）失效。聚合后喂给既有非流转换器
/// （Claude 侧 openai_to_anthropic、Codex 侧 chat_completion_to_response_with_context），
/// 客户端拿到的仍是合法 JSON，非流语义不变。
/// 增量合并语义与 providers/streaming.rs 对齐：tool_calls 按 delta.index 定位，
/// id/name 出现即覆盖、arguments 字符串拼接；reasoning 各形态（reasoning_content /
/// reasoning / reasoning_details）经 codex_chat_common 公共提取器并入同一累加器；
/// finish_reason 首个非 null 即锁定（kimi-k2.6 会在 tool_use 后再发带
/// finish_reason 的尾块，见 streaming.rs）。
fn chat_sse_to_response_value(body: &str) -> Result<Value, ProxyError> {
    // 剥 BOM：嗅探器接受 BOM 开头，但 strip_sse_field 按行首精确匹配，
    // 不剥会让首个 data 行静默丢失
    let mut sse_blocks = SseBlocks::new(body.trim_start_matches('\u{feff}'));

    let mut id = Value::Null;
    let mut created = Value::Null;
    let mut model = Value::Null;
    let mut content = String::new();
    let mut reasoning_content = String::new();
    // tool_calls 以 BTreeMap 按 index 聚合：上游可控的 index（u64）不会 densify
    // 数组——旧的 `while len() <= index { push }` 写法遇到 index=4e9 会 OOM 整个
    // 进程（C1）。BTreeMap 既免去无界分配，又天然保持 index 有序输出。
    let mut tool_calls: std::collections::BTreeMap<usize, Value> =
        std::collections::BTreeMap::new();
    let mut finish_reason = Value::Null;
    let mut usage = Value::Null;
    let mut saw_choice = false;
    let mut saw_done = false;

    // strict=false 用于残余尾块：截断的半截 JSON 忽略而非报错，与
    // responses_sse_to_response_value 的残余处理对称（C2），否则一个被掐断的
    // 尾块会把已聚合完整的响应误杀成 422。
    let mut process_event =
        |event_name: &str, data_str: &str, strict: bool| -> Result<(), ProxyError> {
            let trimmed = data_str.trim();
            if trimmed == "[DONE]" {
                saw_done = true;
                return Ok(());
            }
            if trimmed.is_empty() {
                return Ok(());
            }
            let chunk: Value = match serde_json::from_str(data_str) {
                Ok(v) => v,
                Err(_) if !strict => return Ok(()),
                Err(e) => {
                    return Err(ProxyError::TransformError(format!(
                        "Failed to parse upstream SSE chunk: {e}"
                    )))
                }
            };

            // `event: error` 事件：错误由事件名标记，data 体未必有 error 键（直接是
            // 错误对象）。即便此前已聚合完整 choice 也要据此判失败，否则会把网关的
            // 配额/限流错误伪装成成功（C18）。
            if event_name.eq_ignore_ascii_case("error") {
                let message = chunk
                    .get("error")
                    .and_then(error_event_message)
                    .or_else(|| error_event_message(&chunk))
                    .unwrap_or_else(|| "upstream error event in SSE stream".to_string());
                return Err(ProxyError::TransformError(message));
            }
            // 网关把错误作为普通 data chunk 下发（{"error":{...}}）：仅在 error 含
            // 可报告消息时判失败。空对象 / 空消息 / null / false 等占位形状（部分
            // OpenAI 兼容网关每 chunk 都带）不能据此误杀成功流（C12）。
            if let Some(message) = chunk
                .get("error")
                .filter(|e| !e.is_null())
                .and_then(error_event_message)
            {
                return Err(ProxyError::TransformError(message));
            }

            // 首个"有意义"的值锁定 envelope。Azure 的 content-filter 前置块带
            // ""/0 占位（streaming.rs 有同款空串守卫），不能让占位值冻结字段
            for (slot, key) in [
                (&mut id, "id"),
                (&mut created, "created"),
                (&mut model, "model"),
            ] {
                if slot.is_null() {
                    if let Some(v) = chunk.get(key).filter(|v| envelope_value_meaningful(v)) {
                        *slot = v.clone();
                    }
                }
            }
            // OpenAI 语义：usage 只在最终 chunk 非 null
            if let Some(u) = chunk.get("usage").filter(|u| !u.is_null()) {
                usage = u.clone();
            }

            // 代理上下文只存在单选择（n=1），仅聚合 index==0 的 choice
            let Some(choice) = chunk
                .get("choices")
                .and_then(|c| c.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|ch| ch.get("index").and_then(|i| i.as_u64()).unwrap_or(0) == 0)
                })
            else {
                return Ok(());
            };

            // "见过响应"的证据必须是 choice payload：metadata/usage-only chunk +
            // [DONE] 的流（全程无 choice）若也算数，会绕过下方两道守卫、
            // 包装出空内容假成功
            saw_choice = true;

            // finish_reason 首个非 null 即锁定（对齐 streaming.rs 的 first-wins：
            // 多 finish_reason 上游的尾块 "stop" 不能覆盖先到的 "tool_calls"）
            if finish_reason.is_null() {
                if let Some(fr) = choice
                    .get("finish_reason")
                    .filter(|value| value.as_str().is_some_and(|reason| !reason.is_empty()))
                {
                    finish_reason = fr.clone();
                }
            }
            // payload 选择：正常增量走 delta；但假流式中转会把完整 chat.completion
            // 包成单事件（message 而非 delta），有的还附带空 delta:{}。delta 为空对象
            // 且存在 message 时改用 message 快照（覆盖此前累计的增量，防混合形态双计），
            // 否则内容被静默丢弃、完成性守卫又被其 finish_reason 击穿 → 空内容假成功（C3）。
            let delta_nonempty = choice
                .get("delta")
                .and_then(|d| d.as_object())
                .is_some_and(|o| !o.is_empty());
            let (payload, is_full_message) = if delta_nonempty {
                (choice.get("delta").unwrap(), false)
            } else if let Some(message) = choice.get("message") {
                (message, true)
            } else if let Some(delta) = choice.get("delta") {
                // 空 delta 且无 message：正常的纯 finish_reason 收尾块
                (delta, false)
            } else {
                return Ok(());
            };
            if is_full_message {
                content.clear();
                reasoning_content.clear();
                tool_calls.clear();
            }
            match payload.get("content") {
                Some(Value::String(text)) => content.push_str(text),
                Some(Value::Array(parts)) => {
                    for part in parts {
                        if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                            content.push_str(text);
                        } else if let Some(refusal) = part.get("refusal").and_then(|r| r.as_str()) {
                            content.push_str(refusal);
                        }
                    }
                }
                _ => {}
            }
            // refusal：OpenAI 官方拒绝形态（delta.refusal / message.refusal 字符串）。
            // 两个下游转换器都把 refusal 当可见内容，漏读会让拒绝响应变空消息假成功（C15）。
            if let Some(refusal) = payload.get("refusal").and_then(|r| r.as_str()) {
                content.push_str(refusal);
            }
            // reasoning 字段穷举提取直接复用 codex_chat_common（reasoning_content >
            // reasoning 字符串/对象 > reasoning_details），避免第三份手写实现漏档：
            // MiMo/OpenRouter 等只发 reasoning_details 的 provider 否则会丢思考内容
            if let Some(text) = extract_reasoning_field_text(payload) {
                reasoning_content.push_str(&text);
            }
            if let Some(deltas) = payload.get("tool_calls").and_then(|t| t.as_array()) {
                for (pos, tc) in deltas.iter().enumerate() {
                    merge_tool_call_delta(&mut tool_calls, tc, pos);
                }
            } else if let Some(fc) = payload.get("function_call").filter(|v| !v.is_null()) {
                // legacy function_call（2023 弃用但仍有中转回传）→ 当单个 tool_call。
                // 两个下游转换器都支持 function_call，漏读会让 finish_reason
                // "function_call"→stop_reason "tool_use" 却零工具块、卡死 agent 循环（C17）。
                let synthetic = json!({
                    "index": 0,
                    "id": fc.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                    "type": "function",
                    "function": fc,
                });
                merge_tool_call_delta(&mut tool_calls, &synthetic, 0);
            }
            Ok(())
        };

    for block in sse_blocks.by_ref() {
        if let Some((event, data)) = sse_block_parts(block) {
            process_event(&event, &data, true)?;
        }
    }
    // 最后一个事件后可能没有空行分隔（半截流/非规范上游）：残余 buffer 当最后一块
    // 处理，strict=false 容忍被掐断的尾块（C2）。
    if let Some((event, data)) = sse_block_parts(sse_blocks.remainder()) {
        process_event(&event, &data, false)?;
    }

    if !saw_choice {
        return Err(ProxyError::TransformError(
            "No chat completion choices in upstream SSE".to_string(),
        ));
    }
    // 完成性守卫：close-delimited 响应的中途截断在字节层不可检测，缺少
    // finish_reason 与 [DONE] 两个完成证据时按截断处理，避免把半截内容
    // 包装成"看起来成功"的响应静默返回（比 422 更难诊断的失败形态）。
    if finish_reason.is_null() && !saw_done {
        return Err(ProxyError::TransformError(
            "Upstream SSE stream appears truncated (no finish_reason or [DONE] marker)".to_string(),
        ));
    }

    // tool_calls 终结化：全空壳（index 空洞或未收到任何字段）直接丢弃（避免幽灵
    // tool_use）；缺 id/name 的按原始 index 回填合成值（对齐 streaming.rs 的
    // tool_call_{idx}/unknown_tool）——空 id 会破坏 Claude 的 tool_use_id ↔
    // tool_result 回程
    let tool_calls: Vec<Value> = tool_calls
        .into_iter()
        .filter(|(_, tc)| {
            tc["id"].as_str().is_some_and(|s| !s.is_empty())
                || tc["function"]["name"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
                || tc["function"]["arguments"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
        })
        .map(|(index, mut tc)| {
            if tc["id"].as_str().is_none_or(str::is_empty) {
                tc["id"] = json!(format!("tool_call_{index}"));
            }
            if tc["function"]["name"].as_str().is_none_or(str::is_empty) {
                tc["function"]["name"] = json!("unknown_tool");
            }
            tc
        })
        .collect();

    let mut message = serde_json::Map::new();
    message.insert("role".to_string(), json!("assistant"));
    message.insert("content".to_string(), json!(content));
    if !reasoning_content.is_empty() {
        message.insert("reasoning_content".to_string(), json!(reasoning_content));
    }
    if !tool_calls.is_empty() {
        message.insert("tool_calls".to_string(), Value::Array(tool_calls));
    }

    // 上游未回传有效 id 时合成 UUID：留 null/"" 会让下游 dedup_request_id 退化为
    // 常量 "session:" 全局碰撞，INSERT OR REPLACE 静默覆盖前序 usage 行、少计成本（C9）。
    let id = if envelope_value_meaningful(&id) {
        id
    } else {
        json!(uuid::Uuid::new_v4().to_string())
    };

    let mut response = json!({
        "id": id,
        "object": "chat.completion",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason,
        }],
    });
    if !usage.is_null() {
        response["usage"] = usage;
    }
    Ok(response)
}

/// envelope 字段是否"有意义"：过滤 null、空串与数值 0（含浮点 0.0——Azure
/// content-filter 前置块的占位值），避免占位值抢先冻结 id/model/created。
fn envelope_value_meaningful(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    }
}

/// 合并单条 tool_calls 增量到按 index 聚合的 BTreeMap：OpenAI 流式把 id/name 放
/// 首个增量、arguments 分片下发，按 delta.index 定位目标；缺 index 时退到所在数组
/// 中的位置（message 形态的完整 tool_calls 常不带 index，按 0 会互相覆盖）。
fn merge_tool_call_delta(
    tool_calls: &mut std::collections::BTreeMap<usize, Value>,
    delta: &Value,
    fallback_index: usize,
) {
    let index = delta
        .get("index")
        .and_then(|i| i.as_u64())
        .map(|i| i as usize)
        .unwrap_or(fallback_index);
    let target = tool_calls.entry(index).or_insert_with(|| {
        json!({
            "id": "",
            "type": "function",
            "function": {"name": "", "arguments": ""}
        })
    });
    if let Some(v) = delta
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        target["id"] = json!(v);
    }
    if let Some(func) = delta.get("function") {
        if let Some(name) = func
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            target["function"]["name"] = json!(name);
        }
        // arguments：string 直接拼接；object/array 序列化后拼接——非流 message
        // 快照常把 arguments 作对象回传（OpenAI 兼容偏差），只认 string 会丢参数
        // 致工具空输入执行（C16）
        match func.get("arguments") {
            Some(Value::String(args)) => {
                if let Some(existing) = target["function"]["arguments"].as_str() {
                    target["function"]["arguments"] = json!(format!("{existing}{args}"));
                }
            }
            Some(v @ (Value::Object(_) | Value::Array(_))) => {
                let serialized = serde_json::to_string(v).unwrap_or_default();
                if let Some(existing) = target["function"]["arguments"].as_str() {
                    target["function"]["arguments"] = json!(format!("{existing}{serialized}"));
                }
            }
            _ => {}
        }
    }
}

// ============================================================================
// 使用量记录（保留用于 Claude 转换逻辑）
// ============================================================================

async fn log_forward_error(
    state: &ProxyState,
    ctx: &RequestContext,
    is_streaming: bool,
    error: &ProxyError,
) {
    use super::usage::logger::UsageLogger;
    if !usage_logging_enabled(state) {
        return;
    }

    let status_code = map_proxy_error_to_status(error);
    let error_message = ctx.trace.diagnostic(&get_error_message(error));
    let request_id = uuid::Uuid::new_v4().to_string();

    // #7818：错误行的写入同样要拿 Database 的阻塞锁并做磁盘 IO，
    // 移到阻塞线程池执行，避免卡住 tokio worker。
    let db = state.db.clone();
    let provider_id = ctx.provider.id.clone();
    let app_type = ctx.app_type_str.to_string();
    let request_model = ctx.request_model.clone();
    // 记实际发往上游的模型名（与成功行同口径），映射前就失败的回落到请求名。
    let model = ctx
        .outbound_model
        .clone()
        .unwrap_or_else(|| request_model.clone());
    let session_id = ctx.usage_session_id();
    let trace = ctx.trace.clone();
    let latency_ms = ctx.latency_ms();
    let trace_request_id = request_id.clone();
    let write = tokio::task::spawn_blocking(move || {
        UsageLogger::new(&db).log_error_with_context(
            request_id,
            provider_id,
            app_type,
            model,
            request_model,
            status_code,
            error_message,
            latency_ms,
            is_streaming,
            session_id,
            None,
        )
    });
    if let Err(e) = write.await.unwrap_or_else(|e| {
        Err(crate::error::AppError::Database(format!(
            "usage 记录任务失败: {e}"
        )))
    }) {
        log::warn!("记录失败请求日志失败: {e}");
    }
    let http_status = match error {
        ProxyError::UpstreamError { status, .. } => Some(*status),
        _ => None,
    };
    trace.bind(trace_request_id, status_code, http_status).await;
}

/// 记录请求使用量
///
/// `outbound_model` 是「按请求计价」模式的锚点：实际发往上游的模型
/// （路由接管映射后的真值，无映射时等于 request_model）。
#[allow(clippy::too_many_arguments)]
async fn log_usage(
    trace: Option<Arc<super::request_trace::RequestTrace>>,
    state: &ProxyState,
    provider_id: &str,
    fast: bool,
    app_type: &str,
    model: &str,
    request_model: &str,
    outbound_model: &str,
    usage: TokenUsage,
    latency_ms: u64,
    first_token_ms: Option<u64>,
    is_streaming: bool,
    status_code: u16,
    session_id: Option<String>,
) {
    if !usage_logging_enabled(state) {
        if let Some(trace) = trace {
            trace.finish_attempt_with_status(status_code).await;
        }
        return;
    }
    super::response_processor::log_usage_internal(
        trace,
        state,
        provider_id,
        fast,
        app_type,
        model,
        request_model,
        outbound_model,
        usage,
        latency_ms,
        first_token_ms,
        is_streaming,
        status_code,
        session_id,
    )
    .await;
}

#[cfg(test)]
mod tests {
    #[test]
    fn claude_response_transform_follows_the_resolved_format() {
        use super::claude_response_needs_transform;

        // gets an Anthropic response back and must pass through untouched.
        assert!(!claude_response_needs_transform(Some("anthropic"), true));
        assert!(claude_response_needs_transform(Some("openai_chat"), true));
        assert!(claude_response_needs_transform(
            Some("openai_responses"),
            false
        ));
        assert!(claude_response_needs_transform(None, true));
        assert!(!claude_response_needs_transform(None, false));
    }

    use super::{
        body_looks_like_sse, chat_sse_to_response_value, classify_body_for_diagnostics,
        codex_proxy_error_json, responses_sse_stream_to_anthropic_message,
        responses_sse_to_response_value, rewritten_sse_response_builder,
        should_use_claude_transform_streaming, transform, upstream_body_parse_error,
    };
    use crate::database::Database;
    use crate::proxy::ProxyError;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use bytes::Bytes;
    use http_body_util::BodyExt;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    /// 补发了压缩条目的 SSE 比上游声明的长：留着上游的 Content-Length，客户端读到那个
    /// 长度就停，补上的 compaction 条目和 response.completed 都收不到。
    #[test]
    fn rewritten_sse_responses_drop_stale_entity_headers() {
        use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
        let mut upstream = HeaderMap::new();
        for (name, value) in [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CONTENT_LENGTH, "421"),
            (header::CONNECTION, "keep-alive"),
        ] {
            upstream.insert(name, HeaderValue::from_static(value));
        }
        upstream.insert("x-request-id", HeaderValue::from_static("req_1"));

        let response = rewritten_sse_response_builder(StatusCode::OK, &upstream)
            .body(axum::body::Body::empty())
            .unwrap();
        let headers = response.headers();
        assert!(headers.get(header::CONTENT_LENGTH).is_none());
        assert!(headers.get(header::CONNECTION).is_none());
        assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
        assert_eq!(headers["x-request-id"], "req_1");
    }

    #[test]
    fn body_looks_like_sse_detects_unlabeled_sse_prefixes() {
        assert!(body_looks_like_sse("data: {\"id\":\"1\"}\n\n"));
        assert!(body_looks_like_sse("event: message\ndata: {}\n\n"));
        // SSE 规范的另两种字段行也可能打头
        assert!(body_looks_like_sse("id: 1\ndata: {}\n\n"));
        assert!(body_looks_like_sse("retry: 3000\ndata: {}\n\n"));
        // OpenRouter 会在流前发注释行
        assert!(body_looks_like_sse(
            ": OPENROUTER PROCESSING\n\ndata: {}\n\n"
        ));
        // BOM + 前导空白
        assert!(body_looks_like_sse("\u{feff}\n  data: {}\n\n"));
        // HTML 拦截页与普通文本不应误判为 SSE
        assert!(!body_looks_like_sse("<html><body>blocked</body></html>"));
        assert!(!body_looks_like_sse("Bad Gateway"));
        assert!(!body_looks_like_sse(""));
    }

    #[test]
    fn upstream_body_parse_error_carries_field_diagnostics() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("content-type", "text/html".parse().unwrap());
        headers.insert("content-encoding", "gzip".parse().unwrap());
        let parse_err = serde_json::from_str::<serde_json::Value>("<html>").unwrap_err();

        let err = upstream_body_parse_error(
            "Failed to parse upstream response",
            &parse_err,
            &headers,
            "<html>\nblocked</html>",
        );

        match err {
            ProxyError::TransformError(msg) => {
                assert!(msg.contains("content-type: text/html"), "{msg}");
                assert!(msg.contains("content-encoding: gzip"), "{msg}");
                assert!(msg.contains("body-bytes: 21"), "{msg}");
                assert!(msg.contains("body-kind: html"), "{msg}");
                assert!(!msg.contains("blocked"), "{msg}");
            }
            other => panic!("expected TransformError, got {other:?}"),
        }
    }

    #[test]
    fn upstream_body_parse_error_marks_missing_headers() {
        let headers = axum::http::HeaderMap::new();
        let parse_err = serde_json::from_str::<serde_json::Value>("data:").unwrap_err();

        let err = upstream_body_parse_error("x", &parse_err, &headers, "data: oops");

        match err {
            ProxyError::TransformError(msg) => {
                assert!(msg.contains("content-type: <none>"), "{msg}");
                assert!(msg.contains("content-encoding: <none>"), "{msg}");
                assert!(msg.contains("body-kind: sse"), "{msg}");
            }
            other => panic!("expected TransformError, got {other:?}"),
        }
    }

    #[test]
    fn body_diagnostics_classifies_without_exposing_content() {
        assert_eq!(classify_body_for_diagnostics(""), "empty");
        assert_eq!(classify_body_for_diagnostics("  <HTML>blocked"), "html");
        assert_eq!(classify_body_for_diagnostics("data: {}\n\n"), "sse");
        assert_eq!(classify_body_for_diagnostics("{\"ok\":true}"), "json-like");
        assert_eq!(
            classify_body_for_diagnostics("decoded\u{fffd}payload"),
            "binary-or-encoded"
        );
        assert_eq!(classify_body_for_diagnostics("Bad Gateway"), "text");
    }

    #[test]
    fn chat_sse_to_response_value_collects_reasoning_alias() {
        // OpenRouter/Kimi 用 reasoning（字符串），部分网关用对象形态
        let sse = "data: {\"id\":\"c1\",\"model\":\"kimi-k2.6\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"think\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":{\"content\":\"ing\"},\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(
            response["choices"][0]["message"]["reasoning_content"],
            "thinking"
        );
        assert_eq!(response["choices"][0]["message"]["content"], "ok");
    }

    #[test]
    fn chat_sse_to_response_value_collects_reasoning_details() {
        // MiMo/OpenRouter 等只发 reasoning_details（数组形态）的 provider，
        // 经公共提取器兜底，不能丢思考内容
        let sse = "data: {\"id\":\"c1\",\"model\":\"mimo\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_details\":[{\"type\":\"reasoning.text\",\"text\":\"think\"}]},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_details\":[{\"type\":\"reasoning.text\",\"text\":\"ing\"}],\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(
            response["choices"][0]["message"]["reasoning_content"],
            "thinking"
        );
        assert_eq!(response["choices"][0]["message"]["content"], "ok");
    }

    #[test]
    fn responses_sse_to_response_value_handles_missing_trailing_blank_line() {
        // 错标 SSE 兜底/非规范上游：最后的 response.completed 后没有空行分隔
        let sse = "event: response.completed\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_tail\",\"status\":\"completed\",\"model\":\"gpt-5.4\",\"output\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n";

        let response = responses_sse_to_response_value(sse).unwrap();

        assert_eq!(response["id"], "resp_tail");
    }

    #[test]
    fn responses_sse_to_response_value_ignores_truncated_trailing_block() {
        // 截断的残余尾块不能破坏已聚合好的完整响应（codex_oauth 路径复用本函数）
        let sse = "event: response.completed\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_ok\",\"status\":\"completed\",\"model\":\"gpt-5.4\",\"output\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\
\n\
event: response.extra\n\
data: {\"type\":\"resp";

        let response = responses_sse_to_response_value(sse).unwrap();

        assert_eq!(response["id"], "resp_ok");
    }

    #[test]
    fn chat_sse_to_response_value_skips_azure_placeholder_envelope() {
        // Azure content-filter 前置块带 ""/0 占位，不能冻结 envelope 字段
        let sse = "data: {\"id\":\"\",\"model\":\"\",\"created\":0,\"object\":\"\",\"choices\":[],\"prompt_filter_results\":[]}\n\n\
data: {\"id\":\"chatcmpl-real\",\"model\":\"gpt-5.4\",\"created\":42,\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["id"], "chatcmpl-real");
        assert_eq!(response["model"], "gpt-5.4");
        assert_eq!(response["created"], 42);
    }

    #[test]
    fn chat_sse_to_response_value_tolerates_null_error_field() {
        // one-api 系网关每个 chunk 都带 "error": null，不能误判为上游错误
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"error\":null,\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["choices"][0]["message"]["content"], "hi");
    }

    #[test]
    fn chat_sse_to_response_value_first_finish_reason_wins() {
        // kimi-k2.6 等会在 tool_use 后再发带 finish_reason 的尾块，
        // 尾块 "stop" 不能覆盖先到的 "tool_calls"（对齐 streaming.rs first-wins）
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"f\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["choices"][0]["finish_reason"], "tool_calls");
    }

    #[test]
    fn chat_sse_to_response_value_empty_finish_is_not_completion() {
        let partial = "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"\"}]}\n\n";
        assert!(chat_sse_to_response_value(partial).is_err());
        let complete = format!("{partial}data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\n");
        assert_eq!(
            chat_sse_to_response_value(&complete).unwrap()["choices"][0]["finish_reason"],
            "tool_calls"
        );
    }

    #[test]
    fn chat_sse_to_response_value_unwraps_message_shaped_fake_stream() {
        // 假流式中转把完整 chat.completion 包成单个 SSE 事件（message 而非 delta）
        let sse = "data: {\"id\":\"c1\",\"object\":\"chat.completion\",\"model\":\"m\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":\"full answer\"},\"finish_reason\":\"stop\"}]}\n\n\
data: [DONE]\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["choices"][0]["message"]["content"], "full answer");
        assert_eq!(response["choices"][0]["finish_reason"], "stop");
    }

    #[test]
    fn chat_sse_to_response_value_message_snapshot_overrides_deltas() {
        // 混合形态：先发增量再发完整 message 快照时，快照覆盖增量（防双计）
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"par\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":\"full\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["choices"][0]["message"]["content"], "full");
    }

    #[test]
    fn chat_sse_to_response_value_backfills_sparse_tool_call_ids() {
        // index 空洞的空壳被丢弃；缺 id 的按原始 index 回填 tool_call_{idx}
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"name\":\"f2\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        let tool_calls = response["choices"][0]["message"]["tool_calls"]
            .as_array()
            .unwrap();
        assert_eq!(tool_calls.len(), 1, "index 0 的空壳应被丢弃");
        assert_eq!(tool_calls[0]["id"], "tool_call_1");
        assert_eq!(tool_calls[0]["function"]["name"], "f2");
    }

    #[test]
    fn chat_sse_to_response_value_strips_bom_before_parsing() {
        // 嗅探器接受 BOM，块解析也必须剥掉它，否则首个 data 行静默丢失
        let sse = "\u{feff}data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["choices"][0]["message"]["content"], "hi");
    }

    #[test]
    fn chat_sse_to_response_value_aggregates_text_finish_reason_and_usage() {
        let sse = "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hel\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2,\"total_tokens\":12}}\n\n\
data: [DONE]\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["id"], "chatcmpl-1");
        assert_eq!(response["object"], "chat.completion");
        assert_eq!(response["model"], "gpt-5.4");
        assert_eq!(response["choices"][0]["message"]["role"], "assistant");
        assert_eq!(response["choices"][0]["message"]["content"], "Hello");
        assert_eq!(response["choices"][0]["finish_reason"], "stop");
        assert_eq!(response["usage"]["prompt_tokens"], 10);
    }

    #[test]
    fn chat_sse_to_response_value_merges_tool_call_argument_fragments() {
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\":\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"SF\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: [DONE]\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        let tool_call = &response["choices"][0]["message"]["tool_calls"][0];
        assert_eq!(tool_call["id"], "call_1");
        assert_eq!(tool_call["function"]["name"], "get_weather");
        assert_eq!(tool_call["function"]["arguments"], "{\"city\":\"SF\"}");
        assert_eq!(response["choices"][0]["finish_reason"], "tool_calls");
    }

    #[test]
    fn chat_sse_to_response_value_collects_reasoning_content() {
        let sse = "data: {\"id\":\"c1\",\"model\":\"deepseek-r2\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"think\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"ing\",\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(
            response["choices"][0]["message"]["reasoning_content"],
            "thinking"
        );
        assert_eq!(response["choices"][0]["message"]["content"], "ok");
    }

    #[test]
    fn chat_sse_to_response_value_handles_missing_trailing_blank_line() {
        // 非规范上游/半截流：最后一个事件后没有空行分隔
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["choices"][0]["message"]["content"], "hi");
    }

    #[test]
    fn chat_sse_to_response_value_handles_crlf_delimiters() {
        // 真实 HTTP SSE 按规范使用 \r\n\r\n 分隔事件
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\r\n\
\r\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\r\n\
\r\n\
data: [DONE]\r\n\
\r\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["choices"][0]["message"]["content"], "hi");
        assert_eq!(response["choices"][0]["finish_reason"], "stop");
    }

    #[test]
    fn chat_sse_to_response_value_propagates_upstream_error_event() {
        let sse = "data: {\"error\":{\"message\":\"rate limited by gateway\",\"code\":429}}\n\n";

        let err = chat_sse_to_response_value(sse).unwrap_err();
        match err {
            ProxyError::TransformError(msg) => assert!(msg.contains("rate limited by gateway")),
            other => panic!("expected TransformError, got {other:?}"),
        }
    }

    #[test]
    fn chat_sse_to_response_value_rejects_truncated_stream() {
        // 只有内容增量、无 finish_reason 也无 [DONE]：close-delimited 截断不可
        // 在字节层检测，必须按截断报错而非静默返回半截内容
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"par\"},\"finish_reason\":null}]}\n\n";

        let err = chat_sse_to_response_value(sse).unwrap_err();
        match err {
            ProxyError::TransformError(msg) => assert!(msg.contains("truncated")),
            other => panic!("expected TransformError, got {other:?}"),
        }
    }

    #[test]
    fn chat_sse_to_response_value_accepts_done_marker_without_finish_reason() {
        // 非规范上游可能不发 finish_reason 但正常收尾 [DONE]：视为完成
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n\
data: [DONE]\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();

        assert_eq!(response["choices"][0]["message"]["content"], "hi");
        assert_eq!(
            response["choices"][0]["finish_reason"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn chat_sse_to_response_value_rejects_stream_without_chunks() {
        let err = chat_sse_to_response_value(": keepalive\n\ndata: [DONE]\n\n").unwrap_err();
        match err {
            ProxyError::TransformError(msg) => {
                assert!(msg.contains("No chat completion choices"))
            }
            other => panic!("expected TransformError, got {other:?}"),
        }
    }

    #[test]
    fn chat_sse_to_response_value_rejects_choiceless_stream_despite_done() {
        // metadata/usage-only chunk + [DONE]、全程无 choice payload：
        // 不能凭 [DONE] 包装成空内容假成功（saw_choice 必须以 choice 为证据）
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":0,\"total_tokens\":1}}\n\n\
data: [DONE]\n\n";

        let err = chat_sse_to_response_value(sse).unwrap_err();
        match err {
            ProxyError::TransformError(msg) => {
                assert!(msg.contains("No chat completion choices"), "{msg}")
            }
            other => panic!("expected TransformError, got {other:?}"),
        }
    }

    #[test]
    fn chat_sse_to_response_value_huge_tool_call_index_does_not_oom() {
        // C1：上游可控的巨大 index 不得 densify 数组（旧实现会 OOM 整个进程）；
        // BTreeMap 只占一个槽，且原始 index 用于回填合成 id
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":4000000000,\"function\":{\"name\":\"f\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        let tool_calls = response["choices"][0]["message"]["tool_calls"]
            .as_array()
            .unwrap();
        assert_eq!(tool_calls.len(), 1);
        assert_eq!(tool_calls[0]["id"], "tool_call_4000000000");
        assert_eq!(tool_calls[0]["function"]["name"], "f");
    }

    #[test]
    fn chat_sse_to_response_value_empty_delta_falls_back_to_message_snapshot() {
        // C3：同一 choice 同时带空 delta:{} 与完整 message 快照——不能因 delta 键
        // 存在就短路到空 delta、丢掉 message 内容（finish_reason 还会击穿守卫）
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"message\":{\"role\":\"assistant\",\"content\":\"full answer\"},\"finish_reason\":\"stop\"}]}\n\n\
data: [DONE]\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        assert_eq!(response["choices"][0]["message"]["content"], "full answer");
        assert_eq!(response["choices"][0]["finish_reason"], "stop");
    }

    #[test]
    fn chat_sse_to_response_value_empty_delta_scaffold_does_not_wipe_real_content() {
        // C3 反向陷阱：每个 chunk 都带真内容 delta + 空 message 壳时，不能让空
        // message 触发 clear 抹掉累计内容（delta 非空则优先 delta，不走快照覆盖）
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"message\":{},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\" there\"},\"message\":{},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        assert_eq!(response["choices"][0]["message"]["content"], "hi there");
    }

    #[test]
    fn chat_sse_to_response_value_object_form_tool_arguments_preserved() {
        // C16：message 快照里 arguments 作对象回传时序列化保留，不能丢成空输入
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"tool_calls\":[{\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":{\"city\":\"SF\"}}}]},\"finish_reason\":\"tool_calls\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        let args = response["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(args).unwrap();
        assert_eq!(parsed["city"], "SF");
    }

    #[test]
    fn chat_sse_to_response_value_collects_refusal() {
        // C15：delta.refusal 字符串并入可见内容，避免拒绝响应变空消息假成功
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"refusal\":\"I can't help with that.\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        assert_eq!(
            response["choices"][0]["message"]["content"],
            "I can't help with that."
        );
    }

    #[test]
    fn chat_sse_to_response_value_maps_legacy_function_call() {
        // C17：legacy function_call → 单个 tool_call，避免 finish_reason
        // function_call 映射成 tool_use 却零工具块卡死 agent
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":null,\"function_call\":{\"name\":\"get_weather\",\"arguments\":\"{\\\"city\\\":\\\"SF\\\"}\"}},\"finish_reason\":\"function_call\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        let tc = &response["choices"][0]["message"]["tool_calls"][0];
        assert_eq!(tc["function"]["name"], "get_weather");
        assert_eq!(tc["function"]["arguments"], "{\"city\":\"SF\"}");
    }

    #[test]
    fn chat_sse_to_response_value_event_error_fails_even_after_complete_choice() {
        // C18：event:error（data 无 error 键）即便跟在完整 choice 后也判失败，
        // 不能伪装成成功
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"stop\"}]}\n\n\
event: error\n\
data: {\"message\":\"insufficient_user_quota\",\"code\":429}\n\n";

        let err = chat_sse_to_response_value(sse).unwrap_err();
        match err {
            ProxyError::TransformError(msg) => {
                assert!(msg.contains("insufficient_user_quota"), "{msg}")
            }
            other => panic!("expected TransformError, got {other:?}"),
        }
    }

    #[test]
    fn chat_sse_to_response_value_tolerates_empty_error_placeholder() {
        // C12：error 为空对象 / 空消息等占位形状不得误杀成功流
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"error\":{},\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        assert_eq!(response["choices"][0]["message"]["content"], "hi");
    }

    #[test]
    fn chat_sse_to_response_value_tolerates_truncated_residual_after_complete() {
        // C2：完整 finish_reason 块后尾块被掐断（半截 JSON），不能误杀已完整的聚合
        let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"usage\":{\"prompt_to";

        let response = chat_sse_to_response_value(sse).unwrap();
        assert_eq!(response["choices"][0]["message"]["content"], "hi");
    }

    #[test]
    fn chat_sse_to_response_value_float_zero_does_not_freeze_envelope() {
        // C14：浮点 0.0 占位的 created 不得冻结 envelope，真值应能覆盖
        let sse = "data: {\"id\":\"\",\"model\":\"\",\"created\":0.0,\"choices\":[]}\n\n\
data: {\"id\":\"chatcmpl-real\",\"model\":\"m\",\"created\":42,\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        assert_eq!(response["created"], 42);
        assert_eq!(response["id"], "chatcmpl-real");
    }

    #[test]
    fn chat_sse_to_response_value_synthesizes_id_when_absent() {
        // C9：上游无 id 时合成非空唯一 id，避免下游 dedup 退化成常量碰撞覆盖
        let sse = "data: {\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

        let r1 = chat_sse_to_response_value(sse).unwrap();
        let r2 = chat_sse_to_response_value(sse).unwrap();
        let id1 = r1["id"].as_str().unwrap();
        let id2 = r2["id"].as_str().unwrap();
        assert!(!id1.is_empty());
        assert_ne!(id1, id2, "两次无 id 聚合应产出不同 id 以避免 dedup 碰撞");
    }

    #[test]
    fn chat_sse_to_response_value_accepts_indented_data_lines() {
        // C4：行首缩进的 data 行（嗅探器宽容接受）也应能被聚合，不静默丢失
        let sse = "  data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

        let response = chat_sse_to_response_value(sse).unwrap();
        assert_eq!(response["choices"][0]["message"]["content"], "hi");
    }

    #[test]
    fn responses_sse_completed_then_trailing_failed_keeps_success() {
        // C8：已拿到 response.completed 后，残余里的完整 response.failed 不得翻车
        // （codex_oauth 聚合路径复用本函数，此前该尾块被忽略=成功）
        let sse = "event: response.completed\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_ok\",\"status\":\"completed\",\"model\":\"gpt-5.4\",\"output\":[]}}\n\n\
event: response.failed\n\
data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"boom\"}}}\n";

        let response = responses_sse_to_response_value(sse).unwrap();
        assert_eq!(response["id"], "resp_ok");
    }

    #[test]
    fn aggregated_chat_sse_round_trips_through_openai_to_anthropic() {
        // 全链路：错标 Content-Type 的 SSE 体 → 聚合 → 既有非流转换器 → Anthropic JSON
        let sse = "data: {\"id\":\"chatcmpl-9\",\"created\":1,\"model\":\"gpt-5.4\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"chatcmpl-9\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":1,\"total_tokens\":5}}\n\n\
data: [DONE]\n\n";

        let aggregated = chat_sse_to_response_value(sse).unwrap();
        let anthropic = transform::openai_to_anthropic(aggregated).unwrap();

        assert_eq!(anthropic["model"], "gpt-5.4");
        assert_eq!(anthropic["content"][0]["type"], "text");
        assert_eq!(anthropic["content"][0]["text"], "Hi");
        assert_eq!(anthropic["stop_reason"], "end_turn");
    }

    #[tokio::test]
    async fn agy_model_lookup_closes_invalid_response_and_successful_fallback() {
        use super::{json, AppType, ProxyState, RequestContext};
        use crate::{mode::stack::StackTarget, provider::Provider};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let api = axum::Router::new()
            .route("/v1beta/models", axum::routing::get(|| async { "{}" }))
            .route(
                "/v1/models",
                axum::routing::get(|| async { axum::Json(json!({"data":[{"id":"ok"}]})) }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
        state.config.write().await.enable_logging = true;
        let provider = Provider::with_id(
            "test".into(),
            "Test".into(),
            json!({"env":{"GEMINI_API_KEY":"test","GOOGLE_GEMINI_BASE_URL":base},"gateway":{"wireProtocol":"genai"}}),
            None,
        );
        let ctx = RequestContext::new(
            &state,
            &json!({}),
            &HeaderMap::new(),
            AppType::Agy,
            "test",
            "agy",
            Some(StackTarget {
                provider,
                upstream_model: "m".into(),
                original_model: "m".into(),
                candidates: Vec::new(),
            }),
        )
        .await
        .unwrap();
        let response = super::agy_upstream_model_list_with(
            &state,
            ctx,
            "/v1beta/models",
            HeaderMap::new(),
            http::Extensions::new(),
            Vec::new(),
        )
        .await
        .unwrap();
        server.abort();
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let models: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(models["models"][0]["name"], "models/ok");
        let attempts = state
            .db
            .get_request_logs(
                &crate::database::usage::LogFilters {
                    attempts: true,
                    ..Default::default()
                },
                0,
                10,
            )
            .unwrap();
        assert_eq!(attempts.total, 2);
        for outcome in ["completed", "failed"] {
            assert!(attempts
                .data
                .iter()
                .any(|r| r.outcome.as_deref() == Some(outcome) && r.http_status == Some(200)));
        }
    }

    #[tokio::test]
    async fn buffered_conversions_close_attempts_and_keep_failed_requests_once() {
        use super::{json, AppType, ProxyState, RequestContext};
        use crate::{
            mode::stack::StackTarget, provider::Provider, proxy::hyper_client::ProxyResponse,
        };
        for (kind, body, tokens) in [
            (
                "chat",
                json!({"choices":[{"message":{"role":"assistant","reasoning_content":"thinking","content":""},"finish_reason":"stop"}],"usage":{"prompt_tokens":0,"completion_tokens":0}}),
                Some(0),
            ),
            (
                "anthropic",
                json!({"type":"error","error":{"message":"upstream failed"}}),
                Some(0),
            ),
            (
                "claude",
                json!({"model":"m","choices":[],"usage":{"prompt_tokens":32,"completion_tokens":12,"input_tokens":32,"output_tokens":12}}),
                Some(32),
            ),
            (
                "claude_gemini",
                json!({"responseId":"g1","modelVersion":"gemini-test","candidates":[],
                "usageMetadata":{"promptTokenCount":10,"totalTokenCount":12}}),
                Some(10),
            ),
            (
                "codex_gemini",
                json!({"responseId":"g1","modelVersion":"gemini-test","candidates":[],
                "usageMetadata":{"promptTokenCount":10,"totalTokenCount":12}}),
                Some(10),
            ),
            ("decode", json!(null), None),
            (
                "success",
                json!({"id":"chatcmpl_test","model":"m","choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}),
                None,
            ),
        ] {
            let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
            state.config.write().await.enable_logging = true;
            let (app, app_name) = match kind {
                "chat" | "codex_gemini" => (AppType::Codex, "codex"),
                "anthropic" => (AppType::Dsh, "dsh"),
                _ => (AppType::Claude, "claude"),
            };
            let ctx = RequestContext::new(
                &state,
                &json!({"model":"m"}),
                &HeaderMap::new(),
                app.clone(),
                "test",
                app_name,
                Some(StackTarget {
                    provider: Provider::with_id("test".into(), "Test".into(), json!({}), None),
                    upstream_model: "m".into(),
                    original_model: "m".into(),
                    candidates: Vec::new(),
                }),
            )
            .await
            .unwrap();
            ctx.trace
                .attempt(
                    ctx.trace.next_attempt(),
                    app.as_str(),
                    "test",
                    "m",
                    "m",
                    200,
                    None,
                    10,
                    false,
                )
                .await;
            let bytes = if kind == "decode" {
                Bytes::from_static(b"data: {invalid}\n\n")
            } else {
                Bytes::from(body.to_string())
            };
            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            if kind.ends_with("_gemini") {
                state.db.conn.lock().unwrap().execute(
                    "INSERT INTO model_pricing (model_id,display_name,input_cost_per_million,output_cost_per_million)
                      VALUES ('gemini-test','Gemini test','1','2')", []
                ).unwrap();
            }
            let upstream = ProxyResponse::buffered(StatusCode::OK, headers, bytes);
            let result = match kind {
                "codex_gemini" => {
                    super::handle_codex_gemini_to_responses_transform(
                        upstream,
                        &ctx,
                        &state,
                        false,
                        None,
                        Default::default(),
                    )
                    .await
                }
                "chat" => {
                    super::handle_codex_chat_to_responses_transform(
                        upstream,
                        &ctx,
                        &state,
                        false,
                        None,
                        Default::default(),
                    )
                    .await
                }
                "anthropic" => {
                    super::handle_codex_anthropic_to_responses_transform(
                        upstream,
                        &ctx,
                        &state,
                        false,
                        None,
                        Default::default(),
                    )
                    .await
                }
                _ => {
                    super::handle_claude_transform(
                        upstream,
                        &ctx,
                        &state,
                        &json!({"model":"m"}),
                        false,
                        if kind == "claude_gemini" {
                            "gemini_native"
                        } else {
                            "openai_chat"
                        },
                        None,
                    )
                    .await
                }
            };
            assert_eq!(result.is_ok(), kind == "success", "{kind}");
            let attempted = state
                .db
                .get_request_logs(
                    &crate::database::usage::LogFilters {
                        attempts: true,
                        ..Default::default()
                    },
                    0,
                    10,
                )
                .unwrap();
            assert_eq!(attempted.total, 1);
            assert_eq!(
                attempted.data[0].outcome.as_deref(),
                Some(if result.is_ok() {
                    "completed"
                } else {
                    "failed"
                }),
                "{kind}"
            );
            let logs = state
                .db
                .get_request_logs(&Default::default(), 0, 10)
                .unwrap();
            assert_eq!(logs.total, u32::from(tokens.is_some()), "{kind}");
            if let Some(input) = tokens {
                let log = &logs.data[0];
                assert_eq!(log.http_status, Some(200));
                assert!(log.status_code >= 400, "{kind}");
                assert_eq!(log.input_tokens, input, "{kind}");
                assert_eq!(log.outcome.as_deref(), Some("failed"));
                if kind.ends_with("_gemini") {
                    assert_eq!(log.model, "gemini-test");
                    assert_eq!(log.output_tokens, 2);
                    assert_eq!(log.total_cost_usd.parse::<f64>().unwrap(), 0.000014);
                }
            }
        }
    }

    #[tokio::test]
    async fn reasoning_only_chat_error_records_nonstreaming_usage_once() {
        use crate::mode::stack::StackTarget;
        use crate::provider::Provider;
        use crate::proxy::{
            handler_context::RequestContext, hyper_client::ProxyResponse, server::ProxyState,
        };
        use serde_json::json;

        let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
        state.config.write().await.enable_logging = true;
        let ctx = RequestContext::new(
            &state,
            &json!({"model": "gpt-test"}),
            &HeaderMap::new(),
            crate::app_config::AppType::Codex,
            "Codex",
            "codex",
            Some(StackTarget {
                provider: Provider::with_id("test".into(), "Test".into(), json!({}), None),
                upstream_model: "gpt-test".into(),
                original_model: "gpt-test".into(),
                candidates: Vec::new(),
            }),
        )
        .await
        .unwrap();
        let chat = json!({"data":{
            "id":"chatcmpl_123", "model":"gpt-test",
            "choices":[{"message":{"role":"assistant","reasoning_content":"thinking","content":"\n"},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":32,"completion_tokens":12,"prompt_tokens_details":{"cached_tokens":8}}
        }});
        let upstream = ProxyResponse::buffered(
            StatusCode::OK,
            HeaderMap::new(),
            Bytes::from(chat.to_string()),
        );
        let error = super::handle_codex_chat_to_responses_transform(
            upstream,
            &ctx,
            &state,
            false,
            None,
            Default::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, ProxyError::TransformError(_)));
        let totals: (u32, u32, u32, u32) = state.db.conn.lock().unwrap().query_row(
            "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens) FROM proxy_request_logs",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).unwrap();
        assert_eq!(totals, (1, 32, 12, 8));
    }

    #[tokio::test]
    async fn claude_model_validation_receives_json_when_upstream_forces_sse() {
        use crate::app_config::AppType;
        use crate::mode::stack::StackTarget;
        use crate::provider::Provider;
        use crate::proxy::{
            handler_context::RequestContext, hyper_client::ProxyResponse, server::ProxyState,
        };
        use serde_json::{json, Value};

        let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
        state.config.write().await.enable_logging = false;
        let model = "test-model";
        let request = json!({"model": model, "stream": false, "max_tokens": 1,
                "messages": [{"role": "user", "content": "Hi"}]});
        let provider = Provider::with_id(
            "validation-test".into(),
            "Test Provider".into(),
            json!({}),
            None,
        );
        let ctx = RequestContext::new(
            &state,
            &request,
            &HeaderMap::new(),
            AppType::Claude,
            "Claude",
            "claude",
            Some(StackTarget {
                provider,
                upstream_model: model.into(),
                original_model: model.into(),
                candidates: Vec::new(),
            }),
        )
        .await
        .unwrap();
        let chat_sse = concat!(
                "data: {\"id\":\"chatcmpl-validation\",\"model\":\"test-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n",
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":1}}\n\n",
                "data: [DONE]\n\n"
            );
        let responses_sse = concat!(
                "event: response.completed\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp-validation\",\"model\":\"test-model\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\"}]}],\"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}\n\n"
            );

        // Some gateways aggregate Responses SSE into JSON but retain the SSE header.
        let responses_json = r#"{"id":"resp-validation","model":"test-model","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Hi"}]}],"usage":{"input_tokens":7,"output_tokens":1}}"#;

        let incomplete_sse = concat!(
            "event: response.incomplete\n",
            "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp-validation\",\"model\":\"test-model\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"output\":[],\"usage\":{\"input_tokens\":7,\"output_tokens\":16}}}\n\n"
        );

        for (api_format, sse, expected_text, output_tokens, stop_reason) in [
            ("openai_chat", chat_sse, Some("Hi"), 1, "max_tokens"),
            (
                "openai_responses",
                responses_json,
                Some("Hi"),
                1,
                "end_turn",
            ),
            ("openai_responses", responses_sse, Some("Hi"), 1, "end_turn"),
            (
                "openai_responses",
                responses_sse
                    .strip_prefix("event: response.completed\n")
                    .unwrap(),
                Some("Hi"),
                1,
                "end_turn",
            ),
            ("openai_responses", incomplete_sse, None, 16, "max_tokens"),
            (
                "openai_responses",
                incomplete_sse
                    .strip_prefix("event: response.incomplete\n")
                    .unwrap(),
                None,
                16,
                "max_tokens",
            ),
        ] {
            for content_type in ["text/event-stream", "application/json"] {
                let mut headers = HeaderMap::new();
                headers.insert("content-type", HeaderValue::from_static(content_type));
                headers.insert(
                    "content-length",
                    HeaderValue::from_str(&sse.len().to_string()).unwrap(),
                );
                headers.insert("x-request-id", HeaderValue::from_static("validation-test"));
                let upstream = ProxyResponse::buffered(
                    StatusCode::OK,
                    headers,
                    Bytes::from_static(sse.as_bytes()),
                );
                let response = super::handle_claude_transform(
                    upstream, &ctx, &state, &request, false, api_format, None,
                )
                .await
                .unwrap();

                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(
                    response.headers()["content-type"],
                    "application/json",
                    "{api_format}: {content_type}"
                );
                assert!(response.headers().get("content-length").is_none());
                assert_eq!(response.headers()["x-request-id"], "validation-test");
                let bytes = response.into_body().collect().await.unwrap().to_bytes();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(body["type"], "message");
                assert_eq!(body["model"], model);
                if let Some(text) = expected_text {
                    assert_eq!(body["content"][0]["text"], text);
                } else {
                    assert_eq!(body["content"], json!([]));
                }
                assert_eq!(body["stop_reason"], stop_reason);
                assert_eq!(body["usage"]["input_tokens"], 7);
                assert_eq!(body["usage"]["output_tokens"], output_tokens);
            }
        }
    }

    #[tokio::test]
    async fn non_streaming_responses_rejects_failed_json_and_unterminated_sse() {
        use crate::app_config::AppType;
        use crate::mode::stack::StackTarget;
        use crate::provider::Provider;
        use crate::proxy::{
            handler_context::RequestContext, hyper_client::ProxyResponse, server::ProxyState,
        };
        use serde_json::json;

        let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
        state.config.write().await.enable_logging = false;
        let request = json!({
            "model": "test-model", "stream": false, "max_tokens": 16,
            "messages": [{"role": "user", "content": "Hi"}]
        });
        let ctx = RequestContext::new(
            &state,
            &request,
            &HeaderMap::new(),
            AppType::Claude,
            "Claude",
            "claude",
            Some(StackTarget {
                provider: Provider::with_id(
                    "responses-error-test".into(),
                    "Test Provider".into(),
                    json!({}),
                    None,
                ),
                upstream_model: "test-model".into(),
                original_model: "test-model".into(),
                candidates: Vec::new(),
            }),
        )
        .await
        .unwrap();

        for (body, expected_error) in [
            (
                r#"{"id":"resp-failed","status":"failed","output":[],"error":{"message":"synthetic JSON failure"}}"#,
                "synthetic JSON failure",
            ),
            (
                r#"{"id":"resp-cancelled","status":"cancelled","output":[],"error":{"message":"synthetic cancellation"}}"#,
                "synthetic cancellation",
            ),
            (
                r#"{"error":{"message":"synthetic error envelope"}}"#,
                "synthetic error envelope",
            ),
            (
                "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"partial\"}]}}\n\n",
                "No response.completed or response.incomplete event",
            ),
            (
                "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"synthetic SSE failure\"}}}\n\n",
                "synthetic SSE failure",
            ),
        ] {
            for content_type in ["application/json", "text/event-stream"] {
                let mut headers = HeaderMap::new();
                headers.insert("content-type", HeaderValue::from_static(content_type));
                let upstream = ProxyResponse::buffered(
                    StatusCode::OK,
                    headers,
                    Bytes::from_static(body.as_bytes()),
                );
                let error = super::handle_claude_transform(
                    upstream,
                    &ctx,
                    &state,
                    &request,
                    false,
                    "openai_responses",
                    None,
                )
                .await
                .unwrap_err();

                match error {
                    ProxyError::TransformError(message) => assert!(
                        message.contains(expected_error),
                        "{content_type}: expected {expected_error:?}, got {message:?}"
                    ),
                    other => panic!("expected TransformError, got {other:?}"),
                }
            }
        }
    }

    #[test]
    fn non_streaming_responses_request_aggregates_forced_sse() {
        assert!(!should_use_claude_transform_streaming(
            false,
            true,
            "openai_responses",
        ));
    }

    #[tokio::test]
    async fn non_streaming_codex_web_search_limit_stops_polling_upstream() {
        let chunks = vec![
            concat!(
                "event: response.created\n",
                "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_limit\",\"model\":\"gpt-5.6\"}}\n\n",
                "event: response.output_item.added\n",
                "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n"
            ),
            concat!(
                "event: response.output_item.added\n",
                "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"ws_over_limit\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n"
            ),
            concat!(
                "event: response.output_text.delta\n",
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"must never be polled\"}\n\n",
                "event: response.completed\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_limit\",\"status\":\"completed\"}}\n\n"
            ),
        ];
        let polls = Arc::new(AtomicUsize::new(0));
        let upstream_polls = Arc::clone(&polls);
        let upstream = futures::stream::unfold(
            (chunks.into_iter(), upstream_polls),
            |(mut chunks, polls)| async move {
                chunks.next().map(|chunk| {
                    polls.fetch_add(1, Ordering::SeqCst);
                    (
                        Ok::<_, std::io::Error>(Bytes::from_static(chunk.as_bytes())),
                        (chunks, polls),
                    )
                })
            },
        );

        let message = responses_sse_stream_to_anthropic_message(
            upstream,
            Some("web_search".to_string()),
            Some(1),
            std::time::Duration::ZERO,
        )
        .await
        .unwrap();

        assert_eq!(polls.load(Ordering::SeqCst), 2);
        assert_eq!(message["stop_reason"], "end_turn");
        assert_eq!(
            message["usage"]["server_tool_use"]["web_search_requests"],
            1
        );
        let content = message["content"].as_array().unwrap();
        assert_eq!(content.len(), 4);
        assert_eq!(content[0]["type"], "server_tool_use");
        assert_eq!(content[1]["content"]["error_code"], "unavailable");
        assert_eq!(content[2]["type"], "server_tool_use");
        assert_eq!(content[3]["content"]["error_code"], "max_uses_exceeded");
    }

    #[test]
    fn non_streaming_chat_request_aggregates_forced_sse() {
        assert!(!should_use_claude_transform_streaming(
            false,
            true,
            "openai_chat",
        ));
    }

    #[test]
    fn non_streaming_response_stays_non_streaming_for_regular_openai_responses() {
        assert!(!should_use_claude_transform_streaming(
            false,
            false,
            "openai_responses",
        ));
    }

    #[test]
    fn requested_streaming_keeps_streaming_for_chat_and_responses() {
        for api_format in ["openai_chat", "openai_responses"] {
            for upstream_is_sse in [false, true] {
                assert!(should_use_claude_transform_streaming(
                    true,
                    upstream_is_sse,
                    api_format
                ));
            }
        }
        // Gemini has no non-streaming SSE aggregator; preserve its fallback.
        assert!(should_use_claude_transform_streaming(
            false,
            true,
            "gemini_native"
        ));
    }

    #[test]
    fn responses_sse_to_response_value_collects_output_items() {
        let sse = r#"event: response.output_item.done
data: {"type":"response.output_item.done","item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hello"}]}}

event: response.completed
data: {"type":"response.completed","response":{"id":"resp_1","status":"completed","model":"gpt-5.4","output":[],"usage":{"input_tokens":10,"output_tokens":2}}}

"#;

        let response = responses_sse_to_response_value(sse).unwrap();

        assert_eq!(response["id"], "resp_1");
        assert_eq!(response["output"][0]["type"], "message");
        assert_eq!(response["output"][0]["content"][0]["text"], "hello");
    }

    #[test]
    fn responses_sse_to_response_value_handles_crlf_delimiters() {
        // 真实 HTTP SSE 按规范使用 \r\n\r\n 分隔事件；SseBlocks 必须同时处理两种分隔符，
        // 否则此路径在任何标准上游（含 Codex OAuth HTTPS 后端）下都会 TransformError。
        let sse = "event: response.output_item.done\r\n\
data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"hi\"}]}}\r\n\
\r\n\
event: response.completed\r\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_crlf\",\"status\":\"completed\",\"model\":\"gpt-5.4\",\"output\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\r\n\
\r\n";

        let response = responses_sse_to_response_value(sse).unwrap();

        assert_eq!(response["id"], "resp_crlf");
        assert_eq!(response["output"][0]["type"], "message");
        assert_eq!(response["output"][0]["content"][0]["text"], "hi");
    }

    #[test]
    fn responses_sse_to_response_value_returns_err_on_response_failed() {
        let sse = "event: response.failed\n\
data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"upstream blew up\"}}}\n\n";

        let err = responses_sse_to_response_value(sse).unwrap_err();
        match err {
            ProxyError::TransformError(msg) => assert!(msg.contains("upstream blew up")),
            other => panic!("expected TransformError, got {other:?}"),
        }
    }

    #[test]
    fn responses_sse_to_response_value_errors_when_no_terminal_event() {
        let sse = "event: response.output_item.done\n\
data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\"}}\n\n";

        assert!(responses_sse_to_response_value(sse).is_err());
    }

    #[test]
    fn responses_sse_to_response_value_accepts_incomplete_terminal_event() {
        let sse = concat!(
            "event: response.incomplete\n",
            "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_incomplete\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"output\":[],\"usage\":{\"input_tokens\":7,\"output_tokens\":16}}}\n"
        );

        let response = responses_sse_to_response_value(sse).unwrap();
        assert_eq!(response["id"], "resp_incomplete");
        assert_eq!(response["status"], "incomplete");
        assert_eq!(
            response["incomplete_details"]["reason"],
            "max_output_tokens"
        );
        assert_eq!(response["usage"]["input_tokens"], 7);
        assert_eq!(response["usage"]["output_tokens"], 16);
    }

    #[test]
    fn responses_sse_to_response_value_uses_payload_type_without_event_names() {
        let sse = concat!(
            "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\"}]}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_data_only\",\"status\":\"completed\",\"output\":[]}}\n\n"
        );

        let response = responses_sse_to_response_value(sse).unwrap();
        assert_eq!(response["id"], "resp_data_only");
        assert_eq!(response["output"][0]["content"][0]["text"], "Hi");
    }

    #[test]
    fn responses_sse_to_response_value_preserves_data_only_failure() {
        let sse = "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"upstream failed\"}}}\n\n";

        let err = responses_sse_to_response_value(sse).unwrap_err();
        assert!(matches!(err, ProxyError::TransformError(message) if message == "upstream failed"));
    }

    #[test]
    fn responses_sse_to_response_value_prefers_explicit_event_name() {
        let sse = concat!(
            "event: response.failed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"error\":{\"message\":\"upstream failed\"}}}\n\n"
        );

        let err = responses_sse_to_response_value(sse).unwrap_err();
        assert!(matches!(err, ProxyError::TransformError(message) if message == "upstream failed"));
    }

    #[test]
    fn codex_proxy_forward_error_includes_context_and_cause() {
        let error = ProxyError::ForwardFailed("连接失败: dns lookup failed".to_string());
        let body = codex_proxy_error_json("DeepSeek", "deepseek-chat", "/responses", &error);

        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains("CC Switch local proxy failed"));
        assert!(message.contains("DeepSeek"));
        assert!(message.contains("deepseek-chat"));
        assert!(message.contains("/responses"));
        assert!(message.contains("dns lookup failed"));
        assert_eq!(body["error"]["code"], "cc_switch_forward_failed");
        assert_eq!(body["error"]["provider"], "DeepSeek");
        assert_eq!(body["error"]["model"], "deepseek-chat");
    }

    #[test]
    fn codex_proxy_upstream_error_normalizes_nonstandard_body() {
        let error = ProxyError::UpstreamError {
            status: 502,
            body: Some(
                r#"{"base_resp":{"status_code":2013,"status_msg":"upstream gateway failed"}}"#
                    .to_string(),
            ),
        };
        let body = codex_proxy_error_json("MiniMax", "abab6.5s", "/responses", &error);

        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains("upstream_status: HTTP 502"));
        assert!(message.contains("upstream gateway failed"));
        assert_eq!(body["error"]["code"], 2013);
        assert_eq!(body["error"]["upstream_status"], 502);
    }

    #[test]
    fn codex_proxy_413_points_to_upstream_not_local_proxy() {
        // 模拟上游渠道商 nginx 因 client_max_body_size 返回的 413 HTML 页面
        // （见 issue #666：长上下文 / 大图 / 大日志撞上游体积上限）
        let error = ProxyError::UpstreamError {
            status: 413,
            body: Some(
                "<html>\r\n<head><title>413 Request Entity Too Large</title></head>\r\n\
                 <body>\r\n<center><h1>413 Request Entity Too Large</h1></center>\r\n\
                 <hr><center>nginx/1.29.6</center>\r\n</body>\r\n</html>"
                    .to_string(),
            ),
        };
        let body = codex_proxy_error_json("HCAI", "gpt-5.5", "/responses", &error);

        let message = body["error"]["message"].as_str().unwrap();
        // 不再误导成「本地代理失败」
        assert!(!message.contains("CC Switch local proxy failed"));
        // 明确指向上游 + 体积超限 + 可操作指引
        assert!(message.contains("413"));
        assert!(message.to_lowercase().contains("upstream"));
        assert!(message.contains("/compact"));
        // 关键：不把整段 nginx HTML 回显给用户
        assert!(!message.contains("<html>"));
        assert!(!message.contains("nginx/1.29.6"));
        // 结构化字段仍然保留，便于程序化消费 / UI 呈现
        assert_eq!(body["error"]["upstream_status"], 413);
        assert_eq!(body["error"]["provider"], "HCAI");
        assert_eq!(body["error"]["model"], "gpt-5.5");
        assert_eq!(body["error"]["endpoint"], "/responses");
    }
}

#[cfg(test)]
mod stack_tests {
    //! Stack 模型的入口：解不出来的带前缀 id 按客户端协议报错，不回落到默认路由；
    //! `/v1/models` 按请求方返回各自的形状。
    use super::*;
    use crate::database::Database;
    use std::sync::Arc;

    fn proxy_state() -> ProxyState {
        ProxyState::for_test(Arc::new(Database::memory().expect("memory db")))
    }

    fn post(path: &str, model: &str) -> axum::extract::Request {
        axum::http::Request::builder()
            .method("POST")
            .uri(path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(
                json!({ "model": model, "messages": [], "input": [] }).to_string(),
            ))
            .unwrap()
    }

    async fn json_of(response: axum::response::Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn gemini_http_overflow_reaches_codex_as_a_failed_stream() {
        let state = proxy_state();
        let model = "ccs-gemini/gemini-3.8-flash-high";
        let provider =
            crate::provider::Provider::with_id("gemini".into(), "Gemini".into(), json!({}), None);
        let ctx = RequestContext::new(
            &state,
            &json!({}),
            &axum::http::HeaderMap::new(),
            AppType::Codex,
            "Codex",
            "codex",
            Some(crate::mode::stack::StackTarget {
                provider,
                upstream_model: "gemini-3.8-flash-high".into(),
                original_model: model.into(),
                candidates: Vec::new(),
            }),
        )
        .await
        .unwrap();
        let error = ProxyError::UpstreamError {
            status: 400,
            body: Some(json!({ "error": {
                "code": 400, "status": "INVALID_ARGUMENT",
                "message": "The input token count exceeds the maximum number of tokens allowed 1048576."
            } }).to_string()),
        };
        for endpoint in ["/responses", "/v1/responses?beta=true"] {
            let response = build_codex_proxy_error_response(&ctx, endpoint, &error, true).unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["content-type"], "text/event-stream");
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let sse = String::from_utf8(bytes.to_vec()).unwrap();
            assert!(sse.starts_with("event: response.failed\n"));
            let data = sse
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .unwrap();
            let event: Value = serde_json::from_str(data).unwrap();
            assert_eq!(event["type"], "response.failed");
            assert_eq!(event["response"]["status"], "failed");
            assert_eq!(event["response"]["model"], model);
            assert_eq!(
                event["response"]["error"]["code"],
                "context_length_exceeded"
            );
            assert_eq!(event["response"]["error"]["upstream_status"], 400);
            assert!(!sse.contains("response.completed"));
        }
        // JSON consumers and other endpoints retain HTTP errors.
        for (endpoint, stream) in [
            ("/responses", false),
            ("/responses/compact", true),
            ("/chat/completions", true),
        ] {
            let response =
                build_codex_proxy_error_response(&ctx, endpoint, &error, stream).unwrap();
            let (status, body) = json_of(response).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(body["error"]["code"], "context_length_exceeded");
        }
        let unrelated = ProxyError::UpstreamError {
            status: 400,
            body: Some(
                json!({ "error": { "code": 400, "message": "Invalid API key" } }).to_string(),
            ),
        };
        let response =
            build_codex_proxy_error_response(&ctx, "/responses", &unrelated, true).unwrap();
        let (status, body) = json_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], 400);
    }

    #[tokio::test]
    async fn unresolvable_stacked_ids_are_rejected_in_the_clients_protocol() {
        // 名单为空、没有任何供应商：回落到默认路由的话会报「没有供应商」，而不是 400。
        let state = proxy_state();

        let response = handle_messages(
            State(state.clone()),
            post("/v1/messages", "ccs-claude-kimi--kimi-k3"),
        )
        .await
        .expect("response");
        let (status, body) = json_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["type"], "error");
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert!(body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ccs-claude-kimi--kimi-k3"));

        for response in [
            handle_responses(
                State(state.clone()),
                post("/v1/responses", "ccs-kimi/kimi-k3"),
            )
            .await
            .expect("responses"),
            handle_responses_compact(
                State(state.clone()),
                post("/v1/responses/compact", "ccs-kimi/kimi-k3"),
            )
            .await
            .expect("compact"),
            handle_chat_completions(
                State(state.clone()),
                post("/v1/chat/completions", "ccs-kimi/kimi-k3"),
            )
            .await
            .expect("chat"),
        ] {
            let (status, body) = json_of(response).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(body["error"]["type"], "invalid_request_error");
            assert_eq!(body["error"]["code"], "model_not_found");
        }

        // 普通模型名照旧走代理路由（这里没有供应商，所以是路由那边的错误）。
        let routed = handle_messages(
            State(state.clone()),
            post("/v1/messages", "claude-sonnet-5"),
        )
        .await;
        assert!(routed.is_err());
    }

    #[tokio::test]
    async fn stacked_requests_go_to_one_provider_without_failover_timeouts() {
        let state = proxy_state();
        // 应用开了故障转移、配了很短的超时，队列里还有别家。
        let mut config = state
            .db
            .get_proxy_config_for_app(&AppType::Claude)
            .await
            .unwrap();
        config.auto_failover_enabled = true;
        config.max_retries = 3;
        config.non_streaming_timeout = 1;
        config.streaming_first_byte_timeout = 1;
        config.streaming_idle_timeout = 1;
        state.db.update_proxy_config_for_app(config).await.unwrap();
        let kimi = crate::provider::Provider::with_id(
            "kimi".to_string(),
            "Kimi".to_string(),
            json!({ "env": { "ANTHROPIC_MODEL": "kimi-k3" } }),
            None,
        );
        let target = crate::mode::stack::StackTarget {
            provider: kimi,
            upstream_model: "kimi-k3".to_string(),
            original_model: "ccs-claude-kimi--kimi-k3".to_string(),
            candidates: Vec::new(),
        };
        let body = json!({ "model": "kimi-k3", "messages": [] });

        let ctx = RequestContext::new(
            &state,
            &body,
            &axum::http::HeaderMap::new(),
            AppType::Claude,
            "Claude",
            "claude",
            Some(target),
        )
        .await
        .expect("context");

        assert!(ctx.is_stack);
        assert_eq!(
            ctx.get_providers()
                .iter()
                .map(|provider| provider.id.as_str())
                .collect::<Vec<_>>(),
            vec!["kimi"]
        );
        assert_eq!(ctx.request_model, "ccs-claude-kimi--kimi-k3");
        assert!(!ctx.app_config.auto_failover_enabled);
        let streaming = ctx.streaming_timeout_config();
        assert_eq!(
            (streaming.first_byte_timeout, streaming.idle_timeout),
            (0, 0)
        );
    }

    #[tokio::test]
    async fn grouped_stack_requests_stay_on_the_same_account_without_failures() {
        let state = proxy_state();
        let mut config = state
            .db
            .get_proxy_config_for_app(&AppType::Claude)
            .await
            .unwrap();
        config.auto_failover_enabled = false;
        config.max_retries = 2;
        config.streaming_first_byte_timeout = 7;
        config.streaming_idle_timeout = 11;
        state.db.update_proxy_config_for_app(config).await.unwrap();
        let providers: Vec<_> = ["a", "b"]
            .iter()
            .map(|id| {
                crate::provider::Provider::with_id(
                    id.to_string(),
                    id.to_string(),
                    json!({"env": {}}),
                    None,
                )
            })
            .collect();
        for (model, expected) in [
            ("group/shared", "a"),
            ("group/shared[1m]", "a"),
            ("group/shared", "a"),
        ] {
            let target = crate::mode::stack::StackTarget {
                provider: providers[0].clone(),
                candidates: providers.clone(),
                upstream_model: "shared".to_string(),
                original_model: model.to_string(),
            };
            let ctx = RequestContext::new(
                &state,
                &json!({"model": "shared", "messages": []}),
                &axum::http::HeaderMap::new(),
                AppType::Claude,
                "Claude",
                "claude",
                Some(target),
            )
            .await
            .unwrap();
            assert!(ctx.is_stack);
            assert!(ctx.app_config.auto_failover_enabled);
            assert_eq!(ctx.app_config.max_retries, 2);
            assert_eq!(ctx.get_providers().len(), 2);
            assert_eq!(ctx.get_providers()[0].id, expected);
            assert_eq!(ctx.request_model, model);
            let timeout = ctx.streaming_timeout_config();
            assert_eq!((timeout.first_byte_timeout, timeout.idle_timeout), (7, 11));
        }
        assert!(
            !state
                .db
                .get_proxy_config_for_app(&AppType::Claude)
                .await
                .unwrap()
                .auto_failover_enabled
        );
    }

    #[test]
    fn claude_model_discovery_is_told_apart_from_the_codex_catalog_probe() {
        let uri = |text: &str| text.parse::<axum::http::Uri>().unwrap();
        let mut anthropic = axum::http::HeaderMap::new();
        anthropic.insert("anthropic-version", "2023-06-01".parse().unwrap());
        let none = axum::http::HeaderMap::new();

        assert!(is_claude_model_discovery(
            &uri("/v1/models?limit=1000"),
            &anthropic
        ));
        assert!(is_claude_model_discovery(&uri("/v1/models"), &anthropic));
        assert!(is_claude_model_discovery(
            &uri("/v1/models?limit=1000"),
            &none
        ));
        assert!(!is_claude_model_discovery(
            &uri("/v1/models?client_version=0.158.0"),
            &none
        ));
        assert!(!is_claude_model_discovery(&uri("/v1/models"), &none));
    }

    #[tokio::test]
    async fn claude_model_discovery_lists_nothing_outside_proxy_mode() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("anthropic-version", "2023-06-01".parse().unwrap());
        let response = handle_models(
            State(proxy_state()),
            "/v1/models?limit=1000".parse().unwrap(),
            headers,
        )
        .await
        .expect("models");
        let (_, body) = json_of(response).await;
        assert_eq!(body, json!({ "data": [], "has_more": false }));
    }

    #[tokio::test]
    async fn read_request_body_limited_rejects_oversized_body_with_413() {
        let ok = read_request_body_limited(axum::body::Body::from(vec![b'a'; 1024]), 1024)
            .await
            .expect("body within limit succeeds");
        assert_eq!(ok.len(), 1024);

        let err = read_request_body_limited(axum::body::Body::from(vec![b'a'; 1025]), 1024)
            .await
            .expect_err("body exceeding limit must be rejected");
        assert!(matches!(err, ProxyError::RequestBodyTooLarge(1024)));
        assert_eq!(err.into_response().status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn agy_forwards_decoded_gzip_as_plain_json() {
        use std::io::Write;
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let api = axum::Router::new().fallback(
            |headers: axum::http::HeaderMap, body: Bytes| async move {
                Json(json!({"encoded":headers.contains_key("content-encoding"),
                        "payload":serde_json::from_slice::<Value>(&body).unwrap()}))
            },
        );
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let state = proxy_state();
        let provider = crate::provider::Provider::with_id(
            "agy-test".into(),
            "Test".into(),
            json!({"env":{"GEMINI_API_KEY":"test","GOOGLE_GEMINI_BASE_URL":base},"gateway":{"wireProtocol":"genai"}}),
            None,
        );
        state.db.save_provider(&AppType::Agy, &provider).unwrap();
        state
            .db
            .set_current_provider(&AppType::Agy, &provider.id)
            .unwrap();
        let payload = json!({"contents":[{"parts":[{"text":"hello"}]}]});
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(payload.to_string().as_bytes()).unwrap();
        let compressed = encoder.finish().unwrap();
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/agy/v1beta/models/gemini-test:generateContent")
            .header("content-type", "application/json")
            .header("content-encoding", "gzip")
            .header("content-length", compressed.len())
            .body(axum::body::Body::from(compressed))
            .unwrap();
        let response = handle_agy(State(state), request.uri().clone(), request)
            .await
            .unwrap();
        let (status, body) = json_of(response).await;
        server.abort();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["encoded"], false);
        assert_eq!(body["payload"]["contents"], payload["contents"]);
    }

    async fn agy_test_catalog(state: &ProxyState, path: &str, stack: bool) -> Value {
        let response = if stack {
            let headers = http::HeaderMap::new();
            let ctx = RequestContext::new(
                state,
                &Value::Null,
                &headers,
                AppType::Agy,
                "AGY",
                "agy",
                None,
            )
            .await
            .unwrap();
            agy_upstream_model_list_with(
                state,
                ctx,
                path,
                headers,
                http::Extensions::new(),
                vec![json!({"modelId":"ccs-t--m"})],
            )
            .await
            .unwrap()
        } else {
            let req = http::Request::builder()
                .uri(format!("/agy{path}"))
                .body(axum::body::Body::empty())
                .unwrap();
            handle_agy(State(state.clone()), req.uri().clone(), req)
                .await
                .unwrap()
        };
        let (status, body) = json_of(response).await;
        assert_eq!(status, StatusCode::OK);
        body
    }

    #[tokio::test]
    async fn agy_regression_paged_primary_precedes_members_even_after_empty_pages() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let api = axum::Router::new().fallback(|uri: http::Uri| async move {
            let body = match (uri.path(), uri.query().unwrap_or_default()) {
                ("/v1beta/models", "pageSize=1") => json!({
                    "models":[{"name":"vector","supportedGenerationMethods":["embedContent"]}],
                    "nextPageToken":"a+b="
                }),
                ("/v1beta/models", "pageSize=1&pageToken=a%2Bb%3D") => {
                    json!({"models":[{"name":"main"}],"nextPageToken":"last"})
                }
                ("/v1beta/models", "pageSize=1&pageToken=last") => {
                    json!({"models":[{"name":"last"}]})
                }
                ("/v1beta/models", "pageToken=empty") => json!({"models":[]}),
                ("/v1beta/models", "pageToken=failed") => {
                    return StatusCode::UNAUTHORIZED.into_response()
                }
                ("/v1beta/models", "pageSize=3") => json!({"models":[],"nextPageToken":"gone"}),
                ("/v1beta/models", _) => return StatusCode::NOT_FOUND.into_response(),
                ("/v1/models", "pageSize=2&pageToken=a%2Bb%3D") => {
                    json!({"data":[{"id":"compat"}],"nextPageToken":"a+b="})
                }
                ("/v1/models", "pageSize=2") => {
                    json!({"data":[{"id":"first"}],"nextPageToken":"a+b="})
                }
                ("/v1/models", "slow=1") => {
                    tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
                    json!({"data":[{"id":"slow"}]})
                }
                _ => json!({"data":[{"id":"wrong-query"}]}),
            };
            Json(body).into_response()
        });
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let state = proxy_state();
        let provider = crate::provider::Provider::with_id(
            "p".into(),
            "Test".into(),
            json!({"env":{"GEMINI_API_KEY":"fixture","GOOGLE_GEMINI_BASE_URL":base}}),
            None,
        );
        state.db.save_provider(&AppType::Agy, &provider).unwrap();
        state.db.set_current_provider(&AppType::Agy, "p").unwrap();
        for stack in [true, false] {
            let first = agy_test_catalog(&state, "/v1beta/models?pageSize=1", stack).await;
            assert_eq!(first["models"], json!([{"name":"models/main"}]));
            assert_eq!(first["nextPageToken"], "last");
            let last =
                agy_test_catalog(&state, "/v1beta/models?pageSize=1&pageToken=last", stack).await;
            assert_eq!(last["models"][0]["name"], "models/last");
            assert_eq!(
                last["models"].as_array().unwrap().len(),
                if stack { 2 } else { 1 }
            );
            if stack {
                assert_eq!(last["models"][1]["name"], "models/ccs-t--m");
            }
        }
        for query in ["pageToken=empty", "pageToken=failed", "pageSize=3"] {
            let page = agy_test_catalog(&state, &format!("/v1beta/models?{query}"), true).await;
            assert_eq!(page["models"][0]["name"], "models/ccs-t--m");
        }
        let first = agy_test_catalog(&state, "/v1beta/models?pageSize=2&extra=1", true).await;
        assert_eq!(first["models"], json!([{"name":"models/first"}]));
        assert_eq!(first["nextPageToken"], "a+b=");
        for (path, stack) in [
            ("/v1beta/models?pageSize=2&pageToken=a%2Bb%3D&extra=1", true),
            ("/v1/models?pageSize=2&pageToken=a%2Bb%3D", false),
        ] {
            let page = agy_test_catalog(&state, path, stack).await;
            assert_eq!(page["models"][0]["name"], "models/compat");
            assert!(page.get("nextPageToken").is_none());
            if stack {
                assert_eq!(page["models"][1]["name"], "models/ccs-t--m");
            }
        }
        let slow = agy_test_catalog(&state, "/v1/models?slow=1", true).await;
        assert_eq!(slow["data"][0]["id"], "slow");
        assert_eq!(slow["data"][1]["id"], "ccs-t--m");
        server.abort();
    }

    #[tokio::test]
    async fn agy_openai_stack_combines_discovery_with_members_and_keeps_them_on_failure() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/v4", listener.local_addr().unwrap());
        let api = axum::Router::new().route(
            "/api/v4/models",
            axum::routing::get(|uri: axum::http::Uri, headers: http::HeaderMap| async move {
                if headers["authorization"] != "Bearer test" || headers.contains_key("x-api-key") || headers["x-team"] != "team" {
                    return Json(json!({"data":[{"id":"wrong-credentials"}]}));
                }
                match uri.query() {
                    Some("limit=2") => Json(
                        json!({"data":[{"id":1},{"id":"main","owned_by":"test"}],"next":"cursor"}),
                    ),
                    Some("gemini=1") => {
                        Json(json!({"models":[{"name":"models/main"},{"name":false}], "data":[]}))
                    }
                    _ => Json(json!({"error":"invalid list"})),
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let state = proxy_state();
        let provider = crate::provider::Provider::with_id(
            "agy-list".into(),
            "List".into(),
            json!({"env":{"GEMINI_API_KEY":"test","GOOGLE_GEMINI_BASE_URL":base},"gateway":{"wireProtocol":"openai","customHeaders":{"Authorization":"Bearer stale","x-api-key":"stale","X-Team":"team"}}}),
            None,
        );
        state.db.save_provider(&AppType::Agy, &provider).unwrap();
        state
            .db
            .set_current_provider(&AppType::Agy, &provider.id)
            .unwrap();
        for query in ["limit=2", "gemini=1", "invalid=1"] {
            let headers = axum::http::HeaderMap::new();
            let ctx = RequestContext::new(
                &state,
                &Value::Null,
                &headers,
                AppType::Agy,
                "AGY",
                "agy",
                None,
            )
            .await
            .unwrap();
            let path = format!("/v1/models?{query}");
            let key = |member: &str| {
                super::super::agy_catalog::query_key(
                    &ctx,
                    &path,
                    &headers,
                    &[json!({"modelId":member})],
                )
            };
            assert_ne!(key("ccs-other--a"), key("ccs-other--b"));
            let response = agy_upstream_model_list_with(
                &state,
                ctx,
                &path,
                headers,
                http::Extensions::new(),
                vec![json!({"modelId":"ccs-other--gpt","displayName":"Pretty","maxTokens":120000,"maxOutputTokens":8192,"supportsThinking":true})],
            )
            .await
            .unwrap();
            let (status, body) = json_of(response).await;
            assert_eq!(status, StatusCode::OK);
            let member = body["models"].as_array().unwrap().last().unwrap();
            assert_eq!(member["inputTokenLimit"], 120000);
            assert_eq!(member["outputTokenLimit"], 8192);
            assert_eq!(member["displayName"], "Pretty");
            assert_eq!(member["thinking"], true);
            assert_eq!(member["name"], "models/ccs-other--gpt");
            match query {
                "limit=2" => {
                    assert_eq!(body["models"][0]["name"], "models/main");
                    assert_eq!(body["next"], "cursor");
                    assert_eq!(
                        body["data"],
                        json!([{"id":"main","owned_by":"test"},{"id":"ccs-other--gpt","object":"model"}])
                    );
                }
                "gemini=1" => {
                    assert_eq!(body["models"][0]["name"], "models/main");
                    assert_eq!(body["models"][1]["name"], "models/ccs-other--gpt");
                }
                _ => {
                    assert_eq!(body["object"], "list");
                    assert_eq!(
                        body["data"],
                        json!([{"id":"ccs-other--gpt","object":"model"}])
                    );
                }
            }
        }
        server.abort();
    }

    #[tokio::test]
    async fn agy_late_discovery_does_not_change_new_route_or_count_probes() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let old_started = Arc::new(tokio::sync::Notify::new());
        let release_old = Arc::new(tokio::sync::Notify::new());
        let api = axum::Router::new().fallback({
            let started = old_started.clone();
            let release = release_old.clone();
            move |uri: http::Uri| {
                let started = started.clone();
                let release = release.clone();
                async move {
                    match uri.path() {
                        "/old/v4/v1/models" => {
                            started.notify_one();
                            release.notified().await;
                            Json(json!({"data":[{"id":"old"}]})).into_response()
                        }
                        "/new/v4/v1/models" => {
                            Json(json!({"data":[{"id":"main"}]})).into_response()
                        }
                        "/new/v4/v1/chat/completions" => {
                            Json(json!({"choices":[]})).into_response()
                        }
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                }
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let state = proxy_state();
        state.config.write().await.enable_logging = true;
        let select = |name: &str| {
            let provider = crate::provider::Provider::with_id(
                "same-card".into(),
                "Test".into(),
                json!({"env":{"GEMINI_API_KEY":"test","GOOGLE_GEMINI_BASE_URL":format!("{base}/{name}/v4")},"gateway":{"wireProtocol":"openai"}}),
                None,
            );
            state.db.save_provider(&AppType::Agy, &provider).unwrap();
        };
        let lookup = || {
            let req = http::Request::builder()
                .uri("/agy/v1/models")
                .body(axum::body::Body::empty())
                .unwrap();
            handle_agy(State(state.clone()), req.uri().clone(), req)
        };
        select("old");
        state
            .db
            .set_current_provider(&AppType::Agy, "same-card")
            .unwrap();
        let old = tokio::spawn(lookup());
        tokio::time::timeout(std::time::Duration::from_secs(5), old_started.notified())
            .await
            .unwrap();
        select("new");
        assert_eq!(
            json_of(lookup().await.unwrap()).await.1["data"][0]["id"],
            "main"
        );
        release_old.notify_one();
        assert_eq!(
            json_of(old.await.unwrap().unwrap()).await.1["data"][0]["id"],
            "old"
        );
        let req = post("/agy/v1/chat/completions", "main");
        let result = handle_agy(State(state.clone()), req.uri().clone(), req).await;
        server.abort();
        assert_eq!(result.unwrap().status(), 200);
        assert_eq!(
            state
                .db
                .get_usage_summary(None, None, Some("agy"), None, None)
                .unwrap()
                .total_requests,
            0
        );
    }

    #[tokio::test]
    async fn agy_genai_compat_catalog_recovers_after_server_error_without_usage() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let api = axum::Router::new()
            .route(
                "/v1beta/models",
                axum::routing::get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
            )
            .route(
                "/v1/models",
                axum::routing::get(|| async { Json(json!({"data":[{"id":"main"}]})) }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let state = proxy_state();
        state.config.write().await.enable_logging = true;
        let provider = crate::provider::Provider::with_id(
            "p".into(),
            "Test".into(),
            json!({"env":{"GEMINI_API_KEY":"fixture","GOOGLE_GEMINI_BASE_URL":base}}),
            None,
        );
        state.db.save_provider(&AppType::Agy, &provider).unwrap();
        state.db.set_current_provider(&AppType::Agy, "p").unwrap();
        let headers = http::HeaderMap::new();
        let ctx = RequestContext::new(
            &state,
            &Value::Null,
            &headers,
            AppType::Agy,
            "AGY",
            "agy",
            None,
        )
        .await
        .unwrap();
        let result = agy_upstream_model_list_with(
            &state,
            ctx,
            "/v1beta/models",
            headers,
            http::Extensions::new(),
            vec![json!({"modelId":"ccs-t--m"})],
        )
        .await
        .unwrap();
        let (_, body) = json_of(result).await;
        assert_eq!(body["models"][0]["name"], "models/main");
        assert_eq!(body["models"][1]["name"], "models/ccs-t--m");
        // 普通路由由 CLI 自行回退，失败和成功也都只进入尝试明细。
        let get = |path: &str| {
            let req = http::Request::builder()
                .uri(path)
                .body(axum::body::Body::empty())
                .unwrap();
            handle_agy(State(state.clone()), req.uri().clone(), req)
        };
        let error = get("/agy/v1beta/models").await.unwrap_err();
        assert_eq!(map_proxy_error_to_status(&error), 500);
        let response = get("/agy/v1/models").await.unwrap();
        assert_eq!(json_of(response).await.1["data"][0]["id"], "main");
        server.abort();
        assert_eq!(
            state
                .db
                .get_usage_summary(None, None, Some("agy"), None, None)
                .unwrap()
                .total_requests,
            0
        );
        let attempts = state
            .db
            .get_request_logs(
                &crate::database::usage::LogFilters {
                    attempts: true,
                    ..Default::default()
                },
                0,
                10,
            )
            .unwrap();
        assert_eq!(attempts.total, 4);
        assert_eq!(
            attempts
                .data
                .iter()
                .filter(|a| a.http_status == Some(500) && a.outcome.as_deref() == Some("failed"))
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn agy_get_fallback_selects_the_generation_path_without_replaying_posts() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/strict/v4", listener.local_addr().unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls = seen.clone();
        let api = axum::Router::new().fallback(move |uri: http::Uri| {
            calls.lock().unwrap().push(uri.to_string());
            async move {
                match uri.path() {
                    "/strict/v4/v1/models" => {
                        let catalog = json!({
                            "data":[{"id":"ccs-bad"},{"id":"main"}], "next":"page2",
                            "models":[{"name":"models/main","inputTokenLimit":48000,"outputTokenLimit":32000}]
                        });
                        ([("x-page","next")],Json(catalog)).into_response()
                    }
                    "/strict/v4/v1/chat/completions" => Json(json!({"choices":[]})).into_response(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                }
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let state = proxy_state();
        state.config.write().await.enable_logging = true;
        let mut provider = crate::provider::Provider::with_id(
            "test".into(),
            "Test".into(),
            json!({"env":{"GEMINI_API_KEY":"test","GOOGLE_GEMINI_BASE_URL":base},"gateway":{"wireProtocol":"openai"}}),
            None,
        );
        let mut overrides = crate::provider::LocalProxyRequestOverrides::default();
        for i in 0..5 {
            overrides
                .headers
                .insert(format!("x-tenant-{i}"), "team".into());
        }
        provider.meta = Some(crate::provider::ProviderMeta {
            local_proxy_request_overrides: Some(overrides),
            ..Default::default()
        });
        state.db.save_provider(&AppType::Agy, &provider).unwrap();
        state
            .db
            .set_current_provider(&AppType::Agy, &provider.id)
            .unwrap();
        let send = |method: &str, path: &str| {
            let req = http::Request::builder()
                .uri(path)
                .method(method)
                .body(axum::body::Body::from(if method == "GET" {
                    ""
                } else {
                    r#"{"model":"main","messages":[]}"#
                }))
                .unwrap();
            handle_agy(State(state.clone()), req.uri().clone(), req)
        };
        let response = send("GET", "/agy/v1/models?limit=5").await.unwrap();
        assert_eq!(response.headers()["x-page"], "next");
        let (status, list) = json_of(response).await;
        assert_eq!(status, 200);
        assert_eq!(list["next"], "page2");
        assert_eq!(list["data"], json!([{"id":"main"}]));
        assert_eq!(list["models"][0]["inputTokenLimit"], 40000);
        assert_eq!(list["models"][0]["outputTokenLimit"], 20000);
        assert_eq!(
            send("POST", "/agy/v1/chat/completions")
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            state
                .db
                .get_usage_summary(None, None, Some("agy"), None, None)
                .unwrap()
                .total_requests,
            0
        );
        let mut other = provider.clone();
        other.id = "other".into();
        state.db.save_provider(&AppType::Agy, &other).unwrap();
        state
            .db
            .update_provider_sort_indexes(&AppType::Agy, &[(other.id.clone(), 1)])
            .unwrap();
        assert_eq!(
            send("POST", "/agy/v1/chat/completions")
                .await
                .unwrap()
                .status(),
            200
        );
        let mut changed = provider.clone();
        changed
            .meta
            .as_mut()
            .unwrap()
            .local_proxy_request_overrides
            .as_mut()
            .unwrap()
            .headers
            .insert("x-tenant-0".into(), "other".into());
        state.db.save_provider(&AppType::Agy, &changed).unwrap();
        assert!(send("POST", "/agy/v1/chat/completions").await.is_err());
        provider.settings_config["env"]["GEMINI_API_KEY"] = json!("updated");
        state.db.save_provider(&AppType::Agy, &provider).unwrap();
        assert!(send("POST", "/agy/v1/chat/completions").await.is_err());
        server.abort();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "/strict/v4/models?limit=5",
                "/strict/v4/v1/models?limit=5",
                "/strict/v4/v1/chat/completions",
                "/strict/v4/v1/chat/completions",
                "/strict/v4/chat/completions",
                "/strict/v4/chat/completions"
            ]
        );
    }

    #[tokio::test]
    async fn agy_model_list_cancel_during_body_read_closes_attempt() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let (headers_sent_tx, headers_sent_rx) = tokio::sync::oneshot::channel();
        let headers_sent = std::sync::Arc::new(tokio::sync::Mutex::new(Some(headers_sent_tx)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let api = axum::Router::new().fallback(move || {
            let headers_sent = headers_sent.clone();
            async move {
                let body = axum::body::Body::from_stream(async_stream::stream! {
                    if let Some(tx) = headers_sent.lock().await.take() {
                        let _ = tx.send(());
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    yield Ok::<_, std::io::Error>(Bytes::from_static(b"{}"));
                });
                axum::response::Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "application/json")
                    .body(body)
                    .unwrap()
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });

        let state = proxy_state();
        let provider = crate::provider::Provider::with_id(
            "agy-list".into(),
            "List".into(),
            json!({"env":{"GEMINI_API_KEY":"test","GOOGLE_GEMINI_BASE_URL":base},"gateway":{"wireProtocol":"genai"}}),
            None,
        );
        state.db.save_provider(&AppType::Agy, &provider).unwrap();
        state
            .db
            .set_current_provider(&AppType::Agy, &provider.id)
            .unwrap();

        let headers = axum::http::HeaderMap::new();
        let ctx = RequestContext::new(
            &state,
            &Value::Null,
            &headers,
            AppType::Agy,
            "AGY",
            "agy",
            None,
        )
        .await
        .unwrap();
        let task = tokio::spawn({
            let state = state.clone();
            async move {
                let _ = agy_upstream_model_list_with(
                    &state,
                    ctx,
                    "/v1beta/models",
                    headers,
                    http::Extensions::new(),
                    vec![],
                )
                .await;
            }
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), headers_sent_rx)
            .await
            .unwrap()
            .unwrap();
        task.abort();
        let _ = task.await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        server.abort();

        let rows = state
            .db
            .get_request_logs(
                &crate::database::usage::LogFilters {
                    attempts: true,
                    ..Default::default()
                },
                0,
                10,
            )
            .unwrap();
        assert_eq!(rows.data.len(), 1);
        assert_eq!(rows.data[0].outcome.as_deref(), Some("cancelled"));
    }

    #[test]
    fn decode_json_request_body_rejects_decompression_bomb_with_413() {
        use std::io::Write;

        let mut enc = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
        enc.write_all(&vec![b'0'; 2 * 1024 * 1024]).unwrap();
        let compressed = enc.finish().unwrap();
        assert!(compressed.len() < 4096, "bomb payload should stay tiny");

        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::CONTENT_ENCODING,
            axum::http::HeaderValue::from_static("zstd"),
        );

        let err =
            decode_json_request_body_with_limit(&mut headers, Bytes::from(compressed), 64 * 1024)
                .expect_err("decompression bomb must be rejected");
        assert!(matches!(err, ProxyError::RequestBodyTooLarge(65536)));
        assert_eq!(err.into_response().status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
}

/// Antigravity 路由模式的入口（`/agy/v1beta/*`、`/agy/v1/*`）：去掉 `/agy` 前缀后原样转给
/// 路由那家，genai 和 openai 两种协议都不转格式。
///
/// 路由那家限定了模型时，genai 的 `GET /v1beta/models` 由代理按那家的模型表现场回答：
/// 契约里不写 `models`（写了 agy 不再问上游，换一家就得改客户端文件），换路由时 agy
/// 下次刷新模型就看到新的一份。OpenAI 未配置模型表时，agy 会请求 /v1/models。
pub async fn handle_agy(
    State(state): State<ProxyState>,
    uri: axum::http::Uri,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    use crate::live::project::agy as agy_project;

    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let mut headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    let body_bytes = decode_json_request_body(&mut headers, body_bytes)?;
    let body: Value = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body_bytes)
            .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?
    };

    let mut body = body;
    let mut path = uri
        .path()
        .strip_prefix(agy_project::PROXY_PREFIX)
        .unwrap_or(uri.path())
        .to_string();
    // 聚合模型：先换成成员的上游模型名（可能还带着变体的 `@effort-<档位>`），下面再处理变体。
    let stack = match resolve_agy_stack_target(&state, &mut path, &mut body) {
        Ok(stack) => stack,
        Err(rejected) => return Ok(*rejected),
    };
    // 客户端选的模型（变体还带着 `@effort-<档位>`），用量的 `request_model` 记它，看得出选了哪档
    // （和会话导入一致）。genai 在路径里，openai 在请求体里。
    let client_model = if path.starts_with("/v1beta/") {
        crate::proxy::handler_context::extract_gemini_model_from_path(&path)
    } else {
        body.get("model")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    if let Some((rewritten, level)) =
        crate::proxy::providers::agy::rewrite_effort_variant(&path, &mut body)
    {
        log::debug!("[agy] effort variant {level}: {path} -> {rewritten}");
        path = rewritten;
    }
    let path = path.as_str();
    let genai = path.starts_with("/v1beta/");
    let endpoint = endpoint_with_query(&uri, path);

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        AppType::Agy,
        "Antigravity",
        "agy",
        stack,
    )
    .await?;
    // genai 发往上游的模型（改写后的路径里，变体已去掉标记）。请求体里没有 `model`，转发器
    // 取不到出站模型，用量按它记；`request_model` 是客户端选的（聚合请求留着 `ccs-` id）。
    let genai_upstream_model =
        genai.then(|| crate::proxy::handler_context::extract_gemini_model_from_path(path));
    if !ctx.is_stack {
        if let Some(model) = client_model {
            ctx.request_model = model;
        } else if genai {
            ctx.request_model = genai_upstream_model
                .clone()
                .flatten()
                .unwrap_or_else(|| "unknown".to_string());
        }
    }
    if genai {
        // 用量记成会话日志里的那一步，会话导入见到同 ID 就跳过（openai 请求没有会话标识，
        // 成功的不记，见 `log_usage_internal`）
        ctx.trace
            .set_usage_identity(crate::proxy::providers::agy::session_usage_id(path, &body));
    }

    if method == http::Method::GET
        && (path == "/v1beta/models"
            || (path == "/v1/models"
                && agy_project::row_wire_protocol(&ctx.provider.settings_config)
                    == agy_project::WIRE_OPENAI
                && agy_project::gateway_default_model(&ctx.provider.settings_config).is_none()))
    {
        // 聚合模式下其余成员的模型接在后面。路由那家没限定模型时，先照常取上游的列表再接。
        let stack_models = agy_stack_model_entries(&state);
        if genai {
            if let Some(mut list) = agy_project::genai_model_list(&ctx.provider.settings_config) {
                super::agy_catalog::append(&mut list, &stack_models);
                return Ok(Json(list).into_response());
            }
        }
        if !stack_models.is_empty() {
            return agy_upstream_model_list_with(
                &state,
                ctx,
                &endpoint,
                headers,
                extensions,
                stack_models,
            )
            .await;
        }
    }

    if method == http::Method::GET && matches!(path, "/v1/models" | "/v1beta/models") {
        return agy_route_catalog(&state, &mut ctx, endpoint, &headers, &extensions).await;
    }
    let is_stream = super::handler_context::is_stream_request(&AppType::Agy, path, &body);
    let providers = state
        .agy_catalog
        .generation_providers(ctx.get_providers(), genai);
    let forwarded = ctx
        .create_forwarder(&state)
        .forward_with_retry(
            &AppType::Agy,
            method,
            &endpoint,
            &body,
            headers,
            extensions,
            &providers,
        )
        .await;
    let mut result = match forwarded {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            // genai 请求体没有 `model`，失败行也要记上游名，不然会落回带 `@effort-<档位>` 的
            // `request_model`，按模型统计多出一行
            ctx.outbound_model = err
                .outbound_model
                .take()
                .or_else(|| genai_upstream_model.clone().flatten());
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return Err(err.error);
        }
    };

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result
        .outbound_model
        .take()
        .or_else(|| genai_upstream_model.flatten());
    ctx.provider = result.provider;
    let response = result.response;

    let parser = if genai {
        &GEMINI_PARSER_CONFIG
    } else {
        &OPENAI_PARSER_CONFIG
    };
    process_response(response, &ctx, &state, parser, is_stream, connection_guard).await
}

/// Antigravity 的聚合模型（`mode::stack`）：请求带 `ccs-<key>--<模型>` 时查出成员，把路径
/// （genai）或请求体的 `model`（openai）换成上游名。解不出来按客户端的协议直接返回错误，
/// 不回落到默认路由。普通模型名不读任何状态。
fn resolve_agy_stack_target(
    state: &ProxyState,
    path: &mut String,
    body: &mut Value,
) -> Result<Option<crate::mode::stack::StackTarget>, Box<axum::response::Response>> {
    use crate::mode::stack::{self, Decoded, Resolved};
    use crate::proxy::providers::agy;

    let Some(model) = agy::request_model_id(path, body) else {
        return Ok(None);
    };
    if matches!(stack::decode(&AppType::Agy, &model), Decoded::Plain) {
        return Ok(None);
    }
    let resolved = stack::resolve(
        &state.db,
        &crate::live::engine::DeviceStore::for_device(),
        &AppType::Agy,
        &model,
    )
    .map_err(|error| Box::new(ProxyError::DatabaseError(error.to_string()).into_response()))?;
    match resolved {
        Resolved::Plain => Ok(None),
        Resolved::Hit(target) => {
            *path = agy::replace_request_model(path, body, &target.upstream_model);
            Ok(Some(*target))
        }
        Resolved::Miss(miss) => {
            let message = miss.message(&model);
            log::warn!("[agy] {message}");
            // genai 用 Google API 的错误信封，openai 用 OpenAI 的
            let body = if path.starts_with("/v1beta/") {
                json!({"error": {"code": 400, "message": message, "status": "INVALID_ARGUMENT"}})
            } else {
                stack_miss_body(&AppType::Agy, &message)
            };
            Err(Box::new(
                (StatusCode::BAD_REQUEST, Json(body)).into_response(),
            ))
        }
    }
}

/// 先保留成员的契约条目，拿到默认供应商的响应后按其格式追加。
fn agy_stack_model_entries(state: &ProxyState) -> Vec<Value> {
    crate::mode::stack::agy_published_now(&state.db).unwrap_or_else(|error| {
        log::warn!("[agy] 读取聚合模型失败，只返回默认供应商的: {error}");
        Vec::new()
    })
}

/// 只给单路由的非标准版本地址试一次标准子目录，保留原始配置和查询串。
fn agy_nested_provider(ctx: &RequestContext, genai: bool) -> Option<crate::provider::Provider> {
    if ctx.get_providers().len() != 1 {
        return None;
    }
    let base = ctx
        .provider
        .settings_config
        .pointer("/env/GOOGLE_GEMINI_BASE_URL")?
        .as_str()?;
    let nested = crate::live::project::agy::gateway_api_bases(base, genai).1?;
    let mut provider = ctx.provider.clone();
    provider.settings_config["env"]["GOOGLE_GEMINI_BASE_URL"] = json!(nested);
    Some(provider)
}

fn reset_agy_lookup_trace(state: &ProxyState, ctx: &mut RequestContext) {
    ctx.trace =
        super::request_trace::RequestTrace::new(state.db.clone(), usage_logging_enabled(state));
    if ctx.session_client_provided {
        ctx.trace.set_session_id(ctx.session_id.clone());
    }
}

/// 普通路由和聚合都只在模型 GET 返回 404/405 时尝试标准子路径。
async fn agy_get_models(
    state: &ProxyState,
    ctx: &mut RequestContext,
    endpoint: &str,
    headers: &http::HeaderMap,
    extensions: &http::Extensions,
) -> Result<(super::forwarder::ForwardResult, bool), super::forwarder::ForwardError> {
    let mut nested = None;
    loop {
        let result = ctx
            .create_forwarder(state)
            .forward_with_retry(
                &AppType::Agy,
                http::Method::GET,
                endpoint,
                &Value::Null,
                headers.clone(),
                extensions.clone(),
                nested
                    .as_ref()
                    .map(std::slice::from_ref)
                    .unwrap_or_else(|| ctx.get_providers()),
            )
            .await;
        match result {
            Ok(result) => return Ok((result, nested.is_some())),
            Err(err) => {
                if nested.is_some() || !matches!(map_proxy_error_to_status(&err.error), 404 | 405) {
                    return Err(err);
                }
                let Some(provider) = agy_nested_provider(ctx, endpoint.starts_with("/v1beta/"))
                else {
                    return Err(err);
                };
                // 内部目录探测只保留尝试明细，不能增加正式请求数。
                ctx.trace
                    .finish_attempt_with_status(map_proxy_error_to_status(&err.error))
                    .await;
                reset_agy_lookup_trace(state, ctx);
                nested = Some(provider);
            }
        }
    }
}

/// 普通路由保留上游状态、分页和非目录正文。成功解析后才记住生成地址。
async fn agy_route_catalog(
    state: &ProxyState,
    ctx: &mut RequestContext,
    mut endpoint: String,
    request_headers: &http::HeaderMap,
    extensions: &http::Extensions,
) -> Result<axum::response::Response, ProxyError> {
    let genai = endpoint.starts_with("/v1beta/");
    let mut pages = crate::services::model_fetch::CatalogPages::new(&endpoint);
    let timeout = if ctx.app_config.auto_failover_enabled {
        std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
    } else {
        std::time::Duration::ZERO
    };
    loop {
        let (result, nested) =
            match agy_get_models(state, ctx, &endpoint, request_headers, extensions).await {
                Ok(result) => result,
                Err(err) => {
                    ctx.trace
                        .finish_attempt_with_status(map_proxy_error_to_status(&err.error))
                        .await;
                    return Err(err.error);
                }
            };
        let (mut headers, status, bytes) = ctx
            .trace
            .response_result(read_decoded_body(result.response, ctx.tag, timeout))
            .await?;
        strip_hop_by_hop_response_headers(&mut headers);
        let mut response = if let Some(mut list) =
            super::agy_catalog::normalize_catalog(&bytes, genai)
                .filter(|_| status.is_success() && get_content_encoding(&headers).is_none())
        {
            if let Some(next) =
                super::agy_catalog::skip_empty_page(&mut pages, &endpoint, &mut list)
            {
                ctx.trace.finish_attempt_with_status(status.as_u16()).await;
                reset_agy_lookup_trace(state, ctx);
                endpoint = next;
                continue;
            }
            state.agy_catalog.remember_base(ctx, genai, nested);
            strip_entity_headers_for_rebuilt_body(&mut headers);
            headers.remove(http::header::ETAG);
            headers.remove("content-md5");
            headers.insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("application/json"),
            );
            Json(list).into_response()
        } else {
            axum::response::Response::new(axum::body::Body::from(bytes))
        };
        *response.status_mut() = status;
        *response.headers_mut() = headers;
        ctx.trace.finish_attempt_with_status(status.as_u16()).await;
        return Ok(response);
    }
}

async fn agy_upstream_model_list_with(
    state: &ProxyState,
    ctx: RequestContext,
    endpoint: &str,
    headers: http::HeaderMap,
    extensions: http::Extensions,
    stack_models: Vec<Value>,
) -> Result<axum::response::Response, ProxyError> {
    let key = super::agy_catalog::query_key(&ctx, endpoint, &headers, &stack_models);
    let proxy = state.clone();
    let endpoint = endpoint.to_owned();
    let bytes = state
        .agy_catalog
        .lookup(key, async move {
            let mut list = agy_fetch_catalog(proxy, ctx, endpoint, headers, extensions).await;
            // agy 未指定模型时会选跨页第一项。所有上游模型之后只追加一次成员。
            if list.get("nextPageToken").is_none() {
                super::agy_catalog::append(&mut list, &stack_models);
            }
            Bytes::from(serde_json::to_vec(&list).expect("serializable model catalog"))
        })
        .await;
    Ok(([(http::header::CONTENT_TYPE, "application/json")], bytes).into_response())
}

/// 过早降级会改变客户端默认选中的供应商。候选、跳过空页和读取正文共用时限。
const AGY_MODEL_LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn agy_fetch_catalog(
    state: ProxyState,
    mut ctx: RequestContext,
    endpoint: String,
    headers: http::HeaderMap,
    extensions: http::Extensions,
) -> Value {
    let deadline = tokio::time::Instant::now() + AGY_MODEL_LIST_TIMEOUT;
    let genai = endpoint.starts_with("/v1beta/");
    let mut compat = genai.then(|| super::agy_catalog::compat_endpoint(&endpoint));
    let mut pages = crate::services::model_fetch::CatalogPages::new(&endpoint);
    let mut pending_page = Some(endpoint);
    let mut first = true;
    while let Some(path) = pending_page.take().or_else(|| compat.take()) {
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        if !first {
            reset_agy_lookup_trace(&state, &mut ctx);
        }
        first = false;
        let result = tokio::time::timeout_at(
            deadline,
            agy_get_models(&state, &mut ctx, &path, &headers, &extensions),
        )
        .await;
        let (response, nested) = match result {
            Ok(Ok(result)) => result,
            Ok(Err(err)) => {
                let status = map_proxy_error_to_status(&err.error);
                ctx.trace.finish_attempt_with_status(status).await;
                // GenAI 的 OpenAI 兼容目录独立于标准版本子路径。鉴权和限流错误不再探测。
                if !matches!(status, 404 | 405 | 500..=599) {
                    break;
                }
                continue;
            }
            Err(_) => break, // Cancellation before headers is handled by the forwarder.
        };
        let decoded = ctx
            .trace
            .response_result(async {
                tokio::time::timeout_at(
                    deadline,
                    read_decoded_body(response.response, ctx.tag, std::time::Duration::ZERO),
                )
                .await
                .map_err(|_| ProxyError::Timeout("Model list body timeout".into()))?
            })
            .await;
        // response_result 已经结算读取失败的尝试。
        let Ok((_, status, bytes)) = decoded else {
            continue;
        };
        let models = if pages.is_continuation() {
            super::agy_catalog::normalize_catalog(&bytes, genai)
        } else {
            super::agy_catalog::normalize(&bytes, genai)
        };
        if let Some(mut models) = models.filter(|_| status.is_success()) {
            ctx.trace.finish_attempt().await;
            if let Some(next) = super::agy_catalog::skip_empty_page(&mut pages, &path, &mut models)
            {
                // 已从有效目录开始翻页，后续失败也不能回到另一目录的首页。
                compat = None;
                pending_page = Some(next);
                continue;
            }
            if path.starts_with("/v1beta/") == genai {
                state.agy_catalog.remember_base(&ctx, genai, nested);
            }
            return models;
        }
        ctx.trace.fail("failed", 502, "Invalid upstream model list");
        ctx.trace.finish_attempt_with_status(502).await;
    }
    if genai {
        json!({"models":[]})
    } else {
        json!({"object":"list","data":[],"models":[]})
    }
}
