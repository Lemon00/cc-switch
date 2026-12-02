//! Exercise the CLI output as well as the metadata write against an isolated on-disk database.
use cc_switch_core::{app::AppType, config, database::Database, provider::Provider};
use serde_json::json;
use std::{fs, process::Command};

#[test]
fn reasoning_only_backs_up_valid_writes_and_keeps_live_files_intact() {
    let home = tempfile::tempdir().unwrap();
    let config_dir = home.path().join(".cc-switch");
    fs::create_dir(&config_dir).unwrap();
    config::set_app_config_dir_override(config_dir.clone());
    let db = Database::init().unwrap();
    let row = Provider::with_id(
        "example".into(),
        "Example".into(),
        json!({"config":"", "auth":{}}),
        None,
    );
    db.save_provider(&AppType::Codex, &row).unwrap();
    let live = home.path().join(".codex/config.toml");
    fs::create_dir(live.parent().unwrap()).unwrap();
    fs::write(&live, "# user configuration\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cc-switch-cli"))
            .args(["--app", "codex", "provider", "reasoning", "example"])
            .args(args)
            .env("CC_SWITCH_CONFIG_DIR", &config_dir)
            .env("CC_SWITCH_TEST_HOME", home.path())
            .output()
            .unwrap()
    };
    let backup = config_dir.join("backups");
    let result = run(&[]);
    assert!(result.status.success(), "{:?}", result);
    assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), "{}");
    assert!(!run(&["--thinking-param", "unknown"]).status.success());
    assert!(db
        .get_provider_by_id("example", &AppType::Codex)
        .unwrap()
        .unwrap()
        .meta
        .unwrap_or_default()
        .codex_chat_reasoning
        .is_none());
    assert!(!backup.exists() || fs::read_dir(&backup).unwrap().next().is_none());
    if backup.exists() {
        fs::remove_dir(&backup).unwrap();
    }
    fs::write(&backup, "block backup directory").unwrap();
    let result = run(&["--supports-thinking", "false"]);
    assert!(result.status.success(), "{:?}", result);
    assert!(String::from_utf8(result.stderr)
        .unwrap()
        .contains("数据库备份失败（继续写入）"));
    fs::remove_file(&backup).unwrap();
    let result = run(&["--supports-effort", "off"]);
    assert!(result.status.success(), "{:?}", result);
    assert!(String::from_utf8(result.stdout)
        .unwrap()
        .contains("已备份数据库到"));
    let result = run(&[]);
    assert!(result.status.success());
    let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(value["thinkingParam"], "none");
    assert_eq!(value["effortParam"], "none");
    assert_eq!(fs::read_to_string(live).unwrap(), "# user configuration\n");
}
