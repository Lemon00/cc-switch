//! 请求上下文模块
//!
//! 提供请求生命周期的上下文管理，封装通用初始化逻辑

use crate::app_config::AppType;
use crate::mode::stack::StackTarget;
use crate::provider::Provider;
use crate::proxy::{
    extract_session_id,
    forwarder::RequestForwarder,
    server::ProxyState,
    types::{AppProxyConfig, OptimizerConfig, RectifierConfig},
    ProxyError,
};
use axum::http::HeaderMap;
use std::time::Instant;

/// 流式超时配置
#[derive(Debug, Clone, Copy)]
pub struct StreamingTimeoutConfig {
    /// 首字节超时（秒），0 表示禁用
    pub first_byte_timeout: u64,
    /// 静默期超时（秒），0 表示禁用
    pub idle_timeout: u64,
}

/// 请求上下文
///
/// 贯穿整个请求生命周期，包含：
/// - 计时信息
/// - 应用级代理配置（per-app）
/// - 选中的 Provider 列表（用于故障转移）
/// - 请求模型名称
/// - 日志标签
/// - Session ID（用于日志关联）
pub struct RequestContext {
    pub trace: std::sync::Arc<super::request_trace::RequestTrace>,
    /// 请求开始时间
    pub start_time: Instant,
    /// 应用级代理配置（per-app，包含重试次数和超时配置）
    pub app_config: AppProxyConfig,
    /// 选中的 Provider（故障转移链的第一个）
    pub provider: Provider,
    /// 完整的 Provider 列表（用于故障转移）
    providers: Vec<Provider>,
    /// 请求开始时的"当前供应商"（用于判断是否需要同步 UI/托盘）
    ///
    /// 这里使用本地 settings 的设备级 current provider。
    /// 代理模式下如果实际使用的 provider 与此不一致，会触发切换以确保 UI 始终准确。
    pub current_provider_id: String,
    pub(crate) route_revision: u64,
    /// 请求中的模型名称
    pub request_model: String,
    /// 实际发往上游的模型名（路由接管/模型映射后的真值，forward 成功后回填）。
    ///
    /// usage 归因的兜底顺序：上游响应回显 → outbound_model → request_model。
    /// 不能直接用 request_model 兜底：接管场景下它是映射前的客户端别名。
    pub outbound_model: Option<String>,
    /// Fallback for Codex responses that do not report the tier actually served.
    pub(crate) requested_fast: bool,
    /// 日志标签（如 "Claude"、"Codex"、"Gemini"）
    pub tag: &'static str,
    /// 应用类型字符串（如 "claude"、"codex"、"gemini"）
    pub app_type_str: &'static str,
    /// 应用类型（预留，目前通过 app_type_str 使用）
    #[allow(dead_code)]
    pub app_type: AppType,
    /// Session ID（从客户端请求提取或新生成）
    pub session_id: String,
    /// Session ID 是否由客户端提供。生成的 UUID 不能作为上游缓存 key，否则每个请求都会换 key。
    pub session_client_provided: bool,
    /// 整流器配置
    pub rectifier_config: RectifierConfig,
    /// 优化器配置
    pub optimizer_config: OptimizerConfig,

    /// 已解析的聚合模型：固定账号或公共模型池；始终保留所选模型，不改默认账号。
    pub is_stack: bool,
}

impl RequestContext {
    /// A generated routing UUID cannot identify a native session for any app.
    pub(super) fn usage_session_id(&self) -> Option<String> {
        self.session_client_provided
            .then(|| self.session_id.clone())
    }

    /// 创建请求上下文
    ///
    /// # Arguments
    /// * `state` - 代理服务器状态
    /// * `body` - 请求体 JSON
    /// * `headers` - 请求头（用于提取 Session ID）
    /// * `app_type` - 应用类型
    /// * `tag` - 日志标签
    /// * `app_type_str` - 应用类型字符串
    /// * `stack` - Stack 模型的目标（请求体里的 `model` 已换成上游名）
    ///
    /// # Errors
    /// 返回 `ProxyError` 如果 Provider 选择失败
    pub async fn new(
        state: &ProxyState,
        body: &serde_json::Value,
        headers: &HeaderMap,
        app_type: AppType,
        tag: &'static str,
        app_type_str: &'static str,
        stack: Option<StackTarget>,
    ) -> Result<Self, ProxyError> {
        let start_time = Instant::now();
        let route_revision = state.db.route_revision(&app_type);

        // 从数据库读取应用级代理配置（per-app）
        let mut app_config = state
            .db
            .get_proxy_config_for_app(&app_type)
            .await
            .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;

        // 从数据库读取整流器配置
        let rectifier_config = state.db.get_rectifier_config().unwrap_or_default();
        let optimizer_config = state.db.get_optimizer_config().unwrap_or_default();

        // 提取 Session ID
        let session_result = extract_session_id(headers, body, app_type_str);
        let session_id = session_result.session_id;

        log::debug!(
            "[{}] Session ID: {} (from {:?}, client_provided: {})",
            tag,
            session_id,
            session_result.source,
            session_result.client_provided
        );

        let is_stack = stack.is_some();
        let trace = super::request_trace::RequestTrace::new(
            state.db.clone(),
            super::response_processor::usage_logging_enabled(state),
        );
        if session_result.client_provided {
            trace.set_session_id(session_id.clone());
        }
        let (provider, providers, current_provider_id, request_model) = match stack {
            Some(target) => {
                let fallback = target.provider.clone();
                app_config.auto_failover_enabled = !target.candidates.is_empty();
                let providers = if target.candidates.is_empty() {
                    vec![target.provider]
                } else {
                    let pool_name = if app_type == AppType::Claude {
                        crate::model_names::strip_one_m_suffix_for_upstream(&target.original_model)
                    } else {
                        &target.original_model
                    };
                    let selection = state
                        .provider_router
                        .select_model_pool_explained(
                            &app_type,
                            pool_name,
                            target.candidates,
                            session_result
                                .client_provided
                                .then_some(session_id.as_str()),
                        )
                        .await
                        .map_err(|e| match e {
                            crate::error::AppError::AllProvidersCircuitOpen => {
                                ProxyError::AllProvidersCircuitOpen
                            }
                            _ => ProxyError::DatabaseError(e.to_string()),
                        })?;
                    trace.set_routing(selection.decision, selection.binding, selection.progress);
                    selection.providers
                };
                let provider = providers.first().cloned().unwrap_or(fallback);
                log::debug!(
                    "[{}] Stacked model {} → provider {}, upstream model {}, session: {}",
                    tag,
                    target.original_model,
                    provider.name,
                    target.upstream_model,
                    session_id
                );
                let current_provider_id = provider.id.clone();
                (
                    provider,
                    providers,
                    current_provider_id,
                    target.original_model,
                )
            }
            None => {
                let current_provider = crate::mode::current::provider_in_use(&state.db, &app_type)
                    .ok()
                    .flatten();
                let current_provider_id = current_provider
                    .as_ref()
                    .map(|provider| provider.id.clone())
                    .unwrap_or_default();

                // 从请求体提取模型名称
                let request_model = body
                    .get("model")
                    .and_then(|m| m.as_str())
                    .unwrap_or("unknown")
                    .to_string();

                // 聚合模式的不带前缀请求仍只发往默认账号。公共模型池已在上面的
                // StackTarget 分支中启用故障转移，不使用普通路由的队列。
                let stack_mode = app_config.auto_failover_enabled
                    && crate::mode::stack::stack_mode_now(&app_type);
                let providers = if stack_mode {
                    app_config.auto_failover_enabled = false;
                    vec![current_provider.ok_or(ProxyError::NoProvidersConfigured)?]
                } else {
                    // 使用共享的 ProviderRouter 选择 Provider（熔断器状态跨请求保持）
                    // 注意：只在这里调用一次，结果传递给 forwarder，避免重复消耗 HalfOpen 名额
                    state
                        .provider_router
                        .select_providers_with_current(
                            &app_type,
                            current_provider,
                            app_config.auto_failover_enabled,
                        )
                        .await
                        .map_err(|e| match e {
                            crate::error::AppError::AllProvidersCircuitOpen => {
                                ProxyError::AllProvidersCircuitOpen
                            }
                            crate::error::AppError::NoProvidersConfigured => {
                                ProxyError::NoProvidersConfigured
                            }
                            _ => ProxyError::DatabaseError(e.to_string()),
                        })?
                };

                let provider = providers
                    .first()
                    .cloned()
                    .ok_or(ProxyError::NoAvailableProvider)?;

                log::debug!(
                    "[{}] Provider: {}, model: {}, failover chain: {} providers, session: {}",
                    tag,
                    provider.name,
                    request_model,
                    providers.len(),
                    session_id
                );
                (provider, providers, current_provider_id, request_model)
            }
        };

        Ok(Self {
            trace,
            start_time,
            app_config,
            provider,
            providers,
            current_provider_id,
            route_revision,
            request_model,
            outbound_model: None,
            requested_fast: app_type_str == "codex"
                && super::usage::codex_pricing::fast_tier(body).unwrap_or(false),
            tag,
            app_type_str,
            app_type,
            session_id,
            session_client_provided: session_result.client_provided,
            rectifier_config,
            optimizer_config,

            is_stack,
        })
    }

    /// 创建 RequestForwarder
    ///
    /// 使用共享的 ProviderRouter，确保熔断器状态跨请求保持
    ///
    /// 配置生效规则：
    /// - 故障转移开启：超时配置正常生效（0 表示禁用超时）
    /// - 故障转移关闭：超时配置不生效（全部传入 0）
    pub fn create_forwarder(&self, state: &ProxyState) -> RequestForwarder {
        let (non_streaming_timeout, first_byte_timeout, idle_timeout) =
            if self.app_config.auto_failover_enabled {
                // 故障转移开启：使用配置的值（0 = 禁用超时）
                (
                    self.app_config.non_streaming_timeout as u64,
                    self.app_config.streaming_first_byte_timeout as u64,
                    self.app_config.streaming_idle_timeout as u64,
                )
            } else {
                // 故障转移关闭：不启用超时配置
                log::debug!(
                    "[{}] Failover disabled, timeout configs are bypassed",
                    self.tag
                );
                (0, 0, 0)
            };

        // 故障转移关闭时强制 max_retries=0（仅尝试 1 个 provider），与「不超时 + 不切换」语义一致。
        let max_retries = if self.app_config.auto_failover_enabled {
            self.app_config.max_retries
        } else {
            0
        };

        RequestForwarder::new(
            state.provider_router.clone(),
            non_streaming_timeout,
            state.status.clone(),
            state.current_providers.clone(),
            state.gemini_shadow.clone(),
            state.codex_chat_history.clone(),
            state.hooks.clone(),
            self.current_provider_id.clone(),
            self.session_id.clone(),
            self.session_client_provided,
            first_byte_timeout,
            idle_timeout,
            self.rectifier_config.clone(),
            self.optimizer_config.clone(),
            max_retries,
        )
        .stack_request(self.is_stack)
        .client_model(&self.request_model)
        .failover_chain(self.app_config.auto_failover_enabled)
        .route_revision(self.route_revision)
        .with_trace(self.trace.clone())
    }

    /// 获取 Provider 列表（用于故障转移）
    ///
    /// 返回在创建上下文时已选择的 providers，避免重复调用 select_providers()
    pub fn get_providers(&self) -> &[Provider] {
        &self.providers
    }

    /// 计算请求延迟（毫秒）
    #[inline]
    pub fn latency_ms(&self) -> u64 {
        self.start_time.elapsed().as_millis() as u64
    }

    /// 获取流式超时配置
    ///
    /// 配置生效规则：
    /// - 故障转移开启：返回配置的值（0 表示禁用超时检查）
    /// - 故障转移关闭：返回 0（禁用超时检查）
    #[inline]
    pub fn streaming_timeout_config(&self) -> StreamingTimeoutConfig {
        if self.app_config.auto_failover_enabled {
            // 故障转移开启：使用配置的值（0 = 禁用超时）
            StreamingTimeoutConfig {
                first_byte_timeout: self.app_config.streaming_first_byte_timeout as u64,
                idle_timeout: self.app_config.streaming_idle_timeout as u64,
            }
        } else {
            // 故障转移关闭：禁用流式超时检查
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            }
        }
    }
}

/// 模型本身也能带冒号（如 mistral:latest），只剥离末尾的 API 方法。
pub(super) fn split_gemini_method(rest: &str) -> (&str, Option<&str>) {
    match rest.rsplit_once(':') {
        Some((
            model,
            method @ ("generateContent"
            | "streamGenerateContent"
            | "countTokens"
            | "embedContent"
            | "batchEmbedContents"
            | "batchGenerateContent"
            | "predict"
            | "predictLongRunning"),
        )) => (model, Some(method)),
        _ => (rest, None),
    }
}

/// Pull the Gemini model name out of an API path.
///
/// Accepts forms like `/v1beta/models/gemini-pro:generateContent`,
/// `/v1/models/gemini-1.5-flash`, `gemini/v1beta/models/<model>:streamGenerateContent`.
/// Returns `None` when no `models/<name>` segment is present.
pub fn extract_gemini_model_from_path(endpoint: &str) -> Option<String> {
    let path = endpoint.split('?').next()?;
    let rest = path
        .strip_prefix("models/")
        .or_else(|| path.split_once("/models/").map(|(_, rest)| rest))?;
    // AGY 的中转模型可以带 vendor/ 前缀，档位标记也可能写成 %40。
    let (model, _) = split_gemini_method(rest);
    (!model.is_empty()).then(|| model.replace("%40", "@"))
}

pub(super) fn is_stream_request(app: &AppType, endpoint: &str, body: &serde_json::Value) -> bool {
    body["stream"].as_bool().unwrap_or(false)
        || (*app == AppType::Agy
            && endpoint
                .split('?')
                .next()
                .is_some_and(|path| path.ends_with(":streamGenerateContent")))
}

#[cfg(test)]
mod tests {
    use super::extract_gemini_model_from_path;

    #[test]
    fn agy_usage_preserves_the_full_model_and_decodes_effort() {
        let path = "/v1beta/models/vendor/gemini-pro%40effort-high:streamGenerateContent";
        assert_eq!(
            extract_gemini_model_from_path(path).as_deref(),
            Some("vendor/gemini-pro@effort-high")
        );
        let mut body = serde_json::json!({});
        assert!(super::is_stream_request(
            &super::AppType::Agy,
            &format!("{path}?alt=sse"),
            &body
        ));
        assert!(!super::is_stream_request(
            &super::AppType::Agy,
            "/v1beta/models/gemini:generateContent",
            &body
        ));
        let (upstream, _) =
            crate::proxy::providers::agy::rewrite_effort_variant(path, &mut body).unwrap();
        assert_eq!(
            extract_gemini_model_from_path(&upstream).as_deref(),
            Some("vendor/gemini-pro")
        );
    }

    #[test]
    fn extract_model_with_action() {
        assert_eq!(
            extract_gemini_model_from_path("/v1beta/models/gemini-pro:generateContent").as_deref(),
            Some("gemini-pro"),
        );
    }

    #[test]
    fn extract_model_with_dotted_version() {
        assert_eq!(
            extract_gemini_model_from_path("/v1beta/models/gemini-1.5-flash:streamGenerateContent")
                .as_deref(),
            Some("gemini-1.5-flash"),
        );
    }

    #[test]
    fn extract_model_without_action() {
        assert_eq!(
            extract_gemini_model_from_path("/v1/models/gemini-1.5-pro").as_deref(),
            Some("gemini-1.5-pro"),
        );
    }

    #[test]
    fn extract_model_with_proxy_prefix() {
        assert_eq!(
            extract_gemini_model_from_path("/gemini/v1beta/models/gemini-2.0-flash:countTokens")
                .as_deref(),
            Some("gemini-2.0-flash"),
        );
    }

    #[test]
    fn extract_model_with_query_string() {
        assert_eq!(
            extract_gemini_model_from_path("/v1beta/models/gemini-pro:generateContent?key=abc")
                .as_deref(),
            Some("gemini-pro"),
        );
    }

    #[test]
    fn extract_model_missing_segment() {
        assert_eq!(extract_gemini_model_from_path("/v1beta/operations"), None);
    }

    #[test]
    fn extract_model_trailing_models_segment() {
        // `/v1beta/models` (list endpoint) has no following segment → None.
        assert_eq!(extract_gemini_model_from_path("/v1beta/models"), None);
    }

    #[test]
    fn extract_model_get_with_query_only() {
        // GET /v1beta/models/<id>?key=... 无 action verb，仅靠 ':' 拆分会把 query 带进 model 名。
        // 修复后应该把 query 剥掉。
        assert_eq!(
            extract_gemini_model_from_path("/v1beta/models/gemini-pro?key=abc").as_deref(),
            Some("gemini-pro"),
        );
    }

    #[test]
    fn extract_model_get_with_proxy_prefix_and_query() {
        assert_eq!(
            extract_gemini_model_from_path("/gemini/v1beta/models/gemini-2.0-flash?key=abc")
                .as_deref(),
            Some("gemini-2.0-flash"),
        );
    }
}
