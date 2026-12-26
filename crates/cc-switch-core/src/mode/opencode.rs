use crate::app_config::AppType;
use crate::error::AppError;
use crate::live::engine::LiveFile;
use crate::live::patch::LivePatch;
use crate::live::project::opencode::{self, OpenCodeProxyPatch};
use crate::mode::operation::{AppWrite, FileChange};
use crate::mode::state::PendingTarget;
use crate::provider::Provider;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const OPENAI_CHAT_PACKAGES: [&str; 2] = [
    "aisdk:@ai-sdk/openai-compatible",
    "@opencode/ai/providers/openai-compatible",
];

fn is_openai_chat_package(package: &str) -> bool {
    OPENAI_CHAT_PACKAGES.contains(&package)
}

fn projected_model(source: &Value, public_id: &str) -> Value {
    let mut model = source.as_object().cloned().unwrap_or_default();
    model.remove("package");
    model.remove("disabled");
    model.insert("modelID".into(), Value::String(public_id.to_owned()));
    model
        .entry("name")
        .or_insert_with(|| Value::String(public_id.to_owned()));
    Value::Object(model)
}

fn declarations(settings: &Value) -> BTreeMap<String, Value> {
    crate::opencode_config::published_model_declarations(settings)
        .into_iter()
        .collect()
}

pub fn validate_provider(provider: &Provider) -> Result<(), String> {
    model_fingerprints(provider).map(|_| ())
}

/// Proxy admission and pool construction must agree on the effective package
/// and overrides of each upstream model. Never reorder the live declaration.
pub(super) fn model_fingerprints(provider: &Provider) -> Result<BTreeMap<String, String>, String> {
    let settings =
        crate::opencode_config::provider_fragment(&provider.id, &provider.settings_config)
            .map_err(|error| error.to_string())?;
    crate::opencode_config::validate_native_provider(&provider.id, settings)
        .map_err(|error| error.to_string())?;

    let Some(package) = settings.get("package").and_then(Value::as_str) else {
        return Err(format!(
            "OpenCode provider '{}' needs an OpenAI Chat-compatible package for proxy mode",
            provider.id
        ));
    };
    if !is_openai_chat_package(package) {
        return Err(format!(
            "OpenCode provider '{}' uses unsupported proxy package '{package}'. Proxy mode currently requires OpenAI Chat Completions.",
            provider.id
        ));
    }

    if provider.has_official_category() {
        return Err("OpenCode official providers cannot be used in proxy mode".into());
    }
    let endpoint = settings
        .pointer("/settings/baseURL")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if !url::Url::parse(endpoint)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
    {
        return Err(format!(
            "OpenCode provider '{}' needs an HTTP(S) settings.baseURL for proxy mode",
            provider.id
        ));
    }

    let mut fingerprints = BTreeMap::new();
    for (id, mut model) in crate::opencode_config::published_model_declarations(settings) {
        let model_package = model
            .get("package")
            .and_then(Value::as_str)
            .unwrap_or(package)
            .to_owned();
        if !is_openai_chat_package(&model_package) {
            return Err(format!(
                "OpenCode model '{id}' in provider '{}' uses unsupported proxy package '{model_package}'",
                provider.id
            ));
        }

        if let Some(fields) = model.as_object_mut() {
            fields.remove("disabled");
            fields.remove("modelID");
            fields.remove("package");
        }
        model.sort_all_objects();
        let fingerprint =
            serde_json::to_string(&(model_package, model)).map_err(|e| e.to_string())?;
        if fingerprints
            .get(&id)
            .is_some_and(|previous| previous != &fingerprint)
        {
            return Err(format!(
                "OpenCode provider '{}' declares model ID '{id}' with conflicting per-model settings, which cannot be represented by the proxy",
                provider.id
            ));
        }
        fingerprints.insert(id, fingerprint);
    }
    Ok(fingerprints)
}

pub fn router_catalog(
    proxy_url: &str,
    route: &Provider,
    members: &[crate::mode::stack::Member],
    aggregation: bool,
) -> Result<(Value, String), String> {
    validate_provider(route)?;
    let (models, default_model) = if aggregation {
        let pools = crate::mode::stack::model_pools(&AppType::OpenCode, members);
        let (route_index, route_member) = members
            .iter()
            .enumerate()
            .find(|(_, member)| member.provider.id == route.id)
            .ok_or_else(|| "OpenCode 默认供应商没有加入聚合".to_owned())?;
        let route_default = route_member
            .model_ids
            .first()
            .ok_or_else(|| format!("OpenCode 供应商「{}」没有可聚合的 V2 模型", route.name))?;
        let default = pools
            .iter()
            .find(|pool| pool.model == *route_default && pool.members.contains(&route_index))
            .map(|pool| pool.id.clone())
            .ok_or_else(|| format!("OpenCode 默认模型 {route_default} 未发布到聚合目录"))?;
        let models = pools
            .into_iter()
            .map(|pool| {
                let member = &members[pool.members[0]];
                let source = crate::opencode_config::provider_fragment(
                    &member.provider.id,
                    &member.provider.settings_config,
                )
                .map_err(|error| error.to_string())?;
                crate::opencode_config::validate_native_provider(&member.provider.id, source)
                    .map_err(|error| error.to_string())?;
                let source_model = declarations(source).remove(&pool.model).ok_or_else(|| {
                    format!("OpenCode model '{}' is no longer declared", pool.model)
                })?;
                Ok((pool.id.clone(), projected_model(&source_model, &pool.id)))
            })
            .collect::<Result<Vec<_>, String>>()?;
        (models, default)
    } else {
        let settings = crate::opencode_config::provider_fragment(&route.id, &route.settings_config)
            .map_err(|error| error.to_string())?;
        let ids = crate::opencode_config::published_model_ids(settings);
        let default = ids
            .first()
            .cloned()
            .ok_or_else(|| format!("OpenCode 供应商「{}」没有可路由的 V2 模型", route.name))?;
        let declarations = declarations(settings);
        let models = ids
            .iter()
            .filter_map(|id| {
                declarations
                    .get(id)
                    .map(|model| (id.clone(), projected_model(model, id)))
            })
            .collect();
        (models, default)
    };
    Ok((opencode::router_provider(proxy_url, models), default_model))
}

pub fn write(
    db: &crate::database::Database,
    op_name: &str,
    provider: Option<Value>,
    default_model: Option<String>,
    restore_model: Option<Value>,
    target: PendingTarget,
) -> Result<bool, AppError> {
    let write = AppWrite::begin(db, AppType::OpenCode.as_str())?;
    let patch = OpenCodeProxyPatch {
        provider,
        default_model,
        restore_model,
    };
    let file = LiveFile::private(crate::opencode_config::get_opencode_config_path()?);
    let changes = [FileChange {
        file,
        patch: &patch as &dyn LivePatch,
    }];
    let report = write.run(op_name, &changes, target)?;
    Ok(!report.changed.is_empty())
}

pub fn previous_default(model: Option<String>) -> Value {
    model.map(Value::String).unwrap_or(Value::Null)
}

pub fn saved_default(target: &Value) -> Option<Value> {
    target.get("model").cloned()
}

pub fn contract_key(provider: &Value, default_model: &str) -> String {
    crate::live::engine::sha256_hex(
        &serde_json::to_vec(&json!({"provider": provider, "defaultModel": default_model}))
            .expect("OpenCode router config serializes"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(
        id: &str,
        key: &str,
        route: bool,
        models: &[(&str, &str)],
    ) -> crate::mode::stack::Member {
        let config = json!({
            "package": "aisdk:@ai-sdk/openai-compatible",
            "settings": {"baseURL": format!("https://{id}.example/v1"), "apiKey": "key"},
            "models": models.iter().map(|(alias, model)| ((*alias).to_owned(), json!({
                "modelID": model,
                "name": alias,
                "package": "aisdk:@ai-sdk/openai-compatible",
                "capabilities": {"tools": true, "input": ["text", "image"], "reasoning": {"supported": true}},
                "limit": {"context": 128000, "output": 8192},
                "variants": [{"id": "high", "reasoningEffort": "high"}],
                "headers": {"X-Model": "source"},
                "body": {"temperature": 0.2}
            }))).collect::<serde_json::Map<_, _>>(),
        });
        crate::mode::stack::Member {
            provider: Provider::with_id(id.to_owned(), id.to_owned(), config, None),
            key: key.to_owned(),
            route,
            model_ids: models
                .iter()
                .map(|(_, model)| (*model).to_owned())
                .collect(),
        }
    }

    #[test]
    fn v2_aggregation_publishes_shared_and_unique_models_through_one_router() {
        let members = vec![
            member(
                "a",
                "alpha",
                true,
                &[("shared", "shared"), ("only-a", "only-a")],
            ),
            member(
                "b",
                "beta",
                false,
                &[("shared", "shared"), ("only-b", "only-b")],
            ),
        ];
        let (router, default_model) = router_catalog(
            "http://127.0.0.1:15721",
            &members[0].provider,
            &members,
            true,
        )
        .unwrap();
        assert_eq!(default_model, "group/shared");
        assert_eq!(
            router["settings"]["baseURL"],
            "http://127.0.0.1:15721/opencode/v1"
        );
        assert_eq!(router["models"]["group/shared"]["modelID"], "group/shared");
        assert_eq!(
            router["models"]["group/shared"]["capabilities"]["input"],
            json!(["text", "image"])
        );
        assert_eq!(router["models"]["group/shared"]["limit"]["context"], 128000);
        assert_eq!(
            router["models"]["group/shared"]["variants"][0]["reasoningEffort"],
            "high"
        );
        assert_eq!(
            router["models"]["group/shared"]["headers"]["X-Model"],
            "source"
        );
        assert_eq!(router["models"]["group/shared"]["body"]["temperature"], 0.2);
        assert!(router["models"]["beta/only-b"].is_object());
        assert!(router["models"]["alpha/only-a"].is_object());
    }

    #[test]
    fn aggregation_keeps_models_with_different_overrides_separate() {
        let mut members = vec![
            member("a", "alpha", true, &[("shared", "shared")]),
            member("b", "beta", false, &[("shared", "shared")]),
        ];
        members[1].provider.settings_config["models"]["shared"]["body"]["temperature"] = json!(0.8);
        let (router, default_model) = router_catalog(
            "http://127.0.0.1:15721",
            &members[0].provider,
            &members,
            true,
        )
        .unwrap();

        assert_eq!(default_model, "alpha/shared");
        assert_eq!(router["models"]["alpha/shared"]["body"]["temperature"], 0.2);
        assert_eq!(router["models"]["beta/shared"]["body"]["temperature"], 0.8);
    }

    #[test]
    fn pools_compare_nested_objects_by_value_and_recheck_member_protocols() {
        let a = member("a", "alpha", true, &[("m", "m")]);
        let mut b = member("b", "beta", false, &[("m", "m")]);
        b.provider.settings_config["models"]["m"]["capabilities"] =
            json!({"input":["text","image"],"reasoning":{"supported":true},"tools":true});
        let pools = |other: &crate::mode::stack::Member| {
            crate::mode::stack::model_pools(&AppType::OpenCode, &[a.clone(), other.clone()])
        };
        assert_eq!(pools(&b)[0].members, vec![0, 1]);
        b.provider.settings_config["models"]["m"]["capabilities"]["input"] =
            json!(["image", "text"]);
        assert_eq!(pools(&b).len(), 2);
        b.provider.settings_config["package"] = json!("aisdk:@ai-sdk/anthropic");
        assert_eq!(pools(&b).len(), 1);
        let (router, default) =
            router_catalog("http://localhost", &a.provider, &[a.clone(), b], true).unwrap();
        assert_eq!(router["models"].as_object().unwrap().len(), 1);
        assert_eq!(default, "alpha/m");
    }

    #[test]
    fn proxy_rejects_known_non_chat_provider_protocols() {
        let mut provider = member("a", "alpha", true, &[("model", "model")]).provider;
        provider.settings_config["package"] = json!("aisdk:@ai-sdk/anthropic");
        assert!(validate_provider(&provider)
            .unwrap_err()
            .contains("OpenAI Chat Completions"));
    }

    #[test]
    fn proxy_and_aggregation_reject_flat_legacy_v1_providers() {
        let legacy = Provider::with_id(
            "legacy".into(),
            "Legacy".into(),
            json!({
                "npm": "@ai-sdk/openai-compatible",
                "options": {"baseURL": "https://example.com/v1"},
                "models": {"m": {"name": "Model"}}
            }),
            None,
        );
        assert!(validate_provider(&legacy).is_err());

        let native = member("a", "alpha", true, &[("model", "model")]);
        let route = native.provider.clone();
        let mut legacy_member = member("legacy", "Legacy", false, &[("m", "m")]);
        legacy_member.provider = legacy;
        let (router, default_model) = router_catalog(
            "http://127.0.0.1:15721",
            &route,
            &[native, legacy_member],
            true,
        )
        .unwrap();
        assert_eq!(default_model, "alpha/model");
        let models = router["models"].as_object().unwrap();
        assert_eq!(models.len(), 1);
        assert!(models.contains_key("alpha/model"));
    }

    #[test]
    fn conflicting_model_groups_have_unique_public_ids() {
        let mut members = vec![
            member("a", "alpha", true, &[("shared", "shared")]),
            member("b", "beta", false, &[("shared", "shared")]),
            member("c", "gamma", false, &[("shared", "shared")]),
            member("d", "delta", false, &[("shared", "shared")]),
        ];
        for member in &mut members[2..] {
            member.provider.settings_config["models"]["shared"]["body"]["temperature"] = json!(0.8);
        }
        let (router, default_model) = router_catalog(
            "http://127.0.0.1:15721",
            &members[0].provider,
            &members,
            true,
        )
        .unwrap();
        assert_eq!(default_model, "alpha/shared");
        assert_eq!(router["models"].as_object().unwrap().len(), 4);
        for key in ["alpha", "beta", "gamma", "delta"] {
            let id = format!("{key}/shared");
            assert_eq!(router["models"][&id]["modelID"], id);
        }
    }
}
