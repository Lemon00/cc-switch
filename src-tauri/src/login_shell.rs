//! Parse login-shell environment records without treating multiline values as new variables.

#[cfg(not(windows))]
use cc_switch_core::process_output::{
    isolate_child_process_group, wait_child_output, CommandDeadline,
};

/// Validate that the given shell name is one of the allowed shells.
pub(crate) fn is_valid_shell(shell: &str) -> bool {
    matches!(
        shell.rsplit('/').next().unwrap_or(shell),
        "sh" | "bash" | "zsh" | "fish" | "dash"
    )
}

/// Return the default invocation flag for the given shell.
#[cfg(not(target_os = "windows"))]
pub(crate) fn default_flag_for_shell(shell: &str) -> &'static str {
    match shell.rsplit('/').next().unwrap_or(shell) {
        "dash" | "sh" => "-c",
        "fish" => "-lc",
        _ => "-lic",
    }
}

/// 合并两段 PATH：`primary` 全部保留在前，`extra` 中未出现过的段按序追加。
/// 空段直接丢弃（`a::b` 里的空段在 POSIX 下语义是"当前目录"，注入时不该带上）。
#[cfg(not(target_os = "windows"))]
pub(crate) fn merge_path_segments(primary: &str, extra: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut merged: Vec<&str> = Vec::new();
    for segment in primary.split(':').chain(extra.split(':')) {
        if segment.is_empty() || !seen.insert(segment) {
            continue;
        }
        merged.push(segment);
    }
    merged.join(":")
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn login_shell_path(deadline: Option<CommandDeadline>) -> Option<String> {
    login_shell_env(deadline)?.path
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn cached_login_shell_env() -> Option<LoginShellEnv> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Option<LoginShellEnv>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((loaded, env)) = cache.as_ref() {
        if loaded.elapsed() < Duration::from_secs(30) {
            return env.clone();
        }
    }
    let env = login_shell_env(None);
    *cache = Some((Instant::now(), env.clone()));
    env
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn login_shell_env(deadline: Option<CommandDeadline>) -> Option<LoginShellEnv> {
    use std::process::{Command, Stdio};
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| is_valid_shell(s))
        .unwrap_or_else(|| "sh".to_string());
    let flag = default_flag_for_shell(&shell);
    let mut cmd = Command::new(shell);
    cmd.arg(flag)
        // ENVIRON includes exported variables and preserves fish's colon-separated PATH.
        // NUL separates records even on macOS versions without env -0.
        .arg(
            r#"exec /usr/bin/env awk 'BEGIN {
            printf "%c__CC_SWITCH_ENV__%c", 0, 0
            for (key in ENVIRON) printf "%s=%s%c", key, ENVIRON[key], 0
        }'"#,
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    isolate_child_process_group(&mut cmd);
    let child = cmd.spawn().ok()?;
    let out = wait_child_output(
        child,
        deadline.or_else(|| CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT))),
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_login_shell_env(&raw)
}

/// 升级预检/冲突诊断的单条子进程探测预算。枚举会对每个工具开一次登录 shell、对每处
/// 安装跑一次 `--version`，任何一条挂死（.zshrc 阻塞、nvm shim 指向已删除的 node 等）
/// 都会卡住整个"全部升级"预检——到点整组击杀，该条按探测失败降级，预检继续。
pub(crate) const INSTALL_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(any(not(windows), test))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LoginShellEnv {
    pub(crate) path: Option<String>,
    pub(crate) vars: Vec<(String, String)>,
}

#[cfg(any(not(windows), test))]
fn parse_login_shell_env(raw: &str) -> Option<LoginShellEnv> {
    let (_, records) = raw.split_once("\0__CC_SWITCH_ENV__\0")?;
    if !records.ends_with('\0') {
        return None;
    }
    let mut env = LoginShellEnv::default();
    for record in records.split_terminator('\0') {
        let Some((key, value)) = record.split_once('=') else {
            continue;
        };
        if key == "PATH" {
            env.path = Some(value.to_string());
        } else if matches!(
            key,
            "PNPM_HOME"
                | "NVM_DIR"
                | "NVM_BIN"
                | "FNM_DIR"
                | "FNM_MULTISHELL_PATH"
                | "VOLTA_HOME"
                | "BUN_INSTALL"
                | "MISE_DATA_DIR"
                | "MISE_CONFIG_DIR"
                | "VITE_PLUS_HOME"
                | "VITE_PLUS_BIN_DIR"
        ) {
            // Copy manager configuration only; credentials, shell internals and
            // application-specific overrides remain those of the parent process.
            env.vars.push((key.to_string(), value.to_string()));
        }
    }
    Some(env)
}

#[cfg(any(not(windows), test))]
pub(crate) fn apply_login_shell_vars(cmd: &mut std::process::Command, vars: &[(String, String)]) {
    cmd.envs(vars.iter().map(|(key, value)| (key, value)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_values_and_shell_noise_cannot_replace_path() {
        let env = parse_login_shell_env(
            "PATH=/noise\n\0__CC_SWITCH_ENV__\0SCRIPT=line1\nPATH=/injected\0PATH=/usr/bin:/bin\0PNPM_HOME=/home/a b/pnpm\0API_KEY=secret\0HOME=/other\0",
        ).unwrap();
        assert_eq!(env.path.as_deref(), Some("/usr/bin:/bin"));
        assert_eq!(
            env.vars,
            vec![("PNPM_HOME".into(), "/home/a b/pnpm".into())]
        );
        let mut command = std::process::Command::new("fixture");
        command.env("PATH", "merged-path");
        apply_login_shell_vars(&mut command, &env.vars);
        assert!(command.get_envs().any(
            |(key, value)| key == "PATH" && value == Some(std::ffi::OsStr::new("merged-path"))
        ));
    }

    #[test]
    fn incomplete_or_unmarked_environment_is_rejected() {
        assert!(parse_login_shell_env("PATH=/usr/bin\0").is_none());
        assert!(parse_login_shell_env("\0__CC_SWITCH_ENV__\0PATH=/truncated").is_none());
    }
}
