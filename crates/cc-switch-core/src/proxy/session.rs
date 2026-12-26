//! Proxy Session - 请求会话管理
//!
//! 为每个代理请求创建会话上下文，在整个请求生命周期中跟踪状态和元数据。
//!
//! ## Session ID 提取
//!
//! 支持从客户端请求中提取 Session ID，用于关联同一对话的多个请求：
//! - Claude Code: 从会话 headers、`metadata.user_id` (JSON 字符串或旧版
//!   `user_xxx_session_yyy` 格式) 或 `metadata.session_id` 提取
//! - Codex: 从 headers 中的 `session_id` / `x-session-id` / `session-id` / `thread-id` 或 `metadata.session_id` 提取
//! - OpenCode: 从 header `x-opencode-session` 或 `metadata.session_id` 提取
//! - DSH: 优先读取 `x-dsh-session-id`，缺失时读取元数据
//! - Antigravity: 从 `labels.cascade_id` 提取会话 ID
//! - 其他: 从 `metadata.session_id` 提取，缺失时生成新的 UUID

use axum::http::HeaderMap;
use uuid::Uuid;

// ============================================================================
// Session ID 提取器
// ============================================================================

/// Session ID 来源
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionIdSource {
    /// 从 metadata.user_id 提取 (Claude)
    MetadataUserId,
    /// 从 metadata.session_id 提取
    MetadataSessionId,
    /// 从 headers 提取
    Header,
    /// 新生成
    Generated,
}

/// Session ID 提取结果
#[derive(Debug, Clone)]
pub struct SessionIdResult {
    /// 提取或生成的 Session ID
    pub session_id: String,
    /// Session ID 来源
    pub source: SessionIdSource,
    /// 是否为客户端提供的 ID（非新生成）
    pub client_provided: bool,
}

/// 从请求中提取或生成 Session ID
///
/// 轻量化实现，提取 session_id 用于关联请求及上游缓存身份，不做复杂的 Session 管理。
///
/// ## 提取优先级
///
/// ### Claude Code 请求
/// 1. Headers: `x-claude-code-session-id` 或 `claude-code-session-id`
/// 2. `metadata.user_id` → JSON 字符串中的 `session_id` 或旧版 `_session_` 后缀
/// 3. `metadata.session_id` → 直接使用
/// 4. 生成新 UUID
///
/// ### Codex 请求
/// 1. Headers: `session_id` → `x-session-id` → `session-id` → `thread-id`
/// 2. `metadata.session_id`
/// 3. 生成新 UUID
///
/// ## 示例
///
/// ```ignore
/// let result = extract_session_id(&headers, &body, "claude");
/// println!("Session ID: {} (from {:?})", result.session_id, result.source);
/// ```
pub fn extract_session_id(
    headers: &HeaderMap,
    body: &serde_json::Value,
    client_format: &str,
) -> SessionIdResult {
    if client_format == "claude" {
        return extract_claude_session(headers, body).unwrap_or_else(generate_new_session_id);
    }

    // Responses 请求使用稳定的 Codex 会话标识。
    if matches!(client_format, "codex" | "openai") {
        let prefix = "codex";
        return extract_responses_session(headers, body, prefix)
            .unwrap_or_else(generate_new_session_id);
    }

    if matches!(client_format, "opencode" | "dsh") {
        let header = if client_format == "dsh" {
            "x-dsh-session-id"
        } else {
            "x-opencode-session"
        };
        if let Some(session_id) = headers
            .get(header)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|id| !id.is_empty() && !id.contains(':'))
        {
            return SessionIdResult {
                session_id: session_id.to_string(),
                source: SessionIdSource::Header,
                client_provided: true,
            };
        }
        return body
            .pointer("/metadata/session_id")
            .and_then(|id| id.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty() && !id.contains(':'))
            .map(|id| SessionIdResult {
                session_id: id.into(),
                source: SessionIdSource::MetadataSessionId,
                client_provided: true,
            })
            .unwrap_or_else(generate_new_session_id);
    }

    // Antigravity 的会话用量以 labels.cascade_id 为 session_id；沿用相同 ID
    // 记入 attempt，才能把无 native step identity 的成功请求关联回会话用量。
    if client_format == "agy" {
        if let Some(session_id) = body
            .get("labels")
            .and_then(|labels| labels.get("cascade_id"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty() && !id.contains(':'))
        {
            return SessionIdResult {
                session_id: session_id.to_string(),
                source: SessionIdSource::MetadataSessionId,
                client_provided: true,
            };
        }
        return generate_new_session_id();
    }

    // Other compatible clients may supply metadata.session_id.
    if let Some(result) = extract_from_metadata(body) {
        return result;
    }

    // 兜底：生成新 Session ID
    generate_new_session_id()
}

/// 提取 Claude Session ID
fn extract_claude_session(
    headers: &HeaderMap,
    body: &serde_json::Value,
) -> Option<SessionIdResult> {
    for header_name in &["x-claude-code-session-id", "claude-code-session-id"] {
        if let Some(value) = headers.get(*header_name) {
            if let Ok(session_id) = value.to_str() {
                let session_id = session_id.trim();
                if !session_id.is_empty() {
                    return Some(SessionIdResult {
                        session_id: session_id.to_string(),
                        source: SessionIdSource::Header,
                        client_provided: true,
                    });
                }
            }
        }
    }

    extract_from_metadata(body)
}

/// 提取 Responses 客户端的 Session ID
fn extract_responses_session(
    headers: &HeaderMap,
    body: &serde_json::Value,
    prefix: &str,
) -> Option<SessionIdResult> {
    // 1. 从 headers 提取
    // 保留旧拼写的优先级；原生 session-id 优先于 thread-id 回退。
    let header_names = &["session_id", "x-session-id", "session-id", "thread-id"];
    for header_name in header_names {
        if let Some(value) = headers.get(*header_name) {
            if let Ok(session_id) = value.to_str() {
                let session_id = session_id.trim();
                // Responses 客户端的 Session ID 通常较长（UUID 格式）
                if session_id.len() > 20 {
                    return Some(SessionIdResult {
                        session_id: format!("{prefix}_{session_id}"),
                        source: SessionIdSource::Header,
                        client_provided: true,
                    });
                }
            }
        }
    }

    // 2. 从 body.metadata.session_id 提取
    if let Some(session_id) = body
        .get("metadata")
        .and_then(|m| m.get("session_id"))
        .and_then(|v| v.as_str())
    {
        let session_id = session_id.trim();
        if session_id.len() > 10 {
            return Some(SessionIdResult {
                session_id: format!("{prefix}_{session_id}"),
                source: SessionIdSource::MetadataSessionId,
                client_provided: true,
            });
        }
    }

    // previous_response_id 是 Responses 协议里的响应游标，不是稳定会话身份。
    // Chat/Responses 桥接时该值通常来自上游每轮返回的随机 response id；
    // 若把它当 prompt_cache_key 或 Codex session header，会导致每轮请求换缓存 key。

    None
}

/// 从 metadata 提取 Session ID (Claude)
fn extract_from_metadata(body: &serde_json::Value) -> Option<SessionIdResult> {
    let metadata = body.get("metadata")?;

    // 1. 从 metadata.user_id 提取（JSON 字符串或旧版 _session_ 后缀）
    if let Some(user_id) = metadata.get("user_id").and_then(|v| v.as_str()) {
        if let Some(session_id) = parse_session_from_user_id(user_id) {
            return Some(SessionIdResult {
                session_id,
                source: SessionIdSource::MetadataUserId,
                client_provided: true,
            });
        }
    }

    // 2. 直接从 metadata.session_id 提取
    if let Some(session_id) = metadata.get("session_id").and_then(|v| v.as_str()) {
        let session_id = session_id.trim();
        if !session_id.is_empty() {
            return Some(SessionIdResult {
                session_id: session_id.to_string(),
                source: SessionIdSource::MetadataSessionId,
                client_provided: true,
            });
        }
    }

    None
}

/// 从 user_id 解析 session_id
///
/// 支持 JSON 对象字符串中的 `session_id` 和旧版 `user_identifier_session_actual_session_id`。
pub(super) fn parse_session_from_user_id(user_id: &str) -> Option<String> {
    let trimmed = user_id.trim();
    if trimmed.starts_with('{') {
        // 新版 Claude Code 将会话元数据编码为 JSON 字符串。只读取当前 session_id，
        // 不把 device/account/parent ID 或 JSON 字段里的 _session_ 文本当作会话。
        let metadata: serde_json::Value = serde_json::from_str(trimmed).ok()?;
        let session_id = metadata.get("session_id")?.as_str()?.trim();
        return (!session_id.is_empty()).then(|| session_id.to_string());
    }

    // 查找 "_session_" 分隔符
    if let Some(pos) = user_id.find("_session_") {
        let session_id = &user_id[pos + 9..]; // "_session_" 长度为 9
        if !session_id.is_empty() {
            return Some(session_id.to_string());
        }
    }
    None
}

/// 生成新的 Session ID
fn generate_new_session_id() -> SessionIdResult {
    SessionIdResult {
        session_id: Uuid::new_v4().to_string(),
        source: SessionIdSource::Generated,
        client_provided: false,
    }
}

#[cfg(test)]
pub mod header_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // ========== Session ID 提取测试 ==========

    #[test]
    fn test_claude_json_user_id_keeps_session_across_requests() {
        let headers = HeaderMap::new();
        for client_format in ["claude"] {
            for turn in 0..3 {
                let body = json!({
                    "metadata": { "user_id": json!({
                        "device_id": "device_session_not-the-session",
                        "account_uuid": "account-123",
                        "session_id": "conversation-123",
                        "parent_session_id": "parent-456",
                        "ti": turn
                    }).to_string() },
                    "messages": [{"role": "user", "content": format!("turn {turn}")}]
                });
                let result = extract_session_id(&headers, &body, client_format);
                assert_eq!(result.session_id, "conversation-123");
                assert_eq!(result.source, SessionIdSource::MetadataUserId);
                assert!(result.client_provided);
            }
        }
    }

    #[test]
    fn dsh_header_takes_precedence_over_metadata_and_generated_ids() {
        let mut headers = HeaderMap::new();
        headers.insert("x-dsh-session-id", " native-id ".parse().unwrap());
        let body = json!({"metadata":{"session_id":"other"}});
        let id = extract_session_id(&headers, &body, "dsh");
        assert_eq!(id.session_id, "native-id");
        assert!(id.client_provided);
        assert!(!extract_session_id(&headers, &json!({}), "opencode").client_provided);
    }

    #[test]
    fn session_fallback_respects_the_client_protocol() {
        let mut headers = HeaderMap::new();
        headers.insert("x-claude-code-session-id", "  ".parse().unwrap());
        let body = json!({"metadata":{"session_id":"short"}});
        assert_eq!(
            extract_session_id(&headers, &body, "claude").session_id,
            "short"
        );
        for app in ["agy", "codex"] {
            assert!(!extract_session_id(&headers, &body, app).client_provided);
        }
    }

    #[test]
    fn agy_cascade_id_is_the_session_identity_used_by_native_usage() {
        let body = json!({
            "labels": {"cascade_id": "cascade-123", "last_step_index": "4"},
            "contents": []
        });
        let result = extract_session_id(&HeaderMap::new(), &body, "agy");
        assert_eq!(result.session_id, "cascade-123");
        assert_eq!(result.source, SessionIdSource::MetadataSessionId);
        assert!(result.client_provided);
    }

    #[test]
    fn opencode_uses_x_opencode_session_header() {
        let mut headers = HeaderMap::new();
        headers.insert("x-opencode-session", "ses_header_123".parse().unwrap());
        let body = json!({"metadata": {"session_id": "body-session"}});
        let result = extract_session_id(&headers, &body, "opencode");
        assert_eq!(result.session_id, "ses_header_123");
        assert_eq!(result.source, SessionIdSource::Header);
        assert!(result.client_provided);

        let mut colon_headers = HeaderMap::new();
        colon_headers.insert("x-opencode-session", "bad:id".parse().unwrap());
        let fallback = extract_session_id(&colon_headers, &body, "opencode");
        assert_eq!(fallback.session_id, "body-session");
        assert_eq!(fallback.source, SessionIdSource::MetadataSessionId);
    }

    #[test]
    fn openai_compatible_clients_keep_metadata_session_id_for_usage_attribution() {
        let body = json!({"metadata": {"session_id": "shared-session"}});
        for client_format in ["opencode", "dsh"] {
            let result = extract_session_id(&HeaderMap::new(), &body, client_format);
            assert_eq!(result.session_id, "shared-session", "{client_format}");
            assert_eq!(result.source, SessionIdSource::MetadataSessionId);
            assert!(result.client_provided);
        }
    }

    #[test]
    fn test_invalid_claude_json_user_id_falls_back_to_metadata_session() {
        for user_id in [
            r#"{"session_id":""}"#,
            r#"{"session_id":"  "}"#,
            r#"{"session_id":null}"#,
            r#"{"session_id":123}"#,
            r#"{"device_id":"device_session_wrong","parent_session_id":"parent"}"#,
            r#"{"session_id":"broken_session_wrong""#,
        ] {
            let body = json!({"metadata": {
                "user_id": user_id,
                "session_id": "fallback-session"
            }});
            let result = extract_session_id(&HeaderMap::new(), &body, "claude");
            assert_eq!(result.session_id, "fallback-session", "{user_id}");
            assert_eq!(result.source, SessionIdSource::MetadataSessionId);
            assert!(result.client_provided);

            let body = json!({"metadata": {"user_id": user_id}});
            let result = extract_session_id(&HeaderMap::new(), &body, "claude");
            assert_eq!(result.source, SessionIdSource::Generated, "{user_id}");
            assert!(!result.client_provided);
        }
    }

    #[test]
    fn test_claude_headers_precede_json_metadata() {
        for header_name in ["x-claude-code-session-id", "claude-code-session-id"] {
            let mut headers = HeaderMap::new();
            headers.insert(header_name, "header-session".parse().unwrap());
            let body = json!({"metadata": {"user_id":
                r#"{"session_id":"metadata-session"}"#
            }});
            let result = extract_session_id(&headers, &body, "claude");
            assert_eq!(result.session_id, "header-session");
            assert_eq!(result.source, SessionIdSource::Header);
            assert!(result.client_provided);
        }
    }

    #[test]
    fn test_parse_claude_json_user_id_with_whitespace() {
        assert_eq!(
            parse_session_from_user_id(" \n{\"session_id\":\" conversation-123 \"} \n"),
            Some("conversation-123".to_string())
        );
    }

    #[test]
    fn test_extract_session_from_claude_metadata_user_id() {
        let headers = HeaderMap::new();
        let body = json!({
            "model": "claude-3-5-sonnet",
            "messages": [{"role": "user", "content": "Hello"}],
            "metadata": {
                "user_id": "user_john_doe_session_abc123def456"
            }
        });

        let result = extract_session_id(&headers, &body, "claude");

        assert_eq!(result.session_id, "abc123def456");
        assert_eq!(result.source, SessionIdSource::MetadataUserId);
        assert!(result.client_provided);
    }

    #[test]
    fn test_extract_session_from_claude_metadata_session_id() {
        let headers = HeaderMap::new();
        let body = json!({
            "model": "claude-3-5-sonnet",
            "messages": [{"role": "user", "content": "Hello"}],
            "metadata": {
                "session_id": "my-session-123"
            }
        });

        let result = extract_session_id(&headers, &body, "claude");

        assert_eq!(result.session_id, "my-session-123");
        assert_eq!(result.source, SessionIdSource::MetadataSessionId);
        assert!(result.client_provided);
    }

    #[test]
    fn test_extract_session_from_claude_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-claude-code-session-id",
            "d937243f-2702-4f20-97b6-c9682235ab81".parse().unwrap(),
        );
        let body = json!({
            "model": "claude-3-5-sonnet",
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = extract_session_id(&headers, &body, "claude");

        assert_eq!(result.session_id, "d937243f-2702-4f20-97b6-c9682235ab81");
        assert_eq!(result.source, SessionIdSource::Header);
        assert!(result.client_provided);
    }

    #[test]
    fn test_extract_session_from_claude_header_precedes_metadata() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-claude-code-session-id",
            "header-session-123".parse().unwrap(),
        );
        let body = json!({
            "model": "claude-3-5-sonnet",
            "messages": [{"role": "user", "content": "Hello"}],
            "metadata": {
                "session_id": "my-session-123"
            }
        });

        let result = extract_session_id(&headers, &body, "claude");

        assert_eq!(result.session_id, "header-session-123");
        assert_eq!(result.source, SessionIdSource::Header);
        assert!(result.client_provided);
    }

    #[test]
    fn test_codex_previous_response_id_is_not_stable_session_identity() {
        let headers = HeaderMap::new();
        let body = json!({
            "input": "Write a function",
            "previous_response_id": "resp_abc123def456789"
        });

        let result = extract_session_id(&headers, &body, "codex");

        assert!(!result.session_id.is_empty());
        assert_eq!(result.source, SessionIdSource::Generated);
        assert!(!result.client_provided);
    }

    #[test]
    fn test_codex_keeps_existing_response_session_headers() {
        let body = json!({ "input": "Write a function" });

        for header_name in ["session_id", "x-session-id"] {
            let mut headers = HeaderMap::new();
            headers.insert(
                header_name,
                "d937243f-2702-4f20-97b6-c9682235ab81".parse().unwrap(),
            );

            let result = extract_session_id(&headers, &body, "codex");

            assert_eq!(
                result.session_id,
                "codex_d937243f-2702-4f20-97b6-c9682235ab81"
            );
            assert_eq!(result.source, SessionIdSource::Header);
            assert!(result.client_provided);
        }
    }

    #[test]
    fn test_extract_session_generates_new_when_not_found() {
        let headers = HeaderMap::new();
        let body = json!({
            "model": "claude-3-5-sonnet",
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = extract_session_id(&headers, &body, "claude");

        assert!(!result.session_id.is_empty());
        assert_eq!(result.source, SessionIdSource::Generated);
        assert!(!result.client_provided);
    }

    #[test]
    fn test_parse_session_from_user_id() {
        assert_eq!(
            parse_session_from_user_id("user_john_session_abc123"),
            Some("abc123".to_string())
        );
        assert_eq!(
            parse_session_from_user_id("my_app_session_xyz789"),
            Some("xyz789".to_string())
        );
        // 注意: "_session_" 是分隔符，所以下面的字符串会匹配
        assert_eq!(
            parse_session_from_user_id("no_session_marker"),
            Some("marker".to_string())
        );
        // 没有 "_session_" 分隔符的情况
        assert_eq!(parse_session_from_user_id("user_john_abc123"), None);
        assert_eq!(parse_session_from_user_id("_session_"), None);
    }
}
