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
        let settings = &provider.settings_config;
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
        } else {
            (
                settings
                    .pointer("/env/GOOGLE_GEMINI_BASE_URL")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned(),
                settings
                    .pointer("/config/model/name")
                    .and_then(|v| v.as_str())
                    .filter(|v| !v.trim().is_empty())
                    .or_else(|| {
                        settings
                            .pointer("/env/GEMINI_MODEL")
                            .and_then(|v| v.as_str())
                    })
                    .unwrap_or("")
                    .to_owned(),
            )
        };
        let endpoint = if endpoint.trim().is_empty() {
            "默认 / 托管地址".into()
        } else {
            // An address can itself contain credentials; never display those
            // in a passive summary. The explicit editor still has the original.
            let secrets: Vec<_> = ["/auth/OPENAI_API_KEY", "/env/GEMINI_API_KEY"]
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

/// Human-facing output only. Redirected stdout retains the existing table.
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
    for provider in providers {
        let active = *app != AppType::Agy && provider.id == current;
        let badge = if active { "  [当前]" } else { "" };
        let name = fit(&provider.name, width.saturating_sub(4 + badge.width()));
        writeln!(
            output,
            "{}",
            paint(
                &fit(
                    &format!("  {} {name}{badge}", if active { "●" } else { "○" }),
                    width
                ),
                if active { "1;32" } else { "1" }
            )
        )
        .unwrap();
        let summary = Summary::new(provider, app);
        for (label, value) in [
            ("模型", summary.model.as_str()),
            ("地址", summary.endpoint.as_str()),
        ] {
            writeln!(
                output,
                "{}",
                paint(&fit(&format!("    {label}  {value}"), width), "2")
            )
            .unwrap();
        }
        // Keep IDs intact so they can be copied into switch/launch commands.
        writeln!(output, "    ID    {}\n", clean(&provider.id)).unwrap();
    }
    let hint = if *app == AppType::Agy {
        "启动：agy launch <ID>"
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
    fn terminal_list_preserves_ids_without_color_and_agy_has_no_current_badge() {
        let provider = Provider::with_id(
            "long-id-0123456789-abcdef".into(),
            "中文供应商\nname".into(),
            json!({}),
            None,
        );
        let output = terminal_list(&[&provider], &provider.id, &AppType::Codex, 32, false);
        assert!(output.contains(&provider.id));
        assert!(output.contains("[当前]"));
        assert!(!output.contains('\x1b'));
        assert!(output.contains("中文供应商 name"));
        let output = terminal_list(&[&provider], &provider.id, &AppType::Agy, 80, false);
        assert!(!output.contains("[当前]"));
        assert!(output.contains("agy launch <ID>"));
    }
}
