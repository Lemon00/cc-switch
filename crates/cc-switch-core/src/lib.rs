//! cc-switch backend core: database, providers, proxy, live writers.
//! No Tauri, no plugins, no WebKit. GUI / CLI / TUI are frontends on top.

/// 前端（GUI / CLI / TUI）沿用官方库根的常用名字，不用改调用点。
pub use crate::app_config::AppType;
pub use crate::database::Database;
pub use crate::proxy::usage::logger::set_cli_usage_recording;
pub use crate::services::ProviderService;
pub use crate::store::AppState;

pub mod agy_config;
pub mod app;
pub mod app_config;
pub mod auth_state;
pub mod background;
pub mod claude_mcp;
pub mod codex_config;
pub mod codex_rollout_file;
pub mod codex_state_db;
mod composition;
pub mod config;
pub mod coordination;
pub mod database;
pub mod dataset;
pub mod dsh_config;
pub mod error;
pub mod events;
pub mod frontend_apps;
pub mod icon;
pub mod jsonc_document;
pub mod live;
pub mod mcp;
pub mod mode;
pub mod model_capabilities;
pub mod model_names;
pub mod opencode_config;
pub mod pricing;
pub mod process_output;
pub mod process_util;
pub mod prompt;
pub mod prompt_files;
pub mod provider;
pub mod provider_identity;
pub mod provider_routing;
pub mod proxy;
pub mod proxy_config;
pub mod runtime_hooks;
pub mod services;
#[cfg(feature = "session-monitor")]
pub mod session_manager;
pub mod settings;
mod settings_lock;
pub mod skill_model;
pub mod startup;
pub mod store;
pub mod sync_utils;
pub mod usage_events;
pub mod usage_script;

/// Run an async future from a synchronous context, without Tauri.
///
/// A fresh OS thread with its own current-thread runtime is used on purpose:
/// this is only called from low-frequency sync paths (provider switch etc.),
/// and it is safe both inside and outside a running tokio runtime, unlike
/// blocking a worker thread.
pub fn block_on<F: std::future::Future + Send>(f: F) -> F::Output
where
    F::Output: Send,
{
    let access = dataset::access();
    std::thread::scope(|s| {
        s.spawn(move || {
            dataset::inherit(access, || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("core block_on runtime")
                    .block_on(f)
            })
        })
        .join()
        .expect("core block_on thread")
    })
}

/// 给日志用的错误文本：去掉 TOML 解析诊断里引用的源码行（`1 | key = "..."` 和它上下的
/// `|`、`^` 标注行）。那一行是用户配置原文，出错的可能正是密钥那一行；行列号和原因留着。
/// （原 GUI lib.rs 的同名函数，核心版。）
pub fn error_for_log(error: &str) -> String {
    error
        .lines()
        .filter(|line| {
            !line
                .trim_start()
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start()
                .starts_with('|')
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const MIN_KNOWN_SECRET_LEN: usize = 8;

/// Shared final boundary for diagnostic sinks and persisted transport errors.
pub fn diagnostic_text(text: &str) -> String {
    static SECRETS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static URLS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let secrets = SECRETS.get_or_init(|| regex::Regex::new(r#"(?i)(?:bearer\s+[^\s\"',;]+|(?:api[_-]?key|access[_-]?token|refresh[_-]?token|authorization|password|secret)(?:\"|')?\s*[:=]\s*(?:\"[^\"]*\"|'[^']*'|(?:(?:bearer|basic)\s+)?[^\s,;]+)|\bsk-[a-zA-Z0-9_-]+)"#).expect("diagnostic secret pattern"));
    let urls = URLS.get_or_init(|| {
        regex::Regex::new(r#"https?://[^\s\"'<>]+"#).expect("diagnostic URL pattern")
    });
    let clean = error_for_log(text);
    let clean = urls.replace_all(&clean, |captures: &regex::Captures<'_>| {
        redact_url_for_log(&captures[0])
    });
    secrets
        .replace_all(&clean, "[REDACTED]")
        .chars()
        .take(4096)
        .collect()
}

pub fn redact_known_secrets(text: &str, known_secrets: &[String]) -> String {
    redact_known_secrets_with_min_length(text, known_secrets, MIN_KNOWN_SECRET_LEN)
}

fn redact_known_secrets_with_min_length(
    text: &str,
    known_secrets: &[String],
    minimum_chars: usize,
) -> String {
    let mut secrets: Vec<&str> = known_secrets
        .iter()
        .map(String::as_str)
        .filter(|secret| secret.chars().count() >= minimum_chars)
        .collect();
    secrets
        .sort_unstable_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    secrets.dedup();
    let mut output = text.to_string();
    for secret in secrets {
        output = output.replace(secret, "[REDACTED]");
    }
    output
}

/// 无 scheme 的裸 authority 形态(如 `user:pass@host/path`)剥掉 userinfo：
/// 仅当 `@` 出现在第一个 `/` 之前时才视为凭据。
fn redact_bare_url(input: &str, origin_only: bool) -> String {
    if input.contains("://") || input.starts_with("//") {
        return "[INVALID URL]".to_string();
    }
    let input = input.split(['?', '#']).next().unwrap_or(input);
    if !url::Url::parse(&format!("https://{input}")).is_ok_and(|url| url.has_host()) {
        return "[INVALID URL]".to_string();
    }
    let authority_end = input.find(['/', '\\']).unwrap_or(input.len());
    let start = input[..authority_end].rfind('@').map_or(0, |at| at + 1);
    let end = if origin_only {
        authority_end
    } else {
        input.len()
    };
    input[start..end].to_string()
}

pub fn redact_url_for_log(url_str: &str) -> String {
    redact_url_for_log_with_secrets(url_str, &[])
}

/// 为日志脱敏 URL：剥掉 userinfo(user:pass@) 与整个 query/fragment，保留
/// scheme/host/port/path 供诊断(如 base_url 配错路径导致 404)，最后再抹掉已知密钥值。
pub fn redact_url_for_log_with_secrets(url_str: &str, known_secrets: &[String]) -> String {
    let scheme_relative = url_str.starts_with("//");
    let parsed = if scheme_relative {
        url::Url::parse(&format!("https:{url_str}"))
    } else {
        url::Url::parse(url_str)
    };

    let sanitized = match parsed {
        Ok(mut url) if url.has_host() => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.set_query(None);
            url.set_fragment(None);
            let rendered = url.as_str();
            if scheme_relative {
                rendered
                    .strip_prefix("https:")
                    .unwrap_or(rendered)
                    .to_string()
            } else {
                rendered.to_string()
            }
        }
        _ => redact_bare_url(url_str, false),
    };

    redact_known_secrets(&sanitized, known_secrets)
}

/// 只保留 `scheme://host:port`，丢掉 path/query/userinfo。用于我们手里没有任何
/// 已知密钥可脱敏 path 的场景——凭据可能整个内嵌在 base_url 的 path 里，此时
/// 记录 path 无法保证不泄漏，只能退回到 origin。
pub fn redact_url_origin_for_log(url_str: &str) -> String {
    let scheme_relative = url_str.starts_with("//");
    let parsed = if scheme_relative {
        url::Url::parse(&format!("https:{url_str}"))
    } else {
        url::Url::parse(url_str)
    };

    match parsed {
        Ok(url) if url.has_host() => {
            let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
            if scheme_relative {
                format!("//{authority}")
            } else {
                format!("{}://{authority}", url.scheme())
            }
        }
        _ => redact_bare_url(url_str, true),
    }
}

pub struct RedactedUrl<'a> {
    url: &'a str,
    known_secrets: &'a [String],
}

impl std::fmt::Display for RedactedUrl<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&redact_url_for_log_with_secrets(
            self.url,
            self.known_secrets,
        ))
    }
}

/// 为日志提供惰性 URL 脱敏包装；只有日志实际输出时才解析和重建 URL。
pub fn url_for_log(url: &str) -> RedactedUrl<'_> {
    RedactedUrl {
        url,
        known_secrets: &[],
    }
}

/// 为持有确切认证材料的调用方提供优先精确匹配、再启发式兜底的 URL 脱敏。
pub fn url_for_log_with_secrets<'a>(url: &'a str, known_secrets: &'a [String]) -> RedactedUrl<'a> {
    RedactedUrl { url, known_secrets }
}

pub fn redact_known_secrets_strict(text: &str, known_secrets: &[String]) -> String {
    redact_known_secrets_with_min_length(text, known_secrets, 1)
}

pub use startup::initialize_common_config_snippets;

#[cfg(test)]
mod log_redaction_tests {
    use super::*;

    #[test]
    fn diagnostic_authorization_redacts_scheme_and_credential() {
        for authorization in [
            "Authorization: Bearer private-token",
            "authorization=Basic cHJpdmF0ZTpwdw==",
            r#""Authorization": "Bearer private-token""#,
            "'Authorization': 'Bearer private-token'",
            "Bearer private-token",
        ] {
            let output = diagnostic_text(&format!(
                "upstream 429: {authorization} api_key=private-key https://user:pass@example.com/path?token=private-query"
            ));
            assert!(output.starts_with("upstream 429:"));
            assert!(output.ends_with("https://example.com/path"));
            for secret in [
                "private-token",
                "private-key",
                "private-query",
                "cHJpdmF0ZTpwdw==",
                "user:pass",
            ] {
                assert!(!output.contains(secret), "credential leaked: {output}");
            }
        }
    }

    #[test]
    fn malformed_urls_never_fall_back_to_logging_credentials() {
        for input in [
            "https://user:secret@bad host/private?key=secret",
            "//user:secret@bad host/private",
            "https://user:secret@[invalid/private",
            "user:secret@bad host/private",
        ] {
            assert_eq!(redact_url_for_log(input), "[INVALID URL]");
            assert_eq!(redact_url_origin_for_log(input), "[INVALID URL]");
        }
    }

    #[test]
    fn bare_urls_keep_diagnostic_paths_only_when_requested() {
        assert_eq!(redact_url_for_log("not-a-url?key=secret"), "not-a-url");
        assert_eq!(
            redact_url_for_log("user:secret@host:8443/private?key=secret"),
            "host:8443/private"
        );
        for input in [
            "host:8443/path-secret?key=secret",
            "user:secret@host:8443/path-secret#secret",
            "host:8443\\path-secret",
        ] {
            assert_eq!(redact_url_origin_for_log(input), "host:8443");
        }
        assert_eq!(
            redact_url_for_log("https://user:secret@host/path?key=secret"),
            "https://host/path"
        );
        assert_eq!(redact_url_origin_for_log("//host/path-secret"), "//host");
    }

    #[test]
    fn overlapping_known_secrets_are_redacted_longest_first() {
        let secrets = vec![
            "secret12".to_string(),
            "secret12-private-suffix".to_string(),
        ];
        assert_eq!(
            redact_known_secrets("secret12-private-suffix secret12", &secrets),
            "[REDACTED] [REDACTED]"
        );
        assert_eq!(
            redact_known_secrets_strict("abc abcdef", &["abc".into(), "abcdef".into()]),
            "[REDACTED] [REDACTED]"
        );
    }
}
#[cfg(test)]
mod test_support;
