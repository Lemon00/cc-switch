use cc_switch_core::{config, database::Database, provider::Provider, AppType};
use serde_json::{json, Value};
use std::{
    fs,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn run(home: &std::path::Path, args: &[&str]) -> (i32, Value) {
    let output = tempfile::tempfile().unwrap();
    let errors = tempfile::tempfile().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_cc-switch-cli"));
    command
        .args(args)
        .env("CC_SWITCH_TEST_HOME", home)
        .env("CC_SWITCH_CONFIG_DIR", home.join(".cc-switch"))
        .env("DSH_HOME", home.join(".dsh"))
        .stdin(Stdio::null())
        .stdout(output.try_clone().unwrap())
        .stderr(errors.try_clone().unwrap());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("CLI timed out: {args:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    use std::io::{Read, Seek, SeekFrom};
    let mut output = output;
    let mut errors = errors;
    output.seek(SeekFrom::Start(0)).unwrap();
    errors.seek(SeekFrom::Start(0)).unwrap();
    let mut stdout = String::new();
    let mut stderr = String::new();
    output.read_to_string(&mut stdout).unwrap();
    errors.read_to_string(&mut stderr).unwrap();
    let value = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("JSON output {args:?}: {error}\n{stdout}\n{stderr}"));
    (status.code().unwrap(), value)
}

#[test]
fn real_cli_diagnoses_without_initializing_and_restores_a_previewed_database() {
    let home = tempfile::tempdir().unwrap();
    let (code, report) = run(
        home.path(),
        &["doctor", "--app", "codex", "--redacted", "--json"],
    );
    assert_eq!(code, 2);
    assert_eq!(report["readOnly"], true);
    assert!(!home.path().join(".cc-switch").exists());
    assert!(!report.to_string().contains(home.path().to_str().unwrap()));
    let (code, error) = run(home.path(), &["doctor", "--app", "unknown", "--json"]);
    assert_eq!(code, 1);
    assert_eq!(error["status"], "failed");

    let previous = std::env::var_os("CC_SWITCH_TEST_HOME");
    std::env::set_var("CC_SWITCH_TEST_HOME", home.path());
    config::set_app_config_dir_override(home.path().join(".cc-switch"));
    struct Reset(Option<std::ffi::OsString>);
    impl Drop for Reset {
        fn drop(&mut self) {
            config::clear_app_config_dir_override();
            match self.0.take() {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
            let _ = cc_switch_core::settings::refresh_settings_read_only();
        }
    }
    let _reset = Reset(previous);
    cc_switch_core::settings::update_settings(Default::default()).unwrap();
    let db = Database::init().unwrap();
    let original = Provider::with_id(
        "original".into(),
        "Original".into(),
        json!({"auth":{"OPENAI_API_KEY":"test-secret"}, "config":"model = \"test\"\n"}),
        None,
    );
    db.save_provider(&AppType::Codex, &original).unwrap();
    let (code, backup) = run(home.path(), &["backup", "create", "--json"]);
    assert_eq!(code, 0, "{backup}");
    let filename = backup["filename"].as_str().unwrap();
    let newer = Provider::with_id(
        "newer".into(),
        "Newer".into(),
        original.settings_config.clone(),
        None,
    );
    db.save_provider(&AppType::Codex, &newer).unwrap();
    let (code, preview) = run(home.path(), &["backup", "preview", filename, "--json"]);
    assert_eq!(code, 0, "{preview}");
    assert_eq!(preview["backup"]["providers"], 1);
    let plan = home.path().join("restore-plan.json");
    let mut encoded = vec![0xef, 0xbb, 0xbf];
    encoded.extend(serde_json::to_vec(&preview).unwrap());
    fs::write(&plan, encoded).unwrap();
    let (code, restored) = run(
        home.path(),
        &[
            "backup",
            "restore",
            "--plan",
            plan.to_str().unwrap(),
            "--yes",
            "--json",
        ],
    );
    assert_eq!(code, 0, "{restored}");
    assert!(home
        .path()
        .join(".cc-switch/backups")
        .join(restored["safetyBackup"].as_str().unwrap())
        .is_file());
    assert!(home
        .path()
        .join(".cc-switch/backups")
        .join(filename)
        .is_file());
    assert!(db
        .get_provider_by_id("newer", &AppType::Codex)
        .unwrap()
        .is_none());
    let (code, report) = run(home.path(), &["--app", "codex", "doctor", "--json"]);
    assert_eq!(code, 0, "{report}");
    assert!(report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|check| check["code"] == "provider.not_selected"));

    let (code, preview) = run(
        home.path(),
        &[
            "config", "preview", "provider", "original", "--app", "codex", "--json",
        ],
    );
    assert_eq!(code, 0, "{preview}");
    fs::write(&plan, serde_json::to_vec(&preview).unwrap()).unwrap();
    let mut changed = original;
    changed.name = "Changed elsewhere".into();
    db.save_provider(&AppType::Codex, &changed).unwrap();
    let (code, conflict) = run(
        home.path(),
        &["config", "apply", plan.to_str().unwrap(), "--yes", "--json"],
    );
    assert_eq!(code, 1);
    assert_eq!(conflict["status"], "conflict");
    assert!(!home.path().join(".codex/config.toml").exists());
    // GUI/core creates the account, a real CLI process changes the queue/policy,
    // and the original database handle observes the same persisted state.
    let (code, queue) = run(home.path(), &["failover", "add", "original", "--json"]);
    assert_eq!(code, 0, "{queue}");
    assert!(db
        .is_in_failover_queue(&AppType::Codex, "original")
        .unwrap());
    let (code, bad) = run(home.path(), &["failover", "reorder", "unknown", "--json"]);
    assert_eq!(code, 1, "{bad}");
    assert_eq!(
        db.get_failover_queue(&AppType::Codex).unwrap()[0].provider_id,
        "original"
    );
    let policy = json!({"schemaVersion":1,"strategy":"priority","sessionAffinity":true,"priority":["original"]});
    let policy_path = home.path().join("routing-policy.json");
    fs::write(&policy_path, policy.to_string()).unwrap();
    let (code, saved) = run(
        home.path(),
        &["routing", "set", policy_path.to_str().unwrap(), "--json"],
    );
    assert_eq!(code, 0, "{saved}");
    assert_eq!(
        serde_json::to_value(
            cc_switch_core::services::routing_policy::get(&db, &AppType::Codex).unwrap()
        )
        .unwrap(),
        policy
    );
    let (code, profile) = run(home.path(), &["models", "profile", "original", "--json"]);
    assert_eq!(code, 0, "{profile}");
    assert!(!profile.to_string().contains("test-secret"));
    assert_eq!(profile["models"][0]["model"], "test");
    let (code, rejected) = run(
        home.path(),
        &["models", "verify", "original", "test", "--json"],
    );
    assert_ne!(code, 0, "{rejected}"); // Billable probe requires --yes.
    let (code, removed) = run(home.path(), &["failover", "remove", "original", "--json"]);
    assert_eq!(code, 0, "{removed}");
    assert!(!db
        .is_in_failover_queue(&AppType::Codex, "original")
        .unwrap());
    // Legacy plans with plain message strings still apply, while a detached
    // selection must not return the success exit code or claim activation.
    let (code, mut preview) = run(
        home.path(),
        &[
            "config", "preview", "provider", "original", "--app", "codex", "--json",
        ],
    );
    assert_eq!(code, 0, "{preview}");
    for field in ["fields", "effects"] {
        for message in preview[field].as_array_mut().unwrap() {
            *message = message["text"].clone();
        }
    }
    fs::write(&plan, preview.to_string()).unwrap();
    let (code, applied) = run(
        home.path(),
        &["config", "apply", plan.to_str().unwrap(), "--yes", "--json"],
    );
    assert_eq!(code, 0, "{applied}");
    let native = home.path().join(".codex/config.toml");
    let native_before = fs::read(&native).unwrap();
    let mut deferred = changed.clone();
    deferred.id = "deferred".into();
    db.save_provider(&AppType::Codex, &deferred).unwrap();
    let live_path = home.path().join(".cc-switch/live-state.json");
    fs::write(
        &live_path,
        json!({"version":1,"apps":{"codex":{
            "mode":"proxy","attached":false,"proxy_route":"original","file_owner":"original"
        }}})
        .to_string(),
    )
    .unwrap();
    let (code, preview) = run(
        home.path(),
        &[
            "config", "preview", "provider", "deferred", "--app", "codex", "--json",
        ],
    );
    assert_eq!(code, 0, "{preview}");
    fs::write(&plan, preview.to_string()).unwrap();
    let (code, report) = run(
        home.path(),
        &["config", "apply", plan.to_str().unwrap(), "--yes", "--json"],
    );
    assert_eq!(code, 1, "{report}");
    assert_eq!(report["status"], "deferred");
    assert!(report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|step| step["resource"] == "verification" && step["status"] == "remembered"));
    assert_eq!(fs::read(native).unwrap(), native_before);
    let live: cc_switch_core::mode::state::LiveState =
        serde_json::from_slice(&fs::read(live_path).unwrap()).unwrap();
    assert_eq!(live.apps["codex"].proxy_route.as_deref(), Some("deferred"));
    assert!(!live.apps["codex"].attached);
    fs::write(
        home.path().join(".cc-switch/settings.json"),
        b"broken settings",
    )
    .unwrap();
    let settings_files = fs::read_dir(home.path().join(".cc-switch"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<std::collections::BTreeSet<_>>();
    let (code, report) = run(home.path(), &["doctor", "--json"]);
    assert_eq!(code, 2, "{report}");
    assert!(report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|check| check["code"] == "settings.unreadable"));
    assert_eq!(
        fs::read(home.path().join(".cc-switch/settings.json")).unwrap(),
        b"broken settings"
    );
    assert_eq!(
        fs::read_dir(home.path().join(".cc-switch"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>(),
        settings_files
    );
}
