//! Mode changes must leave a standalone daemon serving after the command exits.
use cc_switch_core::provider::Provider;
use cc_switch_core::{config, AppState, AppType, Database, ProviderService};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

// These fixtures share the core's process-wide configuration directory/settings.
static FIXTURE_LOCK: Mutex<()> = Mutex::new(());

struct Fixture {
    db: Arc<Database>,
    home: tempfile::TempDir,
    saved_env: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let saved_env = ["CC_SWITCH_TEST_HOME", "CODEX_HOME"]
            .into_iter()
            .map(|name| (name, std::env::var_os(name)))
            .collect();
        std::env::set_var("CC_SWITCH_TEST_HOME", home.path());
        std::env::set_var("CODEX_HOME", home.path().join(".codex"));
        config::set_app_config_dir_override(home.path().join(".cc-switch"));
        let db = Arc::new(Database::init().unwrap());
        for id in ["alpha", "beta"] {
            let provider = Provider::with_id(
                id.into(),
                id.into(),
                json!({
                    "auth": {"OPENAI_API_KEY": format!("test-{id}-key")},
                    "config": format!("model_provider = \"custom\"\nmodel = \"fixture-model\"\n[model_providers.custom]\nname = \"Custom\"\nbase_url = \"https://{id}.invalid/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = true\n")
                }),
                None,
            );
            db.save_provider(&AppType::Codex, &provider).unwrap();
        }
        let fixture = Self {
            db,
            home,
            saved_env,
        };
        fixture.port(0);
        fixture.command(&["provider", "switch", "alpha"]).unwrap();
        cc_switch_core::settings::reload_settings().unwrap();
        fixture
    }

    fn port(&self, port: u16) {
        cc_switch_core::block_on(async {
            let mut proxy = self.db.get_global_proxy_config().await.unwrap();
            proxy.listen_port = port;
            self.db.update_global_proxy_config(proxy).await.unwrap();
        });
    }

    fn command(&self, args: &[&str]) -> Result<String, String> {
        self.command_for("codex", args)
    }

    fn command_for(&self, app: &str, args: &[&str]) -> Result<String, String> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cc-switch-cli"));
        command
            .args(["--app", app])
            .args(args)
            .env("CC_SWITCH_TEST_HOME", self.home.path())
            .env("CC_SWITCH_CONFIG_DIR", self.home.path().join(".cc-switch"))
            .env("CODEX_HOME", self.home.path().join(".codex"))
            .env_remove("CC_SWITCH_DAEMON_READY")
            .stdin(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let output = cc_switch_core::process_output::output_with_timeout(
            &mut command,
            Duration::from_secs(40),
        )?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if output.status.success() {
            Ok(text)
        } else {
            Err(text)
        }
    }

    fn mode(&self) -> Value {
        let state: Value = serde_json::from_slice(
            &fs::read(self.home.path().join(".cc-switch/live-state.json")).unwrap(),
        )
        .unwrap();
        state["apps"]["codex"].clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.home.path().join(".cc-switch/cli-proxy.pid").exists() {
            let _ = self.command(&["proxy", "disable"]);
        }
        config::clear_app_config_dir_override();
        for (name, value) in &self.saved_env {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

#[test]
fn tui_workers_share_listener_but_keep_routes_separate_and_detach_all_on_stop() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let config_dir = fixture.home.path().join(".cc-switch");
    let read_modes = || -> Value {
        serde_json::from_slice(&fs::read(config_dir.join("live-state.json")).unwrap()).unwrap()
    };
    for app in [AppType::Claude, AppType::Dsh, AppType::OpenCode] {
        let settings = match app {
            AppType::Claude => {
                json!({"env":{"ANTHROPIC_BASE_URL":"https://claude.invalid","ANTHROPIC_AUTH_TOKEN":"claude-key","ANTHROPIC_MODEL":"shared-model"}})
            }
            AppType::Dsh => {
                json!({"api":"openai-responses","options":{"baseURL":"https://dsh.invalid/v1","apiKey":"dsh-key"},"models":{"shared-model":{}}})
            }
            _ => {
                json!({"package":"@ai-sdk/openai-compatible","settings":{"baseURL":"https://opencode.invalid/v1","apiKey":"opencode-key"},"models":{"shared-model":{}}})
            }
        };
        let provider = Provider::with_id("native-test".into(), "Native".into(), settings, None);
        fixture.db.save_provider(&app, &provider).unwrap();
        fixture
            .command_for(
                app.as_str(),
                &["__tui-action", "provider", "switch", "native-test"],
            )
            .unwrap();
    }
    fs::write(
        config_dir.join("frontend-apps.json"),
        r#"{"cli":["codex"],"tui":["claude","dsh","opencode"]}"#,
    )
    .unwrap();
    fixture
        .command_for(
            "claude",
            &[
                "__tui-action",
                "proxy",
                "mode",
                "aggregation",
                "native-test",
            ],
        )
        .unwrap();
    let pid = fs::read_to_string(config_dir.join("cli-proxy.pid")).unwrap();
    fixture
        .command_for(
            "dsh",
            &["__tui-action", "proxy", "mode", "route", "native-test"],
        )
        .unwrap();
    fixture
        .command_for(
            "opencode",
            &["__tui-action", "proxy", "mode", "route", "native-test"],
        )
        .unwrap();
    fixture
        .command(&["proxy", "mode", "aggregation", "alpha"])
        .unwrap();
    assert_eq!(
        fs::read_to_string(config_dir.join("cli-proxy.pid")).unwrap(),
        pid
    );
    let modes = read_modes();
    for app in ["claude", "codex", "dsh", "opencode"] {
        assert_eq!(modes["apps"][app]["attached"], true, "{app}: {modes}");
    }
    assert_eq!(modes["apps"]["claude"]["proxy_route"], "native-test");
    assert_eq!(modes["apps"]["codex"]["proxy_route"], "alpha");
    assert_eq!(modes["apps"]["dsh"]["proxy_route"], "native-test");
    assert_eq!(modes["apps"]["opencode"]["proxy_route"], "native-test");
    assert_ne!(modes["apps"]["dsh"]["stack"]["enabled"], true);
    fixture
        .command_for("dsh", &["__tui-action", "proxy", "disable"])
        .unwrap();
    assert!(!config_dir.join("cli-proxy.pid").exists());
    let modes = read_modes();
    for app in ["claude", "codex", "dsh", "opencode"] {
        assert_ne!(modes["apps"][app]["attached"], true, "{app}: {modes}");
    }
    assert_eq!(modes["apps"]["claude"]["stack"]["enabled"], true);
    assert_eq!(modes["apps"]["codex"]["stack"]["enabled"], true);
}

#[test]
fn aggregation_and_route_modes_keep_daemon_alive_and_restore_direct_files() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let config_dir = fixture.home.path().join(".cc-switch");
    let db = &fixture.db;
    assert!(fixture
        .command(&["proxy", "mode", "aggregation", "missing"])
        .is_err());
    assert!(!config_dir.join("cli-proxy.pid").exists());

    fixture
        .command(&["proxy", "mode", "aggregation", "alpha"])
        .unwrap();
    let pid = fs::read_to_string(config_dir.join("cli-proxy.pid")).unwrap();
    let mode = fixture.mode();
    assert_eq!(mode["mode"], "proxy");
    assert_eq!(mode["attached"], true);
    assert_eq!(mode["stack"]["enabled"], true);
    assert_eq!(mode["stack"]["members"], json!(["alpha"]));
    let port = cc_switch_core::block_on(db.get_global_proxy_config())
        .unwrap()
        .listen_port;
    assert_ne!(port, 0);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
    let live_path = fixture.home.path().join(".codex/config.toml");
    let live = fs::read_to_string(&live_path).unwrap();
    assert!(live.contains(&format!("127.0.0.1:{port}")), "{live}");

    fixture
        .command(&["proxy", "mode", "aggregation", "beta"])
        .unwrap();
    assert_eq!(
        fs::read_to_string(config_dir.join("cli-proxy.pid")).unwrap(),
        pid
    );
    let mode = fixture.mode();
    assert_eq!(mode["proxy_route"], "beta");
    assert_eq!(mode["stack"]["members"], json!(["alpha", "beta"]));
    let catalog = fs::read_to_string(
        fixture
            .home
            .path()
            .join(".codex/cc-switch-model-catalog.json"),
    )
    .unwrap();
    assert!(catalog.contains("group/fixture-model"), "{catalog}");

    fixture.command(&["proxy", "mode", "route"]).unwrap();
    assert_ne!(fixture.mode()["stack"]["enabled"], true);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
    fixture.command(&["proxy", "mode", "direct"]).unwrap();
    assert_eq!(fixture.mode()["mode"], "direct");
    assert!(fs::read_to_string(&live_path)
        .unwrap()
        .contains("https://alpha.invalid/v1"));
    assert_eq!(fixture.mode()["stack"]["members"], json!(["alpha", "beta"]));

    fixture.command(&["proxy", "mode", "aggregation"]).unwrap();
    assert_eq!(fixture.mode()["proxy_route"], "beta");
    fixture.command(&["proxy", "disable"]).unwrap();
    assert!(!config_dir.join("cli-proxy.pid").exists());
    assert_ne!(fixture.mode()["attached"], true);
    assert_eq!(fixture.mode()["stack"]["enabled"], true);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
}

#[test]
fn deleted_previous_route_falls_back_but_explicit_missing_route_is_rejected() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    for mode in ["route", "aggregation"] {
        let fixture = Fixture::new();
        fixture.command(&["proxy", "mode", mode, "beta"]).unwrap();
        fixture.command(&["proxy", "mode", "direct"]).unwrap();
        let state = AppState::new(fixture.db.clone());
        ProviderService::delete(&state, AppType::Codex, "beta").unwrap();
        assert_eq!(fixture.mode()["proxy_route"], "beta");
        let before = fixture.mode();
        let live_path = fixture.home.path().join(".codex/config.toml");
        let live_before = fs::read(&live_path).unwrap();
        assert!(fixture.command(&["proxy", "mode", mode, "beta"]).is_err());
        assert_eq!(fixture.mode(), before);
        assert_eq!(fs::read(&live_path).unwrap(), live_before);

        fixture.command(&["proxy", "mode", mode]).unwrap();
        assert_eq!(fixture.mode()["proxy_route"], "alpha");
        assert_eq!(fixture.mode()["attached"], true);
        assert_eq!(
            fixture.mode()["stack"]["enabled"] == true,
            mode == "aggregation"
        );
    }
}

struct OtherHttpServer {
    port: u16,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl OtherHttpServer {
    fn start(response: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        let mut request = Vec::new();
                        let mut byte = [0];
                        while request.len() < 8192 && !request.ends_with(b"\r\n\r\n") {
                            if stream.read_exact(&mut byte).is_err() {
                                break;
                            }
                            request.push(byte[0]);
                        }
                        if request.ends_with(b"\r\n\r\n") {
                            let _ = stream.write_all(response.as_bytes());
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept failed: {error}"),
                }
            }
        });
        Self {
            port,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for OtherHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.worker.take().unwrap().join().unwrap();
    }
}

#[test]
fn unrelated_listeners_leave_mode_and_client_files_unchanged() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let body = r#"{"status":"healthy"}"#;
    let http = OtherHttpServer::start(format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
    ));
    let mode_before = fixture.mode();
    let live_path = fixture.home.path().join(".codex/config.toml");
    let auth_path = fixture.home.path().join(".codex/auth.json");
    let catalog_path = fixture
        .home
        .path()
        .join(".codex/cc-switch-model-catalog.json");
    let live_before = fs::read(&live_path).unwrap();
    let auth_before = fs::read(&auth_path).ok();
    let catalog_before = fs::read(&catalog_path).ok();
    for port in [silent.local_addr().unwrap().port(), http.port] {
        fixture.port(port);
        for mode in ["route", "aggregation"] {
            let error = fixture.command(&["proxy", "mode", mode]).unwrap_err();
            assert!(error.contains("未通过 CC Switch 代理状态检查"), "{error}");
            assert_eq!(fixture.mode(), mode_before);
            assert_eq!(fs::read(&live_path).unwrap(), live_before);
            assert_eq!(fs::read(&auth_path).ok(), auth_before);
            assert!(!fixture
                .home
                .path()
                .join(".cc-switch/cli-proxy.pid")
                .exists());
            assert_eq!(fs::read(&catalog_path).ok(), catalog_before);
        }
    }
}

#[test]
fn desktop_owned_proxy_is_reused_but_redirects_to_it_are_rejected() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let state = AppState::new(fixture.db.clone());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let server = rt.block_on(state.proxy_service.start()).unwrap();
    assert!(rt.block_on(state.proxy_service.listener_ready()).unwrap());
    for mode in ["route", "aggregation"] {
        fixture.command(&["proxy", "mode", mode]).unwrap();
        assert_eq!(fixture.mode()["attached"], true);
        assert!(!fixture
            .home
            .path()
            .join(".cc-switch/cli-proxy.pid")
            .exists());
    }
    fixture.command(&["proxy", "mode", "direct"]).unwrap();
    let before = fixture.mode();
    let redirect = OtherHttpServer::start(format!(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{}/status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", server.port
    ));
    fixture.port(redirect.port);
    assert!(fixture
        .command(&["proxy", "mode", "route"])
        .unwrap_err()
        .contains("未通过 CC Switch 代理状态检查"));
    assert_eq!(fixture.mode(), before);
    rt.block_on(state.proxy_service.stop()).unwrap();
}

#[test]
fn readiness_supports_wildcard_ipv6_and_lan_listeners_without_outbound_proxy() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut addresses = vec!["0.0.0.0".to_owned(), "::1".to_owned(), "::".to_owned()];
    // UDP connect selects a local interface without sending a packet. Machines
    // without a LAN route still exercise wildcard and available IPv6 listeners.
    if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("192.0.2.1:9").is_ok() {
            let ip = socket.local_addr().unwrap().ip();
            if !ip.is_loopback() && !ip.is_unspecified() {
                addresses.push(ip.to_string());
            }
        }
    }
    for address in addresses {
        if TcpListener::bind((address.as_str(), 0)).is_err() {
            eprintln!("Skipping unavailable local address: {address}");
            continue;
        }
        let fixture = Fixture::new();
        cc_switch_core::block_on(async {
            let mut config = fixture.db.get_global_proxy_config().await.unwrap();
            config.listen_address = address.clone();
            fixture.db.update_global_proxy_config(config).await.unwrap();
        });
        fixture
            .db
            .set_global_proxy_url(Some("http://127.0.0.1:1"))
            .unwrap();
        fixture
            .command(&["proxy", "mode", "route"])
            .unwrap_or_else(|error| panic!("listener {address}: {error}"));
        assert_eq!(fixture.mode()["attached"], true);
        fixture
            .command(&["proxy", "mode", "aggregation"])
            .unwrap_or_else(|error| panic!("reused listener {address}: {error}"));
        fixture.command(&["proxy", "disable"]).unwrap();
    }
}
