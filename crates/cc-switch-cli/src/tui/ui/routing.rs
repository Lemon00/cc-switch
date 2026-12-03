use super::*;

fn summary(app: &App) -> String {
    let Some(mode) = &app.data.mode else {
        return "模式状态未加载 · r 刷新".into();
    };
    let name = |id: Option<&str>| {
        id.and_then(|id| app.providers.iter().find(|p| p.id == id))
            .map(|p| clean(&p.name))
            .unwrap_or_else(|| "未选择".into())
    };
    format!(
        "当前模式：{}  ·  客户端{}\n默认路由：{}  ·  直连供应商：{}",
        super::super::proxy::mode_label(mode.mode),
        if mode.attached {
            "已接上"
        } else {
            "已分离"
        },
        name(mode.route_provider_id.as_deref()),
        name(mode.direct_provider_id.as_deref())
    )
}

pub(super) fn proxy(frame: &mut Frame, area: Rect, app: &App, theme: &Theme) {
    let mut lines = Vec::new();
    if app.app() == cc_switch_core::AppType::Codex {
        lines.extend(
            summary(app)
                .lines()
                .map(|line| Line::styled(line.to_owned(), Style::default().fg(theme.accent))),
        );
        if let Some(stack) = &app.data.stack {
            lines.push(Line::raw(format!(
                "聚合成员：{} 家 · g 管理成员与模型",
                stack.members.len()
            )));
        }
        lines.push(Line::raw("e 监听配置 · p 请求参数 · o 出站代理"));
        lines.push(Line::raw("a 聚合 · t 路由 · d 直连 · s 启动 · x 停止"));
        lines.push(Line::raw(""));
    }
    lines.extend(app.data.proxy.lines().map(|s| Line::raw(clean(s))));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

pub(super) fn aggregation(frame: &mut Frame, area: Rect, app: &App, theme: &Theme) {
    if app.app() != cc_switch_core::AppType::Codex {
        empty(
            frame,
            area,
            "Antigravity 不使用聚合代理",
            "[ / ] 切换应用 · Esc 返回代理页",
            theme,
        );
        return;
    }
    let chunks = Layout::vertical([
        Constraint::Length(if area.height >= 12 { 5 } else { 2 }),
        Constraint::Min(1),
    ])
    .split(area);
    let mut text = summary(app);
    if chunks[0].height >= 5 {
        text.push_str("\n同名模型共用模型池，独有模型按账号发布；v 查看模型 ID");
        if let Some(stack) = &app.data.stack {
            if let Some(notice) = stack.notice {
                text.push_str(&format!("\n{}", super::super::proxy::notice_text(notice)));
            } else if stack.stale_clients.is_some() {
                text.push_str("\nCodex 仍可能使用旧模型目录，请重启 Codex");
            }
        }
    }
    frame.render_widget(
        Paragraph::new(text).style(Style::default().fg(theme.accent)),
        chunks[0],
    );
    let visible = app.visible();
    if visible.is_empty() {
        empty(
            frame,
            chunks[1],
            "暂无可显示的供应商",
            "2 管理供应商 · Esc 清除搜索 / 返回",
            theme,
        );
        return;
    }
    let rows = visible
        .into_iter()
        .map(|index| {
            let provider = &app.providers[index];
            let member = app
                .data
                .stack
                .as_ref()
                .and_then(|s| s.members.iter().find(|m| m.provider_id == provider.id));
            vec![
                match member {
                    Some(m) if m.route => "● 默认",
                    Some(_) => "● 已加入",
                    None => "○ 未加入",
                }
                .into(),
                provider.name.clone(),
                member
                    .map(|m| format!("{} 个", m.member_models))
                    .unwrap_or_else(|| "Space 加入".into()),
            ]
        })
        .collect();
    table(
        frame,
        chunks[1],
        &["聚合状态", "供应商", "模型"],
        rows,
        app.selected,
        vec![
            Constraint::Length(10),
            Constraint::Percentage(48),
            Constraint::Min(8),
        ],
        theme,
        !app.nav_focus,
    );
}
