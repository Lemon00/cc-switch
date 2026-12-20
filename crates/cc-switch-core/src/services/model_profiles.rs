//! Read-only capability evidence and explicitly applied catalog suggestions.
//! Saved values win. Catalog evidence never claims a successful client test.
use crate::{database::Database, provider::Provider, AppState, AppType, ProviderService};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub field: String,
    pub value: Value,
    pub source: String,
    pub observed_at: Option<i64>,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProfile {
    pub model: String,
    pub display_name: String,
    pub protocol: String,
    pub evidence: Vec<Evidence>,
    pub limitations: Vec<String>,
    pub verification: Option<Verification>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileReport {
    pub schema_version: u32,
    pub revision: String,
    pub app: AppType,
    pub provider_id: String,
    pub models: Vec<ModelProfile>,
    pub catalog_updated_at: Option<i64>,
    pub text_verification_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub tested_at: i64,
    pub success: bool,
    pub scope: String,
    pub protocol: String,
    pub current: bool,
    pub detail: String,
}

fn provider(db: &Database, app: &AppType, id: &str) -> Result<Provider, String> {
    db.get_provider_by_id(id, app)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Provider no longer exists".into())
}

fn revision(provider: &Provider) -> String {
    crate::proxy::routing_decision::account_fingerprint(provider)
}

fn protocol(app: &AppType, provider: &Provider) -> String {
    match app {
        AppType::Claude => crate::proxy::providers::get_claude_api_format(provider).into(),
        AppType::Dsh => provider.settings_config["api"]
            .as_str()
            .unwrap_or("unknown")
            .into(),
        AppType::OpenCode => provider.settings_config["package"]
            .as_str()
            .unwrap_or("client_native")
            .into(),
        AppType::Agy => "client_native".into(),
        AppType::Codex => {
            if crate::proxy::providers::is_codex_official_provider(provider) {
                return "official_responses".into();
            }
            if crate::proxy::providers::codex::codex_provider_uses_anthropic(provider) {
                return "anthropic".into();
            }
            if crate::proxy::providers::codex::should_convert_codex_responses_to_gemini(
                provider,
                "/responses",
            ) {
                return "gemini_native".into();
            }
            if crate::proxy::providers::codex::codex_provider_uses_chat_completions(provider) {
                return "openai_chat".into();
            }
            "openai_responses".into()
        }
    }
}

fn can_verify_text(app: &AppType, provider: &Provider) -> bool {
    if *app == AppType::Agy {
        return crate::services::provider::agy_direct::can_route(provider);
    }
    app.supports_local_proxy()
        && !provider.has_official_category()
        && crate::proxy::provider_router::provider_supports_failover(app, provider)
}

fn saved_models(app: &AppType, provider: &Provider) -> Vec<(String, Value)> {
    let config = &provider.settings_config;
    match app {
        AppType::Claude => crate::mode::stack::claude_models("profile", provider)
            .into_iter()
            .map(|row| {
                (
                    row.upstream,
                    json!({"name": row.name, "contextWindow": row.window, "oneM": row.one_m}),
                )
            })
            .collect(),
        AppType::Codex => crate::codex_config::codex_published_models(
            config,
            config["config"].as_str().unwrap_or(""),
        )
        .into_iter()
        .map(|id| {
            let row = config
                .pointer("/modelCatalog/models")
                .and_then(Value::as_array)
                .and_then(|rows| rows.iter().find(|row| row["model"] == id))
                .cloned()
                .unwrap_or_else(|| json!({}));
            (id, row)
        })
        .collect(),
        AppType::OpenCode | AppType::Dsh => config["models"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, row)| (id.clone(), row.clone()))
            .collect(),
        AppType::Agy => config
            .pointer("/config/model/name")
            .and_then(Value::as_str)
            .or_else(|| config.pointer("/env/GEMINI_MODEL").and_then(Value::as_str))
            .map(|model| vec![(model.into(), json!({}))])
            .unwrap_or_default(),
    }
}

fn capabilities(row: &Value) -> BTreeMap<String, Value> {
    let mut result = BTreeMap::new();
    for (name, paths) in [
        (
            "context",
            vec!["/contextWindow", "/context_window", "/limit/context"],
        ),
        ("output", vec!["/max_output_tokens", "/limit/output"]),
        (
            "input",
            vec!["/inputModalities", "/input_modalities", "/modalities/input"],
        ),
        (
            "reasoning",
            vec![
                "/reasoningLevels",
                "/supported_reasoning_levels",
                "/reasoningEfforts",
                "/reasoning",
            ],
        ),
        ("tools", vec!["/tool_mode", "/shell_type", "/tool_call"]),
        (
            "thinking",
            vec!["/thinking", "/supports_reasoning_summaries"],
        ),
    ] {
        if let Some(value) = paths
            .iter()
            .find_map(|path| row.pointer(path))
            .filter(|v| !v.is_null())
        {
            let value = if matches!(name, "context" | "output") {
                value
                    .as_str()
                    .and_then(|s| s.parse::<u64>().ok())
                    .map(Value::from)
                    .unwrap_or_else(|| value.clone())
            } else {
                value.clone()
            };
            result.insert(name.into(), value);
        }
    }
    result
}

fn cached_catalog() -> (Value, Option<i64>) {
    let path = crate::config::get_app_config_dir().join("models-dev-catalog-v1.json");
    let modified = path
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    let catalog = std::fs::File::open(path)
        .ok()
        .and_then(|file| serde_json::from_reader(std::io::BufReader::new(file)).ok())
        .unwrap_or(Value::Null);
    (catalog, modified)
}

fn verification_key(app: &AppType, provider: &str, model: &str) -> String {
    format!(
        "model_verification_{}",
        crate::proxy::routing_decision::fingerprint(&(app, provider, model))
    )
}

pub fn inspect(db: &Database, app: &AppType, id: &str) -> Result<ProfileReport, String> {
    let _dataset = crate::dataset::read().map_err(|e| e.to_string())?;
    let provider = provider(db, app, id)?;
    let revision = revision(&provider);
    let protocol = protocol(app, &provider);
    let (catalog, updated_at) = cached_catalog();
    let stale = updated_at.is_none_or(|at| chrono::Utc::now().timestamp() - at > 86400 * 7);
    let generated = if *app == AppType::Codex
        && !crate::proxy::providers::is_codex_official_provider(&provider)
    {
        let profile = crate::proxy::providers::codex::resolve_codex_catalog_tool_profile(&provider);
        let config_text = crate::live::project::codex::CodexProjection::of(
            &crate::live::project::codex::RowInput {
                settings: &provider.settings_config,
                official: false,
            },
        )
        .map_err(|e| e.to_string())?
        .catalog_input_text();
        Some(
            crate::codex_config::plan_codex_stack_catalog(
                crate::codex_config::CodexStackRoute::ThirdParty(
                    crate::codex_config::CodexCatalogRow {
                        settings: &provider.settings_config,
                        config_text: &config_text,
                        profile,
                    },
                ),
                &[],
                false,
            )
            .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let mut models = Vec::new();
    for (model, row) in saved_models(app, &provider) {
        let mut evidence = Vec::new();
        for (field, value) in capabilities(&row) {
            evidence.push(Evidence {
                field,
                value,
                source: if *app == AppType::Claude {
                    "effective_configuration"
                } else {
                    "saved_configuration"
                }
                .into(),
                observed_at: None,
                stale: false,
            });
        }
        if let Some(effective) = generated
            .as_ref()
            .and_then(|c| c["models"].as_array())
            .and_then(|rows| rows.iter().find(|r| r["slug"] == model))
        {
            for (field, value) in capabilities(effective) {
                evidence.push(Evidence {
                    field,
                    value,
                    source: "effective_catalog".into(),
                    observed_at: None,
                    stale: false,
                });
            }
        }
        // Exact model IDs only. Keep conflicting provider declarations separate.
        for (source, data) in catalog.as_object().into_iter().flatten() {
            if let Some(remote) = data.get("models").and_then(|models| models.get(&model)) {
                for (field, value) in capabilities(remote)
                    .into_iter()
                    .chain(remote.get("cost").map(|v| ("price".into(), v.clone())))
                {
                    evidence.push(Evidence {
                        field,
                        value,
                        source: format!("models.dev/{source}"),
                        observed_at: updated_at,
                        stale,
                    });
                }
            }
        }
        let verification = db
            .get_setting(&verification_key(app, id, &model))
            .map_err(|e| e.to_string())?
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|value| {
                let mut result: Verification =
                    serde_json::from_value(value["result"].clone()).ok()?;
                result.current = value["revision"] == revision;
                Some(result)
            });
        let mut limitations = vec!["catalog_is_not_validation".into()];
        if !matches!(
            protocol.as_str(),
            "anthropic" | "openai_responses" | "official_responses" | "client_native"
        ) {
            limitations.push("protocol_conversion_limits".into());
        }
        if !evidence.iter().any(|e| e.field == "context") {
            limitations.push("unknown_context".into());
        }
        if !evidence.iter().any(|e| e.field == "price") {
            limitations.push("unknown_price".into());
        }
        models.push(ModelProfile {
            display_name: row["displayName"]
                .as_str()
                .or_else(|| row["name"].as_str())
                .unwrap_or(&model)
                .into(),
            model,
            protocol: protocol.clone(),
            evidence,
            limitations,
            verification,
        });
    }
    let revision = crate::proxy::routing_decision::fingerprint(&(revision, &catalog, updated_at));
    Ok(ProfileReport {
        schema_version: 1,
        revision,
        app: app.clone(),
        provider_id: id.into(),
        models,
        catalog_updated_at: updated_at,
        text_verification_available: can_verify_text(app, &provider),
    })
}

/// Apply only unambiguous, missing fields visible in the preview. Existing
/// manual values, conflicting declarations and stale previews are preserved.
pub fn apply_suggestions(
    state: &AppState,
    app: &AppType,
    id: &str,
    expected_revision: &str,
) -> Result<(), String> {
    let _dataset = crate::dataset::read().map_err(|e| e.to_string())?;
    let original = provider(&state.db, app, id)?;
    let (catalog, updated_at) = cached_catalog();
    if crate::proxy::routing_decision::fingerprint(&(revision(&original), &catalog, updated_at))
        != expected_revision
    {
        return Err("Provider or catalog changed; refresh the capability profile".into());
    }
    let report = inspect(&state.db, app, id)?;
    if report.revision != expected_revision {
        return Err("Provider changed; refresh the capability profile".into());
    }
    if !matches!(app, AppType::Codex | AppType::OpenCode | AppType::Dsh) {
        return Err("Edit this client's capabilities in its provider form".into());
    }
    let mut next = original.clone();
    for model in report.models {
        let fields = ["context", "output", "input"];
        for field in fields {
            let suggestions: Vec<_> = model
                .evidence
                .iter()
                .filter(|e| e.field == field && e.source.starts_with("models.dev/") && !e.stale)
                .collect();
            let Some(first) = suggestions.first() else {
                continue;
            };
            if suggestions.iter().any(|e| e.value != first.value) {
                continue;
            }
            let row = if *app == AppType::Codex {
                let Some(rows) = next
                    .settings_config
                    .pointer_mut("/modelCatalog/models")
                    .and_then(Value::as_array_mut)
                else {
                    continue;
                };
                let Some(row) = rows.iter_mut().find(|r| r["model"] == model.model) else {
                    continue;
                };
                row
            } else {
                let Some(row) = next
                    .settings_config
                    .get_mut("models")
                    .and_then(|models| models.get_mut(&model.model))
                else {
                    continue;
                };
                row
            };
            if !row.is_object() || capabilities(row).contains_key(field) {
                continue;
            }
            match (app, field) {
                (AppType::Codex, "context") if first.value.as_u64().is_some() => {
                    row["contextWindow"] = Value::String(first.value.to_string())
                }
                (AppType::Codex, "input")
                    if first.value.as_array().is_some_and(|values| {
                        !values.is_empty()
                            && values
                                .iter()
                                .all(|v| matches!(v.as_str(), Some("text" | "image")))
                    }) =>
                {
                    row["inputModalities"] = first.value.clone()
                }
                (AppType::OpenCode | AppType::Dsh, "context" | "output")
                    if first.value.as_u64().is_some() =>
                {
                    if !row["limit"].is_object() {
                        if !row["limit"].is_null() {
                            continue;
                        }
                        row["limit"] = json!({});
                    }
                    row["limit"][field] = first.value.clone();
                }
                (AppType::OpenCode | AppType::Dsh, "input") if first.value.as_array().is_some() => {
                    if !row["modalities"].is_object() {
                        if !row["modalities"].is_null() {
                            continue;
                        }
                        row["modalities"] = json!({});
                    }
                    row["modalities"]["input"] = first.value.clone();
                }
                _ => {}
            }
        }
    }
    if next.settings_config == original.settings_config {
        return Ok(());
    }
    ProviderService::update_from_editor_checked(
        state,
        app.clone(),
        None,
        next,
        None,
        Some(&original),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Explicitly requested, potentially billable text probe through the production
/// forwarding pipeline, pinned to this account/model. No global mode changes.
pub async fn verify_text(
    state: &AppState,
    app: &AppType,
    id: &str,
    model: &str,
) -> Result<Verification, String> {
    use crate::proxy::{
        forwarder::RequestForwarder,
        provider_router::ProviderRouter,
        providers::{codex_chat_history::CodexChatHistoryStore, gemini_shadow::GeminiShadowStore},
        types::{OptimizerConfig, ProxyStatus, RectifierConfig},
    };
    use std::sync::Arc;
    use tokio::sync::RwLock;
    let provider = provider(&state.db, app, id)?;
    if !can_verify_text(app, &provider) {
        return Err("Text verification requires a supported API-key provider".into());
    }
    if !saved_models(app, &provider)
        .iter()
        .any(|(id, _)| id == model)
    {
        return Err("Model is not in this provider's saved catalog".into());
    }
    let fingerprint = revision(&provider);
    let evidence_key = verification_key(app, id, model);
    let previous_evidence = state
        .db
        .get_setting(&evidence_key)
        .map_err(|e| e.to_string())?;
    let protocol = protocol(app, &provider);
    let forwarder = RequestForwarder::new(
        Arc::new(ProviderRouter::new(state.db.clone())),
        30,
        Arc::new(RwLock::new(ProxyStatus::default())),
        Arc::new(RwLock::new(Default::default())),
        Arc::new(GeminiShadowStore::default()),
        Arc::new(CodexChatHistoryStore::default()),
        crate::runtime_hooks::FrontendHooks::default(),
        id.into(),
        uuid::Uuid::new_v4().to_string(),
        false,
        30,
        30,
        RectifierConfig::default(),
        OptimizerConfig::default(),
        0,
    )
    .stack_request(true);
    let (endpoint, body) = if *app == AppType::Claude {
        (
            "/v1/messages",
            json!({"model":model,"max_tokens":128,"stream":false,"messages":[{"role":"user","content":"Reply with OK."}]}),
        )
    } else {
        (
            "/v1/responses",
            json!({"model":model,"max_output_tokens":128,"stream":false,"input":[{"role":"user","content":"Reply with OK."}]}),
        )
    };
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    let result = tokio::time::timeout(std::time::Duration::from_secs(35), async {
        let result = forwarder
            .forward_with_retry(
                app,
                http::Method::POST,
                endpoint,
                &body,
                headers,
                http::Extensions::new(),
                &[provider.clone()],
            )
            .await
            .map_err(|error| {
                format!(
                    "Request failed (status {})",
                    crate::proxy::request_trace::RequestTrace::error_status(&error.error)
                )
            })?;
        let status = result.response.status().as_u16();
        let bytes = result
            .response
            .bytes_with_limit(1024 * 1024)
            .await
            .map_err(|_| "Response could not be read".to_string())?;
        if status >= 400 {
            return Err(format!("Upstream HTTP {status}"));
        }
        let json: Value = serde_json::from_slice(&bytes).map_err(|_| {
            "Not a JSON text response; streaming validation is not covered by this probe"
                .to_string()
        })?;
        if !has_text(&json) {
            return Err("No text output was observed".into());
        }
        Ok(())
    })
    .await;
    let result = result.unwrap_or_else(|_| Err("Text probe timed out".into()));
    let _dataset = crate::dataset::operation_permit().await;
    let current = self::provider(&state.db, app, id).is_ok_and(|p| revision(&p) == fingerprint);
    let verification = Verification { tested_at: chrono::Utc::now().timestamp(), success: result.is_ok(), scope: format!("upstream_text:{endpoint}"), protocol, current,
        detail: result.err().unwrap_or_else(|| "Text response observed; tools, images, thinking and native client behavior were not tested".into()) };
    // A late result after credential edits/restoration must not replace a newer
    // account's evidence. Old evidence remains visibly stale on subsequent reads.
    if current {
        state
            .db
            .set_setting_if_unchanged(
                &evidence_key,
                &json!({"revision":fingerprint,"result":verification}).to_string(),
                previous_evidence.as_deref(),
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(verification)
}

fn has_text(value: &Value) -> bool {
    if value.get("error").is_some_and(|v| !v.is_null()) {
        return false;
    }
    if matches!(
        value["status"].as_str(),
        Some("failed" | "incomplete" | "cancelled")
    ) {
        return false;
    }
    if value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        return true;
    }
    let text_block = |v: &Value| {
        v.get("text")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    };
    value["content"]
        .as_array()
        .is_some_and(|v| v.iter().any(text_block))
        || value["output"].as_array().is_some_and(|v| {
            v.iter().any(|v| {
                v["content"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(text_block))
            })
        })
        || value
            .pointer("/candidates/0/content/parts")
            .and_then(Value::as_array)
            .is_some_and(|v| v.iter().any(text_block))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn legacy_agy_model_survives_an_empty_new_model_field() {
        let db = Database::memory().unwrap();
        let row = Provider::with_id(
            "legacy".into(),
            "Legacy".into(),
            json!({"config":{"model":{"name":null}},"env":{"GEMINI_MODEL":"Legacy model"}}),
            None,
        );
        db.save_provider(&AppType::Agy, &row).unwrap();
        let report = inspect(&db, &AppType::Agy, "legacy").unwrap();
        assert_eq!(report.models[0].model, "Legacy model");
        assert_eq!(report.models[0].protocol, "client_native");
        assert!(report.models[0].verification.is_none());
        assert!(!report.text_verification_available);
    }

    #[test]
    fn official_cards_do_not_advertise_an_api_key_probe() {
        let db = Database::memory().unwrap();
        let mut row = Provider::with_id(
            "official".into(),
            "Official".into(),
            json!({"env":{"ANTHROPIC_MODEL":"model"}}),
            None,
        );
        row.category = Some("official".into());
        db.save_provider(&AppType::Claude, &row).unwrap();
        assert!(
            !inspect(&db, &AppType::Claude, &row.id)
                .unwrap()
                .text_verification_available
        );
    }

    #[test]
    fn capability_profiles_preserve_manual_values_and_reject_stale_previews() {
        if !crate::sync_utils::in_isolated_process("services::model_profiles::tests::capability_profiles_preserve_manual_values_and_reject_stale_previews") { return; }
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_app_config_dir_override(dir.path().to_path_buf());
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let row = |id: &str, context: Option<u64>| {
            Provider::with_id(
                id.into(),
                id.into(),
                json!({"package":"aisdk:@ai-sdk/openai-compatible","settings":{"baseURL":"https://example.test/v1","apiKey":"private-key"},"models":{"same-model":{"limit":context.map(|context| json!({"context":context})).unwrap_or(json!({}))}}}),
                None,
            )
        };
        let a = row("a", Some(42));
        let b = row("b", None);
        state.db.save_provider(&AppType::OpenCode, &a).unwrap();
        state.db.save_provider(&AppType::OpenCode, &b).unwrap();
        let path = dir.path().join("models-dev-catalog-v1.json");
        let remote = json!({"vendor":{"models":{"same-model":{"limit":{"context":128000,"output":8192},"modalities":{"input":["text"]}}}}});
        crate::config::write_json_file(&path, &remote).unwrap();
        let report_a = inspect(&state.db, &AppType::OpenCode, "a").unwrap();
        assert!(report_a.models[0]
            .evidence
            .iter()
            .any(|e| e.source == "saved_configuration" && e.value == 42));
        assert!(report_a.models[0]
            .evidence
            .iter()
            .any(|e| e.source == "models.dev/vendor" && e.value == 128000));
        assert!(!serde_json::to_string(&report_a)
            .unwrap()
            .contains("private-key"));
        apply_suggestions(&state, &AppType::OpenCode, "a", &report_a.revision).unwrap();
        assert_eq!(
            provider(&state.db, &AppType::OpenCode, "a")
                .unwrap()
                .settings_config["models"]["same-model"]["limit"]["context"],
            42
        );
        assert_eq!(
            provider(&state.db, &AppType::OpenCode, "b")
                .unwrap()
                .settings_config,
            b.settings_config
        );
        let report_b = inspect(&state.db, &AppType::OpenCode, "b").unwrap();
        crate::config::write_json_file(
            &path,
            &json!({"other":{"models":{"same-model":{"limit":{"context":64000}}}}}),
        )
        .unwrap();
        assert!(apply_suggestions(&state, &AppType::OpenCode, "b", &report_b.revision).is_err());
        let fresh = inspect(&state.db, &AppType::OpenCode, "b").unwrap();
        apply_suggestions(&state, &AppType::OpenCode, "b", &fresh.revision).unwrap();
        assert_eq!(
            provider(&state.db, &AppType::OpenCode, "b")
                .unwrap()
                .settings_config["models"]["same-model"]["limit"]["context"],
            64000
        );
    }

    #[test]
    fn text_evidence_does_not_accept_errors_empty_or_unfinished_responses() {
        for value in [
            json!({"error":{"message":"no"},"content":[{"text":"not valid"}]}),
            json!({"status":"incomplete","output":[{"content":[{"text":"partial"}]}]}),
            json!({"choices":[{"message":{"tool_calls":[{}]}}]}),
        ] {
            assert!(!has_text(&value));
        }
        assert!(has_text(&json!({"content":[{"type":"text","text":"OK"}]})));
    }

    #[tokio::test]
    async fn text_probe_is_pinned_and_saved_evidence_expires_after_account_edits() {
        use axum::{routing::post, Json, Router};
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = requests.clone();
        let task = tokio::spawn(async move {
            axum::serve(listener, Router::new().route("/v1/messages", post(move |Json(body): Json<Value>| {
                let seen = seen.clone(); async move {
                    seen.lock().unwrap().push(body);
                    Json(json!({"id":"probe","type":"message","role":"assistant","model":"same-model","content":[{"type":"text","text":"OK"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}))
                }
            }))).await.unwrap();
        });
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut row = Provider::with_id(
            "p".into(),
            "Probe".into(),
            json!({"env":{"ANTHROPIC_BASE_URL":format!("http://{address}"),"ANTHROPIC_AUTH_TOKEN":"private-probe-key","ANTHROPIC_MODEL":"same-model"}}),
            None,
        );
        state.db.save_provider(&AppType::Claude, &row).unwrap();
        let result = verify_text(&state, &AppType::Claude, "p", "same-model")
            .await
            .unwrap();
        assert!(result.success, "{}", result.detail);
        assert!(result.current);
        assert_eq!(requests.lock().unwrap().len(), 1);
        assert_eq!(requests.lock().unwrap()[0]["model"], "same-model");
        row.settings_config["env"]["ANTHROPIC_AUTH_TOKEN"] = json!("new-key");
        state.db.save_provider(&AppType::Claude, &row).unwrap();
        let report = inspect(&state.db, &AppType::Claude, "p").unwrap();
        assert!(!report.models[0].verification.as_ref().unwrap().current);
        assert_eq!(
            state
                .db
                .get_usage_summary(None, None, None, None, None)
                .unwrap()
                .total_requests,
            0
        );
        task.abort();
    }
}
