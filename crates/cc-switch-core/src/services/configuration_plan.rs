use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::live::engine::{digest, read_current, sha256_hex, DeviceStore};
use crate::{AppState, AppType};

use super::diagnostics::{client_paths, read_live_state};
use super::report_text::ReportText;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TargetMode {
    Direct,
    Route,
    Aggregation,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ConfigurationAction {
    Mode {
        app: AppType,
        target: TargetMode,
        provider_id: Option<String>,
    },
    Provider {
        app: AppType,
        provider_id: String,
    },
    Recover {
        app: AppType,
    },
}

impl ConfigurationAction {
    pub fn app(&self) -> &AppType {
        match self {
            Self::Mode { app, .. } | Self::Provider { app, .. } | Self::Recover { app } => app,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigurationPlan {
    pub schema_version: u32,
    pub revision: String,
    pub action: ConfigurationAction,
    pub files: Vec<String>,
    pub fields: Vec<ReportText>,
    pub effects: Vec<ReportText>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationStep {
    pub resource: String,
    pub status: String,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationReport {
    pub schema_version: u32,
    pub status: String,
    pub steps: Vec<OperationStep>,
    pub safety_backup: Option<String>,
    pub recovery_available: bool,
}

impl OperationReport {
    pub fn new() -> Self {
        Self {
            schema_version: 1,
            status: "succeeded".into(),
            steps: Vec::new(),
            safety_backup: None,
            recovery_available: false,
        }
    }

    pub fn failed(resource: &str, status: &str, detail: &str) -> Self {
        let mut report = Self::new();
        report.status = status.into();
        report.step(resource, status, Some(detail));
        report
    }

    pub fn step(&mut self, resource: &str, status: &str, detail: Option<&str>) {
        self.steps.push(OperationStep {
            resource: resource.into(),
            status: status.into(),
            detail: detail.map(crate::diagnostic_text),
        });
    }

    pub fn succeeded(&self) -> bool {
        self.status == "succeeded"
    }
}

impl Default for OperationReport {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) fn file_revision(app: &AppType) -> Result<String, String> {
    let mut files = client_paths(app)?;
    let store = DeviceStore::for_device();
    files.extend([
        store.state_path(),
        crate::config::get_app_config_dir().join("settings.json"),
    ]);
    if app == &AppType::Codex {
        files.push(store.file("codex-login-stash.json"));
    }
    if app == &AppType::Dsh {
        files.extend([
            crate::dsh_config::home_patch_path(),
            crate::dsh_config::data_dir().join(".cc-switch-aggregation-restore.json"),
        ]);
    }
    if let Ok(live) = read_live_state() {
        if let Some(pending) = live
            .apps
            .get(app.as_str())
            .and_then(|entry| entry.pending.as_ref())
        {
            for file in &pending.files {
                files.push(file.path.clone());
                files.extend(file.staged.iter().cloned());
            }
        }
    }
    files.sort();
    files.dedup();
    let mut fingerprints = Vec::new();
    for path in files {
        let bytes = read_current(&path).map_err(|_| "无法读取预览涉及的文件，请检查路径及权限")?;
        fingerprints.push(json!([path, digest(bytes.as_deref())]));
    }
    Ok(sha256_hex(
        &serde_json::to_vec(&fingerprints).map_err(|error| error.to_string())?,
    ))
}

pub fn state_revision(state: &AppState, app: &AppType) -> Result<String, String> {
    let files = file_revision(app)?;
    let providers = state
        .db
        .get_all_providers(app)
        .map_err(|_| "无法读取供应商配置")?;
    let current = crate::mode::current::stored_direct_pointer(&state.db, app)
        .map_err(|_| "无法读取当前供应商")?;
    let proxy =
        crate::block_on(state.db.get_global_proxy_config()).map_err(|_| "无法读取代理设置")?;
    let snippet = state
        .db
        .get_config_snippet(app.as_str())
        .map_err(|_| "无法读取通用配置")?;
    let app_proxy = if app.supports_local_proxy() {
        Some(
            crate::block_on(state.db.get_proxy_config_for_app(app))
                .map_err(|_| "无法读取应用代理设置")?,
        )
    } else {
        None
    };
    let snapshot = json!({"files": files, "providers": providers, "current": current, "proxy": proxy, "appProxy": app_proxy, "snippet": snippet, "settings": crate::settings::get_settings()});
    Ok(sha256_hex(
        &serde_json::to_vec(&snapshot).map_err(|error| error.to_string())?,
    ))
}

fn action_revision(state: &AppState, action: &ConfigurationAction) -> Result<String, String> {
    Ok(sha256_hex(
        &serde_json::to_vec(&json!([1, action, state_revision(state, action.app())?]))
            .map_err(|error| error.to_string())?,
    ))
}

pub fn preview(
    state: &AppState,
    mut action: ConfigurationAction,
) -> Result<ConfigurationPlan, String> {
    let _dataset = crate::dataset::read().map_err(|error| error.to_string())?;
    super::diagnostics::refresh_settings()?;
    let live = read_live_state()?;
    if let ConfigurationAction::Mode {
        app,
        target,
        provider_id,
    } = &mut action
    {
        if target != &TargetMode::Direct && provider_id.is_none() {
            let entry = live.apps.get(app.as_str()).cloned().unwrap_or_default();
            *provider_id = entry
                .proxy_route
                .clone()
                .or(super::diagnostics::current_provider_id(
                    &state.db, app, &entry,
                )?);
            if provider_id.is_none() {
                return Err("没有可用的路由供应商，请先选择供应商".into());
            }
        }
        if target == &TargetMode::Direct && provider_id.is_some() {
            return Err("切回直连与应用另一供应商需分别预览".into());
        }
    }
    let app = action.app();
    let revision = action_revision(state, &action)?;
    let pending = live
        .apps
        .get(app.as_str())
        .and_then(|entry| entry.pending.as_ref());
    if pending.is_some() && !matches!(action, ConfigurationAction::Recover { .. }) {
        return Err("上一次配置操作尚未完成；请先在诊断中查看并恢复操作".into());
    }
    let provider_id = match &action {
        ConfigurationAction::Mode {
            target,
            provider_id,
            ..
        } => {
            if !app.supports_local_proxy() {
                return Err("此客户端不支持本地路由模式".into());
            }
            if target == &TargetMode::Direct {
                None
            } else {
                provider_id.as_deref()
            }
        }
        ConfigurationAction::Provider { provider_id, .. } => Some(provider_id.as_str()),
        ConfigurationAction::Recover { .. } => {
            if pending.is_none() {
                return Err("没有待恢复的配置操作".into());
            }
            None
        }
    };
    if let Some(provider_id) = provider_id {
        let provider = state
            .db
            .get_provider_by_id(provider_id, app)
            .map_err(|_| "无法读取目标供应商")?
            .ok_or("目标供应商不存在")?;
        if app == &AppType::OpenCode
            && matches!(provider.category.as_deref(), Some("omo" | "omo-slim"))
        {
            return Err("OMO 配置包含独立插件与 Agent 文件，本阶段预览仅支持普通供应商；请使用现有 OMO 管理入口".into());
        }
        if matches!(
            &action,
            ConfigurationAction::Mode {
                target: TargetMode::Route | TargetMode::Aggregation,
                ..
            }
        ) {
            crate::mode::controller::reject_unsupported_official(app, &provider)?;
        }
    }
    let mut files: Vec<String> = client_paths(app)?
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    files.push(DeviceStore::for_device().state_path().display().to_string());
    files.push(
        crate::config::get_app_config_dir()
            .join("settings.json")
            .display()
            .to_string(),
    );
    if app == &AppType::Dsh {
        files.push(
            crate::dsh_config::data_dir()
                .join(".cc-switch-aggregation-restore.json")
                .display()
                .to_string(),
        );
    }
    if app == &AppType::Codex {
        files.push(
            DeviceStore::for_device()
                .file("codex-login-stash.json")
                .display()
                .to_string(),
        );
    }
    if let Some(pending) = pending {
        files.extend(
            pending
                .files
                .iter()
                .map(|file| file.path.display().to_string()),
        );
    }
    files.sort();
    files.dedup();
    let fields = match app {
        AppType::Claude => vec![
            ("claude_env", "env.ANTHROPIC_*"),
            ("claude_protocol", "env.供应商协议与兼容字段"),
            ("claude_model", "model / modelPicker"),
        ],
        AppType::Codex => vec![
            ("codex_provider", "model_provider / model_providers.custom"),
            ("codex_model", "model / review_model"),
            ("codex_auth", "auth.json 中的供应商鉴权字段"),
            ("codex_catalog", "模型目录"),
        ],
        AppType::Dsh => vec![
            ("dsh_provider", "各受管理 profile 的供应商节点"),
            ("dsh_models", "模型列表与默认模型"),
        ],
        AppType::OpenCode => vec![("opencode_provider", "provider 中的目标供应商条目")],
        AppType::Agy => vec![
            (
                "agy_gateway",
                "gateway（地址、协议、鉴权与请求头）和 caCertPath",
            ),
            ("agy_models", "models（模型列表、默认模型与思考档位）"),
        ],
    }
    .into_iter()
    .map(|(key, text)| ReportText::message(format!("field.{key}"), text))
    .collect();
    let mut effects = vec![
        ReportText::message(
            "effect.owned_fields",
            "列出本操作可能影响的文件和字段范围；按现有字段所有权更新，无变化的字段不重复写入",
        ),
        ReportText::message(
            "effect.revision",
            "提交时校验预览版本；外部修改后需要重新预览",
        ),
        ReportText::message(
            "effect.file_backup",
            "客户端文件首次写入前保留原始字节备份；跨文件写入失败可从操作记录恢复",
        ),
    ];
    match &action {
        ConfigurationAction::Mode {
            target: TargetMode::Direct,
            ..
        } => effects.push(ReportText::message(
            "effect.direct",
            "恢复已保存的直连供应商；保留路由与聚合成员设置",
        )),
        ConfigurationAction::Mode { .. } => effects.push(ReportText::message(
            "effect.attach",
            "启动或连接本地路由服务，并更新客户端配置",
        )),
        ConfigurationAction::Provider { .. } => {
            let entry = live.apps.get(app.as_str()).cloned().unwrap_or_default();
            effects.push(if entry.mode_state().is_proxy() && !entry.attached {
                ReportText::message("effect.remember", "仅记住目标供应商；客户端尚未接入，现有客户端配置保持不变。需另行预览并应用路由或聚合模式后生效")
            } else {
                ReportText::message("effect.provider", "应用目标供应商；路由模式下更新路由目标")
            })
        }
        ConfigurationAction::Recover { .. } => effects.push(ReportText::message(
            "effect.recover",
            "已发布的操作继续完成；尚未发布的操作丢弃；外部改写的文件保留现场",
        )),
    }
    let detached_provider = matches!(&action, ConfigurationAction::Provider { .. })
        && live
            .apps
            .get(app.as_str())
            .is_some_and(|entry| entry.mode_state().is_proxy() && !entry.attached);
    if app == &AppType::Codex && !detached_provider {
        effects.push(ReportText::message(
            "effect.restart_codex",
            "完成后重启 Codex 托管守护进程；桌面与编辑器插件需彻底退出后重开",
        ));
    }
    if action_revision(state, &action)? != revision {
        return Err("读取预览期间配置发生变化，请重试".into());
    }
    Ok(ConfigurationPlan {
        schema_version: 1,
        revision,
        action,
        files,
        fields,
        effects,
    })
}

pub async fn apply(
    state: &AppState,
    plan: &ConfigurationPlan,
    external_proxy: bool,
) -> OperationReport {
    let permit = match crate::dataset::restore_permit() {
        Ok(guard) => guard,
        Err(error) => {
            return OperationReport::failed("configuration", "conflict", &error.to_string())
        }
    };
    crate::dataset::in_restore(&permit, apply_exclusive(state, plan, external_proxy)).await
}

async fn apply_exclusive(
    state: &AppState,
    plan: &ConfigurationPlan,
    external_proxy: bool,
) -> OperationReport {
    if plan.schema_version != 1
        || action_revision(state, &plan.action).as_deref() != Ok(plan.revision.as_str())
    {
        return OperationReport::failed(
            "configuration",
            "conflict",
            "配置已在预览后变化或无法重读，请重新预览；本次未提交",
        );
    }
    let fresh = match preview(state, plan.action.clone()) {
        Ok(fresh) if plan.schema_version == 1 && fresh.revision == plan.revision => fresh,
        Ok(_) => {
            return OperationReport::failed(
                "configuration",
                "conflict",
                "配置已在预览后变化，请重新预览；本次未提交",
            )
        }
        Err(error) => return OperationReport::failed("configuration", "failed", &error),
    };
    let mut report = OperationReport::new();
    let mut remembered = false;
    let before: Vec<_> = fresh
        .files
        .iter()
        .map(|path| {
            (
                path,
                read_current(std::path::Path::new(path)).ok().flatten(),
            )
        })
        .collect();
    let result = match &fresh.action {
        ConfigurationAction::Mode {
            app,
            target: TargetMode::Direct,
            ..
        } => crate::mode::controller::exit(state, app).await,
        ConfigurationAction::Mode {
            app,
            target,
            provider_id,
        } => {
            if external_proxy {
                if !state.proxy_service.listener_ready().await.unwrap_or(false) {
                    return OperationReport::failed(
                        "proxy",
                        "failed",
                        "本地路由未运行；先执行 proxy enable，再重新预览",
                    );
                }
                crate::mode::controller::enter_files_with_route(
                    state,
                    app,
                    target == &TargetMode::Aggregation,
                    provider_id.as_deref(),
                )
                .await
            } else {
                crate::mode::controller::enter_with_route(
                    state,
                    app,
                    target == &TargetMode::Aggregation,
                    provider_id.as_deref(),
                )
                .await
            }
        }
        ConfigurationAction::Provider { app, provider_id } => {
            crate::ProviderService::switch(state, app.clone(), provider_id)
                .map(|result| {
                    if result.route.is_some_and(|route| {
                        route.kind == crate::mode::controller::RouteSwitchKind::Remembered
                    }) {
                        remembered = true;
                        report.status = "deferred".into();
                        report.step("provider", "remembered", None);
                    }
                    for warning in result.warnings {
                        report.status = "partial".into();
                        report.step("provider", "warning", Some(&warning));
                    }
                })
                .map_err(|error| error.to_string())
        }
        ConfigurationAction::Recover { app } => {
            crate::mode::operation::settle(&state.db, app.as_str())
                .map(|outcome| {
                    use crate::mode::operation::RecoveryOutcome;
                    match outcome {
                        Some(
                            RecoveryOutcome::RolledForwardExcept { paths }
                            | RecoveryOutcome::Abandoned { paths },
                        ) => {
                            report.status = "partial".into();
                            for path in paths {
                                report.step(
                                    &path.display().to_string(),
                                    "preserved",
                                    Some(
                                        "外部改写或暂存不可用，文件保持原样；请检查后重新预览配置",
                                    ),
                                );
                            }
                        }
                        Some(RecoveryOutcome::Discarded) => report.step(
                            "operation",
                            "discarded",
                            Some("操作尚未开始发布，已丢弃未提交的变更"),
                        ),
                        Some(RecoveryOutcome::RolledForward) => {
                            report.step("operation", "recovered", None)
                        }
                        None => {}
                    }
                })
                .map_err(|error| error.to_string())
        }
    };
    match result {
        Ok(()) => report.step(
            "configuration",
            if remembered {
                "remembered"
            } else {
                "completed"
            },
            None,
        ),
        Err(error) => {
            report.recovery_available = read_live_state()
                .ok()
                .and_then(|live| live.apps.get(fresh.action.app().as_str()).cloned())
                .is_some_and(|entry| entry.pending.is_some());
            report.status = if report.recovery_available {
                "recovery_required"
            } else {
                "failed"
            }
            .into();
            report.step("configuration", "failed", Some(&error));
        }
    }
    for (path, previous) in before {
        let status = match read_current(std::path::Path::new(path)) {
            Ok(current) if current == previous => "unchanged",
            Ok(_) => "changed",
            Err(_) => "unreadable",
        };
        report.step(path, status, None);
    }
    if report.succeeded() || report.status == "deferred" {
        let verified = read_live_state().is_ok_and(|live| {
            let entry = live
                .apps
                .get(fresh.action.app().as_str())
                .cloned()
                .unwrap_or_default();
            if entry.pending.is_some() {
                return false;
            }
            match &fresh.action {
                ConfigurationAction::Mode {
                    target: TargetMode::Direct,
                    ..
                } => !entry.mode_state().is_proxy(),
                ConfigurationAction::Mode {
                    target,
                    provider_id,
                    ..
                } => {
                    entry.mode_state().is_proxy()
                        && entry.attached
                        && entry.stack.enabled == (target == &TargetMode::Aggregation)
                        && entry.proxy_route == *provider_id
                }
                ConfigurationAction::Provider { app, provider_id } if !app.is_additive_mode() => {
                    let attachment_matches = if remembered {
                        entry.mode_state().is_proxy() && !entry.attached
                    } else {
                        !entry.mode_state().is_proxy() || entry.attached
                    };
                    attachment_matches
                        && super::diagnostics::current_provider_id(&state.db, app, &entry)
                            .ok()
                            .flatten()
                            .as_deref()
                            == Some(provider_id)
                }
                _ => true,
            }
        });
        if verified {
            report.step(
                "verification",
                if remembered {
                    "remembered"
                } else {
                    "completed"
                },
                None,
            );
        } else {
            report.status = "partial".into();
            report.step(
                "verification",
                "failed",
                Some("提交后状态与目标不一致，请重新诊断"),
            );
        }
    }
    report
}
