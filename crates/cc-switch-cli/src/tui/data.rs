use cc_switch_core::app_config::{InstalledSkill, McpServer};
use cc_switch_core::prompt::Prompt;
use cc_switch_core::services::{
    LogFilters, PaginatedLogs, PromptService, SkillRepo, SkillService, UsageSummary,
};
use cc_switch_core::{AppState, AppType};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    Home,
    Providers,
    Mcp,
    Prompts,
    Skills,
    Discover,
    Repos,
    Proxy,
    Aggregation,
    Usage,
    Config,
    Settings,
}

impl Page {
    pub const NAV: [Self; 9] = [
        Self::Home,
        Self::Providers,
        Self::Mcp,
        Self::Prompts,
        Self::Skills,
        Self::Proxy,
        Self::Usage,
        Self::Config,
        Self::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Home => "首页",
            Self::Providers => "供应商",
            Self::Mcp => "MCP 服务器",
            Self::Prompts => "提示词",
            Self::Skills => "技能",
            Self::Discover => "技能 › 发现",
            Self::Repos => "技能 › 仓库",
            Self::Proxy => "本地路由",
            Self::Aggregation => "供应商 › 聚合成员",
            Self::Usage => "用量与日志",
            Self::Config => "配置与备份",
            Self::Settings => "CLI 设置",
        }
    }

    pub fn nav_index(self) -> usize {
        if self == Self::Aggregation {
            return Self::Providers.nav_index();
        }
        Self::NAV.iter().position(|p| *p == self).unwrap_or(4)
    }

    pub fn searchable(self) -> bool {
        matches!(
            self,
            Self::Providers
                | Self::Aggregation
                | Self::Mcp
                | Self::Prompts
                | Self::Skills
                | Self::Discover
                | Self::Repos
        )
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum UsageRange {
    #[default]
    All,
    Today,
    Week,
    Month,
}

impl UsageRange {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Today,
            Self::Today => Self::Week,
            Self::Week => Self::Month,
            Self::Month => Self::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Today => "今天",
            Self::Week => "近 7 天",
            Self::Month => "近 30 天",
        }
    }

    pub fn start(self) -> Result<Option<i64>, String> {
        let range = match self {
            Self::All => return Ok(None),
            Self::Today => "today",
            Self::Week => "7d",
            Self::Month => "30d",
        };
        cc_switch_core::database::usage::usage_range_start(range).map(Some)
    }
}

#[derive(Default)]
pub(super) struct Data {
    pub mcp: Vec<McpServer>,
    pub prompts: Vec<Prompt>,
    pub skills: Vec<InstalledSkill>,
    pub repos: Vec<SkillRepo>,
    pub usage: Option<UsageSummary>,
    pub logs: Option<PaginatedLogs>,
    pub proxy: String,
    pub outbound_proxy: Option<bool>,
    pub backups: Vec<cc_switch_core::database::backup::BackupEntry>,
    pub mode: Option<cc_switch_core::mode::controller::AppModeView>,
    pub stack: Option<cc_switch_core::mode::stack::StackView>,
    pub warnings: Vec<String>,
}

impl Data {
    // Each module fails independently: a corrupt MCP record must not hide providers.
    #[cfg(test)]
    pub fn load(state: &AppState, app: &AppType, page: Page, log_page: u32) -> Self {
        Self::load_range(state, app, page, log_page, UsageRange::All)
    }

    pub fn load_range(
        state: &AppState,
        app: &AppType,
        page: Page,
        log_page: u32,
        range: UsageRange,
    ) -> Self {
        let mut data = Self::default();
        macro_rules! load {
            ($field:ident, $label:expr, $value:expr) => {
                match $value {
                    Ok(value) => data.$field = value,
                    Err(error) => data.warnings.push(format!("{}：{error}", $label)),
                }
            };
        }
        // Page changes always enqueue a refresh. Load only the collections the
        // current page uses; Home still needs all three counts, and Discover
        // needs installed skills to distinguish install from update actions.
        if matches!(page, Page::Home | Page::Mcp) {
            // Both readable rows and diagnostics belong to the same DB snapshot.
            match state.db.get_mcp_server_rows() {
                Ok(rows) => {
                    data.mcp = rows.readable.into_values().collect();
                    if !rows.unreadable.is_empty() {
                        data.warnings.push(format!(
                            "{} 条 MCP 配置无法读取，请在桌面端修复",
                            rows.unreadable.len()
                        ));
                    }
                }
                Err(error) => data.warnings.push(format!("MCP：{error}")),
            }
            data.mcp.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if matches!(page, Page::Home | Page::Prompts) {
            load!(
                prompts,
                "提示词",
                PromptService::get_prompts(state, app.clone()).map(|v| v.into_values().collect())
            );
            data.prompts.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if matches!(page, Page::Home | Page::Skills | Page::Discover) {
            load!(skills, "技能", SkillService::get_all_installed(&state.db));
            data.skills.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if page == Page::Repos {
            load!(repos, "技能仓库", state.db.get_skill_repos());
        }
        if page == Page::Usage {
            let start = match range.start() {
                Ok(start) => start,
                Err(error) => {
                    data.warnings.push(error);
                    return data;
                }
            };
            load!(
                usage,
                "用量",
                state
                    .db
                    .get_usage_summary(start, None, Some(app.as_str()), None, None)
                    .map(Some)
            );
            let filters = LogFilters {
                start_date: start,
                app_type: Some(app.as_str().into()),
                ..Default::default()
            };
            load!(
                logs,
                "请求日志",
                state.db.get_request_logs(&filters, log_page, 50).map(Some)
            );
        }
        if matches!(page, Page::Home | Page::Proxy) {
            data.proxy = if app.supports_local_proxy() {
                crate::proxy_snapshot(state, app).unwrap_or_else(|e| format!("读取失败：{e}"))
            } else {
                format!("{} 使用原生配置，不经过本地路由。", app.as_str())
            };
        }
        if app.supports_stack() && matches!(page, Page::Home | Page::Providers | Page::Aggregation)
        {
            load!(
                mode,
                "模式",
                cc_switch_core::mode::controller::app_mode_view(state, app).map(Some)
            );
            load!(
                stack,
                "聚合",
                if page == Page::Aggregation {
                    cc_switch_core::block_on(
                        cc_switch_core::mode::controller::stack_view_with_clients(state, app),
                    )
                } else {
                    cc_switch_core::mode::controller::stack_views(state, app)
                }
                .map(Some)
            );
        }
        if page == Page::Config {
            load!(
                backups,
                "数据库备份",
                cc_switch_core::database::Database::list_backups()
            );
            load!(
                outbound_proxy,
                "出站代理",
                state
                    .db
                    .get_global_proxy_url()
                    .map(|url| Some(url.is_some()))
            );
        }
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_switch_core::Database;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn page_reads_preserve_home_counts_and_discovery_install_state() {
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let server: McpServer = serde_json::from_value(json!({
            "id": "test", "name": "MCP", "server": {"command": "echo"}, "apps": {}
        }))
        .unwrap();
        state.db.save_mcp_server(&server).unwrap();
        let prompt: Prompt = serde_json::from_value(json!({
            "id": "test", "name": "Prompt", "content": "Keep", "enabled": false
        }))
        .unwrap();
        state.db.save_prompt(&AppType::Agy, &prompt).unwrap();
        let skill: InstalledSkill = serde_json::from_value(json!({
            "id": "local:test", "name": "Skill", "directory": "test", "apps": {}, "installedAt": 1
        }))
        .unwrap();
        state.db.save_skill(&skill).unwrap();
        state
            .db
            .save_skill_repo(&SkillRepo {
                owner: "example".into(),
                name: "test".into(),
                branch: "main".into(),
                enabled: true,
            })
            .unwrap();

        let home = Data::load(&state, &AppType::Agy, Page::Home, 0);
        assert_eq!(
            (home.mcp.len(), home.prompts.len(), home.skills.len()),
            (1, 1, 1)
        );
        assert!(home.warnings.is_empty());
        assert!(home.repos.is_empty());
        let discovery = Data::load(&state, &AppType::Agy, Page::Discover, 0);
        assert_eq!(discovery.skills[0].id, "local:test");
        assert!(discovery.mcp.is_empty() && discovery.prompts.is_empty());
        let providers = Data::load(&state, &AppType::Agy, Page::Providers, 0);
        assert!(
            providers.mcp.is_empty()
                && providers.prompts.is_empty()
                && providers.skills.is_empty()
                && providers.repos.is_empty()
        );
        let mcp = Data::load(&state, &AppType::Agy, Page::Mcp, 0);
        assert_eq!(mcp.mcp[0].id, "test");
        assert!(mcp.prompts.is_empty() && mcp.skills.is_empty());
        let prompts = Data::load(&state, &AppType::Agy, Page::Prompts, 0);
        assert_eq!(prompts.prompts[0].content, "Keep");
        let repos = Data::load(&state, &AppType::Agy, Page::Repos, 0);
        assert!(repos
            .repos
            .iter()
            .any(|repo| repo.owner == "example" && repo.name == "test"));
        assert!(repos.mcp.is_empty() && repos.prompts.is_empty() && repos.skills.is_empty());
    }
}

pub(super) fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("tui-{nanos:x}-{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}
