use crate::{app::AppType, provider::Provider};
use serde_json::{json, Map, Value};

use super::stack::{model_pools, Member};

pub(super) fn router_config(
    origin: &str,
    route: &Provider,
    members: &[Member],
    stack: bool,
) -> Value {
    let mut models = Map::new();
    if stack {
        for pool in model_pools(&AppType::Dsh, members) {
            let specs: Vec<_> = pool
                .members
                .iter()
                .map(|index| &members[*index].provider.settings_config["models"][&pool.model])
                .collect();
            models.insert(pool.id.clone(), model_spec(&pool.id, &specs));
        }
    } else if let Some(rows) = route.settings_config["models"].as_object() {
        for (id, spec) in rows {
            models.insert(id.clone(), model_spec(id, &[spec]));
        }
    }
    json!({"name": "CC Switch", "api":"openai-responses", "options":{"baseURL":format!("{origin}/dsh/v1"), "apiKey":crate::live::project::claude::PROXY_TOKEN_PLACEHOLDER}, "models":models})
}

fn model_spec(id: &str, specs: &[&Value]) -> Value {
    let mut result = json!({"name": id, "reasoningEfforts": false});
    for field in ["context", "output"] {
        let values: Option<Vec<_>> = specs
            .iter()
            .map(|spec| spec["limit"][field].as_u64())
            .collect();
        if let Some(limit) = values.and_then(|values| values.into_iter().min()) {
            result["limit"][field] = json!(limit);
        }
    }
    let image = specs.iter().all(|spec| {
        spec.pointer("/modalities/input")
            .or_else(|| spec.get("input"))
            .and_then(Value::as_array)
            .is_some_and(|inputs| inputs.iter().any(|input| input == "image"))
    });
    result["modalities"] = json!({"input": if image {vec!["text", "image"]} else {vec!["text"]}});
    if let Some(mut efforts) = specs
        .first()
        .and_then(|spec| spec["reasoningEfforts"].as_object())
        .cloned()
    {
        efforts.retain(|key, value| {
            specs
                .iter()
                .all(|spec| spec["reasoningEfforts"].get(key) == Some(value))
        });
        if !efforts.is_empty() {
            result["reasoningEfforts"] = efforts.into();
        }
    }
    result
}
