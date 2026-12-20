//! Read-only provider summaries shared by the terminal UI and command output.
use cc_switch_core::{provider::Provider, AppType};
use unicode_width::UnicodeWidthStr;

pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(crate) fn fit(text: &str, width: usize) -> String {
    let text = clean(text);
    if text.width() <= width {
        return text;
    }
    if width == 0 {
        return String::new();
    }
    // Measure whole prefixes so combining marks and emoji sequences use the
    // same width rules as ratatui, rather than adding individual char widths.
    let end = text
        .char_indices()
        .map(|(i, _)| i)
        .take_while(|&i| text[..i].width() < width)
        .last()
        .unwrap_or(0);
    format!("{}…", &text[..end])
}

pub(crate) fn pad(text: &str, width: usize) -> String {
    let text = clean(text);
    format!("{text}{}", " ".repeat(width.saturating_sub(text.width())))
}

pub(crate) struct Summary {
    pub endpoint: String,
    pub model: String,
}

impl Summary {
    pub fn new(provider: &Provider, app: &AppType) -> Self {
        let (settings, opencode_format) = if *app == AppType::OpenCode {
            cc_switch_core::opencode_config::provider_fragment(
                &provider.id,
                &provider.settings_config,
                provider.opencode_config_format(),
            )
            .ok()
            .unwrap_or((
                &provider.settings_config,
                cc_switch_core::provider::OpenCodeConfigFormat::V2,
            ))
        } else {
            (
                &provider.settings_config,
                cc_switch_core::provider::OpenCodeConfigFormat::V2,
            )
        };
        let (endpoint, model) = if *app == AppType::Codex {
            let config = settings
                .get("config")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            // Passive display must stay cheap even with oversized imported TOML.
            let doc = (config.len() <= 65536)
                .then(|| config.parse::<toml_edit::DocumentMut>().ok())
                .flatten();
            let route = doc
                .as_ref()
                .and_then(|d| d.get("model_provider"))
                .and_then(|v| v.as_str())
                .unwrap_or("openai");
            let endpoint = doc
                .as_ref()
                .and_then(|d| d.get("model_providers"))
                .and_then(|p| p.get(route))
                .and_then(|p| p.get("base_url"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let model = doc
                .as_ref()
                .and_then(|d| d.get("model"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            (endpoint, model)
        } else if *app == AppType::Claude {
            (
                settings
                    .pointer("/env/ANTHROPIC_BASE_URL")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                settings
                    .pointer("/env/ANTHROPIC_MODEL")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_owned(),
            )
        } else if app.is_additive_mode() {
            (
                settings
                    .pointer(
                        if *app == AppType::OpenCode
                            && opencode_format == cc_switch_core::provider::OpenCodeConfigFormat::V1
                        {
                            "/options/baseURL"
                        } else if *app == AppType::OpenCode {
                            "/settings/baseURL"
                        } else {
                            "/options/baseURL"
                        },
                    )
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                settings
                    .get("models")
                    .and_then(|value| value.as_object())
                    .map(|models| models.keys().cloned().collect::<Vec<_>>().join(", "))
                    .unwrap_or_default(),
            )
        } else {
            (
                settings
                    .pointer("/env/GOOGLE_GEMINI_BASE_URL")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned(),
                [
                    "/gateway/defaultModel",
                    "/gateway/models/0",
                    "/config/model/name",
                    "/env/GEMINI_MODEL",
                ]
                .into_iter()
                .filter_map(|path| settings.pointer(path)?.as_str())
                .find(|value| !value.trim().is_empty())
                .unwrap_or("")
                .to_owned(),
            )
        };
        let endpoint = if endpoint.trim().is_empty() {
            "默认 / 托管地址".into()
        } else {
            // An address can itself contain credentials; never display those
            // in a passive summary. The explicit editor still has the original.
            let secrets: Vec<_> = [
                "/auth/OPENAI_API_KEY",
                "/env/GEMINI_API_KEY",
                "/env/ANTHROPIC_AUTH_TOKEN",
                "/env/ANTHROPIC_API_KEY",
                "/env/OPENROUTER_API_KEY",
                "/settings/apiKey",
                "/options/apiKey",
            ]
            .iter()
            .filter_map(|path| settings.pointer(path).and_then(|v| v.as_str()))
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect();
            cc_switch_core::redact_url_for_log_with_secrets(endpoint.trim(), &secrets)
        };
        Self {
            endpoint: clean(&endpoint),
            model: if model.trim().is_empty() {
                "默认模型".into()
            } else {
                clean(&model)
            },
        }
    }
}

/// Human-facing output. Interactive and redirected stdout share the same table
/// so the layout does not change between `provider list` and pipes.
pub(crate) fn terminal_list(
    providers: &[&Provider],
    current: &str,
    app: &AppType,
    width: usize,
    color: bool,
) -> String {
    use std::fmt::Write;
    let paint = |text: &str, code: &str| {
        if color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    };
    let width = width.max(1);
    let mut output = String::new();
    let heading = format!("{} / 供应商 · {} 个", app.as_str(), providers.len());
    writeln!(output, "\n{}", paint(&fit(&heading, width), "1")).unwrap();
    writeln!(output, "{}", paint(&"─".repeat(width.min(72)), "2")).unwrap();
    if providers.is_empty() {
        writeln!(
            output,
            "{}",
            fit("暂无供应商 · 运行 tui 后按 a 新增或 i 导入", width)
        )
        .unwrap();
        return output;
    }

    // 只列当前标记、ID 和名称；模型和地址留给 TUI 详情面板。
    let rows: Vec<(bool, &str, String)> = providers
        .iter()
        .map(|provider| {
            let active = provider.id == current;
            (active, provider.id.as_str(), clean(&provider.name))
        })
        .collect();
    let mark_width = "当前".width();
    // ID 保持完整：它要能被复制进 switch / launch。
    let id_width = rows
        .iter()
        .map(|(_, id, _)| id.width())
        .max()
        .unwrap_or(0)
        .max("ID".width());
    // 三列各占一格内边距，加上内部分隔线和左右边框。
    let fixed = mark_width + id_width + 3 * 3 + 1;
    let name_width = rows
        .iter()
        .map(|(_, _, name)| name.width())
        .max()
        .unwrap_or(0)
        .max("名称".width())
        .min(width.saturating_sub(fixed).max(2));
    let widths = [mark_width, id_width, name_width];
    let divider = |left: &str, middle: &str, right: &str| {
        let mut line = String::from(left);
        for (index, column) in widths.iter().enumerate() {
            line.push_str(&"─".repeat(column + 2));
            line.push_str(if index + 1 == widths.len() {
                right
            } else {
                middle
            });
        }
        line
    };
    let row = |cells: [&str; 3]| {
        let mut line = String::from("│");
        for (cell, column) in cells.iter().zip(widths) {
            line.push(' ');
            line.push_str(&pad(&fit(cell, column), column));
            line.push_str(" │");
        }
        line
    };
    // 框线不套颜色属性：dim 在部分终端里会把横线画成断断续续的虚线。
    writeln!(output, "{}", divider("┌", "┬", "┐")).unwrap();
    writeln!(output, "{}", paint(&row(["当前", "ID", "名称"]), "1")).unwrap();
    writeln!(output, "{}", divider("├", "┼", "┤")).unwrap();
    for (index, (active, id, name)) in rows.iter().enumerate() {
        // 每个供应商之间都用一条实线横线隔开。
        if index > 0 {
            writeln!(output, "{}", divider("├", "┼", "┤")).unwrap();
        }
        let line = row([if *active { "*" } else { "" }, id, name]);
        writeln!(
            output,
            "{}",
            if *active { paint(&line, "1;32") } else { line }
        )
        .unwrap();
    }
    writeln!(output, "{}", divider("└", "┴", "┘")).unwrap();
    writeln!(output).unwrap();
    let hint = if *app == AppType::Agy {
        "切换：provider switch <ID> · 启动：agy launch <ID>"
    } else {
        "切换：provider switch <ID>"
    };
    writeln!(
        output,
        "{}",
        paint(&fit(&format!("{hint} · 交互管理：tui"), width), "2")
    )
    .unwrap();
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_layout_handles_unicode_and_terminal_controls() {
        assert_eq!(pad("中文", 6), "中文  ");
        assert_eq!(fit("中英文标题", 6), "中英…");
        assert_eq!(fit("hello", 0), "");
        assert_eq!(fit("hello", 1), "…");
        assert_eq!(fit("e\u{301}👩‍💻", 3), "e\u{301}👩‍💻");
        for width in 0..15 {
            assert!(fit("中👩‍💻文 very long", width).width() <= width);
        }
        assert!(!clean("name\n\r\t\x1b[31m").chars().any(char::is_control));
    }

    #[test]
    fn summaries_hide_credentials_and_handle_empty_or_invalid_settings() {
        let mut provider = Provider::with_id(
            "test".into(),
            "测试".into(),
            json!({
                "auth": {"OPENAI_API_KEY":"private-key"},
                "config": "model_provider = 'custom'\nmodel = 'demo-model'\n[model_providers.custom]\nbase_url = 'https://user:password@example.com/private-key/v1?token=query-secret#fragment-secret'"
            }),
            None,
        );
        let summary = Summary::new(&provider, &AppType::Codex);
        assert_eq!(summary.model, "demo-model");
        for secret in [
            "user",
            "password",
            "private-key",
            "query-secret",
            "fragment-secret",
        ] {
            assert!(!summary.endpoint.contains(secret));
        }
        assert!(summary.endpoint.contains("example.com/"));
        for config in ["[invalid", "model = ''", ""] {
            provider.settings_config["config"] = json!(config);
            let summary = Summary::new(&provider, &AppType::Codex);
            assert_eq!(summary.model, "默认模型");
            assert_eq!(summary.endpoint, "默认 / 托管地址");
        }
        provider.settings_config =
            json!({"config":{"model":{"name":""}},"env":{"GEMINI_MODEL":"legacy"}});
        assert_eq!(Summary::new(&provider, &AppType::Agy).model, "legacy");
    }

    #[test]
    fn terminal_list_is_a_name_and_id_table() {
        let provider = Provider::with_id(
            "long-id-0123456789-abcdef".into(),
            "中文供应商\nname".into(),
            json!({}),
            None,
        );
        let output = terminal_list(&[&provider], &provider.id, &AppType::Codex, 80, false);
        assert!(output.contains(&provider.id));
        assert!(output.contains("中文供应商 name"));
        assert!(output.lines().any(|line| line.starts_with("│ *")));
        assert!(!output.contains('\x1b'));
        // 模型和地址只在 TUI 详情里出现，列表不再打印。
        assert!(!output.contains("模型"));
        assert!(!output.contains("地址"));
        let output = terminal_list(&[&provider], &provider.id, &AppType::Agy, 80, false);
        assert!(output.lines().any(|line| line.starts_with("│ *")));
        assert!(output.contains("provider switch <ID>"));
        assert!(output.contains("agy launch <ID>"));
    }

    #[test]
    fn providers_are_separated_by_a_solid_rule() {
        let current = Provider::with_id("aaa".into(), "当前".into(), json!({}), None);
        let other = Provider::with_id("bbb".into(), "其它".into(), json!({}), None);
        let output = terminal_list(&[&current, &other], "aaa", &AppType::Codex, 60, false);
        // 表头下一条 + 两个供应商之间一条。
        assert_eq!(
            output.lines().filter(|line| line.starts_with("├─")).count(),
            2,
            "{output}"
        );
        assert!(output.lines().any(|line| line.starts_with("│ *")));
        assert!(!output.contains('\x1b'));
    }

    #[test]
    fn table_keeps_columns_aligned_when_narrow() {
        let provider = Provider::with_id(
            "long-id-0123456789-abcdef".into(),
            "中文供应商名称".into(),
            json!({}),
            None,
        );
        for width in [20, 40, 80, usize::MAX] {
            let output = terminal_list(&[&provider], &provider.id, &AppType::Codex, width, false);
            let lines: Vec<usize> = output
                .lines()
                .filter(|line| line.starts_with(|c| matches!(c, '┌' | '├' | '└' | '│')))
                .map(|line| line.width())
                .collect();
            assert!(lines.len() >= 5, "{width}: {output}");
            assert!(
                lines.windows(2).all(|pair| pair[0] == pair[1]),
                "{width}: {output}"
            );
            assert!(output.contains(&provider.id), "{width}: {output}");
        }
    }
}
