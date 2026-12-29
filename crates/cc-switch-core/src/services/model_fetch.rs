//! 模型列表获取服务
//!
//! 通过 OpenAI 兼容的 GET /v1/models 端点获取供应商可用模型列表。
//! 主要面向第三方聚合站（硅基流动、OpenRouter 等），以及把 Anthropic
//! 协议挂在兼容子路径上的官方供应商（DeepSeek、Kimi、智谱 GLM 等）。

use crate::live::project::agy::{gateway_api_bases, key_only_in_goog_header, WIRE_GENAI};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, USER_AGENT};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

/// 获取到的模型信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchedModel {
    pub id: String,
    pub owned_by: Option<String>,
}

/// new-api 的非对话接口类型：图片、视频、向量、重排。
const NON_CHAT_ENDPOINT_TYPES: &[&str] = &[
    "image-generation",
    "openai-video",
    "embeddings",
    "jina-rerank",
];

/// 主接口类型（第一位）是图片 / 视频 / 向量 / 重排的模型选进编程客户端只会
/// 每条消息都失败（#10026），获取模型列表时直接滤掉。没有这个字段、形状不对、
/// 或主类型不认识的一律保留，不改变其他供应商的行为。
fn is_non_chat_model(entry: &Value) -> bool {
    entry
        .get("supported_endpoint_types")
        .and_then(Value::as_array)
        .and_then(|types| types.first())
        .and_then(Value::as_str)
        .is_some_and(|t| NON_CHAT_ENDPOINT_TYPES.contains(&t))
}

fn catalog_id(item: &Value, data: bool, bare_name: bool) -> Option<&str> {
    let text = |key: &str| {
        item.get(key)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let id = if data {
        text("id")
    } else {
        text("slug").or_else(|| text("id")).or_else(|| {
            let name = text("name")?;
            name.strip_prefix("models/").or(bare_name.then_some(name))
        })
    }?;
    let id = id.trim();
    (!id.is_empty() && !id.chars().any(char::is_control)).then_some(id)
}

/// 只过滤明确不提供生成能力的目录。未知方法、损坏的可选字段按旧行为容错。
fn only_non_generation_methods(entry: &Value) -> bool {
    entry["supportedGenerationMethods"]
        .as_array()
        .is_some_and(|methods| {
            !methods.is_empty()
                && methods.iter().all(|method| {
                    matches!(
                        method.as_str(),
                        Some(
                            "embedContent"
                                | "batchEmbedContents"
                                | "embedText"
                                | "countTokens"
                                | "countTextTokens"
                                | "predict"
                                | "predictLongRunning"
                        )
                    )
                })
        })
}

pub(crate) struct CatalogEntry<'a> {
    pub id: &'a str,
    pub item: &'a Value,
    pub details: Option<&'a Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogFormat {
    Standard,
    Gemini,
    Agy,
}

/// 双表按 ID 匹配时遵守 data 的顺序和范围，避免把展示名或隐藏项发布出去（#7593）。
/// 两份目录完全独立时，agy 优先读原生 models/ 资源。仅有裸名不覆盖有效的 data。
pub(crate) fn catalog_entries(list: &Value, format: CatalogFormat) -> Vec<CatalogEntry<'_>> {
    let items = |field: &str| {
        list.get(field)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    let data = items("data").filter_map(|item| Some((catalog_id(item, true, false)?, item)));
    let models = items("models").filter_map(|item| {
        Some((
            catalog_id(item, false, format != CatalogFormat::Standard)?,
            item,
        ))
    });
    let native = |(id, item): &(&str, &Value)| {
        item["name"]
            .as_str()
            .and_then(|s| s.trim().strip_prefix("models/"))
            == Some(*id)
    };
    let independent = format == CatalogFormat::Agy
        && data.clone().next().is_some()
        && models
            .clone()
            .any(|m| native(&m) && !is_non_chat_model(m.1) && !only_non_generation_methods(m.1))
        && {
            // 先检查原始名单。即使同 ID 的项稍后被过滤，也不能把它当成两份独立目录。
            let ids: std::collections::HashSet<_> = data.clone().map(|(id, _)| id).collect();
            !models.clone().any(|(id, _)| ids.contains(id))
        };
    let mut entries = indexmap::IndexMap::new();
    let mut use_models = true;
    for (id, item) in data.filter(|_| !independent) {
        use_models = false;
        if !is_non_chat_model(item) {
            entries.entry(id).or_insert(CatalogEntry {
                id,
                item,
                details: None,
            });
        }
    }
    for (id, item) in models.filter(|entry| !independent || native(entry)) {
        if use_models {
            if !is_non_chat_model(item) {
                entries.entry(id).or_insert(CatalogEntry {
                    id,
                    item,
                    details: None,
                });
            }
        } else if let Some(entry) = entries.get_mut(id) {
            entry.details.get_or_insert(item);
        }
    }
    entries
        .into_values()
        .filter(|entry| {
            !only_non_generation_methods(entry.item)
                && !entry.details.is_some_and(|item| {
                    is_non_chat_model(item) || only_non_generation_methods(item)
                })
        })
        .collect()
}

fn models_from_response(resp: &Value, api_format: Option<&str>) -> Vec<FetchedModel> {
    let format = match api_format {
        Some("agy-openai" | "agy-genai") => CatalogFormat::Agy,
        Some("google-generative-ai") => CatalogFormat::Gemini,
        _ => CatalogFormat::Standard,
    };
    let mut models: Vec<_> = catalog_entries(resp, format)
        .into_iter()
        .map(|entry| FetchedModel {
            id: entry.id.to_string(),
            owned_by: entry
                .item
                .get("owned_by")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models
}

const FETCH_TIMEOUT_SECS: u64 = 15;
const MAX_MODEL_FETCH_BYTES: usize = 16 * 1024 * 1024;
const MAX_REQUEST_HEADERS: usize = 64;
const MAX_HEADER_NAME_BYTES: usize = 256;
const MAX_HEADER_VALUE_BYTES: usize = 16 * 1024;

/// 单次发现最多读 32 页。令牌只能作为查询参数，不能改变目标主机和路径。
pub(crate) struct CatalogPages {
    seen: std::collections::HashSet<String>,
}

impl CatalogPages {
    pub(crate) fn new(endpoint: &str) -> Self {
        let query = endpoint.split_once('?').map_or("", |(_, q)| q);
        let seen = url::form_urlencoded::parse(query.as_bytes())
            .filter(|(key, value)| key == "pageToken" && !value.is_empty())
            .map(|(_, value)| value.into_owned())
            .collect();
        Self { seen }
    }

    pub(crate) fn is_continuation(&self) -> bool {
        !self.seen.is_empty()
    }

    pub(crate) fn next(&mut self, endpoint: &str, list: &Value) -> Option<String> {
        const MAX_PAGES: usize = 32;
        let token = list["nextPageToken"].as_str()?;
        if token.trim().is_empty()
            || self.seen.len() >= MAX_PAGES - 1
            || !self.seen.insert(token.to_owned())
        {
            return None;
        }
        let endpoint = endpoint.split('#').next()?;
        let (path, query) = endpoint.split_once('?').unwrap_or((endpoint, ""));
        let mut out = url::form_urlencoded::Serializer::new(String::new());
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if key != "pageToken" {
                out.append_pair(&key, &value);
            }
        }
        out.append_pair("pageToken", token);
        Some(format!("{path}?{}", out.finish()))
    }
}

/// 404/405 响应体截断长度：避免把几十 KB HTML 404 页整页保留到错误串里。
const ERROR_BODY_MAX_CHARS: usize = 512;

/// 已知的「Anthropic 协议兼容子路径」后缀；按长度降序，最长前缀优先匹配。
/// baseURL 命中这些后缀时，候选列表会追加「剥离后缀再拼 /v1/models / /models」的版本。
const KNOWN_COMPAT_SUFFIXES: &[&str] = &[
    "/api/claudecode",
    "/api/anthropic",
    "/apps/anthropic",
    "/api/coding",
    "/claudecode",
    "/anthropic",
    "/step_plan",
    "/coding",
    "/claude",
];

/// 获取供应商的可用模型列表
///
/// 使用 OpenAI 兼容的 GET /v1/models 端点，按候选列表顺序尝试。
pub async fn fetch_models(
    base_url: &str,
    api_key: &str,
    is_full_url: bool,
    models_url_override: Option<&str>,
    user_agent: Option<HeaderValue>,
    api_format: Option<&str>,
    request_headers: Option<&BTreeMap<String, String>>,
) -> Result<Vec<FetchedModel>, String> {
    // 仅 AGY 的第三方 GenAI 网关还需要 Bearer。其他应用的 Google 协议保持单头。
    let agy_genai = api_format == Some("agy-genai");
    let api_key = if matches!(api_format, Some("agy-genai" | "agy-openai")) {
        api_key.trim()
    } else {
        api_key
    };
    let candidates = if matches!(api_format, Some("google-generative-ai" | "agy-genai"))
        && models_url_override.is_none()
        && !is_full_url
    {
        let (first, fallback) = if agy_genai {
            gateway_api_bases(base_url, true)
        } else {
            let base = base_url.trim_end_matches('/');
            let base = base
                .strip_suffix("/v1beta")
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base);
            (format!("{base}/v1beta"), None)
        };
        std::iter::once(first)
            .chain(fallback)
            .map(|root| format!("{root}/models?pageSize=1000"))
            .collect()
    } else {
        models_url_candidates(
            base_url,
            is_full_url,
            models_url_override,
            api_format == Some("agy-openai"),
        )?
    };
    let mut headers =
        build_model_fetch_headers(api_key, api_format, user_agent.as_ref(), request_headers)?;
    if agy_genai
        && !api_key.is_empty()
        && candidates
            .iter()
            .all(|url| !key_only_in_goog_header(WIRE_GENAI, url))
    {
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {api_key}"))
                .map_err(|error| format!("Invalid API Key header value: {error}"))?,
        );
    }
    let mut known_secrets = vec![api_key.to_string()];
    if let Some(request_headers) = request_headers {
        known_secrets.extend(request_headers.values().cloned());
    }

    fetch_model_candidates(
        &candidates,
        &headers,
        &known_secrets,
        Duration::from_secs(FETCH_TIMEOUT_SECS),
        api_format,
    )
    .await
}

async fn fetch_model_candidates(
    candidates: &[String],
    headers: &HeaderMap,
    known_secrets: &[String],
    timeout: Duration,
    api_format: Option<&str>,
) -> Result<Vec<FetchedModel>, String> {
    // Fallback endpoints share one wall-clock budget, including response bodies.
    // A sequence of slow 404/405 responses must not multiply the user's wait.
    tokio::time::timeout(timeout, async {
        let mut last_err: Option<String> = None;

        let mut candidates = candidates.iter().cloned();
        let mut next = None;
        let mut pages = None;
        let mut models = Vec::new();
        let mut remaining = MAX_MODEL_FETCH_BYTES;
        while let Some(url) = next.take().or_else(|| candidates.next()) {
            log::debug!(
                "[ModelFetch] Trying endpoint: {}",
                crate::url_for_log_with_secrets(&url, &known_secrets)
            );
            let client = crate::proxy::http_client::no_redirect_for_url(&url)
                .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
            let request = client
                .get(&url)
                .headers(headers.clone())
                .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS));
            let response = match request.send().await {
                Ok(r) => r,
                Err(e) => {
                    return Err(format!("Request failed: {}", e.without_url()));
                }
            };

            let status = response.status();

            if status.is_success() {
                let body = crate::proxy::http_client::read_body_with_limit(response, remaining)
                    .await
                    .map_err(|e| format!("Failed to read response: {e}"))?;
                let resp: Value = serde_json::from_slice(&body)
                    .map_err(|e| format!("Failed to parse response: {e}"))?;

                if !resp.is_object() {
                    return Err("Failed to parse response: expected a model catalog object".into());
                }
                models.extend(models_from_response(&resp, api_format));
                if matches!(api_format, Some("agy-genai" | "agy-openai")) {
                    let pages = pages.get_or_insert_with(|| CatalogPages::new(&url));
                    if let Some(path) = pages.next(&url, &resp) {
                        remaining -= body.len();
                        next = Some(path);
                        continue;
                    }
                    if pages.is_continuation() {
                        models.sort_by(|a, b| a.id.cmp(&b.id));
                        models.dedup_by(|a, b| a.id == b.id);
                    }
                }
                return Ok(models);
            }

            let body = redact_model_fetch_error_body(
                crate::proxy::http_client::read_body_with_limit(response, 64 * 1024)
                    .await
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default(),
                known_secrets,
            );
            // 续页失败不能再从另一候选的第一页开始拼接。
            if pages.is_none()
                && matches!(
                    status,
                    StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
                )
            {
                last_err = Some(format!("HTTP {status}: {body}"));
                continue;
            }
            return Err(format!("HTTP {status}: {body}"));
        }

        Err(format!(
            "All candidates failed: {}",
            last_err.unwrap_or_else(|| "no candidates".to_string())
        ))
    })
    .await
    .map_err(|_| "Request failed: model discovery timed out".to_string())?
}

fn redact_model_fetch_error_body(body: String, known_secrets: &[String]) -> String {
    truncate_body(crate::redact_known_secrets_strict(&body, known_secrets))
}

fn build_model_fetch_headers(
    api_key: &str,
    api_format: Option<&str>,
    user_agent: Option<&HeaderValue>,
    request_headers: Option<&BTreeMap<String, String>>,
) -> Result<HeaderMap, String> {
    let custom_count = request_headers.map_or(0, BTreeMap::len);
    if api_key.is_empty()
        && (custom_count == 0 || matches!(api_format, Some("agy-genai" | "agy-openai")))
    {
        return Err("API Key or request headers are required to fetch models".to_string());
    }
    if custom_count > MAX_REQUEST_HEADERS {
        return Err(format!(
            "Too many model-fetch request headers (maximum {MAX_REQUEST_HEADERS})"
        ));
    }

    let mut headers = HeaderMap::new();
    if !api_key.is_empty() {
        let (name, value) = match api_format {
            Some("anthropic-messages") => (
                HeaderName::from_static("x-api-key"),
                HeaderValue::from_str(api_key)
                    .map_err(|error| format!("Invalid API Key header value: {error}"))?,
            ),
            Some("google-generative-ai" | "agy-genai") => (
                HeaderName::from_static("x-goog-api-key"),
                HeaderValue::from_str(api_key)
                    .map_err(|error| format!("Invalid API Key header value: {error}"))?,
            ),
            _ => (
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {api_key}"))
                    .map_err(|error| format!("Invalid API Key header value: {error}"))?,
            ),
        };
        headers.insert(name, value);
    }

    if let Some(user_agent) = user_agent {
        headers.insert(USER_AGENT, user_agent.clone());
    }

    if let Some(request_headers) = request_headers {
        let mut seen = std::collections::HashMap::new();
        for (raw_name, raw_value) in request_headers {
            let name = raw_name.trim();
            if name.is_empty() || name.len() > MAX_HEADER_NAME_BYTES {
                return Err(format!("Invalid model-fetch header name: {raw_name}"));
            }
            if raw_value.len() > MAX_HEADER_VALUE_BYTES {
                return Err(format!("Model-fetch header value is too large: {name}"));
            }
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| format!("Invalid model-fetch header name {name}: {error}"))?;
            if matches!(api_format, Some("agy-genai" | "agy-openai"))
                && !crate::proxy::header_policy::agy_allows_override(
                    &name,
                    api_format == Some("agy-genai"),
                )
            {
                continue;
            }
            if seen
                .insert(name.clone(), raw_value)
                .is_some_and(|old| old != raw_value)
            {
                return Err(format!("Conflicting model-fetch header: {name}"));
            }
            let value = HeaderValue::from_str(raw_value)
                .map_err(|error| format!("Invalid model-fetch header value for {name}: {error}"))?;
            headers.insert(name, value);
        }
    }

    // 兜底 User-Agent：reqwest 默认不发 UA，而前置 Cloudflare/WAF 的端点对
    // 无 UA 请求一律 403，且会被前端误读成「API Key 无效」（#7427）。
    // 供应商自定义 UA 与请求头里的 UA 都在上面 insert 过，优先级高于兜底。
    headers
        .entry(USER_AGENT)
        .or_insert_with(|| HeaderValue::from_static("cc-switch"));

    Ok(headers)
}

/// 构造「模型列表端点」的候选 URL 列表
///
/// 候选顺序：
/// 1. `models_url_override` 非空 → 只返回它
/// 2. baseURL 拼 `/v1/models`；若已以版本段 `/v{N}` 结尾（`/v1`、智谱
///    `/api/coding/paas/v4` 等），版本号已在路径里，改拼 `/models`
/// 3. 版本段非 `/v1`（如 `/v4`）时再追加 `/v1/models` 作为兜底次候选
/// 4. 若 baseURL 命中 [`KNOWN_COMPAT_SUFFIXES`]，剥离后缀再拼 `/v1/models`、`/models`
///
/// 结果已去重且保持首次出现顺序。
pub fn build_models_url_candidates(
    base_url: &str,
    is_full_url: bool,
    models_url_override: Option<&str>,
) -> Result<Vec<String>, String> {
    models_url_candidates(base_url, is_full_url, models_url_override, false)
}

fn models_url_candidates(
    base_url: &str,
    is_full_url: bool,
    models_url_override: Option<&str>,
    agy: bool,
) -> Result<Vec<String>, String> {
    if let Some(raw) = models_url_override {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(vec![trimmed.to_string()]);
        }
    }

    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Base URL is empty".to_string());
    }

    let mut candidates: Vec<String> = Vec::new();

    if is_full_url {
        if let Some(idx) = trimmed.find("/v1/") {
            candidates.push(format!("{}/v1/models", &trimmed[..idx]));
        } else if let Some(idx) = trimmed.rfind('/') {
            let root = &trimmed[..idx];
            if root.contains("://") && root.len() > root.find("://").unwrap() + 3 {
                candidates.push(format!("{root}/v1/models"));
            }
        }
        if candidates.is_empty() {
            return Err("Cannot derive models endpoint from full URL".to_string());
        }
        return Ok(candidates);
    }

    // 通用 OpenAI 调用只把纯数字版本当成 API 根。v1beta 可能是业务目录。
    let (first, fallback) =
        if !agy && crate::live::project::agy::gateway_version(trimmed) == Some("v1beta") {
            (format!("{trimmed}/v1"), None)
        } else {
            gateway_api_bases(trimmed, false)
        };
    candidates.push(format!("{first}/models"));
    if let Some(root) = fallback {
        candidates.push(format!("{root}/models"));
    }

    if let Some(stripped) = strip_compat_suffix(trimmed) {
        let root = stripped.trim_end_matches('/');
        if !root.is_empty() && root.contains("://") {
            candidates.push(format!("{root}/v1/models"));
            candidates.push(format!("{root}/models"));
            // 阿里云百炼 / 千问 Token Plan：`/apps/anthropic` 入口不提供 /v1/models，
            // 模型列表只在 OpenAI 兼容路径 `/compatible-mode/v1/models` 下。
            if trimmed.ends_with("/apps/anthropic") {
                candidates.push(format!("{root}/compatible-mode/v1/models"));
            }
        }
    }

    // 候选最多 4 条，线性去重即可，不值得上 HashSet。
    let mut unique: Vec<String> = Vec::with_capacity(candidates.len());
    for url in candidates {
        if !unique.iter().any(|u| u == &url) {
            unique.push(url);
        }
    }

    Ok(unique)
}

/// 截断响应体到 [`ERROR_BODY_MAX_CHARS`] 字符，避免 HTML 404 页占用错误串。
fn truncate_body(body: String) -> String {
    if body.chars().count() <= ERROR_BODY_MAX_CHARS {
        body
    } else {
        let mut s: String = body.chars().take(ERROR_BODY_MAX_CHARS).collect();
        s.push('…');
        s
    }
}

/// 若 baseURL 以任一已知兼容子路径结尾，返回剥离后的剩余部分；否则 `None`。
///
/// 依赖 [`KNOWN_COMPAT_SUFFIXES`] 按长度降序排列，确保最长前缀优先命中
/// （否则 `/anthropic` 会提前匹配掉 `/api/anthropic` 的场景）。
fn strip_compat_suffix(base_url: &str) -> Option<&str> {
    for suffix in KNOWN_COMPAT_SUFFIXES {
        if base_url.ends_with(*suffix) {
            return Some(&base_url[..base_url.len() - suffix.len()]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_page_tokens_cannot_loop_or_replace_other_parameters() {
        let start = "/v1/models?pageSize=1&pageToken=a%2Bb";
        let mut pages = CatalogPages::new(start);
        let next = pages
            .next(start, &serde_json::json!({"nextPageToken":"b&limit=2"}))
            .unwrap();
        assert_eq!(next, "/v1/models?pageSize=1&pageToken=b%26limit%3D2");
        assert!(pages
            .next(&next, &serde_json::json!({"nextPageToken":"a+b"}))
            .is_none());
        assert!(pages
            .next(&next, &serde_json::json!({"nextPageToken":" "}))
            .is_none());
        let mut pages = CatalogPages::new("/v1/models");
        for i in 1..=32 {
            let next = pages.next(
                "/v1/models",
                &serde_json::json!({"nextPageToken":i.to_string()}),
            );
            assert_eq!(next.is_some(), i < 32);
        }
    }

    #[test]
    fn agy_regression_bare_names_and_disjoint_native_catalog() {
        let names = serde_json::json!({"models":[{"name":"plain-gpt"},
            {"name":"vector","supported_endpoint_types":["embeddings"]},
            {"id":"chat","name":"Display name"} ]});
        let mixed =
            serde_json::json!({"data":[{"id":"second"}],"models":[{"name":"models/first"}]});
        let ids = |source: &Value, format| {
            models_from_response(source, format)
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&names, None), ["chat"]);
        assert_eq!(ids(&mixed, None), ["second"]);
        for format in [Some("agy-openai"), Some("agy-genai")] {
            assert_eq!(ids(&names, format), ["chat", "plain-gpt"]);
            assert_eq!(ids(&mixed, format), ["first"]);
            let metadata = serde_json::json!({"data":[{"id":"chat"}],"models":[
                {"name":"Display name"}, {"name":"models/vector","supportedGenerationMethods":["embedContent"]}]});
            assert_eq!(ids(&metadata, format), ["chat"]);
        }
    }

    #[tokio::test]
    async fn agy_regression_editor_reads_pages_once_and_deduplicates_ids() {
        use axum::{routing::get, Json, Router};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let api = Router::new().route(
            "/v1beta/models",
            get(|uri: http::Uri| async move {
                let names = match uri.query() {
                    Some("pageSize=1000") => vec!["z"],
                    Some("pageSize=1000&pageToken=a%2Bb%3D") => vec!["z", "a"],
                    _ => vec!["wrong-query"],
                };
                let models: Vec<_> = names
                    .into_iter()
                    .map(|name| serde_json::json!({"name":name}))
                    .collect();
                Json(serde_json::json!({"models":models,"nextPageToken":"a+b="}))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let models = fetch_models(&base, "fixture", false, None, None, Some("agy-genai"), None)
            .await
            .unwrap();
        server.abort();
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["a", "z"]
        );
    }

    #[test]
    fn agy_discovery_rejects_explicit_embedding_only_models() {
        let source = serde_json::json!({"models":[
            {"name":"models/embedding","supportedGenerationMethods":["embedContent"]},
            {"name":"models/both","supportedGenerationMethods":["embedContent","generateContent"]},
            {"name":"models/unknown","supportedGenerationMethods":["futureMethod"]}]});
        let models = models_from_response(&source, Some("google-generative-ai"));
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["both", "unknown"]
        );
    }

    #[test]
    fn agy_catalog_honors_non_chat_metadata_from_matching_models() {
        let source = serde_json::json!({"data":[{"id":"emb"},{"id":"chat"}],
            "models":[{"id":"emb","supported_endpoint_types":["embeddings"]}]});
        let models = models_from_response(&source, Some("agy-openai"));
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["chat"]
        );
    }

    #[tokio::test]
    async fn agy_discovery_rejects_non_object_and_preserves_business_prefix() {
        use axum::{routing::get, Json, Router};
        let api = Router::new()
            .route("/v1/models", get(|| async { Json("not a catalog") }))
            .route(
                "/legacy/v4/models",
                get(|| async { http::StatusCode::FORBIDDEN }),
            )
            .route(
                "/legacy/v4/v1beta/models",
                get(|uri: http::Uri| async move {
                    assert_eq!(uri.query(), Some("pageSize=1000"));
                    Json(serde_json::json!({"models":[{"name":"models/chat"}]}))
                }),
            )
            .route(
                "/other/v1beta/v1/models",
                get(|| async { Json(serde_json::json!({"data":[{"id":"main"}]})) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let invalid = fetch_models(&base, "fixture", false, None, None, None, None).await;
        let good = fetch_models(
            &format!("{base}/other/v1beta"),
            "fixture",
            false,
            None,
            None,
            None,
            None,
        )
        .await;
        let google = fetch_models(
            &format!("{base}/legacy/v4"),
            "fixture",
            false,
            None,
            None,
            Some("google-generative-ai"),
            None,
        )
        .await;
        server.abort();
        assert_eq!(google.unwrap()[0].id, "chat");
        assert!(invalid.unwrap_err().starts_with("Failed to parse response"));
        assert_eq!(good.unwrap()[0].id, "main");
    }

    #[tokio::test]
    async fn agy_fetch_manages_credentials_without_changing_other_applications() {
        use axum::{routing::get, Json, Router};
        let api = Router::new().fallback(get(|uri: http::Uri, headers: HeaderMap| async move {
            let values = ["authorization", "x-goog-api-key", "x-api-key", "x-team"].map(|key| {
                headers
                    .get(key)
                    .and_then(|h| h.to_str().ok())
                    .unwrap_or("-")
            });
            Json(serde_json::json!({"data":[{"id":format!("{} {}",uri.path(),values.join(" "))}]}))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1beta", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let headers = BTreeMap::from([
            ("Authorization".into(), "Bearer stale".into()),
            ("X-Goog-Api-Key".into(), "google".into()),
            ("X-Api-Key".into(), "stale".into()),
            ("X-Team".into(), "team".into()),
        ]);
        for (format, custom, expected) in [
            (
                Some("agy-genai"),
                Some(&headers),
                "/v1beta/models Bearer key google - team",
            ),
            (
                Some("agy-openai"),
                Some(&headers),
                "/v1/models Bearer key - - team",
            ),
            (
                Some("google-generative-ai"),
                None,
                "/v1beta/models - key - -",
            ),
            (None, None, "/v1beta/v1/models Bearer key - - -"),
        ] {
            let result = fetch_models(&base, "key", false, None, None, format, custom)
                .await
                .unwrap();
            assert_eq!(result[0].id, expected);
        }
        server.abort();
    }

    #[tokio::test]
    async fn gateway_model_requests_send_custom_headers_without_following_redirects() {
        use axum::{response::Redirect, routing::get, Json, Router};
        let api = Router::new()
            .route(
                "/v1beta/models",
                get(|headers: HeaderMap| async move {
                    assert_eq!(headers[USER_AGENT], "test-client/1");
                    assert_eq!(headers["x-team"], "team");
                    assert_eq!(headers["x-goog-api-key"], "fixture");
                    Redirect::temporary("/login")
                }),
            )
            .route(
                "/login",
                get(|| async { Json(serde_json::json!({"models":[]})) }),
            )
            .route(
                "/v1/models",
                get(|headers: HeaderMap| async move {
                    assert_eq!(headers[USER_AGENT], "test-client/1");
                    assert_eq!(headers["x-team"], "team");
                    assert_eq!(headers[AUTHORIZATION], "Bearer fixture");
                    Json(serde_json::json!({"data":[{"id":"gpt-test"}]}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let headers = BTreeMap::from([
            ("User-Agent".into(), "test-client/1".into()),
            ("X-Team".into(), "team".into()),
        ]);
        let result = fetch_models(
            &base,
            "fixture",
            false,
            None,
            None,
            Some("google-generative-ai"),
            Some(&headers),
        )
        .await;
        assert!(result.unwrap_err().starts_with("HTTP 307"));
        let models = fetch_models(&base, "fixture", false, None, None, None, Some(&headers))
            .await
            .unwrap();
        server.abort();
        assert_eq!(models[0].id, "gpt-test");
    }

    #[tokio::test]
    async fn model_candidates_share_one_timeout_and_keep_fast_fallbacks() {
        use axum::{http::StatusCode, routing::get, Json, Router};
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let started = Arc::new(AtomicUsize::new(0));
        let count = started.clone();
        let router = Router::new()
            .route("/missing", get(|| async { StatusCode::NOT_FOUND }))
            .route(
                "/models",
                get(|| async { Json(serde_json::json!({"data": [{"id": "fixture"}]})) }),
            )
            .route(
                "/slow",
                get(move || {
                    let count = count.clone();
                    async move {
                        count.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        StatusCode::NOT_FOUND
                    }
                }),
            )
            .route(
                "/body",
                get(|| async {
                    axum::body::Body::from_stream(futures::stream::pending::<
                        Result<bytes::Bytes, std::io::Error>,
                    >())
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let headers = build_model_fetch_headers("fixture-key", None, None, None).unwrap();
        let result = fetch_model_candidates(
            &[format!("{url}/missing"), format!("{url}/models")],
            &headers,
            &[],
            Duration::from_secs(2),
            None,
        )
        .await
        .unwrap();
        assert_eq!(result[0].id, "fixture");
        let error = fetch_model_candidates(
            &vec![format!("{url}/slow"); 6],
            &headers,
            &[],
            Duration::from_millis(500),
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(error, "Request failed: model discovery timed out");
        assert!(started.load(Ordering::SeqCst) < 6);
        let error = fetch_model_candidates(
            &[format!("{url}/body")],
            &headers,
            &[],
            Duration::from_millis(150),
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(error, "Request failed: model discovery timed out");
        server.abort();
        let _ = server.await;
    }

    #[tokio::test]
    async fn network_failures_do_not_expose_url_credentials() {
        let error = fetch_models(
            "https://example.invalid",
            "test-api-key",
            false,
            Some("unsupported://user:url-password@example.invalid/models?token=query-secret"),
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.starts_with("Request failed:"));
        assert!(!error.contains("url-password"));
        assert!(!error.contains("query-secret"));
        assert!(!error.contains("example.invalid"));
    }

    #[test]
    fn model_fetch_headers_default_user_agent_when_unset() {
        // #7427：无 User-Agent 的请求会被前置 Cloudflare/WAF 的端点一律 403，
        // 且被前端误读成「API Key 无效」。未配置任何 UA 时补默认值。
        let headers = build_model_fetch_headers("key", None, None, None).unwrap();
        assert_eq!(headers[USER_AGENT], "cc-switch");

        // 纯请求头鉴权（无 api_key）同样要带默认 UA。
        let header_only = BTreeMap::from([("Authorization".to_string(), "Token x".to_string())]);
        let headers = build_model_fetch_headers("", None, None, Some(&header_only)).unwrap();
        assert_eq!(headers[USER_AGENT], "cc-switch");
    }

    #[test]
    fn model_fetch_headers_keep_explicit_user_agent_priority() {
        // 供应商自定义 UA 优先于默认值；请求头里的 UA 优先于两者。
        let custom = HeaderValue::from_str("my-agent/1.0").unwrap();
        let headers = build_model_fetch_headers("key", None, Some(&custom), None).unwrap();
        assert_eq!(headers[USER_AGENT], "my-agent/1.0");

        let request_headers =
            BTreeMap::from([("User-Agent".to_string(), "header-agent/2.0".to_string())]);
        let headers =
            build_model_fetch_headers("key", None, Some(&custom), Some(&request_headers)).unwrap();
        assert_eq!(headers[USER_AGENT], "header-agent/2.0");
    }

    #[test]
    fn model_fetch_headers_allow_validated_header_only_auth_and_overrides() {
        let custom = BTreeMap::from([
            ("Authorization".to_string(), "Token literal".to_string()),
            ("X-Tenant".to_string(), "tenant-a".to_string()),
        ]);
        let headers =
            build_model_fetch_headers("", Some("openai-completions"), None, Some(&custom)).unwrap();
        assert_eq!(headers[AUTHORIZATION], "Token literal");
        assert_eq!(headers["x-tenant"], "tenant-a");

        let override_default =
            BTreeMap::from([("x-api-key".to_string(), "header-managed-key".to_string())]);
        let headers = build_model_fetch_headers(
            "provider-key",
            Some("anthropic-messages"),
            None,
            Some(&override_default),
        )
        .unwrap();
        assert_eq!(headers["x-api-key"], "header-managed-key");
    }

    #[test]
    fn model_fetch_headers_reject_invalid_or_missing_credentials() {
        assert!(build_model_fetch_headers("", None, None, None).is_err());
        let invalid = BTreeMap::from([("bad header".to_string(), "literal-value".to_string())]);
        assert!(build_model_fetch_headers("", None, None, Some(&invalid)).is_err());
    }

    #[test]
    fn model_fetch_error_body_redacts_known_header_credentials() {
        let secrets = vec![
            "short".to_string(),
            "Bearer literal-header-secret".to_string(),
        ];
        let body = redact_model_fetch_error_body(
            "invalid short / Bearer literal-header-secret".to_string(),
            &secrets,
        );
        assert_eq!(body, "invalid [REDACTED] / [REDACTED]");
    }

    #[test]
    fn test_candidates_plain_root() {
        let c = build_models_url_candidates("https://api.siliconflow.cn", false, None).unwrap();
        assert_eq!(c, vec!["https://api.siliconflow.cn/v1/models"]);
    }

    #[test]
    fn test_candidates_trailing_slash() {
        let c = build_models_url_candidates("https://api.example.com/", false, None).unwrap();
        assert_eq!(c, vec!["https://api.example.com/v1/models"]);
    }

    #[test]
    fn test_candidates_with_v1() {
        let c = build_models_url_candidates("https://api.example.com/v1", false, None).unwrap();
        assert_eq!(c, vec!["https://api.example.com/v1/models"]);
    }

    #[test]
    fn test_candidates_zhipu_coding_paas_v4() {
        // 智谱 Coding Plan 端点以 /v4 版本段结尾：模型端点是 {base}/models，
        // 正确路径必须排在 .../v4/v1/models（404）之前。
        let c =
            build_models_url_candidates("https://open.bigmodel.cn/api/coding/paas/v4", false, None)
                .unwrap();
        assert_eq!(
            c,
            vec![
                "https://open.bigmodel.cn/api/coding/paas/v4/models",
                "https://open.bigmodel.cn/api/coding/paas/v4/v1/models",
            ]
        );
    }

    #[test]
    fn test_candidates_zai_coding_paas_v4() {
        let c = build_models_url_candidates("https://api.z.ai/api/coding/paas/v4", false, None)
            .unwrap();
        assert_eq!(
            c,
            vec![
                "https://api.z.ai/api/coding/paas/v4/models",
                "https://api.z.ai/api/coding/paas/v4/v1/models",
            ]
        );
    }

    #[test]
    fn test_ends_with_version_segment() {
        for (base, expected) in [
            ("https://x.com/v1", "https://x.com/v1"),
            (
                "https://x.com/other/v1beta",
                "https://x.com/other/v1beta/v1",
            ),
            ("https://x.com/v10", "https://x.com/v10"),
            ("https://v4", "https://v4/v1"),
            ("https://x.com/v1proxy", "https://x.com/v1proxy/v1"),
            ("https://x.com/v4/v1/", "https://x.com/v4/v1"),
        ] {
            assert_eq!(
                build_models_url_candidates(base, false, None).unwrap()[0],
                format!("{expected}/models")
            );
        }
    }

    #[test]
    fn test_candidates_full_url() {
        let c = build_models_url_candidates(
            "https://proxy.example.com/v1/chat/completions",
            true,
            None,
        )
        .unwrap();
        assert_eq!(c, vec!["https://proxy.example.com/v1/models"]);
    }

    #[test]
    fn test_candidates_empty() {
        assert!(build_models_url_candidates("", false, None).is_err());
    }

    #[test]
    fn test_candidates_override_returns_single() {
        let c = build_models_url_candidates(
            "https://api.deepseek.com/anthropic",
            false,
            Some("https://api.deepseek.com/models"),
        )
        .unwrap();
        assert_eq!(c, vec!["https://api.deepseek.com/models"]);
    }

    #[test]
    fn test_candidates_override_empty_falls_through() {
        let c =
            build_models_url_candidates("https://api.siliconflow.cn", false, Some("   ")).unwrap();
        assert_eq!(c, vec!["https://api.siliconflow.cn/v1/models"]);
    }

    #[test]
    fn test_candidates_deepseek_strip_anthropic() {
        let c =
            build_models_url_candidates("https://api.deepseek.com/anthropic", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://api.deepseek.com/anthropic/v1/models",
                "https://api.deepseek.com/v1/models",
                "https://api.deepseek.com/models",
            ]
        );
    }

    #[test]
    fn test_candidates_zhipu_strip_api_anthropic() {
        let c = build_models_url_candidates("https://open.bigmodel.cn/api/anthropic", false, None)
            .unwrap();
        assert_eq!(
            c,
            vec![
                "https://open.bigmodel.cn/api/anthropic/v1/models",
                "https://open.bigmodel.cn/v1/models",
                "https://open.bigmodel.cn/models",
            ]
        );
    }

    #[test]
    fn test_candidates_bailian_strip_apps_anthropic() {
        let c = build_models_url_candidates(
            "https://dashscope.aliyuncs.com/apps/anthropic",
            false,
            None,
        )
        .unwrap();
        assert_eq!(
            c,
            vec![
                "https://dashscope.aliyuncs.com/apps/anthropic/v1/models",
                "https://dashscope.aliyuncs.com/v1/models",
                "https://dashscope.aliyuncs.com/models",
                "https://dashscope.aliyuncs.com/compatible-mode/v1/models",
            ]
        );
    }

    #[test]
    fn test_candidates_qianwen_token_plan_compatible_mode() {
        let c = build_models_url_candidates(
            "https://token-plan.maas.qianwenaiapi.com/apps/anthropic/",
            false,
            None,
        )
        .unwrap();
        assert_eq!(
            c.last().map(String::as_str),
            Some("https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1/models")
        );
    }

    #[test]
    fn test_candidates_plain_anthropic_suffix_skips_compatible_mode() {
        let c =
            build_models_url_candidates("https://api.example.com/anthropic", false, None).unwrap();
        assert!(!c.iter().any(|u| u.contains("compatible-mode")));
    }

    #[test]
    fn test_candidates_stepfun_strip_step_plan() {
        let c =
            build_models_url_candidates("https://api.stepfun.com/step_plan", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://api.stepfun.com/step_plan/v1/models",
                "https://api.stepfun.com/v1/models",
                "https://api.stepfun.com/models",
            ]
        );
    }

    #[test]
    fn test_candidates_doubao_strip_api_coding() {
        let c = build_models_url_candidates(
            "https://ark.cn-beijing.volces.com/api/coding",
            false,
            None,
        )
        .unwrap();
        assert_eq!(
            c,
            vec![
                "https://ark.cn-beijing.volces.com/api/coding/v1/models",
                "https://ark.cn-beijing.volces.com/v1/models",
                "https://ark.cn-beijing.volces.com/models",
            ]
        );
    }

    #[test]
    fn test_candidates_rightcode_strip_claude() {
        let c = build_models_url_candidates("https://www.right.codes/claude", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://www.right.codes/claude/v1/models",
                "https://www.right.codes/v1/models",
                "https://www.right.codes/models",
            ]
        );
    }

    #[test]
    fn test_candidates_longer_suffix_wins() {
        // baseURL 以 /api/anthropic 结尾时，应剥离整个 /api/anthropic，
        // 而不是只剥离 /anthropic（那样会得到残缺的 https://.../api 根）。
        let c = build_models_url_candidates("https://api.z.ai/api/anthropic", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://api.z.ai/api/anthropic/v1/models",
                "https://api.z.ai/v1/models",
                "https://api.z.ai/models",
            ]
        );
    }

    #[test]
    fn test_candidates_no_suffix_no_strip() {
        let c = build_models_url_candidates("https://openrouter.ai/api", false, None).unwrap();
        assert_eq!(c, vec!["https://openrouter.ai/api/v1/models"]);
    }

    #[test]
    fn test_candidates_deduplicate() {
        // 虚构 case：baseURL 就是 "scheme://host"，剥不出子路径，应只有一个候选。
        let c = build_models_url_candidates("https://host.example.com", false, None).unwrap();
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn agy_mixed_catalog_and_headers_match_gateway_rules() {
        let models = models_from_response(
            &serde_json::json!({"data":[{"id":" "},{"id":false},{"id":" z ","owned_by":false},{"id":"z"},{"id":"a"}],"models":[{"name":"Display name"}]}),
            None,
        );
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["a", "z"]
        );
        assert!(models[1].owned_by.is_none());
        let mut headers = BTreeMap::from([
            ("X-Team".into(), "one".into()),
            ("x-team".into(), "two".into()),
        ]);
        assert!(build_model_fetch_headers("test", None, None, Some(&headers)).is_err());
        headers.insert("x-team".into(), "one".into());
        assert_eq!(
            build_model_fetch_headers("test", None, None, Some(&headers)).unwrap()["x-team"],
            "one"
        );
    }

    #[test]
    fn test_parse_response() {
        let json = r#"{"object":"list","data":[{"id":"gpt-4","object":"model","owned_by":"openai"},{"id":"claude-3-sonnet","object":"model","owned_by":"anthropic"}]}"#;
        let resp: Value = serde_json::from_str(json).unwrap();
        let data = models_from_response(&resp, None);
        assert_eq!(data.len(), 2);
        assert_eq!(data[1].id, "gpt-4");
        assert_eq!(data[1].owned_by.as_deref(), Some("openai"));
        assert_eq!(data[0].id, "claude-3-sonnet");
    }

    #[test]
    fn test_parse_response_no_owned_by() {
        let json = r#"{"object":"list","data":[{"id":"my-model","object":"model"}]}"#;
        let resp: Value = serde_json::from_str(json).unwrap();
        let data = models_from_response(&resp, None);
        assert_eq!(data[0].id, "my-model");
        assert!(data[0].owned_by.is_none());
    }

    #[test]
    fn test_non_chat_models_filtered_by_endpoint_types() {
        // #10026：new-api 系中转站用 supported_endpoint_types 标主接口类型。
        let json = r#"{"data":[
            {"id":"deepseek-flash","supported_endpoint_types":["openai"]},
            {"id":"gemini-nano-banana-2.1","supported_endpoint_types":["image-generation","gemini","openai"]},
            {"id":"dreamina-seedance-2-5-260628","supported_endpoint_types":["openai-video"]},
            {"id":"text-embedding-3-small","supported_endpoint_types":["embeddings"]},
            {"id":"claude-sonnet","supported_endpoint_types":["anthropic","openai"]},
            {"id":"plain-model"},
            {"id":"empty-types","supported_endpoint_types":[]},
            {"id":"odd-shape","supported_endpoint_types":"image-generation"}
        ]}"#;
        let resp: Value = serde_json::from_str(json).unwrap();
        let kept: Vec<_> = catalog_entries(&resp, CatalogFormat::Standard)
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(
            kept,
            vec![
                "deepseek-flash",
                "claude-sonnet",
                "plain-model",
                "empty-types",
                "odd-shape"
            ]
        );
    }

    #[test]
    fn test_parse_response_empty_data() {
        let json = r#"{"object":"list","data":[]}"#;
        let resp: Value = serde_json::from_str(json).unwrap();
        assert!(models_from_response(&resp, None).is_empty());
    }

    #[test]
    fn test_parse_response_with_non_zhipu_models_field() {
        // 回归 #7593：部分供应商的 /models 响应在标准 `data` 之外还附带顶层
        // `models` 字段（条目为 OpenAI 风格的 {id, ...}，无 slug）。整个响应
        // 的反序列化不应因此失败。
        let json = r#"{
            "data": [
                {"id": "model-a", "name": "model-a", "max_tokens": 32000, "context_window": 400000},
                {"id": "model-b", "name": "model-b", "max_tokens": 32000, "context_window": 1000000}
            ],
            "models": [
                {"id": "model-a", "name": "model-a", "max_tokens": 32000, "context_window": 400000},
                {"id": "model-b", "name": "model-b", "max_tokens": 32000, "context_window": 1000000}
            ],
            "success": true
        }"#;
        let resp: Value = serde_json::from_str(json).unwrap();
        let data = models_from_response(&resp, None);
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].id, "model-a");
        assert_eq!(data[1].id, "model-b");
    }

    fn catalog_model_ids(resp: &Value) -> Vec<&str> {
        catalog_entries(resp, CatalogFormat::Standard)
            .into_iter()
            .map(|entry| entry.id)
            .collect()
    }

    #[test]
    fn agy_google_model_catalog_keeps_other_protocol_ids() {
        let resp = serde_json::json!({"models":[
            {"name":"models/gemini-test"}, {"id":"models/custom-id"},
            {"slug":"slug","name":"models/ignored"}, {"name":"Display name"}
        ]});
        let models = catalog_model_ids(&resp);
        assert_eq!(models, ["gemini-test", "models/custom-id", "slug"]);
    }

    #[test]
    fn gemini_protocol_accepts_new_api_names_without_models_prefix() {
        // New API 的 GET /v1beta/models：name 不带 models/ 前缀，其余字段多为 null
        let json = r#"{"models": [
            {"name": "gemini-b", "baseModelId": null, "displayName": "gemini-b",
             "supportedGenerationMethods": null},
            {"name": "models/gemini-a", "displayName": "Gemini A"},
            {"name": "models/"}, {"name": ""}, {"name": null}
        ], "nextPageToken": null}"#;
        let ids = |api_format| {
            let resp: Value = serde_json::from_str(json).unwrap();
            models_from_response(&resp, api_format)
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Some("google-generative-ai")), ["gemini-a", "gemini-b"]);
        // 其他协议不变：没有前缀的 name 可能只是显示名
        assert_eq!(ids(None), ["gemini-a"]);
    }

    #[test]
    fn test_catalog_model_ids_slug_then_id() {
        // `models` 条目解析：slug 优先，回退 id，两者皆缺时跳过。
        let json = r#"{"models": [
            {"slug": "glm-4.7"},
            {"id": "openai-shaped"},
            {"name": "neither-slug-nor-id"},
            {}
        ]}"#;
        let resp: Value = serde_json::from_str(json).unwrap();
        let ids = catalog_model_ids(&resp);
        assert_eq!(
            ids,
            vec!["glm-4.7".to_string(), "openai-shaped".to_string()]
        );
    }

    #[test]
    fn test_parse_response_tolerates_any_models_shape() {
        // #7593：data 合法时，任意形状的 models 都不能让整体解析失败
        for models in [
            r#"["a","b"]"#,
            r#"{"count":1}"#,
            "2",
            r#"[{"slug":"glm","id":123}]"#,
            r#"[{"slug":1}]"#,
        ] {
            let json = format!(r#"{{"data":[{{"id":"model-a"}}],"models":{models}}}"#);
            let resp: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(models_from_response(&resp, None)[0].id, "model-a");
        }
        // 无 data 时：非字符串 id 跳过，slug 照常可用
        let resp: Value = serde_json::from_str(r#"{"models":[{"slug":"glm","id":123}]}"#).unwrap();
        assert_eq!(catalog_model_ids(&resp), vec!["glm".to_string()]);
    }
}
