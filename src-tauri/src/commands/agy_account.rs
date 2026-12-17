//! Native Antigravity login commands. Quota policy is shared with the tray in services.
use crate::account_state::AgyAccountState;
use crate::commands::auth::map_agy_account;
use crate::error::AppError;
use std::path::{Path, PathBuf};
const TOOL: &str = "agy";

pub(crate) async fn lock_native_login(
    state: &crate::store::AppState,
    require_keychain: bool,
) -> Result<cc_switch_core::coordination::AppOperationGuard, String> {
    let guard = crate::mode::controller::lock_settled(state, &crate::app_config::AppType::Agy)
        .await
        .map_err(|error| error.to_string())?;
    crate::agy_config::validate_gateway_launch(true).map_err(|error| error.to_string())?;
    if require_keychain && !crate::services::agy_quota::native_login_uses_keychain() {
        return Err(AppError::localized(
            "agy.account.keychain_bypassed",
            "当前环境通过 ADC、SSH 或文件令牌存储登录，切换系统钥匙串账号不会生效。",
            "This environment uses ADC, SSH, or file token storage, so switching keychain accounts has no effect.",
        )
        .to_string());
    }
    Ok(guard)
}

/// `login_surface` 的取值：ACP 应用内登录 / 终端里跑 agy / Antigravity 桌面端登录。
pub(crate) const LOGIN_SURFACE_ACP: &str = "acp";
pub(crate) const LOGIN_SURFACE_TERMINAL: &str = "terminal";
pub(crate) const LOGIN_SURFACE_DESKTOP: &str = "desktop";

/// 「添加账号」的登录入口：找到 agy 就在终端里跑（现有方式）；没找到但装了 Antigravity
/// 桌面端就交给桌面端登录（桌面端 Sign in 与 CLI 共用同一把系统钥匙串，CC Switch 只观察
/// 收录，不用 agy 的 OAuth 客户端）。都没有时返回 `Missing`。
pub(crate) enum LoginSurface {
    /// agy 可执行文件的路径
    Terminal(PathBuf),
    /// 已安装 Antigravity 桌面端；`Some` 是能直接启动的入口（exe / `.app` / 二进制），
    /// `None` 表示只检测到安装痕迹（如用户数据目录），启动交给用户手动。
    Desktop(Option<PathBuf>),
    /// 既没有 agy 也没有桌面端
    Missing,
}

/// 探测「添加账号」的登录入口（文件系统探测，放阻塞线程里跑）。
pub(crate) async fn resolve_login_surface() -> LoginSurface {
    tokio::task::spawn_blocking(|| {
        if let Some(bin) = crate::agy_config::real_agy_bin() {
            return LoginSurface::Terminal(bin);
        }
        if !crate::agy_config::desktop_status().installed {
            return LoginSurface::Missing;
        }
        LoginSurface::Desktop(crate::agy_config::desktop_launch_target())
    })
    .await
    .unwrap_or(LoginSurface::Missing)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn agy_account_quota(
    account_id: String,
    force: Option<bool>,
    state: tauri::State<'_, AgyAccountState>,
    app_state: tauri::State<'_, crate::store::AppState>,
) -> Result<crate::services::subscription::SubscriptionQuota, String> {
    crate::services::agy_quota::query(
        &app_state,
        &state.0,
        Some(&account_id),
        force.unwrap_or(false),
    )
    .await
}
#[tauri::command]
pub async fn agy_account_is_running() -> Result<bool, String> {
    tokio::task::spawn_blocking(crate::services::agy_account::agy_running)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}
/// 只读本地保存的上次额度快照，不启动 `agy`。
/// 指定账号时不读钥匙串；未指定时先识别当前登录，避免展示其他账号的快照。
#[tauri::command(rename_all = "camelCase")]
pub async fn agy_account_last_quota(
    account_id: Option<String>,
    state: tauri::State<'_, AgyAccountState>,
) -> Result<Option<crate::services::subscription::SubscriptionQuota>, String> {
    let _operation = state
        .0
        .quota_operation()
        .await
        .map_err(|error| error.to_string())?;
    let reason = crate::agy_config::validate_gateway_launch(true)
        .err()
        .map(|error| error.to_string());
    Ok(crate::services::agy_quota::snapshot(&state.0, account_id.as_deref(), reason).await)
}

/// 收录 Antigravity 当前登录的账号（已收录的号就更新副本）。状态读取不自动收录没见过
/// 的号，在 agy 或桌面端登录后由用户在授权中心显式收录。
#[tauri::command]
pub async fn agy_account_import_current(
    app_state: tauri::State<'_, crate::store::AppState>,
    state: tauri::State<'_, AgyAccountState>,
) -> Result<crate::commands::auth::ManagedAuthAccount, String> {
    let _identity = app_state
        .usage_cache
        .subscription_identity_change(&crate::app_config::AppType::Agy);
    let account = state.0.import_current().await.map_err(|e| e.to_string())?;
    Ok(map_agy_account(account.clone(), Some(&account.id)))
}

/// 「添加账号」等待中「重新打开终端」：只再开一个终端，不重置这次登录。新终端换一个退出码文件，
/// 旧终端之后退出不会把这次登录判成失败。
#[tauri::command]
pub async fn agy_account_open_login_terminal(
    state: tauri::State<'_, AgyAccountState>,
    app_state: tauri::State<'_, crate::store::AppState>,
) -> Result<(), String> {
    let _gateway = lock_native_login(&app_state, true).await?;
    let (_transition, exit_file) = state
        .0
        .renew_login_exit_file()
        .await
        .map_err(|error| error.to_string())?;
    open_agy_login_terminal(Some(exit_file)).await
}

/// 「添加账号」等待中「打开 Antigravity」：启动桌面端，不重置这次登录。
#[tauri::command]
pub async fn agy_account_open_desktop(
    app_state: tauri::State<'_, crate::store::AppState>,
) -> Result<(), String> {
    let _gateway = lock_native_login(&app_state, false).await?;
    open_agy_desktop().await
}

/// ACP 登录（`agy acp --login`）：把用户粘贴的授权码或回调地址写进正在等待的子进程。
#[tauri::command(rename_all = "camelCase")]
pub async fn agy_account_submit_paste(
    flow_id: String,
    value: String,
    state: tauri::State<'_, AgyAccountState>,
    app_state: tauri::State<'_, crate::store::AppState>,
) -> Result<(), String> {
    let _gateway = lock_native_login(&app_state, true).await?;
    state
        .0
        .submit_paste(&flow_id, &value)
        .await
        .map_err(|error| error.to_string())
}

/// Unix 终端里跑的登录命令：完整路径直呼刚探测到的 `agy`，没探测到时退回裸 `agy` 交给
/// 用户 shell 的 PATH 解析（探测失败时 shell 里大概率也没有，命令不存在诊断会留在窗口里）。
/// `env -u` 去掉可能残留的 Key，免得 agy 改走 Key 模式。
/// `proxy_vars` 是要带进终端的全局代理环境变量（见 [`login_proxy_vars`]）。
#[cfg_attr(windows, allow(dead_code))]
fn format_unix_login_command(bin: Option<&Path>, proxy_vars: &[(&str, String)]) -> String {
    let invocation = match bin {
        Some(path) => {
            let escaped = path.to_string_lossy().replace('\'', "'\\''");
            format!("'{escaped}'")
        }
        None => TOOL.to_string(),
    };
    let clear_env = cc_switch_core::agy_config::LAUNCH_CLEARED_ENV
        .iter()
        .map(|name| format!("-u {name}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut parts = vec![format!("env {clear_env}")];
    for (key, value) in proxy_vars {
        let escaped = value.replace('\'', "'\\''");
        parts.push(format!("{key}='{escaped}'"));
    }
    parts.push(invocation);
    parts.join(" ")
}

/// Go 版 agy 不读系统代理：CC Switch 设了全局代理时，登录终端里也带上（含 SOCKS5）。
/// 用户环境里已经设了的变量不覆盖。
fn login_proxy_vars() -> Vec<(&'static str, String)> {
    crate::proxy::http_client::get_current_proxy_url()
        .map(|url| {
            crate::services::claude_account::login::global_proxy_env(&url, true, |key| {
                std::env::var_os(key).is_some()
            })
        })
        .unwrap_or_default()
}

/// 打开用户首选终端运行 `agy`，让用户在 agy 自己的界面里登录要添加的账号。
/// 「重新打开终端」也走这里：现场重新定位 agy（等待期间用户可能刚装好）。
pub(crate) async fn open_agy_login_terminal(exit_file: Option<PathBuf>) -> Result<(), String> {
    let bin = tokio::task::spawn_blocking(crate::agy_config::real_agy_bin)
        .await
        .map_err(|e| format!("launch task join error: {e}"))?;
    open_terminal_with_bin(bin, exit_file).await
}

/// 用已知路径打开终端运行 `agy`（`start_login` 已先收好原登录并暂时清掉钥匙串，新开的
/// `agy` 会直接进登录界面）。Windows 直接把 `agy.exe` 完整路径交给终端，不写临时 .bat：
/// .bat 里的命令要交给 cmd 按 PATH 解析，残留的启动器脚本（如被卸载 CLI 留下的
/// `agy.cmd`）会把客户端文件重新下载回来；没定位到 `agy.exe` 时直接报错，不开必死终端。
/// cmd 分支给路径多包一层双引号，用户名带 `&`、`(`、`)` 等字符（agy 安装目录随之带上）
/// 也能跑；同时经本地命名管道把 `agy.exe` 退出码或用户直接关窗写回 `exit_file`。
/// macOS/Linux 仍走启动脚本——探测只认真正的可执行文件，脚本只负责跑它；`exit_file`
/// 给了时脚本在 agy 退出后把退出码写进去，轮询看到就结束等待。两边都带上全局代理。
pub(crate) async fn open_terminal_with_bin(
    bin: Option<PathBuf>,
    exit_file: Option<PathBuf>,
) -> Result<(), String> {
    let proxy_vars = tokio::task::spawn_blocking(login_proxy_vars)
        .await
        .map_err(|e| format!("launch task join error: {e}"))?;
    #[cfg(target_os = "windows")]
    {
        let Some(bin) = bin else {
            return Err(AppError::localized(
                "agy.account.agy_not_found",
                "未找到 Antigravity CLI（agy）。请先安装它，再点「添加账号」。",
                "No Antigravity CLI (agy) was found. Install it first, then add the account again.",
            )
            .to_string());
        };
        if let Some(path) = exit_file.as_deref() {
            let _ = std::fs::remove_file(path);
        }
        // 清掉旧凭据环境变量，保证 agy 走自己的登录流程（等价于原 .bat 里的 `set "VAR="`）
        crate::commands::misc::launch_terminal_command_with_exit_file(
            bin,
            Vec::new(),
            proxy_vars,
            cc_switch_core::agy_config::LAUNCH_CLEARED_ENV,
            exit_file,
        )
        .await
    }
    #[cfg(not(target_os = "windows"))]
    {
        let command = format_unix_login_command(bin.as_deref(), &proxy_vars);
        tokio::task::spawn_blocking(move || {
            if let Some(path) = exit_file.as_deref() {
                let _ = std::fs::remove_file(path);
            }
            crate::commands::misc::launch_terminal_running_with_exit_file(
                &command,
                "agy_login",
                exit_file.as_deref(),
            )
        })
        .await
        .map_err(|e| format!("launch task join error: {e}"))?
    }
}

/// 打开 Antigravity 桌面端，让用户在里面登录要添加的账号（桌面端 Sign in 与 CLI 共用钥匙串）。
pub(crate) async fn open_agy_desktop() -> Result<(), String> {
    let target = tokio::task::spawn_blocking(crate::agy_config::desktop_launch_target)
        .await
        .map_err(|e| format!("launch task join error: {e}"))?;
    open_desktop_with_target(target).await
}

/// 用已知的启动入口打开桌面端；`None` 表示没探测到能直接启动的路径（macOS 试按名字打开，
/// 其它平台交给用户手动打开）。
pub(crate) async fn open_desktop_with_target(target: Option<PathBuf>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || launch_desktop_app(target.as_deref()))
        .await
        .map_err(|e| format!("launch task join error: {e}"))?
}

fn launch_desktop_app(target: Option<&Path>) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let spawn_detached = |mut command: Command| -> Result<(), String> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.spawn().map(|_| ()).map_err(|error| {
            AppError::localized(
                "agy.account.desktop_launch_failed",
                format!("启动 Antigravity 桌面端失败: {error}"),
                format!("Failed to launch the Antigravity desktop app: {error}"),
            )
            .to_string()
        })
    };
    if let Some(target) = target {
        if cfg!(target_os = "macos") {
            let mut command = Command::new("open");
            command.arg(target);
            return spawn_detached(command);
        }
        return spawn_detached(Command::new(target));
    }
    // 只检测到用户数据目录（装在非标准位置）：macOS 还能按名字交给 LaunchServices，
    // 其它平台请用户手动打开（界面提示里有说明，登录流程继续）。
    if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.args(["-a", "Antigravity"]);
        return spawn_detached(command);
    }
    Err(AppError::localized(
        "agy.account.desktop_launch_unavailable",
        "未能自动启动 Antigravity 桌面端，请手动打开它并在其中登录要添加的账号。",
        "Could not launch the Antigravity desktop app automatically. Open it manually and sign in there with the account to add.",
    )
    .to_string())
}
