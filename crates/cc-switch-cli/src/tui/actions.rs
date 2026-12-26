use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use cc_switch_core::app_config::{InstalledSkill, McpServer};
use cc_switch_core::prompt::{Prompt, PromptWriteExpectation};
use cc_switch_core::provider::Provider;
use cc_switch_core::services::{
    DiscoverableSkill, McpService, PromptService, SkillRepo, SkillService,
};
use cc_switch_core::{AppState, AppType, ProviderService};

use super::data::{Data, Page, UsageRange};
use super::form::{Form, Kind};
use super::provider::ProviderDraft;

#[derive(Clone)]
pub(super) enum Action {
    Refresh,
    UsageGroups {
        range: UsageRange,
        models: bool,
    },
    SyncUsage,
    SaveProvider(ProviderDraft),
    SaveForm(Form),
    DeleteProvider(Provider),
    ImportProvider,
    Cli(Vec<String>),
    DeleteMcp(McpServer),
    ToggleMcp(McpServer),
    ImportMcp,
    DeletePrompt(Prompt),
    TogglePrompt(Prompt),
    ImportPrompt,
    ToggleSkill(InstalledSkill),
    DeleteSkill(InstalledSkill),
    ReadSkill(InstalledSkill),
    SyncSkills,
    Discover,
    InstallSkill(DiscoverableSkill),
    UpdateSkill(InstalledSkill),
    DeleteRepo(SkillRepo),
    Backup,
    Diagnose,
    PreviewRestore(String),
    Restore(cc_switch_core::services::recovery::RestorePlan),
    StackMember {
        provider: Provider,
        enabled: bool,
    },
    MoveStack {
        members: Vec<String>,
        provider_id: String,
        up: bool,
    },
    AdoptCatalog,
    CheckProvider(Provider),
    FetchModels(Provider),
    FailoverStatus,
    ModelProfiles(Provider),
    ToggleFailover,
    ToggleFailoverMember(Provider),
}

impl Action {
    pub fn saves_form(&self) -> bool {
        matches!(self, Self::SaveProvider(_) | Self::SaveForm(_))
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Refresh => "刷新数据",
            Self::UsageGroups { .. } => "汇总用量",
            Self::SyncUsage => "同步会话用量",
            Self::SaveProvider(_) | Self::SaveForm(_) => "保存配置",
            Self::DeleteProvider(_)
            | Self::DeleteMcp(_)
            | Self::DeletePrompt(_)
            | Self::DeleteSkill(_)
            | Self::DeleteRepo(_) => "删除",
            Self::ImportProvider | Self::ImportMcp | Self::ImportPrompt => "导入本机配置",
            Self::Cli(_) => "执行 CLI 操作",
            Self::ToggleMcp(_) | Self::TogglePrompt(_) | Self::ToggleSkill(_) => "更新启用状态",
            Self::ReadSkill(_) => "读取技能文档",
            Self::SyncSkills => "同步技能",
            Self::Discover => "从仓库发现技能",
            Self::InstallSkill(_) => "下载并安装技能",
            Self::UpdateSkill(_) => "更新技能",
            Self::Backup => "创建数据库备份",
            Self::Diagnose => "本地只读诊断",
            Self::PreviewRestore(_) => "预览备份恢复",
            Self::Restore(_) => "恢复备份",
            Self::StackMember { .. } | Self::MoveStack { .. } => "更新聚合成员",
            Self::AdoptCatalog => "更新聚合模型目录",
            Self::CheckProvider(_) => "测试供应商连通性",
            Self::FetchModels(_) => "获取供应商模型列表",
            Self::FailoverStatus => "查看故障转移队列和健康状态",
            Self::ModelProfiles(_) => "查看模型能力档案",
            Self::ToggleFailover => "切换故障转移开关",
            Self::ToggleFailoverMember(_) => "更新故障转移队列",
        }
    }
}

pub(super) struct Effect {
    pub message: String,
    pub discovered: Option<Vec<DiscoverableSkill>>,
    pub view: Option<(String, String)>,
    pub restore_plan: Option<cc_switch_core::services::recovery::RestorePlan>,
}

impl Effect {
    fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            discovered: None,
            view: None,
            restore_plan: None,
        }
    }
}

pub(super) struct Completed {
    pub synced: bool,
    pub refresh: bool,
    pub effect: Result<Effect, String>,
    pub data: Data,
    pub providers: Result<(Vec<Provider>, String), String>,
    pub saved: bool,
}

pub(super) fn load_providers(
    state: &AppState,
    app: &AppType,
) -> Result<(Vec<Provider>, String), String> {
    let mut providers: Vec<_> = ProviderService::list(state, app.clone())
        .map_err(|e| e.to_string())?
        .into_values()
        .collect();
    providers.sort_by(|a, b| {
        a.sort_index
            .unwrap_or(usize::MAX)
            .cmp(&b.sort_index.unwrap_or(usize::MAX))
            .then_with(|| a.name.cmp(&b.name))
    });
    let current = ProviderService::current(state, app.clone()).map_err(|e| e.to_string())?;
    Ok((providers, current))
}

pub(super) fn run(
    action: Action,
    state: Arc<AppState>,
    app: AppType,
    page: Page,
    log_page: u32,
    range: UsageRange,
) -> Completed {
    let saved = action.saves_form();
    let synced = matches!(action, Action::SyncUsage);
    let refresh = !matches!(
        &action,
        Action::Diagnose | Action::PreviewRestore(_) | Action::UsageGroups { .. }
    );
    let effect = execute(action, &state, &app);
    Completed {
        synced,
        refresh,
        effect,
        data: if refresh {
            Data::load_range(&state, &app, page, log_page, range)
        } else {
            Data::default()
        },
        providers: if refresh {
            load_providers(&state, &app)
        } else {
            Ok((Vec::new(), String::new()))
        },
        saved,
    }
}

fn same<T: serde::Serialize>(current: &Option<T>, expected: &T) -> Result<(), String> {
    if serde_json::to_value(current).unwrap() != serde_json::to_value(Some(expected)).unwrap() {
        return Err("此项目已被其他窗口修改或删除，请刷新后重试".into());
    }
    Ok(())
}

// The list hydrates custom endpoints from a separate table. A single-row
// read omits them, so use the list snapshot for actions opened from the list.
pub(super) fn check_list_snapshot(
    state: &AppState,
    app: &AppType,
    provider: &Provider,
) -> Result<(), String> {
    let providers = ProviderService::list(state, app.clone()).map_err(|error| error.to_string())?;
    let current = providers.get(&provider.id);
    if *app == AppType::OpenCode
        && current.is_some_and(|row| {
            !cc_switch_core::opencode_config::same_provider_settings(
                &provider.id,
                &row.settings_config,
                &provider.settings_config,
            )
        })
    {
        return Err("此项目已被其他窗口修改或删除，请刷新后重试".into());
    }
    same(&current.cloned(), provider)
}

pub(super) fn execute(action: Action, state: &AppState, app: &AppType) -> Result<Effect, String> {
    macro_rules! call {
        ($value:expr) => {
            $value.map_err(|e| e.to_string())?
        };
    }
    let message = match action {
        Action::ModelProfiles(provider) => {
            let report =
                cc_switch_core::services::model_profiles::inspect(&state.db, app, &provider.id)?;
            let mut effect = Effect::message(
                "目录声明不代表客户端已验证；文本验证可用 CLI models verify 显式执行",
            );
            effect.view = Some((
                format!("{} · 模型能力档案", provider.name),
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?,
            ));
            return Ok(effect);
        }
        Action::FailoverStatus => {
            let status = cc_switch_core::block_on(
                cc_switch_core::services::failover::queue::status(state, app),
            )?;
            let mut effect =
                Effect::message("健康状态来自已记录的请求；实时熔断探测状态由代理维护");
            effect.view = Some((
                "故障转移队列与健康状态".into(),
                serde_json::to_string_pretty(&status).map_err(|e| e.to_string())?,
            ));
            return Ok(effect);
        }
        Action::ToggleFailover => {
            cc_switch_core::block_on(async {
                let enabled =
                    cc_switch_core::services::failover::queue::enabled(state, app.as_str()).await?;
                cc_switch_core::services::failover::queue::set_enabled(
                    state,
                    app.as_str(),
                    !enabled,
                    |_| {},
                )
                .await
            })?;
            "故障转移开关已更新".into()
        }
        Action::ToggleFailoverMember(provider) => {
            cc_switch_core::block_on(async {
                if state
                    .db
                    .is_in_failover_queue(app, &provider.id)
                    .map_err(|e| e.to_string())?
                {
                    cc_switch_core::services::failover::queue::remove(
                        state,
                        app.as_str(),
                        &provider.id,
                    )
                    .await
                } else {
                    cc_switch_core::services::failover::queue::add(
                        state,
                        app.as_str(),
                        &provider.id,
                    )
                    .await
                }
            })?;
            "故障转移队列已更新".into()
        }
        Action::UsageGroups { range, models } => {
            let start = range.start()?;
            let filter = Some(app.as_str());
            let rows = if models {
                call!(state.db.get_model_stats(start, None, filter, None, None))
                    .into_iter()
                    .map(|r| (r.model, r.request_count, r.total_tokens, r.total_cost))
                    .collect::<Vec<_>>()
            } else {
                call!(state.db.get_provider_stats(start, None, filter, None, None))
                    .into_iter()
                    .map(|r| {
                        (
                            r.provider_name,
                            r.request_count,
                            r.total_tokens,
                            r.total_cost,
                        )
                    })
                    .collect()
            };
            let title = format!(
                "{} · {}",
                range.label(),
                if models { "模型" } else { "供应商" }
            );
            let text = if rows.is_empty() {
                "暂无记录".into()
            } else {
                rows.into_iter()
                    .map(|(name, requests, tokens, cost)| {
                        format!("{name}   {requests} 次   {tokens} Tokens   ${cost}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let mut effect = Effect::message(&title);
            effect.view = Some((title, text));
            return Ok(effect);
        }
        Action::SyncUsage => {
            let result = cc_switch_core::services::session_usage::sync_selected(
                &state.db,
                std::slice::from_ref(app),
            );
            let message = format!(
                "导入 {}，跳过 {}，延后 {}，错误 {}",
                result.imported,
                result.skipped,
                result.deferred_files,
                result.errors.len()
            );
            if let Some(error) = result.errors.first() {
                return Err(format!(
                    "{message}：{}",
                    cc_switch_core::diagnostic_text(error)
                ));
            }
            message
        }
        Action::Refresh => {
            reload_settings()?;
            "已刷新".into()
        }
        Action::CheckProvider(provider) => {
            check_list_snapshot(state, app, &provider)?;
            let text = super::provider_tools::check(&provider, app)?;
            return Ok(Effect {
                message: text.clone(),
                discovered: None,
                view: Some((format!("{} · 连通性测试", provider.name), text)),
                restore_plan: None,
            });
        }
        Action::FetchModels(provider) => {
            check_list_snapshot(state, app, &provider)?;
            let text = super::provider_tools::models(&provider, app)?;
            return Ok(Effect {
                message: text.clone(),
                discovered: None,
                view: Some((format!("{} · 可用模型", provider.name), text)),
                restore_plan: None,
            });
        }
        Action::StackMember { provider, enabled } => {
            let _guard = super::super::lock_proxy_control(
                &super::super::app_dir().join("cli-control.lock"),
            )?;
            check_list_snapshot(state, app, &provider)?;
            let notice =
                cc_switch_core::block_on(cc_switch_core::mode::controller::set_stack_member(
                    state,
                    app,
                    &provider.id,
                    enabled,
                ))
                .map_err(|e| {
                    if e.partial {
                        format!("部分配置已写入，请刷新后重试以完成同步：{}", e.message)
                    } else {
                        e.message
                    }
                })?;
            format!(
                "{}聚合成员：{}{}",
                if enabled { "已加入" } else { "已移出" },
                provider.name,
                notice
                    .map(|n| format!("\n{}", super::proxy::notice_text(n)))
                    .unwrap_or_default()
            )
        }
        Action::MoveStack {
            mut members,
            provider_id,
            up,
        } => {
            let _guard = super::super::lock_proxy_control(
                &super::super::app_dir().join("cli-control.lock"),
            )?;
            let current = cc_switch_core::mode::controller::stack_views(state, app)?;
            if current
                .members
                .iter()
                .map(|m| &m.provider_id)
                .ne(members.iter())
            {
                return Err("聚合成员已被其他窗口修改，请刷新后重试".into());
            }
            let index = members
                .iter()
                .position(|id| id == &provider_id)
                .ok_or("请先将供应商加入聚合")?;
            let next = if up {
                index.saturating_sub(1)
            } else {
                (index + 1).min(members.len() - 1)
            };
            members.swap(index, next);
            let updates = members
                .into_iter()
                .enumerate()
                .map(
                    |(sort_index, id)| cc_switch_core::services::ProviderSortUpdate {
                        id,
                        sort_index,
                    },
                )
                .collect();
            call!(ProviderService::update_sort_order(
                state,
                app.clone(),
                updates
            ));
            cc_switch_core::block_on(cc_switch_core::mode::controller::sync_stack_order(
                state, app,
            ))
            .map_err(|e| format!("排序已保存，但聚合目录更新失败，请重试排序：{e}"))?;
            "聚合成员顺序已更新（与供应商排序共用）".into()
        }
        Action::AdoptCatalog => {
            let _guard = super::super::lock_proxy_control(
                &super::super::app_dir().join("cli-control.lock"),
            )?;
            let notice = cc_switch_core::block_on(
                cc_switch_core::mode::controller::adopt_codex_stack_catalog(state),
            )?;
            format!(
                "已采用聚合模型目录；已运行的 Codex 请重启{}",
                notice
                    .map(|n| format!("\n{}", super::proxy::notice_text(n)))
                    .unwrap_or_default()
            )
        }
        Action::SaveProvider(draft) => {
            draft.save(state)?;
            "供应商已保存".into()
        }
        Action::SaveForm(form) => {
            if matches!(form.kind, Kind::Zip) {
                let path = form.fields[0].value.trim().trim_matches('"');
                if path.is_empty() {
                    return Err("请输入 ZIP 文件路径".into());
                }
                let report = call!(SkillService::install_from_zip(
                    &state.db,
                    std::path::Path::new(path),
                    app
                ));
                format!(
                    "已安装 {} 个技能，跳过 {} 个已有目录",
                    report.installed.len(),
                    report.skipped.len()
                )
            } else {
                form.save(state)?
            }
        }
        Action::DeleteProvider(provider) => {
            let _guard = super::super::lock_proxy_control(
                &super::super::app_dir().join("cli-control.lock"),
            )?;
            check_list_snapshot(state, app, &provider)?;
            call!(ProviderService::delete(state, app.clone(), &provider.id));
            "供应商已删除".into()
        }
        Action::ImportProvider => {
            let _guard = super::super::lock_proxy_control(
                &super::super::app_dir().join("cli-control.lock"),
            )?;
            if call!(ProviderService::import_default_config(state, app.clone())) {
                "已导入本机供应商".into()
            } else {
                "没有可导入的新供应商".into()
            }
        }
        Action::Cli(args) => {
            let result = capture_cli(app, &args);
            // The child can update the device-local current-provider pointer.
            // Refresh even after a partial failure so the header matches disk.
            reload_settings().map_err(|e| format!("命令已执行，但最新设置读取失败：{e}"))?;
            result?
        }
        Action::DeleteMcp(server) => {
            cc_switch_core::block_on(async {
                let _guards = McpService::lock_live_sync_apps(state).await;
                let current = call!(state.db.get_mcp_server_rows())
                    .get(&server.id)
                    .map_err(|e| e.to_string())?
                    .cloned();
                same(&current, &server)?;
                call!(McpService::delete_server(state, &server.id));
                Ok::<_, String>(())
            })?;
            "MCP 已从所有启用的应用中删除".into()
        }
        Action::ToggleMcp(server) => {
            call!(cc_switch_core::block_on(McpService::toggle_app_locked(
                state,
                &server.id,
                app.clone(),
                !server.apps.is_enabled_for(app)
            )));
            "MCP 启用状态已更新".into()
        }
        Action::ImportMcp => {
            let count = cc_switch_core::block_on(async {
                let _guards = McpService::lock_live_sync_apps(state).await;
                McpService::import_from_app(state, app)
            });
            format!("已导入 {} 个 MCP 服务器", call!(count))
        }
        Action::DeletePrompt(prompt) => {
            let current = call!(state.db.get_prompts(app)).get(&prompt.id).cloned();
            same(&current, &prompt)?;
            call!(PromptService::delete_prompt(state, app.clone(), &prompt.id));
            "提示词已删除".into()
        }
        Action::TogglePrompt(mut prompt) => {
            if prompt.enabled {
                // Refresh the active template from its native file before disabling.
                // An external edit since selection must not be silently cleared.
                let current = call!(PromptService::get_prompts(state, app.clone()))
                    .get(&prompt.id)
                    .cloned();
                same(&current, &prompt)?;
                let expected = PromptWriteExpectation {
                    prompt: Some(prompt.clone()),
                    file_content: call!(PromptService::get_current_file_content(app.clone())),
                };
                prompt.enabled = false;
                let id = prompt.id.clone();
                call!(PromptService::upsert_prompt_checked(
                    state,
                    app.clone(),
                    &id,
                    prompt,
                    Some(&expected)
                ));
            } else {
                call!(PromptService::enable_prompt(state, app.clone(), &prompt.id));
            }
            "提示词启用状态已更新".into()
        }
        Action::ImportPrompt => {
            call!(PromptService::import_from_file(state, app.clone()));
            "已导入本机提示词（未启用）".into()
        }
        Action::ToggleSkill(skill) => {
            call!(SkillService::toggle_app(
                &state.db,
                &skill.id,
                app,
                !skill.apps.is_enabled_for(app)
            ));
            "技能启用状态已更新".into()
        }
        Action::DeleteSkill(skill) => {
            let report = call!(SkillService::uninstall(&state.db, &skill.id));
            format!(
                "技能已卸载{}",
                report
                    .backup_path
                    .map(|p| format!("；本地修改备份：{p}"))
                    .unwrap_or_default()
            )
        }
        Action::ReadSkill(skill) => {
            let dir = call!(SkillService::get_installed_skill_dir(&skill.directory));
            let path = call!(cc_switch_core::prompt_files::checked_child_path(
                &dir,
                std::path::Path::new("SKILL.md")
            ));
            let content = call!(cc_switch_core::prompt_files::read_text_file(&path))
                .ok_or("找不到 SKILL.md")?;
            return Ok(Effect {
                message: "已读取技能文档".into(),
                discovered: None,
                view: Some((skill.name, content)),
                restore_plan: None,
            });
        }
        Action::SyncSkills => {
            call!(SkillService::sync_to_app(&state.db, app));
            "已同步当前应用的技能".into()
        }
        Action::Discover => {
            let repos = call!(state.db.get_skill_repos());
            let report = call!(cc_switch_core::block_on(async {
                SkillService::new()
                    .discover_available_report(repos, true)
                    .await
            }));
            let mut message = format!("发现 {} 个技能", report.skills.len());
            for failure in report.failures {
                message.push_str(&format!(
                    "\n{}/{}：{}",
                    failure.owner, failure.name, failure.error
                ));
            }
            return Ok(Effect {
                message,
                discovered: Some(report.skills),
                view: None,
                restore_plan: None,
            });
        }
        Action::InstallSkill(skill) => {
            call!(cc_switch_core::block_on(async {
                SkillService::new().install(&state.db, &skill, app).await
            }));
            "技能已安装并启用于当前应用".into()
        }
        Action::UpdateSkill(skill) => {
            call!(cc_switch_core::block_on(async {
                SkillService::new().update_skill(&state.db, &skill.id).await
            }));
            "技能已更新".into()
        }
        Action::DeleteRepo(repo) => {
            call!(SkillService::delete_repo_checked(&state.db, &repo));
            "仓库已移除，已安装的技能保留".into()
        }
        Action::Diagnose => {
            let report = cc_switch_core::services::diagnostics::inspect(Some(state), app);
            return Ok(Effect {
                message: "本地只读诊断完成".into(),
                discovered: None,
                view: Some((
                    "配置诊断".into(),
                    call!(serde_json::to_string_pretty(&report)),
                )),
                restore_plan: None,
            });
        }
        Action::PreviewRestore(filename) => {
            let plan = cc_switch_core::services::recovery::preview(state, &filename)?;
            return Ok(Effect {
                message: "恢复预览已准备".into(),
                discovered: None,
                view: None,
                restore_plan: Some(plan),
            });
        }
        Action::Restore(plan) => {
            let report = cc_switch_core::services::recovery::restore(state, &plan);
            return Ok(Effect {
                message: format!("恢复结果：{}", report.status),
                discovered: None,
                view: Some((
                    "备份恢复结果".into(),
                    call!(serde_json::to_string_pretty(&report)),
                )),
                restore_plan: None,
            });
        }
        Action::Backup => match call!(state.db.backup_database_file()) {
            Some(path) => format!("备份已创建：{}", path.display()),
            None => "当前数据库无需文件备份".into(),
        },
    };
    Ok(Effect::message(message))
}

pub(super) fn cli_command(app: &AppType, args: &[String]) -> Result<Command, String> {
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command
        .arg("__tui-action")
        .arg("--app")
        .arg(app.as_str())
        .args(args)
        .env("CC_SWITCH_CONFIG_DIR", super::super::app_dir());
    Ok(command)
}

fn reload_settings() -> Result<(), String> {
    if super::super::app_dir().join("settings.json").exists() {
        cc_switch_core::settings::reload_settings().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(super) fn capture_cli(app: &AppType, args: &[String]) -> Result<String, String> {
    let output = cc_switch_core::process_output::output_with_timeout(
        &mut cli_command(app, args)?,
        Duration::from_secs(45),
    )?;
    let mut text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        text.push('\n');
        text.push_str(stderr.trim());
    }
    if output.status.success() {
        Ok(text)
    } else {
        Err(if text.is_empty() {
            format!("命令退出：{}", output.status)
        } else {
            text
        })
    }
}
