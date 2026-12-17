use super::data::Page;
use cc_switch_core::AppType;
use crossterm::event::KeyCode;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Intent {
    New,
    Edit,
    Copy,
    Delete,
    Activate,
    SwitchProvider,
    Import,
    Refresh,
    Search,
    Discover,
    Repos,
    Zip,
    Sync,
    Update,
    Backup,
    Diagnose,
    RestoreBackup,
    StartProxy,
    StopProxy,
    PreviousPage,
    NextPage,
    CycleRange,
    UsageModels,
    UsageProviders,
    SyncUsage,
    Providers,
    Aggregation,
    DirectMode,
    RouteMode,
    AggregateMode,
    ProxyListener,
    ProxyParameters,
    OutboundProxy,
    ToggleMember,
    MoveUp,
    MoveDown,
    AdoptCatalog,
    CheckProvider,
    FetchModels,
    RoutingPolicy,
    FailoverStatus,
    ToggleFailover,
    ToggleFailoverMember,
    FailoverOrder,
    ModelProfiles,
}

pub(super) struct Binding {
    pub key: KeyCode,
    pub label: &'static str,
    pub hint: &'static str,
    pub intent: Intent,
}

pub(super) fn bindings(page: Page, app: &AppType) -> Vec<Binding> {
    use Intent::*;
    let mut items = Vec::new();
    let mut add = |key, label, hint, intent| {
        items.push(Binding {
            key,
            label,
            hint,
            intent,
        })
    };
    match page {
        Page::Home => {
            add(KeyCode::Char('p'), "p", "供应商", Providers);
        }
        Page::Providers => {
            if *app == AppType::Agy {
                add(KeyCode::Char('u'), "u", "切换全局配置", SwitchProvider);
            }
            add(KeyCode::Char('v'), "v", "模型能力档案", ModelProfiles);
            add(
                KeyCode::Enter,
                "Enter",
                if *app == AppType::Agy {
                    "启动"
                } else if app.is_additive_mode() {
                    "同步配置"
                } else {
                    "切换"
                },
                Activate,
            );
            if app.supports_stack() {
                add(
                    KeyCode::Char('f'),
                    "f",
                    "加入/移出故障转移",
                    ToggleFailoverMember,
                );
                add(KeyCode::Char('h'), "h", "队列与健康状态", FailoverStatus);
                add(KeyCode::Char('g'), "g", "聚合成员", Aggregation);
                add(KeyCode::Char('A'), "A", "聚合模式", AggregateMode);
                add(KeyCode::Char('T'), "T", "路由模式", RouteMode);
                add(KeyCode::Char('D'), "D", "直连模式", DirectMode);
            }
            add(KeyCode::Char('e'), "e", "编辑", Edit);
            add(KeyCode::Char('t'), "t", "连通性测试", CheckProvider);
            add(KeyCode::Char('m'), "m", "获取模型", FetchModels);
            add(KeyCode::Char('a'), "a", "新增", New);
            add(KeyCode::Char('c'), "c", "复制", Copy);
            add(KeyCode::Char('d'), "d", "删除", Delete);
            add(KeyCode::Char('i'), "i", "导入本机", Import);
        }
        Page::Mcp | Page::Prompts => {
            add(KeyCode::Enter, "Enter", "编辑", Edit);
            add(KeyCode::Char(' '), "Space", "启用/停用", Activate);
            add(KeyCode::Char('a'), "a", "新增", New);
            add(KeyCode::Char('d'), "d", "删除", Delete);
            add(KeyCode::Char('i'), "i", "导入本机", Import);
        }
        Page::Skills => {
            add(KeyCode::Enter, "Enter", "详情", Edit);
            add(KeyCode::Char(' '), "Space", "启用/停用", Activate);
            add(KeyCode::Char('f'), "f", "发现", Discover);
            add(KeyCode::Char('g'), "g", "仓库", Repos);
            add(KeyCode::Char('a'), "a", "ZIP 安装", Zip);
            add(KeyCode::Char('s'), "s", "同步", Sync);
            add(KeyCode::Char('u'), "u", "更新", Update);
            add(KeyCode::Char('d'), "d", "卸载", Delete);
        }
        Page::Discover => {
            add(KeyCode::Enter, "Enter", "安装", Activate);
            add(KeyCode::Char('g'), "g", "仓库", Repos);
        }
        Page::Repos => {
            add(KeyCode::Enter, "Enter", "编辑", Edit);
            add(KeyCode::Char('a'), "a", "新增", New);
            add(KeyCode::Char('d'), "d", "移除", Delete);
            add(KeyCode::Char('f'), "f", "发现技能", Discover);
        }
        Page::Proxy if app.supports_local_proxy() => {
            add(KeyCode::Char('f'), "f", "队列与健康状态", FailoverStatus);
            add(KeyCode::Char('F'), "F", "启停故障转移", ToggleFailover);
            add(KeyCode::Char('o'), "o", "队列排序", FailoverOrder);
            add(KeyCode::Char('e'), "e", "监听配置", ProxyListener);
            add(KeyCode::Char('p'), "p", "请求参数", ProxyParameters);
            add(KeyCode::Char('s'), "s", "启动服务", StartProxy);
            add(KeyCode::Char('x'), "x", "停止服务", StopProxy);
        }
        Page::Aggregation if app.supports_stack() => {
            add(KeyCode::Char('p'), "p", "聚合选路策略", RoutingPolicy);
            add(KeyCode::Char(' '), "Space", "加入/移出", ToggleMember);
            add(KeyCode::Enter, "Enter", "设为聚合默认", Activate);
            add(KeyCode::Char('a'), "a", "聚合模式", AggregateMode);
            add(KeyCode::Char('t'), "t", "路由模式", RouteMode);
            add(KeyCode::Char('d'), "d", "直连模式", DirectMode);
            add(KeyCode::Char('v'), "v", "模型详情", Edit);
            add(KeyCode::Char('K'), "K", "成员上移", MoveUp);
            add(KeyCode::Char('J'), "J", "成员下移", MoveDown);
            if *app == AppType::Codex {
                add(KeyCode::Char('c'), "c", "采用聚合目录", AdoptCatalog);
            }
        }
        Page::Usage => {
            add(KeyCode::Char('t'), "t", "时间范围", CycleRange);
            add(KeyCode::Char('m'), "m", "按模型", UsageModels);
            add(KeyCode::Char('p'), "p", "按供应商", UsageProviders);
            add(KeyCode::Char('s'), "s", "同步用量", SyncUsage);
            add(KeyCode::Enter, "Enter", "请求详情", Edit);
            add(KeyCode::Char(','), ",", "上一页", PreviousPage);
            add(KeyCode::Char('.'), ".", "下一页", NextPage);
        }
        Page::Config => {
            add(KeyCode::Char('o'), "o", "出站代理地址", OutboundProxy);
            add(KeyCode::Char('b'), "b", "创建备份", Backup);
            add(KeyCode::Char('d'), "d", "本地诊断", Diagnose);
            add(KeyCode::Enter, "Enter", "预览并恢复所选备份", RestoreBackup);
        }
        _ => {}
    }
    if page.searchable() {
        add(KeyCode::Char('/'), "/", "搜索", Search);
    }
    add(KeyCode::Char('r'), "r", "刷新", Refresh);
    items
}
