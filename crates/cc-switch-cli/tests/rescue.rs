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

fn session_fixture(
    home: &std::path::Path,
    folder: &str,
    id: &str,
    text: &str,
) -> std::path::PathBuf {
    let dir = home.join(".codex/sessions").join(folder);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("rollout-2026-12-15T10-30-00-{id}.jsonl"));
    let rows = [
        json!({"timestamp":"2026-12-15T02:30:00Z","type":"session_meta","payload":{"id":id,"cwd":"/tmp/example"}}),
        json!({"timestamp":"2026-12-15T02:30:01Z","type":"turn_context","payload":{"model":"gpt-5.4"}}),
        json!({"timestamp":"2026-12-15T02:30:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":text}]}}),
        json!({"timestamp":"2026-12-15T02:30:03Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":120,"output_tokens":30,"total_tokens":150},"last_token_usage":{"input_tokens":120,"output_tokens":30,"total_tokens":150}}}}),
    ];
    fs::write(
        &file,
        rows.iter().map(|r| format!("{r}\n")).collect::<String>(),
    )
    .unwrap();
    file
}

#[test]
fn sessions_are_read_only_scoped_and_require_an_unambiguous_source() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let id = "00000000-1111-2222-3333-444444444444";
    let a = session_fixture(home, "a", id, &"例".repeat(5000));
    let b = session_fixture(home, "b", id, "another");
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(&b)
        .unwrap()
        .write_all(b"{\"unfinished\":")
        .unwrap();
    let query = |offset| {
        run(
            home,
            &[
                "sessions", "list", "--offset", offset, "--limit", "1", "--json",
            ],
        )
    };
    let (code, page) = query("0");
    assert_eq!(code, 0, "{page}");
    assert_eq!(page["total"], 2, "{page}");
    assert_ne!(
        page["sessions"][0]["sourcePath"],
        query("1").1["sessions"][0]["sourcePath"]
    );
    assert_eq!(query("0").1, page);
    assert_eq!(
        run(home, &["sessions", "search", "EXAMPLE", "--json"]).1["total"],
        2
    );
    for action in ["show", "resume"] {
        let mut args = vec!["sessions", action, id, "--json"];
        if action == "resume" {
            args.push("--print");
        }
        assert!(run(home, &args).1.to_string().contains("--source"));
    }
    let source = page["sessions"][0]["sourcePath"].as_str().unwrap();
    assert_eq!(std::path::Path::new(source), a.as_path());
    let (code, show) = run(
        home,
        &["sessions", "show", id, "--source", source, "--json"],
    );
    assert_eq!(code, 0, "{show}");
    assert_eq!(show["messages"][0]["truncated"], true);
    assert_eq!(
        show["messages"][0]["content"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        4096
    );
    assert_eq!(
        run(
            home,
            &["sessions", "resume", id, "--source", source, "--print", "--json"]
        )
        .1["resumeCommand"],
        format!("codex resume {id}")
    );
    fs::write(
        &a,
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"different-id\"}}\n",
    )
    .unwrap();
    assert_eq!(
        run(
            home,
            &["sessions", "show", id, "--source", source, "--json"]
        )
        .0,
        1
    );
    assert_eq!(
        run(home, &["usage", "summary", "--range", "7d", "--json"]).0,
        1
    );
    assert!(!home.join(".cc-switch").exists());
    fs::create_dir(home.join(".cc-switch")).unwrap();
    fs::write(
        home.join(".cc-switch/frontend-apps.json"),
        r#"{"cli":["agy"]}"#,
    )
    .unwrap();
    assert_eq!(
        run(home, &["sessions", "list", "--all", "--json"]).1["total"],
        0
    );
    assert_eq!(
        run(home, &["--app", "codex", "sessions", "list", "--json"]).0,
        1
    );
}

struct TestHome {
    _lock: std::sync::MutexGuard<'static, ()>,
    previous: Option<std::ffi::OsString>,
}

impl TestHome {
    fn enter(home: &std::path::Path) -> Self {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = Self {
            _lock: LOCK.lock().unwrap_or_else(|e| e.into_inner()),
            previous: std::env::var_os("CC_SWITCH_TEST_HOME"),
        };
        std::env::set_var("CC_SWITCH_TEST_HOME", home);
        config::set_app_config_dir_override(home.join(".cc-switch"));
        cc_switch_core::settings::update_settings(Default::default()).unwrap();
        guard
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        config::clear_app_config_dir_override();
        match self.previous.take() {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }
        let _ = cc_switch_core::settings::refresh_settings_read_only();
    }
}

#[test]
fn sync_reports_file_errors_separately_from_partial_imports() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let _reset = TestHome::enter(home);
    let db = Database::init().unwrap();
    let sessions = home.join(".codex/sessions");
    fs::create_dir_all(&sessions).unwrap();
    let corrupt =
        sessions.join("rollout-2026-12-15T10-30-00-00000000-1111-2222-3333-666666666666.jsonl.zst");
    fs::write(corrupt, b"invalid zstd stream").unwrap();
    let sync = || {
        run(
            home,
            &["--app", "codex", "sessions", "sync-usage", "--json"],
        )
    };
    let (code, failed) = sync();
    assert_eq!(code, 1, "{failed}");
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["failed"], 1);
    assert_eq!(failed["imported"], 0);

    session_fixture(
        home,
        "good",
        "00000000-1111-2222-3333-444444444444",
        "valid",
    );
    let (code, partial) = sync();
    assert_eq!(code, 2, "{partial}");
    assert_eq!(partial["status"], "partial");
    assert_eq!(partial["failed"], 1);
    assert_eq!(partial["imported"], 1);
    assert_eq!(
        db.get_usage_summary(None, None, Some("codex"), None, None)
            .unwrap()
            .total_requests,
        1
    );
}

#[test]
fn explicit_sync_serializes_processes_and_range_queries_do_not_import() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let _reset = TestHome::enter(home);
    let db = Database::init().unwrap();
    session_fixture(home, "a", "00000000-1111-2222-3333-444444444444", "hello");
    for range in ["today", "7d", "30d"] {
        let (code, report) = run(home, &["usage", "summary", "--range", range, "--json"]);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["summary"]["totalRequests"], 0);
        assert_eq!(report["models"], json!([]));
        assert_eq!(report["providers"], json!([]));
    }
    assert!(!home.join(".cc-switch/session-usage.lock").exists());
    let sync = || {
        run(
            home,
            &["--app", "codex", "sessions", "sync-usage", "--json"],
        )
    };
    let guard = cc_switch_core::services::session_usage::lock_session_files().unwrap();
    std::thread::scope(|s| {
        let a = s.spawn(sync);
        let b = s.spawn(sync);
        std::thread::sleep(Duration::from_millis(250));
        assert!(!a.is_finished() && !b.is_finished());
        drop(guard);
        let reports = [a.join().unwrap(), b.join().unwrap()];
        assert!(reports.iter().all(|(code, _)| *code == 0), "{reports:?}");
        assert_eq!(
            reports
                .iter()
                .map(|(_, r)| r["imported"].as_u64().unwrap())
                .sum::<u64>(),
            1,
            "{reports:?}"
        );
    });
    assert_eq!(sync().1["status"], "skipped");
    assert_eq!(
        db.get_usage_summary(None, None, Some("codex"), None, None)
            .unwrap()
            .total_requests,
        1
    );
    // Exercise the desktop Codex rebuild critical section while the CLI waits.
    use cc_switch_core::services::{session_usage, session_usage_codex};
    session_fixture(home, "b", "00000000-1111-2222-3333-555555555555", "second");
    std::thread::scope(|s| {
        let _local = session_usage::session_sync_mutex().blocking_lock();
        let guard = session_usage::lock_session_files().unwrap();
        let worker = s.spawn(sync);
        db.reset_codex_usage().unwrap();
        let rebuilt = session_usage_codex::sync_codex_usage(&db).unwrap();
        assert_eq!(rebuilt.imported, 2, "{rebuilt:?}");
        drop(guard);
        let (code, report) = worker.join().unwrap();
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["imported"], 0);
    });
    assert_eq!(
        db.get_usage_summary(None, None, Some("codex"), None, None)
            .unwrap()
            .total_requests,
        2
    );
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

    let _reset = TestHome::enter(home.path());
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
