//! OpenCode V2 provider projection owned by CC Switch while proxy mode is active.

use crate::error::AppError;
use crate::jsonc_document::JsoncDocument;
use crate::live::patch::{KeyPath, LivePatch, LiveWriteError};
use serde_json::{json, Value};
use std::path::Path;

pub const ROUTER_ID: &str = "cc-switch";
pub(crate) const MANAGED_MARKER: &str = "ccSwitchManaged";

#[derive(Debug, Clone)]
pub struct OpenCodeProxyPatch {
    pub provider: Option<Value>,
    pub default_model: Option<String>,
    pub restore_model: Option<Value>,
}

fn parse_error(path: &Path, error: AppError) -> LiveWriteError {
    LiveWriteError::Invalid(format!(
        "Invalid OpenCode config {}: {error}",
        path.display()
    ))
}

impl LivePatch for OpenCodeProxyPatch {
    fn apply(&self, path: &Path, pre: Option<&[u8]>) -> Result<Vec<u8>, LiveWriteError> {
        let source = match pre {
            Some(bytes) => std::str::from_utf8(bytes)
                .map_err(|error| LiveWriteError::Invalid(error.to_string()))?
                .to_owned(),
            None => "{\n  \"$schema\": \"https://opencode.ai/config.json\"\n}\n".to_owned(),
        };
        let mut document =
            JsoncDocument::parse(&source).map_err(|error| parse_error(path, error))?;
        let mut desired = document.value().clone();
        let providers = match desired.get_mut("providers") {
            Some(Value::Object(providers)) => providers,
            Some(_) => {
                return Err(LiveWriteError::Shape {
                    path: path.to_path_buf(),
                    key_path: KeyPath::new(&["providers"]),
                    expected: "对象",
                })
            }
            None => {
                desired["providers"] = json!({});
                desired["providers"]
                    .as_object_mut()
                    .expect("created object")
            }
        };

        if let Some(provider) = &self.provider {
            if providers.get(ROUTER_ID).is_some_and(|existing| {
                existing.get(MANAGED_MARKER).and_then(Value::as_bool) != Some(true)
            }) {
                return Err(LiveWriteError::Invalid(format!(
                    "OpenCode provider '{ROUTER_ID}' already exists and is not managed by CC Switch"
                )));
            }
            providers.insert(ROUTER_ID.to_owned(), provider.clone());
            if let Some(model) = &self.default_model {
                desired["model"] = Value::String(format!("{ROUTER_ID}/{model}"));
            }
        } else {
            let was_managed = providers.get(ROUTER_ID).is_some_and(|existing| {
                existing.get(MANAGED_MARKER).and_then(Value::as_bool) == Some(true)
            });
            if was_managed {
                providers.remove(ROUTER_ID);
            }
            let current_is_router = desired
                .get("model")
                .and_then(Value::as_str)
                .is_some_and(|model| model.starts_with(&format!("{ROUTER_ID}/")));
            if was_managed && current_is_router {
                match &self.restore_model {
                    Some(Value::String(model)) => desired["model"] = Value::String(model.clone()),
                    _ => {
                        if let Some(object) = desired.as_object_mut() {
                            object.remove("model");
                        }
                    }
                }
            }
        }

        document
            .apply(&desired)
            .map_err(|error| parse_error(path, error))?;
        document
            .validated_source()
            .map(String::into_bytes)
            .map_err(|error| parse_error(path, error))
    }
}

pub fn router_provider(
    proxy_url: &str,
    models: impl IntoIterator<Item = (String, Value)>,
) -> Value {
    let models = models.into_iter().collect::<serde_json::Map<_, _>>();
    json!({
        "name": "CC Switch",
        "package": "@opencode/ai/providers/openai-compatible",
        "settings": {
            // OpenCode and Codex both speak OpenAI-compatible routes, so give
            // OpenCode a dedicated path to select its own app/provider pool.
            "baseURL": format!("{}/opencode/v1", proxy_url.trim_end_matches('/')),
            "apiKey": crate::live::project::claude::PROXY_TOKEN_PLACEHOLDER,
        },
        "models": models,
        MANAGED_MARKER: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_patch_preserves_jsonc_and_restores_the_previous_default() {
        let source = r#"{
  // user-owned provider and default
  "providers": { "native": { "package": "@opencode/ai/providers/openai-compatible", "models": {} } },
  "model": "native/model"
}
"#;
        let patch = OpenCodeProxyPatch {
            provider: Some(router_provider(
                "http://127.0.0.1:15721",
                [(
                    "group/shared".to_owned(),
                    json!({"modelID": "group/shared", "name": "group/shared"}),
                )],
            )),
            default_model: Some("group/shared".to_owned()),
            restore_model: None,
        };
        let projected = patch
            .apply(Path::new("opencode.jsonc"), Some(source.as_bytes()))
            .unwrap();
        let projected_text = String::from_utf8(projected.clone()).unwrap();
        assert!(projected_text.contains("// user-owned provider and default"));
        let projected_value: Value = json5::from_str(&projected_text).unwrap();
        assert_eq!(projected_value["model"], "cc-switch/group/shared");
        assert!(projected_value["providers"]["native"].is_object());
        assert_eq!(
            projected_value["providers"][ROUTER_ID][MANAGED_MARKER],
            true
        );

        let remove = OpenCodeProxyPatch {
            provider: None,
            default_model: None,
            restore_model: Some(Value::String("native/model".to_owned())),
        };
        let restored = remove
            .apply(Path::new("opencode.jsonc"), Some(&projected))
            .unwrap();
        let restored_value: Value =
            json5::from_str(std::str::from_utf8(&restored).unwrap()).unwrap();
        assert_eq!(restored_value["model"], "native/model");
        assert!(restored_value["providers"][ROUTER_ID].is_null());
        assert!(restored_value["providers"]["native"].is_object());
    }

    #[test]
    fn first_direct_start_preserves_a_user_owned_default() {
        let source = br#"{"providers":{"cc-switch":{"package":"custom"}},"model":"cc-switch/m"}"#;
        let patch = OpenCodeProxyPatch {
            provider: None,
            default_model: None,
            restore_model: None,
        };
        assert_eq!(
            patch
                .apply(Path::new("opencode.json"), Some(source))
                .unwrap(),
            source
        );
    }

    #[test]
    fn proxy_patch_refuses_to_overwrite_a_user_provider_named_cc_switch() {
        let source = br#"{"providers":{"cc-switch":{"package":"custom"}}}"#;
        let patch = OpenCodeProxyPatch {
            provider: Some(router_provider("http://127.0.0.1:15721", [])),
            default_model: Some("model".to_owned()),
            restore_model: None,
        };
        assert!(patch
            .apply(Path::new("opencode.json"), Some(source))
            .is_err());
    }
}
