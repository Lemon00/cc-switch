//! Antigravity 聚合目录。仅在上游、成员及查询相同时共享已编码的响应。
use super::handler_context::RequestContext;
use crate::provider::Provider;
use crate::{
    live::project::agy,
    services::model_fetch::{catalog_entries, CatalogFormat, CatalogPages},
};
use axum::body::Bytes;
use futures::{
    future::{BoxFuture, WeakShared},
    FutureExt,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(1);
type Key = [u8; 32];
type Lookup = BoxFuture<'static, Bytes>;

#[derive(Default)]
pub(super) struct Catalog {
    pending: Mutex<HashMap<Key, WeakShared<Lookup>>>,
    recent: Mutex<Option<(Key, Instant, Bytes)>>,
    nested: Mutex<indexmap::IndexSet<Key>>,
}

/// 覆盖头从数据库读回后 HashMap 的迭代顺序会变。路径记忆和目录查询都按内容匹配。
fn proxy_headers(provider: &Provider) -> impl serde::Serialize + '_ {
    let meta = provider.meta.as_ref();
    let overrides = meta
        .and_then(|m| m.local_proxy_request_overrides.as_ref())
        .map(|o| o.headers.iter().collect::<BTreeMap<_, _>>());
    (meta.and_then(|m| m.custom_user_agent.as_deref()), overrides)
}

/// 生成地址只依赖当前供应商的连接设置。排序、名称、其他卡片的变化不影响已验证的路径。
fn base_key(provider: &Provider, genai: bool) -> Option<Key> {
    let settings = &provider.settings_config;
    let base = settings.pointer("/env/GOOGLE_GEMINI_BASE_URL")?.as_str()?;
    match agy::gateway_version(base.trim()) {
        None | Some("v1" | "v1beta") => return None,
        _ => {}
    }
    let mut hash = Sha256::new();
    serde_json::to_writer(
        &mut hash,
        &(
            &provider.id,
            genai,
            agy::row_wire_protocol(settings),
            base,
            settings.pointer("/env/GEMINI_API_KEY"),
            settings.pointer("/gateway/customHeaders"),
            proxy_headers(provider),
        ),
    )
    .expect("serializable gateway settings");
    Some(hash.finalize().into())
}

pub(super) fn query_key(
    ctx: &RequestContext,
    endpoint: &str,
    headers: &http::HeaderMap,
    members: &[Value],
) -> Key {
    let mut hash = Sha256::new();
    hash.update(ctx.route_revision.to_le_bytes());
    for provider in ctx.get_providers() {
        let source = (
            &provider.id,
            &provider.settings_config,
            proxy_headers(provider),
        );
        serde_json::to_writer(&mut hash, &source).expect("serializable catalog source");
    }
    serde_json::to_writer(&mut hash, members).expect("serializable catalog members");
    let mut fields: Vec<_> = headers.iter().collect();
    fields.sort_by_key(|(name, _)| name.as_str());
    for (name, value) in fields {
        for bytes in [name.as_str().as_bytes(), value.as_bytes()] {
            hash.update(bytes.len().to_le_bytes());
            hash.update(bytes);
        }
    }
    hash.update(endpoint);
    hash.finalize().into()
}

impl Catalog {
    /// 只记录 GET 验证过的子路径，同一张卡改地址或密钥后的迟到结果不能修改新来源。
    pub fn remember_base(&self, ctx: &RequestContext, genai: bool, nested: bool) {
        const MAX_SOURCES: usize = 32;
        let [provider] = ctx.get_providers() else {
            return;
        };
        let Some(key) = base_key(provider, genai) else {
            return;
        };
        let mut sources = self.nested.lock().unwrap();
        sources.shift_remove(&key);
        if nested {
            sources.insert(key);
            if sources.len() > MAX_SOURCES {
                sources.shift_remove_index(0);
            }
        }
    }

    /// 每个候选只使用自己探测过的地址，包含切换为成员的供应商。正常路径不复制供应商。
    pub fn generation_providers<'a>(
        &self,
        providers: &'a [Provider],
        genai: bool,
    ) -> Cow<'a, [Provider]> {
        let mut result = Cow::Borrowed(providers);
        if self.nested.lock().unwrap().is_empty() {
            return result;
        }
        for (index, provider) in providers.iter().enumerate() {
            let Some(key) = base_key(provider, genai) else {
                continue;
            };
            if self.nested.lock().unwrap().contains(&key) {
                let base =
                    &mut result.to_mut()[index].settings_config["env"]["GOOGLE_GEMINI_BASE_URL"];
                if let Some(nested) = base
                    .as_str()
                    .and_then(|url| agy::gateway_api_bases(url, genai).1)
                {
                    *base = json!(nested);
                }
            }
        }
        result
    }

    /// 大目录只共享在途请求。过期任务不持有目录或代理，旧定时器不能清掉新结果。
    fn remember_response(self: &Arc<Self>, key: Key, bytes: &Bytes) {
        if bytes.len() > 16 * 1024 * 1024 {
            return;
        }
        *self.recent.lock().unwrap() = Some((key, Instant::now(), bytes.clone()));
        let cache = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(TTL).await;
            let Some(cache) = cache.upgrade() else { return };
            let mut recent = cache.recent.lock().unwrap();
            if matches!(&*recent, Some((_, at, _)) if at.elapsed() >= TTL) {
                *recent = None;
            }
        });
    }

    /// 同一 CLI 启动既会并发查询，也会紧接着再问一次。弱引用保证最后一个等待者取消时
    /// 立即释放上游连接。只缓存最近一次响应一秒，避免长期保存大量目录或凭据。
    pub async fn lookup(
        self: &Arc<Self>,
        key: Key,
        fetch: impl std::future::Future<Output = Bytes> + Send + 'static,
    ) -> Bytes {
        let request = {
            let mut pending = self.pending.lock().unwrap();
            if let Some((_, _, bytes)) = self
                .recent
                .lock()
                .unwrap()
                .as_ref()
                .filter(|(cached, at, _)| *cached == key && at.elapsed() < TTL)
            {
                return bytes.clone();
            }
            pending.retain(|_, weak| weak.upgrade().is_some());
            match pending.get(&key).and_then(WeakShared::upgrade) {
                Some(request) => request,
                None => {
                    let cache = self.clone();
                    let request = fetch
                        .inspect(move |bytes| cache.remember_response(key, bytes))
                        .boxed()
                        .shared();
                    pending.insert(key, request.downgrade().unwrap());
                    request
                }
            }
        };
        request.await
    }
}

/// 首次探测上游时，空目录且没有续页才尝试兼容接口。
pub(super) fn normalize(bytes: &[u8], genai: bool) -> Option<Value> {
    normalize_catalog(bytes, genai).filter(|list| {
        list["models"]
            .as_array()
            .is_some_and(|models| !models.is_empty())
            || list.get("nextPageToken").is_some()
    })
}

/// 兼容目录只继承分页参数，不把原接口的其他查询参数带过去。
pub(super) fn compat_endpoint(endpoint: &str) -> String {
    let query = endpoint.split_once('?').map_or("", |(_, q)| q);
    let fields = url::form_urlencoded::parse(query.as_bytes())
        .filter(|(key, _)| matches!(key.as_ref(), "pageSize" | "pageToken"));
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    if query.is_empty() {
        "/v1/models".into()
    } else {
        format!("/v1/models?{query}")
    }
}

/// agy 1.6.4 不跟进空页。代理跳过过滤后的空页，非空页仍由客户端按令牌翻页。
pub(super) fn skip_empty_page(
    pages: &mut CatalogPages,
    endpoint: &str,
    list: &mut Value,
) -> Option<String> {
    let Some(next) = pages.next(endpoint, list) else {
        list.as_object_mut()?.remove("nextPageToken");
        return None;
    };
    list["models"].as_array()?.is_empty().then_some(next)
}

/// 普通路由也可能只收到保留 ID。此时必须返回空目录，不能将原始冲突项透传给客户端。
pub(super) fn normalize_catalog(bytes: &[u8], genai: bool) -> Option<Value> {
    let mut list: Value = serde_json::from_slice(bytes).ok()?;
    if !list["models"].is_array() && !list["data"].is_array() {
        return None;
    }
    let mut models = Vec::new();
    let mut data = Vec::new();
    for entry in catalog_entries(&list, CatalogFormat::Agy) {
        let id = entry.id;
        let item = entry.item;
        if !agy::routable_model_id(id, genai) {
            log::warn!("[agy] 跳过与聚合或推理档位标记冲突的上游模型 ID");
            continue;
        }
        let mut model = json!({"name":format!("models/{id}")});
        // 逐字段回退。损坏的可选值不遮住另一份列表里同 ID 的有效值。
        let values = |field: &'static str| {
            std::iter::once(item)
                .chain(entry.details)
                .filter_map(move |v| v.get(field))
        };
        for field in ["displayName", "description", "version", "baseModelId"] {
            if let Some(text) = values(field).find_map(Value::as_str) {
                model[field] = json!(text);
            }
        }
        let limit = |field| {
            values(field)
                .filter_map(Value::as_u64)
                .find(|n| (1..=i32::MAX as u64).contains(n))
        };
        let (context, output) =
            agy::dynamic_limits(limit("inputTokenLimit"), limit("outputTokenLimit"));
        if let Some(n) = context {
            model["inputTokenLimit"] = json!(n);
        }
        if let Some(n) = output {
            model["outputTokenLimit"] = json!(n);
        }
        if let Some(thinking) = values("thinking").find_map(Value::as_bool) {
            model["thinking"] = json!(thinking);
        }
        if let Some(methods) = values("supportedGenerationMethods")
            .filter_map(Value::as_array)
            .find(|m| m.iter().all(Value::is_string))
        {
            model["supportedGenerationMethods"] = json!(methods);
        }
        models.push(model);
        if !genai {
            let mut entry = if item.get("id").is_some() {
                item.clone()
            } else {
                json!({"object":"model"})
            };
            for field in ["owned_by", "object"] {
                if !entry[field].is_string() {
                    entry.as_object_mut()?.remove(field);
                }
            }
            if !entry["created"].is_i64() {
                entry.as_object_mut()?.remove("created");
            }
            entry["id"] = json!(id);
            data.push(entry);
        }
    }
    if !list["nextPageToken"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
    {
        list.as_object_mut()?.remove("nextPageToken");
    }
    list["models"] = Value::Array(models);
    if genai {
        list.as_object_mut()?.remove("data");
    } else {
        list["data"] = Value::Array(data);
        list["object"] = json!("list");
    }
    Some(list)
}

pub(super) fn append(list: &mut Value, entries: &[Value]) {
    if let Some(models) = list.get_mut("models").and_then(Value::as_array_mut) {
        models.extend(agy::genai_models_of(entries.iter()));
    }
    if let Some(data) = list.get_mut("data").and_then(Value::as_array_mut) {
        data.extend(entries.iter().filter_map(|entry| {
            Some(json!({"id":entry.get("modelId")?.as_str()?,"object":"model"}))
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_regression_native_names_keep_filters_and_both_wire_lists_consistent() {
        for source in [
            br#"{"models":[{"name":"plain-gpt"},{"name":"ccs-x--m"},{"name":"m@low"},{"name":"vector","supportedGenerationMethods":["embedContent"]}]}"#.as_slice(),
            br#"{"models":[{"name":"models/plain-gpt"}],"data":[{"id":"different","owned_by":"other"}]}"#,
        ] {
            let list = normalize_catalog(source, false).unwrap();
            assert_eq!(list["models"],json!([{"name":"models/plain-gpt"}]));
            assert_eq!(list["data"],json!([{"id":"plain-gpt","object":"model"}]));
        }
    }

    #[test]
    fn agy_dual_catalog_joins_only_matching_ids_and_preserves_limits() {
        let source = json!({"data":[{"id":"main","owned_by":"r"},{"id":"other"}],
            "models":[{"name":"models/other","displayName":"Other"},
                {"name":"models/main","displayName":"Main","inputTokenLimit":120000,"outputTokenLimit":8192,"thinking":true},
                {"name":"models/hidden"}]});
        let list = normalize(&serde_json::to_vec(&source).unwrap(), false).unwrap();
        assert_eq!(list["data"], source["data"]);
        assert_eq!(
            list["models"],
            json!([source["models"][1], source["models"][0]])
        );
    }

    #[test]
    fn agy_dynamic_limits_keep_valid_values_and_cap_invalid_pairs() {
        let source = json!({"models":[
            {"name":"models/a","inputTokenLimit":48000,"outputTokenLimit":32000},
            {"name":"models/b","inputTokenLimit":64000,"outputTokenLimit":32000},
            {"name":"models/c","outputTokenLimit":8192}]});
        let list = normalize(&serde_json::to_vec(&source).unwrap(), false).unwrap();
        assert_eq!(list["models"][0]["inputTokenLimit"], 40000);
        assert_eq!(list["models"][0]["outputTokenLimit"], 20000);
        assert_eq!(list["models"][1], source["models"][1]);
        assert_eq!(list["models"][2], source["models"][2]);
    }

    #[test]
    fn agy_filtered_page_preserves_continuation_without_exposing_rewritten_ids() {
        for genai in [true, false] {
            let page = br#"{"models":[{"name":"models/emb","supportedGenerationMethods":["embedContent"]},{"id":"models/ccs-team--m"},{"name":"models/models/foo"}],"nextPageToken":"more"}"#;
            let list = normalize(page, genai).unwrap();
            assert_eq!(list["models"], json!([]));
            assert_eq!(list["nextPageToken"], "more");
            let page = br#"{"data":[{"id":"models/main"},{"id":"main","inputTokenLimit":64000}]}"#;
            let list = normalize(page, genai).unwrap();
            assert_eq!(
                list["models"],
                json!([{"name":"models/main","inputTokenLimit":64000,"outputTokenLimit":4096}])
            );
            assert!(normalize(br#"{"models":[],"nextPageToken":" "}"#, genai).is_none());
        }
    }

    #[test]
    fn agy_percent_escape_only_has_meaning_in_genai_paths() {
        let source = br#"{"data":[{"id":"m%40max"},{"id":"m@max"}]}"#;
        assert!(normalize(source, true).is_none());
        assert_eq!(
            normalize_catalog(source, true).unwrap()["models"],
            json!([])
        );
        for body in ["not json", r#"{"error":"denied"}"#, r#"{"models":false}"#] {
            assert!(normalize_catalog(body.as_bytes(), false).is_none());
        }
        let openai = normalize(source, false).unwrap();
        assert_eq!(openai["models"], json!([{"name":"models/m%40max"}]));
    }

    #[test]
    fn agy_lists_keep_matching_ids_metadata_and_order_without_reserved_routes() {
        let upstream = json!({"next":"page", "data":[{"id":3},{"id":"first","owned_by":false},{"id":"first"},
            {"id":"embedding","supported_endpoint_types":["embeddings"]},
            {"id":"ccs-team--m"},{"id":"ccs-missing"},{"id":"m@effort-high"},{"id":"m@low"},{"id":"m%40max"},
            {"id":"claude@20250514"}], "models":[{"id":"first","name":"Display name"}]});
        let mut list = normalize(&serde_json::to_vec(&upstream).unwrap(), false).unwrap();
        append(
            &mut list,
            &[
                json!({"modelId":"ccs-team--m","displayName":"Member","maxTokens":102400,"maxOutputTokens":8192,"supportsThinking":true}),
            ],
        );
        assert_eq!(list["next"], "page");
        for key in ["models", "data"] {
            let ids = list[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| {
                    if key == "models" {
                        m["name"].as_str().unwrap().strip_prefix("models/").unwrap()
                    } else {
                        m["id"].as_str().unwrap()
                    }
                })
                .collect::<Vec<_>>();
            assert_eq!(ids, ["first", "m%40max", "claude@20250514", "ccs-team--m"]);
        }
        assert_eq!(list["models"][3]["outputTokenLimit"], 8192);
        assert_eq!(list["models"][3]["displayName"], "Member");
    }

    #[test]
    fn agy_invalid_optional_fields_do_not_discard_good_models() {
        let upstream = json!({"data":[],"models":[{"slug":"one","id":"ignored","displayName":"One","inputTokenLimit":"bad","thinking":1,"supportedGenerationMethods":[42]},
            {"id":"two","name":"Title","inputTokenLimit":120000,"outputTokenLimit":8192,"thinking":true,"supportedGenerationMethods":["generateContent"]},
            {"name":"models/three","displayName":false,"outputTokenLimit":-1}, {"name":1}, {"name":"models/"}, {"slug":"not-chat","supported_endpoint_types":["embeddings"]}]});
        for genai in [true, false] {
            let list = normalize(&serde_json::to_vec(&upstream).unwrap(), genai).unwrap();
            assert_eq!(
                list["models"],
                json!([
                    {"name":"models/one","displayName":"One"},
                    {"name":"models/two","inputTokenLimit":120000,"outputTokenLimit":8192,"thinking":true,"supportedGenerationMethods":["generateContent"]},
                    {"name":"models/three"}
                ])
            );
            assert_eq!(list.get("data").is_none(), genai);
        }
        for invalid in ["not json", "{}", r#"{"models":[]}"#] {
            assert!(normalize(invalid.as_bytes(), false).is_none());
        }
    }

    #[tokio::test]
    async fn agy_catalog_releases_idle_bytes_and_shares_the_encoded_response() {
        let cache = Arc::new(Catalog::default());
        let bytes = cache
            .lookup([0; 32], async { Bytes::from(vec![1, 2, 3]) })
            .await;
        let cached = cache
            .lookup([0; 32], async { panic!("duplicate fetch") })
            .await;
        assert_eq!(bytes.as_ptr(), cached.as_ptr());
        tokio::time::timeout(Duration::from_secs(3), async {
            while cache.recent.lock().unwrap().is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        drop(cached);
        assert!(bytes.is_unique());
    }

    #[tokio::test]
    async fn agy_cancelling_one_waiter_keeps_the_shared_lookup_and_isolates_other_keys() {
        let cache = Arc::new(Catalog::default());
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut first = Box::pin(cache.lookup([1; 32], async move { rx.await.unwrap() }));
        assert!(futures::poll!(&mut first).is_pending());
        let mut second = Box::pin(cache.lookup([1; 32], async { panic!("duplicate fetch") }));
        assert!(futures::poll!(&mut second).is_pending());
        drop(first);
        assert_eq!(
            cache
                .lookup([2; 32], async { Bytes::from_static(b"other") })
                .await,
            "other"
        );
        tx.send(Bytes::from_static(b"shared")).unwrap();
        assert_eq!(second.await, "shared");
        assert_eq!(
            cache
                .lookup([1; 32], async { panic!("duplicate GET") })
                .await,
            "shared"
        );
        let (tx, rx) = tokio::sync::oneshot::channel::<Bytes>();
        let mut only = Box::pin(cache.lookup([3; 32], async move { rx.await.unwrap() }));
        assert!(futures::poll!(&mut only).is_pending());
        drop(only);
        assert!(tx.is_closed());
        assert_eq!(
            cache
                .lookup([3; 32], async { Bytes::from_static(b"retry") })
                .await,
            "retry"
        );
    }
}
