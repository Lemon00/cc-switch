use super::*;
use crate::provider_display::Summary;
use cc_switch_core::{provider::Provider, AppType};

pub(super) fn render(frame: &mut Frame, area: Rect, app: &App, theme: &Theme) {
    let area = if app.app().has_route_mode() && area.height >= 6 {
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(1)]).split(area);
        let mode = app
            .data
            .mode
            .as_ref()
            .map(|mode| super::super::proxy::mode_label(mode.mode))
            .unwrap_or("未加载 · r 刷新");
        let members = app
            .data
            .stack
            .as_ref()
            .map(|stack| format!(" · {} 家聚合成员", stack.members.len()))
            .unwrap_or_default();
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(
                    fit(
                        &format!("使用模式：{mode}{members}"),
                        chunks[0].width as usize,
                    ),
                    Style::default().fg(theme.accent),
                ),
                Line::raw(fit(
                    "A 聚合 · T 路由 · D 直连 · g 聚合成员",
                    chunks[0].width as usize,
                )),
            ]),
            chunks[0],
        );
        chunks[1]
    } else {
        area
    };
    let visible = app.visible();
    if visible.is_empty() {
        empty(
            frame,
            area,
            if app.busy.is_some() {
                "正在加载供应商…"
            } else if app.filter.is_empty() {
                "添加你的第一个供应商"
            } else {
                "没有匹配的供应商"
            },
            if app.filter.is_empty() {
                "a 新增供应商 · i 导入本机配置"
            } else {
                "试试名称或 ID · Esc 清除搜索"
            },
            theme,
        );
        return;
    }
    let (list_area, detail_area) = if area.width >= 92 && area.height >= 12 {
        let chunks = Layout::horizontal([
            Constraint::Percentage(54),
            Constraint::Length(2),
            Constraint::Min(34),
        ])
        .split(area);
        (chunks[0], Some(chunks[2]))
    } else if area.height >= 11 {
        let chunks = Layout::vertical([Constraint::Min(4), Constraint::Length(7)]).split(area);
        (chunks[0], Some(chunks[1]))
    } else {
        (area, None)
    };
    let selected = app.selected.min(visible.len() - 1);
    list(frame, list_area, app, &visible, selected, theme);
    if let Some(detail_area) = detail_area {
        detail(
            frame,
            detail_area,
            &app.providers[visible[selected]],
            app,
            theme,
        );
    }
}

fn status(provider: &Provider, app: &App) -> &'static str {
    if app.app() == AppType::Agy {
        return "";
    }
    if let Some(stack) = app.data.stack.as_ref().filter(|stack| stack.active) {
        return match stack
            .members
            .iter()
            .find(|member| member.provider_id == provider.id)
        {
            Some(member) if member.route => "● 聚合默认",
            Some(_) => "● 已加入聚合",
            None => "○ 未加入聚合",
        };
    }
    if app.app().is_additive_mode()
        && !app
            .data
            .mode
            .as_ref()
            .is_some_and(|mode| mode.mode != "direct")
    {
        return if provider
            .meta
            .as_ref()
            .and_then(|meta| meta.live_config_managed)
            == Some(true)
        {
            "● 已同步"
        } else {
            ""
        };
    }
    let current = app
        .data
        .mode
        .as_ref()
        .filter(|mode| mode.mode != "direct")
        .and_then(|mode| mode.route_provider_id.as_deref())
        .unwrap_or(&app.current);
    if provider.id == current {
        "● 当前"
    } else {
        ""
    }
}

fn list(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    visible: &[usize],
    selected: usize,
    theme: &Theme,
) {
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .split(area);
    let heading = if app.filter.is_empty() {
        format!("已配置 {} 个供应商", visible.len())
    } else {
        format!("匹配 {} / {} 个供应商", visible.len(), app.providers.len())
    };
    frame.render_widget(
        Paragraph::new(fit(&heading, chunks[0].width as usize))
            .style(Style::default().fg(theme.muted)),
        chunks[0],
    );
    // Only lay out visible entries. Dense mode keeps selection usable at 48×12.
    let row_height = if chunks[1].height >= 6 { 3 } else { 1 };
    let capacity = (chunks[1].height / row_height).max(1) as usize;
    let start = (selected / capacity) * capacity;
    let end = (start + capacity).min(visible.len());
    for (row, &index) in visible[start..end].iter().enumerate() {
        let provider = &app.providers[index];
        let chosen = start + row == selected;
        let rect = Rect {
            y: chunks[1].y + row as u16 * row_height,
            height: row_height.min(chunks[1].height),
            ..chunks[1]
        };
        let style = if chosen {
            theme.selected(!app.nav_focus)
        } else {
            theme.base()
        };
        frame.render_widget(
            Block::default().style(style),
            Rect {
                height: row_height.min(2),
                ..rect
            },
        );
        let status = status(provider, app);
        let badge = if status.is_empty() {
            String::new()
        } else {
            format!(" {status} ")
        };
        let name_width = (rect.width as usize).saturating_sub(3 + badge.width());
        let name = crate::provider_display::pad(&fit(&provider.name, name_width), name_width);
        let name_style = if chosen {
            style
        } else {
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    if chosen { "▎ " } else { "  " },
                    Style::default().fg(theme.accent),
                ),
                Span::styled(name, name_style),
                Span::styled(
                    badge,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
            Rect { height: 1, ..rect },
        );
        if row_height > 1 {
            frame.render_widget(
                Paragraph::new(format!(
                    "  {}",
                    fit(
                        &format!("ID  {}", provider.id),
                        rect.width.saturating_sub(3) as usize
                    )
                ))
                .style(Style::default().fg(theme.muted)),
                Rect {
                    y: rect.y + 1,
                    height: 1,
                    ..rect
                },
            );
        }
    }
    let footer = format!("{}–{} / {}   ↑↓ 选择", start + 1, end, visible.len());
    frame.render_widget(
        Paragraph::new(fit(&footer, chunks[2].width as usize))
            .style(Style::default().fg(theme.muted)),
        chunks[2],
    );
}

fn detail(frame: &mut Frame, area: Rect, provider: &Provider, app: &App, theme: &Theme) {
    let block = panel("供应商详情", theme, false);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let summary = Summary::new(provider, &app.app());
    let width = inner.width as usize;
    let muted = Style::default().fg(theme.muted);
    let field = |label: &str, value: &str| {
        Line::from(vec![
            Span::styled(format!("{label}  "), muted),
            Span::raw(fit(value, width.saturating_sub(label.width() + 2))),
        ])
    };
    let lines = if inner.height < 11 {
        vec![
            Line::styled(
                fit(&provider.name, width),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            field("模型", &summary.model),
            field("地址", &summary.endpoint),
            field("ID  ", &provider.id),
            field(
                "备注",
                provider
                    .notes
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("—"),
            ),
        ]
    } else {
        let status = if app.app() == AppType::Agy {
            "独立启动配置"
        } else if app.app().is_additive_mode() && status(provider, app).is_empty() {
            "○ 待同步"
        } else if status(provider, app).is_empty() {
            "○ 待切换"
        } else {
            status(provider, app)
        };
        let mut lines = vec![
            Line::styled(
                fit(&provider.name, width),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            Line::styled(status, Style::default().fg(theme.accent)),
            Line::raw(""),
            Line::styled("模型", muted),
            Line::raw(fit(&summary.model, width)),
            Line::raw(""),
            Line::styled("API 地址", muted),
            Line::raw(fit(&summary.endpoint, width)),
            Line::raw(""),
            Line::styled("ID", muted),
            Line::raw(fit(&provider.id, width)),
        ];
        if inner.height >= 14 {
            lines.extend([
                Line::raw(""),
                Line::styled("备注", muted),
                Line::raw(fit(
                    provider
                        .notes
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("—"),
                    width,
                )),
            ]);
        }
        lines
    };
    frame.render_widget(Paragraph::new(lines), inner);
}
