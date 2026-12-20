use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::jsonc_document::JsoncDocument;
use crate::provider::OpenCodeConfigFormat;
use crate::settings::get_override_dir;
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const STANDARD_OMO_PLUGIN_PREFIXES: [&str; 2] = ["oh-my-openagent", "oh-my-opencode"];
const SLIM_OMO_PLUGIN_PREFIXES: [&str; 1] = ["oh-my-opencode-slim"];
const PROVIDER_DECLARATION_KEYS: [&str; 11] = [
    "name",
    "package",
    "canonical",
    "env",
    "settings",
    "headers",
    "body",
    "models",
    "npm",
    "options",
    "api",
];
fn opencode_config_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn read_config_contents(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    match std::fs::read(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(AppError::io(path, err)),
    }
}

fn matches_plugin_prefix(plugin_name: &str, prefix: &str) -> bool {
    plugin_name == prefix
        || plugin_name
            .strip_prefix(prefix)
            .map(|suffix| suffix.starts_with('@'))
            .unwrap_or(false)
}

fn matches_any_plugin_prefix(plugin_name: &str, prefixes: &[&str]) -> bool {
    prefixes
        .iter()
        .any(|prefix| matches_plugin_prefix(plugin_name, prefix))
}

fn canonicalize_plugin_name(plugin_name: &str) -> String {
    if let Some(suffix) = plugin_name.strip_prefix("oh-my-opencode") {
        if suffix.is_empty() || suffix.starts_with('@') {
            return format!("oh-my-openagent{suffix}");
        }
    }
    plugin_name.to_string()
}

pub fn get_opencode_dir() -> PathBuf {
    if let Some(override_dir) = get_override_dir(&crate::app_config::AppType::OpenCode) {
        return override_dir;
    }

    crate::config::get_home_dir()
        .join(".config")
        .join("opencode")
}

pub fn get_opencode_config_path() -> Result<PathBuf, AppError> {
    resolve_config_path(&get_opencode_dir())
}

fn resolve_config_path(dir: &Path) -> Result<PathBuf, AppError> {
    for name in ["opencode.jsonc", "opencode.json"] {
        let path = dir.join(name);
        if path.try_exists().map_err(|e| AppError::io(&path, e))? {
            return Ok(path);
        }
    }
    Ok(dir.join("opencode.json"))
}

/// 获取 OpenCode SQLite 数据库路径
/// 优先级: OPENCODE_DB 环境变量 > XDG_DATA_HOME > ~/.local/share/opencode
pub fn get_opencode_db_path() -> PathBuf {
    // 支持 OPENCODE_DB 环境变量覆盖（忽略空字符串）
    if let Ok(custom_path) = std::env::var("OPENCODE_DB") {
        if !custom_path.is_empty() {
            let path = PathBuf::from(&custom_path);
            if path.is_absolute() {
                return path;
            }
            // 相对路径基于数据目录
            return get_opencode_data_dir().join(path);
        }
    }

    get_opencode_data_dir().join("opencode.db")
}

fn get_opencode_data_dir() -> PathBuf {
    // 尊重 XDG_DATA_HOME（按 XDG 规范，空字符串视为未设置）
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            return PathBuf::from(xdg_data).join("opencode");
        }
    }

    // OpenCode 使用 xdg-basedir，不遵守 macOS/Windows 平台约定，
    // 所有平台默认都落在 ~/.local/share/opencode
    crate::config::get_home_dir()
        .join(".local")
        .join("share")
        .join("opencode")
}

struct OpenCodeDocument {
    path: PathBuf,
    previous_contents: Option<Vec<u8>>,
    document: JsoncDocument,
}

fn config_source<'a>(path: &Path, contents: Option<&'a [u8]>) -> Result<&'a str, AppError> {
    match contents {
        Some(contents) => std::str::from_utf8(contents).map_err(|e| {
            AppError::Config(format!(
                "Invalid UTF-8 in OpenCode config {}: {e}",
                path.display()
            ))
        }),
        None => Ok("{\n  \"$schema\": \"https://opencode.ai/config.json\"\n}\n"),
    }
}

fn invalid_config(path: &Path, error: AppError) -> AppError {
    AppError::Config(format!(
        "Invalid OpenCode config {}: {error}",
        path.display()
    ))
}

impl OpenCodeDocument {
    fn load(path: &Path) -> Result<Self, AppError> {
        let previous_contents = read_config_contents(path)?;
        let source = config_source(path, previous_contents.as_deref())?;
        let document = JsoncDocument::parse(source).map_err(|e| invalid_config(path, e))?;
        Ok(Self {
            path: path.to_path_buf(),
            previous_contents,
            document,
        })
    }

    /// Apply one edit to this snapshot; only serialize/publish a changed document.
    fn edit(
        &mut self,
        edit: impl FnOnce(&mut Value) -> Result<(), AppError>,
    ) -> Result<Option<Vec<u8>>, AppError> {
        let mut desired = self.document.value().clone();
        edit(&mut desired)?;
        self.document
            .apply(&desired)?
            .then(|| self.save())
            .transpose()
    }

    // The caller holds opencode_config_lock from path selection through commit.
    // Return the exact validated bytes for guarded rollback; callers must not
    // serialize and validate the same syntax tree again to build an expectation.
    fn save(&self) -> Result<Vec<u8>, AppError> {
        let source = self.document.validated_source()?;
        if read_config_contents(&self.path)? != self.previous_contents {
            return Err(AppError::Config(format!(
                "OpenCode config changed on disk. Please reload and try again: {}",
                self.path.display()
            )));
        }
        if self.previous_contents.as_deref() != Some(source.as_bytes()) {
            atomic_write_private(&self.path, source.as_bytes())?;
        }
        Ok(source.into_bytes())
    }
}

pub fn read_opencode_config_from_path(path: &Path) -> Result<Value, AppError> {
    let contents = read_config_contents(path)?;
    let source = config_source(path, contents.as_deref())?;
    JsoncDocument::parse_value(source).map_err(|e| invalid_config(path, e))
}

pub fn read_opencode_config() -> Result<Value, AppError> {
    read_opencode_config_from_path(&get_opencode_config_path()?)
}

fn edit_config(
    resolve_path: impl FnOnce() -> Result<PathBuf, AppError>,
    edit: impl FnOnce(&mut Value),
) -> Result<bool, AppError> {
    try_edit_config(resolve_path, |config| {
        edit(config);
        Ok(())
    })
}

/// Like `edit_config`, but the edit may reject the change; nothing is written then.
fn try_edit_config(
    resolve_path: impl FnOnce() -> Result<PathBuf, AppError>,
    edit: impl FnOnce(&mut Value) -> Result<(), AppError>,
) -> Result<bool, AppError> {
    let _guard = opencode_config_lock().lock()?;
    let path = resolve_path()?;
    Ok(OpenCodeDocument::load(&path)?.edit(edit)?.is_some())
}

pub fn get_providers() -> Result<Map<String, Value>, AppError> {
    Ok(get_providers_with_format()?
        .into_iter()
        .map(|(id, (value, _))| (id, value))
        .collect())
}

/// Read legacy V1 and native V2 declarations while preserving the source format.
/// A valid V2 declaration shadows a V1 declaration with the same ID.
pub fn get_providers_with_format(
) -> Result<IndexMap<String, (Value, OpenCodeConfigFormat)>, AppError> {
    let config = read_opencode_config()?;
    let mut providers: IndexMap<_, _> = config
        .get("provider")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|rows| rows.iter())
        .map(|(id, value)| (id.clone(), (value.clone(), OpenCodeConfigFormat::V1)))
        .collect();

    if let Some(native) = config.get("providers").and_then(Value::as_object) {
        for (id, value) in native {
            if is_native_provider(value) {
                providers.insert(id.clone(), (value.clone(), OpenCodeConfigFormat::V2));
            } else if !providers.contains_key(id) {
                let field = native_provider_problem(value).unwrap_or_default();
                log::warn!(
                    "Invalid native OpenCode provider '{id}' at {}, leaving its source untouched",
                    if field.is_empty() { "<root>" } else { &field }
                );
            }
        }
    }
    Ok(providers)
}

/// Read only OpenCode's native V2 `providers` declarations.
pub fn get_native_providers() -> Result<IndexMap<String, Value>, AppError> {
    let config = read_opencode_config()?;
    let native = config.get("providers").and_then(Value::as_object);
    let mut providers = IndexMap::new();
    if let Some(native) = native {
        for (id, value) in native {
            match native_provider_problem(value) {
                None => {
                    providers.insert(id.clone(), value.clone());
                }
                Some(path) => {
                    let field = if path.is_empty() { "<root>" } else { &path };
                    log::warn!(
                    "Invalid native OpenCode provider '{id}' at {field}, leaving its source untouched"
                );
                }
            }
        }
    }
    Ok(providers)
}

/// Model IDs exposed by a native V2 OpenCode provider. OpenCode sends `modelID`
/// upstream while the provider's map key is only a local alias.
pub fn published_model_ids(settings: &Value) -> Vec<String> {
    published_model_declarations(settings)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

/// Model IDs exposed by a native V2 provider together with their complete
/// declarations, so proxy catalog projection can retain per-model behavior.
pub fn published_model_declarations(settings: &Value) -> Vec<(String, Value)> {
    let Some(models) = settings.get("models").and_then(Value::as_object) else {
        return Vec::new();
    };
    models
        .iter()
        .filter(|(_, model)| {
            model.is_object() && model.get("disabled").and_then(Value::as_bool) != Some(true)
        })
        .filter_map(|(alias, model)| {
            let id = match model.get("modelID") {
                Some(value) => value.as_str()?,
                None => alias.as_str(),
            }
            .trim();
            (!id.is_empty()).then(|| (id.to_string(), model.clone()))
        })
        .collect()
}

/// Validate known native fields before accepting a provider declaration. Keep the
/// original JSON (including unknown extensions) rather than projecting it into
/// a partial type. Constraints follow OpenCode v2.6.3:
/// packages/schema/src/config/provider.ts, model.ts and provider.ts.
pub fn is_native_provider(value: &Value) -> bool {
    native_provider_problem(value).is_none()
}

/// The dotted path of the first known field that does not match the native
/// schema; an empty path means the declaration is not an object. Like OpenCode,
/// which decodes with `onExcessProperty: "ignore"`, preserves unknown extensions.
pub fn native_provider_problem(value: &Value) -> Option<String> {
    let Some(obj) = value.as_object() else {
        return Some(String::new());
    };
    if let Some(key) = first_invalid_field(
        obj,
        &[
            ("name", Value::is_string),
            ("package", Value::is_string),
            ("canonical", Value::is_string),
            ("env", native_string_array),
            ("settings", native_provider_settings),
            ("headers", native_headers),
            ("body", Value::is_object),
        ],
    ) {
        return Some(key.to_string());
    }
    match obj.get("models") {
        None => None,
        Some(Value::Object(models)) => models.iter().find_map(|(id, model)| {
            native_model_problem(model).map(|key| match key {
                "" => format!("models.{id}"),
                key => format!("models.{id}.{key}"),
            })
        }),
        Some(_) => Some("models".to_string()),
    }
}

type NativeFieldCheck<'a> = (&'a str, fn(&Value) -> bool);

/// Optional means absent, not null. Unknown keys remain untouched at every level.
fn first_invalid_field<'a>(
    obj: &Map<String, Value>,
    fields: &[NativeFieldCheck<'a>],
) -> Option<&'a str> {
    fields
        .iter()
        .find(|(key, check)| obj.get(*key).is_some_and(|value| !check(value)))
        .map(|(key, _)| *key)
}

fn native_fields_valid(value: &Value, fields: &[NativeFieldCheck<'_>]) -> bool {
    value
        .as_object()
        .is_some_and(|obj| first_invalid_field(obj, fields).is_none())
}

fn native_string_array(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|values| values.iter().all(Value::is_string))
}

fn native_finite(value: &Value) -> bool {
    value.as_f64().is_some_and(f64::is_finite)
}

fn native_integer(value: &Value) -> bool {
    // Effect Schema.Int uses JavaScript's safe integer range, including 1.0.
    value
        .as_f64()
        .is_some_and(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0)
}

fn native_compaction(value: &Value) -> bool {
    value.as_object().is_some_and(|obj| {
        matches!(
            obj.get("type").and_then(Value::as_str),
            Some("summary" | "native")
        )
    })
}

fn native_provider_settings(value: &Value) -> bool {
    native_fields_valid(
        value,
        &[
            ("timeout", |v| v == &Value::Bool(false) || native_finite(v)),
            ("chunkTimeout", native_finite),
            ("compaction", native_compaction),
            ("transport", |v| {
                matches!(v.as_str(), Some("http" | "websocket"))
            }),
        ],
    )
}

fn native_headers(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|headers| headers.values().all(Value::is_string))
}

// Model/variant settings only constrain compaction; timeout and transport here
// are package-specific extensions, unlike provider settings.
fn native_model_settings(value: &Value) -> bool {
    native_fields_valid(value, &[("compaction", native_compaction)])
}

fn native_model_overlays(value: &Value) -> bool {
    native_fields_valid(
        value,
        &[
            ("settings", native_model_settings),
            ("headers", native_headers),
            ("body", Value::is_object),
        ],
    )
}

/// The first invalid field of a model; an empty name means it is not an object.
fn native_model_problem(value: &Value) -> Option<&'static str> {
    let Some(obj) = value.as_object() else {
        return Some("");
    };
    first_invalid_field(
        obj,
        &[
            ("modelID", Value::is_string),
            ("family", Value::is_string),
            ("name", Value::is_string),
            ("package", Value::is_string),
            ("disabled", Value::is_boolean),
            ("settings", native_model_settings),
            ("headers", native_headers),
            ("body", Value::is_object),
            ("compatibility", native_compatibility),
            ("capabilities", native_capabilities),
            ("variants", |v| {
                v.as_array().is_some_and(|variants| {
                    variants.iter().all(|variant| {
                        variant.get("id").is_some_and(Value::is_string)
                            && native_model_overlays(variant)
                    })
                })
            }),
            ("cost", |v| match v.as_array() {
                Some(costs) => costs.iter().all(native_cost),
                None => native_cost(v),
            }),
            ("limit", |v| {
                native_fields_valid(
                    v,
                    &[
                        ("context", native_integer),
                        ("input", native_integer),
                        ("output", native_integer),
                    ],
                )
            }),
        ],
    )
}

fn native_capabilities(value: &Value) -> bool {
    native_fields_valid(
        value,
        &[
            ("tools", Value::is_boolean),
            ("input", native_string_array),
            ("output", native_string_array),
            ("temperature", Value::is_boolean),
            ("freeform", native_string_array),
            ("reasoning", native_reasoning_capability),
        ],
    )
}

fn native_reasoning_capability(value: &Value) -> bool {
    if value == &Value::Bool(false) {
        return true;
    }
    native_fields_valid(
        value,
        &[
            ("supported", Value::is_boolean),
            ("toggle", Value::is_boolean),
            ("effort", native_string_array),
            ("budget", |budget| {
                native_fields_valid(budget, &[("min", native_integer), ("max", native_integer)])
            }),
        ],
    ) && value.get("supported").is_some_and(Value::is_boolean)
}

fn native_compatibility(value: &Value) -> bool {
    native_fields_valid(
        value,
        &[
            ("reasoningField", Value::is_string),
            ("requireReasoning", Value::is_boolean),
            ("maxTokensField", |v| {
                matches!(v.as_str(), Some("max_completion_tokens" | "max_tokens"))
            }),
            ("requireFinishReason", Value::is_boolean),
            ("requireAssistantAfterTool", Value::is_boolean),
            ("supportsPromptCacheKey", Value::is_boolean),
        ],
    )
}

fn native_cost(value: &Value) -> bool {
    value.get("input").is_some_and(native_finite)
        && value.get("output").is_some_and(native_finite)
        && native_fields_valid(
            value,
            &[
                ("tier", |v| {
                    v.as_object().is_some_and(|obj| {
                        obj.get("type").and_then(Value::as_str) == Some("context")
                            && obj.get("size").is_some_and(native_integer)
                    })
                }),
                ("cache", |v| {
                    native_fields_valid(v, &[("read", native_finite), ("write", native_finite)])
                }),
            ],
        )
}

const V1_ONLY_KEYS: [&str; 3] = ["npm", "options", "api"];
const V2_ONLY_KEYS: [&str; 5] = ["package", "settings", "headers", "body", "canonical"];

pub fn provider_format(
    value: &Value,
    source: Option<OpenCodeConfigFormat>,
) -> OpenCodeConfigFormat {
    let has = |keys: &[&str]| keys.iter().any(|key| value.get(*key).is_some());
    match (has(&V1_ONLY_KEYS), has(&V2_ONLY_KEYS)) {
        (true, false) => OpenCodeConfigFormat::V1,
        (false, true) => OpenCodeConfigFormat::V2,
        _ => source.unwrap_or(OpenCodeConfigFormat::V2),
    }
}

/// Settings are normally a declaration but may hold a complete OpenCode config.
pub fn provider_fragment<'a>(
    id: &str,
    settings: &'a Value,
    source: Option<OpenCodeConfigFormat>,
) -> Result<(&'a Value, OpenCodeConfigFormat), AppError> {
    let Some(obj) = settings.as_object().filter(|obj| {
        !PROVIDER_DECLARATION_KEYS
            .iter()
            .any(|key| obj.contains_key(*key))
            && ["provider", "providers"]
                .iter()
                .any(|key| obj.contains_key(*key))
    }) else {
        return Ok((settings, provider_format(settings, source)));
    };
    log::warn!(
        "OpenCode provider '{id}' has full config structure in settings_config, attempting to extract fragment"
    );
    let native = obj.get("providers").and_then(|providers| providers.get(id));
    let legacy = obj.get("provider").and_then(|providers| providers.get(id));
    match (native, legacy) {
        (Some(native), _) if is_native_provider(native) => Ok((native, OpenCodeConfigFormat::V2)),
        (Some(native), Some(legacy)) if !is_native_provider(native) => {
            Ok((legacy, OpenCodeConfigFormat::V1))
        }
        (Some(native), None) => Ok((native, OpenCodeConfigFormat::V2)),
        (None, Some(legacy)) => Ok((legacy, OpenCodeConfigFormat::V1)),
        _ => Err(AppError::localized(
            "provider.opencode.fragment_missing",
            format!("OpenCode 配置中没有供应商「{id}」"),
            format!("OpenCode config does not contain provider '{id}'"),
        )),
    }
}

pub fn validate_legacy_provider(id: &str, value: &Value) -> Result<(), AppError> {
    let Some(obj) = value.as_object() else {
        return Err(AppError::localized(
            "provider.opencode.legacy_not_object",
            format!("OpenCode V1 供应商「{id}」必须是 JSON 对象"),
            format!("Legacy OpenCode provider '{id}' must be a JSON object"),
        ));
    };
    let invalid = obj.iter().find_map(|(key, value)| match key.as_str() {
        "npm" | "api" | "name" if !value.is_string() => Some(key),
        "options" | "models" if !value.is_object() => Some(key),
        _ => None,
    });
    if let Some(field) = invalid {
        return Err(AppError::localized(
            "provider.opencode.legacy_invalid_field",
            format!("OpenCode V1 供应商「{id}」的字段 {field} 类型不正确"),
            format!("Legacy OpenCode provider '{id}' has an invalid field: {field}"),
        ));
    }
    Ok(())
}

/// OpenCode V2 resolves AI SDK packages through the `aisdk:` loader.
pub fn normalize_native_provider_packages(value: &mut Value) {
    fn normalize(value: &mut Value) {
        if let Some(package) = value.as_str().map(str::to_owned) {
            if package.starts_with("@ai-sdk/") {
                *value = Value::String(format!("aisdk:{package}"));
            }
        }
    }

    if let Some(provider) = value.as_object_mut() {
        if let Some(package) = provider.get_mut("package") {
            normalize(package);
        }
        if let Some(models) = provider.get_mut("models").and_then(Value::as_object_mut) {
            for model in models.values_mut().filter_map(Value::as_object_mut) {
                if let Some(package) = model.get_mut("package") {
                    normalize(package);
                }
            }
        }
    }
}

/// Reject a native declaration OpenCode would skip, naming the offending field.
pub fn validate_native_provider(id: &str, value: &Value) -> Result<(), AppError> {
    match native_provider_problem(value) {
        None => Ok(()),
        Some(path) if path.is_empty() => Err(AppError::localized(
            "provider.opencode.native_not_object",
            format!("OpenCode 原生供应商「{id}」必须是 JSON 对象"),
            format!("Native OpenCode provider '{id}' must be a JSON object"),
        )),
        Some(path) => Err(AppError::localized(
            "provider.opencode.native_invalid_field",
            format!("OpenCode 原生供应商「{id}」的字段 {path} 不符合 OpenCode V2 配置格式"),
            format!("Native OpenCode provider '{id}' has an invalid field: {path}"),
        )),
    }
}

pub fn set_provider(id: &str, config: Value) -> Result<(), AppError> {
    let format = provider_format(&config, None);
    set_provider_with_format(id, config, format)
}

pub fn set_provider_with_format(
    id: &str,
    mut config: Value,
    format: OpenCodeConfigFormat,
) -> Result<(), AppError> {
    if format == OpenCodeConfigFormat::V2 {
        normalize_native_provider_packages(&mut config);
    }
    match format {
        OpenCodeConfigFormat::V1 => validate_legacy_provider(id, &config)?,
        OpenCodeConfigFormat::V2 => validate_native_provider(id, &config)?,
    }
    // Explicit blank display names fall back to the model ID. Leave missing/
    // non-string names and unrelated fields untouched.
    if let Some(models) = config.get_mut("models").and_then(Value::as_object_mut) {
        for (model_id, model) in models {
            if let Some(name) = model.get_mut("name") {
                if name.as_str().is_some_and(|name| name.trim().is_empty()) {
                    *name = Value::String(model_id.clone());
                }
            }
        }
    }

    try_edit_config(get_opencode_config_path, |full_config| {
        // Treat a present non-object section as an error rather than silently
        // replacing user configuration and reporting a successful save.
        let key = match format {
            OpenCodeConfigFormat::V1 => {
                if full_config
                    .get("providers")
                    .and_then(|providers| providers.get(id))
                    .is_some_and(is_native_provider)
                {
                    return Err(AppError::localized(
                        "provider.opencode.native_shadows_legacy",
                        format!("OpenCode 配置中已有原生 V2 格式的供应商「{id}」，请重新导入供应商后再编辑"),
                        format!("OpenCode provider '{id}' has a native V2 declaration. Reload providers before editing it."),
                    ));
                }
                "provider"
            }
            OpenCodeConfigFormat::V2 => "providers",
        };
        match full_config.get(key) {
            Some(Value::Object(_)) => {}
            Some(_) => {
                return Err(AppError::localized(
                    "provider.opencode.providers_not_object",
                    format!("OpenCode 配置中的 {key} 必须是 JSON 对象"),
                    format!("OpenCode {key} must be an object"),
                ));
            }
            None => full_config[key] = json!({}),
        }
        full_config[key][id] = config;
        Ok(())
    })
    .map(|_| ())
}

pub fn remove_provider(id: &str) -> Result<(), AppError> {
    edit_config(get_opencode_config_path, |config| {
        let removed_legacy = config
            .get_mut("provider")
            .and_then(Value::as_object_mut)
            .is_some_and(|providers| providers.remove(id).is_some());
        if let Some(providers) = config.get_mut("providers").and_then(Value::as_object_mut) {
            if !removed_legacy || providers.get(id).is_some_and(is_native_provider) {
                providers.remove(id);
            }
        }
    })
    .map(|_| ())
}

/// Top-level `model` (`"<provider>/<model>"`): the model OpenCode starts with.
pub fn get_default_model() -> Result<Option<String>, AppError> {
    Ok(read_opencode_config()?
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// Only rewrites the top-level `model`; `small_model` and everything else stay as is.
pub fn set_default_model(model: &str) -> Result<(), AppError> {
    let model = model.trim();
    let (provider_id, model_id) = model.split_once('/').ok_or_else(|| {
        AppError::InvalidInput(format!(
            "OpenCode model must be \"<provider>/<model>\": {model}"
        ))
    })?;
    if provider_id.is_empty() || model_id.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "OpenCode model must be \"<provider>/<model>\": {model}"
        )));
    }

    try_edit_config(get_opencode_config_path, |config| {
        // Validate the selected ID on the same locked JSONC snapshot we edit.
        let provider = config
            .get("providers")
            .and_then(|rows| rows.get(provider_id))
            .filter(|row| is_native_provider(row))
            .or_else(|| {
                config
                    .get("provider")
                    .and_then(|rows| rows.get(provider_id))
            })
            .ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "OpenCode provider \"{provider_id}\" is not in opencode.json"
                ))
            })?;
        if let Some(models) = provider.get("models").and_then(Value::as_object) {
            if !models
                .get(model_id)
                .is_some_and(|model| model.get("disabled").and_then(Value::as_bool) != Some(true))
            {
                return Err(AppError::InvalidInput(format!(
                    "OpenCode model \"{model_id}\" is not declared under provider \"{provider_id}\""
                )));
            }
        }
        config["model"] = json!(model);
        Ok(())
    })
    .map(|_| ())
}

// OpenCode v2.0.12: packages/schema/src/config/mcp.ts and src/mcp.ts.
// A legacy server may itself be named "servers" or "timeout". Its connection
// fields distinguish it from the native container; never migrate unrelated rows.
fn is_legacy_mcp_entry(value: &Value) -> bool {
    value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| matches!(kind, "local" | "remote"))
        || value
            .get("command")
            .is_some_and(|value| value.is_array() || value.is_string())
        || value.get("url").is_some_and(Value::is_string)
        || value.get("enabled").is_some_and(Value::is_boolean)
}

fn native_mcp_layout(config: &Value) -> bool {
    let mcp = config.get("mcp");
    if mcp
        .and_then(|mcp| mcp.get("servers"))
        .is_some_and(|servers| !is_legacy_mcp_entry(servers))
    {
        return true;
    }
    if mcp
        .and_then(|mcp| mcp.get("timeout"))
        .is_some_and(|timeout| !is_legacy_mcp_entry(timeout))
    {
        return true;
    }
    config.get("providers").is_some_and(Value::is_object)
        && mcp.is_none_or(|mcp| mcp.as_object().is_some_and(Map::is_empty))
}

fn mcp_object<'a>(value: &'a Value, field: &str) -> Result<&'a Map<String, Value>, AppError> {
    value.as_object().ok_or_else(|| {
        AppError::Config(format!(
            "OpenCode {field} must be an object; the original configuration was preserved"
        ))
    })
}

const MCP_OAUTH_FIELDS: [(&str, &str); 5] = [
    ("clientId", "client_id"),
    ("clientSecret", "client_secret"),
    ("callbackPort", "callback_port"),
    ("redirectUri", "redirect_uri"),
    ("authServerMetadataUrl", "auth_server_metadata_url"),
];

/// Keep the shared MCP adapter on one representation, while retaining V2-only
/// timeout/protocol/codemode fields for a round trip back to the native file.
fn normalize_mcp_entry(mut value: Value, native: bool) -> Value {
    let Some(obj) = value.as_object_mut() else {
        return value;
    };
    let (from, to) = if native {
        ("enabled", "disabled")
    } else {
        ("disabled", "enabled")
    };
    if let Some(Value::Bool(flag)) = obj.remove(from) {
        obj.insert(to.into(), Value::Bool(!flag));
    }
    if native {
        if let Some(timeout) = obj.get_mut("timeout") {
            if timeout.is_number() {
                *timeout = json!({"catalog": timeout.clone(), "execution": timeout.clone()});
            }
        }
    }
    if let Some(oauth) = obj.get_mut("oauth").and_then(Value::as_object_mut) {
        for (legacy, current) in MCP_OAUTH_FIELDS {
            let (from, to) = if native {
                (legacy, current)
            } else {
                (current, legacy)
            };
            if let Some(value) = oauth.remove(from) {
                oauth.insert(to.into(), value);
            }
        }
    }
    value
}

pub fn get_mcp_servers() -> Result<Map<String, Value>, AppError> {
    let config = read_opencode_config()?;
    let Some(mcp) = config.get("mcp") else {
        return Ok(Map::new());
    };
    let mcp = mcp_object(mcp, "mcp")?;
    if native_mcp_layout(&config) {
        let Some(servers) = mcp.get("servers") else {
            return Ok(Map::new());
        };
        Ok(mcp_object(servers, "mcp.servers")?
            .iter()
            .map(|(id, server)| (id.clone(), normalize_mcp_entry(server.clone(), false)))
            .collect())
    } else {
        Ok(mcp.clone())
    }
}

pub fn set_mcp_server(id: &str, config: Value) -> Result<(), AppError> {
    try_edit_config(get_opencode_config_path, |full_config| {
        let native = native_mcp_layout(full_config);
        if full_config.get("mcp").is_none() {
            full_config["mcp"] = json!({});
        }
        mcp_object(&full_config["mcp"], "mcp")?;
        if native {
            if full_config["mcp"].get("servers").is_none() {
                full_config["mcp"]["servers"] = json!({});
            }
            mcp_object(&full_config["mcp"]["servers"], "mcp.servers")?;
            full_config["mcp"]["servers"][id] = normalize_mcp_entry(config, true);
        } else {
            full_config["mcp"][id] = config;
        }
        Ok(())
    })
    .map(|_| ())
}

pub fn remove_mcp_server(id: &str) -> Result<(), AppError> {
    try_edit_config(get_opencode_config_path, |config| {
        let native = native_mcp_layout(config);
        let Some(mcp) = config.get_mut("mcp") else {
            return Ok(());
        };
        mcp_object(mcp, "mcp")?;
        let servers = if native {
            let Some(servers) = mcp.get_mut("servers") else {
                return Ok(());
            };
            mcp_object(servers, "mcp.servers")?;
            servers
        } else {
            mcp
        };
        servers
            .as_object_mut()
            .expect("validated MCP object")
            .remove(id);
        Ok(())
    })
    .map(|_| ())
}

pub fn add_plugin(plugin_name: &str) -> Result<(), AppError> {
    try_edit_config(get_opencode_config_path, |config| {
        insert_plugin(config, plugin_name)
    })
    .map(|_| ())
}

// A missing section can be initialized. An unknown existing shape is user data:
// neither replace it on add nor report a successful removal to the DB callback.
fn plugin_array(config: &mut Value) -> Result<Option<&mut Vec<Value>>, AppError> {
    config
        .get_mut("plugin")
        .map(|value| {
            value.as_array_mut().ok_or_else(|| {
                AppError::localized(
                    "opencode.plugin.not_array",
                    "OpenCode 配置中的 plugin 必须是数组，未修改配置",
                    "OpenCode plugin must be an array; configuration was not changed",
                )
            })
        })
        .transpose()
}

fn insert_plugin(config: &mut Value, plugin_name: &str) -> Result<(), AppError> {
    let normalized = canonicalize_plugin_name(plugin_name);
    let target_is_omo = matches_any_plugin_prefix(&normalized, &STANDARD_OMO_PLUGIN_PREFIXES)
        || matches_any_plugin_prefix(&normalized, &SLIM_OMO_PLUGIN_PREFIXES);
    if let Some(plugins) = plugin_array(config)? {
        let mut found = false;
        plugins.retain(|value| {
            let Some(name) = value.as_str() else {
                return true;
            };
            if name == normalized {
                let keep = !found;
                found = true;
                return keep;
            }
            // Standard OMO and OMO Slim remain mutually exclusive.
            !(target_is_omo
                && (matches_any_plugin_prefix(name, &STANDARD_OMO_PLUGIN_PREFIXES)
                    || matches_any_plugin_prefix(name, &SLIM_OMO_PLUGIN_PREFIXES)))
        });
        if !found {
            plugins.push(Value::String(normalized));
        }
    } else {
        config["plugin"] = json!([normalized]);
    }
    Ok(())
}

pub fn remove_plugins_by_prefixes(prefixes: &[&str]) -> Result<bool, AppError> {
    remove_plugins_by_prefixes_with_commit(prefixes, || Ok(()))
}

pub(crate) fn remove_plugins_by_prefixes_with_commit(
    prefixes: &[&str],
    commit: impl FnOnce() -> Result<(), AppError>,
) -> Result<bool, AppError> {
    edit_plugins_with_commit(|config| remove_plugins(config, prefixes), commit)
}

pub(crate) fn add_plugin_with_commit(
    plugin_name: &str,
    commit: impl FnOnce() -> Result<(), AppError>,
) -> Result<bool, AppError> {
    edit_plugins_with_commit(|config| insert_plugin(config, plugin_name), commit)
}

fn edit_plugins_with_commit(
    edit: impl FnOnce(&mut Value) -> Result<(), AppError>,
    commit: impl FnOnce() -> Result<(), AppError>,
) -> Result<bool, AppError> {
    let _guard = opencode_config_lock().lock()?;
    let path = get_opencode_config_path()?;
    let mut document = OpenCodeDocument::load(&path)?;
    let written = document.edit(edit)?;
    let changed = written.is_some();
    if let Err(error) = commit() {
        if let Some(expected) = written {
            let rollback = (|| -> Result<(), AppError> {
                if read_config_contents(&path)?.as_deref() != Some(expected.as_slice()) {
                    return Err(AppError::Conflict(format!(
                        "OpenCode config changed; refusing rollback: {}",
                        path.display()
                    )));
                }
                match document.previous_contents {
                    Some(contents) => atomic_write_private(&path, &contents),
                    None => std::fs::remove_file(&path).map_err(|error| AppError::io(&path, error)),
                }
            })();
            if let Err(rollback_error) = rollback {
                return Err(AppError::Config(format!(
                    "{error}; rollback failed: {rollback_error}"
                )));
            }
        }
        return Err(error);
    }
    Ok(changed)
}

fn remove_plugins(config: &mut Value, prefixes: &[&str]) -> Result<(), AppError> {
    if let Some(plugins) = plugin_array(config)? {
        let previous_len = plugins.len();
        plugins.retain(|value| {
            value
                .as_str()
                .is_none_or(|name| !matches_any_plugin_prefix(name, prefixes))
        });
        if plugins.len() != previous_len && plugins.is_empty() {
            config
                .as_object_mut()
                .expect("validated object root")
                .remove("plugin");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestHomeGuard(Option<std::ffi::OsString>, crate::settings::AppSettings);
    impl TestHomeGuard {
        fn set(home: &std::path::Path) -> Self {
            let previous_env = std::env::var_os("CC_SWITCH_TEST_HOME");
            std::env::set_var("CC_SWITCH_TEST_HOME", home);
            let guard = Self(previous_env, crate::settings::get_settings());
            crate::settings::update_settings(Default::default()).unwrap();
            // A cached directory override must never redirect test writes outside the fixture.
            assert_eq!(get_opencode_dir(), home.join(".config").join("opencode"));
            guard
        }
    }
    impl Drop for TestHomeGuard {
        fn drop(&mut self) {
            crate::settings::update_settings(self.1.clone()).unwrap();
            match self.0.take() {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
        }
    }

    fn write_config(home: &std::path::Path, content: &str) {
        let dir = home.join(".config").join("opencode");
        std::fs::create_dir_all(&dir).expect("create config dir");
        std::fs::write(dir.join("opencode.json"), content).expect("write config");
    }

    #[test]
    #[serial_test::serial]
    fn native_provider_write_and_remove_preserve_other_declarations() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let original = json!({
            "model": "shared/model",
            "otherConfig": {"shared": {"enabled": true}},
            "providers": {"shared": {}, "builtin": {"body": {"metadata": {"keep": true}}}},
            "mcp": {"servers": {"example": {"type": "remote", "url": "https://mcp.example"}}},
            "plugins": [{"package": "example", "options": {"keep": true}}]
        });
        write_config(temp.path(), &original.to_string());
        let native = json!({"models": {"model": {"variants": [
            {"id": "low", "settings": {"reasoningEffort": "low"}},
            {"id": "high", "body": {"reasoning": {"effort": "high"}}}
        ]}}});
        set_provider("shared", native.clone()).unwrap();
        let mut expected = original;
        expected["providers"]["shared"] = native;
        assert_eq!(read_opencode_config().unwrap(), expected);

        let before = std::fs::read(get_opencode_config_path().unwrap()).unwrap();
        assert!(set_provider("shared", json!({"settings": []})).is_err());
        assert_eq!(
            std::fs::read(get_opencode_config_path().unwrap()).unwrap(),
            before
        );

        remove_provider("shared").unwrap();
        expected["providers"]
            .as_object_mut()
            .unwrap()
            .remove("shared");
        assert_eq!(read_opencode_config().unwrap(), expected);
        assert!(!get_providers().unwrap().contains_key("shared"));
    }

    #[test]
    #[serial_test::serial]
    fn legacy_v1_providers_remain_importable_editable_and_removable() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let original = json!({
            "model": "legacy/model",
            "provider": {
                "legacy": {
                    "npm": "@ai-sdk/openai-compatible",
                    "options": {"baseURL": "https://legacy.example/v1", "apiKey": "old"},
                    "models": {"model": {"name": "Legacy model"}}
                }
            },
            "providers": {"native": {"package": "@opencode/ai/providers/openai-compatible"}}
        });
        write_config(temp.path(), &original.to_string());

        let imported = get_providers_with_format().unwrap();
        assert_eq!(imported["legacy"].1, OpenCodeConfigFormat::V1);
        assert_eq!(imported["legacy"].0, original["provider"]["legacy"]);

        let mut edited = imported["legacy"].0.clone();
        edited["options"]["apiKey"] = json!("new");
        set_provider_with_format("legacy", edited.clone(), OpenCodeConfigFormat::V1).unwrap();
        let saved = read_opencode_config().unwrap();
        assert_eq!(saved["provider"]["legacy"], edited);
        assert!(saved["providers"]["legacy"].is_null());
        assert!(saved["providers"]["native"].is_object());

        remove_provider("legacy").unwrap();
        let saved = read_opencode_config().unwrap();
        assert!(saved["provider"]["legacy"].is_null());
        assert!(saved["providers"]["native"].is_object());
    }

    #[test]
    fn native_package_normalization_covers_provider_and_model_packages() {
        let mut provider = json!({
            "package": "@ai-sdk/openai-compatible",
            "models": {
                "one": {"package": "@ai-sdk/anthropic"},
                "two": {"name": "No package override"}
            }
        });
        normalize_native_provider_packages(&mut provider);
        assert_eq!(provider["package"], "aisdk:@ai-sdk/openai-compatible");
        assert_eq!(
            provider["models"]["one"]["package"],
            "aisdk:@ai-sdk/anthropic"
        );
        assert!(provider["models"]["two"].get("package").is_none());
    }

    #[test]
    #[serial_test::serial]
    fn native_nested_fields_and_unknown_extensions_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let native = json!({
            "name": "Native", "package": "@opencode/ai/providers/openai", "canonical": "openai",
            "env": ["TEST_API_KEY"], "extension": [null, {"keep": true}],
            "settings": {"timeout": false, "chunkTimeout": 1.5, "transport": "websocket",
                "compaction": {"type": "native", "extension": true}, "custom": {"keep": null}},
            "headers": {"X-Tenant": "example"}, "body": {"metadata": {"keep": true}},
            "models": {"m": {
                "modelID": "upstream", "family": "gpt", "name": "Model", "package": "custom",
                "disabled": false, "extension": {"keep": [1, 2]},
                "settings": {"compaction": {"type": "summary"}, "timeout": "package-specific"},
                "headers": {"X-Model": "example"}, "body": {"custom": [null]},
                "limit": {"context": 1000.0, "input": -1, "output": 0, "extension": true},
                "capabilities": {"tools": false, "input": ["text", "custom"], "output": [], "extension": []},
                "compatibility": {"reasoningField": "custom", "requireReasoning": true,
                    "maxTokensField": "max_tokens", "requireFinishReason": false,
                    "requireAssistantAfterTool": true, "supportsPromptCacheKey": false, "extension": null},
                "cost": [{"input": 1.5, "output": 2, "cache": {"read": 0.5, "extension": true},
                    "tier": {"type": "context", "size": 1000, "extension": null}, "extension": []}],
                "variants": [
                    {"id": "high", "settings": {"compaction": {"type": "native"}, "transport": "custom"},
                        "headers": {"X-Variant": "example"}, "body": {"custom": true}, "extension": null},
                    {"id": "low"}
                ]
            }}
        });
        for value in [
            native,
            json!({}),
            json!({"settings": {"timeout": 1000.5, "transport": "http"}}),
            json!({"models": {"m": {"cost": {"input": 0, "output": 0, "cache": {}}, "variants": []}}}),
            json!({"models": {"m": {"cost": [], "limit": {}, "compatibility": {"maxTokensField": "max_completion_tokens"}}}}),
        ] {
            let mut expected = json!({"otherConfig": {"enabled": true}});
            write_config(temp.path(), &expected.to_string());
            set_provider("shared", value.clone()).unwrap();
            expected["providers"] = json!({"shared": value});
            assert_eq!(read_opencode_config().unwrap(), expected);
            assert_eq!(get_native_providers().unwrap()["shared"], value);
            assert!(set_provider("shared", json!({"package": false})).is_err());
            assert_eq!(read_opencode_config().unwrap(), expected);
        }
    }

    #[test]
    fn native_provider_problem_names_the_invalid_field() {
        for (value, path) in [
            (json!(5), Some("")),
            (json!({}), None),
            (json!({"settings": {"timeout": "1"}}), Some("settings")),
            (json!({"headers": {"X": 1}}), Some("headers")),
            (json!({"models": []}), Some("models")),
            (json!({"models": {"m": null}}), Some("models.m")),
            (
                json!({"models": {"m": {"limit": {"input": "1"}}}}),
                Some("models.m.limit"),
            ),
            (
                json!({"models": {"m": {"variants": {}}}}),
                Some("models.m.variants"),
            ),
            (
                json!({"models": {"m": {"settings": {"compaction": {}}}}}),
                Some("models.m.settings"),
            ),
        ] {
            assert_eq!(native_provider_problem(&value).as_deref(), path, "{value}");
        }
        let err = validate_native_provider("p", &json!({"models": {"m": {"cost": {}}}}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("models.m.cost"), "{err}");
    }

    #[test]
    fn provider_fragment_only_extracts_native_providers() {
        let full = |native: Value| json!({"providers": {"shared": native}});
        assert_eq!(
            provider_fragment("shared", &full(json!({"package": "custom"})), None).unwrap(),
            (&json!({"package": "custom"}), OpenCodeConfigFormat::V2)
        );
        assert_eq!(
            provider_fragment("shared", &full(json!({})), None).unwrap(),
            (&json!({}), OpenCodeConfigFormat::V2)
        );
        let invalid_config = full(json!({"package": false}));
        let (invalid, format) = provider_fragment("shared", &invalid_config, None).unwrap();
        assert_eq!(format, OpenCodeConfigFormat::V2);
        assert!(validate_native_provider("shared", invalid).is_err());
        assert!(provider_fragment("other", &full(json!({})), None).is_err());

        let full_legacy = json!({"provider": {"shared": {"npm": "legacy", "options": {}}}});
        assert_eq!(
            provider_fragment("shared", &full_legacy, None).unwrap(),
            (&full_legacy["provider"]["shared"], OpenCodeConfigFormat::V1)
        );

        let declaration_with_extension_keys = json!({
            "$schema": "https://example.test/provider.json",
            "providers": {"extension": {"keep": true}},
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": "https://example.test/v1"},
            "models": {"m": {"modelID": "m"}}
        });
        let (fragment, format) =
            provider_fragment("shared", &declaration_with_extension_keys, None).unwrap();
        assert_eq!(fragment, &declaration_with_extension_keys);
        assert_eq!(format, OpenCodeConfigFormat::V2);
    }

    #[test]
    #[serial_test::serial]
    fn read_rejects_non_object_root_instead_of_panicking_downstream() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        // 顶层数组/标量会让下游 `config["provider"] = …` 触发 serde_json panic。
        // 顶层 null 例外——serde_json 会把它自动升级成对象，本来就不炸。
        for malformed in ["[]", "[{\"a\":1}]", "42", "\"oops\""] {
            write_config(temp.path(), malformed);
            let result = read_opencode_config();
            assert!(
                result.is_err(),
                "non-object root must be rejected: {malformed}"
            );
        }

        write_config(temp.path(), "{\"model\": \"x\"}");
        assert!(
            read_opencode_config().is_ok(),
            "a normal object config must still load"
        );
    }

    #[test]
    #[serial_test::serial]
    fn malformed_mcp_sections_are_never_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        for original in [r#"{"mcp":[]}"#, r#"{"mcp":{"servers":[]}}"#] {
            write_config(temp.path(), original);
            assert!(get_mcp_servers().is_err());
            assert!(set_mcp_server("echo", json!({"command":["echo"]})).is_err());
            assert!(remove_mcp_server("echo").is_err());
            assert_eq!(
                std::fs::read_to_string(get_opencode_config_path().unwrap()).unwrap(),
                original
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn native_mcp_round_trip_preserves_options_comments_and_disabled_state() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        write_config(
            temp.path(),
            r#"{
          // retain global settings
          "mcp": {"timeout":{"execution":90000}, "servers":{
            "remote":{"type":"remote","url":"https://mcp.example","disabled":true,
              "oauth":{"client_id":"fixture","client_secret":"test-secret"},
              "timeout":{"startup":15000,"catalog":5000},"protocol":"auto","codemode":false},
            "keep":{"type":"local","command":["echo"]}
          }}
        }"#,
        );
        let servers = get_mcp_servers().unwrap();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers["remote"]["enabled"], false);
        assert_eq!(servers["remote"]["oauth"]["clientSecret"], "test-secret");
        let mut imported = crate::app_config::MultiAppConfig::default();
        crate::mcp::opencode::import_from_opencode(&mut imported).unwrap();
        let imported = &imported.mcp.servers.as_ref().unwrap()["remote"];
        assert!(!imported.apps.opencode);
        crate::mcp::opencode::sync_single_server_to_opencode("remote", &imported.server).unwrap();
        let config = read_opencode_config().unwrap();
        assert_eq!(config["mcp"]["servers"]["remote"]["disabled"], false);
        assert_eq!(
            config["mcp"]["servers"]["remote"]["oauth"]["client_secret"],
            "test-secret"
        );
        assert_eq!(config["mcp"]["servers"]["remote"]["protocol"], "auto");
        assert_eq!(config["mcp"]["servers"]["remote"]["codemode"], false);
        assert_eq!(
            config["mcp"]["servers"]["remote"]["timeout"]["catalog"],
            5000
        );
        remove_mcp_server("remote").unwrap();
        let config = read_opencode_config().unwrap();
        assert_eq!(config["mcp"]["timeout"]["execution"], 90000);
        assert_eq!(config["mcp"]["servers"].as_object().unwrap().len(), 1);
        assert!(std::fs::read_to_string(get_opencode_config_path().unwrap())
            .unwrap()
            .contains("// retain global settings"));
    }

    #[test]
    #[serial_test::serial]
    fn mcp_layout_keeps_legacy_named_servers_and_initializes_native_configs() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        write_config(
            temp.path(),
            r#"{"mcp":{"servers":{"url":{"type":"local","command":["echo"]},"command":{"type":"remote","url":"https://mcp.example"}}}}"#,
        );
        assert_eq!(get_mcp_servers().unwrap().len(), 2);
        remove_mcp_server("url").unwrap();
        assert_eq!(get_mcp_servers().unwrap().len(), 1);
        write_config(
            temp.path(),
            r#"{"mcp":{"servers":{"type":"local","command":["echo"]},"timeout":{"type":"remote","url":"https://mcp.example"}}}"#,
        );
        assert_eq!(get_mcp_servers().unwrap().len(), 2);
        remove_mcp_server("servers").unwrap();
        assert!(read_opencode_config().unwrap()["mcp"]
            .get("timeout")
            .is_some());
        for original in [
            r#"{"providers":{}}"#,
            r#"{"mcp":{"timeout":{"execution":90000}}}"#,
        ] {
            write_config(temp.path(), original);
            set_mcp_server(
                "new",
                json!({"type":"local","command":["echo"],"enabled":true,"timeout":5000}),
            )
            .unwrap();
            let config = read_opencode_config().unwrap();
            assert_eq!(config["mcp"]["servers"]["new"]["disabled"], false);
            assert_eq!(
                config["mcp"]["servers"]["new"]["timeout"],
                json!({"catalog":5000,"execution":5000})
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn set_provider_falls_back_to_model_id_only_for_blank_names() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let mut expected = json!({
            "model": "custom/vendor/model",
            "theme": "dark",
            "otherConfig": {"enabled": true},
            "providers": {"unmanaged": {"models": {"leave-alone": {"name": ""}}}}
        });
        write_config(temp.path(), &expected.to_string());
        let mut provider = json!({
            "name": "",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": "https://example.com/v1"},
            "models": {
                "vendor/model": {"modelID": "upstream/model", "name": "", "limit": {"context": 65536, "output": 4096}, "variants": [{"id": "fast", "name": ""}]},
                "whitespace": {"name": " \t\r\n\u{3000}"},
                "custom-name": {"name": "  自定义 Model  "},
                "unnamed": {"extension": {"name": ""}}
            }
        });
        set_provider("custom", provider.clone()).expect("write provider");
        provider["models"]["vendor/model"]["name"] = json!("vendor/model");
        provider["models"]["whitespace"]["name"] = json!("whitespace");
        expected["providers"]["custom"] = provider;
        assert_eq!(read_opencode_config().expect("reload"), expected);
        assert_eq!(
            get_native_providers().unwrap()["custom"],
            expected["providers"]["custom"]
        );
        let path = get_opencode_config_path().unwrap();
        let contents = std::fs::read(&path).expect("read contents");
        set_provider("custom", expected["providers"]["custom"].clone()).expect("rewrite provider");
        assert_eq!(std::fs::read(&path).expect("reread contents"), contents);
    }

    #[test]
    #[serial_test::serial]
    fn set_provider_rejects_invalid_native_models_without_writing() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let original = r#"{"providers":{"custom":{"models":{"old":{}}}}}"#;
        write_config(temp.path(), original);
        for provider in [
            json!({"models": null}),
            json!({"models": []}),
            json!({"models": {"invalid": {"name": null}}}),
            json!({"models": {"invalid": []}}),
        ] {
            assert!(set_provider("custom", provider).is_err());
            assert_eq!(
                std::fs::read_to_string(get_opencode_config_path().unwrap()).unwrap(),
                original
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn blank_model_names_preserve_jsonc_and_the_unselected_file() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let unselected = r#"{"model":"keep-this-file"}"#;
        write_config(temp.path(), unselected);
        let path = get_opencode_dir().join("opencode.jsonc");
        let source = r#"{
    // 用户配置
    "theme": "dark",
    "providers": {
        "custom": {"models": {"alias": {"name": "", /* keep */ "modelID": "upstream"}}},
        "other": {"models": {"keep": {"name": "Custom name"}}},
    },
}
"#;
        std::fs::write(&path, source).unwrap();
        let provider = get_native_providers().unwrap()["custom"].clone();
        set_provider("custom", provider).unwrap();
        let expected = source.replace("\"name\": \"\"", "\"name\": \"alias\"");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        let imported = get_native_providers().unwrap()["custom"].clone();
        set_provider("custom", imported).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        assert_eq!(
            std::fs::read_to_string(get_opencode_dir().join("opencode.json")).unwrap(),
            unselected
        );
    }

    #[test]
    #[serial_test::serial]
    fn blank_model_names_do_not_bypass_native_validation() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let original = r#"{"providers":{"custom":{"models":{"old":{"name":""}}}}}"#;
        write_config(temp.path(), original);
        for provider in [
            json!({"models": {"blank": {"name": ""}, "invalid": {"name": null}}}),
            json!({"models": {"blank": {"name": ""}, "invalid": []}}),
            json!({"settings": {"timeout": "invalid"}, "models": {"blank": {"name": ""}}}),
        ] {
            assert!(set_provider("custom", provider).is_err());
            assert_eq!(
                std::fs::read_to_string(get_opencode_config_path().unwrap()).unwrap(),
                original
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn set_default_model_only_touches_top_level_model() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        write_config(
            temp.path(),
            "{\n  // keep me\n  \"model\": \"old/a\",\n  \"small_model\": \"old/b\",\n  \"providers\": {\n    \"old\": { \"name\": \"old\" },\n    \"relay\": { \"name\": \"relay\", \"models\": { \"vendor/model-x\": {} } }\n  }\n}\n",
        );
        assert_eq!(get_default_model().unwrap().as_deref(), Some("old/a"));

        set_default_model("relay/vendor/model-x").expect("set must succeed");

        let path = get_opencode_config_path().unwrap();
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(source.contains("// keep me"), "comments must survive");
        let config = read_opencode_config().unwrap();
        assert_eq!(config["model"], "relay/vendor/model-x");
        assert_eq!(config["small_model"], "old/b");

        for invalid in ["", "no-slash", "/model", "provider/"] {
            assert!(set_default_model(invalid).is_err(), "{invalid:?}");
        }
        assert!(
            set_default_model("missing/provider/model").is_err(),
            "unknown provider must be rejected"
        );
        assert_eq!(
            read_opencode_config().unwrap()["model"],
            "relay/vendor/model-x"
        );
    }

    #[test]
    #[serial_test::serial]
    fn unicode_line_comments_do_not_panic_or_poison_later_writes() {
        let temp = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        std::fs::create_dir_all(get_opencode_dir()).unwrap();
        let path = get_opencode_dir().join("opencode.jsonc");

        for suffix in [
            "// 中文",
            "// 😀",
            "/* 中文 */ // 尾",
            "// ab\u{2028}",
            "// 中文\u{2028}",
            "// ab\u{2029}",
            "// 中文\u{2029}",
        ] {
            let source = format!("{{\"providers\":{{}}}} {suffix}");
            std::fs::write(&path, &source).unwrap();

            // Startup import uses this read path without holding the write lock.
            let read = std::panic::catch_unwind(read_opencode_config)
                .expect("valid Unicode line comments must not panic during reads")
                .unwrap();
            assert_eq!(read, json!({"providers":{}}));
            assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());

            // These inputs used to unwind while holding opencode_config_lock.
            std::panic::catch_unwind(|| set_provider("first", json!({"name":"First"})))
                .expect("valid Unicode line comments must not panic during edits")
                .unwrap();
            assert!(!opencode_config_lock().is_poisoned());
            assert!(std::fs::read_to_string(&path).unwrap().ends_with(suffix));

            // Repeat the reported recovery scenario: replace the config with plain
            // JSON and verify all three writers still work in the same process.
            std::fs::write(&path, "{}").unwrap();
            set_provider("next", json!({"name":"Next"})).unwrap();
            set_mcp_server("tool", json!({"type":"local","command":["echo"]})).unwrap();
            add_plugin("oh-my-openagent@latest").unwrap();
            assert_eq!(
                read_opencode_config().unwrap(),
                json!({
                    "providers":{"next":{"name":"Next"}},
                    "mcp":{"servers":{"tool":{"type":"local","command":["echo"]}}},
                    "plugin":["oh-my-openagent@latest"]
                })
            );
        }
    }

    #[test]
    fn remove_missing_plugin_does_not_create_config_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("opencode.json");

        let result = try_edit_config(
            || Ok(path.clone()),
            |config| remove_plugins(config, &["oh-my-openagent"]),
        )
        .unwrap();

        assert!(!result);
        assert!(!path.exists());
    }

    #[test]
    fn remove_missing_plugin_preserves_existing_source() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("opencode.json");
        let original = r#"{
  // Keep formatting when the target plugin is absent.
  "plugin": ["unrelated-plugin"],
  "theme": "dark",
}"#;
        std::fs::write(&path, original).unwrap();

        let result = try_edit_config(
            || Ok(path.clone()),
            |config| remove_plugins(config, &["oh-my-openagent"]),
        )
        .unwrap();

        assert!(!result);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn add_existing_plugin_preserves_existing_source() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("opencode.json");
        let original = r#"{
  // Keep comments and formatting when the plugin is already configured.
  plugin: ['oh-my-openagent@latest'],
  theme: 'dark',
}"#;
        std::fs::write(&path, original).unwrap();

        try_edit_config(
            || Ok(path.clone()),
            |config| insert_plugin(config, "oh-my-openagent@latest"),
        )
        .unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    #[serial_test::serial]
    fn selection_and_crud_preserve_selected_file_and_leave_other_file_untouched() {
        for custom in [false, true] {
            for (has_json, has_jsonc) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let temp = tempfile::tempdir().unwrap();
                let _guard = TestHomeGuard::set(temp.path());
                let dir = if custom {
                    let dir = temp.path().join("custom");
                    crate::settings::update_settings(crate::settings::AppSettings {
                        opencode_config_dir: Some(dir.to_string_lossy().into_owned()),
                        ..Default::default()
                    })
                    .unwrap();
                    dir
                } else {
                    temp.path().join(".config/opencode")
                };
                std::fs::create_dir_all(&dir).unwrap();
                let json_path = dir.join("opencode.json");
                let jsonc_path = dir.join("opencode.jsonc");
                let original = "{\r\n\t/* 中文注释 */\r\n\t\"model\": \"keep\", // 模型\r\n\t\"provider\": {},\r\n\t\"mcp\": {},\r\n}\r\n";
                if has_json {
                    std::fs::write(&json_path, original).unwrap();
                }
                if has_jsonc {
                    std::fs::write(&jsonc_path, original).unwrap();
                }
                let selected = if has_jsonc { &jsonc_path } else { &json_path };
                assert_eq!(get_opencode_config_path().unwrap(), *selected);
                remove_provider("missing").unwrap();
                remove_mcp_server("missing").unwrap();
                assert_eq!(selected.exists(), has_json || has_jsonc);

                for value in ["first", "updated"] {
                    set_provider("escaped\"供应商", json!({"settings":{"apiKey":value}})).unwrap();
                    set_mcp_server("tool", json!({"type":"local","command":[value]})).unwrap();
                    assert_eq!(
                        get_providers().unwrap()["escaped\"供应商"]["settings"]["apiKey"],
                        value
                    );
                    assert_eq!(get_mcp_servers().unwrap()["tool"]["command"][0], value);
                    let before = std::fs::read(selected).unwrap();
                    let modified = std::fs::metadata(selected).unwrap().modified().unwrap();
                    set_provider("escaped\"供应商", json!({"settings":{"apiKey":value}})).unwrap();
                    set_mcp_server("tool", json!({"type":"local","command":[value]})).unwrap();
                    assert_eq!(std::fs::read(selected).unwrap(), before);
                    assert_eq!(
                        std::fs::metadata(selected).unwrap().modified().unwrap(),
                        modified
                    );
                }
                add_plugin("unrelated").unwrap();
                add_plugin("oh-my-opencode@latest").unwrap();
                assert_eq!(
                    read_opencode_config().unwrap()["plugin"],
                    json!(["unrelated", "oh-my-openagent@latest"])
                );
                add_plugin("oh-my-opencode-slim@latest").unwrap();
                assert_eq!(
                    read_opencode_config().unwrap()["plugin"],
                    json!(["unrelated", "oh-my-opencode-slim@latest"])
                );
                assert!(remove_plugins_by_prefixes(&SLIM_OMO_PLUGIN_PREFIXES).unwrap());
                assert_eq!(
                    read_opencode_config().unwrap()["plugin"],
                    json!(["unrelated"])
                );
                remove_provider("escaped\"供应商").unwrap();
                remove_mcp_server("tool").unwrap();
                assert!(get_providers().unwrap().is_empty());
                assert!(get_mcp_servers().unwrap().is_empty());
                let saved = std::fs::read_to_string(selected).unwrap();
                if has_json || has_jsonc {
                    assert!(
                        saved.contains("\t/* 中文注释 */\r\n\t\"model\": \"keep\", // 模型\r\n")
                    );
                    assert!(!saved.replace("\r\n", "").contains('\n'));
                }
                if has_json && has_jsonc {
                    assert_eq!(std::fs::read_to_string(&json_path).unwrap(), original);
                }
                assert_eq!(jsonc_path.exists(), has_jsonc);
                assert_eq!(json_path.exists(), has_json || !has_jsonc);
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn invalid_selected_config_never_falls_back_or_overwrites_files() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        write_config(temp.path(), "{\"model\":\"fallback\"}");
        let path = get_opencode_dir().join("opencode.jsonc");
        for invalid in ["{broken", "[]", "null", "42", "\"text\""] {
            std::fs::write(&path, invalid).unwrap();
            assert!(read_opencode_config().is_err());
            assert!(set_provider("p", json!({})).is_err());
            assert!(remove_provider("p").is_err());
            assert!(set_mcp_server("m", json!({})).is_err());
            assert!(remove_mcp_server("m").is_err());
            assert!(add_plugin("oh-my-openagent").is_err());
            assert!(remove_plugins_by_prefixes(&STANDARD_OMO_PLUGIN_PREFIXES).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
        }
        assert_eq!(
            std::fs::read_to_string(get_opencode_dir().join("opencode.json")).unwrap(),
            "{\"model\":\"fallback\"}"
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(read_opencode_config().is_err());
        assert!(set_provider("p", json!({})).is_err());
    }

    #[test]
    fn edits_detect_external_changes_and_pin_the_selected_path() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.json");
        for original in [None, Some("{}")] {
            if let Some(original) = original {
                std::fs::write(&path, original).unwrap();
            }
            let error = edit_config(
                || resolve_config_path(temp.path()),
                |value| {
                    value["model"] = json!("ours");
                    std::fs::write(&path, "{\"model\":\"external\"}").unwrap();
                },
            )
            .unwrap_err();
            assert!(error.to_string().contains("changed on disk"));
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "{\"model\":\"external\"}"
            );
        }
        edit_config(
            || resolve_config_path(temp.path()),
            |value| {
                value["model"] = json!("ours");
                std::fs::write(temp.path().join("opencode.jsonc"), "{}").unwrap();
            },
        )
        .unwrap();
        assert_eq!(
            read_opencode_config_from_path(&path).unwrap()["model"],
            "ours"
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("opencode.jsonc")).unwrap(),
            "{}"
        );
        assert!(edit_config(
            || Ok(path.clone()),
            |value| {
                value["model"] = json!("next");
                std::fs::remove_file(&path).unwrap();
            }
        )
        .is_err());
        assert!(!path.exists());
    }

    #[test]
    fn path_lookup_propagates_access_errors() {
        let temp = tempfile::tempdir().unwrap();
        assert!(resolve_config_path(&temp.path().join("invalid\0directory")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn config_writes_restrict_credentials_to_the_owner() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.json");
        for key in ["first-secret", "updated-secret"] {
            edit_config(
                || Ok(path.clone()),
                |value| {
                    value["providers"] = json!({"example": {"settings": {"apiKey": key}}});
                },
            )
            .unwrap();
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn unreadable_selected_file_never_falls_back() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.jsonc");
        std::fs::write(&path, "{}").unwrap();
        std::fs::write(temp.path().join("opencode.json"), "{\"keep\":true}").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(edit_config(
            || resolve_config_path(temp.path()),
            |value| value["new"] = json!(true)
        )
        .is_err());
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        assert_eq!(
            std::fs::read_to_string(temp.path().join("opencode.json")).unwrap(),
            "{\"keep\":true}"
        );
    }

    #[test]
    fn invalid_output_never_overwrites_original_config() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.jsonc");
        let original = "{/* keep */\"model\":\"original\"}";
        std::fs::write(&path, original).unwrap();
        for parseable in [false, true] {
            let _guard = opencode_config_lock().lock().unwrap();
            let mut document = OpenCodeDocument::load(&path).unwrap();
            document
                .document
                .apply(&json!({"model":"changed"}))
                .unwrap();
            document.document.corrupt_output_for_test(parseable);
            assert!(document.save().is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        }
    }

    #[test]
    fn read_only_config_preserves_defaults_and_reports_invalid_input() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.jsonc");
        assert_eq!(
            read_opencode_config_from_path(&path).unwrap(),
            json!({"$schema": "https://opencode.ai/config.json"})
        );
        assert!(!path.exists());
        for bytes in [b"[]".as_slice(), b"{broken", b"", b"\xff"] {
            std::fs::write(&path, bytes).unwrap();
            let error = read_opencode_config_from_path(&path).unwrap_err();
            assert!(error.to_string().contains("opencode.jsonc"));
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        assert!(read_opencode_config_from_path(temp.path()).is_err());
    }

    #[test]
    fn save_returns_the_validated_bytes_used_for_rollback() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.jsonc");
        let source = "{/* keep */\"model\":\"old\"}\r\n";
        std::fs::write(&path, source).unwrap();
        let _guard = opencode_config_lock().lock().unwrap();
        let mut document = OpenCodeDocument::load(&path).unwrap();
        document.document.apply(&json!({"model":"new"})).unwrap();
        let written = document.save().unwrap();
        assert_eq!(written, std::fs::read(&path).unwrap());
        assert_eq!(written, source.replace("old", "new").as_bytes());
        assert_eq!(
            document.previous_contents.as_deref(),
            Some(source.as_bytes())
        );
    }

    #[test]
    #[serial_test::serial]
    fn malformed_plugin_is_not_replaced_or_committed() {
        let temp = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        for value in ["null", "{}", "\"custom\""] {
            let source = format!("{{/* keep */\"plugin\":{value}}}\r\n");
            write_config(temp.path(), &source);
            let path = get_opencode_config_path().unwrap();
            assert!(add_plugin("new").is_err());
            assert!(add_plugin_with_commit("new", || panic!("unexpected commit")).is_err());
            assert!(remove_plugins_by_prefixes_with_commit(&["new"], || panic!(
                "unexpected commit"
            ))
            .is_err());
            assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());
        }
    }

    #[test]
    fn published_models_use_model_id_and_skip_disabled_entries() {
        let config = json!({"models": {
            "alias": {"modelID": "upstream/id"},
            "disabled": {"modelID": "disabled", "disabled": true},
            "fallback": {}
        }});
        assert_eq!(
            published_model_ids(&config),
            vec!["upstream/id", "fallback"]
        );
    }

    #[test]
    #[serial_test::serial]
    fn default_model_uses_only_valid_v2_declarations_and_leaves_rejected_edits_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        for (native, allowed, rejected) in [
            (r#"{"models":{"new":{}}}"#, "relay/new", "relay/old"),
            (r#"{"package":false}"#, "relay/old", "relay/new"),
        ] {
            let source = format!(
                r#"{{/* keep */"providers":{{"relay":{native}}},"provider":{{"relay":{{"models":{{"old":{{}}}}}}}}}}"#
            );
            write_config(temp.path(), &source);
            assert!(set_default_model(rejected).is_err());
            assert_eq!(
                std::fs::read(get_opencode_config_path().unwrap()).unwrap(),
                source.as_bytes()
            );
            if is_native_provider(&serde_json::from_str::<Value>(native).unwrap()) {
                set_default_model(allowed).unwrap();
                assert_eq!(get_default_model().unwrap().as_deref(), Some(allowed));
            } else {
                // An invalid V2 entry is skipped during import, so the valid
                // same-ID V1 declaration remains the available provider.
                set_default_model(allowed).unwrap();
                assert_eq!(get_default_model().unwrap().as_deref(), Some(allowed));
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn plugin_commit_failure_restores_original_but_keeps_external_edits() {
        let temp = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        std::fs::create_dir_all(get_opencode_dir()).unwrap();
        let path = get_opencode_config_path().unwrap();
        for original in [None, Some("{/* keep */\"theme\":\"dark\"}\r\n")] {
            if let Some(source) = original {
                std::fs::write(&path, source).unwrap();
            }
            let result = add_plugin_with_commit("example", || {
                Err(AppError::Message("commit failed".into()))
            });
            assert!(result.is_err());
            assert_eq!(
                read_config_contents(&path).unwrap(),
                original.map(|s| s.as_bytes().to_vec())
            );
        }
        let result = add_plugin_with_commit("example", || {
            std::fs::write(&path, "{\"theme\":\"external\"}").unwrap();
            Err(AppError::Message("commit failed".into()))
        });
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("refusing rollback"));
        assert_eq!(
            read_opencode_config_from_path(&path).unwrap(),
            json!({"theme":"external"})
        );
    }
}
