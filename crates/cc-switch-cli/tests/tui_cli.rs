use std::process::{Command, Stdio};

#[test]
fn tui_rejects_redirected_io_and_extra_arguments_before_opening_database() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config");
    for (args, expected) in [
        (vec!["tui"], "需要交互式终端"),
        (vec!["--app", "agy", "tui"], "需要交互式终端"),
        (vec!["--app", "claude", "tui"], "需要交互式终端"),
        (vec!["tui", "--app", "codex"], "需要交互式终端"),
        (vec!["--app", "opencode", "tui"], "需要交互式终端"),
        (vec!["--app", "dsh", "tui"], "需要交互式终端"),
        (vec!["tui", "extra"], "无效命令或多余参数"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_cc-switch-cli"))
            .args(args)
            .env("CC_SWITCH_TEST_HOME", home.path())
            .env("CC_SWITCH_CONFIG_DIR", &config)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{:?}",
            output
        );
        assert!(!config.join("cc-switch.db").exists());
        assert!(!config.join("cli.json").exists());
    }
}

#[test]
fn tui_whitelist_is_independent_from_cli_and_workers_reject_extra_commands() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let whitelist = config.join("frontend-apps.json");
    std::fs::write(&whitelist, r#"{"cli":[],"tui":["claude","dsh"]}"#).unwrap();
    for (args, expected) in [
        (vec!["tui"], "需要交互式终端"),
        (vec!["--app", "dsh", "tui"], "需要交互式终端"),
        (vec!["--app", "codex", "tui"], "不在 TUI 白名单"),
        (
            vec!["--app", "claude", "provider", "list"],
            "CLI 应用白名单为空",
        ),
        (
            vec!["__tui-action", "--app", "claude", "provider", "list"],
            "无效的 TUI 操作",
        ),
        (
            vec!["__tui-action", "--app", "codex", "proxy", "show"],
            "不在 TUI 白名单",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_cc-switch-cli"))
            .args(args)
            .env("CC_SWITCH_TEST_HOME", home.path())
            .env("CC_SWITCH_CONFIG_DIR", &config)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
        assert!(!config.join("cc-switch.db").exists());
    }
    std::fs::write(&whitelist, r#"{"cli":["codex"],"tui":[]}"#).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cc-switch-cli"))
        .arg("tui")
        .env("CC_SWITCH_TEST_HOME", home.path())
        .env("CC_SWITCH_CONFIG_DIR", &config)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("TUI 应用白名单为空"));
    assert!(!config.join("cc-switch.db").exists());
}
