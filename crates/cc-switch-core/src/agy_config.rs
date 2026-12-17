//! Antigravity CLI (`agy`) 的 live 配置。
//!
//! `agy` 只从进程环境读取 `GEMINI_API_KEY` 和 `GOOGLE_GEMINI_BASE_URL`，`settings.json`
//! 只负责 `modelProvider` 和 `model`（只认显示名）。CC Switch 管不到用户自己敲的 `agy`，
//! 所以卡片没有「启用」，只有「打开终端」，每张卡只作用于它打开的那个终端：
//!
//! - **官方登录卡**：`agy --model=<显示名>`（没设模型就是 `agy`），模型只对这次会话生效。
//!   登录凭据由 agy 自己保管（不在 `~/.gemini` 里）。
//! - **第三方 Key 卡**：`agy --gemini_dir=<私有目录>`，私有目录在
//!   `~/.cc-switch/agy/<供应商>/`，它的 `antigravity-cli/settings.json` 写
//!   `modelProvider: gemini` 和模型，`config` 软链回 `~/.gemini/config`（MCP、Skills、
//!   提示词照常共享）；Key 和地址只经子进程环境传入。
//!
//! 真实的 `~/.gemini/antigravity-cli/settings.json` 一律不写，直接敲 `agy` 永远是官方登录，
//! 模型由 agy 自己的 `/model` 管。唯一的例外是撤掉 #8268 测试版留下的 `modelProvider`：
//! 测试版还装过包装脚本、改过 shell 启动文件，启动时由 [`remove_legacy_launcher`] 只删带
//! 标记的内容。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

use crate::config::{atomic_write_private, get_app_config_dir, get_home_dir, write_text_file};
use crate::error::AppError;
use crate::live::patch::json::JsonPatch;
use crate::live::patch::{KeyPath, LivePatch};

/// `~/.gemini/antigravity-cli`
pub fn agy_dir() -> PathBuf {
    get_home_dir().join(".gemini").join("antigravity-cli")
}

/// `~/.gemini/config`：CLI、桌面版和 IDE 共用的 MCP / Skills / 提示词目录。
pub fn customizations_dir() -> PathBuf {
    get_home_dir().join(".gemini").join("config")
}

pub fn gateway_config_path() -> PathBuf {
    customizations_dir().join("config.json")
}

pub fn settings_path() -> PathBuf {
    agy_dir().join("settings.json")
}

/// Key 模式各供应商私有 `--gemini_dir` 的上级目录。
pub fn key_profiles_root() -> PathBuf {
    get_app_config_dir().join("agy")
}

/// 某个供应商的私有 `--gemini_dir`。供应商 ID 不是安全的路径段时换成带哈希的名字，
/// 名字要跨版本稳定：会话记录就存在这个目录里。
pub fn key_profile_dir(provider_id: &str) -> PathBuf {
    key_profiles_root().join(profile_dir_name(provider_id))
}

fn profile_dir_name(provider_id: &str) -> String {
    let safe = !provider_id.is_empty()
        && provider_id != "."
        && provider_id != ".."
        && provider_id.len() <= 64
        && provider_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if safe {
        return provider_id.to_string();
    }
    let prefix: String = provider_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    format!("{prefix}-{:016x}", fnv1a(provider_id.as_bytes()))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// 从 live 读回编辑器用的 `{ env, config }`。Key 不在任何文件里，所以 `env` 恒为空。
pub fn read_live_settings() -> Result<Value, AppError> {
    if let Some(settings) = read_gateway_settings()? {
        return Ok(settings);
    }
    let settings_file = settings_path();
    if !settings_file.exists() {
        return Err(AppError::localized(
            "agy.config.missing",
            "Antigravity 配置文件不存在",
            "Antigravity configuration files are missing",
        ));
    }
    let raw = fs::read(&settings_file).map_err(|e| AppError::io(&settings_file, e))?;
    let settings: Value = serde_json::from_slice(&raw)
        .map_err(|e| AppError::Config(format!("Invalid agy settings.json: {e}")))?;
    let model = settings.get("model").cloned().filter(|v| !v.is_null());
    Ok(json!({
        "env": {},
        "config": {
            "model": { "name": model.unwrap_or(Value::Null) }
        }
    }))
}

fn read_gateway_settings() -> Result<Option<Value>, AppError> {
    use crate::live::project::agy as project;
    let path = gateway_config_path();
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AppError::io(&path, error)),
    };
    let doc: Value = serde_json::from_slice(&raw)
        .map_err(|e| AppError::Config(format!("Invalid agy config.json: {e}")))?;
    let Some(gateway) = doc.get("gateway").and_then(Value::as_object) else {
        return Ok(None);
    };
    let text = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    let url = text(gateway.get("url"));
    let protocol = text(gateway.get("wireProtocol"));
    let custom_headers = gateway.get("customHeaders").and_then(Value::as_object);
    let key = text(gateway.get("apiKey")).or_else(|| {
        let protocol = protocol.as_deref().unwrap_or(project::WIRE_GENAI);
        if !project::key_only_in_goog_header(protocol, url.as_deref()?) {
            return None;
        }
        custom_headers?
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(project::GOOG_API_KEY_HEADER))
            .and_then(|(_, value)| text(Some(value)))
    });
    let Some(key) = key else {
        return Ok(None);
    };
    if gateway.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let mut env = serde_json::Map::new();
    env.insert("GEMINI_API_KEY".into(), json!(key));
    if let Some(url) = url {
        env.insert("GOOGLE_GEMINI_BASE_URL".into(), json!(url));
    }
    let mut options = serde_json::Map::new();
    // 投影只在 genai 协议下自动补 x-goog-api-key，所以也只在 genai 下不读回它。
    let auto_goog_header = protocol
        .as_deref()
        .is_none_or(|protocol| protocol == project::WIRE_GENAI);
    if let Some(protocol) = protocol {
        options.insert("wireProtocol".into(), json!(protocol));
    }
    let headers: serde_json::Map<String, Value> = custom_headers
        .into_iter()
        .flatten()
        .filter(|(name, value)| {
            !(auto_goog_header
                && name.eq_ignore_ascii_case(project::GOOG_API_KEY_HEADER)
                && value.as_str() == Some(&key))
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    if !headers.is_empty() {
        options.insert("customHeaders".into(), Value::Object(headers));
    }
    let models = doc.get("models");
    let ids: Vec<Value> = models
        .and_then(|models| models.get("list"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| text(entry.get("modelId")).map(Value::String))
        .collect();
    // 条目上 agy 认的模型选项原样读回行的 `modelOptions`（投影的逆向，见 live::project::agy）。
    let mut model_options = serde_json::Map::new();
    for entry in models
        .and_then(|models| models.get("list"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = text(entry.get("modelId")) else {
            continue;
        };
        let mut own = serde_json::Map::new();
        if let Some(name) = text(entry.get("displayName")) {
            own.insert("displayName".into(), json!(name));
        }
        for key in ["maxTokens", "maxOutputTokens"] {
            if let Some(value) = entry.get(key).and_then(Value::as_u64).filter(|v| *v > 0) {
                own.insert(key.into(), json!(value));
            }
        }
        for key in ["supportsThinking", "supportsImages"] {
            if entry.get(key).and_then(Value::as_bool) == Some(true) {
                own.insert(key.into(), json!(true));
            }
        }
        if !own.is_empty() {
            model_options.insert(id, Value::Object(own));
        }
    }
    if !ids.is_empty() {
        options.insert("models".into(), Value::Array(ids));
        if !model_options.is_empty() {
            options.insert("modelOptions".into(), Value::Object(model_options));
        }
        if let Some(default) = text(models.and_then(|models| models.get("defaultModelId"))) {
            options.insert("defaultModel".into(), json!(default));
        }
    }
    if let Some(ca) = text(doc.get("caCertPath")) {
        options.insert("caCertPath".into(), json!(ca));
    }
    let mut settings = json!({ "env": env, "config": {} });
    if !options.is_empty() {
        settings["gateway"] = Value::Object(options);
    }
    Ok(Some(settings))
}

/// `config.json` 现在开着网关（启用的是第三方卡）：这时直接跑 `agy` 走的是网关，不是官方登录。
pub fn live_gateway_enabled() -> bool {
    gateway_enabled_in(&gateway_config_path())
}

/// 文件里开着网关；没有文件、读不了或解析不了都算没开。
fn gateway_enabled_in(path: &Path) -> bool {
    fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|doc| doc.pointer("/gateway/enabled").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// 管理员下发的系统级配置，普通用户改不了。Antigravity 逐字段合并几处设置，这个文件优先级最高：
/// <https://docs.cloud.google.com/gemini/enterprise/docs/ai-developer-tools/deploy-enterprise-gateway>
fn admin_settings_path() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("ProgramData")
            .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from)
            .join("Antigravity")
            .join("admin_settings.json")
    } else {
        PathBuf::from("/etc/antigravity/admin_settings.json")
    }
}

/// 系统级配置开着网关时返回它的路径：这时切换供应商、换回 Google 登录都会被它压过。只读，
/// 只给界面提示用。
pub fn admin_gateway_path() -> Option<PathBuf> {
    let path = admin_settings_path();
    gateway_enabled_in(&path).then_some(path)
}

/// A malformed/unreadable administrator file is distinct from an absent file:
/// launching under an unknown policy must not change the selected account.
pub fn validate_gateway_launch(official: bool) -> Result<(), AppError> {
    if std::env::var_os("CC_SWITCH_TEST_HOME").is_none() {
        validate_gateway_launch_at(&admin_settings_path(), &gateway_config_path(), official)?;
    } else if official {
        validate_gateway_launch_at(&PathBuf::new(), &gateway_config_path(), official)?;
    }
    Ok(())
}

fn validate_gateway_launch_at(admin: &Path, user: &Path, official: bool) -> Result<(), AppError> {
    for (path, check) in [(admin, !admin.as_os_str().is_empty()), (user, official)] {
        if !check {
            continue;
        }
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(AppError::io(path, error)),
        };
        let doc: Value = serde_json::from_slice(&bytes)
            .map_err(|error| AppError::Config(format!("{}: {error}", path.display())))?;
        if !doc.is_object() {
            return Err(AppError::Config(format!(
                "{}: expected a JSON object",
                path.display()
            )));
        }
        if doc.pointer("/gateway/enabled").and_then(Value::as_bool) == Some(true) {
            return Err(if path == admin {
                AppError::localized("agy.gateway.admin_conflict",
                    "管理员已启用 Antigravity 网关，原生登录和实时额度查询不可用。请联系管理员。",
                    "An administrator has enabled the Antigravity gateway. Native login and live quota are unavailable. Contact your administrator.")
            } else {
                AppError::localized("agy.gateway.launch_conflict",
                    "Antigravity 正在使用网关。请先切回直连的 Google 官方卡，再登录或刷新额度。",
                    "Antigravity is using a gateway. Switch to the direct Google official card to sign in or refresh quota.")
            });
        }
    }
    Ok(())
}

/// 行里有 Key：第三方网关卡（从 live 导入时据此定分类）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct AgyProjection {
    api_key: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
}

impl AgyProjection {
    fn of(settings: &Value) -> Self {
        let env = settings.get("env");
        let api_key = non_empty(env_string(env, "GEMINI_API_KEY"));
        let base_url = non_empty(env_string(env, "GOOGLE_GEMINI_BASE_URL"));
        let model = non_empty(
            settings
                .pointer("/config/model/name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| env_string(env, "GEMINI_MODEL")),
        );
        Self {
            api_key,
            base_url,
            model,
        }
    }

    /// 带 Key 才是第三方模式；地址必须和 Key 一起出现（`agy_direct` 已校验）。
    fn is_key_mode(&self) -> bool {
        self.api_key.is_some()
    }
}

fn env_string(env: Option<&Value>, key: &str) -> Option<String> {
    env?.get(key)?.as_str().map(str::to_string)
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

/// 配置里是否带有值得导入的真实内容（Key、端点或模型）。
pub fn has_managed_content(settings: &Value) -> bool {
    let projection = AgyProjection::of(settings);
    projection.api_key.is_some() || projection.base_url.is_some() || projection.model.is_some()
}

fn key_profile_patch() -> JsonPatch {
    JsonPatch {
        remove: vec![KeyPath::new(&["modelProvider"]), KeyPath::new(&["model"])],
        ..JsonPatch::default()
    }
}

/// 撤掉 #8268 测试版写进真实 `settings.json` 的 `modelProvider`，模型和其余键不动。
/// 这是 CC Switch 对真实 `settings.json` 唯一的写入。
pub fn release_model_provider(
    db: &crate::database::Database,
) -> Result<crate::mode::operation::OperationReport, AppError> {
    use crate::live::engine::LiveFile;
    use crate::mode::operation::{AppWrite, FileChange};
    use crate::mode::state::{op, PendingTarget};
    let write = AppWrite::begin(db, "agy")?;
    let path = settings_path();
    if !path.exists() {
        return write.run(op::APPLY, &[], PendingTarget::default());
    }
    let pre = fs::read(&path).map_err(|e| AppError::io(&path, e))?;
    let mut patch = JsonPatch::default();
    patch.remove.push(KeyPath::new(&["modelProvider"]));
    // 先验证：文件坏了就停。
    patch.apply(&path, Some(&pre)).map_err(AppError::from)?;
    write.run(
        op::APPLY,
        &[FileChange {
            file: LiveFile::private(path),
            patch: &patch,
        }],
        PendingTarget::default(),
    )
}

/// 在终端里启动这张卡要用的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyLaunch {
    /// 启动时传给 `agy` 的 `--gemini_dir`：Key 卡始终用它的私有目录，官方登录卡仅在设置
    /// 覆盖了根目录时使用该覆盖根目录；未覆盖且为官方卡时为 `None`，直接跑原生 `agy`。
    pub gemini_dir: Option<PathBuf>,
    /// 官方登录卡的 `--model`（显示名，只对这次会话生效）；Key 卡的模型写在私有目录里，为 `None`。
    pub model: Option<String>,
    /// 是否为第三方 Key 卡（用于区分私有 profile 展示与官方卡网关互斥保护）。
    pub key_mode: bool,
    /// 只给这一个 agy 进程的环境变量；`None` 表示要清掉（用户 rc 里可能 export 过）。
    pub env: Vec<(&'static str, Option<String>)>,
}

/// 打开 Key 卡的终端时要清掉的变量：用户 rc 里 export 的会按字段盖过私有目录里的网关
/// （实测请求头还会逐个合并进来），旧版的 Key 变量在网关模式下也没用了。
pub const LAUNCH_CLEARED_ENV: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_GEMINI_BASE_URL",
    "AGY_LLM_GATEWAY_URL",
    "AGY_LLM_GATEWAY_API_KEY",
    "AGY_LLM_GATEWAY_WIRE_PROTOCOL",
    "AGY_LLM_GATEWAY_MODELS",
    "AGY_LLM_GATEWAY_HEADERS",
    "AGY_LLM_GATEWAY_CA_CERT",
];

/// 准备在终端里启动某张卡：Key 卡会建好（或更新）它的私有目录，网关写在私有目录自己的
/// `config/config.json` 里，不管现在启用的是哪张卡都只用这张卡的网关。
pub fn prepare_launch(provider_id: &str, settings: &Value) -> Result<AgyLaunch, AppError> {
    let projection = AgyProjection::of(settings);
    if !projection.is_key_mode() {
        return Ok(AgyLaunch {
            gemini_dir: None,
            model: projection.model,
            key_mode: false,
            env: Vec::new(),
        });
    }
    let dir = key_profile_dir(provider_id);
    let gateway = crate::live::project::agy::AgyProjection::of(settings, false);
    prepare_key_profile(&dir, &gateway)?;
    Ok(AgyLaunch {
        gemini_dir: Some(dir),
        model: None,
        key_mode: true,
        env: LAUNCH_CLEARED_ENV
            .iter()
            .map(|name| (*name, None))
            .collect(),
    })
}

fn prepare_key_profile(
    dir: &Path,
    gateway: &crate::live::project::agy::AgyProjection,
) -> Result<(), AppError> {
    let settings = dir.join("antigravity-cli").join("settings.json");
    write_patched(&settings, &key_profile_patch())?;
    prepare_private_config(&dir.join("config"), &customizations_dir(), gateway)
}

/// 读 `path`、打补丁，内容变了才写（0600）。
fn write_patched(path: &Path, patch: &JsonPatch) -> Result<(), AppError> {
    let pre = match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(AppError::io(path, error)),
    };
    let bytes = patch.apply(path, pre.as_deref()).map_err(AppError::from)?;
    if pre.as_deref() != Some(bytes.as_slice()) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
        }
        atomic_write_private(path, &bytes)?;
    }
    Ok(())
}

/// 私有目录的 `config`：共享 `~/.gemini/config` 里的每一项都链回去（MCP、Skills、插件、
/// 提示词照常共享），只有 `config.json` 是私有的一份：共享那份的内容，网关块换成这张卡的。
/// 旧版这里是整个目录的链接，第一次启动时换成真实目录。agy 自己在私有目录里建的东西不动。
fn prepare_private_config(
    private: &Path,
    shared: &Path,
    gateway: &crate::live::project::agy::AgyProjection,
) -> Result<(), AppError> {
    fs::create_dir_all(shared).map_err(|e| AppError::io(shared, e))?;
    if fs::symlink_metadata(private).is_ok_and(|meta| meta.file_type().is_symlink())
        || is_junction(private)
    {
        remove_link(private)?;
    }
    fs::create_dir_all(private).map_err(|e| AppError::io(private, e))?;

    // Hard links are ordinary files in metadata, so remember which entries this
    // profile owns. That lets later launches refresh replaced files and remove
    // stale links without overwriting files created by the user in the profile.
    let manifest = private
        .parent()
        .unwrap_or(private)
        .join(".cc-switch-managed-config-links.json");
    let managed: std::collections::HashSet<String> = match fs::read(&manifest) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| AppError::Config(format!("Invalid AGY link manifest: {error}")))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(error) => return Err(AppError::io(&manifest, error)),
    };
    let mut next_managed = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    for entry in fs::read_dir(shared).map_err(|e| AppError::io(shared, e))? {
        let entry = entry.map_err(|e| AppError::io(shared, e))?;
        let name = entry.file_name();
        if name == "config.json" {
            continue;
        }
        let name_text = name.to_string_lossy().into_owned();
        let target = entry.path();
        let link = private.join(&name);
        names.insert(name.clone());
        match fs::symlink_metadata(&link) {
            Ok(meta) if meta.file_type().is_symlink() || is_junction(&link) => {
                if fs::read_link(&link).ok().as_deref() == Some(target.as_path()) {
                    next_managed.insert(name_text);
                    continue;
                }
                remove_link(&link)?;
            }
            Ok(meta) if managed.contains(&name_text) => {
                if meta.is_dir() {
                    fs::remove_dir(&link).map_err(|error| AppError::io(&link, error))?;
                } else {
                    fs::remove_file(&link).map_err(|error| AppError::io(&link, error))?;
                }
            }
            Ok(_) => {
                log::warn!(
                    "agy key profile has its own {}, leaving it as is",
                    link.display()
                );
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(AppError::io(&link, error)),
        }
        if target.is_dir() {
            create_dir_link(&target, &link)?;
        } else {
            create_file_link(&target, &link)?;
        }
        next_managed.insert(name_text);
    }
    // Remove entries we previously linked but that no longer exist in the shared
    // customization directory. Also clean up legacy symbolic links without a manifest.
    for entry in fs::read_dir(private)
        .map_err(|e| AppError::io(private, e))?
        .flatten()
    {
        let link = entry.path();
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        let metadata = fs::symlink_metadata(&link).ok();
        if managed.contains(name_text.as_ref()) && !names.contains(&name) {
            if metadata
                .as_ref()
                .is_some_and(|meta| meta.is_dir() && !is_junction(&link))
            {
                fs::remove_dir(&link).map_err(|error| AppError::io(&link, error))?;
            } else {
                remove_link(&link)?;
            }
        } else if metadata
            .as_ref()
            .is_some_and(|meta| meta.file_type().is_symlink() || is_junction(&link))
            && !names.contains(&name)
        {
            remove_link(&link)?;
        }
    }
    let mut manifest_names: Vec<_> = next_managed.into_iter().collect();
    manifest_names.sort();
    let manifest_bytes =
        serde_json::to_vec(&manifest_names).map_err(|error| AppError::Config(error.to_string()))?;
    atomic_write_private(&manifest, &manifest_bytes)?;

    let shared_config = shared.join("config.json");
    let base = match fs::read(&shared_config) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(AppError::io(&shared_config, error)),
    };
    let own = private.join("config.json");
    // A private Key profile must not inherit the shared direct card's exclusive
    // CA setting. Supply the current live owner so direct_patch removes that
    // value without disturbing unrelated top-level user configuration.
    let previous = base
        .as_deref()
        .map(|bytes| {
            let document: Value = serde_json::from_slice(bytes)
                .map_err(|error| AppError::Config(format!("Invalid agy config.json: {error}")))?;
            let mut exclusive = serde_json::Map::new();
            if let Some(value) = document.get("caCertPath") {
                exclusive.insert("caCertPath".into(), value.clone());
            }
            Ok::<_, AppError>(crate::live::project::agy::AgyProjection {
                exclusive,
                ..Default::default()
            })
        })
        .transpose()?;
    let patch = crate::live::project::agy::direct_patch(previous.as_ref(), gateway);
    let bytes = patch.apply(&own, base.as_deref()).map_err(AppError::from)?;
    if fs::read(&own).ok().as_deref() != Some(bytes.as_slice()) {
        atomic_write_private(&own, &bytes)?;
    }
    Ok(())
}

#[cfg(windows)]
fn is_junction(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_junction(_path: &Path) -> bool {
    false
}

#[cfg(unix)]
fn create_file_link(target: &Path, link: &Path) -> Result<(), AppError> {
    std::os::unix::fs::symlink(target, link).map_err(|e| AppError::io(link, e))
}

/// Windows 建文件符号链接要开发者模式，失败时退回硬链接（同一个盘，普通用户也能建）。
#[cfg(windows)]
fn create_file_link(target: &Path, link: &Path) -> Result<(), AppError> {
    if std::os::windows::fs::symlink_file(target, link).is_ok() {
        return Ok(());
    }
    fs::hard_link(target, link).map_err(|e| AppError::io(link, e))
}

#[cfg(unix)]
pub fn create_dir_link(target: &Path, link: &Path) -> Result<(), AppError> {
    std::os::unix::fs::symlink(target, link).map_err(|e| AppError::io(link, e))
}

/// Windows 建符号链接要开发者模式，失败时退回目录联接（junction），普通用户也能建。
#[cfg(windows)]
pub fn create_dir_link(target: &Path, link: &Path) -> Result<(), AppError> {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return Ok(());
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| AppError::io(link, e))?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::Message(format!(
            "无法创建目录链接: {}",
            link.display()
        )))
    }
}

pub fn remove_link(link: &Path) -> Result<(), AppError> {
    // Windows 上目录符号链接和 junction 要按目录删；Unix 上符号链接按文件删。
    fs::remove_file(link)
        .or_else(|_| fs::remove_dir(link))
        .map_err(|e| AppError::io(link, e))
}

/// 会话页的恢复命令。Key 模式的会话在私有目录里，要带上同一个 `--gemini_dir`；Key 本身
/// 不进命令（命令会被显示和复制），一键恢复时由 [`crate::services::provider::agy_direct::key_resume_target`]
/// 认出私有目录再补上。
pub fn resume_command(gemini_dir: Option<&Path>, conversation: &str) -> String {
    match gemini_dir {
        Some(dir) => format!(
            "agy {} --conversation={conversation}",
            shell_word(&format!("--gemini_dir={}", dir.to_string_lossy()))
        ),
        None => format!("agy --conversation={conversation}"),
    }
}

/// shell 里的一个词：只含安全字符时原样写，否则加单引号。
fn shell_word(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '='));
    if plain {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

/// 在后台跑 agy（查额度、列模型）。Windows 正式版是 GUI 子系统，控制台程序作子进程时
/// 不带 `CREATE_NO_WINDOW` 会另弹一个黑色控制台窗口。
pub fn background_command(bin: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(bin);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    if let Some(url) = crate::proxy::http_client::get_current_proxy_url() {
        command.envs(crate::services::claude_account::login::global_proxy_env(
            &url,
            true,
            |key| std::env::var_os(key).is_some(),
        ));
    }
    // Only background probes disable self-updates; interactive terminals remain untouched.
    command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    command
}

/// Windows 上判断目标是否为原生 `.exe`（而不是 `.cmd` / `.bat` 包装脚本）。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_windows_native_exe(bin: &Path) -> bool {
    bin.extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

/// 隔离 Windows 后台 `.exe` 子进程的环境，防止 `agy` 经 `PATH` 或当前目录解析并拉起外部控制台程序。
/// `.cmd` / `.bat` 包装脚本可能依赖 `PATH` 查找底层二进制，仅禁止当前目录回退并保留原 `PATH`。
pub fn isolate_windows_background_exe(command: &mut tokio::process::Command, bin: &Path) {
    #[cfg(windows)]
    {
        command.env("NoDefaultCurrentDirectoryInExePath", "1");
        if is_windows_native_exe(bin) {
            command.env("PATH", "");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (command, bin);
    }
}

/// 将后台命令的工作目录固定到中性目录，避免继承主进程工作目录时触发额外的仓库探测子进程。
pub fn apply_neutral_current_dir(command: &mut tokio::process::Command) {
    let temp_dir = std::env::temp_dir();
    if temp_dir.is_dir() {
        command.current_dir(temp_dir);
        return;
    }
    let home_dir = get_home_dir();
    if home_dir.is_dir() {
        command.current_dir(home_dir);
    }
}

/// 定位真实的 `agy`：先 PATH，再常见安装目录，最后问一次登录 shell。
/// 从 Dock / Finder 启动时 PATH 只有系统目录，所以后两步不可省。
/// 旧版测试装的包装脚本永远不会被返回。
pub fn real_agy_bin() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let system_dirs = if cfg!(windows) {
        windows_agy_dirs(dirs::data_local_dir(), &get_home_dir())
    } else {
        unix_agy_dirs(&get_home_dir())
    };
    resolve_real_agy(
        &path_var,
        &get_home_dir(),
        &system_dirs,
        !cfg!(test) && cfg!(unix),
    )
}

/// Windows 上不在 PATH 里的安装位置（GUI 进程的 PATH 常缺用户级条目）：
/// install.ps1 装到 `%LOCALAPPDATA%\agy\bin`；只装了桌面版时 `agy.exe` 在
/// `%USERPROFILE%\.gemini\bin`，安装器不把它加进 PATH（#10105）。
fn windows_agy_dirs(local_data: Option<PathBuf>, home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = local_data
        .map(|dir| dir.join("agy").join("bin"))
        .into_iter()
        .collect();
    dirs.push(home.join(".gemini").join("bin"));
    dirs
}

/// Linux 上不在 PATH 里的安装位置：只装了桌面版时 `agy`
/// 在 `~/.gemini/bin`，桌面版不把它加进 PATH（#10162，与 Windows 的 #10105 同源）。
fn unix_agy_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/local/bin"),
        home.join(".gemini").join("bin"),
    ]
}

fn resolve_real_agy(
    path_var: &std::ffi::OsStr,
    home: &Path,
    system_dirs: &[PathBuf],
    probe_login_shell: bool,
) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(path_var)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();
    dirs.push(home.join(".local").join("bin"));
    dirs.extend(system_dirs.iter().cloned());
    let names: &[&str] = if cfg!(windows) {
        &["agy.exe"]
    } else {
        &["agy"]
    };
    for dir in dirs {
        for name in names {
            let candidate = dir.join(name);
            if is_real_binary(&candidate) {
                return Some(candidate);
            }
        }
    }
    if probe_login_shell {
        return login_shell_agy().filter(|found| is_real_binary(found));
    }
    None
}

fn is_real_binary(path: &Path) -> bool {
    if !path.is_file() || legacy::is_wrapper(path) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|meta| meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// 在登录 shell 里 `command -v agy`，限时 2 秒，避免用户的 rc 文件卡住界面。
fn login_shell_agy() -> Option<PathBuf> {
    use std::process::Stdio;
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty())?;
    let mut child = Command::new(shell)
        .args(["-l", "-c", "command -v agy"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match child.try_wait().ok()? {
            Some(status) if status.success() => break,
            Some(_) => return None,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(25)),
        }
    }
    let output = child.wait_with_output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(text.lines().rev().find(|l| !l.trim().is_empty())?.trim());
    path.is_absolute().then_some(path)
}

/// 撤掉 #8268 测试版装的启动器：`bin/agy` 包装脚本、带 Key 的 `env` 文件和各 shell
/// 启动文件里的 PATH 片段。只动带标记的内容。返回是否清掉过 `env`（说明当时可能写过
/// `modelProvider`，调用方要按新规则重写一次 settings.json）。
pub fn remove_legacy_launcher() -> Result<bool, AppError> {
    legacy::remove(&agy_dir(), &get_home_dir())
}

mod legacy {
    use super::*;

    pub(super) const WRAPPER_MARK: &str = "cc-switch-agy-wrapper";
    pub(super) const PATH_MARK: &str = "cc-switch agy wrapper";

    pub(super) fn remove(agy_dir: &Path, home: &Path) -> Result<bool, AppError> {
        let bin_dir = agy_dir.join("bin");
        let wrapper = bin_dir.join("agy");
        if wrapper.is_file() && is_wrapper(&wrapper) {
            fs::remove_file(&wrapper).map_err(|e| AppError::io(&wrapper, e))?;
        }
        // 目录为空才会删除；里面有别的东西时保持原样。
        let _ = fs::remove_dir(&bin_dir);
        let env = agy_dir.join("env");
        let had_env = is_marked_env(&env);
        if had_env {
            fs::remove_file(&env).map_err(|e| AppError::io(&env, e))?;
        }
        let block = path_entry_block(&bin_dir);
        for profile in shell_profiles(home) {
            remove_path_entry(&profile, &block)?;
        }
        Ok(had_env)
    }

    pub(super) fn is_wrapper(path: &Path) -> bool {
        head_contains(path, WRAPPER_MARK)
    }

    fn is_marked_env(path: &Path) -> bool {
        path.is_file() && head_contains(path, &format!("# {PATH_MARK}"))
    }

    fn head_contains(path: &Path, mark: &str) -> bool {
        use std::io::Read;
        let mut prefix = [0; 256];
        fs::File::open(path)
            .and_then(|mut file| file.read(&mut prefix))
            .map(|len| String::from_utf8_lossy(&prefix[..len]).contains(mark))
            .unwrap_or(false)
    }

    /// 可能被写入过 PATH 片段的所有 shell 配置文件。
    fn shell_profiles(home: &Path) -> Vec<PathBuf> {
        [
            ".zshenv",
            ".zprofile",
            ".zshrc",
            ".zlogin",
            ".bashrc",
            ".bash_profile",
            ".bash_login",
            ".profile",
        ]
        .into_iter()
        .map(|name| home.join(name))
        .collect()
    }

    pub(super) fn path_entry_block(bin_dir: &Path) -> String {
        format!(
            "\n# {PATH_MARK}\nexport PATH={}:\"$PATH\"\n",
            shell_quote(&bin_dir.to_string_lossy())
        )
    }

    /// 只删我们那个目录对应的整块，其余字节不动；只剩这块的文件当初是我们建的，整个删掉。
    fn remove_path_entry(profile: &Path, block: &str) -> Result<(), AppError> {
        if !profile.is_file() {
            return Ok(());
        }
        let existing = fs::read_to_string(profile).map_err(|e| AppError::io(profile, e))?;
        if !existing.contains(block) {
            return Ok(());
        }
        let next = existing.replace(block, "");
        if next.is_empty() {
            fs::remove_file(profile).map_err(|e| AppError::io(profile, e))
        } else {
            write_text_file(profile, &next)
        }
    }

    fn shell_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patched(patch: &JsonPatch, before: &str) -> Value {
        let bytes = patch
            .apply(Path::new("settings.json"), Some(before.as_bytes()))
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn agy_admin_and_user_gateways_block_native_login_without_changing_policy() {
        let dir = tempfile::tempdir().unwrap();
        let admin = dir.path().join("admin.json");
        let user = dir.path().join("config.json");
        let enabled = r#"{"gateway":{"enabled":true}}"#;
        fs::write(&user, enabled).unwrap();
        let conflict = validate_gateway_launch_at(&admin, &user, true)
            .unwrap_err()
            .to_string();
        validate_gateway_launch_at(&admin, &user, false).unwrap();
        fs::write(&admin, enabled).unwrap();
        let policy = validate_gateway_launch_at(&admin, &user, true)
            .unwrap_err()
            .to_string();
        assert_ne!(conflict, policy);
        assert!(validate_gateway_launch_at(&admin, &user, false).is_err());
        assert_eq!(fs::read_to_string(&admin).unwrap(), enabled);
        assert_eq!(fs::read_to_string(&user).unwrap(), enabled);
    }

    #[test]
    fn key_profile_patch_removes_legacy_model_overrides() {
        let doc = patched(
            &key_profile_patch(),
            r#"{"theme":"dark","model":"old","modelProvider":"gemini"}"#,
        );
        assert_eq!(doc, json!({"theme":"dark"}));
    }

    #[test]
    fn profile_dir_names_are_safe_and_stable() {
        assert_eq!(profile_dir_name("default"), "default");
        assert_eq!(profile_dir_name("3f2a-uuid_1.x"), "3f2a-uuid_1.x");
        for unsafe_id in ["", ".", "..", "a/b", "../x", "名字", "a b"] {
            let name = profile_dir_name(unsafe_id);
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
                "{name}"
            );
            assert_eq!(name, profile_dir_name(unsafe_id));
        }
        assert_ne!(profile_dir_name("a/b"), profile_dir_name("a_b"));
        // 名字落在会话目录上，算法变了会话就找不到了。
        assert_eq!(
            profile_dir_name("a/b"),
            format!("ab-{:016x}", fnv1a(b"a/b"))
        );
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::mode::{
        current::{provider_for, Purpose},
        operation::failpoint,
    };
    use crate::provider::Provider;
    use crate::services::provider::agy_direct;
    use crate::store::AppState;
    use serial_test::serial;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    struct HomeGuard(tempfile::TempDir, Option<std::ffi::OsString>);
    impl HomeGuard {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let previous = std::env::var_os("CC_SWITCH_TEST_HOME");
            std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());
            crate::settings::update_settings(Default::default())
                .expect("initialize settings for isolated test home");
            Self(dir, previous)
        }
        fn path(&self) -> &Path {
            self.0.path()
        }
    }
    impl Drop for HomeGuard {
        fn drop(&mut self) {
            failpoint::crash_at(None);
            match self.1.take() {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
            let _ = crate::settings::reload_settings();
        }
    }

    fn provider(id: &str, settings: Value, official: bool) -> Provider {
        let mut p = Provider::with_id(id.into(), id.into(), settings, None);
        if official {
            p.category = Some("official".into());
        }
        p
    }

    fn relay(id: &str) -> Provider {
        provider(
            id,
            json!({"env":{"GEMINI_API_KEY":"fixture","GOOGLE_GEMINI_BASE_URL":"https://example.test"},"config":{"model":{"name":"Gemini 3.1 Pro (High)"}}}),
            false,
        )
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                out.extend(walk(&path));
            } else if path.is_file() {
                out.push(path);
            }
        }
        out
    }

    #[test]
    #[serial]
    fn cards_never_write_the_real_settings_credentials_or_shell_files() {
        use crate::services::ProviderService;
        let home = HomeGuard::new();
        fs::create_dir_all(agy_dir()).unwrap();
        let original = r#"{"model":"Gemini 3.8 Flash (Medium)","theme":"dark"}"#;
        fs::write(settings_path(), original).unwrap();
        // Sibling Gemini files are never targets either.
        let sibling = home.path().join(".gemini/settings.json");
        fs::write(&sibling, "{\"keep\":true}").unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        let login = provider(
            "login",
            json!({"env":{},"config":{"model":{"name":"Gemini 3.1 Pro (High)"}}}),
            true,
        );
        let relay = relay("relay");
        for row in [&login, &relay] {
            assert!(ProviderService::add(&state, AppType::Agy, row.clone(), true).unwrap());
            ProviderService::switch(&state, AppType::Agy, &row.id).unwrap();
            assert_eq!(
                provider_for(&db, &AppType::Agy, Purpose::Direct)
                    .unwrap()
                    .as_deref(),
                Some(row.id.as_str())
            );
        }
        assert!(ProviderService::delete(&state, AppType::Agy, "login").is_err());
        ProviderService::switch(&state, AppType::Agy, "login").unwrap();
        assert_eq!(
            provider_for(&db, &AppType::Agy, Purpose::Direct)
                .unwrap()
                .as_deref(),
            Some("login")
        );

        prepare_launch(&relay.id, &relay.settings_config).unwrap();
        assert_eq!(fs::read_to_string(settings_path()).unwrap(), original);
        assert_eq!(fs::read_to_string(&sibling).unwrap(), "{\"keep\":true}");
        for file in walk(home.path()) {
            if file == key_profile_dir("relay").join("config/config.json") {
                continue;
            }
            let text = fs::read(&file).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&text).contains("fixture"),
                "key leaked into {}",
                file.display()
            );
        }
        assert!(!agy_dir().join("bin").exists());
        assert!(!agy_dir().join("env").exists());
        for name in [".zshenv", ".zprofile", ".zshrc", ".bashrc", ".profile"] {
            assert!(!home.path().join(name).exists());
        }
    }

    #[test]
    #[serial]
    fn key_launch_prepares_a_private_profile_linked_to_shared_config() {
        let _home = HomeGuard::new();
        let shared = customizations_dir();
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("mcp_config.json"), "{}").unwrap();
        fs::write(
            shared.join("config.json"),
            r#"{"caCertPath":"/account-a/custom-ca.pem","keep":"shared"}"#,
        )
        .unwrap();
        let prompt = crate::prompt_files::prompt_file_path(&AppType::Agy).unwrap();
        fs::write(&prompt, "rules").unwrap();
        let row = relay("relay");

        let launch = prepare_launch(&row.id, &row.settings_config).unwrap();
        let dir = key_profile_dir("relay");
        assert_eq!(launch.gemini_dir.as_deref(), Some(dir.as_path()));
        assert_eq!(
            launch.env,
            LAUNCH_CLEARED_ENV
                .iter()
                .map(|name| (*name, None))
                .collect::<Vec<_>>()
        );
        let private = dir.join("antigravity-cli/settings.json");
        let doc = read_json(&private);
        assert!(doc.get("modelProvider").is_none());
        assert!(doc.get("model").is_none());
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&private).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!String::from_utf8_lossy(&fs::read(&private).unwrap()).contains("fixture"));
        assert!(!dir.join("config").is_symlink());
        let gateway = dir.join("config/config.json");
        let private_gateway = read_json(&gateway);
        assert!(private_gateway.to_string().contains("fixture"));
        assert!(private_gateway.get("caCertPath").is_none());
        assert_eq!(private_gateway["keep"], "shared");
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(gateway).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::read_to_string(shared.join("config.json")).unwrap(),
            r#"{"caCertPath":"/account-a/custom-ca.pem","keep":"shared"}"#
        );
        assert!(dir.join("config/mcp_config.json").is_file());

        // A previously managed hard link must refresh after an atomic source
        // replacement and be removed when the shared customization disappears.
        let shared_file = shared.join("mcp_config.json");
        let private_file = dir.join("config/mcp_config.json");
        fs::remove_file(&private_file).unwrap();
        fs::hard_link(&shared_file, &private_file).unwrap();
        let replacement = shared.join("mcp_config.next");
        fs::write(&replacement, "{\"updated\":true}").unwrap();
        fs::remove_file(&shared_file).unwrap();
        fs::rename(&replacement, &shared_file).unwrap();
        let manifest = dir.join(".cc-switch-managed-config-links.json");
        fs::write(&manifest, r#"["mcp_config.json"]"#).unwrap();
        prepare_launch(&row.id, &row.settings_config).unwrap();
        assert_eq!(
            fs::read_to_string(&private_file).unwrap(),
            "{\"updated\":true}"
        );
        fs::remove_file(&shared_file).unwrap();
        prepare_launch(&row.id, &row.settings_config).unwrap();
        assert!(!private_file.exists());
        assert!(!fs::read_to_string(&manifest)
            .unwrap()
            .contains("mcp_config.json"));
        // The global prompt lives in the shared customization root, so the
        // private profile loads it too.
        assert_eq!(prompt, shared.join("AGENTS.md"));
        assert_eq!(
            fs::read_to_string(dir.join("config/AGENTS.md")).unwrap(),
            "rules"
        );

        // agy's own keys in the private settings survive later launches; a key
        // without an endpoint must clear any endpoint the user's shell exported.
        let mut doc = read_json(&private);
        doc["trustedWorkspaces"] = json!(["/w"]);
        fs::write(&private, serde_json::to_vec(&doc).unwrap()).unwrap();
        let google = provider(
            "relay",
            json!({"env":{"GEMINI_API_KEY":"fixture"},"config":{}}),
            false,
        );
        let launch = prepare_launch(&google.id, &google.settings_config).unwrap();
        assert!(launch.env.contains(&("GOOGLE_GEMINI_BASE_URL", None)));
        let doc = read_json(&private);
        assert_eq!(doc["trustedWorkspaces"][0], "/w");
        assert!(doc.get("model").is_none());
    }

    #[test]
    #[serial]
    #[cfg(feature = "session-monitor")]
    fn key_profile_sessions_are_listed_and_resume_with_their_provider() {
        let _home = HomeGuard::new();
        let db = Database::memory().unwrap();
        let row = relay("relay one");
        db.save_provider(&AppType::Agy, &row).unwrap();
        let launch = prepare_launch(&row.id, &row.settings_config).unwrap();
        let dir = launch.gemini_dir.unwrap();
        let logs = dir.join("antigravity-cli/brain/abc-123/.system_generated/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("transcript_full.jsonl"),
            r#"{"step_index":0,"type":"USER_INPUT","content":"hi"}"#,
        )
        .unwrap();

        let sessions = crate::session_manager::providers::agy::scan_sessions();
        assert_eq!(sessions.len(), 1);
        let command = sessions[0].resume_command.clone().unwrap();
        assert!(!command.contains("fixture"), "{command}");
        assert_eq!(command, resume_command(Some(&dir), "abc-123"));
        let (found, id) = agy_direct::key_resume_target(&db, &command)
            .unwrap()
            .unwrap();
        assert_eq!(found.id, "relay one");
        assert_eq!(id, "abc-123");
        // Login sessions and tampered ids are left to the plain command.
        assert!(
            agy_direct::key_resume_target(&db, "agy --conversation=abc-123")
                .unwrap()
                .is_none()
        );
        assert!(
            agy_direct::key_resume_target(&db, &format!("{command}; rm -rf /"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    #[serial]
    fn login_launch_uses_native_agy_without_a_private_profile() {
        let _home = HomeGuard::new();
        let row = provider(
            "login",
            json!({"env":{},"config":{"model":{"name":"Gemini 3.8 Flash (Low)"}}}),
            true,
        );
        let launch = prepare_launch(&row.id, &row.settings_config).unwrap();
        assert_eq!(launch.gemini_dir, None);
        assert_eq!(launch.model.as_deref(), Some("Gemini 3.8 Flash (Low)"));
        assert!(launch.env.is_empty());
        assert!(!key_profiles_root().exists());
        assert!(!settings_path().exists());
    }

    #[test]
    #[serial]
    fn existing_empty_agy_settings_are_not_imported() {
        let _home = HomeGuard::new();
        fs::create_dir_all(agy_dir()).unwrap();
        fs::write(settings_path(), r#"{"theme":"dark"}"#).unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        assert!(
            !crate::services::ProviderService::import_default_config(&state, AppType::Agy).unwrap()
        );
        assert!(db.get_all_providers(&AppType::Agy).unwrap().is_empty());

        // A stored provider is not applied by a full sync either.
        let blank = provider("blank", json!({"env":{},"config":{}}), false);
        db.save_provider(&AppType::Agy, &blank).unwrap();
        db.set_current_provider(&AppType::Agy, "blank").unwrap();
        let result = crate::services::ProviderService::sync_current_to_live(&state);
        if let Err(error) = &result {
            assert!(!error.to_string().contains("provider/agy"), "{error}");
        }
        assert_eq!(
            fs::read_to_string(settings_path()).unwrap(),
            r#"{"theme":"dark"}"#
        );
    }

    #[test]
    #[serial]
    fn missing_agy_settings_import_nothing_without_an_error() {
        // Only the desktop app installed: agy CLI never wrote settings.json.
        let _home = HomeGuard::new();
        assert!(!settings_path().exists());
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        assert!(
            !crate::services::ProviderService::import_default_config(&state, AppType::Agy).unwrap()
        );
        assert!(db.get_all_providers(&AppType::Agy).unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn settings_with_a_model_are_still_imported() {
        let _home = HomeGuard::new();
        fs::create_dir_all(agy_dir()).unwrap();
        fs::write(settings_path(), r#"{"model":"Gemini 3.8 Flash (High)"}"#).unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        assert!(
            crate::services::ProviderService::import_default_config(&state, AppType::Agy).unwrap()
        );
        // The key never lives in a file, so anything imported is agy's own login.
        let imported = db
            .get_provider_by_id("default", &AppType::Agy)
            .unwrap()
            .unwrap();
        assert_eq!(imported.category.as_deref(), Some("official"));
        assert!(agy_direct::is_official(&imported));
    }

    #[test]
    #[serial]
    fn agy_add_switch_delete_aggregated_and_detach_never_deadlock_and_keep_consistency() {
        use crate::services::ProviderService;
        use std::sync::mpsc;
        use std::time::Duration;

        fn run_with_watchdog<F, R>(label: &str, f: F) -> R
        where
            F: FnOnce() -> R + Send + 'static,
            R: Send + 'static,
        {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(f());
            });
            rx.recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("{label} timed out (possible duplicate lock deadlock)"))
        }

        let _home = HomeGuard::new();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        let first = relay("relay-a");
        let second = relay("relay-b");
        let third = relay("relay-c");

        let s1 = state.clone();
        run_with_watchdog("add first agy", move || {
            ProviderService::add(&s1, AppType::Agy, first, false).unwrap();
        });
        let s2 = state.clone();
        run_with_watchdog("add second agy", move || {
            ProviderService::add(&s2, AppType::Agy, second, false).unwrap();
        });
        let s3 = state.clone();
        run_with_watchdog("add third agy", move || {
            ProviderService::add(&s3, AppType::Agy, third, false).unwrap();
        });

        ProviderService::switch(&state, AppType::Agy, "relay-a").unwrap();
        let s_enter = state.clone();
        run_with_watchdog("enter stack", move || {
            use crate::mode::controller::{enter_with_route, set_stack_member};
            crate::block_on(async {
                let mut config = s_enter.db.get_global_proxy_config().await.unwrap();
                config.listen_port = std::net::TcpListener::bind("127.0.0.1:0")
                    .unwrap()
                    .local_addr()
                    .unwrap()
                    .port();
                s_enter.db.update_global_proxy_config(config).await.unwrap();
                enter_with_route(&s_enter, &AppType::Agy, true, Some("relay-a"))
                    .await
                    .unwrap();
                for id in ["relay-b", "relay-c"] {
                    set_stack_member(&s_enter, &AppType::Agy, id, true)
                        .await
                        .unwrap();
                }
            });
        });

        let s_del_member = state.clone();
        run_with_watchdog("delete aggregated agy card", move || {
            ProviderService::delete(&s_del_member, AppType::Agy, "relay-b").unwrap();
        });
        let s_del_other = state.clone();
        run_with_watchdog("delete another aggregated agy card", move || {
            ProviderService::delete(&s_del_other, AppType::Agy, "relay-c").unwrap();
        });
        let s_detach = state.clone();
        run_with_watchdog("detach_all", move || {
            crate::block_on(crate::mode::controller::detach_all_checked(&s_detach)).unwrap();
        });

        assert!(db
            .get_provider_by_id("relay-b", &AppType::Agy)
            .unwrap()
            .is_none());
        assert!(db
            .get_provider_by_id("relay-c", &AppType::Agy)
            .unwrap()
            .is_none());
        assert_eq!(
            provider_for(&db, &AppType::Agy, Purpose::Direct)
                .unwrap()
                .as_deref(),
            Some("relay-a")
        );
        let live = read_json(&gateway_config_path());
        assert_eq!(live["gateway"]["enabled"], json!(true));
    }

    #[test]
    #[serial]
    fn failed_agy_gateway_add_does_not_orphan_native_login_card() {
        use crate::services::ProviderService;

        let _home = HomeGuard::new();
        // Force config.json write failure by creating a directory at gateway_config_path().
        fs::create_dir_all(gateway_config_path()).unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        let err = ProviderService::add(&state, AppType::Agy, relay("bad-gw"), true).unwrap_err();
        assert!(!err.to_string().is_empty());
        assert!(
            db.get_all_providers(&AppType::Agy).unwrap().is_empty(),
            "failed gateway add must not orphan agy-official"
        );
    }

    #[test]
    #[serial]
    fn failed_agy_import_can_retry_without_losing_the_original_gateway() {
        use crate::services::ProviderService;

        let _home = HomeGuard::new();
        fs::create_dir_all(customizations_dir()).unwrap();
        let original = json!({"gateway": {
            "enabled": true, "apiKey": "fixture", "url": "https://example.test", "wireProtocol": "genai"
        }});
        fs::write(gateway_config_path(), original.to_string()).unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        let app = AppType::Agy;
        for failure in [
            "INSERT ON providers WHEN NEW.id = 'default'",
            "INSERT ON providers WHEN NEW.id = 'agy-official'",
            "UPDATE OF is_current ON providers WHEN NEW.is_current = 1",
        ] {
            db.conn
                .lock()
                .unwrap()
                .execute_batch(&format!(
                    "CREATE TRIGGER fail_import BEFORE {failure}
                 BEGIN SELECT RAISE(FAIL, 'import unavailable'); END;"
                ))
                .unwrap();
            let error = ProviderService::import_default_config(&state, app.clone()).unwrap_err();
            assert!(error.to_string().contains("import unavailable"), "{error}");
            assert!(
                ProviderService::should_import_default_config_on_startup(&state, &app).unwrap()
            );
            assert!(provider_for(&db, &app, Purpose::Direct).unwrap().is_none());
            assert_eq!(read_json(&gateway_config_path()), original);
            db.conn
                .lock()
                .unwrap()
                .execute_batch("DROP TRIGGER fail_import")
                .unwrap();
        }
        assert!(ProviderService::import_default_config(&state, app.clone()).unwrap());
        assert_eq!(
            db.get_current_provider(&app).unwrap().as_deref(),
            Some("default")
        );
        assert!(db.provider_exists("agy-official", &app).unwrap());
        assert_eq!(read_json(&gateway_config_path()), original);
    }

    #[cfg(unix)]
    /// 造一份 #8268 测试版留下的现场。
    fn legacy_install(home: &Path) -> PathBuf {
        let bin = agy_dir().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(
            bin.join("agy"),
            format!("#!/bin/sh\n# {}\nexec agy \"$@\"\n", legacy::WRAPPER_MARK),
        )
        .unwrap();
        fs::write(
            agy_dir().join("env"),
            format!("# {}\nGEMINI_API_KEY='fixture'\n", legacy::PATH_MARK),
        )
        .unwrap();
        let block = legacy::path_entry_block(&bin);
        fs::write(
            home.join(".zshenv"),
            format!("# user\nexport KEEP=1\n{block}"),
        )
        .unwrap();
        fs::write(home.join(".zshrc"), &block).unwrap();
        fs::write(
            home.join(".profile"),
            format!("# user without newline{block}"),
        )
        .unwrap();
        bin
    }

    #[test]
    #[serial]
    #[cfg(unix)]
    fn legacy_launcher_cleanup_removes_only_marked_content() {
        let home = HomeGuard::new();
        let bin = legacy_install(home.path());
        assert!(remove_legacy_launcher().unwrap());
        assert!(!bin.exists());
        assert!(!agy_dir().join("env").exists());
        assert_eq!(
            fs::read_to_string(home.path().join(".zshenv")).unwrap(),
            "# user\nexport KEEP=1\n"
        );
        assert!(!home.path().join(".zshrc").exists(), "file we created");
        assert_eq!(
            fs::read_to_string(home.path().join(".profile")).unwrap(),
            "# user without newline"
        );
        // Idempotent.
        assert!(!remove_legacy_launcher().unwrap());
    }

    #[test]
    #[serial]
    #[cfg(unix)]
    fn legacy_cleanup_never_touches_unmanaged_files() {
        let home = HomeGuard::new();
        let bin = agy_dir().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("agy"), "#!/bin/sh\necho user script\n").unwrap();
        fs::write(agy_dir().join("env"), "GEMINI_API_KEY=mine\n").unwrap();
        let foreign = format!(
            "export PATH=\"$HOME/x:$PATH\"\n# my own note about {}\n\n# {}\nexport PATH='/some/other/bin':\"$PATH\"\n",
            legacy::PATH_MARK,
            legacy::PATH_MARK
        );
        fs::write(home.path().join(".zshenv"), &foreign).unwrap();
        assert!(!remove_legacy_launcher().unwrap());
        assert!(bin.join("agy").exists());
        assert!(agy_dir().join("env").exists());
        assert_eq!(
            fs::read_to_string(home.path().join(".zshenv")).unwrap(),
            foreign
        );
    }

    #[test]
    #[serial]
    #[cfg(unix)]
    fn legacy_migration_rewrites_settings_back_to_login_mode() {
        let home = HomeGuard::new();
        legacy_install(home.path());
        fs::write(
            settings_path(),
            r#"{"modelProvider":"gemini","model":"Gemini 3.1 Pro (High)"}"#,
        )
        .unwrap();
        let db = Database::memory().unwrap();
        agy_direct::migrate_legacy_launcher(&db).unwrap();
        let doc = read_json(&settings_path());
        assert!(doc.get("modelProvider").is_none());
        assert_eq!(doc["model"], "Gemini 3.1 Pro (High)");
        assert!(!agy_dir().join("env").exists());

        // Without a legacy install nothing is touched, not even a stray modelProvider.
        let untouched = r#"{"modelProvider":"gemini"}"#;
        fs::write(settings_path(), untouched).unwrap();
        agy_direct::migrate_legacy_launcher(&db).unwrap();
        assert_eq!(fs::read_to_string(settings_path()).unwrap(), untouched);
    }

    #[cfg(unix)]
    fn fake_agy(dir: &Path) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join("agy");
        fs::write(&path, "#!/bin/sh\nprintf 'real:%s\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    #[cfg(unix)]
    fn resolver_searches_common_dirs_when_the_gui_path_is_minimal() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let gui_path = std::ffi::OsString::from("/usr/bin:/bin:/usr/sbin:/sbin");
        let brew = tmp.path().join("brew");

        // Nothing installed: no fabricated ~/.local/bin/agy fallback.
        assert_eq!(
            resolve_real_agy(&gui_path, &home, std::slice::from_ref(&brew), false),
            None
        );
        let found = fake_agy(&brew);
        assert_eq!(
            resolve_real_agy(&gui_path, &home, std::slice::from_ref(&brew), false),
            Some(found)
        );
        // ~/.local/bin wins over system dirs.
        let local = fake_agy(&home.join(".local/bin"));
        assert_eq!(
            resolve_real_agy(&gui_path, &home, &[brew], false),
            Some(local)
        );
    }

    #[test]
    #[cfg(unix)]
    fn resolver_finds_desktop_only_agy_in_gemini_bin() {
        // 只装了桌面版：agy 在 ~/.gemini/bin，GUI 的 PATH 里没有（#10162）。
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let gui_path = std::ffi::OsString::from("/usr/bin:/bin:/usr/sbin:/sbin");
        let dirs = vec![home.join(".gemini").join("bin")];
        let desktop = fake_agy(&dirs[0]);
        assert_eq!(
            resolve_real_agy(&gui_path, &home, &dirs, false),
            Some(desktop)
        );
        // 另装了 CLI 时官方位置 ~/.local/bin 优先。
        let local = fake_agy(&home.join(".local/bin"));
        assert_eq!(
            resolve_real_agy(&gui_path, &home, &dirs, false),
            Some(local)
        );
    }

    #[test]
    #[cfg(unix)]
    fn resolver_skips_legacy_wrappers_and_non_executables() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let wrapper_dir = tmp.path().join("wrapper");
        fs::create_dir_all(&wrapper_dir).unwrap();
        fs::write(
            wrapper_dir.join("agy"),
            format!("#!/bin/sh\n# {}\n", legacy::WRAPPER_MARK),
        )
        .unwrap();
        fs::set_permissions(wrapper_dir.join("agy"), fs::Permissions::from_mode(0o755)).unwrap();
        let plain = tmp.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("agy"), "binary").unwrap();
        let real_dir = tmp.path().join("real");
        let real = fake_agy(&real_dir);
        let path = std::env::join_paths([&wrapper_dir, &plain, &real_dir]).unwrap();
        assert_eq!(resolve_real_agy(&path, &home, &[], false), Some(real));
    }
}

pub fn validate_settings(settings: &Value) -> Result<(), AppError> {
    // 只验证基本结构，不强制要求 GEMINI_API_KEY
    // 如果有 env 字段，验证它是一个对象
    if let Some(env) = settings.get("env") {
        if !env.is_object() {
            return Err(AppError::localized(
                "agy.validation.invalid_env",
                "Antigravity 配置格式错误: env 必须是对象",
                "Antigravity config invalid: env must be an object",
            ));
        }
    }

    // 如果有 config 字段，验证它是对象或 null
    if let Some(config) = settings.get("config") {
        if !(config.is_object() || config.is_null()) {
            return Err(AppError::localized(
                "agy.validation.invalid_config",
                "Antigravity 配置格式错误: config 必须是对象",
                "Antigravity config invalid: config must be an object",
            ));
        }
    }

    Ok(())
}

mod desktop;
pub use desktop::{desktop_launch_target, desktop_status, AgyDesktopStatus};
