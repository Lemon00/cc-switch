//! Supported client identities shared by persistence and services.
use crate::error::AppError;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppType {
    Claude,
    Codex,
    OpenCode,
    Dsh,
    Agy,
}

/// Native integrations are opt-in. A SQLite-only catalog needs none of these projections.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppCapabilities {
    pub live_providers: bool,
    pub mcp: bool,
    pub skills: bool,
    pub prompts: bool,
    pub local_proxy: bool,
    pub additive: bool,
    pub native_catalog: bool,
}

impl AppType {
    pub const SUPPORTED: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::OpenCode,
        Self::Dsh,
        Self::Agy,
    ];
    pub fn as_str(&self) -> &str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Dsh => "dsh",
            Self::Agy => "agy",
        }
    }
    pub fn capabilities(&self) -> AppCapabilities {
        let native = AppCapabilities {
            live_providers: true,
            mcp: true,
            skills: true,
            prompts: true,
            ..Default::default()
        };
        match self {
            Self::Claude | Self::Codex => AppCapabilities {
                local_proxy: true,
                ..native
            },
            Self::OpenCode => AppCapabilities {
                local_proxy: true,
                additive: true,
                ..native
            },
            Self::Dsh => AppCapabilities {
                local_proxy: true,
                additive: true,
                native_catalog: true,
                ..native
            },
            Self::Agy => AppCapabilities {
                local_proxy: true,
                ..native
            },
        }
    }
    pub fn is_additive_mode(&self) -> bool {
        self.capabilities().additive
    }
    pub fn supports_local_proxy(&self) -> bool {
        self.capabilities().local_proxy
    }
    pub fn has_route_mode(&self) -> bool {
        self.supports_local_proxy()
    }
    pub fn supports_stack(&self) -> bool {
        self.supports_local_proxy()
    }
    pub fn supports_mcp(&self) -> bool {
        self.capabilities().mcp
    }
    pub fn supports_skills(&self) -> bool {
        self.capabilities().skills
    }
    pub fn has_native_provider_catalog(&self) -> bool {
        self.capabilities().native_catalog
    }
    pub fn is_supported(&self) -> bool {
        true
    }
    pub fn all() -> impl Iterator<Item = Self> {
        Self::SUPPORTED.into_iter()
    }

    /// 按设置里的 `appOrder` 排好的全部应用（与前端 `orderAppIds` 同一规则）：保存的 ID
    /// 依次在前，不认识的和重复的忽略；没保存的应用插在默认顺序里它前一个应用之后，
    /// 前面都没有就放最前。
    pub fn ordered(saved: Option<&[String]>) -> Vec<AppType> {
        let mut ordered: Vec<AppType> = Vec::with_capacity(Self::SUPPORTED.len());
        for id in saved.unwrap_or_default() {
            if let Some(app) = Self::SUPPORTED.iter().find(|app| app.as_str() == id) {
                if !ordered.contains(app) {
                    ordered.push(app.clone());
                }
            }
        }
        for (index, app) in Self::SUPPORTED.iter().enumerate() {
            if ordered.contains(app) {
                continue;
            }
            let at = Self::SUPPORTED[..index]
                .iter()
                .rev()
                .find_map(|prev| ordered.iter().position(|o| o == prev))
                .map_or(0, |pos| pos + 1);
            ordered.insert(at, app.clone());
        }
        ordered
    }

    pub fn persisted() -> impl Iterator<Item = Self> {
        Self::all()
    }

    /// Historical identifiers are recognized only for skipping old persistence rows.
    pub fn is_retired(value: &str) -> bool {
        matches!(
            value.trim().to_lowercase().as_str(),
            "claude-desktop"
                | "claude_desktop"
                | "claudedesktop"
                | "gemini"
                | "grokbuild"
                | "grok-build"
                | "grok_build"
                | "grok"
                | "openclaw"
                | "hermes"
                | "pi"
                | "mcode"
                | "kimi"
                | "kimi-code"
                | "omp"
                | "oh-my-pi"
                | "oh_my_pi"
                | "ohmypi"
                | "copilot"
                | "github_copilot"
                | "xai"
                | "xai_oauth"
                | "codebuddy"
                | "workbuddy"
                | "zcode"
                | "qwen"
                | "qoder"
        )
    }
}
impl std::fmt::Display for AppType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for AppType {
    type Err = AppError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "claude" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "opencode" => Ok(Self::OpenCode),
            "dsh" | "deepseek-harness" => Ok(Self::Dsh),
            "agy" | "antigravity" | "antigravity-cli" => Ok(Self::Agy),
            other => Err(AppError::Message(format!(
                "不支持的应用标识: '{other}'。可选值: claude, codex, opencode, dsh, agy。"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_order_ignores_retired_and_duplicate_apps_and_inserts_missing_apps() {
        let saved = ["codex", "kimi", "codex", "claude", "unknown"].map(str::to_owned);
        assert_eq!(
            AppType::ordered(Some(&saved)),
            vec![
                AppType::Codex,
                AppType::OpenCode,
                AppType::Dsh,
                AppType::Agy,
                AppType::Claude
            ]
        );
        assert_eq!(AppType::ordered(None), AppType::SUPPORTED);
        for retired in ["kimi", "gemini", "copilot", "openclaw", "claude-desktop"] {
            assert!(retired.parse::<AppType>().is_err());
        }
    }
}
