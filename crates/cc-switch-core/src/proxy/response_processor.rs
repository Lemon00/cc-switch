//! 响应处理器模块
//!
//! 统一处理流式和非流式 API 响应

use super::{
    content_encoding::{decompress_body_with_limit, get_content_encoding, DecompressError},
    forwarder::ActiveConnectionGuard,
    handler_config::{StreamUsageEventFilter, UsageParserConfig},
    handler_context::{RequestContext, StreamingTimeoutConfig},
    hyper_client::{ProxyResponse, MAX_RESPONSE_BODY_BYTES},
    server::ProxyState,
    sse::{strip_sse_field, SseBuffer},
    usage::parser::TokenUsage,
    ProxyError,
};
use crate::database::PRICING_SOURCE_REQUEST;
use axum::http::{header::HeaderMap, HeaderName};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use serde_json::Value;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::Duration,
};
use tokio::sync::Mutex;

// ============================================================================
// 响应头处理
// ============================================================================

/// RFC 2616 / RFC 7230 中定义的不应被代理继续转发的响应头。
const HOP_BY_HOP_RESPONSE_HEADERS: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "trailers",
    "transfer-encoding",
    "upgrade",
];

/// 移除响应侧 hop-by-hop 头，以及 `Connection` 中点名的扩展头。
pub fn strip_hop_by_hop_response_headers(headers: &mut HeaderMap) {
    let connection_listed_headers: Vec<HeaderName> = headers
        .get_all(axum::http::header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .filter_map(|name| HeaderName::from_bytes(name.as_bytes()).ok())
        .collect();

    for name in HOP_BY_HOP_RESPONSE_HEADERS {
        headers.remove(*name);
    }

    for name in connection_listed_headers {
        headers.remove(name);
    }
}

/// 移除在重建响应体后会失真的实体头。
pub fn strip_entity_headers_for_rebuilt_body(headers: &mut HeaderMap) {
    headers.remove(axum::http::header::CONTENT_ENCODING);
    headers.remove(axum::http::header::CONTENT_LENGTH);
    headers.remove(axum::http::header::TRANSFER_ENCODING);
}

/// 读取响应体并在需要时解压，确保 headers 与返回 body 一致。
///
/// `body_timeout`: 整包超时。当非零时用 `tokio::time::timeout` 包住 `.bytes()` 调用，
/// 防止上游发完响应头后卡住 body 导致请求永远挂住。
/// 传入 `Duration::ZERO` 表示不启用超时（故障转移关闭时）。
pub async fn read_decoded_body(
    response: ProxyResponse,
    tag: &str,
    body_timeout: Duration,
) -> Result<(HeaderMap, http::StatusCode, Bytes), ProxyError> {
    let mut headers = response.headers().clone();
    let status = response.status();
    let bytes_future = response.bytes_with_limit(MAX_RESPONSE_BODY_BYTES);
    let raw_bytes = if body_timeout.is_zero() {
        bytes_future.await?
    } else {
        tokio::time::timeout(body_timeout, bytes_future)
            .await
            .map_err(|_| {
                ProxyError::Timeout(format!(
                    "响应体读取超时: {}s（上游发完响应头后 body 未到达）",
                    body_timeout.as_secs()
                ))
            })??
    };

    log::debug!(
        "[{tag}] 已接收上游响应体: status={}, bytes={}, headers={}",
        status.as_u16(),
        raw_bytes.len(),
        format_headers(&headers)
    );

    let mut body_bytes = raw_bytes.clone();
    let mut decoded = false;

    if let Some(encoding) = get_content_encoding(&headers) {
        log::debug!("[{tag}] 解压非流式响应: content-encoding={encoding}");
        match decompress_body_with_limit(&encoding, &raw_bytes, MAX_RESPONSE_BODY_BYTES) {
            Ok(Some(decompressed)) => {
                // 解码器在预算耗尽处即截停，此处必然 ≤ MAX_RESPONSE_BODY_BYTES
                body_bytes = Bytes::from(decompressed);
                decoded = true;
            }
            // 不支持的编码：原样透传且保留 content-encoding 头，
            // 让下游诊断/客户端知道这仍是压缩字节
            Ok(None) => {}
            Err(DecompressError::TooLarge { .. }) => {
                return Err(ProxyError::ResponseBodyTooLarge(MAX_RESPONSE_BODY_BYTES));
            }
            Err(DecompressError::Io(e)) => {
                log::warn!("[{tag}] 解压失败 ({encoding}): {e}，使用原始数据");
            }
        }
    }

    if decoded {
        strip_entity_headers_for_rebuilt_body(&mut headers);
    }

    Ok((headers, status, body_bytes))
}

// ============================================================================
// 公共接口
// ============================================================================

/// 检测响应是否为 SSE 流式响应
///
/// 上游标了 `text/event-stream` 就是流；客户端要的是流（`request_is_stream`）、
/// 上游 2xx 却完全不带 Content-Type 时也按流处理。chatgpt.com 的 Codex
/// Responses 回包就不带这个头：当成整包读会把实时输出攒到回合结束才一次性
/// 交给客户端，SSE 文本按 JSON 解析失败，用量记成 0（会话日志导入随之去重
/// 不上，同一回合出现两行）。只认“缺头”，不认任意非 JSON：网关忽略
/// `stream: true`、回一个标成 `text/plain` 的 JSON 时，仍按整包解析用量。
#[inline]
pub fn is_sse_response(response: &ProxyResponse, request_is_stream: bool) -> bool {
    response.is_sse()
        || (request_is_stream
            && response.status().is_success()
            && response.content_type().is_none())
}

/// 处理流式响应
pub async fn handle_streaming(
    response: ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    parser_config: &UsageParserConfig,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Response {
    let status = response.status();
    log::debug!(
        "[{}] 已接收上游流式响应: status={}, headers={}",
        ctx.tag,
        status.as_u16(),
        format_headers(response.headers())
    );
    // 检查流式响应是否被压缩（SSE 通常不压缩，如果压缩则 SSE 解析会失败）
    let stream_content_encoding = get_content_encoding(response.headers());
    if let Some(encoding) = stream_content_encoding.as_deref() {
        log::warn!(
            "[{}] 流式响应含 content-encoding={encoding}，SSE 解析可能失败。\
             上游在 accept-encoding 透传后压缩了 SSE 流；model 回写对该流跳过。",
            ctx.tag
        );
    }

    let mut response_headers = response.headers().clone();
    strip_hop_by_hop_response_headers(&mut response_headers);
    // 让 HTTP 层轮询到 EOF，透传流才能处理最后的事件并完成用量记录。
    // 否则 Hyper 发送满 Content-Length 就会释放流，触发取消保护。
    response_headers.remove(http::header::CONTENT_LENGTH);

    // Claude /v1/messages 透传：把响应 model 回写为客户端请求 model。rewrite 会改变
    // SSE 字节数，必须剥掉 Content-Length 等实体头，否则下游按旧长度截断/挂起。
    // 压缩流的字节不是明文 SSE，按 UTF-8 事件边界重写会产出带 content-encoding 的
    // 损坏文本；此时退回原样透传，而不是重写。
    let force_response_model = if status.is_success() && stream_content_encoding.is_none() {
        super::model_mapper::force_response_model_for_request(&ctx.app_type, &ctx.request_model)
            .map(str::to_string)
    } else {
        None
    };
    if force_response_model.is_some() {
        strip_entity_headers_for_rebuilt_body(&mut response_headers);
    }

    let mut builder = axum::response::Response::builder().status(status);

    // 复制响应头
    for (key, value) in &response_headers {
        builder = builder.header(key, value);
    }

    // 创建字节流
    let stream = response.bytes_stream();

    // 创建使用量收集器；关闭 usage logging 时不要在流式热路径上解析每个 SSE event。
    let usage_collector = create_usage_collector(ctx, state, status.as_u16(), parser_config);

    // 获取流式超时配置
    let timeout_config = ctx.streaming_timeout_config();

    // 创建带日志和超时的透传流
    let logged_stream = create_logged_passthrough_stream(
        stream,
        ctx.tag,
        usage_collector,
        timeout_config,
        connection_guard,
    );

    let logged_stream = rewrite_claude_response_stream(logged_stream, force_response_model);
    let body = axum::body::Body::from_stream(logged_stream);
    match builder.body(body) {
        Ok(resp) => resp,
        Err(e) => {
            log::error!("[{}] 构建流式响应失败: {e}", ctx.tag);
            ProxyError::Internal(format!("Failed to build streaming response: {e}")).into_response()
        }
    }
}

/// 处理非流式响应
pub async fn handle_non_streaming(
    response: ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    parser_config: &UsageParserConfig,
    // guard 在函数 scope 内持有，整包响应读取完成后随函数返回一并 drop
    _connection_guard: Option<ActiveConnectionGuard>,
) -> Result<Response, ProxyError> {
    // 整包超时：仅在故障转移开启且配置值非零时生效
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            Duration::ZERO
        };
    let (mut response_headers, status, body_bytes) = ctx
        .trace
        .response_result(read_decoded_body(response, ctx.tag, body_timeout))
        .await?;
    strip_hop_by_hop_response_headers(&mut response_headers);

    log::debug!(
        "[{}] 上游响应体已接收: bytes={} (content omitted)",
        ctx.tag,
        body_bytes.len()
    );

    let log_usage = usage_logging_enabled(state);
    let force_response_model = (status.is_success()
        && get_content_encoding(&response_headers).is_none())
    .then(|| {
        super::model_mapper::force_response_model_for_request(&ctx.app_type, &ctx.request_model)
    })
    .flatten();
    // 用量统计先读取上游模型，再在同一棵 JSON 上回写客户端模型。
    // 两者都不需要时直接透传；解析失败也不重复尝试或重建原始字节。
    let mut json_value = if log_usage || force_response_model.is_some() {
        serde_json::from_slice::<Value>(&body_bytes).ok()
    } else {
        None
    };
    if log_usage {
        if let Some(json_value) = json_value.as_ref() {
            // 解析使用量
            if let Some(usage) = (parser_config.response_parser)(json_value) {
                // 归因优先级：usage 解析出的模型 → 响应 model 字段 → 映射后的出站
                // 模型（路由接管真值）→ 客户端请求模型。空字符串视为缺失。
                let model = usage
                    .model
                    .clone()
                    .filter(|m| !m.is_empty())
                    .or_else(|| {
                        json_value
                            .get("model")
                            .and_then(|m| m.as_str())
                            .filter(|m| !m.is_empty())
                            .map(str::to_string)
                    })
                    .or_else(|| ctx.outbound_model.clone())
                    .unwrap_or_else(|| ctx.request_model.clone());

                spawn_log_usage(
                    state,
                    ctx,
                    super::usage::codex_pricing::response_tier(&json_value)
                        .unwrap_or(ctx.requested_fast),
                    usage,
                    &model,
                    &ctx.request_model,
                    status.as_u16(),
                    false,
                );
            } else {
                let model = json_value
                    .get("model")
                    .and_then(|m| m.as_str())
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
                    .or_else(|| ctx.outbound_model.clone())
                    .unwrap_or_else(|| ctx.request_model.clone());
                spawn_log_usage(
                    state,
                    ctx,
                    false,
                    TokenUsage::default(),
                    &model,
                    &ctx.request_model,
                    status.as_u16(),
                    false,
                );
                log::debug!(
                    "[{}] 未能解析 usage 信息，跳过记录",
                    parser_config.app_type_str
                );
            }
        } else {
            log::debug!(
                "[{}] <<< 响应 (非 JSON): {} bytes",
                ctx.tag,
                body_bytes.len()
            );
            spawn_log_usage(
                state,
                ctx,
                false,
                TokenUsage::default(),
                ctx.outbound_model.as_deref().unwrap_or(&ctx.request_model),
                &ctx.request_model,
                status.as_u16(),
                false,
            );
        }
    } else {
        if ctx.trace.enabled() {
            ctx.trace.finish_attempt_with_status(status.as_u16()).await;
        }
        log::debug!("[{}] usage logging 已关闭，跳过非流式 usage 解析", ctx.tag);
    }

    // Claude /v1/messages 透传：在 usage 解析之后把响应 model 写回客户端请求模型，
    // 避免 Claude Code 因 message.model 与本轮请求 model 不一致而剥离带 signature 的 thinking。
    let mut body_bytes = body_bytes;
    if let Some(client_model) = force_response_model {
        if let Some(json_value) = json_value.as_mut() {
            if super::model_mapper::rewrite_anthropic_response_model(json_value, client_model) {
                match serde_json::to_vec(json_value) {
                    Ok(rewritten) => {
                        log::debug!(
                            "[{}] response model rewritten to client request model={}",
                            ctx.tag,
                            client_model
                        );
                        body_bytes = Bytes::from(rewritten);
                        strip_entity_headers_for_rebuilt_body(&mut response_headers);
                    }
                    Err(e) => {
                        log::warn!(
                            "[{}] failed to serialize rewritten response model body: {e}",
                            ctx.tag
                        );
                    }
                }
            }
        }
    }

    // 构建响应
    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }

    let body = axum::body::Body::from(body_bytes);
    builder.body(body).map_err(|e| {
        log::error!("[{}] 构建响应失败: {e}", ctx.tag);
        ProxyError::Internal(format!("Failed to build response: {e}"))
    })
}

/// 通用响应处理入口
///
/// 根据响应类型自动选择流式或非流式处理
pub async fn process_response(
    response: ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    parser_config: &UsageParserConfig,
    request_is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<Response, ProxyError> {
    if is_sse_response(&response, request_is_stream) {
        Ok(handle_streaming(response, ctx, state, parser_config, connection_guard).await)
    } else {
        handle_non_streaming(response, ctx, state, parser_config, connection_guard).await
    }
}

// ============================================================================
// SSE 使用量收集器
// ============================================================================

type UsageCallbackWithTiming = Arc<dyn Fn(Vec<Value>, Option<u64>) + Send + Sync + 'static>;

/// SSE 使用量收集器
#[derive(Clone)]
pub struct SseUsageCollector {
    inner: Arc<SseUsageCollectorInner>,
    trace: Option<Arc<super::request_trace::RequestTrace>>,
}

/// 流式 usage 事件上限，防止异常上游撑爆内存。
const MAX_SSE_USAGE_EVENTS: usize = 256;

struct SseUsageCollectorInner {
    events: Mutex<Vec<Value>>,
    first_output_time: OnceLock<std::time::Instant>,
    start_time: std::time::Instant,
    on_complete: UsageCallbackWithTiming,
    should_collect: Option<StreamUsageEventFilter>,
    /// 观察的流是不是转换层合成的（上游格式与客户端格式不同）。
    converted_stream: bool,
    finished: AtomicBool,
    expects_terminal: AtomicBool,
    saw_terminal: AtomicBool,
}

/// 从 SSE chunk 的 error 字段提取可报告的错误消息。占位形状（空对象、空消息、
/// false、空字符串等，常见于 OpenAI 兼容网关每 chunk 附带的 error 字段）返回
/// None——不应据此判定整条流失败（否则会把成功流误杀成 422，C12/C2234 目标人群）。
pub(super) fn error_event_message(error: &Value) -> Option<String> {
    if let Some(msg) = error.get("message").and_then(|m| m.as_str()) {
        return (!msg.is_empty()).then(|| msg.to_string());
    }
    if let Some(s) = error.as_str() {
        return (!s.is_empty()).then(|| s.to_string());
    }
    None
}

impl SseUsageCollector {
    pub fn with_trace(mut self, trace: Arc<super::request_trace::RequestTrace>) -> Self {
        self.trace = Some(trace);
        self
    }
    fn fail(&self, outcome: &str, status: u16, message: &str) {
        if let Some(trace) = &self.trace {
            trace.fail(outcome, status, message);
        }
    }
    /// 创建使用量收集器；`should_collect` 用来在 hot path 跳过与 usage 无关的事件。
    pub fn new(
        start_time: std::time::Instant,
        should_collect: Option<StreamUsageEventFilter>,
        callback: impl Fn(Vec<Value>, Option<u64>) + Send + Sync + 'static,
    ) -> Self {
        Self::build(start_time, should_collect, false, callback)
    }

    /// 观察转换层合成的流时用它（例如 OpenAI Chat 上游转成 Anthropic 给 Claude Code）。
    ///
    /// 转换器只在拿到可见内容时才合成内容帧：上游先做隐藏推理时，合成流里第一个
    /// 内容帧要等推理结束、正文开始才出现，而输出 token（分子）仍含全部推理 token。
    /// 按内容帧算首字会把推理时间扣出生成窗口，速度虚高好几倍。所以转换流沿用
    /// 「第一个非元数据事件」的计时，推理时间留在分母里。
    pub fn new_for_converted_stream(
        start_time: std::time::Instant,
        should_collect: Option<StreamUsageEventFilter>,
        callback: impl Fn(Vec<Value>, Option<u64>) + Send + Sync + 'static,
    ) -> Self {
        Self::build(start_time, should_collect, true, callback)
    }

    fn build(
        start_time: std::time::Instant,
        should_collect: Option<StreamUsageEventFilter>,
        converted_stream: bool,
        callback: impl Fn(Vec<Value>, Option<u64>) + Send + Sync + 'static,
    ) -> Self {
        let on_complete: UsageCallbackWithTiming = Arc::new(callback);
        Self {
            trace: None,
            inner: Arc::new(SseUsageCollectorInner {
                events: Mutex::new(Vec::new()),
                first_output_time: OnceLock::new(),
                start_time,
                on_complete,
                should_collect,
                converted_stream,
                finished: AtomicBool::new(false),
                expects_terminal: AtomicBool::new(false),
                saw_terminal: AtomicBool::new(false),
            }),
        }
    }

    pub fn should_collect(&self, data: &str) -> bool {
        self.inner
            .should_collect
            .map(|filter| filter(data))
            .unwrap_or(true)
    }

    /// 观察一行 SSE data，记下首个输出事件的时间（`first_token_ms`）。
    ///
    /// 必须对每一行 data 调用，不能只看 usage 过滤器收下的事件：过滤器只挑带
    /// usage 的事件，上游的开头事件不带 usage 时，首个被收下的就是结尾的
    /// completed，生成时长被压到几毫秒，TPS 随之虚高。
    pub fn observe_data(&self, event_name: Option<&str>, data: &str) {
        // Inspect termination before the usage/output filters: error and stop
        // events often contain neither tokens nor visible output.
        if data.trim() == "[DONE]" {
            self.inner.saw_terminal.store(true, Ordering::Relaxed);
        } else if let Ok(value) = serde_json::from_str::<Value>(data) {
            let kind = value
                .get("type")
                .and_then(Value::as_str)
                .or(event_name)
                .unwrap_or("");
            if kind.starts_with("response.") || kind.starts_with("message_") {
                self.inner.expects_terminal.store(true, Ordering::Relaxed);
            }
            if matches!(
                kind,
                "message_stop" | "response.completed" | "response.incomplete"
            ) {
                self.inner.saw_terminal.store(true, Ordering::Relaxed);
            }
            if kind == "error"
                || kind == "response.failed"
                || event_name.is_some_and(|name| name.eq_ignore_ascii_case("error"))
                || value.get("error").and_then(error_event_message).is_some()
            {
                self.inner.saw_terminal.store(true, Ordering::Relaxed);
                self.fail("upstream_error", 502, &value.to_string());
            }
        }
        if self.inner.first_output_time.get().is_some() {
            return;
        }
        let starts_output = if self.inner.converted_stream {
            sse_data_is_non_metadata_event(event_name, data)
        } else {
            sse_data_starts_output(event_name, data)
        };
        if starts_output {
            let _ = self.inner.first_output_time.set(std::time::Instant::now());
        }
    }

    /// 推送 SSE 事件
    pub async fn push(&self, event: Value) {
        let mut events = self.inner.events.lock().await;
        if events.len() >= MAX_SSE_USAGE_EVENTS {
            let drop = events.len() - MAX_SSE_USAGE_EVENTS + 1;
            events.drain(32..32 + drop);
        }
        events.push(event);
    }

    /// 完成收集并触发回调
    pub async fn finish(&self) {
        if self.inner.finished.swap(true, Ordering::SeqCst) {
            return;
        }

        // The callback owns completion, including the no-usage case. Publishing
        // completed before the write would expose an AGY attempt without its key.
        let events = {
            let mut guard = self.inner.events.lock().await;
            std::mem::take(&mut *guard)
        };

        let first_token_ms = self
            .inner
            .first_output_time
            .get()
            .map(|t| (*t - self.inner.start_time).as_millis() as u64);

        (self.inner.on_complete)(events, first_token_ms);
    }
}

/// 转换流的首字判定：跳过只宣告响应开始或保活的元数据事件，其余非空事件都算
/// （见 [`SseUsageCollector::new_for_converted_stream`]）。Chat Completions / Gemini 的
/// 分块没有事件类型，一律算。
fn sse_data_is_non_metadata_event(event_name: Option<&str>, data: &str) -> bool {
    let data = data.trim();
    if data.is_empty() || data == "[DONE]" {
        return false;
    }
    let event_type = match event_name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => name.to_string(),
        None => serde_json::from_str::<Value>(data)
            .ok()
            .and_then(|value| value.get("type")?.as_str().map(str::to_string))
            .unwrap_or_default(),
    };
    !matches!(
        event_type.as_str(),
        "response.created" | "response.in_progress" | "ping" | "keepalive"
    )
}

/// 判断 JSON 值是否包含实际内容（过滤 `null`、`""`、`[]`、`{}`）。
fn json_value_non_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        Some(_) => true,
    }
}

/// 判断一行 SSE data 是否标志着模型开始输出（按协议识别真实内容帧，跳过元数据/空壳帧）：
/// - Anthropic：跳过 `message_start`、`ping`、空 `content_block_start(text)`、`message_delta`/`stop`；
///   在 `content_block_delta` 含非空 `text`/`thinking`/`partial_json`，或 `content_block_start`
///   宣告 `tool_use`/`server_tool_use`/`thinking`/`redacted_thinking`（或含非空 `text`）时触发。
/// - OpenAI Responses：跳过 `response.created`/`in_progress`/`content_part.added`/`completed`/`failed`
///   及 `output_item.added(message)`；在内容/推理/工具参数 delta 非空，或 `output_item.added`
///   为 `function_call`/`custom_tool_call`/`reasoning` 时触发。
/// - OpenAI Chat Completions：跳过空 `choices: []` 与不含 `delta` 的 usage 尾块；
///   保留 `delta.role`（与 `content`/`refusal`/`reasoning_content`/`reasoning`/`tool_calls`/`function_call`
///   并列触发），避免隐藏推理模型在推理前先发 role 首块时把思考耗时扣除、却在 `completion_tokens`
///   中仍计入推理 token 而导致速度虚高（见 #9858）。
/// - Gemini：仅在 `candidates[*].content.parts[*]` 含非空 `text` 或 `functionCall` 时触发。
fn sse_data_starts_output(event_name: Option<&str>, data: &str) -> bool {
    let data = data.trim();
    if data.is_empty() || data == "[DONE]" {
        return false;
    }
    let Ok(value) = serde_json::from_str::<Value>(data) else {
        return false;
    };

    let event_type = value
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| event_name.map(str::trim).filter(|name| !name.is_empty()))
        .unwrap_or("");

    match event_type {
        // Anthropic Messages SSE
        "content_block_delta" => {
            let Some(delta) = value.get("delta") else {
                return false;
            };
            json_value_non_empty(delta.get("text"))
                || json_value_non_empty(delta.get("thinking"))
                || json_value_non_empty(delta.get("partial_json"))
        }
        "content_block_start" => {
            let Some(block) = value.get("content_block") else {
                return false;
            };
            matches!(
                block.get("type").and_then(Value::as_str),
                Some("tool_use" | "server_tool_use" | "thinking" | "redacted_thinking")
            ) || json_value_non_empty(block.get("text"))
        }
        "message_start" | "message_delta" | "message_stop" | "content_block_stop" | "ping"
        | "keepalive" | "error" => false,

        // OpenAI Responses SSE
        "response.output_text.delta"
        | "response.refusal.delta"
        | "response.reasoning.delta"
        | "response.reasoning_text.delta"
        | "response.reasoning_summary_text.delta"
        | "response.function_call_arguments.delta"
        | "response.custom_tool_call_input.delta" => json_value_non_empty(value.get("delta")),
        "response.output_item.added" => matches!(
            value.pointer("/item/type").and_then(Value::as_str),
            Some("function_call" | "custom_tool_call" | "reasoning")
        ),
        other if other.starts_with("response.") => false,

        // OpenAI Chat Completions & Gemini SSE (and untyped chunks)
        _ => {
            if let Some(choices) = value.get("choices").and_then(Value::as_array) {
                return choices.iter().any(|choice| {
                    let Some(delta) = choice.get("delta") else {
                        return false;
                    };
                    json_value_non_empty(delta.get("role"))
                        || json_value_non_empty(delta.get("content"))
                        || json_value_non_empty(delta.get("refusal"))
                        || json_value_non_empty(delta.get("reasoning_content"))
                        || json_value_non_empty(delta.get("reasoning"))
                        || json_value_non_empty(delta.get("tool_calls"))
                        || json_value_non_empty(delta.get("function_call"))
                });
            }
            if let Some(candidates) = value.get("candidates").and_then(Value::as_array) {
                return candidates.iter().any(|candidate| {
                    candidate
                        .pointer("/content/parts")
                        .and_then(Value::as_array)
                        .is_some_and(|parts| {
                            parts.iter().any(|part| {
                                json_value_non_empty(part.get("text"))
                                    || json_value_non_empty(part.get("functionCall"))
                            })
                        })
                });
            }
            false
        }
    }
}

struct SseUsageFinishGuard {
    collector: Option<SseUsageCollector>,
}

impl SseUsageFinishGuard {
    fn new(collector: SseUsageCollector) -> Self {
        Self {
            collector: Some(collector),
        }
    }

    fn disarm(&mut self) {
        self.collector = None;
    }
}

impl Drop for SseUsageFinishGuard {
    fn drop(&mut self) {
        if let Some(collector) = self.collector.take() {
            if !collector.inner.finished.load(Ordering::SeqCst) {
                collector.fail("cancelled", 499, "Client stopped consuming the response");
            }
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    collector.finish().await;
                });
            } else {
                log::warn!("SSE 用量收尾保护触发时 Tokio runtime 不可用，跳过异步 finish");
            }
        }
    }
}

// ============================================================================
// 内部辅助函数
// ============================================================================

/// A recording switch can be turned off between the forwarder and the body.
/// Close the already recorded attempt without collecting any more usage.
pub(super) fn collect_stream_usage(ctx: &RequestContext, state: &ProxyState) -> bool {
    let enabled = usage_logging_enabled(state);
    if !enabled && ctx.trace.enabled() {
        let trace = ctx.trace.clone();
        tokio::spawn(async move {
            trace.finish_attempt().await;
        });
    }
    enabled
}

/// 创建使用量收集器
pub fn create_usage_collector(
    ctx: &RequestContext,
    state: &ProxyState,
    status_code: u16,
    parser_config: &UsageParserConfig,
) -> Option<SseUsageCollector> {
    if !collect_stream_usage(ctx, state) {
        return None;
    }

    let state = state.clone();
    let provider_id = ctx.provider.id.clone();
    let request_model = ctx.request_model.clone();
    // 流式事件缺失模型名时的归因兜底：映射后的出站模型（路由接管真值）优先，
    // 其次才是客户端请求别名
    let fallback_model = ctx
        .outbound_model
        .clone()
        .unwrap_or_else(|| ctx.request_model.clone());
    let app_type_str = ctx.app_type_str;
    let start_time = ctx.start_time;
    let requested_fast = ctx.requested_fast;
    let stream_parser = parser_config.stream_parser;
    let model_extractor = parser_config.model_extractor;
    let session_id = ctx.usage_session_id();
    let trace = ctx.trace.clone();

    Some(
        SseUsageCollector::new(
            start_time,
            parser_config.stream_event_filter,
            move |events, first_token_ms| {
                let fast = super::usage::codex_pricing::stream_fast(&events, requested_fast);
                let usage = stream_parser(&events).unwrap_or_default();
                let model = model_extractor(&events, &fallback_model);
                let latency_ms = start_time.elapsed().as_millis() as u64;

                let state = state.clone();
                let provider_id = provider_id.clone();
                let session_id = session_id.clone();
                let trace = trace.clone();
                let request_model = request_model.clone();
                let outbound_model = fallback_model.clone();

                tokio::spawn(async move {
                    log_usage_internal(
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
                        true, // is_streaming
                        status_code,
                        session_id,
                    )
                    .await;
                });
            },
        )
        .with_trace(ctx.trace.clone()),
    )
}

/// 异步记录使用量
#[allow(clippy::too_many_arguments)]
fn spawn_log_usage(
    state: &ProxyState,
    ctx: &RequestContext,
    fast: bool,
    usage: TokenUsage,
    model: &str,
    request_model: &str,
    status_code: u16,
    is_streaming: bool,
) {
    let state = state.clone();
    let provider_id = ctx.provider.id.clone();
    let app_type_str = ctx.app_type_str.to_string();
    let model = model.to_string();
    let request_model = request_model.to_string();
    // 「按请求计价」模式的锚点：映射后的出站模型，无映射时等于 request_model
    let outbound_model = ctx
        .outbound_model
        .clone()
        .unwrap_or_else(|| ctx.request_model.clone());
    let latency_ms = ctx.latency_ms();
    let session_id = ctx.usage_session_id();
    let trace = ctx.trace.clone();

    tokio::spawn(async move {
        log_usage_internal(
            Some(trace.clone()),
            &state,
            &provider_id,
            fast,
            &app_type_str,
            &model,
            &request_model,
            &outbound_model,
            usage,
            latency_ms,
            None,
            is_streaming,
            status_code,
            session_id,
        )
        .await;
    });
}

pub fn usage_logging_enabled(state: &ProxyState) -> bool {
    state
        .config
        .try_read()
        .map(|config| config.enable_logging)
        .unwrap_or(true)
}

/// 内部使用量记录函数
///
/// `outbound_model` 是「按请求计价」模式的锚点：实际发往上游的模型
/// （路由接管映射后的真值，无映射时等于 request_model）。该模式的语义是
/// 「按代理发出的请求计价、不信任上游回显」，接管场景下发出的请求模型是
/// 映射后的 Y 而非客户端别名 X，按 X 计价会用错定价表行。
#[allow(clippy::too_many_arguments)]
pub(super) async fn log_usage_internal(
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
    use super::usage::logger::UsageLogger;

    // HTTP 200 只表示已收到响应头，流的最终状态才决定是否成功。
    let http_status = status_code;
    let status_code = trace
        .as_ref()
        .map_or(http_status, |trace| trace.status(http_status));
    let dedup_scope = super::usage::parser::dedup_scope_for_app(app_type, provider_id);
    let identity = trace.as_ref().and_then(|trace| trace.usage_identity());
    // These protocols include both cache reads and writes in prompt tokens.
    // Normalize once for native attribution, storage and pricing.
    let mut usage = usage;
    if matches!(app_type, "opencode" | "dsh" | "agy") {
        usage.input_tokens = usage
            .input_tokens
            .saturating_sub(usage.cache_read_tokens)
            .saturating_sub(usage.cache_creation_tokens);
    }
    // OpenAI gateway responses lack a native step identity. Successful usage is
    // imported from the native transcript; failed requests remain visible here.
    if app_type == "agy" && identity.is_none() && (200..300).contains(&status_code) {
        if let Some(trace) = &trace {
            // 无原生步骤 ID 时仅在诊断行保留计数，消费仍由原生导入器记录一次。
            let key = crate::database::usage::agy_usage_key(
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens,
                usage.cache_creation_tokens,
            );
            trace.finish_with_usage(key).await;
        }
        return;
    }
    let request_id = match (app_type, identity, usage.message_id.as_deref()) {
        ("agy", Some(id), _) => id,
        ("dsh", _, Some(id)) => format!("dsh:{id}"),
        _ => usage.dedup_request_id(dedup_scope),
    };
    log::debug!(
        "[{app_type}] 记录请求日志: id={request_id}, provider={provider_id}, model={model}, streaming={is_streaming}, status={status_code}, latency_ms={latency_ms}, first_token_ms={first_token_ms:?}, session={}, input={}, output={}, cache_read={}, cache_creation={}",
        session_id.as_deref().unwrap_or("none"),
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_read_tokens,
        usage.cache_creation_tokens
    );

    // #7818：使用量写入要拿 Database 的单把 std::sync::Mutex<Connection> 并做
    // 磁盘 IO，同步执行会卡住 tokio worker，移到阻塞线程池执行。计费模式
    // 读取走同一把锁，一并移入。
    let db = state.db.clone();
    let provider_id = provider_id.to_string();
    let app_type = app_type.to_string();
    let model = model.to_string();
    let request_model = request_model.to_string();
    let outbound_model = outbound_model.to_string();
    let write = tokio::task::spawn_blocking(move || {
        let logger = UsageLogger::new(&db);
        let pricing_model_source = logger.resolve_pricing_model_source_sync(&app_type);
        let pricing_model = if pricing_model_source == PRICING_SOURCE_REQUEST {
            outbound_model
        } else {
            model.clone()
        };
        logger.log_with_calculation(
            request_id,
            provider_id,
            app_type,
            model,
            request_model,
            pricing_model,
            fast,
            usage,
            latency_ms,
            first_token_ms,
            status_code,
            session_id,
            None, // provider_type
            is_streaming,
        )
    });
    let stored_id = match write.await.unwrap_or_else(|e| {
        Err(crate::error::AppError::Database(format!(
            "usage 记录任务失败: {e}"
        )))
    }) {
        Ok(id) => id,
        Err(e) => {
            log::warn!("[USG-001] 记录使用量失败: {e}");
            None
        }
    };
    if let Some(trace) = trace {
        match stored_id {
            Some(id) => trace.bind(id, status_code, Some(http_status)).await,
            None => trace.finish_attempt_with_status(status_code).await,
        }
    }
}

/// Rewrite only the initial Claude message event, after the logger has observed the upstream model.
pub(crate) fn rewrite_claude_response_stream(
    stream: impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    client_model: Option<String>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::try_stream! {
        let client_model = client_model.filter(|m| !m.trim().is_empty() && !m.trim().eq_ignore_ascii_case("unknown"));
        let mut active = client_model.is_some();
        let mut sse = SseBuffer::new();
        tokio::pin!(stream);
        while let Some(chunk) = stream.next().await {
            let bytes = chunk?;
            if !active {
                yield bytes;
                continue;
            }
            sse.push_bytes(&bytes)?;
            while let Some(block) = sse.next_block() {
                let lines = super::sse::split_sse_lines(block);
                let is_start = lines.iter().find_map(|line| strip_sse_field(line, "event")) == Some("message_start")
                    || serde_json::from_str::<Value>(&lines.iter().filter_map(|line| strip_sse_field(line, "data")).collect::<Vec<_>>().join("\n"))
                        .is_ok_and(|v| v.get("type").and_then(Value::as_str) == Some("message_start"));
                let mut out = super::model_mapper::rewrite_anthropic_sse_event_block(block, client_model.as_deref().unwrap_or_default());
                out.push_str("\n\n");
                yield Bytes::from(out);
                if is_start { active = false; break; }
            }
            if !active {
                let tail = sse.take_pending_bytes();
                if !tail.is_empty() { yield Bytes::from(tail); }
            }
        }
        if active {
            let tail = sse.take_tail();
            if !tail.is_empty() {
                yield Bytes::from(super::model_mapper::rewrite_anthropic_sse_event_block(&tail, client_model.as_deref().unwrap_or_default()));
            }
        }
    }
}

async fn inspect_usage_event(event: &str, collector: &Option<SseUsageCollector>) {
    let lines = super::sse::split_sse_lines(event);
    let name = lines.iter().find_map(|line| strip_sse_field(line, "event"));
    let data = lines
        .iter()
        .filter_map(|line| strip_sse_field(line, "data"))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(c) = collector {
        c.observe_data(name, &data);
        if c.should_collect(&data) {
            if let Ok(value) = serde_json::from_str::<Value>(&data) {
                c.push(value).await;
            }
        }
    }
}

/// 创建带日志记录和超时控制的透传流
pub fn create_logged_passthrough_stream(
    stream: impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    tag: &'static str,
    usage_collector: Option<SseUsageCollector>,
    timeout_config: StreamingTimeoutConfig,
    connection_guard: Option<ActiveConnectionGuard>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    // The response body can be dropped before the generator is first polled.
    let mut finish_guard = usage_collector.clone().map(SseUsageFinishGuard::new);
    async_stream::stream! {
        let _conn_guard = connection_guard;
        let mut sse = SseBuffer::new();
        let mut collector = usage_collector;
        let inspect_sse_events =
            collector.is_some() || log::log_enabled!(log::Level::Debug);
        let sse_parse_enabled = inspect_sse_events;
        let mut is_first_chunk = true;

        // 超时配置
        let first_byte_timeout = if timeout_config.first_byte_timeout > 0 {
            Some(Duration::from_secs(timeout_config.first_byte_timeout))
        } else {
            None
        };
        let idle_timeout = if timeout_config.idle_timeout > 0 {
            Some(Duration::from_secs(timeout_config.idle_timeout))
        } else {
            None
        };

        tokio::pin!(stream);

        loop {
            // 选择超时时间：首字节超时或静默期超时
            let timeout_duration = if is_first_chunk {
                first_byte_timeout
            } else {
                idle_timeout
            };

            let chunk_result = match timeout_duration {
                Some(duration) => {
                    match tokio::time::timeout(duration, stream.next()).await {
                        Ok(Some(chunk)) => Some(chunk),
                        Ok(None) => None, // 流结束
                        Err(_) => {
                            // 超时
                            let timeout_type = if is_first_chunk { "首字节" } else { "静默期" };
                            log::error!("[{tag}] 流式响应{}超时 ({}秒)", timeout_type, duration.as_secs());
                            if let Some(c) = &collector { c.fail("timeout", 504, &format!("流式响应{timeout_type}超时")); }
                            yield Err(std::io::Error::other(format!("流式响应{timeout_type}超时")));
                            break;
                        }
                    }
                }
                None => stream.next().await, // 无超时限制
            };

            match chunk_result {
                Some(Ok(bytes)) => {
                    if is_first_chunk {
                        log::debug!(
                            "[{tag}] 已接收上游流式首包: bytes={}",
                            bytes.len()
                        );
                    }
                    is_first_chunk = false;
                    if sse_parse_enabled {
                        // Usage inspection is a side channel: discard only the oversized event.
                        sse.inspect_bytes(&bytes);

                        // 尝试解析并记录完整的 SSE 事件
                        while sse_parse_enabled {
                            let Some(event_text) = sse.next_block() else {
                                break;
                            };
                            inspect_usage_event(event_text, &collector).await;
                        }
                    }

                    yield Ok(bytes);
                }
                Some(Err(e)) => {
                    log::error!("[{tag}] 流错误: {e}");
                    if let Some(c) = &collector { c.fail("read_error", 502, &e.to_string()); }
                    yield Err(std::io::Error::other(e.to_string()));
                    break;
                }
                None => {
                    if let Some(c) = &collector {
                        // Some gateways close after the final JSON without a blank line.
                        let tail = sse.take_tail();
                        if !tail.is_empty() {
                            inspect_usage_event(&tail, &collector).await;
                        }
                        if c.inner.expects_terminal.load(Ordering::Relaxed) && !c.inner.saw_terminal.load(Ordering::Relaxed) {
                            c.fail("incomplete", 502, "Upstream closed the stream before its terminal event");
                        }
                    }
                    break;
                }
            }
        }

        if let Some(c) = collector.take() {
            c.finish().await;
        }
        if let Some(guard) = &mut finish_guard {
            guard.disarm();
        }
    }
}

fn is_safe_diagnostic_header(name: &str) -> bool {
    matches!(
        name,
        "content-type"
            | "content-encoding"
            | "content-length"
            | "retry-after"
            | "cf-ray"
            | "x-request-id"
            | "request-id"
            | "x-correlation-id"
    ) || name.starts_with("x-ratelimit-")
        || name.starts_with("ratelimit-")
}

fn bounded_header_value(value: &axum::http::HeaderValue) -> Option<String> {
    let value = value.to_str().ok()?;
    let mut bounded = value.chars().take(160).collect::<String>();
    if value.chars().count() > 160 {
        bounded.push('…');
    }
    Some(bounded)
}

fn format_headers(headers: &HeaderMap) -> String {
    let mut entries = headers
        .keys()
        .map(|key| {
            let name = key.as_str();
            if !is_safe_diagnostic_header(name) {
                return name.to_string();
            }

            let values = headers
                .get_all(key)
                .iter()
                .filter_map(bounded_header_value)
                .collect::<Vec<_>>();
            if values.is_empty() {
                name.to_string()
            } else {
                format!("{name}={}", values.join("|"))
            }
        })
        .collect::<Vec<_>>();
    entries.sort();
    format!("[{}]", entries.join(", "))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn collision_trace_and_error_belong_to_the_fallback_row() {
        let db = Arc::new(Database::memory().unwrap());
        let state = build_state(db.clone());
        for failed in [false, true] {
            let trace = crate::proxy::request_trace::RequestTrace::new(db.clone(), true);
            if failed {
                trace.fail("timeout", 504, "idle timeout");
            }
            let usage = TokenUsage {
                message_id: Some("reused".into()),
                input_tokens: 10,
                ..Default::default()
            };
            log_usage_internal(
                Some(trace),
                &state,
                "relay",
                false,
                "codex",
                "model",
                "model",
                "model",
                usage,
                10,
                None,
                true,
                200,
                None,
            )
            .await;
        }
        let logs = db.get_request_logs(&Default::default(), 0, 10).unwrap();
        assert_eq!(logs.total, 2);
        let success = logs.data.iter().find(|row| row.status_code == 200).unwrap();
        assert_eq!(success.outcome.as_deref(), Some("completed"));
        assert!(success.error_message.is_none());
        let failure = logs.data.iter().find(|row| row.status_code == 504).unwrap();
        assert_eq!(failure.outcome.as_deref(), Some("timeout"));
        assert_eq!(failure.http_status, Some(200));
        assert_eq!(failure.error_message.as_deref(), Some("idle timeout"));
    }

    #[tokio::test]
    async fn agy_stream_failure_without_native_id_is_not_skipped_as_http_success() {
        let db = Arc::new(Database::memory().unwrap());
        let state = build_state(db.clone());
        for failed in [true, false] {
            let trace = crate::proxy::request_trace::RequestTrace::new(db.clone(), true);
            if failed {
                trace.fail("read_error", 502, "connection reset");
            }
            log_usage_internal(
                Some(trace),
                &state,
                "relay",
                false,
                "agy",
                "model",
                "model",
                "model",
                TokenUsage::default(),
                10,
                None,
                true,
                200,
                None,
            )
            .await;
        }
        let logs = db.get_request_logs(&Default::default(), 0, 10).unwrap();
        assert_eq!(
            logs.total, 1,
            "only the failed request belongs in proxy logs"
        );
        let log = &logs.data[0];
        assert_eq!(log.status_code, 502);
        assert_eq!(log.http_status, Some(200));
        assert_eq!(log.outcome.as_deref(), Some("read_error"));
    }

    #[tokio::test]
    async fn failed_stream_does_not_claim_the_native_id_of_a_retry() {
        for (app, id) in [("agy", "agy:sess:1"), ("dsh", "dsh:msg")] {
            let db = Arc::new(Database::memory().unwrap());
            let state = build_state(db.clone());
            for failed in [true, false] {
                let trace = crate::proxy::request_trace::RequestTrace::new(db.clone(), true);
                if app == "agy" {
                    trace.set_usage_identity(Some(id.into()));
                }
                if failed {
                    trace.fail("timeout", 504, "idle timeout");
                }
                let usage = TokenUsage {
                    message_id: Some("msg".into()),
                    input_tokens: 12,
                    cache_read_tokens: 2,
                    output_tokens: if failed { 1 } else { 8 },
                    ..Default::default()
                };
                log_usage_internal(
                    Some(trace),
                    &state,
                    "relay",
                    false,
                    app,
                    "model",
                    "model",
                    "model",
                    usage,
                    10,
                    None,
                    true,
                    200,
                    None,
                )
                .await;
                if failed {
                    let conn = db.conn.lock().unwrap();
                    let receipts: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id=?1",
                            [id],
                            |row| row.get(0),
                        )
                        .unwrap();
                    assert_eq!(receipts, 0, "{app}: native import must still be possible");
                }
            }
            let logs = db.get_request_logs(&Default::default(), 0, 10).unwrap();
            assert_eq!(logs.total, 2);
            let success = logs.data.iter().find(|row| row.request_id == id).unwrap();
            assert_eq!(
                (
                    success.status_code,
                    success.input_tokens,
                    success.output_tokens
                ),
                (200, 10, 8)
            );
            let failure = logs.data.iter().find(|row| row.status_code == 504).unwrap();
            assert_eq!(failure.outcome.as_deref(), Some("timeout"));
            assert_eq!(failure.output_tokens, 1);
        }
    }

    #[tokio::test]
    async fn stream_terminal_results_preserve_http_status_partial_usage_and_single_request() {
        use crate::database::usage::LogFilters;
        use futures::{stream, StreamExt};
        for (kind, status) in [
            ("read_error", 502),
            ("timeout", 504),
            ("cancelled", 499),
            ("upstream_error", 502),
            ("incomplete", 502),
            ("completed", 200),
        ] {
            let (state, ctx) = non_streaming_fixture(AppType::Claude, true).await;
            let number = ctx.trace.next_attempt();
            ctx.trace
                .attempt(
                    number,
                    "claude",
                    &ctx.provider.id,
                    "upstream-model",
                    "client-alias",
                    200,
                    None,
                    1,
                    true,
                )
                .await;
            let collector = create_usage_collector(
                &ctx,
                &state,
                200,
                &super::super::handler_config::CLAUDE_PARSER_CONFIG,
            );
            let usage = Bytes::from_static(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"partial\",\"model\":\"upstream-model\",\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":3}}\n\n");
            let tail: std::pin::Pin<Box<dyn Stream<Item = Result<Bytes, std::io::Error>> + Send>> = match kind {
                "timeout" | "cancelled" => Box::pin(stream::pending()),
                "read_error" => Box::pin(stream::iter([Err(std::io::Error::other("connection reset"))])),
                "upstream_error" => Box::pin(stream::iter([Ok(Bytes::from_static(b"event: error\ndata: {\"type\":\"error\",\"error\":{\"message\":\"Bearer hidden-credential\"}}\n\n"))])),
                "completed" => Box::pin(stream::iter([Ok(Bytes::from_static(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"))])),
                _ => Box::pin(stream::empty()),
            };
            let mut output = Box::pin(create_logged_passthrough_stream(
                stream::iter([Ok(usage)]).chain(tail),
                "test",
                collector,
                StreamingTimeoutConfig {
                    first_byte_timeout: 1,
                    idle_timeout: 1,
                },
                None,
            ));
            assert!(output.next().await.unwrap().is_ok());
            if kind != "cancelled" {
                while output.next().await.is_some() {}
            }
            drop(output);
            let log = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let logs = state
                        .db
                        .get_request_logs(&LogFilters::default(), 0, 10)
                        .unwrap();
                    if let Some(log) = logs.data.into_iter().find(|log| log.outcome.is_some()) {
                        break log;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("final usage log");
            assert_eq!(log.status_code, status, "{kind}");
            assert_eq!(log.http_status, Some(200), "{kind}");
            assert_eq!(log.outcome.as_deref(), Some(kind));
            assert_eq!((log.input_tokens, log.output_tokens), (12, 3));
            assert!(!log
                .error_message
                .as_deref()
                .unwrap_or_default()
                .contains("hidden-credential"));
            let attempts = state
                .db
                .get_request_logs(
                    &LogFilters {
                        attempts: true,
                        ..Default::default()
                    },
                    0,
                    10,
                )
                .unwrap();
            assert_eq!(attempts.total, 1);
            assert_eq!(attempts.data[0].status_code, 200);
            assert_eq!(attempts.data[0].outcome.as_deref(), Some(kind));
            let summary = state
                .db
                .get_usage_summary(None, None, None, None, None)
                .unwrap();
            assert_eq!(summary.total_requests, 1);
            assert_eq!(summary.total_input_tokens, 12);
            assert_eq!(
                summary.success_rate,
                if status == 200 { 100.0 } else { 0.0 }
            );
        }
    }

    async fn non_streaming_fixture(app: AppType, logging: bool) -> (ProxyState, RequestContext) {
        let db = Arc::new(Database::memory().unwrap());
        let provider = crate::provider::Provider::with_id(
            "response-test".into(),
            "Response test".into(),
            serde_json::json!({}),
            None,
        );
        db.save_provider(&app, &provider).unwrap();
        let state = build_state(db);
        state.config.write().await.enable_logging = logging;
        let app_str = match app {
            AppType::Claude => "claude",
            AppType::Agy => "agy",
            AppType::Codex => "codex",
            AppType::Dsh => "dsh",
            AppType::OpenCode => "opencode",
        };
        let ctx = RequestContext::new(
            &state,
            &serde_json::json!({}),
            &HeaderMap::new(),
            app,
            "test",
            app_str,
            Some(crate::mode::stack::StackTarget {
                provider,
                original_model: "client-alias".into(),
                upstream_model: "upstream-model".into(),
                candidates: Vec::new(),
            }),
        )
        .await
        .unwrap();
        (state, ctx)
    }

    #[tokio::test]
    async fn usage_session_id_omits_generated_uuid_for_all_apps() {
        for app in AppType::all() {
            let (_state, mut ctx) = non_streaming_fixture(app, true).await;
            assert!(!ctx.session_id.is_empty());
            assert_eq!(ctx.usage_session_id(), None);
            ctx.session_client_provided = true;
            assert_eq!(
                ctx.usage_session_id().as_deref(),
                Some(ctx.session_id.as_str())
            );
        }
    }

    #[tokio::test]
    async fn dropping_unpolled_stream_or_pending_body_closes_the_attempt() {
        use super::super::handler_config::CLAUDE_PARSER_CONFIG;
        for streaming in [false, true] {
            let (state, ctx) = non_streaming_fixture(AppType::Claude, true).await;
            ctx.trace
                .attempt(
                    ctx.trace.next_attempt(),
                    "claude",
                    &ctx.provider.id,
                    "m",
                    "m",
                    200,
                    None,
                    1,
                    streaming,
                )
                .await;
            let id = format!("attempt:{}:0001", ctx.trace.id);
            let guard = ActiveConnectionGuard::acquire(state.status.clone()).await;
            let upstream = ProxyResponse::streamed(
                http::StatusCode::OK,
                HeaderMap::new(),
                futures::stream::pending(),
            );
            if streaming {
                let response =
                    handle_streaming(upstream, &ctx, &state, &CLAUDE_PARSER_CONFIG, Some(guard))
                        .await;
                drop(response);
            } else {
                let mut pending = Box::pin(handle_non_streaming(
                    upstream,
                    &ctx,
                    &state,
                    &CLAUDE_PARSER_CONFIG,
                    Some(guard),
                ));
                assert!(futures::poll!(&mut pending).is_pending());
                drop(pending);
            }
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let log = state.db.get_request_detail(&id).unwrap().unwrap();
                    if log.outcome.as_deref() == Some("cancelled") {
                        assert_eq!(log.http_status, Some(200));
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(state.status.read().await.active_connections, 0);
            assert_eq!(ctx.trace.status(200), 499);
        }
    }

    #[tokio::test]
    async fn generated_sessions_stay_out_of_usage_and_streams_keep_the_last_usage() {
        use super::super::handler_config::{CODEX_PARSER_CONFIG, OPENAI_PARSER_CONFIG};
        use http_body_util::BodyExt;
        for (app, parser, event) in [
            (AppType::OpenCode, &OPENAI_PARSER_CONFIG,
                "data: {\"id\":\"c1\",\"model\":\"m\",\"error\":{},\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n"),
            (AppType::Dsh, &CODEX_PARSER_CONFIG,
                "data: {\"type\":\"response.created\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"model\":\"m\",\"usage\":{\"input_tokens\":10,\"output_tokens\":2}}}"),
        ] {
            for streaming in [false, true] {
                let (state, ctx) = non_streaming_fixture(app.clone(), true).await;
                assert!(!ctx.session_client_provided);
                ctx.trace.attempt(ctx.trace.next_attempt(), ctx.app_type_str, &ctx.provider.id, "m", "m", 200, None, 1, streaming).await;
                let bytes = if streaming {
                    Bytes::from_static(event.as_bytes())
                } else if app == AppType::Dsh {
                    Bytes::from_static(br#"{"usage":{"input_tokens":10,"output_tokens":2}}"#)
                } else {
                    Bytes::from_static(br#"{"usage":{"prompt_tokens":10,"completion_tokens":2}}"#)
                };
                let upstream = ProxyResponse::buffered(http::StatusCode::OK, HeaderMap::new(), bytes.clone());
                let response = process_response(upstream, &ctx, &state, parser, streaming, None).await.unwrap();
                assert_eq!(response.into_body().collect().await.unwrap().to_bytes(), bytes);
                let log = tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        let logs = state.db.get_request_logs(&Default::default(), 0, 10).unwrap();
                        if let Some(log) = logs.data.into_iter().find(|l| l.outcome.is_some()) { break log; }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await.unwrap();
                assert_eq!(log.outcome.as_deref(), Some("completed"));
                assert_eq!((log.input_tokens, log.output_tokens), (10, 2));
                let session: Option<String> = state.db.conn.lock().unwrap().query_row(
                    "SELECT session_id FROM proxy_request_logs WHERE request_id=?1", [&log.request_id], |row| row.get(0)).unwrap();
                assert_eq!(session, None);
            }
        }
    }

    #[tokio::test]
    async fn codex_proxy_bills_reported_tier_before_request_for_json_and_sse() {
        use crate::app_config::AppType;
        use crate::mode::stack::StackTarget;
        use crate::provider::Provider;
        use crate::proxy::handler_config::CODEX_PARSER_CONFIG;
        use http_body_util::BodyExt;
        use serde_json::json;

        let model = "gpt-6.3-astra";
        for (stream, requested, reported, factor) in [
            (false, "priority", Some("default"), 1.0),
            (true, "default", Some("priority"), 2.0),
            (true, "priority", None, 2.0),
        ] {
            let db = Arc::new(Database::memory().unwrap());
            let state = build_state(db.clone());
            state.config.write().await.enable_logging = true;
            let request = json!({"model":model,"stream":stream,"service_tier":requested});
            let ctx = RequestContext::new(
                &state,
                &request,
                &HeaderMap::new(),
                AppType::Codex,
                "Codex",
                "codex",
                Some(StackTarget {
                    provider: Provider::with_id("p1".into(), "P1".into(), json!({}), None),
                    upstream_model: model.into(),
                    original_model: model.into(),
                    candidates: Vec::new(),
                }),
            )
            .await
            .unwrap();
            let mut response = json!({"model":model,"usage":{"input_tokens":272001,
                "input_tokens_details":{"cached_tokens":272000},"output_tokens":10,"total_tokens":272011}});
            if let Some(tier) = reported {
                response["service_tier"] = json!(tier);
            }
            let mut headers = HeaderMap::new();
            if stream {
                let event = json!({"type":"response.completed","response":response});
                headers.insert("content-type", "text/event-stream".parse().unwrap());
                let upstream = ProxyResponse::buffered(
                    http::StatusCode::OK,
                    headers,
                    Bytes::from(format!("data: {event}\n\ndata: [DONE]\n\n")),
                );
                let result =
                    handle_streaming(upstream, &ctx, &state, &CODEX_PARSER_CONFIG, None).await;
                result.into_body().collect().await.unwrap();
            } else {
                headers.insert("content-type", "application/json".parse().unwrap());
                let upstream = ProxyResponse::buffered(
                    http::StatusCode::OK,
                    headers,
                    Bytes::from(response.to_string()),
                );
                handle_non_streaming(upstream, &ctx, &state, &CODEX_PARSER_CONFIG, None)
                    .await
                    .unwrap();
            }
            let (multiplier, cost): (f64,f64) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let row = db.conn.lock().unwrap().query_row(
                        "SELECT CAST(cost_multiplier AS REAL), CAST(total_cost_usd AS REAL) FROM proxy_request_logs",
                        [], |row| Ok((row.get(0)?,row.get(1)?)));
                    if let Ok(row) = row { break row; }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            }).await.unwrap();
            assert_eq!(multiplier, factor);
            assert_eq!(cost, 0.218216 * factor);
        }
    }

    #[tokio::test]
    async fn non_streaming_rewrite_keeps_usage_on_the_upstream_model() {
        for logging in [true, false] {
            let (state, ctx) = non_streaming_fixture(AppType::Claude, logging).await;
            let original = serde_json::to_vec(&serde_json::json!({
                "id": "message-test", "type": "message", "model": "upstream-model",
                "content": [{"type": "text", "text": "中文"}],
                "usage": {"input_tokens": 10, "output_tokens": 2}
            }))
            .unwrap();
            let mut headers = HeaderMap::new();
            headers.insert(
                "content-length",
                original.len().to_string().parse().unwrap(),
            );
            let response = handle_non_streaming(
                ProxyResponse::buffered(http::StatusCode::OK, headers, Bytes::from(original)),
                &ctx,
                &state,
                &super::super::handler_config::CLAUDE_PARSER_CONFIG,
                None,
            )
            .await
            .unwrap();
            assert!(!response.headers().contains_key("content-length"));
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let response: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(response["model"], "client-alias");
            assert_eq!(response["content"][0]["text"], "中文");
            assert_eq!(response["usage"]["input_tokens"], 10);
            if logging {
                tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        let record = state.db.conn.lock().unwrap().query_row(
                            "SELECT model, request_model, input_tokens, output_tokens FROM proxy_request_logs WHERE provider_id = 'response-test'",
                            [], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?, row.get::<_, i64>(3)?)),
                        );
                        if let Ok(record) = record {
                            assert_eq!(record, ("upstream-model".into(), "client-alias".into(), 10, 2));
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                }).await.expect("usage must be recorded");
            } else {
                let count: i64 = state
                    .db
                    .conn
                    .lock()
                    .unwrap()
                    .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                assert_eq!(count, 0);
            }
        }
    }

    #[tokio::test]
    async fn non_streaming_noop_keeps_original_bytes_and_entity_headers() {
        for (app, status, body, encoding) in [
            (AppType::Claude, 200, "not-json", None),
            (
                AppType::Claude,
                400,
                "{ \"model\": \"upstream-model\" }",
                None,
            ),
            (
                AppType::Codex,
                200,
                "{ \"model\": \"upstream-model\" }",
                None,
            ),
            (
                AppType::Claude,
                200,
                "{ \"model\": \"client-alias\" }",
                None,
            ),
            (AppType::Claude, 200, "opaque", Some("unknown-codec")),
        ] {
            let (state, ctx) = non_streaming_fixture(app, false).await;
            let mut headers = HeaderMap::new();
            let length = body.len().to_string();
            headers.insert("content-length", length.parse().unwrap());
            if let Some(encoding) = encoding {
                headers.insert("content-encoding", encoding.parse().unwrap());
            }
            let response = handle_non_streaming(
                ProxyResponse::buffered(
                    http::StatusCode::from_u16(status).unwrap(),
                    headers,
                    Bytes::from_static(body.as_bytes()),
                ),
                &ctx,
                &state,
                &super::super::handler_config::CLAUDE_PARSER_CONFIG,
                None,
            )
            .await
            .unwrap();
            assert_eq!(response.status().as_u16(), status);
            assert_eq!(
                response.headers()["content-length"].to_str().unwrap(),
                length
            );
            assert_eq!(
                response
                    .headers()
                    .get("content-encoding")
                    .and_then(|value| value.to_str().ok()),
                encoding
            );
            assert_eq!(
                axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap()
                    .as_ref(),
                body.as_bytes()
            );
        }
    }

    #[tokio::test]
    async fn claude_model_rewrite_preserves_upstream_usage_and_utf8_handoff() {
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = recorded.clone();
        let collector =
            SseUsageCollector::new(std::time::Instant::now(), None, move |events, _| {
                *captured.lock().unwrap() = events;
            });
        let text = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"upstream-model\",\"usage\":{\"input_tokens\":10}}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"中文\"}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":2}}\n\n"
        );
        let split = text.find('中').unwrap() + 1;
        let input = futures::stream::iter([
            Ok(Bytes::copy_from_slice(&text.as_bytes()[..split])),
            Ok(Bytes::copy_from_slice(&text.as_bytes()[split..])),
        ]);
        let logged = create_logged_passthrough_stream(
            input,
            "test",
            Some(collector),
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            },
            None,
        );
        let rewritten = rewrite_claude_response_stream(logged, Some("client-alias".into()));
        futures::pin_mut!(rewritten);
        let mut bytes = Vec::new();
        while let Some(chunk) = rewritten.next().await {
            bytes.extend_from_slice(&chunk.unwrap());
        }
        let output = String::from_utf8(bytes).unwrap();
        assert!(output.contains("client-alias"));
        assert!(!output.contains("upstream-model"));
        assert!(output.contains("中文"));
        let events = recorded.lock().unwrap();
        assert_eq!(events[0]["message"]["model"], "upstream-model");
        assert_eq!(events[0]["message"]["usage"]["input_tokens"], 10);
    }

    #[tokio::test]
    async fn claude_model_rewrite_releases_heartbeat_without_waiting_for_a_delimiter() {
        let prefix = Bytes::from_static(b"event: message_start\rdata: {\"type\":\"message_start\",\"message\":{\"model\":\"upstream\"}}\r\r:heartbeat\n");
        let input = futures::stream::once(async { Ok(prefix) }).chain(futures::stream::pending());
        let rewritten = rewrite_claude_response_stream(input, Some("client".into()));
        futures::pin_mut!(rewritten);
        assert!(
            String::from_utf8(rewritten.next().await.unwrap().unwrap().to_vec())
                .unwrap()
                .contains("client")
        );
        let heartbeat = tokio::time::timeout(Duration::from_millis(200), rewritten.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(&heartbeat[..], b":heartbeat\n");
    }

    use super::*;
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::error::AppError;
    use crate::provider::ProviderMeta;
    use rust_decimal::Decimal;
    use std::str::FromStr;
    use std::sync::Arc;

    #[test]
    fn sse_data_starts_output_skips_metadata_events() {
        // Common empty / keepalive / non-JSON payloads
        assert!(!sse_data_starts_output(Some("ping"), r#"{"type":"ping"}"#));
        assert!(!sse_data_starts_output(
            Some("keepalive"),
            r#"{"type":"keepalive"}"#
        ));
        assert!(!sse_data_starts_output(None, "[DONE]"));
        assert!(!sse_data_starts_output(None, "  "));
        assert!(!sse_data_starts_output(None, "not-json"));

        // Anthropic Messages API: skip lifecycle/empty shells, trigger on real content/thinking/tool starts
        assert!(!sse_data_starts_output(
            Some("message_start"),
            r#"{"type":"message_start","message":{"id":"msg_1","content":[]}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("content_block_start"),
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("content_block_delta"),
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":""}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("content_block_delta"),
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("message_delta"),
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":10}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("message_stop"),
            r#"{"type":"message_stop"}"#
        ));
        assert!(sse_data_starts_output(
            Some("content_block_delta"),
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}"#
        ));
        assert!(sse_data_starts_output(
            Some("content_block_delta"),
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}}"#
        ));
        assert!(sse_data_starts_output(
            Some("content_block_delta"),
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"a\":"}}"#
        ));
        assert!(sse_data_starts_output(
            Some("content_block_start"),
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"ls"}}"#
        ));
        assert!(sse_data_starts_output(
            Some("content_block_start"),
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#
        ));
        assert!(sse_data_starts_output(
            Some("content_block_start"),
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"redacted_thinking","data":"abc"}}"#
        ));

        // OpenAI Responses API: skip created/in_progress/message shell/content_part.added/completed
        assert!(!sse_data_starts_output(
            Some("response.created"),
            r#"{"type":"response.created"}"#
        ));
        assert!(!sse_data_starts_output(
            None,
            r#"{"type":"response.in_progress","response":{}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("response.output_item.added"),
            r#"{"type":"response.output_item.added","item":{"type":"message","role":"assistant","content":[]}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("response.content_part.added"),
            r#"{"type":"response.content_part.added","part":{"type":"output_text","text":""}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("response.output_text.delta"),
            r#"{"type":"response.output_text.delta","delta":""}"#
        ));
        assert!(!sse_data_starts_output(
            Some("response.completed"),
            r#"{"type":"response.completed","response":{"usage":{"output_tokens":5}}}"#
        ));
        assert!(!sse_data_starts_output(
            Some("response.failed"),
            r#"{"type":"response.failed","response":{"error":{"message":"boom"}}}"#
        ));
        assert!(sse_data_starts_output(
            Some("response.output_text.delta"),
            r#"{"type":"response.output_text.delta","delta":"hi"}"#
        ));
        assert!(sse_data_starts_output(
            Some("response.reasoning_text.delta"),
            r#"{"type":"response.reasoning_text.delta","delta":"step"}"#
        ));
        assert!(sse_data_starts_output(
            Some("response.reasoning.delta"),
            r#"{"type":"response.reasoning.delta","delta":"step"}"#
        ));
        assert!(sse_data_starts_output(
            Some("response.function_call_arguments.delta"),
            r#"{"type":"response.function_call_arguments.delta","delta":"{"}"#
        ));
        assert!(sse_data_starts_output(
            Some("response.output_item.added"),
            r#"{"type":"response.output_item.added","item":{"type":"reasoning","id":"rs_1"}}"#
        ));
        assert!(sse_data_starts_output(
            Some("response.output_item.added"),
            r#"{"type":"response.output_item.added","item":{"type":"function_call","id":"fc_1"}}"#
        ));

        // OpenAI Chat Completions API: skip empty choices / usage-only / empty delta chunks,
        // while keeping `delta.role` so hidden-reasoning models don't drop reasoning time (#9858).
        assert!(!sse_data_starts_output(
            None,
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":20}}"#
        ));
        assert!(!sse_data_starts_output(
            None,
            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#
        ));
        assert!(sse_data_starts_output(
            None,
            r#"{"choices":[{"index":0,"delta":{"role":"assistant","content":""}}]}"#
        ));
        assert!(sse_data_starts_output(
            None,
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#
        ));
        assert!(sse_data_starts_output(
            None,
            r#"{"choices":[{"delta":{"reasoning_content":"think"}}]}"#
        ));
        assert!(sse_data_starts_output(
            None,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1"}]}}]}"#
        ));

        // Gemini API: skip empty candidates/parts/usage-only chunks, trigger on text or functionCall
        assert!(!sse_data_starts_output(
            None,
            r#"{"candidates":[{"content":{"parts":[]}}]}"#
        ));
        assert!(!sse_data_starts_output(
            None,
            r#"{"candidates":[{"content":{"parts":[{"text":""}]}}]}"#
        ));
        assert!(!sse_data_starts_output(
            None,
            r#"{"usageMetadata":{"promptTokenCount":10,"totalTokenCount":20}}"#
        ));
        assert!(sse_data_starts_output(
            None,
            r#"{"candidates":[{"content":{"parts":[{"text":"hi"}]}}]}"#
        ));
        assert!(sse_data_starts_output(
            None,
            r#"{"candidates":[{"content":{"parts":[{"thought":true,"text":"hmm"}]}}]}"#
        ));
        assert!(sse_data_starts_output(
            None,
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"ls","args":{}}}]}}]}"#
        ));
    }

    /// 回归：Anthropic 流式响应在 `message_start` 后可能先经历模型思考/排队延迟才发出首个内容块，
    /// `first_token_ms` 必须落在首个真实内容事件上，不能提前记在 `message_start`。
    #[tokio::test]
    async fn first_token_ms_skips_anthropic_message_start_and_empty_text_block() {
        let start = std::time::Instant::now();
        let recorded = Arc::new(std::sync::Mutex::new(None));
        let recorded_in_cb = recorded.clone();
        let collector = SseUsageCollector::new(
            start,
            Some(super::super::handler_config::claude_stream_usage_event_filter),
            move |_events, first_token_ms| {
                *recorded_in_cb.lock().unwrap() =
                    Some((first_token_ms, start.elapsed().as_millis() as u64));
            },
        );

        let upstream = async_stream::stream! {
            yield Ok::<_, std::io::Error>(Bytes::from(
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
            ));
            yield Ok(Bytes::from(
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
            yield Ok(Bytes::from(
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
            yield Ok(Bytes::from(
                "event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":120}}\n\n",
            ));
        };
        let stream = create_logged_passthrough_stream(
            upstream,
            "test",
            Some(collector),
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            },
            None,
        );
        futures::pin_mut!(stream);
        while stream.next().await.is_some() {}

        let (first_token_ms, latency_ms) = recorded.lock().unwrap().expect("collector finished");
        let first_token_ms = first_token_ms.expect("first output recorded");
        assert!(
            first_token_ms >= 50,
            "expected first_token_ms after message_start delay, got {first_token_ms}"
        );
        assert!(
            latency_ms >= first_token_ms + 50,
            "first_token_ms={first_token_ms}, latency_ms={latency_ms}"
        );
    }

    /// 隐藏推理的耗时：上游先发一个不带内容的开头，过 80ms 才开始吐正文。
    const HIDDEN_REASONING_MS: u64 = 80;

    /// 把（已经转换过的）流交给收集器跑完，返回记下的 first_token_ms。
    async fn first_token_through(
        stream: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
        converted_stream: bool,
    ) -> u64 {
        let start = std::time::Instant::now();
        let recorded = Arc::new(std::sync::Mutex::new(None));
        let recorded_in_cb = recorded.clone();
        let callback = move |_events, first_token_ms| {
            *recorded_in_cb.lock().unwrap() = Some(first_token_ms);
        };
        let collector = if converted_stream {
            SseUsageCollector::new_for_converted_stream(start, None, callback)
        } else {
            SseUsageCollector::new(start, None, callback)
        };
        let stream = create_logged_passthrough_stream(
            stream,
            "test",
            Some(collector),
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            },
            None,
        );
        futures::pin_mut!(stream);
        while stream.next().await.is_some() {}
        let recorded = *recorded.lock().unwrap();
        recorded
            .expect("collector finished")
            .expect("first output recorded")
    }

    fn chat_hidden_reasoning_upstream(
    ) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static {
        async_stream::stream! {
            yield Ok::<_, std::io::Error>(Bytes::from(
                "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n",
            ));
            tokio::time::sleep(Duration::from_millis(HIDDEN_REASONING_MS)).await;
            yield Ok(Bytes::from(
                "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello\"}}]}\n\n",
            ));
            yield Ok(Bytes::from(
                "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":300,\"completion_tokens_details\":{\"reasoning_tokens\":250}}}\n\n",
            ));
            yield Ok(Bytes::from("data: [DONE]\n\n"));
        }
    }

    /// 回归：Claude Code 接 OpenAI Chat 上游、隐藏推理时，转换层要等正文才合成内容帧。
    /// 按内容帧算首字会把推理时间扣出生成窗口（分子却含推理 token），转换流必须
    /// 从第一个非元数据事件算。
    #[tokio::test]
    async fn converted_chat_to_anthropic_keeps_hidden_reasoning_in_generation_window() {
        let converted = first_token_through(
            super::super::providers::streaming::create_anthropic_sse_stream(
                chat_hidden_reasoning_upstream(),
            ),
            true,
        )
        .await;
        assert!(
            converted < HIDDEN_REASONING_MS,
            "converted stream first_token_ms={converted}"
        );
        // 对照：同一条流按内容帧判，首字被推到正文开始
        let semantic = first_token_through(
            super::super::providers::streaming::create_anthropic_sse_stream(
                chat_hidden_reasoning_upstream(),
            ),
            false,
        )
        .await;
        assert!(
            semantic >= HIDDEN_REASONING_MS,
            "semantic first_token_ms={semantic}"
        );
    }

    /// 回归：Claude Code 接 OpenAI Responses 上游、推理条目不带 summary 时，转换层
    /// 只在推理结束后才开 thinking 块；首字同样要从第一个非元数据事件算。
    #[tokio::test]
    async fn converted_responses_to_anthropic_keeps_hidden_reasoning_in_generation_window() {
        let upstream = async_stream::stream! {
            yield Ok::<_, std::io::Error>(Bytes::from(
                "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
            ));
            yield Ok(Bytes::from(
                "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
            ));
            tokio::time::sleep(Duration::from_millis(HIDDEN_REASONING_MS)).await;
            yield Ok(Bytes::from(
                "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
            ));
            yield Ok(Bytes::from(
                "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n",
            ));
            yield Ok(Bytes::from(
                "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":1,\"content_index\":0,\"delta\":\"hello\"}\n\n",
            ));
            yield Ok(Bytes::from(
                "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":300,\"output_tokens_details\":{\"reasoning_tokens\":250}}}}\n\n",
            ));
        };
        let converted = first_token_through(
            super::super::providers::streaming_responses::create_anthropic_sse_stream_from_responses_with_web_search_options(
                upstream, None, None,
            ),
            true,
        )
        .await;
        assert!(
            converted < HIDDEN_REASONING_MS,
            "converted stream first_token_ms={converted}"
        );
    }

    /// 回归：上游 response.created 不带 usage 时，首个被 usage 过滤器收下的是
    /// 结尾的 completed；首 token 时间必须仍落在首个输出事件上。
    #[tokio::test]
    async fn first_token_ms_tracks_first_output_not_first_usage_event() {
        let start = std::time::Instant::now();
        let recorded = Arc::new(std::sync::Mutex::new(None));
        let recorded_in_cb = recorded.clone();
        let collector = SseUsageCollector::new(
            start,
            Some(super::super::handler_config::codex_stream_usage_event_filter),
            move |events, first_token_ms| {
                *recorded_in_cb.lock().unwrap() = Some((
                    events.len(),
                    first_token_ms,
                    start.elapsed().as_millis() as u64,
                ));
            },
        );

        let upstream = async_stream::stream! {
            yield Ok::<_, std::io::Error>(Bytes::from(
                "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{}}\n\n",
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
            yield Ok(Bytes::from(
                "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n",
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
            yield Ok(Bytes::from(
                "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}}\n\n",
            ));
        };
        let stream = create_logged_passthrough_stream(
            upstream,
            "test",
            Some(collector),
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            },
            None,
        );
        futures::pin_mut!(stream);
        while stream.next().await.is_some() {}

        let (collected, first_token_ms, latency_ms) =
            recorded.lock().unwrap().expect("collector finished");
        assert_eq!(collected, 1, "only the completed event carries usage");
        let first_token_ms = first_token_ms.expect("first output recorded");
        assert!(first_token_ms >= 50, "first_token_ms={first_token_ms}");
        assert!(
            latency_ms >= first_token_ms + 50,
            "first_token_ms={first_token_ms}, latency_ms={latency_ms}"
        );
    }

    #[test]
    fn format_headers_keeps_only_allowlisted_diagnostic_values() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer super-secret".parse().unwrap());
        headers.insert("set-cookie", "session=cookie-secret".parse().unwrap());
        headers.insert("retry-after", "30".parse().unwrap());
        headers.insert("x-ratelimit-remaining", "2".parse().unwrap());
        headers.insert("cf-ray", "abc123-SJC".parse().unwrap());

        let formatted = format_headers(&headers);
        assert!(formatted.contains("authorization"), "{formatted}");
        assert!(formatted.contains("set-cookie"), "{formatted}");
        assert!(formatted.contains("retry-after=30"), "{formatted}");
        assert!(formatted.contains("x-ratelimit-remaining=2"), "{formatted}");
        assert!(formatted.contains("cf-ray=abc123-SJC"), "{formatted}");
        assert!(!formatted.contains("super-secret"), "{formatted}");
        assert!(!formatted.contains("cookie-secret"), "{formatted}");
    }

    #[tokio::test]
    async fn read_decoded_body_rejects_compressed_bomb_without_full_expansion() {
        // 128 MiB+1 全零 payload 的 gzip 只有 ~130 KiB：原始读取上限拦不住它，
        // 只有解压侧的有界解码能拒绝。若解码退化为"先完整展开再比较"，
        // 展开后长度 > MAX_RESPONSE_BODY_BYTES 的 payload 会成功返回（测试失败）。
        let payload = vec![0u8; MAX_RESPONSE_BODY_BYTES + 1];
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &payload).unwrap();
        let compressed = encoder.finish().unwrap();
        assert!(compressed.len() < MAX_RESPONSE_BODY_BYTES);

        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", "gzip".parse().unwrap());
        let response =
            ProxyResponse::buffered(http::StatusCode::OK, headers, Bytes::from(compressed));

        let result = read_decoded_body(response, "test", Duration::ZERO).await;
        assert!(
            matches!(result, Err(ProxyError::ResponseBodyTooLarge(_))),
            "压缩炸弹应被拒绝而不是完整展开: {:?}",
            result.map(|(_, _, body)| body.len())
        );
    }

    fn response_with_content_type(
        status: http::StatusCode,
        content_type: Option<&'static str>,
    ) -> ProxyResponse {
        let mut headers = HeaderMap::new();
        if let Some(content_type) = content_type {
            headers.insert("content-type", content_type.parse().unwrap());
        }
        ProxyResponse::buffered(status, headers, Bytes::new())
    }

    #[test]
    fn stream_request_without_content_type_is_treated_as_sse() {
        // chatgpt.com 的 Codex Responses 回包不带 Content-Type。
        let response = response_with_content_type(http::StatusCode::OK, None);
        assert!(is_sse_response(&response, true));
        assert!(!is_sse_response(&response, false));
    }

    #[test]
    fn declared_content_type_wins_over_stream_flag() {
        let sse = response_with_content_type(
            http::StatusCode::OK,
            Some("text/event-stream;charset=utf-8"),
        );
        assert!(is_sse_response(&sse, false));

        // 网关忽略 stream: true 时回的 JSON（无论标成什么）仍按整包解析用量。
        for content_type in ["application/json", "text/plain"] {
            let response = response_with_content_type(http::StatusCode::OK, Some(content_type));
            assert!(!is_sse_response(&response, true), "{content_type}");
        }
    }

    #[test]
    fn stream_request_error_without_content_type_stays_buffered() {
        let response = response_with_content_type(http::StatusCode::BAD_REQUEST, None);
        assert!(!is_sse_response(&response, true));
    }

    #[test]
    fn test_strip_sse_field_accepts_optional_space() {
        assert_eq!(
            super::strip_sse_field("data: {\"ok\":true}", "data"),
            Some("{\"ok\":true}")
        );
        assert_eq!(
            super::strip_sse_field("data:{\"ok\":true}", "data"),
            Some("{\"ok\":true}")
        );
        assert_eq!(
            super::strip_sse_field("event: message_start", "event"),
            Some("message_start")
        );
        assert_eq!(
            super::strip_sse_field("event:message_start", "event"),
            Some("message_start")
        );
        assert_eq!(super::strip_sse_field("id:1", "data"), None);
    }

    #[test]
    fn test_strip_hop_by_hop_response_headers_removes_standard_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("keep-alive"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("keep-alive"),
            axum::http::HeaderValue::from_static("timeout=5"),
        );
        headers.insert(
            axum::http::header::TRANSFER_ENCODING,
            axum::http::HeaderValue::from_static("chunked"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("proxy-connection"),
            axum::http::HeaderValue::from_static("keep-alive"),
        );
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        headers.insert(
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from_static("12"),
        );

        strip_hop_by_hop_response_headers(&mut headers);

        assert!(!headers.contains_key(axum::http::header::CONNECTION));
        assert!(!headers.contains_key("keep-alive"));
        assert!(!headers.contains_key(axum::http::header::TRANSFER_ENCODING));
        assert!(!headers.contains_key("proxy-connection"));
        assert_eq!(
            headers.get(axum::http::header::CONTENT_TYPE),
            Some(&axum::http::HeaderValue::from_static("application/json"))
        );
        assert_eq!(
            headers.get(axum::http::header::CONTENT_LENGTH),
            Some(&axum::http::HeaderValue::from_static("12"))
        );
    }

    #[test]
    fn test_strip_hop_by_hop_response_headers_removes_connection_listed_extensions() {
        let mut headers = HeaderMap::new();
        headers.append(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("x-trace-hop, x-debug-hop"),
        );
        headers.append(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("upgrade"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-trace-hop"),
            axum::http::HeaderValue::from_static("trace"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-debug-hop"),
            axum::http::HeaderValue::from_static("debug"),
        );
        headers.insert(
            axum::http::header::UPGRADE,
            axum::http::HeaderValue::from_static("websocket"),
        );
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/event-stream"),
        );

        strip_hop_by_hop_response_headers(&mut headers);

        assert!(!headers.contains_key(axum::http::header::CONNECTION));
        assert!(!headers.contains_key("x-trace-hop"));
        assert!(!headers.contains_key("x-debug-hop"));
        assert!(!headers.contains_key(axum::http::header::UPGRADE));
        assert_eq!(
            headers.get(axum::http::header::CONTENT_TYPE),
            Some(&axum::http::HeaderValue::from_static("text/event-stream"))
        );
    }

    fn build_state(db: Arc<Database>) -> ProxyState {
        ProxyState::for_test(db)
    }

    fn seed_pricing(db: &Database) -> Result<(), AppError> {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["resp-model", "Resp Model", "1.0", "0"],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["req-model", "Req Model", "2.0", "0"],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    fn insert_provider(
        db: &Database,
        id: &str,
        app_type: &str,
        meta: ProviderMeta,
    ) -> Result<(), AppError> {
        let meta_json =
            serde_json::to_string(&meta).map_err(|e| AppError::Database(e.to_string()))?;
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![id, app_type, "Test Provider", "{}", meta_json],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    #[tokio::test]
    async fn test_log_usage_ignores_legacy_multiplier_and_provider_overrides(
    ) -> Result<(), AppError> {
        let db = Arc::new(Database::memory()?);
        let app_type = "claude";

        db.set_pricing_model_source(&AppType::Claude, "response")
            .await?;
        seed_pricing(&db)?;
        {
            // 旧版写下的全局倍率仍留在列里，新版不再读取
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "UPDATE proxy_config SET default_cost_multiplier = '1.5' WHERE app_type = ?1",
                [app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }

        // 旧版的供应商级覆盖仍在 meta 里（给旧设备往返保留），新版不再读取
        let meta = ProviderMeta {
            cost_multiplier: Some("2".to_string()),
            pricing_model_source: Some("request".to_string()),
            ..ProviderMeta::default()
        };
        insert_provider(&db, "provider-1", app_type, meta)?;

        let state = build_state(db.clone());
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            cache_creation_1h_tokens: 0,
            model: None,
            message_id: None,
        };

        log_usage_internal(
            None,
            &state,
            "provider-1",
            false,
            app_type,
            "resp-model",
            "req-model",
            "req-model",
            usage,
            10,
            None,
            false,
            200,
            None,
        )
        .await;

        let conn = crate::database::lock_conn!(db.conn);
        let (total_cost, cost_multiplier): (String, String) = conn
            .query_row(
                "SELECT total_cost_usd, cost_multiplier
                 FROM proxy_request_logs WHERE provider_id = ?1",
                ["provider-1"],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        assert_eq!(Decimal::from_str(&cost_multiplier).unwrap(), Decimal::ONE);
        // 按全局的「返回模型」计价：resp-model $1/M，不乘倍率
        assert_eq!(
            Decimal::from_str(&total_cost).unwrap(),
            Decimal::from_str("1").unwrap()
        );
        Ok(())
    }

    #[tokio::test]
    #[cfg(feature = "session-monitor")]
    async fn opencode_usage_keeps_direct_turns_and_counts_routed_turns_once() -> Result<(), AppError>
    {
        use crate::services::session_usage_opencode::sync_opencode_usage_from_path;
        for native_first in [false, true] {
            for (session, provider, read, write, same_request) in [
                ("other", "b", 0, 0, false),
                ("s", "b", 0, 0, false),
                ("other", "cc-switch", 0, 0, false),
                ("s", "cc-switch", 0, 0, true),
                ("s", "cc-switch", 25, 0, true),
                ("s", "cc-switch", 25, 7, true),
            ] {
                let db = Arc::new(Database::memory()?);
                let state = build_state(db.clone());
                seed_pricing(&db)?;
                crate::database::lock_conn!(db.conn).execute_batch(
                    "INSERT INTO providers(id,app_type,name,settings_config) VALUES
                     ('a','opencode','Relay','{}'),('b','opencode','Direct','{}')",
                )?;
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("opencode.db");
                let source = rusqlite::Connection::open(&path)?;
                source.execute_batch(
                    "CREATE TABLE session_v2(id TEXT, time_updated INTEGER);
                    CREATE TABLE session_message(id TEXT, session_id TEXT, type TEXT,
                    time_created INTEGER, time_updated INTEGER, data TEXT)",
                )?;
                source.execute("INSERT INTO session_v2 VALUES (?1,1)", [session])?;
                let now = chrono::Utc::now().timestamp_millis();
                let message = serde_json::json!({"model":{"id":"alias","providerID":provider},
                    "time":{"created":now,"completed":now+1},
                    "tokens":{"input":100,"output":20,"cache":{"read":read,"write":write}}});
                source.execute(
                    "INSERT INTO session_message VALUES ('m',?1,'assistant',1,1,?2)",
                    rusqlite::params![session, message.to_string()],
                )?;
                drop(source);
                let sync = || sync_opencode_usage_from_path(&db, &path);
                if native_first {
                    assert_eq!(sync()?.imported, 1);
                }
                let response = serde_json::json!({"id":"proxy-id","model":"resp-model",
                    "usage":{"prompt_tokens":100+read+write,"completion_tokens":20,
                    "prompt_tokens_details":{"cached_tokens":read,"cache_write_tokens":write}}});
                let streaming = native_first;
                let usage = if streaming {
                    TokenUsage::from_openai_stream_events(&[response])
                } else {
                    TokenUsage::from_openai_response(&response)
                }
                .unwrap();
                log_usage_internal(
                    None,
                    &state,
                    "a",
                    false,
                    "opencode",
                    "resp-model",
                    "alias",
                    "resp-model",
                    usage,
                    20,
                    None,
                    streaming,
                    200,
                    Some("s".into()),
                )
                .await;
                if !native_first {
                    assert_eq!(sync()?.imported, 1);
                }
                assert_eq!(sync()?.imported, 0);
                let logs = db.get_request_logs(&Default::default(), 0, 10)?;
                let summary = db.get_usage_summary(None, None, None, None, None)?;
                let expected = if same_request { 1 } else { 2 };
                assert_eq!(logs.total, expected, "{session} {provider} {native_first}");
                assert_eq!(summary.total_requests, u64::from(expected));
                let total = 120 + read + write;
                assert_eq!(summary.real_total_tokens, total * u64::from(expected));
                assert_eq!(
                    db.get_session_usage_summary("opencode", session)?
                        .real_total_tokens,
                    total
                );
                let proxy = logs.data.iter().find(|l| l.provider_id == "a").unwrap();
                assert_eq!(proxy.input_tokens, 100);
                assert_eq!(proxy.input_cost_usd.parse::<f64>().unwrap(), 0.0001);
                let detail = db
                    .get_request_detail(&format!("opencode_session:{session}:m"))?
                    .unwrap();
                assert_eq!(
                    detail.attributed_provider_name.as_deref(),
                    same_request.then_some("Relay")
                );
                if provider == "b" {
                    assert_eq!(detail.provider_name.as_deref(), Some("Direct"));
                }
                // The ordinary filter used by pruning must agree with the dashboard join.
                crate::database::lock_conn!(db.conn)
                    .execute("UPDATE proxy_request_logs SET created_at=1000", [])?;
                assert_eq!(db.rollup_and_prune(30)?, 2);
                let archived = db.get_usage_summary(None, None, None, None, None)?;
                assert_eq!(archived.total_requests, summary.total_requests);
                assert_eq!(archived.real_total_tokens, summary.real_total_tokens);
            }
        }
        Ok(())
    }

    #[tokio::test]
    #[cfg(feature = "session-monitor")]
    async fn dsh_responses_cache_and_native_compaction_count_once() -> Result<(), AppError> {
        for native_first in [false, true] {
            for response_id in [None, Some("resp_abc")] {
                let db = Arc::new(Database::memory()?);
                let state = build_state(db.clone());
                crate::database::lock_conn!(db.conn).execute(
            "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million,
             cache_read_cost_per_million, cache_creation_cost_per_million)
             VALUES ('deployment','Deployment','2','3','1','4')",[],
        )?;
                let raw = serde_json::json!({"input_tokens":100,"output_tokens":20,"cache_read_input_tokens":25,"cache_creation_input_tokens":7});
                let response=crate::proxy::providers::transform_codex_anthropic::build_responses_usage_from_anthropic(Some(&raw));
                let usage = TokenUsage::from_codex_response(
                    &serde_json::json!({"id":response_id,"usage":response}),
                )
                .unwrap();
                let dir = tempfile::tempdir().unwrap();
                let session = dir.path().join("proj/session-one");
                std::fs::create_dir_all(&session).unwrap();
                let event = serde_json::json!({"type":"compaction/summary","time":chrono::Utc::now().timestamp_millis(),
            "data":{"model":"global:m","provider":"cc-switch-router","compactionId":"step",
            "usage":{"inputTokens":100,"outputTokens":20,"cacheReadTokens":25,"cacheWriteTokens":7}}});
                std::fs::write(session.join("session.v4.jsonl"), format!("{event}\n")).unwrap();
                let sync =
                    || crate::services::session_usage_dsh::sync_dsh_usage_from(&db, dir.path());
                if native_first {
                    assert_eq!(sync()?.imported, 1);
                }
                log_usage_internal(
                    None,
                    &state,
                    "relay",
                    false,
                    "dsh",
                    "deployment",
                    "m",
                    "deployment",
                    usage,
                    50,
                    None,
                    false,
                    200,
                    Some("one".into()),
                )
                .await;
                if !native_first {
                    assert_eq!(sync()?.imported, 1);
                }
                assert_eq!(sync()?.imported, 0);
                let rows = db.get_request_logs(&Default::default(), 0, 10)?;
                assert_eq!(rows.total, 1);
                assert_eq!(rows.data[0].provider_id, "relay");
                assert_eq!(rows.data[0].input_tokens, 100);
                // 100 fresh × 2 + 20 output × 3 + 25 reads × 1 + 7 writes × 4.
                assert_eq!(
                    Decimal::from_str(&rows.data[0].total_cost_usd).unwrap(),
                    Decimal::new(313, 6)
                );
                assert_eq!(
                    db.get_usage_summary(None, None, None, None, None)?
                        .real_total_tokens,
                    152
                );
                crate::database::lock_conn!(db.conn)
                    .execute("UPDATE proxy_request_logs SET created_at=1000", [])?;
                assert_eq!(db.rollup_and_prune(30)?, 2);
                assert_eq!(
                    db.get_usage_summary(None, None, None, None, None)?
                        .real_total_tokens,
                    152
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    #[cfg(feature = "session-monitor")]
    async fn agy_gateway_usage_matches_one_native_step_without_counting_twice(
    ) -> Result<(), AppError> {
        for effort in ["High", "Max"] {
            let db = Arc::new(Database::memory()?);
            let state = build_state(db.clone());
            crate::database::lock_conn!(db.conn).execute("INSERT INTO providers(id,app_type,name,settings_config) VALUES ('relay','agy','Gateway','{}')",[])?;
            let trace = crate::proxy::request_trace::RequestTrace::new(db.clone(), true);
            trace
                .attempt(
                    trace.next_attempt(),
                    "agy",
                    "relay",
                    "gemini-3.8-flash",
                    &format!("gemini-3.8-flash@effort-{}", effort.to_ascii_lowercase()),
                    200,
                    None,
                    10,
                    true,
                )
                .await;
            log_usage_internal(
                Some(trace),
                &state,
                "relay",
                false,
                "agy",
                "gemini-3.8-flash",
                &format!("gemini-3.8-flash@effort-{}", effort.to_ascii_lowercase()),
                "gemini-3.8-flash",
                TokenUsage::from_openai_response(
                    &serde_json::json!({"usage":{"prompt_tokens":132,"completion_tokens":60,
                    "prompt_tokens_details":{"cached_tokens":25,"cache_write_tokens":7}}}),
                )
                .unwrap(),
                10,
                None,
                true,
                200,
                None,
            )
            .await;
            let row = serde_json::json!({"type":"PLANNER_RESPONSE","step_index":1,"status":"DONE",
            "created_at":chrono::Utc::now().to_rfc3339(),"model":format!("Gemini 3.8 Flash ({effort})"),
            "input_tokens":100,"output_tokens":60,"cache_read_tokens":25,"cache_write_tokens":7});
            let import = |session: &str| {
                crate::services::session_usage_agy::import_records(
                    &db,
                    session,
                    std::slice::from_ref(&row),
                    None,
                )
            };
            import("first")?;
            let logs = db.get_request_logs(&Default::default(), 0, 10)?;
            assert_eq!(logs.total, 1);
            assert_eq!(
                logs.data[0].attributed_provider_name.as_deref(),
                Some("Gateway")
            );
            assert_eq!(
                db.get_request_detail("agy:first:1")?
                    .unwrap()
                    .attributed_provider_name
                    .as_deref(),
                Some("Gateway")
            );
            assert_eq!(
                db.get_usage_summary(None, None, None, None, None)?
                    .real_total_tokens,
                192
            );
            import("second")?;
            assert_eq!(
                db.get_request_detail("agy:first:1")?
                    .unwrap()
                    .attributed_provider_name,
                None
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn agy_fixed_length_sse_finishes_before_http_releases_the_stream() {
        use super::super::handler_config::OPENAI_PARSER_CONFIG;
        use http_body_util::BodyExt;
        for fixed in [true, false] {
            let (state, ctx) = non_streaming_fixture(AppType::Agy, true).await;
            ctx.trace
                .attempt(
                    ctx.trace.next_attempt(),
                    "agy",
                    &ctx.provider.id,
                    "m",
                    "m",
                    200,
                    None,
                    1,
                    true,
                )
                .await;
            let bytes=Bytes::from_static(b"data: {\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n");
            let mut headers = HeaderMap::new();
            headers.insert("content-type", "text/event-stream".parse().unwrap());
            if fixed {
                headers.insert("content-length", bytes.len().to_string().parse().unwrap());
            }
            let upstream = ProxyResponse::buffered(http::StatusCode::OK, headers, bytes.clone());
            let response =
                handle_streaming(upstream, &ctx, &state, &OPENAI_PARSER_CONFIG, None).await;
            // HTTP consumers may stop polling as soon as the advertised byte count is reached.
            let end = response
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
            let mut body = response.into_body();
            let mut received = Vec::new();
            while Some(received.len()) != end {
                let Some(frame) = body.frame().await else {
                    break;
                };
                received.extend_from_slice(frame.unwrap().data_ref().unwrap());
            }
            drop(body);
            assert_eq!(received, bytes);
            assert_eq!(ctx.trace.status(200), 200);
            let id = format!("attempt:{}:0001", ctx.trace.id);
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if state
                        .db
                        .get_request_detail(&id)
                        .unwrap()
                        .unwrap()
                        .outcome
                        .as_deref()
                        == Some("completed")
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let count: i64 = state
                .db
                .conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(
                count, 0,
                "the native transcript owns successful OpenAI usage"
            );
        }
    }

    #[tokio::test]
    async fn agy_stream_publishes_one_completion_with_its_usage_key() -> Result<(), AppError> {
        let (state, ctx) = non_streaming_fixture(AppType::Agy, true).await;
        ctx.trace
            .attempt(
                ctx.trace.next_attempt(),
                "agy",
                "relay",
                "m",
                "m",
                200,
                None,
                10,
                true,
            )
            .await;
        crate::database::lock_conn!(state.db.conn).execute_batch(
            "CREATE TEMP TABLE completions (usage_key TEXT);
             CREATE TEMP TRIGGER record_completion AFTER UPDATE OF outcome ON proxy_attempt_logs
             WHEN NEW.outcome='completed' BEGIN INSERT INTO completions VALUES (NEW.usage_key); END;"
        )?;
        let collector = create_usage_collector(
            &ctx,
            &state,
            200,
            &super::super::handler_config::OPENAI_PARSER_CONFIG,
        )
        .unwrap();
        collector.push(serde_json::json!({"usage":{"prompt_tokens":132,"completion_tokens":60,"prompt_tokens_details":{"cached_tokens":25,"cache_write_tokens":7}}})).await;
        collector.finish().await;
        collector.finish().await;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let count: i64 = state
                    .db
                    .conn
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT COUNT(*) FROM completions WHERE usage_key='100:60:25:7'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                if count > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let total: i64 = crate::database::lock_conn!(state.db.conn).query_row(
            "SELECT COUNT(*) FROM completions",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(total, 1);
        Ok(())
    }

    #[tokio::test]
    async fn skipped_or_failed_usage_write_still_finishes_the_attempt() -> Result<(), AppError> {
        for archived in [true, false] {
            let db = Arc::new(Database::memory()?);
            let state = build_state(db.clone());
            let trace = crate::proxy::request_trace::RequestTrace::new(db.clone(), true);
            trace
                .attempt(
                    trace.next_attempt(),
                    "dsh",
                    "relay",
                    "m",
                    "m",
                    200,
                    None,
                    1,
                    false,
                )
                .await;
            if archived {
                let conn = crate::database::lock_conn!(db.conn);
                crate::database::usage::remember_session_request(&conn, "dsh_session", "dsh:step")?;
            } else {
                crate::database::lock_conn!(db.conn).execute_batch("CREATE TEMP TRIGGER reject_usage BEFORE INSERT ON proxy_request_logs BEGIN SELECT RAISE(ABORT,'test error'); END;")?;
            }
            let usage = TokenUsage {
                message_id: Some("step".into()),
                input_tokens: 50,
                output_tokens: 10,
                ..Default::default()
            };
            log_usage_internal(
                Some(trace),
                &state,
                "relay",
                false,
                "dsh",
                "m",
                "m",
                "m",
                usage,
                1,
                None,
                false,
                200,
                None,
            )
            .await;
            let rows = db.get_request_logs(
                &crate::database::usage::LogFilters {
                    attempts: true,
                    ..Default::default()
                },
                0,
                10,
            )?;
            assert_eq!(rows.data[0].outcome.as_deref(), Some("completed"));
            assert_eq!(db.get_request_logs(&Default::default(), 0, 10)?.total, 0);
        }

        // Failed status (>= 400) whose usage row fails to persist must stay `failed`.
        let db = Arc::new(Database::memory()?);
        let state = build_state(db.clone());
        let trace = crate::proxy::request_trace::RequestTrace::new(db.clone(), true);
        trace
            .attempt(
                trace.next_attempt(),
                "dsh",
                "relay",
                "m",
                "m",
                503,
                None,
                1,
                false,
            )
            .await;
        crate::database::lock_conn!(db.conn).execute_batch(
            "CREATE TEMP TRIGGER reject_usage_503 BEFORE INSERT ON proxy_request_logs BEGIN SELECT RAISE(ABORT,'test error'); END;",
        )?;
        log_usage_internal(
            Some(trace),
            &state,
            "relay",
            false,
            "dsh",
            "m",
            "m",
            "m",
            TokenUsage::default(),
            1,
            None,
            false,
            503,
            None,
        )
        .await;
        let rows = db.get_request_logs(
            &crate::database::usage::LogFilters {
                attempts: true,
                ..Default::default()
            },
            0,
            10,
        )?;
        assert_eq!(rows.data[0].outcome.as_deref(), Some("failed"));
        assert_eq!(db.get_request_logs(&Default::default(), 0, 10)?.total, 0);
        Ok(())
    }

    #[tokio::test]
    async fn agy_success_without_native_identity_finishes_attempt() -> Result<(), AppError> {
        let db = Arc::new(Database::memory()?);
        let state = build_state(db.clone());
        let trace = crate::proxy::request_trace::RequestTrace::new(db.clone(), true);
        let number = trace.next_attempt();
        trace.set_session_id("cascade-non-stream");
        trace
            .attempt(
                number,
                "agy",
                "agy-provider",
                "gemini-2.5-pro",
                "gemini-2.5-pro",
                200,
                None,
                15,
                false,
            )
            .await;

        let usage = TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            cache_creation_1h_tokens: 0,
            model: Some("gemini-2.5-pro".to_string()),
            message_id: None,
        };
        log_usage_internal(
            Some(trace.clone()),
            &state,
            "agy-provider",
            false,
            "agy",
            "gemini-2.5-pro",
            "gemini-2.5-pro",
            "gemini-2.5-pro",
            usage,
            15,
            None,
            false,
            200,
            Some("cascade-non-stream".to_string()),
        )
        .await;

        let detail = db
            .get_request_detail(&format!("attempt:{}:{number:04}", trace.id))?
            .expect("attempt row exists");
        assert_eq!(detail.outcome.as_deref(), Some("completed"));
        Ok(())
    }

    #[tokio::test]
    async fn test_request_pricing_mode_anchors_to_outbound_model() -> Result<(), AppError> {
        let db = Arc::new(Database::memory()?);
        let app_type = "claude";

        db.set_pricing_model_source(&AppType::Claude, "request")
            .await?;
        seed_pricing(&db)?;
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('outbound-model', 'Outbound Model', '4.0', '0')",
                [],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }

        insert_provider(&db, "provider-3", app_type, ProviderMeta::default())?;

        let state = build_state(db.clone());
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            cache_creation_1h_tokens: 0,
            model: None,
            message_id: None,
        };

        // 路由接管场景：客户端请求 req-model（$2/M），代理实际发出 outbound-model
        // （$4/M），上游回显 resp-model。「按请求计价」必须锚定实际发出的模型。
        log_usage_internal(
            None,
            &state,
            "provider-3",
            false,
            app_type,
            "resp-model",
            "req-model",
            "outbound-model",
            usage,
            10,
            None,
            false,
            200,
            None,
        )
        .await;

        let conn = crate::database::lock_conn!(db.conn);
        let (model, request_model, total_cost): (String, String, String) = conn
            .query_row(
                "SELECT model, request_model, total_cost_usd
                 FROM proxy_request_logs WHERE provider_id = ?1",
                ["provider-3"],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        // model / request_model 列不受计价锚点影响
        assert_eq!(model, "resp-model");
        assert_eq!(request_model, "req-model");
        // 按 outbound-model（$4/M）计价，而不是 req-model（$2/M）或 resp-model（$1/M）
        assert_eq!(
            Decimal::from_str(&total_cost).unwrap(),
            Decimal::from_str("4").unwrap()
        );
        Ok(())
    }

    // #7818 回归闸门：使用量写入必须离开异步执行器线程。
    // Database 全局只有单把 std::sync::Mutex<Connection>，先让专用线程占住
    // 这把锁模拟慢盘/竞争。修复前，log_usage_internal 会在当前 tokio worker
    // 上同步等锁，单线程（current_thread）运行时被整个卡死，下方的心跳
    // sleep 只能在锁释放（约 500ms）后才会醒来；修复后写入走阻塞线程池，
    // sleep 照常在 100ms 触发。
    #[tokio::test]
    async fn log_usage_write_does_not_block_the_async_runtime() -> Result<(), AppError> {
        use std::thread;
        use std::time::{Duration, Instant};

        let db = Arc::new(Database::memory()?);
        let app_type = "claude";

        db.set_pricing_model_source(&AppType::Claude, "response")
            .await?;
        seed_pricing(&db)?;
        insert_provider(&db, "provider-busy", app_type, ProviderMeta::default())?;

        let state = build_state(db.clone());
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            cache_creation_1h_tokens: 0,
            model: None,
            message_id: None,
        };

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let blocker_db = db.clone();
        let blocker = thread::spawn(move || {
            let _guard = blocker_db.conn.lock().expect("占锁失败");
            locked_tx.send(()).expect("通知占锁失败");
            // 无论被测代码走哪条路径都定时释放，测试不会挂死
            thread::sleep(Duration::from_millis(500));
        });
        locked_rx.recv().expect("接收占锁通知失败");

        let writer = tokio::spawn(async move {
            log_usage_internal(
                None,
                &state,
                "provider-busy",
                false,
                app_type,
                "resp-model",
                "req-model",
                "req-model",
                usage,
                10,
                None,
                false,
                200,
                None,
            )
            .await;
        });

        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let heartbeat = start.elapsed();
        blocker.join().expect("占锁线程 panic");
        writer.await.expect("使用量写入任务 panic");

        assert!(
            heartbeat < Duration::from_millis(300),
            "使用量写入阻塞了异步执行器 {heartbeat:?}（应移到阻塞线程池执行）"
        );

        // 锁释放后记录最终仍要落库
        let conn = crate::database::lock_conn!(db.conn);
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE provider_id = ?1",
                ["provider-busy"],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        assert_eq!(count, 1);
        Ok(())
    }

    /// Gemini `alt=sse` 流式响应（Antigravity 等 Gemini 客户端）经透传流后，
    /// 尾 chunk 的 usageMetadata 必须能被收集并解析成 token usage。
    #[tokio::test]
    async fn gemini_sse_stream_feeds_collector_and_parses_usage() {
        use crate::proxy::usage::parser::TokenUsage;
        use futures::StreamExt;

        let sse_body = concat!(
            "data: {\"responseId\":\"resp_1\",\"modelVersion\":\"gemini-3.8-flash\",\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"he\"}]}}]}\n\n",
            "data: {\"responseId\":\"resp_1\",\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"llo\"}]}}]}\n\n",
            "data: {\"responseId\":\"resp_1\",\"candidates\":[],\"usageMetadata\":{\"promptTokenCount\":258,\"totalTokenCount\":277,\"cachedContentTokenCount\":160}}\n\n",
        );

        let collected = Arc::new(std::sync::Mutex::new(Vec::new()));
        let collector = SseUsageCollector::new(
            std::time::Instant::now(),
            Some(|data| data.contains("\"usageMetadata\"") || data.contains("\"modelVersion\"")),
            {
                let collected = collected.clone();
                move |events, _| {
                    *collected.lock().unwrap() = events;
                }
            },
        );

        let stream = futures::stream::iter(vec![Ok::<_, std::io::Error>(
            sse_body.as_bytes().to_vec().into(),
        )]);
        let passthrough = create_logged_passthrough_stream(
            stream,
            "test",
            Some(collector),
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            },
            None,
        );
        futures::pin_mut!(passthrough);
        while let Some(chunk) = passthrough.next().await {
            chunk.expect("passthrough chunk");
        }

        let events = collected.lock().unwrap().clone();
        assert_eq!(
            events.len(),
            2,
            "含 modelVersion 的首 chunk 与含 usageMetadata 的尾 chunk 都应被收集: {events:?}"
        );
        let usage =
            TokenUsage::from_gemini_stream_chunks(&events).expect("Gemini 流式 usage 应可解析");
        assert_eq!(usage.input_tokens, 258);
        assert_eq!(usage.output_tokens, 19);
        assert_eq!(usage.cache_read_tokens, 160);
        assert_eq!(usage.model.as_deref(), Some("gemini-3.8-flash"));
        assert_eq!(usage.message_id.as_deref(), Some("resp_1"));
    }
}
