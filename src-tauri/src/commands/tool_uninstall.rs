//! Uninstall the detected installation, retaining configuration and user data.
//! Never fall back to a different package manager or delete an arbitrary directory.

use super::*;

/// Every detected installation with its own plan. The user picks one; the others stay.
pub(super) fn candidates(tool: &str) -> Result<Vec<ToolUninstallCandidate>, String> {
    let installs = enumerate_tool_installations(tool);
    if installs.is_empty() {
        return Err(format!(
            "Cannot identify the installation of {} to uninstall. Check installations and try again.",
            tool_display_name(tool)
        ));
    }
    Ok(installs
        .into_iter()
        .map(|install| {
            let (plan, unavailable_reason) = match plan_for_install(tool, &install) {
                Ok(plan) => (Some(plan), None),
                Err(reason) => (None, Some(reason)),
            };
            ToolUninstallCandidate {
                install,
                plan,
                unavailable_reason,
            }
        })
        .collect())
}

fn plan_for_install(tool: &str, inst: &ToolInstallation) -> Result<ToolUninstallPlan, String> {
    plan_and_removals(tool, inst).map(|(plan, _)| plan)
}

/// The plan plus, for native installs, the exact files it removes (the plan displays them).
fn plan_and_removals(
    tool: &str,
    inst: &ToolInstallation,
) -> Result<(ToolUninstallPlan, Vec<PathBuf>), String> {
    let mut removals = Vec::new();
    let (command, native) = if let Some(command) = package_uninstall_command(tool, inst)? {
        (command, false)
    } else if known_native_install(tool, inst) {
        removals = native_removal_paths(tool, inst);
        let paths: Vec<String> = removals
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        // Display the equivalent file operation; execution uses remove_file, never a shell.
        #[cfg(target_os = "windows")]
        let command = format!(
            "Remove-Item -LiteralPath {}",
            paths
                .iter()
                .map(|p| format!("'{}'", p.replace('\'', "''")))
                .collect::<Vec<_>>()
                .join(", ")
        );
        #[cfg(not(target_os = "windows"))]
        let command = format!(
            "rm -- {}",
            paths.iter().map(|p| quote(p)).collect::<Vec<_>>().join(" ")
        );
        (command, true)
    } else {
        return Err(format!(
            "Cannot automatically uninstall {} at {}. Use the original installer or package manager to uninstall it.",
            tool_display_name(tool), inst.path
        ));
    };
    let plan = ToolUninstallPlan {
        tool: tool.into(),
        path: inst.path.clone(),
        real_path: inst.real.to_string_lossy().into_owned(),
        command,
        native,
    };
    Ok((plan, removals))
}

pub(super) fn uninstall(tool: &str, confirmed: &ToolUninstallPlan) -> Result<(), String> {
    // Never execute a command supplied by the frontend or silently switch installations
    // while the dialog is open / this task is queued behind another lifecycle operation.
    // Re-derive the plan for the installation the user picked, not whichever is the default now.
    let installs = enumerate_tool_installations(tool);
    let inst = installs
        .iter()
        .find(|inst| inst.path == confirmed.path)
        .ok_or(
        "Installation changed since the uninstall preview. Check installations and confirm again.",
    )?;
    let (current, removals) = plan_and_removals(tool, inst)?;
    validate_confirmed_plan(&current, confirmed)?;
    if current.native {
        remove_native_files(inst, &removals)?;
    } else {
        run_package_uninstall(&current.command)?;
    }
    // Some managers return zero even if the selected package was not removed.
    verify_removed(tool, &current.path)
}

fn run_package_uninstall(command: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let batch = format!("@chcp 65001>nul\r\n@echo off\r\ncall {command}\r\nexit /b %errorlevel%");
    #[cfg(target_os = "windows")]
    let command = batch.as_str();
    run_tool_lifecycle_silently(command, "tool_uninstall")
}

fn validate_confirmed_plan(
    current: &ToolUninstallPlan,
    confirmed: &ToolUninstallPlan,
) -> Result<(), String> {
    if current != confirmed {
        return Err("Installation changed since the uninstall preview. Check installations and confirm again.".into());
    }
    Ok(())
}

fn verify_removed(tool: &str, path: &str) -> Result<(), String> {
    // exists() follows symlinks and would report a dangling manager shim as removed.
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Cannot verify removal of {path}: {error}")),
        Ok(_) => Err(format!(
            "{} is still installed at {}. Use the original installer or package manager to uninstall it.",
            tool_display_name(tool), path
        )),
    }
}

fn brew_uninstall_command(tool: &str, real: &str) -> Result<Option<String>, String> {
    for (marker, flag) in [("/Caskroom/", "--cask"), ("/Cellar/", "--formula")] {
        if let Some((prefix, rest)) = real.split_once(marker) {
            let token = rest.split('/').next().unwrap_or_default();
            let owners: &[(&str, &str)] = match tool {
                "claude" => &[
                    ("/Caskroom/", "claude-code"),
                    ("/Caskroom/", "claude-code@latest"),
                ],
                "codex" => &[("/Caskroom/", "codex")],
                "opencode" => &[("/Cellar/", "opencode"), ("/Cellar/", "opencode-v2")],
                "agy" => &[("/Caskroom/", "antigravity-cli")],
                _ => &[],
            };
            if !owners.contains(&(marker, token)) {
                return Err(format!("Cannot automatically uninstall {}: Homebrew package {token} is not a verified owner. Use the original installer or package manager to uninstall this application.", tool_display_name(tool)));
            }
            let brew = format!("{prefix}/bin/brew");
            if !Path::new(&brew).is_file() {
                return Err(format!("Cannot find the Homebrew executable at {brew}. Use the original package manager to uninstall this application."));
            }
            return Ok(Some(format!(
                "{} uninstall {flag} {}",
                quote(&brew),
                quote(token)
            )));
        }
    }
    Ok(None)
}
fn package_uninstall_command(
    tool: &str,
    inst: &ToolInstallation,
) -> Result<Option<String>, String> {
    // Check Homebrew ownership before npm: formulae can contain lib/node_modules.
    if let Some(command) =
        brew_uninstall_command(tool, &inst.real.to_string_lossy().replace('\\', "/"))?
    {
        return Ok(Some(command));
    }

    Ok(node_package_uninstall_command(tool, inst))
}

fn quote(value: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        win_quote_path_for_batch(value)
    }
    #[cfg(not(target_os = "windows"))]
    {
        shell_single_quote(value)
    }
}

fn manager_next_to(entry: &str, manager: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        sibling_bin_with_ext(entry, manager, &["cmd", "exe"])
    }
    #[cfg(not(target_os = "windows"))]
    {
        let path = sibling_bin(entry, manager)?;
        Path::new(&path).is_file().then_some(path)
    }
}

/// Read package metadata instead of assuming every script or native binary is npm-owned.
/// The explicit prefix also supports user npm prefixes without a sibling npm executable.
/// Returns the owning package with its prefix: OpenCode 1.x and 2.x are different packages.
fn npm_prefix(tool: &str, inst: &ToolInstallation) -> Option<(&'static str, PathBuf)> {
    npm_prefix_for_layout(tool, inst, cfg!(target_os = "windows"))
}

fn npm_prefix_for_package(
    package: &str,
    inst: &ToolInstallation,
    windows: bool,
) -> Option<PathBuf> {
    let launcher = Path::new(&inst.path);
    let bin = launcher.parent()?;
    let prefix = if windows {
        if bin.file_name().is_some_and(|name| name == ".bin") {
            return None;
        }
        bin
    } else {
        if bin.file_name()? != "bin" {
            return None;
        }
        bin.parent()?
    };
    let modules = prefix.join(if windows {
        "node_modules"
    } else {
        "lib/node_modules"
    });
    let package_dir = std::fs::canonicalize(modules.join(package)).ok()?;
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(package_dir.join("package.json")).ok()?).ok()?;
    if value.get("name").and_then(|name| name.as_str()) != Some(package) {
        return None;
    }
    let owns_target = inst.real.starts_with(&package_dir);
    // Windows npm shims are files, not symlinks. Their package reference is
    // required as well as the manifest and the global launcher layout.
    let owns_shim = windows
        && !is_native_executable(launcher)
        && std::fs::read_to_string(launcher).is_ok_and(|script| {
            script
                .replace('\\', "/")
                .contains(&format!("node_modules/{package}/"))
        });
    (owns_target || owns_shim).then(|| prefix.to_path_buf())
}

fn npm_prefix_for_layout(
    tool: &str,
    inst: &ToolInstallation,
    windows: bool,
) -> Option<(&'static str, PathBuf)> {
    let primary = npm_package_for(tool)?;
    let v2 = (tool == "opencode").then_some(OPENCODE_V2_NPM.name);
    [Some(primary), v2]
        .into_iter()
        .flatten()
        .find_map(|package| Some((package, npm_prefix_for_package(package, inst, windows)?)))
}

fn node_package_uninstall_command(tool: &str, inst: &ToolInstallation) -> Option<String> {
    // A source badge or a sibling manager is not proof of package ownership.
    // pnpm/Bun commands remain available manually for the clients that document
    // them; until their global roots are verified, do not guess or fall back to npm.
    // Homebrew/mise can also supply Node itself: after excluding their own
    // formulae and shims, an independently verified npm layout is still valid.
    if !matches!(
        inst.source.as_str(),
        "system" | "nvm" | "fnm" | "homebrew" | "mise"
    ) {
        return None;
    }

    let (package, prefix) = npm_prefix(tool, inst)?;
    let npm = manager_next_to(&inst.path, "npm").or_else(|| {
        resolve_path_default(
            "npm",
            CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
        )
        .ok()
        .flatten()
        .filter(|path| path.is_file())
        .map(|path| {
            // PATH lookup canonicalizes Windows paths; batch `call` rejects verbatim paths.
            #[cfg(target_os = "windows")]
            let path = windows_shell_compatible_path(&path);
            path.to_string_lossy().into_owned()
        })
    })?;
    let command = format!(
        "{} uninstall -g --prefix {} {package}",
        quote(&npm),
        quote(&prefix.to_string_lossy())
    );
    #[cfg(not(target_os = "windows"))]
    let command = if Path::new(&npm).is_absolute() {
        format!("PATH={}:\"$PATH\" {command}", quote(&parent_dir(&npm)))
    } else {
        command
    };
    Some(command)
}

fn known_native_install(tool: &str, inst: &ToolInstallation) -> bool {
    if inst.source != "system" {
        return false;
    }
    let real = inst.real.to_string_lossy();
    let normalized = real.replace('\\', "/").to_ascii_lowercase();
    if normalized.contains("/node_modules/") || !is_native_executable(&inst.real) {
        return false;
    }
    match tool {
        "claude" => {
            normalized
                .split_once("/.local/share/claude/versions/")
                .is_some_and(|(_, version)| !version.is_empty() && !version.contains('/'))
                || normalized.ends_with("/.local/bin/claude")
                || normalized.ends_with("/.local/bin/claude.exe")
        }
        "codex" => normalized
            .split_once("/packages/standalone/releases/")
            .and_then(|(_, release)| release.split_once('/'))
            .is_some_and(|(version, binary)| {
                !version.is_empty()
                    && matches!(
                        binary,
                        "bin/codex" | "bin/codex.exe" | "codex" | "codex.exe"
                    )
            }),

        // The current curl installer (including Git Bash on Windows) uses this
        // directory. Do not invent OPENCODE_INSTALL_DIR / XDG_BIN_DIR layouts.
        "opencode" => {
            normalized.ends_with("/.opencode/bin/opencode")
                || normalized.ends_with("/.opencode/bin/opencode.exe")
        }
        // Official install.sh / install.ps1 targets. A cask binary the self-updater
        // replaced in place sits in Homebrew's bin and stays a manual uninstall.
        "agy" => {
            normalized.ends_with("/.local/bin/agy") || normalized.ends_with("/agy/bin/agy.exe")
        }
        _ => false,
    }
}

fn native_removal_paths(tool: &str, inst: &ToolInstallation) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from(&inst.path)];
    for dir in build_tool_search_paths(tool) {
        for launcher in tool_executable_candidates(tool, &dir) {
            let is_symlink = std::fs::symlink_metadata(&launcher)
                .is_ok_and(|metadata| metadata.file_type().is_symlink());
            if is_symlink && std::fs::canonicalize(&launcher).is_ok_and(|real| real == inst.real) {
                paths.push(launcher);
            }
        }
    }
    paths.push(inst.real.clone());

    if tool == "opencode" {
        paths.extend(opencode_v2_legacy_shims(&inst.real));
    }
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    paths
}

/// OpenCode 2's installer (`opencode.ai/v2/install`) also writes an `opencode2` alias next
/// to `opencode`. Remove it only when it is exactly that alias, never a file the user wrote.
fn opencode_v2_legacy_shims(real: &Path) -> Vec<PathBuf> {
    const SHIMS: [(&str, &str); 2] = [
        (
            "opencode2",
            "#!/bin/sh\nexec \"$(dirname \"$0\")/opencode\" \"$@\"\n",
        ),
        (
            "opencode2.cmd",
            "@echo off\n\"%~dp0opencode.exe\" %*\nexit /b %errorlevel%\n",
        ),
    ];
    let Some(dir) = real.parent() else {
        return Vec::new();
    };
    SHIMS
        .iter()
        .map(|(name, body)| (dir.join(name), body))
        .filter(|(path, body)| {
            std::fs::read_to_string(path).is_ok_and(|text| text.replace("\r\n", "\n") == **body)
        })
        .map(|(path, _)| path)
        .collect()
}

/// Remove only the listed files. No recursive deletion:
/// native installers may keep settings, sessions and projects next to their binaries.
fn remove_native_files(inst: &ToolInstallation, paths: &[PathBuf]) -> Result<(), String> {
    let entry = Path::new(&inst.path);
    // Validate before changing anything. A replaced symlink must not delete a new target.
    if std::fs::canonicalize(entry).map_err(|e| e.to_string())? != inst.real {
        return Err(
            "Installation changed during uninstall. Check installations and try again.".into(),
        );
    }
    for path in paths {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() || metadata.file_type().is_symlink() => {
                std::fs::remove_file(path)
                    .map_err(|e| format!("Cannot remove {}: {e}", path.display()))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err(format!("Refusing to remove directory {}", path.display())),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installation(path: &Path) -> ToolInstallation {
        ToolInstallation {
            path: path.to_string_lossy().into_owned(),
            real: std::fs::canonicalize(path).unwrap(),
            version: None,
            runnable: false,
            error: None,
            exited_with_error: false,
            source: "system".into(),
            is_path_default: true,
        }
    }

    fn write_fixture_npm(entry: &Path) -> PathBuf {
        let npm = entry
            .parent()
            .unwrap()
            .join(if cfg!(target_os = "windows") {
                "npm.cmd"
            } else {
                "npm"
            });
        std::fs::write(&npm, "fixture manager").unwrap();
        npm
    }

    #[test]
    fn npm_uninstall_uses_verified_package_and_exact_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("custom npm prefix");
        #[cfg(target_os = "windows")]
        let modules = prefix.join("node_modules");
        #[cfg(not(target_os = "windows"))]
        let modules = prefix.join("lib/node_modules");
        let package = modules.join("@openai/codex");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        let executable = package.join("codex.js");
        std::fs::write(&executable, "launcher").unwrap();
        #[cfg(target_os = "windows")]
        let entry = prefix.join("codex.cmd");
        #[cfg(not(target_os = "windows"))]
        let entry = prefix.join("bin/codex");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(
            &entry,
            r#"node "%dp0%\node_modules\@openai\codex\codex.js""#,
        )
        .unwrap();
        let inst = ToolInstallation {
            real: if cfg!(target_os = "windows") {
                std::fs::canonicalize(&entry).unwrap()
            } else {
                std::fs::canonicalize(&executable).unwrap()
            },
            ..installation(&entry)
        };
        write_fixture_npm(&entry);
        let command = package_uninstall_command("codex", &inst).unwrap().unwrap();
        assert!(command.contains("uninstall -g --prefix"));
        assert!(command.contains(&quote(&prefix.to_string_lossy())));
        assert!(command.ends_with("@openai/codex"));
        for source in ["homebrew", "mise", "nvm", "fnm"] {
            let managed_node = ToolInstallation {
                source: source.into(),
                real: inst.real.clone(),
                ..installation(&entry)
            };
            assert_eq!(
                package_uninstall_command("codex", &managed_node)
                    .unwrap()
                    .unwrap(),
                command
            );
        }
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"another-package"}"#,
        )
        .unwrap();
        assert!(package_uninstall_command("codex", &inst).unwrap().is_none());
    }

    #[test]
    fn dsh_npm_uninstall_targets_the_verified_prefix_and_preserves_user_data() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("custom npm prefix");
        let modules = prefix.join(if cfg!(windows) {
            "node_modules"
        } else {
            "lib/node_modules"
        });
        let package = modules.join("@deepseek-ai/dsh");
        std::fs::create_dir_all(package.join("lib")).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh"}"#,
        )
        .unwrap();
        let executable = package.join("lib/bin.js");
        std::fs::write(&executable, "launcher").unwrap();
        let entry = prefix.join(if cfg!(windows) { "dsh.cmd" } else { "bin/dsh" });
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(
            &entry,
            r#"node "%dp0%\node_modules\@deepseek-ai\dsh\lib\bin.js""#,
        )
        .unwrap();
        write_fixture_npm(&entry);
        let inst = ToolInstallation {
            real: std::fs::canonicalize(if cfg!(windows) { &entry } else { &executable }).unwrap(),
            ..installation(&entry)
        };
        let user_data = temp.path().join(".dsh/profiles/web/cordis.patch.yml");
        std::fs::create_dir_all(user_data.parent().unwrap()).unwrap();
        std::fs::write(&user_data, "user settings").unwrap();
        let command = package_uninstall_command("dsh", &inst).unwrap().unwrap();
        assert!(command.contains(&format!(
            "uninstall -g --prefix {}",
            quote(&prefix.to_string_lossy())
        )));
        assert!(command.ends_with("@deepseek-ai/dsh"));
        assert!(!command.contains(".dsh"));
        assert_eq!(std::fs::read_to_string(user_data).unwrap(), "user settings");
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"unrelated-package"}"#,
        )
        .unwrap();
        assert!(package_uninstall_command("dsh", &inst).unwrap().is_none());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_npm_path_fallback_uses_batch_compatible_path() {
        use std::os::windows::process::CommandExt;
        use std::time::Duration;

        const TEST_PROBE_TIMEOUT: Duration = Duration::from_secs(30);
        const FIXTURE_ROOT: &str = "CC_SWITCH_TEST_NPM_UNINSTALL_ROOT";
        if let Some(root) = std::env::var_os(FIXTURE_ROOT) {
            let root = PathBuf::from(root);
            let prefix = root.join("custom npm prefix");
            let entry = prefix.join("codex.cmd");
            let npm = root.join("Program Files").join("nodejs").join("npm.cmd");
            let marker = npm.with_file_name("npm-args.txt");
            let inst = installation(&entry);
            assert!(manager_next_to(&inst.path, "npm").is_none());

            let resolved = resolve_path_default(
                "npm",
                CommandDeadline::from_timeout(Some(TEST_PROBE_TIMEOUT)),
            )
            .unwrap()
            .expect("npm should resolve from the separate PATH directory");
            assert_eq!(resolved, std::fs::canonicalize(&npm).unwrap());
            assert!(resolved.to_string_lossy().starts_with(r"\\?\"));

            let plan = plan_for_install("codex", &inst).unwrap();
            let arguments = format!(
                "uninstall -g --prefix {} @openai/codex",
                quote(&prefix.to_string_lossy())
            );
            // PATH lookup expands 8.3 aliases (e.g. RUNNER~1) before removing the
            // verbatim prefix, so the batch path may differ from the fixture spelling.
            let npm_for_batch = windows_shell_compatible_path(&resolved);
            assert_eq!(
                plan.command,
                format!("{} {arguments}", quote(&npm_for_batch.to_string_lossy()))
            );
            assert!(!plan.native);
            assert!(!plan.command.contains(r"\\?\"));
            assert!(!marker.exists(), "planning must not execute npm");

            run_package_uninstall(&plan.command)
                .expect("PATH npm.cmd should execute via batch call");
            assert_eq!(std::fs::read_to_string(marker).unwrap().trim(), arguments);
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("custom npm prefix");
        let package = prefix.join("node_modules/@openai/codex");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        std::fs::write(
            prefix.join("codex.cmd"),
            "@echo off\r\nrem node_modules/@openai/codex/codex.js\r\n",
        )
        .unwrap();
        let node_dir = temp.path().join("Program Files").join("nodejs");
        std::fs::create_dir_all(&node_dir).unwrap();
        std::fs::write(
            node_dir.join("npm.cmd"),
            "@echo off\r\n>\"%~dp0npm-args.txt\" echo %*\r\nexit /b 0\r\n",
        )
        .unwrap();

        // Isolate PATH in a child test process so parallel tests keep their environment.
        let inherited_path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(node_dir.clone()).chain(std::env::split_paths(&inherited_path)),
        )
        .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "commands::misc::tool_uninstall::tests::windows_npm_path_fallback_uses_batch_compatible_path",
                "--nocapture",
            ])
            .env(FIXTURE_ROOT, temp.path())
            .env("PATH", path)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "PATH fallback regression failed:\n{}\n{}",
            decode_command_output(&output.stdout),
            decode_command_output(&output.stderr)
        );
        assert!(node_dir.join("npm-args.txt").is_file());
    }

    #[test]
    fn unknown_executable_is_not_removed_or_assumed_to_be_npm() {
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("codex.exe");
        std::fs::write(&executable, "MZ").unwrap();
        let inst = installation(&executable);
        assert!(package_uninstall_command("codex", &inst).unwrap().is_none());
        assert!(!known_native_install("codex", &inst));
        assert!(executable.exists());
    }

    #[test]
    fn nearby_npm_package_does_not_claim_an_unrelated_executable() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("node_modules/@openai/codex");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        let executable = temp.path().join("codex.cmd");
        std::fs::write(&executable, "unrelated launcher").unwrap();
        assert!(npm_prefix("codex", &installation(&executable)).is_none());
        std::fs::write(
            &executable,
            r#"node "%dp0%\node_modules\@openai\codex\bin\codex.js""#,
        )
        .unwrap();
        assert_eq!(
            npm_prefix_for_layout("codex", &installation(&executable), true),
            Some(("@openai/codex", temp.path().to_path_buf()))
        );
    }

    #[test]
    fn npm_layout_rejects_local_dependencies_and_installer_launchers() {
        for windows in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let release = temp.path().join("project/vendor/releases/1.0");
            let package = release.join("node_modules/@openai/codex");
            std::fs::create_dir_all(&package).unwrap();
            std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
            let executable = package.join("cli.js");
            std::fs::write(&executable, "launcher").unwrap();
            let local_bin = release.join("node_modules/.bin/codex");
            std::fs::create_dir_all(local_bin.parent().unwrap()).unwrap();
            std::fs::write(&local_bin, "launcher").unwrap();
            let inst = ToolInstallation {
                real: std::fs::canonicalize(&executable).unwrap(),
                ..installation(&local_bin)
            };
            assert!(npm_prefix_for_layout("codex", &inst, windows).is_none());
            // Even a direct package target is not a global installation.
            assert!(npm_prefix_for_layout("codex", &installation(&executable), windows).is_none());

            let bin = temp.path().join(".local/bin/codex");
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            std::fs::write(&bin, "#!/bin/sh\nexec release/node_modules/.bin/codex").unwrap();
            assert!(npm_prefix_for_layout("codex", &installation(&bin), windows).is_none());
        }
    }

    #[test]
    fn posix_npm_layout_requires_lib_modules_and_a_matching_global_bin() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("custom prefix");
        let package = prefix.join("lib/node_modules/@openai/codex");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        let executable = package.join("codex.js");
        std::fs::write(&executable, "launcher").unwrap();
        let inst = ToolInstallation {
            path: prefix.join("bin/codex").to_string_lossy().into_owned(),
            ..installation(&executable)
        };
        assert_eq!(
            npm_prefix_for_layout("codex", &inst, false),
            Some(("@openai/codex", prefix))
        );
        let unrelated = ToolInstallation {
            path: temp.path().join("bin/codex").to_string_lossy().into_owned(),
            ..inst
        };
        assert!(npm_prefix_for_layout("codex", &unrelated, false).is_none());
    }

    #[test]
    fn source_badges_and_sibling_managers_do_not_prove_package_ownership() {
        for (tool, manager) in [("codex", "volta"), ("opencode", "pnpm")] {
            let temp = tempfile::tempdir().unwrap();
            let entry = temp.path().join(format!("{tool}.cmd"));
            std::fs::write(&entry, "unrelated launcher").unwrap();
            for suffix in ["", ".cmd", ".exe"] {
                std::fs::write(temp.path().join(format!("{manager}{suffix}")), "manager").unwrap();
            }
            let inst = ToolInstallation {
                source: manager.into(),
                ..installation(&entry)
            };
            assert!(plan_for_install(tool, &inst).is_err());
            assert!(entry.exists());
        }
    }

    #[test]
    fn brew_uninstall_rejects_unrelated_packages_and_shims() {
        for (tool, real) in [
            ("codex", "/opt/homebrew/Cellar/mise/1/bin/mise"),
            ("claude", "/opt/homebrew/Cellar/volta/1/bin/volta-shim"),
            ("claude", "/opt/homebrew/Cellar/claude-code/1/bin/claude"),
            ("codex", "/opt/homebrew/Cellar/codex/1/bin/codex"),
            ("codex", "/opt/homebrew/Caskroom/unrelated/1/bin/codex"),
        ] {
            let inst = ToolInstallation {
                path: format!("/Users/me/.local/share/mise/shims/{tool}"),
                real: real.into(),
                version: None,
                runnable: false,
                error: None,
                exited_with_error: false,
                source: "homebrew".into(),
                is_path_default: true,
            };
            assert!(plan_for_install(tool, &inst).is_err(), "{tool}: {real}");
        }
    }

    #[test]
    fn brew_uninstall_allows_only_the_matching_formula_or_cask() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().to_string_lossy().replace('\\', "/");
        let brew = format!("{prefix}/bin/brew");
        std::fs::create_dir_all(temp.path().join("bin")).unwrap();
        std::fs::write(&brew, "fixture brew").unwrap();

        for (tool, location, token, flag) in [
            ("claude", "Caskroom", "claude-code", "--cask"),
            ("claude", "Caskroom", "claude-code@latest", "--cask"),
            ("codex", "Caskroom", "codex", "--cask"),
            ("opencode", "Cellar", "opencode", "--formula"),
            ("opencode", "Cellar", "opencode-v2", "--formula"),
            ("agy", "Caskroom", "antigravity-cli", "--cask"),
        ] {
            let real = format!("{prefix}/{location}/{token}/1/bin/{tool}");
            let command = brew_uninstall_command(tool, &real).unwrap().unwrap();
            assert_eq!(
                command,
                format!("{} uninstall {flag} {}", quote(&brew), quote(token))
            );
        }
        let inst = ToolInstallation {
            path: format!("{prefix}/bin/opencode"),
            real: format!(
                "{prefix}/Cellar/opencode/1/libexec/lib/node_modules/opencode-ai/bin/opencode"
            )
            .into(),
            version: None,
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "homebrew".into(),
            is_path_default: true,
        };
        let plan = plan_for_install("opencode", &inst).unwrap();
        assert!(plan.command.contains("uninstall --formula"));
        assert!(!plan.command.contains("npm"));
        std::fs::remove_file(&brew).unwrap();
        assert!(
            plan_for_install("opencode", &inst).is_err(),
            "do not preview a missing brew executable"
        );
    }

    #[test]
    fn confirmation_rejects_a_changed_target_or_command() {
        let temp = tempfile::tempdir().unwrap();
        let entry = temp.path().join("codex");
        std::fs::write(&entry, "launcher").unwrap();
        let plan = ToolUninstallPlan {
            tool: "codex".into(),
            path: entry.to_string_lossy().into_owned(),
            real_path: entry.to_string_lossy().into_owned(),
            command: "npm uninstall -g @openai/codex".into(),
            native: false,
        };
        assert!(validate_confirmed_plan(&plan, &plan).is_ok());
        let mut changed = plan.clone();
        changed.path.push_str("-other");
        assert!(validate_confirmed_plan(&changed, &plan).is_err());
        changed = plan.clone();
        changed.real_path.push_str("-other");
        assert!(validate_confirmed_plan(&changed, &plan).is_err());
        changed = plan.clone();
        changed.command.push_str(" --full");
        assert!(validate_confirmed_plan(&changed, &plan).is_err());
        assert!(entry.exists());
    }

    #[test]
    fn claude_native_plan_rejects_a_user_wrapper() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let entry = bin.join("claude");
        std::fs::write(&entry, "#!/bin/sh\necho my wrapper\n").unwrap();
        assert!(plan_for_install("claude", &installation(&entry)).is_err());
        assert!(entry.exists());
        std::fs::write(&entry, b"\x7fELF").unwrap();
        assert!(
            plan_for_install("claude", &installation(&entry))
                .unwrap()
                .native
        );
    }

    #[test]
    fn native_layout_requires_the_real_target_to_belong_to_the_installer() {
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("unrelated.exe");
        std::fs::write(&executable, "MZ").unwrap();
        for (tool, launcher) in [("codex", "Programs/OpenAI/Codex/bin/codex.exe")] {
            let inst = ToolInstallation {
                path: temp.path().join(launcher).to_string_lossy().into_owned(),
                ..installation(&executable)
            };
            assert!(!known_native_install(tool, &inst));
        }
        for (tool, binary) in [
            (
                "codex",
                ".codex/packages/standalone/releases/0.157.0-linux/bin/codex",
            ),
            (
                "codex",
                ".codex/packages/standalone/releases/0.150.0-linux/codex",
            ),
            ("opencode", ".opencode/bin/opencode"),
            ("agy", ".local/bin/agy"),
            ("agy", "AppData/Local/agy/bin/agy.exe"),
        ] {
            let path = temp.path().join(binary);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"\x7fELF").unwrap();
            assert!(known_native_install(tool, &installation(&path)));
        }
        assert!(executable.exists());
    }

    #[cfg(unix)]
    #[test]
    fn removal_verification_rejects_dangling_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let entry = temp.path().join("codex");
        std::os::unix::fs::symlink(temp.path().join("missing-mise"), &entry).unwrap();
        assert!(!entry.exists());
        assert!(verify_removed("codex", &entry.to_string_lossy()).is_err());
        std::fs::remove_file(&entry).unwrap();
        assert!(verify_removed("codex", &entry.to_string_lossy()).is_ok());
    }

    #[test]
    fn native_uninstall_keeps_configuration_and_other_files() {
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("claude.exe");
        let config = temp.path().join("settings.json");
        std::fs::write(&executable, "MZ").unwrap();
        std::fs::write(&config, "settings").unwrap();
        let inst = installation(&executable);
        remove_native_files(&inst, std::slice::from_ref(&inst.real)).unwrap();
        assert!(!executable.exists());
        assert_eq!(std::fs::read_to_string(config).unwrap(), "settings");
    }

    #[test]
    fn native_uninstall_rejects_changed_target() {
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("claude.exe");
        std::fs::write(&executable, "MZ").unwrap();
        let mut inst = installation(&executable);
        inst.real = temp.path().join("another.exe");
        assert!(remove_native_files(&inst, std::slice::from_ref(&executable)).is_err());
        assert!(executable.exists());
    }

    #[test]
    fn opencode_v2_npm_install_is_owned_by_its_own_package() {
        for (package, dir) in [
            ("opencode-ai", "opencode-ai"),
            ("@opencode/cli", "@opencode/cli"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let prefix = temp.path().join("prefix");
            let pkg = prefix.join("lib/node_modules").join(dir);
            std::fs::create_dir_all(pkg.join("bin")).unwrap();
            std::fs::write(
                pkg.join("package.json"),
                format!(r#"{{"name":"{package}"}}"#),
            )
            .unwrap();
            let target = pkg.join("bin/opencode.exe");
            std::fs::write(&target, "binary").unwrap();
            let inst = ToolInstallation {
                path: prefix.join("bin/opencode").to_string_lossy().into_owned(),
                ..installation(&target)
            };
            assert_eq!(
                npm_prefix_for_layout("opencode", &inst, false),
                Some((package, prefix.clone()))
            );
        }

        // Windows npm shim of a 2.x install.
        let temp = tempfile::tempdir().unwrap();
        let pkg = temp.path().join("node_modules/@opencode/cli");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("package.json"), r#"{"name":"@opencode/cli"}"#).unwrap();
        let shim = temp.path().join("opencode.cmd");
        std::fs::write(
            &shim,
            r#""%dp0%\node_modules\@opencode\cli\bin\opencode.exe"   %*"#,
        )
        .unwrap();
        assert_eq!(
            npm_prefix_for_layout("opencode", &installation(&shim), true),
            Some(("@opencode/cli", temp.path().to_path_buf()))
        );
    }
    #[test]
    fn opencode_native_removal_includes_only_the_v2_installer_alias() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join(".opencode/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let entry = bin.join("opencode");
        std::fs::write(&entry, b"\x7fELF").unwrap();
        let inst = installation(&entry);
        assert!(!native_removal_paths("opencode", &inst)
            .iter()
            .any(|path| path.ends_with("opencode2")));

        let alias = bin.join("opencode2");
        std::fs::write(
            &alias,
            "#!/bin/sh\nexec \"$(dirname \"$0\")/opencode\" \"$@\"\n",
        )
        .unwrap();
        let cmd = bin.join("opencode2.cmd");
        std::fs::write(
            &cmd,
            "@echo off\r\n\"%~dp0opencode.exe\" %*\r\nexit /b %errorlevel%\r\n",
        )
        .unwrap();
        let paths = native_removal_paths("opencode", &inst);
        assert!(paths.contains(&inst.real.parent().unwrap().join("opencode2")));
        assert!(paths.contains(&inst.real.parent().unwrap().join("opencode2.cmd")));

        // A user's own script under that name stays.
        std::fs::write(&alias, "#!/bin/sh\necho mine\n").unwrap();
        assert!(!native_removal_paths("opencode", &inst)
            .contains(&inst.real.parent().unwrap().join("opencode2")));
    }
}
