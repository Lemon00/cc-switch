//! Antigravity CLI 原生登录、直连网关与终端配置。

use serde_json::{json, Value};

use crate::agy_config;
use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::LiveFile;
use crate::live::patch::LivePatch;
use crate::live::project::agy::{
    direct_patch, has_routable_catalog, max_output_for_context, AgyProjection, EFFORT_LEVELS,
    WIRE_GENAI, WIRE_OPENAI,
};
use crate::mode::operation::{AppWrite, FileChange, OperationReport};
use crate::mode::state::{op, PendingTarget};
use crate::provider::Provider;

pub fn is_official(provider: &Provider) -> bool {
    // Provider names are user editable and must never silently select OAuth.
    provider.has_official_category()
        || provider
            .meta
            .as_ref()
            .and_then(|meta| meta.partner_promotion_key.as_deref())
            == Some("google-official")
}

fn live_settings(provider: &Provider) -> Result<std::borrow::Cow<'_, Value>, AppError> {
    crate::agy_config::validate_settings(&provider.settings_config)?;
    let mut settings = std::borrow::Cow::Borrowed(&provider.settings_config);
    if is_official(provider) {
        let settings = settings.to_mut();
        // 官方卡的隐藏网关保留在原始行，登录时既不校验也不下发。
        if let Some(object) = settings.as_object_mut() {
            object.remove("gateway");
        }
        if let Some(env) = settings.get_mut("env").and_then(Value::as_object_mut) {
            env.remove("GEMINI_API_KEY");
            env.remove("GOOGLE_GEMINI_BASE_URL");
        } else {
            settings
                .as_object_mut()
                .map(|obj| obj.insert("env".to_string(), json!({})));
        }
    }
    for value in [
        settings.pointer("/env/GEMINI_API_KEY"),
        settings.pointer("/env/GOOGLE_GEMINI_BASE_URL"),
        settings.pointer("/config/model/name"),
        settings.pointer("/env/GEMINI_MODEL"),
    ]
    .into_iter()
    .flatten()
    {
        if !value.is_null() && !value.is_string() {
            return Err(AppError::Config(
                "Antigravity credentials, endpoint and model must be strings".into(),
            ));
        }
        if value
            .as_str()
            .is_some_and(|text| text.chars().any(char::is_control))
        {
            return Err(AppError::Config(
                "Antigravity credentials, endpoint and model must be single-line values".into(),
            ));
        }
    }
    let has_key = settings["env"]["GEMINI_API_KEY"]
        .as_str()
        .is_some_and(|value| !value.trim().is_empty());
    let has_endpoint = settings["env"]["GOOGLE_GEMINI_BASE_URL"]
        .as_str()
        .is_some_and(|value| !value.trim().is_empty());
    if has_endpoint && !has_key {
        return Err(AppError::localized(
            "gemini.validation.missing_api_key",
            "Gemini 配置缺少必需字段: GEMINI_API_KEY",
            "Gemini config missing required field: GEMINI_API_KEY",
        ));
    }
    validate_gateway_options(settings.get("gateway"), has_endpoint)?;
    Ok(settings)
}

/// 在终端里启动这张卡要用的参数；Key 卡会先建好它的私有目录。
pub fn terminal_launch(provider: &Provider) -> Result<agy_config::AgyLaunch, AppError> {
    let settings = live_settings(provider)?;
    agy_config::validate_gateway_launch(is_official(provider))?;
    agy_config::prepare_launch(&provider.id, &settings)
}

/// 会话页的恢复命令如果指向某张 Key 卡的私有目录，返回那张卡和会话 ID，好按「打开终端」
/// 的方式补上 Key 再恢复。认不出（官方登录会话、卡已删除）时返回 `None`，照原命令执行。
pub fn key_resume_target(
    db: &Database,
    command: &str,
) -> Result<Option<(Provider, String)>, AppError> {
    for provider in db.get_all_providers(&AppType::Agy)?.into_values() {
        let dir = agy_config::key_profile_dir(&provider.id);
        let prefix = agy_config::resume_command(Some(&dir), "");
        let Some(id) = command.strip_prefix(&prefix) else {
            continue;
        };
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Ok(Some((provider, id.to_string())));
        }
    }
    Ok(None)
}

/// 启动时调用：撤掉 #8268 测试版装的包装脚本、`env` 文件和 shell PATH 片段，以及它写进
/// 真实 `settings.json` 的 `modelProvider`，让直接敲 `agy` 回到官方登录。模型不动。没有旧
/// 现场时什么都不做。
pub fn migrate_legacy_launcher(db: &Database) -> Result<(), AppError> {
    if agy_config::remove_legacy_launcher()? {
        agy_config::release_model_provider(db)?;
    }
    ensure_login_card(db)
}

fn native_login_card(provider: &Provider) -> bool {
    is_official(provider)
        && provider
            .meta
            .as_ref()
            .and_then(|meta| meta.managed_account_id_for("agy_oauth"))
            .is_none()
        && projection(provider).is_ok()
}

pub(super) fn last_login_card(db: &Database, id: &str) -> Result<bool, AppError> {
    let rows = db.get_provider_rows(&AppType::Agy)?.readable;
    Ok(rows.get(id).is_some_and(native_login_card)
        && rows.values().any(|row| !is_official(row))
        && !rows
            .values()
            .any(|row| row.id != id && native_login_card(row)))
}

pub(super) fn ensure_login_card(db: &Database) -> Result<(), AppError> {
    if let Some(card) = missing_login_card(db, None)? {
        db.save_provider(&AppType::Agy, &card)?;
    }
    Ok(())
}

pub(super) fn missing_login_card(
    db: &Database,
    pending: Option<&Provider>,
) -> Result<Option<Provider>, AppError> {
    let app = AppType::Agy;
    let rows = db.get_provider_rows(&app)?.readable;
    let mut providers = rows
        .values()
        .filter(|row| pending.is_none_or(|next| next.id != row.id))
        .chain(pending);
    if !providers.clone().any(|row| !is_official(row)) || providers.any(native_login_card) {
        return Ok(None);
    }
    let mut id = "agy-official".to_string();
    let mut suffix = 1;
    while pending.is_some_and(|next| next.id == id) || db.provider_exists(&id, &app)? {
        suffix += 1;
        id = format!("agy-official-{suffix}");
    }
    let mut card = Provider::with_id(id, "Google Official".into(), json!({"env":{}}), None);
    card.category = Some("official".into());
    card.icon = Some("gemini".into());
    Ok(Some(card))
}

pub fn validate_gateway_options(
    options: Option<&Value>,
    has_endpoint: bool,
) -> Result<(), AppError> {
    let invalid = |what: &str| {
        AppError::localized(
            "agy.gateway.invalid",
            format!("Antigravity 网关设置无效：{what}"),
            format!("Invalid Antigravity gateway settings: {what}"),
        )
    };
    let Some(options) = options.filter(|value| !value.is_null()) else {
        return Ok(());
    };
    let options = options
        .as_object()
        .ok_or_else(|| invalid("gateway must be an object"))?;
    let single_line = |value: &Value, what: &str| match value {
        Value::Null => Ok(()),
        Value::String(text) if !text.chars().any(char::is_control) => Ok(()),
        _ => Err(invalid(what)),
    };
    for key in ["wireProtocol", "defaultModel", "caCertPath"] {
        if let Some(value) = options.get(key) {
            single_line(value, key)?;
        }
    }
    match options
        .get("wireProtocol")
        .and_then(Value::as_str)
        .map(str::trim)
    {
        None | Some("") | Some(WIRE_GENAI) => {}
        Some(WIRE_OPENAI) if has_endpoint => {}
        Some(WIRE_OPENAI) => return Err(invalid("the OpenAI protocol needs an endpoint URL")),
        Some(_) => return Err(invalid("wireProtocol must be genai or openai")),
    }
    match options.get("models") {
        None | Some(Value::Null) => {}
        Some(Value::Array(models)) => {
            for model in models {
                if !model.is_string() {
                    return Err(invalid("models must be strings"));
                }
                single_line(model, "models")?;
            }
        }
        Some(_) => return Err(invalid("models must be a list")),
    }
    validate_model_options(options.get("modelOptions"))?;
    match options.get("customHeaders") {
        None | Some(Value::Null) => {}
        Some(Value::Object(headers)) => {
            let mut seen = std::collections::HashMap::new();
            for (name, value) in headers {
                let name = name.trim();
                if name.is_empty() {
                    continue;
                }
                let value = value.as_str().ok_or_else(|| invalid("customHeaders"))?;
                let key = http::HeaderName::from_bytes(name.as_bytes())
                    .map_err(|_| invalid(&format!("customHeaders.{name}")))?;
                http::HeaderValue::from_str(value)
                    .map_err(|_| invalid(&format!("customHeaders.{name}")))?;
                let value = value.trim();
                if !value.is_empty() && seen.insert(key, value).is_some_and(|old| old != value) {
                    return Err(invalid(&format!("conflicting customHeaders.{name}")));
                }
            }
        }
        Some(_) => return Err(invalid("customHeaders must be an object")),
    }
    Ok(())
}

/// 行里 `gateway.modelOptions`：模型 ID → agy `models.list[]` 条目上的选项。
fn validate_model_options(value: Option<&Value>) -> Result<(), AppError> {
    let invalid = |model: &str, zh: &str, en: &str| {
        AppError::localized(
            "agy.gateway.model_options",
            format!("Antigravity 模型 {model}：{zh}"),
            format!("Antigravity model {model}: {en}"),
        )
    };
    let Some(all) = value.filter(|value| !value.is_null()) else {
        return Ok(());
    };
    let Some(all) = all.as_object() else {
        return Err(invalid(
            "",
            "模型选项格式不对",
            "model options must be an object",
        ));
    };
    for (model, options) in all {
        let Some(options) = options.as_object() else {
            return Err(invalid(
                model,
                "模型选项格式不对",
                "options must be an object",
            ));
        };
        match options.get("displayName") {
            None | Some(Value::Null) => {}
            Some(Value::String(name)) if !name.chars().any(char::is_control) => {}
            Some(_) => return Err(invalid(model, "显示名无效", "invalid display name")),
        }
        let limit = |key: &str, zh: &str, en: &str| match options.get(key) {
            None | Some(Value::Null) => Ok(None),
            // IPC 和表单用 JavaScript Number；更大的整数不能无损往返。
            Some(value) => match value
                .as_u64()
                .filter(|n| (1..=9_007_199_254_740_991).contains(n))
            {
                Some(value) => Ok(Some(value)),
                None => Err(invalid(model, zh, en)),
            },
        };
        let context = limit(
            "maxTokens",
            "上下文窗口要填不超过 9007199254740991 的正整数",
            "the context window must be a positive integer up to 9007199254740991",
        )?;
        let output = limit(
            "maxOutputTokens",
            "输出上限要填不超过 9007199254740991 的正整数",
            "the output limit must be a positive integer up to 9007199254740991",
        )?;
        if let Some(output) = output {
            match context {
                None => {
                    return Err(invalid(
                        model,
                        "填了输出上限也要填上下文窗口，agy 只收输出上限会报错",
                        "set the context window too; agy fails with an output limit alone",
                    ))
                }
                Some(context) if output > max_output_for_context(context) => {
                    return Err(invalid(
                        model,
                        "上下文窗口至少要是输出上限的 2 倍，否则 agy 每次对话都会报错",
                        "the context window must be at least twice the output limit, or every agy turn fails",
                    ))
                }
                Some(_) => {}
            }
        }
        match options.get("supportsThinking") {
            None | Some(Value::Null) | Some(Value::Bool(_)) => {}
            Some(_) => {
                return Err(invalid(
                    model,
                    "思考强度开关格式不对",
                    "supportsThinking must be a boolean",
                ))
            }
        }
        match options.get("supportsImages") {
            None | Some(Value::Null) | Some(Value::Bool(_)) => {}
            Some(_) => {
                return Err(invalid(
                    model,
                    "图片输入开关格式不对",
                    "supportsImages must be a boolean",
                ))
            }
        }
        // 推理强度变体在路由模式下发布，直连只有 Gemini 4 用得上；当前协议或模型用不到的档位
        // （如 genai 的 max）发布时跳过，
        // 不在这里拦，换协议不会让已存的卡存不进去。
        let levels_ok = match options.get("effortVariants") {
            None | Some(Value::Null) => true,
            Some(Value::Array(levels)) => levels.iter().all(|level| {
                level
                    .as_str()
                    .is_some_and(|level| EFFORT_LEVELS.contains(&level))
            }),
            Some(_) => false,
        };
        let default_ok = match options.get("defaultEffort") {
            None | Some(Value::Null) => true,
            Some(level) => level
                .as_str()
                .is_some_and(|level| EFFORT_LEVELS.contains(&level)),
        };
        if !levels_ok || !default_ok {
            return Err(invalid(
                model,
                "推理强度档位只能是 low、medium、high、xhigh、max",
                "effort variants must be low, medium, high, xhigh or max",
            ));
        }
    }
    Ok(())
}

pub fn projection(provider: &Provider) -> Result<AgyProjection, AppError> {
    Ok(AgyProjection::of(
        live_settings(provider)?.as_ref(),
        is_official(provider),
    ))
}

/// 只用于清理离开的直连卡。旧行的头或模型可能不再通过校验，仍可核对原有 CA。
/// 不读取其他网关字段，也不允许将这份投影作为新卡写入。
pub(crate) fn exclusive_owner(provider: &Provider) -> Option<AgyProjection> {
    let text = |path: &str| {
        let raw = provider.settings_config.pointer(path)?.as_str()?;
        (!raw.chars().any(char::is_control) && !raw.trim().is_empty()).then(|| raw.trim())
    };
    if is_official(provider) {
        return None;
    }
    text("/env/GEMINI_API_KEY")?;
    let path = text("/gateway/caCertPath")?;
    let mut owner = AgyProjection::default();
    owner.exclusive.insert("caCertPath".into(), json!(path));
    Some(owner)
}

/// 接管、保存当前路由和实际转发共用同一校验，转发时无需构造两份模型表。
pub(crate) fn validate_route(provider: &Provider) -> Result<(), AppError> {
    if is_official(provider) {
        return Err(AppError::InvalidInput(
            "Antigravity 的官方登录不能走路由 (An Antigravity official login cannot be routed)"
                .into(),
        ));
    }
    let settings = live_settings(provider)?;
    let present = |path: &str| {
        settings
            .pointer(path)
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
    };
    if !present("/env/GEMINI_API_KEY") {
        return Err(AppError::InvalidInput(format!(
            "「{}」没有 API Key，不能走路由 (\"{}\" has no API key and cannot be routed)",
            provider.name, provider.name
        )));
    }
    if present("/gateway/caCertPath") {
        return Err(AppError::InvalidInput(format!(
            "「{}」用了自定义 CA 证书，只能直连 (\"{}\" uses a custom CA certificate and can only connect directly)", provider.name, provider.name
        )));
    }
    if !has_routable_catalog(&settings) {
        return Err(AppError::InvalidInput("Antigravity 模型 ID 全部与代理保留标记冲突，请更换模型或使用直连 (All configured model IDs conflict with reserved route or effort markers)".into()));
    }
    Ok(())
}

pub fn can_route(provider: &Provider) -> bool {
    validate_route(provider).is_ok()
}

pub fn config_file() -> LiveFile {
    LiveFile::private(agy_config::gateway_config_path())
}

pub fn run(
    db: &Database,
    op: &str,
    patch: Option<&dyn LivePatch>,
    target: PendingTarget,
) -> Result<OperationReport, AppError> {
    let write = AppWrite::begin(db, "agy")?;
    let changes: Vec<_> = patch
        .into_iter()
        .map(|patch| FileChange {
            file: config_file(),
            patch,
        })
        .collect();
    write.run(op, &changes, target)
}

pub fn switch_to(
    db: &Database,
    prev: Option<&Provider>,
    target: &Provider,
) -> Result<OperationReport, AppError> {
    write(db, prev, target, Some(&target.id))
}

pub fn reapply(
    db: &Database,
    prev: Option<&Provider>,
    target: &Provider,
) -> Result<OperationReport, AppError> {
    write(db, prev, target, None)
}

fn write(
    db: &Database,
    prev: Option<&Provider>,
    target: &Provider,
    pointer: Option<&str>,
) -> Result<OperationReport, AppError> {
    let target = projection(target)?;
    let prev = prev.and_then(exclusive_owner);
    let patch = direct_patch(prev.as_ref(), &target);
    let untouched = target.is_login() && !config_file().path.exists();
    run(
        db,
        if pointer.is_some() {
            op::SWITCH
        } else {
            op::APPLY
        },
        (!untouched).then_some(&patch as &dyn LivePatch),
        PendingTarget::pointer(pointer.map(str::to_string)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn provider(name: &str) -> Provider {
        Provider::with_id(
            "test".into(),
            name.into(),
            json!({"env":{"GEMINI_API_KEY":"fixture","GOOGLE_GEMINI_BASE_URL":"https://example.test"},"config":{"model":{"name":"test-model"}}}),
            None,
        )
    }
    #[test]
    fn agy_exclusive_owner_ignores_login_cards_and_invalid_paths() {
        let mut row = provider("test");
        row.settings_config =
            json!({"env":{"GEMINI_API_KEY":"fixture"},"gateway":{"caCertPath":" old.pem "}});
        assert_eq!(
            exclusive_owner(&row).unwrap().exclusive,
            projection(&row).unwrap().exclusive
        );
        row.category = Some("official".into());
        assert!(exclusive_owner(&row).is_none());
        row.category = None;
        for bad in [json!(false), json!(" "), json!("bad\npath"), Value::Null] {
            row.settings_config["gateway"]["caCertPath"] = bad;
            assert!(exclusive_owner(&row).is_none());
        }
        row.settings_config["gateway"]["caCertPath"] = json!("old.pem");
        row.settings_config["env"] = json!({});
        assert!(exclusive_owner(&row).is_none());
    }

    #[test]
    fn agy_only_reserved_models_cannot_fall_back_to_unrestricted_discovery() {
        let mut row = provider("route");
        row.settings_config["gateway"] = json!({"models":["ccs-team--m","m@high","m%40max"]});
        assert!(projection(&row).unwrap().top.contains_key("models"));
        assert!(!can_route(&row));
        row.settings_config["gateway"]["wireProtocol"] = json!("openai");
        assert!(can_route(&row));
    }

    #[test]
    fn agy_gateway_rejects_invalid_and_ambiguous_headers_before_activation() {
        for headers in [
            json!({"Bad Name":"bad"}),
            json!({"X-Test":"x\ny"}),
            json!({"X-Team":"one","x-team":"two"}),
            json!({"x-team":"two","X-Team":"one"}),
        ] {
            let mut row = provider("gateway");
            row.settings_config =
                json!({"env":{"GEMINI_API_KEY":"test"},"gateway":{"customHeaders":headers}});
            assert!(projection(&row).is_err());
            assert!(!can_route(&row));
        }
        assert!(validate_gateway_options(
            Some(&json!({"customHeaders":{"X-Team":" one ","x-team":"one"}})),
            true
        )
        .is_ok());
    }

    #[test]
    fn agy_gateway_limits_survive_a_javascript_round_trip() {
        let valid = |context: u64, output: u64| {
            validate_gateway_options(
                Some(&json!({"modelOptions": {"x": {
                    "maxTokens":context, "maxOutputTokens":output
                }}})),
                true,
            )
            .is_ok()
        };
        assert!(valid(9_007_199_254_740_991, 1));
        assert!(!valid(9_007_199_254_740_992, 1));
        assert!(!valid(u64::MAX, u64::MAX));
    }

    #[test]
    fn agy_route_check_matches_the_validated_projection() {
        let mut row = provider("Relay");
        for gateway in [
            json!({}),
            json!({"caCertPath":" "}),
            json!({"caCertPath":"custom.pem"}),
            json!({"wireProtocol":" openai "}),
            json!({"wireProtocol":"invalid"}),
            json!({"models":[1]}),
            json!({"modelOptions":{"a":{"maxTokens":0}}}),
        ] {
            row.settings_config["gateway"] = gateway;
            assert_eq!(
                can_route(&row),
                projection(&row)
                    .is_ok_and(|p| { !p.is_login() && !p.exclusive.contains_key("caCertPath") })
            );
        }
        row.settings_config = json!({"env":{}});
        assert!(!can_route(&row));
        row.settings_config = json!({"env":{"GEMINI_API_KEY":"k"}});
        assert!(can_route(&row));
        row.category = Some("official".into());
        assert!(!can_route(&row));
    }

    #[test]
    fn agy_provider_names_do_not_override_credentials() {
        let row = provider("Google API key");
        assert!(!is_official(&row));
        assert_eq!(
            live_settings(&row).unwrap()["env"]["GEMINI_API_KEY"],
            "fixture"
        );
        let mut official = row;
        official.category = Some("official".into());
        official.settings_config["gateway"] =
            json!({"customHeaders":{"X-First":"a","x-first":"b","X-Last":"last"}});
        let config = live_settings(&official).unwrap();
        assert!(config.get("gateway").is_none());
        assert_eq!(
            official.settings_config["gateway"]["customHeaders"]["X-Last"],
            "last"
        );
        assert!(config["env"].get("GEMINI_API_KEY").is_none());
        assert!(config["env"].get("GOOGLE_GEMINI_BASE_URL").is_none());
        assert_eq!(config["config"]["model"]["name"], "test-model");
    }
    #[test]
    fn agy_model_only_login_does_not_require_api_key() {
        let mut row = provider("Imported login");
        row.settings_config["env"] = json!({"GEMINI_MODEL":"gemini-3.8-flash-low"});
        assert!(live_settings(&row).is_ok());
    }

    #[test]
    fn agy_endpoint_requires_a_nonempty_key() {
        for key in [Value::Null, json!(""), json!("   ")] {
            let mut row = provider("Relay");
            row.settings_config["env"]["GEMINI_API_KEY"] = key;
            assert!(live_settings(&row).is_err());
        }
    }

    #[test]
    fn agy_key_can_use_the_default_google_endpoint() {
        let mut row = provider("Google API key");
        row.settings_config["env"] = json!({"GEMINI_API_KEY":"fixture"});
        assert!(live_settings(&row).is_ok());
    }

    #[test]
    fn agy_rejects_non_string_credentials_before_writing() {
        let mut row = provider("Relay");
        row.settings_config["env"]["GEMINI_API_KEY"] = json!(123);
        assert!(live_settings(&row).is_err());
    }

    #[test]
    fn agy_invalid_credentials_fail_before_writing() {
        let mut row = provider("Relay");
        row.settings_config["env"]["GEMINI_API_KEY"] = json!("bad\nkey");
        assert!(live_settings(&row).is_err());
    }
}
