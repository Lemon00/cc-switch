use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::report_text::ReportText;
use crate::database::Database;
use crate::live::engine::{read_current, sha256_hex, DeviceStore};
use crate::mode::state::{AppLiveState, LiveState};
use crate::{AppState, AppType};

pub const REPORT_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Warning,
    Error,
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticCheck {
    pub code: String,
    pub stage: String,
    pub status: CheckStatus,
    pub summary: ReportText,
    pub evidence: Vec<ReportText>,
    pub actions: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub schema_version: u32,
    pub app: AppType,
    pub generated_at: String,
    pub revision: String,
    pub read_only: bool,
    pub config_paths: Vec<String>,
    pub checks: Vec<DiagnosticCheck>,
}

impl DiagnosticReport {
    pub fn has_errors(&self) -> bool {
        self.checks
            .iter()
            .any(|check| check.status == CheckStatus::Error)
    }

    pub fn redacted(&self) -> Self {
        let mut report = self.clone();
        report.config_paths = self
            .config_paths
            .iter()
            .enumerate()
            .map(|(index, _)| format!("<client-config-{}>", index + 1))
            .collect();
        for check in &mut report.checks {
            check.evidence.clear();
            check.summary = check.summary.redacted();
        }
        report
    }

    fn add(
        &mut self,
        code: &str,
        stage: &str,
        status: CheckStatus,
        summary: &str,
        evidence: Vec<ReportText>,
        actions: &[&str],
    ) {
        self.checks.push(DiagnosticCheck {
            code: code.into(),
            stage: stage.into(),
            status,
            summary: ReportText::message(format!("diagnostic.{code}"), summary),
            evidence,
            actions: actions.iter().map(|action| (*action).into()).collect(),
        });
    }
}

pub fn client_paths(app: &AppType) -> Result<Vec<PathBuf>, String> {
    Ok(match app {
        AppType::Claude => vec![crate::config::get_claude_settings_path()],
        AppType::Codex => vec![
            crate::codex_config::get_codex_config_path(),
            crate::codex_config::get_codex_auth_path(),
            crate::codex_config::get_codex_model_catalog_path(),
        ],
        AppType::OpenCode => vec![crate::opencode_config::get_opencode_config_path()
            .map_err(|_| "无法确定 OpenCode 配置路径")?],
        AppType::Dsh => {
            let mut paths = crate::dsh_config::target_paths();
            paths.push(crate::dsh_config::credentials_path());
            paths
        }
        AppType::Agy => vec![
            crate::agy_config::settings_path(),
            crate::agy_config::gateway_config_path(),
        ],
    })
}

pub fn read_live_state() -> Result<LiveState, String> {
    match read_current(&DeviceStore::for_device().state_path()).map_err(|_| "无法读取设备状态")?
    {
        None => Ok(LiveState::default()),
        Some(bytes) => {
            let state: LiveState = serde_json::from_slice(&bytes).map_err(|_| {
                "设备状态文件损坏，请保留该文件并检查设备配置目录；数据库备份不包含设备状态"
            })?;
            if state.version != crate::mode::state::STATE_VERSION {
                return Err("设备状态版本不兼容，请更新 CC Switch".into());
            }
            Ok(state)
        }
    }
}

pub(super) fn refresh_settings() -> Result<(), String> {
    crate::settings::refresh_settings_read_only()
        .map_err(|_| "本机设置无法读取或解析，请先检查 settings.json".into())
}

pub fn current_provider_id(
    db: &Database,
    app: &AppType,
    live: &AppLiveState,
) -> Result<Option<String>, String> {
    if live.mode_state().is_proxy() {
        return Ok(live.proxy_route.clone());
    }
    if let Some(provider) = crate::mode::current::local_direct_pointer(app) {
        return Ok(Some(provider));
    }
    crate::mode::current::stored_direct_pointer(db, app).map_err(|_| "无法读取当前供应商".into())
}

fn client_executable(app: &AppType) -> Option<PathBuf> {
    let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect())
        .unwrap_or_default();
    let home = crate::config::get_home_dir();
    directories.extend([
        home.join(".local/bin"),
        home.join(".cargo/bin"),
        home.join("AppData/Roaming/npm"),
    ]);
    for directory in directories {
        for extension in if cfg!(windows) {
            &[".exe", ".cmd", ".bat", ""][..]
        } else {
            &[""][..]
        } {
            let path = directory.join(format!("{}{extension}", app.as_str()));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn parse_config(app: &AppType, path: &Path, bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("toml") => text.parse::<toml_edit::DocumentMut>().is_ok(),
        Some("yml" | "yaml") => {
            if path
                .file_name()
                .is_some_and(|name| name == "cordis.patch.yml")
            {
                crate::dsh_config::entries(text).is_ok()
            } else {
                serde_yaml::from_str::<serde_yaml::Value>(text)
                    .is_ok_and(|value| value.is_mapping())
            }
        }
        _ if app == &AppType::OpenCode => crate::jsonc_document::JsoncDocument::parse(text).is_ok(),
        _ => serde_json::from_str::<Value>(text).is_ok_and(|value| value.is_object()),
    }
}

pub fn inspect(state: Option<&AppState>, app: &AppType) -> DiagnosticReport {
    let mut report = DiagnosticReport {
        schema_version: REPORT_VERSION,
        app: app.clone(),
        generated_at: chrono::Utc::now().to_rfc3339(),
        revision: String::new(),
        read_only: true,
        config_paths: Vec::new(),
        checks: Vec::new(),
    };
    let _dataset = match crate::dataset::read() {
        Ok(lease) => lease,
        Err(_) => {
            report.add(
                "snapshot.busy",
                "configuration",
                CheckStatus::Unknown,
                "配置正在提交或恢复，请稍后重新检测",
                vec![],
                &["retry"],
            );
            return report;
        }
    };
    if let Err(message) = refresh_settings() {
        report.add(
            "settings.unreadable",
            "configuration",
            CheckStatus::Error,
            &message,
            vec![],
            &["open_config"],
        );
    }
    let before = state.and_then(|state| super::configuration_plan::state_revision(state, app).ok());
    if let Some(path) = client_executable(app) {
        report.add(
            "client.found",
            "client",
            CheckStatus::Ok,
            "已找到客户端启动入口",
            vec![path.display().to_string().into()],
            &[],
        );
    } else {
        report.add(
            "client.not_found",
            "client",
            CheckStatus::Warning,
            "当前 PATH 与常用安装目录中未找到客户端；可在应用管理中检查安装位置",
            vec![],
            &["manage_apps"],
        );
    }
    report.add(
        "client.version_unverified",
        "client",
        CheckStatus::Unknown,
        "本地只读诊断不执行客户端程序；版本可在应用管理中主动检测",
        vec![],
        &["manage_apps"],
    );
    let paths = match client_paths(app) {
        Ok(paths) => paths,
        Err(message) => {
            report.add(
                "config.path_invalid",
                "configuration",
                CheckStatus::Error,
                &message,
                vec![],
                &["open_config"],
            );
            Vec::new()
        }
    };
    let mut fingerprints = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        report.config_paths.push(path.display().to_string());
        let evidence = vec![path.display().to_string().into()];
        match read_current(path) {
            Ok(Some(bytes)) => {
                fingerprints.push(json!([path, sha256_hex(&bytes)]));
                if parse_config(app, path, &bytes) {
                    report.add(
                        "config.readable",
                        "configuration",
                        CheckStatus::Ok,
                        "配置文件可读取且语法有效",
                        evidence,
                        &[],
                    );
                } else {
                    report.add(
                        "config.invalid",
                        "configuration",
                        CheckStatus::Error,
                        "配置文件无法解析；请先修复语法或从备份恢复",
                        evidence,
                        &["open_config", "restore_backup"],
                    );
                }
            }
            Ok(None) => {
                fingerprints.push(json!([path, null]));
                let parent_invalid = path
                    .ancestors()
                    .skip(1)
                    .find(|parent| parent.exists())
                    .is_some_and(|parent| !parent.is_dir());
                let required = index == 0 || app == &AppType::Dsh;
                report.add(
                    if parent_invalid {
                        "config.path_blocked"
                    } else {
                        "config.missing"
                    },
                    "configuration",
                    if parent_invalid {
                        CheckStatus::Error
                    } else if required {
                        CheckStatus::Warning
                    } else {
                        CheckStatus::Unknown
                    },
                    if parent_invalid {
                        "配置目录被普通文件占用"
                    } else {
                        "配置文件尚不存在；首次使用可添加并应用供应商"
                    },
                    evidence,
                    &["open_config", "choose_provider"],
                );
            }
            Err(_) => report.add(
                "config.unreadable",
                "configuration",
                CheckStatus::Error,
                "配置文件无法读取，请检查路径及权限",
                evidence,
                &["open_config"],
            ),
        }
    }
    let variables: &[&str] = match app {
        AppType::Claude => &[
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
        ],
        AppType::Codex => &[
            "CODEX_HOME",
            "OPENAI_BASE_URL",
            "OPENAI_API_KEY",
            "CODEX_SQLITE_HOME",
        ],
        AppType::OpenCode => &[
            "OPENCODE_CONFIG",
            "OPENCODE_CONFIG_DIR",
            "OPENCODE_CONFIG_CONTENT",
        ],
        AppType::Dsh => &["DSH_HOME"],
        AppType::Agy => &["GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL"],
    };
    let overrides: Vec<_> = variables
        .iter()
        .filter(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
        .map(|name| ReportText::from(*name))
        .collect();
    if !overrides.is_empty() {
        report.add(
            "config.environment_override",
            "configuration",
            CheckStatus::Warning,
            "当前宿主存在可能影响客户端的环境变量；终端与桌面继承的环境可能不同",
            overrides,
            &["review_environment"],
        );
    }
    let live = match read_live_state() {
        Ok(live) => {
            fingerprints.push(json!(live));
            live.apps.get(app.as_str()).cloned().unwrap_or_default()
        }
        Err(message) => {
            report.add(
                "state.invalid",
                "routing",
                CheckStatus::Error,
                &message,
                vec![],
                &["open_config"],
            );
            AppLiveState::default()
        }
    };
    if live.pending.is_some() {
        report.add(
            "operation.pending",
            "routing",
            CheckStatus::Error,
            "上一次配置操作尚未完成；恢复会补完已开始发布的操作并保留外部修改",
            vec![],
            &["recover_operation"],
        );
    }
    if let Some(state) = state {
        inspect_provider(&mut report, state, app, &live, &mut fingerprints);
        if app.supports_local_proxy() {
            inspect_routing(&mut report, state, &live);
            let points_to_proxy = state.proxy_service.live_has_proxy_placeholder(app);
            if points_to_proxy != (live.mode_state().is_proxy() && live.attached) {
                report.add("config.mode_mismatch", "configuration", CheckStatus::Error, "客户端路由字段与保存的接入状态不一致，可能被外部程序改写；请预览后重新应用模式", vec![], &["apply_mode", "preview_direct"]);
            }
        }
    } else {
        report.add(
            "database.unavailable",
            "provider",
            CheckStatus::Error,
            "供应商数据库不存在或无法只读打开；可先添加供应商，或从数据库备份恢复",
            vec![],
            &["choose_provider", "restore_backup"],
        );
    }
    if app == &AppType::Agy {
        match crate::agy_config::validate_gateway_launch(false) {
            Ok(()) => {}
            Err(error) => report.add(
                "agy.admin_gateway",
                "configuration",
                CheckStatus::Warning,
                "系统级 Antigravity 网关配置需要检查",
                vec![ReportText::message(
                    "evidence.agy_admin_gateway",
                    error.to_string(),
                )],
                &["open_config"],
            ),
        }
    }
    if app == &AppType::Codex && live.attached {
        let revision = super::provider::codex_client_catalog::revision();
        report.add("catalog.reload_unverified", "model", CheckStatus::Warning, "正在运行的 Codex 是否已重读目录尚未验证；TUI 托管守护进程需重启，桌面/插件需彻底退出后重开", vec![ReportText::message("evidence.catalog_revision", format!("目录与登录代次：{revision}")).param("revision", revision)], &["restart_client"]);
    }
    report.add(
        "network.not_checked",
        "provider",
        CheckStatus::Unknown,
        "本次为本地只读检查；鉴权、模型存在性和协议兼容需主动执行供应商测试",
        vec![],
        &["test_provider"],
    );
    let after = state.and_then(|state| super::configuration_plan::state_revision(state, app).ok());
    if before != after {
        report.add(
            "snapshot.changed",
            "configuration",
            CheckStatus::Warning,
            "检查期间配置发生变化，结果可能来自不同版本，请重新检测",
            vec![],
            &["retry"],
        );
    }
    report.revision =
        after.unwrap_or_else(|| sha256_hex(&serde_json::to_vec(&fingerprints).unwrap_or_default()));
    report
        .checks
        .sort_by_key(|check| match check.stage.as_str() {
            "client" => 0,
            "configuration" => 1,
            "routing" => 2,
            "provider" => 3,
            _ => 4,
        });
    report
}

fn inspect_provider(
    report: &mut DiagnosticReport,
    state: &AppState,
    app: &AppType,
    live: &AppLiveState,
    fingerprints: &mut Vec<Value>,
) {
    let result = (|| {
        let providers = state
            .db
            .get_all_providers(app)
            .map_err(|_| "供应商数据无法读取")?;
        fingerprints.push(json!(providers));
        let current = current_provider_id(&state.db, app, live)?;
        fingerprints.push(json!(current));
        if providers.is_empty() {
            report.add(
                "provider.missing",
                "provider",
                CheckStatus::Warning,
                "尚未添加供应商：添加后预览配置，再应用到客户端",
                vec![],
                &["choose_provider"],
            );
        } else if app != &AppType::Agy && !app.is_additive_mode() && current.is_none() {
            report.add(
                "provider.not_selected",
                "provider",
                CheckStatus::Warning,
                "已有供应商但尚未应用",
                vec![],
                &["choose_provider"],
            );
        } else if current
            .as_ref()
            .is_some_and(|id| !providers.contains_key(id))
        {
            report.add(
                "provider.reference_missing",
                "provider",
                CheckStatus::Error,
                "当前模式引用的供应商已不存在",
                vec![],
                &["choose_provider", "preview_direct"],
            );
        } else {
            report.add(
                "provider.configured",
                "provider",
                CheckStatus::Ok,
                "供应商配置可读取",
                vec![ReportText::message(
                    "evidence.provider_count",
                    format!("供应商数量：{}", providers.len()),
                )
                .param("count", providers.len())],
                &[],
            );
        }
        Ok::<(), String>(())
    })();
    if let Err(message) = result {
        report.add(
            "provider.unreadable",
            "provider",
            CheckStatus::Error,
            &message,
            vec![],
            &["restore_backup"],
        );
    }
}

fn inspect_routing(report: &mut DiagnosticReport, state: &AppState, live: &AppLiveState) {
    let Ok(config) = crate::block_on(state.db.get_global_proxy_config()) else {
        report.add(
            "route.config_invalid",
            "routing",
            CheckStatus::Error,
            "无法读取本地路由设置",
            vec![],
            &["review_routing"],
        );
        return;
    };
    let mode = if live.mode_state().is_proxy() {
        if live.stack.enabled {
            "聚合"
        } else {
            "路由"
        }
    } else {
        "直连"
    };
    report.add(
        "route.mode",
        "routing",
        CheckStatus::Ok,
        &format!("当前模式：{mode}"),
        vec![ReportText::message(
            if live.attached {
                "evidence.attached"
            } else {
                "evidence.detached"
            },
            format!("客户端已接入：{}", live.attached),
        )],
        &[],
    );
    let mode_key = if live.mode_state().is_proxy() {
        if live.stack.enabled {
            "aggregation"
        } else {
            "route"
        }
    } else {
        "direct"
    };
    report.checks.last_mut().unwrap().summary = ReportText::message(
        format!("diagnostic.route.mode.{mode_key}"),
        format!("当前模式：{mode}"),
    );
    let address = config.listen_address.trim().trim_matches(['[', ']']);
    let address = if address.eq_ignore_ascii_case("localhost") {
        "127.0.0.1"
    } else {
        address
    };
    let Ok(ip) = address.parse::<IpAddr>() else {
        report.add(
            "route.address_invalid",
            "routing",
            CheckStatus::Error,
            "监听地址不是有效 IP 地址",
            vec![],
            &["review_routing"],
        );
        return;
    };
    if !ip.is_loopback() && !ip.is_unspecified() {
        report.add(
            "route.listener_unverified",
            "routing",
            CheckStatus::Unknown,
            "监听地址不是本机回环地址；请通过路由状态页确认服务",
            vec![],
            &["review_routing"],
        );
        return;
    }
    let ready = crate::block_on(state.proxy_service.listener_ready()).unwrap_or(false);
    if ready {
        report.add(
            "route.ready",
            "routing",
            CheckStatus::Ok,
            "已验证 CC Switch 本地路由服务",
            vec![
                ReportText::message("evidence.port", format!("端口：{}", config.listen_port))
                    .param("port", config.listen_port),
            ],
            &[],
        );
    } else {
        match TcpListener::bind(SocketAddr::new(ip, config.listen_port)) {
            Ok(listener) => {
                drop(listener);
                if live.mode_state().is_proxy() {
                    report.add(
                        "route.stopped",
                        "routing",
                        CheckStatus::Error,
                        "当前模式需要本地路由，但服务未运行",
                        vec![],
                        &["start_proxy", "preview_direct"],
                    );
                }
            }
            Err(error) => report.add(
                if error.kind() == std::io::ErrorKind::AddrInUse {
                    "route.port_occupied"
                } else {
                    "route.bind_failed"
                },
                "routing",
                CheckStatus::Error,
                "监听端口不可用，且未验证为 CC Switch 服务",
                vec![
                    ReportText::message("evidence.port", format!("端口：{}", config.listen_port))
                        .param("port", config.listen_port),
                ],
                &["review_routing", "preview_direct"],
            ),
        }
    }
    if live.mode_state().is_proxy() && !live.attached {
        report.add(
            "route.detached",
            "routing",
            CheckStatus::Warning,
            "已保存路由模式，但客户端配置尚未接入",
            vec![],
            &["apply_mode"],
        );
    }
}
