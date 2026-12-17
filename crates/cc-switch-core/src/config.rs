use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::error::AppError;

/// 获取用户主目录，带回退和日志
///
/// ## Windows 注意事项
///
/// - `dirs::home_dir()` 在 Windows 上使用 `SHGetKnownFolderPath(FOLDERID_Profile)`，
///   返回的是真实用户目录（类似 `C:\\Users\\Alice`），与 v3.10.2 行为一致。
/// - 不要直接使用 `HOME` 环境变量：它可能由 Git/Cygwin/MSYS 等第三方工具注入，
///   且不一定等于用户目录，可能导致 `.cc-switch/cc-switch.db` 路径变化，从而“看起来像数据丢失”。
///
/// ## 测试隔离
///
/// 为了让 Windows CI/本地测试能稳定隔离真实用户数据，可通过 `CC_SWITCH_TEST_HOME`
/// 显式覆盖 home dir（仅用于测试/调试场景）。
pub fn get_home_dir() -> PathBuf {
    if let Some(home) = test_home_override() {
        return home;
    }

    dirs::home_dir().unwrap_or_else(|| {
        log::warn!("无法获取用户主目录，回退到当前目录");
        PathBuf::from(".")
    })
}

/// 检测路径是否为 WSL 网络路径（如 \\wsl$\Ubuntu\... 或 \\wsl.localhost\Ubuntu\...）
/// 注意：仅检测直接 UNC 路径，映射磁盘符（如 Z: -> \\wsl$\...）无法检测
#[cfg(windows)]
pub fn is_wsl_path(path: &Path) -> bool {
    use std::path::Prefix;
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        match prefix.kind() {
            Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => {
                let s = server.to_string_lossy();
                s.eq_ignore_ascii_case("wsl$") || s.eq_ignore_ascii_case("wsl.localhost")
            }
            _ => false,
        }
    } else {
        false
    }
}

#[cfg(not(windows))]
pub fn is_wsl_path(_path: &Path) -> bool {
    false
}

/// 临时目录在 WSL 共享路径上时（WSL2 夜间测试），SQLite 拿不到文件锁，
/// 在磁盘上建 SQLite 夹具的测试只能跳过。
#[cfg(any(test, feature = "test-support"))]
pub fn sqlite_unsupported_in_temp_dir() -> bool {
    let temp = std::env::temp_dir();
    let unsupported = is_wsl_path(&temp);
    if unsupported {
        eprintln!(
            "temp dir {} is a WSL share where SQLite cannot lock; skipping",
            temp.display()
        );
    }
    unsupported
}

/// `CC_SWITCH_TEST_HOME` 的覆盖值（测试/调试用的 home 覆盖）。
///
/// 返回 `Some` 即表示显式覆盖生效——此时任何基于“库里有没有 db”的启发式回退
/// 都不该再介入，否则测试会被引导到真实用户数据上。
///
/// 用 `var_os` 而非 `var`：非 Unicode 的取值只应让路径变 lossy，而不该让
/// “覆盖是否存在”的判断失效、进而退回真实用户目录。
fn test_home_override() -> Option<PathBuf> {
    let raw = std::env::var_os("CC_SWITCH_TEST_HOME")?;
    // to_string_lossy 的结果必须先绑住，否则 trim 借的是一个已释放的临时值。
    let lossy = raw.to_string_lossy();
    let trimmed = lossy.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

/// 获取 Claude Code 配置目录路径
pub fn get_claude_config_dir() -> PathBuf {
    if let Some(custom) = crate::settings::get_override_dir(&crate::app_config::AppType::Claude) {
        return custom;
    }

    get_home_dir().join(".claude")
}

/// 默认 Claude MCP 配置文件路径 (~/.claude.json)
pub fn get_default_claude_mcp_path() -> PathBuf {
    get_home_dir().join(".claude.json")
}

fn normalize_path_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Normal(part) => normalized.push(part),
            Component::RootDir | Component::Prefix(_) => normalized.push(component.as_os_str()),
        }
    }

    normalized
}

fn comparable_path_key(path: &Path) -> String {
    let mut key = normalize_path_lexically(path).to_string_lossy().to_string();

    #[cfg(windows)]
    {
        key = key.replace('\\', "/");
    }

    while key.len() > 1 && key.ends_with('/') {
        key.pop();
    }

    #[cfg(windows)]
    {
        key.make_ascii_lowercase();
    }

    key
}

fn path_eq_lexical(left: &Path, right: &Path) -> bool {
    comparable_path_key(left) == comparable_path_key(right)
}

/// Returns true when `path` is lexically contained within `base`.
///
/// Both paths are normalized lexically (without hitting the filesystem), so
/// this works for non-existent paths. It is **not** a symlink defense: a
/// symlink inside `base` can still lead a resolved path outside it. Callers
/// that go on to open the file must canonicalize the existing path and
/// re-verify containment (see `resolve_cc_switch_catalog_path`).
/// On Windows the comparison is case-insensitive.
pub fn path_is_within(base: &Path, path: &Path) -> bool {
    let base_key = comparable_path_key(base);
    let path_key = comparable_path_key(path);

    if path_key == base_key {
        return true;
    }

    let prefix = format!("{base_key}/");
    path_key.starts_with(&prefix)
}

#[cfg(windows)]
fn derive_wsl_default_mcp_path(dir: &Path) -> Option<PathBuf> {
    use std::path::Prefix;

    let normalized = normalize_path_lexically(dir);
    let mut components = normalized.components();
    let prefix = match components.next()? {
        Component::Prefix(prefix) => prefix,
        _ => return None,
    };

    let server = match prefix.kind() {
        Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => server.to_string_lossy(),
        _ => return None,
    };

    if !server.eq_ignore_ascii_case("wsl$") && !server.eq_ignore_ascii_case("wsl.localhost") {
        return None;
    }

    let mut parts = Vec::new();
    for component in components {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }

    let is_wsl_home_default =
        parts.len() == 3 && parts[0] == "home" && !parts[1].is_empty() && parts[2] == ".claude";
    let is_wsl_root_default = parts.len() == 2 && parts[0] == "root" && parts[1] == ".claude";

    if is_wsl_home_default || is_wsl_root_default {
        return normalized
            .parent()
            .map(|parent| parent.join(".claude.json"));
    }

    None
}

/// Derive the WSL-side home directory from a WSL UNC path inside a user's
/// home: `\\wsl$\<distro>\home\<user>\...` -> `\\wsl$\<distro>\home\<user>`,
/// and `\\wsl.localhost\<distro>\root\...` -> `\\wsl.localhost\<distro>\root`.
/// Returns None for non-WSL paths and for WSL paths outside a home directory
/// (e.g. `\\wsl$\<distro>\etc`), where no home can be derived safely.
#[cfg(windows)]
pub fn derive_wsl_home_dir(dir: &Path) -> Option<PathBuf> {
    use std::path::Prefix;

    let normalized = normalize_path_lexically(dir);
    let mut components = normalized.components();
    let prefix = match components.next()? {
        Component::Prefix(prefix) => prefix,
        _ => return None,
    };

    let server = match prefix.kind() {
        Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => server.to_string_lossy(),
        _ => return None,
    };

    if !server.eq_ignore_ascii_case("wsl$") && !server.eq_ignore_ascii_case("wsl.localhost") {
        return None;
    }

    let mut parts = Vec::new();
    for component in components {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }

    let home_len = match parts.as_slice() {
        [home, user, ..] if home == "home" && !user.is_empty() => 2,
        [root, ..] if root == "root" => 1,
        _ => return None,
    };

    // Rebuild prefix + root + the first `home_len` components.
    let mut home_dir = PathBuf::new();
    let mut normal_seen = 0usize;
    for component in normalized.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => home_dir.push(component.as_os_str()),
            Component::Normal(_) if normal_seen < home_len => {
                home_dir.push(component.as_os_str());
                normal_seen += 1;
            }
            _ => break,
        }
    }
    Some(home_dir)
}

fn default_mcp_path_for_config_dir(dir: &Path) -> Option<PathBuf> {
    let default_config_dir = get_home_dir().join(".claude");
    if path_eq_lexical(dir, &default_config_dir) {
        return Some(get_default_claude_mcp_path());
    }

    #[cfg(windows)]
    {
        if let Some(path) = derive_wsl_default_mcp_path(dir) {
            return Some(path);
        }
    }

    None
}

fn derive_mcp_path_from_override(dir: &Path) -> PathBuf {
    dir.join(".claude.json")
}

/// 获取 Claude MCP 配置文件路径
pub fn get_claude_mcp_path() -> PathBuf {
    if let Some(custom_dir) = crate::settings::get_override_dir(&crate::app_config::AppType::Claude)
    {
        if let Some(path) = default_mcp_path_for_config_dir(&custom_dir) {
            return path;
        }
        return derive_mcp_path_from_override(&custom_dir);
    }
    get_default_claude_mcp_path()
}

/// 获取 Claude Code 主配置文件路径
pub fn get_claude_settings_path() -> PathBuf {
    let dir = get_claude_config_dir();
    let settings = dir.join("settings.json");
    if settings.exists() {
        return settings;
    }
    // 兼容旧版命名：若存在旧文件则继续使用
    let legacy = dir.join("claude.json");
    if legacy.exists() {
        return legacy;
    }
    // 默认新建：回落到标准文件名 settings.json（不再生成 claude.json）
    settings
}

/// 应用配置目录覆盖（GUI 注入；CLI/测试不设则用默认 ~/.cc-switch）。
/// RwLock 而非 OnceLock：GUI 在设置里改了路径后要能刷新，旧的 set-once
/// 语义会让改路径失效。
static CONFIG_DIR_OVERRIDE: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

/// 供前端注入配置目录覆盖；可重复设置，后一次覆盖前一次。
pub fn set_app_config_dir_override(path: PathBuf) {
    if let Ok(mut guard) = CONFIG_DIR_OVERRIDE.write() {
        *guard = Some(path);
    }
}

/// 清除配置目录覆盖（用户在设置里删掉自定义路径时调用），回落到默认
/// ~/.cc-switch。没有这个，删路径后核心会一直沿用旧覆盖。
pub fn clear_app_config_dir_override() {
    if let Ok(mut guard) = CONFIG_DIR_OVERRIDE.write() {
        *guard = None;
    }
}

// ---------------------------------------------------------------------------
// 配置目录来源（GUI / CLI 共用一份）
//
// GUI 把用户选的目录写在 Tauri Store（`app_paths.json`）里，CLI 以前只认
// `$HOME/.cc-switch`，于是同一台机器上两端会打开两份数据库、两份备份。
// 这里把「Store 在哪、键叫什么、值怎么解析」下沉到核心，两个前端共用，
// 保证默认目录与覆盖目录只有一个来源。
// ---------------------------------------------------------------------------

/// Tauri Store 文件名（`tauri_plugin_store` 的路径由 [`tauri_store_dir`] 决定）。
pub const APP_PATHS_STORE_FILE: &str = "app_paths.json";

/// Store 里保存配置目录覆盖的键名。
pub const APP_CONFIG_DIR_STORE_KEY: &str = "app_config_dir_override";

/// 显式覆盖配置目录的环境变量，优先级高于 Store；CLI/TUI/便携版用它。
pub const APP_CONFIG_DIR_ENV: &str = "CC_SWITCH_CONFIG_DIR";

/// 覆盖 Store 所在目录的环境变量（测试、便携版、非标准安装布局用）。
pub const STORE_DIR_ENV: &str = "CC_SWITCH_STORE_DIR";

/// 应用标识，必须与 `src-tauri/tauri.conf.json` 的 `identifier` 一致：
/// Tauri v2 的 app config dir 就是 `<平台配置目录>/<identifier>`。
pub const APP_IDENTIFIER: &str = "com.ccswitch.desktop";

/// Tauri v2 的 app config dir：Linux 用 XDG config，macOS/Windows 用 data dir
/// （`~/Library/Application Support` / `%APPDATA%`），末尾拼 bundle identifier。
pub fn tauri_store_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(STORE_DIR_ENV) {
        let dir = PathBuf::from(dir);
        if !dir.as_os_str().is_empty() {
            return Some(dir);
        }
    }
    let base = if cfg!(target_os = "linux") {
        dirs::config_dir()
    } else {
        dirs::data_dir()
    };
    base.map(|base| base.join(APP_IDENTIFIER))
}

/// 解析 Store 里的原始字符串：去空白、支持 `~`、目录必须存在。
/// 返回 None 表示「按未配置处理」，调用方不要当成错误路径继续用。
pub fn parse_app_config_dir_override(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = crate::settings::resolve_override_path(trimmed);
    if !path.exists() {
        log::warn!(
            "配置目录覆盖指向的路径不存在，按未配置处理: {}",
            path.display()
        );
        return None;
    }
    Some(path)
}

/// 读取 Store 里配置的目录覆盖（只读，不改变进程内生效目录）。
pub fn read_app_config_dir_override_from_store() -> Option<PathBuf> {
    let store_path = tauri_store_dir()?.join(APP_PATHS_STORE_FILE);
    let text = std::fs::read_to_string(&store_path).ok()?;
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => {
            log::warn!("解析 {} 失败，忽略目录覆盖: {e}", store_path.display());
            return None;
        }
    };
    let raw = value.get(APP_CONFIG_DIR_STORE_KEY)?.as_str()?.to_string();
    parse_app_config_dir_override(&raw)
}

/// 解析 `CC_SWITCH_CONFIG_DIR`。GUI 与 CLI 都必须先问这里再问 Store，
/// 否则同一个环境变量只对其中一个进程生效，两端又会各开一份数据库。
pub fn app_config_dir_override_from_env() -> Option<PathBuf> {
    let raw = std::env::var(APP_CONFIG_DIR_ENV).ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let resolved = parse_app_config_dir_override(&raw);
    if resolved.is_none() {
        log::warn!("{APP_CONFIG_DIR_ENV}={raw} 不是可用的已存在目录，忽略；退回 Store / 默认目录");
    }
    resolved
}

/// 启动阶段决定配置目录覆盖：环境变量优先，其次 GUI 的 Store。
///
/// 只应在进程启动、打开数据库之前调用一次（GUI 在 Tauri setup 里、CLI 在
/// `Database::init` 之前）。运行中改目录不在这里生效，免得数据库还连着旧
/// 目录、新文件却写到新目录。
pub fn apply_startup_app_config_dir_override() -> Option<PathBuf> {
    let resolved =
        app_config_dir_override_from_env().or_else(read_app_config_dir_override_from_store);

    // 没有配置就保持现状（进程启动时本来就是 None），不主动清掉别人设好的值。
    if let Some(dir) = &resolved {
        log::info!("配置目录覆盖生效: {}", dir.display());
        set_app_config_dir_override(dir.clone());
        // 改了目录后旧 settings.json 还留在原目录；不搬一次，升级/切换目录的用户
        // 会看到设置全部回默认（数据库在覆盖目录里有，settings.json 没有）。
        crate::settings::AppSettings::migrate_legacy_settings_file_if_needed();
    }
    resolved
}

/// 获取应用配置目录路径 (~/.cc-switch)
pub fn get_app_config_dir() -> PathBuf {
    if let Ok(guard) = CONFIG_DIR_OVERRIDE.read() {
        if let Some(custom) = guard.clone() {
            return custom;
        }
    }

    let default_dir = get_home_dir().join(".cc-switch");

    // 兼容 v3.10.3：当用户环境存在 `HOME` 且与真实用户目录不同，
    // v3.10.3 可能在 `HOME/.cc-switch/` 下创建/使用了数据库。
    // 这里仅在“默认位置没有数据库”时回退到旧位置，避免再次出现“供应商消失”问题，
    // 同时也避免新安装因为 `HOME` 被设置而写入非预期路径。
    //
    // `CC_SWITCH_TEST_HOME` 是测试用的显式 home 覆盖，必须在这里短路：测试的临时
    // 目录本来就不带 cc-switch.db，若不先返回，下面的 HOME 回退会把测试指向真实
    // 用户库（Windows 上 runner 的 HOME 下常常确实有该 db），既污染用户数据，又让
    // 隔离测试读到别人写的状态而失败。
    #[cfg(windows)]
    if test_home_override().is_some() {
        return default_dir;
    }

    #[cfg(windows)]
    {
        let default_db = default_dir.join("cc-switch.db");
        if !default_db.exists() {
            if let Ok(home_env) = std::env::var("HOME") {
                let trimmed = home_env.trim();
                if !trimmed.is_empty() {
                    let legacy_dir = PathBuf::from(trimmed).join(".cc-switch");
                    if legacy_dir.join("cc-switch.db").exists() {
                        log::info!(
                            "Detected v3.10.3 legacy database at {}, using it instead of {}",
                            legacy_dir.display(),
                            default_dir.display()
                        );
                        return legacy_dir;
                    }
                }
            }
        }
    }

    default_dir
}

pub fn ensure_app_config_dir(path: &Path) -> Result<(), AppError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(target_os = "linux")]
    if path == get_home_dir().join(".cc-switch") {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .map_err(|error| AppError::io(path, error))
}

/// 获取应用配置文件路径
pub fn get_app_config_path() -> PathBuf {
    get_app_config_dir().join("config.json")
}

/// 读取 JSON 配置文件
pub fn read_json_file<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<T, AppError> {
    if !path.exists() {
        return Err(AppError::Config(format!("文件不存在: {}", path.display())));
    }

    let content = fs::read_to_string(path).map_err(|e| AppError::io(path, e))?;

    serde_json::from_str(&content).map_err(|e| AppError::json(path, e))
}

/// 递归排序 JSON 对象的键（按字母顺序），确保序列化输出是确定性的
fn sort_json_keys(mut value: Value) -> Value {
    value.sort_all_objects();
    value
}

/// 写入 JSON 配置文件并返回实际写入的字节。
pub fn write_json_file_with_contents<T: Serialize>(
    path: &Path,
    data: &T,
) -> Result<Vec<u8>, AppError> {
    // 确保目录存在
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    }

    let contents = sorted_json_bytes(data)?;
    atomic_write(path, &contents)?;
    Ok(contents)
}

pub fn sorted_json_bytes<T: Serialize>(data: &T) -> Result<Vec<u8>, AppError> {
    let value = serde_json::to_value(data).map_err(|e| AppError::JsonSerialize { source: e })?;
    serde_json::to_vec_pretty(&sort_json_keys(value))
        .map_err(|e| AppError::JsonSerialize { source: e })
}

/// 写入 JSON 配置文件（键按字母排序，确保确定性输出）
pub fn write_json_file<T: Serialize>(path: &Path, data: &T) -> Result<(), AppError> {
    write_json_file_with_contents(path, data).map(|_| ())
}

/// 同 [`write_json_file`]，用于含凭据的 live 文件（Codex `auth.json`、Claude Code
/// `settings.json`）：Unix 下新文件和替换文件都是 0600。普通写入新建文件时按 umask
/// 落成 0644，Key 就对同机其他用户可读。
pub fn write_json_file_private<T: Serialize>(path: &Path, data: &T) -> Result<(), AppError> {
    atomic_write_private(path, &sorted_json_bytes(data)?)
}

/// 原子写入文本文件（用于 TOML/纯文本）
pub fn write_text_file(path: &Path, data: &str) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    }
    atomic_write(path, data.as_bytes())
}

pub fn write_text_file_private(path: &Path, data: &str) -> Result<(), AppError> {
    atomic_write_private(path, data.as_bytes())
}

/// 原子写入：写入临时文件后 rename 替换，避免半写状态
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), AppError> {
    atomic_write_with_unix_mode(path, data, None)
}

/// 原子写入包含凭据的文件。Unix 上新文件和替换文件始终使用 0600。
pub fn atomic_write_private(path: &Path, data: &[u8]) -> Result<(), AppError> {
    atomic_write_with_unix_mode(path, data, Some(0o600))
}

fn atomic_write_with_unix_mode(
    path: &Path,
    data: &[u8],
    unix_mode: Option<u32>,
) -> Result<(), AppError> {
    stage_write(path, data, unix_mode, false)?.commit()
}

/// 已写好、还没替换目标的临时文件。原子写的前半步：写入引擎先把一次操作涉及的
/// 所有文件都备好临时文件、记下写前意图，再逐个 [`StagedWrite::commit`]。
#[derive(Debug)]
pub struct StagedWrite {
    tmp: PathBuf,
    path: PathBuf,
}

impl StagedWrite {
    pub fn tmp_path(&self) -> &Path {
        &self.tmp
    }

    /// 用临时文件替换目标。失败时仅在目标仍存在时清理临时文件，
    /// 避免目标丢失后再删除唯一可恢复的内容。
    pub fn commit(self) -> Result<(), AppError> {
        commit_staged(&self.tmp, &self.path).inspect_err(|_| {
            if matches!(self.path.try_exists(), Ok(true)) {
                let _ = fs::remove_file(&self.tmp);
            }
        })
    }
}

/// 写入临时文件：Unix 下 `unix_mode` 为 `None` 时沿用目标文件现有的权限位。
/// `durable` 为真时写完先 fsync，崩溃恢复要靠这份临时文件前滚。
pub fn stage_write(
    path: &Path,
    data: &[u8],
    unix_mode: Option<u32>,
    durable: bool,
) -> Result<StagedWrite, AppError> {
    #[cfg(not(unix))]
    let _ = unix_mode;

    let resolved = resolve_symlink_target(path)?;
    let path = resolved.as_path();

    #[cfg(unix)]
    let unix_mode = {
        use std::os::unix::fs::PermissionsExt;
        match unix_mode {
            Some(mode) => Some(mode),
            None => match fs::metadata(path) {
                Ok(meta) => Some(meta.permissions().mode()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(AppError::io(path, error)),
            },
        }
    };

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    }

    let parent = path
        .parent()
        .ok_or_else(|| AppError::Config("无效的路径".to_string()))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| AppError::Config("无效的文件名".to_string()))?
        .to_string_lossy()
        .to_string();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (tmp, mut file) = (|| -> Result<(PathBuf, fs::File), AppError> {
        let mut last_collision = None;
        for _ in 0..16 {
            let counter = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = parent.join(format!(
                "{file_name}.tmp.{}.{ts}.{counter}",
                std::process::id()
            ));
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            if let Some(mode) = unix_mode {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(mode);
            }
            match options.open(&candidate) {
                Ok(file) => return Ok((candidate, file)),
                Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_collision = Some((candidate, source));
                }
                Err(source) => return Err(AppError::io(&candidate, source)),
            }
        }

        let (candidate, source) = last_collision.expect("temporary filename loop must run");
        Err(AppError::io(&candidate, source))
    })()?;

    let written = file
        .write_all(data)
        .and_then(|_| file.flush())
        .and_then(|_| if durable { file.sync_all() } else { Ok(()) });
    if let Err(source) = written {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(AppError::io(&tmp, source));
    }
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(mode) = unix_mode {
            if let Err(source) = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)) {
                let _ = fs::remove_file(&tmp);
                return Err(AppError::io(&tmp, source));
            }
        }
    }

    Ok(StagedWrite {
        tmp,
        path: path.to_path_buf(),
    })
}

/// 目标是软链接时返回它最终指向的文件（逐跳 `read_link`，相对目标按链接所在目录解析），
/// 否则原样返回。原子写要替换的是这个最终文件：rename 到软链接本身会把链接换成普通
/// 文件（Unix），Windows 的 `ReplaceFileW` 则直接报 os error 1464。只解析最后一段，
/// 不碰路径里的目录软链；除相对目标带 `..` 外不做 `canonicalize`（Windows 上会把路径
/// 改写成 `\\?\` 形式），普通文件原样返回。
/// 悬空链接照样返回它指向的路径，写入时会在那里新建文件、链接保留。
fn resolve_symlink_target(path: &Path) -> Result<PathBuf, AppError> {
    // 与 Linux 的 MAXSYMLINKS 一致，防止链接成环时死循环。
    const MAX_HOPS: usize = 40;
    let mut current = path.to_path_buf();
    for hops in 0..=MAX_HOPS {
        match fs::symlink_metadata(&current) {
            Ok(meta) if !meta.file_type().is_symlink() => return Ok(current),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(current),
            Err(error) => return Err(AppError::io(&current, error)),
        }
        if hops == MAX_HOPS {
            break;
        }
        let target = fs::read_link(&current).map_err(|error| AppError::io(&current, error))?;
        current = if target.is_absolute() {
            target
        } else {
            match current.parent() {
                Some(parent) => join_link_target(parent, &target),
                None => target,
            }
        };
    }
    Err(AppError::Config(format!(
        "Too many symbolic links or a symbolic link cycle: {}",
        path.display()
    )))
}

/// 把相对链接目标接到链接所在目录上。目标里有 `..` 时先把目录解析成真实路径再逐段
/// 回退：Windows 按字面折叠 `..`，链接所在目录本身是 junction / 目录软链时会退到
/// 错误的上级目录（Unix 内核按真实路径解析，结果一样）。
fn join_link_target(parent: &Path, target: &Path) -> PathBuf {
    if !target
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return parent.join(target);
    }
    let Ok(mut resolved) = fs::canonicalize(parent) else {
        return parent.join(target);
    };
    for component in target.components() {
        match component {
            Component::ParentDir => {
                // 已走过的段里也可能有目录软链，回退前先解析成真实路径。
                if let Ok(real) = fs::canonicalize(&resolved) {
                    resolved = real;
                }
                resolved.pop();
            }
            Component::CurDir => {}
            other => resolved.push(other.as_os_str()),
        }
    }
    resolved
}

/// 原子写的后半步：用 `tmp` 替换 `path`。崩溃恢复也用它提交上次留下的临时文件。
/// `path` 是软链接时替换它指向的文件，链接本身保留。
///
/// 失败时临时文件留在原处：写入引擎的 pending 指着它，下次恢复要靠它前滚（目标文件被
/// 占用、只读这类失败，过后多半能补完）。一次性原子写由调用方在目标仍存在时清理。
pub fn commit_staged(tmp: &Path, path: &Path) -> Result<(), AppError> {
    let resolved = resolve_symlink_target(path)?;
    let path = resolved.as_path();
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::{
            Foundation::{
                ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_NOT_SUPPORTED,
                ERROR_SHARING_VIOLATION, ERROR_UNABLE_TO_REMOVE_REPLACED,
            },
            Storage::FileSystem::ReplaceFileW,
        };

        // A reader or scanner can briefly hold a handle without delete sharing.
        // Retry only errors that leave both filenames intact; errors that may
        // have moved/deleted either file must remain available for recovery.
        let retryable = |error: &std::io::Error| {
            matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(
                    ERROR_ACCESS_DENIED
                        | ERROR_SHARING_VIOLATION
                        | ERROR_LOCK_VIOLATION
                        | ERROR_UNABLE_TO_REMOVE_REPLACED
                )
            )
        };

        // WSL UNC paths reject ReplaceFileW with ERROR_NOT_SUPPORTED (50) on
        // every attempt; treat it as failed up front and let the rename
        // fallback below do the work, instead of burning the syscall (and the
        // retry loop) on each write.
        let skip_replace = is_wsl_path(path);

        let replaced: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let replacement: Vec<u16> = tmp
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut completed = false;
        let mut last_error = None;

        // Bound the total wait to 340 ms, including permanent permission errors.
        for delay_ms in [0, 20, 40, 80, 100, 100] {
            if delay_ms != 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            // SAFETY: both path buffers are NUL-terminated UTF-16 and remain alive for the
            // duration of the call. Backup, exclusion, and reserved pointers are intentionally null.
            let replaced_ok = if skip_replace {
                0
            } else {
                unsafe {
                    ReplaceFileW(
                        replaced.as_ptr(),
                        replacement.as_ptr(),
                        std::ptr::null(),
                        0,
                        std::ptr::null(),
                        std::ptr::null(),
                    )
                }
            };
            if replaced_ok != 0 {
                completed = true;
                break;
            }

            let replace_error = std::io::Error::last_os_error();
            // WSL UNC paths reject ReplaceFileW with ERROR_NOT_SUPPORTED (50).
            // std::fs::rename uses a different replace-existing API on Windows.
            let replace_not_supported =
                skip_replace || replace_error.raw_os_error() == Some(ERROR_NOT_SUPPORTED as i32);
            if replace_error.kind() != std::io::ErrorKind::NotFound && !replace_not_supported {
                let retry = retryable(&replace_error);
                last_error = Some(replace_error);
                if retry {
                    continue;
                }
                break;
            }

            match fs::rename(tmp, path) {
                Ok(()) => {
                    completed = true;
                    break;
                }
                Err(source)
                    if source.kind() == std::io::ErrorKind::AlreadyExists || retryable(&source) =>
                {
                    last_error = Some(source);
                }
                Err(source) => {
                    last_error = Some(source);
                    break;
                }
            }
        }

        if !completed {
            let source = last_error.unwrap_or_else(std::io::Error::last_os_error);
            return Err(AppError::IoContext {
                context: format!("原子替换失败: {} -> {}", tmp.display(), path.display()),
                source,
            });
        }
    }

    #[cfg(not(windows))]
    {
        if let Err(source) = fs::rename(tmp, path) {
            return Err(AppError::IoContext {
                context: format!("原子替换失败: {} -> {}", tmp.display(), path.display()),
                source,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    #[serial_test::serial]
    fn linux_private_config_creation_preserves_existing_and_linked_directories() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let home = crate::test_support::TestHome::new();
        let dir = home.path().join(".cc-switch");
        let custom = home.path().join("custom");
        fs::rename(&dir, &custom).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        ensure_app_config_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o750)).unwrap();
        ensure_app_config_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o750);
        fs::rename(&dir, home.path().join("existing")).unwrap();
        fs::set_permissions(&custom, fs::Permissions::from_mode(0o750)).unwrap();
        symlink(&custom, &dir).unwrap();
        ensure_app_config_dir(&dir).unwrap();
        ensure_app_config_dir(&custom).unwrap();
        assert_eq!(mode(&custom), 0o750);
    }

    /// 共享的环境变量互斥锁：改 `HOME` / `CC_SWITCH_TEST_HOME` 这类进程级
    /// 状态的测试都必须经它（配合 `#[serial_test::serial]`）。锁必须放在
    /// 函数里经 `OnceLock` 取用——写成某个测试函数体内的 `static` 只对那一个
    /// 测试可见，等于没有互斥。
    ///
    /// 目前唯一使用者是下面的 Windows 回归测试，故同样 cfg 掉，避免在
    /// Linux/macOS 的 `clippy -D warnings` 里变成 never-used。
    #[cfg(windows)]
    fn env_lock() -> &'static std::sync::Mutex<()> {
        use std::sync::OnceLock;
        static LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
    }

    fn assert_atomic_write_replaces_existing_file(dir: &Path) {
        let path = dir.join("atomic-write-contract.json");
        std::fs::write(&path, b"old contents").unwrap();

        atomic_write(&path, b"new contents").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"new contents");
        let tmp_prefix = "atomic-write-contract.json.tmp.";
        let leftovers: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(tmp_prefix))
            .map(|entry| entry.path())
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files remain: {leftovers:?}"
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn atomic_write_replaces_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_atomic_write_replaces_existing_file(dir.path());
    }

    #[test]
    fn a_failed_replace_keeps_the_staged_file_for_recovery() {
        let dir = tempfile::tempdir().unwrap();
        // 目标是个非空目录：替换一定失败。
        let path = dir.path().join("target");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("occupied"), b"x").unwrap();
        let staged = stage_write(&path, b"new contents", Some(0o600), false).unwrap();
        let tmp = staged.tmp_path().to_path_buf();

        assert!(commit_staged(&tmp, &path).is_err());
        assert_eq!(std::fs::read(&tmp).unwrap(), b"new contents");

        // 一次性的原子写不留临时文件。
        assert!(staged.commit().is_err());
        assert!(!tmp.exists());
    }

    /// dotfiles 用户把 settings.json 等配置软链到别的目录（#6764 / #9283）：原子写要
    /// 写透到链接指向的文件，链接本身保留，临时文件建在目标旁边、不留残留。
    #[cfg(unix)]
    #[test]
    fn atomic_write_writes_through_symlinks_and_keeps_them() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&dotfiles).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let real = dotfiles.join("settings.json");
        std::fs::write(&real, b"old contents").unwrap();
        // 相对链接 + 两跳：home/settings.json -> home/hop.json -> ../dotfiles/settings.json
        let hop = home.join("hop.json");
        let link = home.join("settings.json");
        std::os::unix::fs::symlink("../dotfiles/settings.json", &hop).unwrap();
        std::os::unix::fs::symlink("hop.json", &link).unwrap();

        atomic_write_private(&link, b"new contents").unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(std::fs::symlink_metadata(&hop)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"new contents");
        for d in [&dotfiles, &home] {
            let leftovers: Vec<_> = std::fs::read_dir(d)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
                .filter(|name| name.contains(".tmp."))
                .collect();
            assert!(
                leftovers.is_empty(),
                "temporary files remain: {leftovers:?}"
            );
        }

        // 写入引擎的两步写（以及崩溃前滚）拿的也是链接路径。
        let staged = stage_write(&link, b"engine contents", None, false).unwrap();
        assert_eq!(
            staged.tmp_path().parent().unwrap().canonicalize().unwrap(),
            dotfiles.canonicalize().unwrap()
        );
        let tmp = staged.tmp_path().to_path_buf();
        commit_staged(&tmp, &link).unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"engine contents");
    }

    /// 链接所在目录本身是目录软链、相对目标带 `..` 时，`..` 要按真实目录回退。
    #[cfg(unix)]
    #[test]
    fn symlink_parent_dir_is_resolved_before_walking_up() {
        let dir = tempfile::tempdir().unwrap();
        let sync = dir.path().join("sync");
        let real_dir = sync.join("claude");
        std::fs::create_dir_all(&real_dir).unwrap();
        let real = sync.join("settings.json");
        std::fs::write(&real, b"old").unwrap();
        std::os::unix::fs::symlink("../settings.json", real_dir.join("settings.json")).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(&real_dir, home.join(".claude")).unwrap();
        let link = home.join(".claude").join("settings.json");

        assert_eq!(
            resolve_symlink_target(&link).unwrap(),
            real.canonicalize().unwrap()
        );
        atomic_write(&link, b"new").unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new");

        // 目标里先经过一个目录软链再回退：`sub/../other.json`，sub -> sync/claude。
        let other = sync.join("other.json");
        std::fs::write(&other, b"old").unwrap();
        std::os::unix::fs::symlink(&real_dir, home.join("sub")).unwrap();
        let link2 = home.join("other.json");
        std::os::unix::fs::symlink("sub/../other.json", &link2).unwrap();
        assert_eq!(
            resolve_symlink_target(&link2).unwrap(),
            other.canonicalize().unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_creates_the_target_of_a_dangling_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.json");
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        atomic_write(&link, b"contents").unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"contents");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_refuses_symlink_cycles_without_replacing_links() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::os::unix::fs::symlink("second", &first).unwrap();
        std::os::unix::fs::symlink("first", &second).unwrap();

        assert!(atomic_write(&first, b"must not replace the link").is_err());
        let staged = dir.path().join("staged");
        fs::write(&staged, b"recovery data").unwrap();
        assert!(commit_staged(&staged, &first).is_err());
        assert_eq!(fs::read_link(&first).unwrap(), PathBuf::from("second"));
        assert_eq!(fs::read_link(&second).unwrap(), PathBuf::from("first"));
        assert_eq!(fs::read(&staged).unwrap(), b"recovery data");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_resolution_accepts_the_hop_limit_and_rejects_longer_chains() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("target");
        fs::write(&destination, b"original").unwrap();
        let mut target = destination.clone();
        for index in 0..40 {
            let link = dir.path().join(format!("link-{index}"));
            std::os::unix::fs::symlink(&target, &link).unwrap();
            target = link;
        }
        assert_eq!(resolve_symlink_target(&target).unwrap(), destination);
        let too_long = dir.path().join("too-long");
        std::os::unix::fs::symlink(&target, &too_long).unwrap();
        assert!(atomic_write(&too_long, b"replacement").is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"original");
        assert_eq!(fs::read_link(&too_long).unwrap(), target);
    }

    #[cfg(unix)]
    #[test]
    fn staged_write_inherits_private_permissions_before_commit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private.json");
        fs::write(&path, b"old secret").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let staged = stage_write(&path, b"new secret", None, false).unwrap();
        assert_eq!(
            fs::metadata(staged.tmp_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        staged.commit().unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(&path).unwrap(), b"new secret");
    }

    #[cfg(windows)]
    #[test]
    fn atomic_write_recovers_after_windows_file_lock_is_released() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::sync::mpsc;
        use std::time::Duration;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live-state.json");
        fs::write(&path, b"old state").unwrap();
        let held_file = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        std::thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            let path = &path;
            scope.spawn(move || {
                send.send(atomic_write(path, b"new state")).unwrap();
            });
            // Hold a real Windows handle without delete sharing while the
            // first replacement runs, then release it within the retry budget.
            let early = receive.recv_timeout(Duration::from_millis(60));
            drop(held_file);
            let result = match early {
                Ok(result) => result,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    receive.recv_timeout(Duration::from_secs(5)).unwrap()
                }
                Err(error) => panic!("writer disconnected: {error}"),
            };
            result.expect("a transient file lock must not abort the config change");
        });
        assert_eq!(fs::read(&path).unwrap(), b"new state");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn failed_staged_commit_retains_the_only_copy_when_destination_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join("staged.json");
        fs::write(&tmp, b"recoverable contents").unwrap();
        let staged = StagedWrite {
            tmp: tmp.clone(),
            path: dir.path().join("missing-parent").join("config.json"),
        };
        assert!(staged.commit().is_err());
        assert_eq!(fs::read(&tmp).unwrap(), b"recoverable contents");
    }

    #[cfg(windows)]
    #[test]
    fn atomic_write_preserves_destination_when_windows_replace_fails() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, b"old contents").unwrap();
        let held_file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();

        let result = atomic_write(&path, b"new contents");

        assert!(result.is_err());
        drop(held_file);
        assert_eq!(std::fs::read(&path).unwrap(), b"old contents");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires CC_SWITCH_WSL_TEST_DIR to point to a WSL2 UNC directory"]
    fn atomic_write_replaces_existing_wsl_unc_file() {
        let root = PathBuf::from(
            std::env::var_os("CC_SWITCH_WSL_TEST_DIR").expect("CC_SWITCH_WSL_TEST_DIR must be set"),
        );
        let home = get_home_dir();
        let temp = std::env::temp_dir();
        for (name, path) in [
            ("test root", root.as_path()),
            ("test home", home.as_path()),
            ("temporary directory", temp.as_path()),
        ] {
            let unc = path.to_string_lossy();
            assert!(
                unc.starts_with(r"\\wsl.localhost\") || unc.starts_with(r"\\wsl$\"),
                "expected {name} to be a WSL UNC path, got {unc}"
            );
            assert!(
                path.starts_with(&root),
                "expected {name} to be under {}, got {unc}",
                root.display()
            );
        }

        let dir = tempfile::Builder::new()
            .prefix("atomic-write-contract-")
            .tempdir_in(&root)
            .unwrap();
        assert_atomic_write_replaces_existing_file(dir.path());
    }

    #[test]
    fn derive_mcp_path_from_override_uses_config_dir_for_custom_path() {
        let override_dir = PathBuf::from("/tmp/profile/.claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/tmp/profile/.claude/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_uses_config_dir_for_non_hidden_folder() {
        let override_dir = PathBuf::from("/data/claude-config");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/data/claude-config/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_supports_relative_rootless_dir() {
        let override_dir = PathBuf::from("claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("claude/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_root_like_dir_uses_root_file() {
        let override_dir = PathBuf::from("/");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_preserves_leading_parent_dirs() {
        let override_dir = PathBuf::from("../../profiles/work/.claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, override_dir.join(".claude.json"));
    }

    #[cfg(windows)]
    #[test]
    fn wsl_unc_home_default_uses_split_mcp_path() {
        let override_dir = PathBuf::from(r"\\wsl$\Ubuntu\home\travis\.claude");
        let derived = default_mcp_path_for_config_dir(&override_dir)
            .expect("WSL home default should use split MCP path");
        assert_eq!(
            derived,
            PathBuf::from(r"\\wsl$\Ubuntu\home\travis\.claude.json")
        );
    }

    #[cfg(windows)]
    #[test]
    fn wsl_unc_root_default_uses_split_mcp_path() {
        let override_dir = PathBuf::from(r"\\wsl.localhost\Ubuntu\root\.claude");
        let derived = default_mcp_path_for_config_dir(&override_dir)
            .expect("WSL root default should use split MCP path");
        assert_eq!(
            derived,
            PathBuf::from(r"\\wsl.localhost\Ubuntu\root\.claude.json")
        );
    }

    #[cfg(windows)]
    #[test]
    fn derive_wsl_home_dir_from_opencode_config_dir() {
        let dir = PathBuf::from(r"\\wsl.localhost\Ubuntu-26.04\home\travis\.config\opencode");
        let home = derive_wsl_home_dir(&dir).expect("WSL home should be derived");
        assert_eq!(
            home,
            PathBuf::from(r"\\wsl.localhost\Ubuntu-26.04\home\travis")
        );
    }

    #[cfg(windows)]
    #[test]
    fn derive_wsl_home_dir_supports_wsl_dollar_and_root() {
        let dir = PathBuf::from(r"\\wsl$\Ubuntu\root\.config\opencode");
        let home = derive_wsl_home_dir(&dir).expect("WSL root home should be derived");
        assert_eq!(home, PathBuf::from(r"\\wsl$\Ubuntu\root"));
    }

    #[cfg(windows)]
    #[test]
    fn derive_wsl_home_dir_rejects_non_home_and_non_wsl_paths() {
        assert_eq!(
            derive_wsl_home_dir(&PathBuf::from(r"\\wsl$\Ubuntu\etc\opencode")),
            None
        );
        assert_eq!(
            derive_wsl_home_dir(&PathBuf::from(r"C:\Users\travis\.config\opencode")),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn wsl_unc_custom_dir_uses_nested_mcp_path() {
        let override_dir = PathBuf::from(r"\\wsl$\Ubuntu\opt\claude\.claude");
        assert!(default_mcp_path_for_config_dir(&override_dir).is_none());
        assert_eq!(
            derive_mcp_path_from_override(&override_dir),
            PathBuf::from(r"\\wsl$\Ubuntu\opt\claude\.claude\.claude.json")
        );
    }

    #[test]
    fn sort_json_keys_sorts_top_level_object() {
        let input = serde_json::json!({
            "z": 1,
            "a": 2,
            "m": 3,
        });
        let sorted = sort_json_keys(input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, r#"{"a":2,"m":3,"z":1}"#);
    }

    #[test]
    fn sort_json_keys_recurses_into_nested_objects() {
        let input = serde_json::json!({
            "outer_b": {"z": 1, "a": 2},
            "outer_a": {"y": 3, "b": 4},
        });
        let sorted = sort_json_keys(input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(
            serialized,
            r#"{"outer_a":{"b":4,"y":3},"outer_b":{"a":2,"z":1}}"#
        );
    }

    #[test]
    fn sort_json_keys_preserves_array_order() {
        let input = serde_json::json!([3, 1, 2]);
        let sorted = sort_json_keys(input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, "[3,1,2]");
    }

    #[test]
    fn sort_json_keys_sorts_objects_inside_arrays_but_keeps_array_order() {
        let input = serde_json::json!([
            {"z": 1, "a": 2},
            {"y": 3, "b": 4},
        ]);
        let sorted = sort_json_keys(input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, r#"[{"a":2,"z":1},{"b":4,"y":3}]"#);
    }

    #[test]
    fn sort_json_keys_passes_through_primitives() {
        let cases = vec![
            serde_json::json!("hello"),
            serde_json::json!(42),
            serde_json::json!(3.5),
            serde_json::json!(true),
            serde_json::json!(null),
        ];
        for value in cases {
            let sorted = sort_json_keys(value.clone());
            assert_eq!(sorted, value);
        }
    }

    #[test]
    fn sort_json_keys_handles_empty_collections() {
        let empty_obj = serde_json::json!({});
        assert_eq!(
            serde_json::to_string(&sort_json_keys(empty_obj)).unwrap(),
            "{}"
        );

        let empty_arr = serde_json::json!([]);
        assert_eq!(
            serde_json::to_string(&sort_json_keys(empty_arr)).unwrap(),
            "[]"
        );
    }

    #[test]
    fn sort_json_keys_produces_identical_output_for_different_insertion_orders() {
        // 核心保证：同一逻辑配置无论键的插入顺序如何，写出的字节序列必须一致。
        let mut a = serde_json::Map::new();
        a.insert("env".to_string(), serde_json::json!({"PATH": "/usr/bin"}));
        a.insert("model".to_string(), serde_json::json!("claude-sonnet-4-5"));
        a.insert("permissions".to_string(), serde_json::json!({"allow": []}));

        let mut b = serde_json::Map::new();
        b.insert("permissions".to_string(), serde_json::json!({"allow": []}));
        b.insert("model".to_string(), serde_json::json!("claude-sonnet-4-5"));
        b.insert("env".to_string(), serde_json::json!({"PATH": "/usr/bin"}));

        let sorted_a = sort_json_keys(Value::Object(a));
        let sorted_b = sort_json_keys(Value::Object(b));

        assert_eq!(
            serde_json::to_string(&sorted_a).unwrap(),
            serde_json::to_string(&sorted_b).unwrap(),
        );
    }

    /// 回归：`CC_SWITCH_TEST_HOME` 必须盖过 v3.10.3 的 `HOME` 兼容回退。
    ///
    /// Windows 上回退只看"默认位置有没有 cc-switch.db"，而测试临时目录里通常没有，
    /// 于是会被引向 `HOME/.cc-switch`——runner 的 HOME 下往往真有一份 db，测试就此
    /// 读写到真实用户数据（既污染用户库，又让断言读到别人写下的状态）。
    #[cfg(windows)]
    #[test]
    #[serial_test::serial]
    fn test_home_short_circuits_the_home_legacy_fallback() {
        // 进程级环境变量的读写必须与同样改它们的测试互斥。锁是模块级共享的
        // （写成测试函数体内的 static 只能锁住自己，等于没锁），见
        // `proxy::http_client` 里同一套 env_lock() 用法。
        let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());

        // 假装 HOME 指向另一处，并且那里有一份 db——正是会触发回退的形状
        let legacy_home = tempfile::tempdir().expect("tempdir");
        let legacy_dir = legacy_home.path().join(".cc-switch");
        std::fs::create_dir_all(&legacy_dir).expect("create legacy dir");
        std::fs::write(legacy_dir.join("cc-switch.db"), b"legacy").expect("seed legacy db");

        let test_home = tempfile::tempdir().expect("tempdir");
        let saved_home = std::env::var_os("HOME");
        let saved_test_home = std::env::var_os("CC_SWITCH_TEST_HOME");

        std::env::set_var("HOME", legacy_home.path());
        std::env::set_var("CC_SWITCH_TEST_HOME", test_home.path());

        let dir = get_app_config_dir();

        match saved_test_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }
        match saved_home {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }

        let expected = test_home.path().join(".cc-switch");
        assert_eq!(
            dir, expected,
            "测试 home 优先：不得回退到 HOME 下的旧库目录"
        );
    }
}

/// 复制文件
pub fn copy_file(from: &Path, to: &Path) -> Result<(), AppError> {
    fs::copy(from, to).map_err(|e| AppError::IoContext {
        context: format!("复制文件失败 ({} -> {})", from.display(), to.display()),
        source: e,
    })?;
    Ok(())
}

/// 删除文件
pub fn delete_file(path: &Path) -> Result<(), AppError> {
    if path.exists() {
        fs::remove_file(path).map_err(|e| AppError::io(path, e))?;
    }
    Ok(())
}

/// 检查 Claude Code 配置状态
#[derive(Serialize, Deserialize)]
pub struct ConfigStatus {
    pub exists: bool,
    pub path: String,
}

/// 获取 Claude Code 配置状态
pub fn get_claude_config_status() -> ConfigStatus {
    let path = get_claude_settings_path();
    ConfigStatus {
        exists: path.exists(),
        path: path.to_string_lossy().to_string(),
    }
}
