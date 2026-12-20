use super::*;

#[cfg(not(windows))]
pub(super) use cc_switch_core::process_output::isolate_child_process_group;
pub(crate) use cc_switch_core::process_output::{
    output_with_timeout, wait_child_output, CommandDeadline,
};

fn apply_extra_env(cmd: &mut std::process::Command, extra_env: &[(&str, String)]) {
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
}

pub(crate) fn run_detected_tool_command_with_timeout(
    tool: &str,
    args: &[&str],
    timeout: Option<std::time::Duration>,
    extra_env: &[(&str, String)],
    working_dir: &Path,
) -> Result<std::process::Output, String> {
    if !VALID_TOOLS.contains(&tool) {
        return Err(format!("Unsupported tool: {tool}"));
    }
    if args.iter().any(|arg| {
        arg.is_empty()
            || !arg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    }) {
        return Err("Invalid tool command arguments".to_string());
    }

    let deadline = CommandDeadline::from_timeout(timeout);

    // Runtime execution only needs the default entry point. Full installation
    // enumeration runs `--version` for every candidate and belongs to diagnostics.
    #[cfg(target_os = "windows")]
    {
        let tool_path = locate_default_tool(tool, deadline)?;
        let dir = tool_path
            .parent()
            .ok_or_else(|| format!("Invalid {tool} executable path"))?;
        let current_path = effective_path_string();
        run_windows_tool_command_capture(
            &tool_path,
            args,
            &format!("{};{current_path}", dir.display()),
            deadline,
            extra_env,
            working_dir,
        )
    }

    #[cfg(not(target_os = "windows"))]
    {
        use std::process::Stdio;

        let mut cmd = detected_unix_tool_command(tool, args, deadline)?;
        cmd.stdin(Stdio::null())
            .current_dir(working_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_extra_env(&mut cmd, extra_env);
        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed to run {tool}: {e}"))?;
        wait_child_output(child, deadline)
    }
}

#[cfg(not(target_os = "windows"))]
fn detected_unix_tool_command(
    tool: &str,
    args: &[&str],
    deadline: Option<CommandDeadline>,
) -> Result<std::process::Command, String> {
    let tool_path = locate_default_tool(tool, deadline)?;
    let dir = tool_path
        .parent()
        .ok_or_else(|| format!("Invalid {tool} executable path"))?;
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let login_env = login_shell_env(deadline);
    let path = match login_env.as_ref().and_then(|env| env.path.as_deref()) {
        Some(login_path) => merge_path_segments(login_path, &inherited.to_string_lossy()).into(),
        None => inherited,
    };
    let mut cmd = std::process::Command::new(&tool_path);
    cmd.args(args)
        .env("PATH", prepend_search_dir_to_path(dir, &path));
    if let Some(env) = login_env {
        apply_login_shell_vars(&mut cmd, &env.vars);
    }
    isolate_child_process_group(&mut cmd);
    Ok(cmd)
}

#[cfg(target_os = "windows")]
pub(super) fn run_windows_tool_command_capture(
    tool_path: &Path,
    args: &[&str],
    new_path: &str,
    deadline: Option<CommandDeadline>,
    extra_env: &[(&str, String)],
    working_dir: &Path,
) -> Result<std::process::Output, String> {
    use std::process::Stdio;

    let mut cmd = build_windows_tool_command(tool_path, args, new_path);
    apply_extra_env(&mut cmd, extra_env);
    cmd.current_dir(working_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to run tool: {e}"))?;
    wait_child_output(child, deadline)
}
