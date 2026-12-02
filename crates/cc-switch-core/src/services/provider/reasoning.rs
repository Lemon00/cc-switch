//! Codex proxy reasoning metadata. Editing takes a consistent backup and writes the catalog only.
use crate::{app_config::AppType, database::Database, error::AppError};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Default, PartialEq)]
pub struct ReasoningPatch {
    pub supports_thinking: Option<bool>,
    pub supports_effort: Option<bool>,
    thinking_param: Option<String>,
    effort_param: Option<String>,
    effort_value_mode: Option<String>,
    output_format: Option<String>,
}
impl ReasoningPatch {
    pub fn set_thinking_param(&mut self, value: &str) -> Result<(), String> {
        if !["thinking", "enable_thinking", "reasoning_split", "none"].contains(&value) {
            return Err(concat!(
                "thinking-param 只能是 thinking / enable_thinking / ",
                "reasoning_split / none"
            )
            .to_string());
        }
        self.thinking_param = Some(value.to_owned());
        Ok(())
    }
    pub fn set_effort_param(&mut self, value: &str) -> Result<(), String> {
        if !["reasoning_effort", "reasoning.effort", "none"].contains(&value) {
            return Err(
                "effort-param 只能是 reasoning_effort / reasoning.effort / none".to_string(),
            );
        }
        self.effort_param = Some(value.to_owned());
        Ok(())
    }
    pub fn set_effort_value_mode(&mut self, value: &str) -> Result<(), String> {
        if !["passthrough", "low_high", "deepseek", "openrouter", "zen"].contains(&value) {
            return Err(concat!(
                "effort-value-mode 只能是 passthrough / low_high / deepseek / ",
                "openrouter / zen"
            )
            .to_string());
        }
        self.effort_value_mode = Some(value.to_owned());
        Ok(())
    }
    pub fn set_output_format(&mut self, value: &str) -> Result<(), String> {
        if ![
            "auto",
            "reasoning_content",
            "reasoning",
            "reasoning_details",
            "think_tags",
        ]
        .contains(&value)
        {
            return Err(concat!(
                "output-format 只能是 auto / reasoning_content / reasoning / ",
                "reasoning_details / think_tags"
            )
            .to_string());
        }
        self.output_format = Some(value.to_owned());
        Ok(())
    }
    pub fn apply(self, reasoning: &mut Value) {
        let Self {
            supports_thinking,
            supports_effort,
            thinking_param,
            effort_param,
            effort_value_mode,
            output_format,
        } = self;
        // 库里存的不是对象（比如被手改成 null）时，按空对象重新开始，别在下面索引处 panic。
        if !reasoning.is_object() {
            *reasoning = serde_json::json!({});
        }
        // #8970 解耦：绝不由 effort 派生 thinking；显式 param 优先。
        if let Some(v) = supports_thinking {
            reasoning["supportsThinking"] = serde_json::json!(v);
        }
        if let Some(v) = supports_effort {
            reasoning["supportsEffort"] = serde_json::json!(v);
        }
        if let Some(v) = thinking_param {
            reasoning["thinkingParam"] = serde_json::json!(v);
        } else if supports_thinking == Some(false) {
            reasoning["thinkingParam"] = serde_json::json!("none");
        } else if supports_thinking == Some(true) && reasoning.get("thinkingParam").is_none() {
            reasoning["thinkingParam"] = serde_json::json!("thinking");
        }
        if let Some(v) = effort_param {
            reasoning["effortParam"] = serde_json::json!(v);
        } else if let Some(enabled) = supports_effort {
            if enabled {
                let keep_openrouter = reasoning.get("effortParam").and_then(|v| v.as_str())
                    == Some("reasoning.effort");
                reasoning["effortParam"] = serde_json::json!(if keep_openrouter {
                    "reasoning.effort"
                } else {
                    "reasoning_effort"
                });
            } else {
                reasoning["effortParam"] = serde_json::json!("none");
            }
        }
        if let Some(v) = effort_value_mode {
            reasoning["effortValueMode"] = serde_json::json!(v);
        } else if supports_effort == Some(false) {
            if let Some(obj) = reasoning.as_object_mut() {
                obj.remove("effortValueMode");
            }
        } else if supports_effort == Some(true) && reasoning.get("effortValueMode").is_none() {
            reasoning["effortValueMode"] = serde_json::json!("passthrough");
        }
        if let Some(v) = output_format {
            reasoning["outputFormat"] = serde_json::json!(v);
        }
    }
}

pub struct ReasoningResult {
    pub value: Value,
    pub write: Option<ReasoningWrite>,
}
pub struct ReasoningWrite {
    pub backup: Result<Option<PathBuf>, AppError>,
    pub saved: Result<(), AppError>,
}

pub fn configure(
    db: &Database,
    id: &str,
    patch: ReasoningPatch,
) -> Result<ReasoningResult, String> {
    let mut provider = db
        .get_provider_by_id(id, &AppType::Codex)
        .map_err(|e| format!("读供应商失败: {e}"))?
        .ok_or_else(|| format!("codex 供应商 {id} 不存在"))?;
    let meta = provider.meta.get_or_insert_with(Default::default);
    let mut value = meta
        .codex_chat_reasoning
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| serde_json::json!({}));
    let write = if patch == ReasoningPatch::default() {
        None
    } else {
        patch.apply(&mut value);
        meta.codex_chat_reasoning = Some(serde_json::from_value(value.clone()).map_err(|e| {
            format!("推理参数无法写回供应商 meta（原配置未修改、数据库未写入）: {e}")
        })?);
        let backup = db.backup_database_file();
        let saved = db.save_provider(&AppType::Codex, &provider);
        Some(ReasoningWrite { backup, saved })
    };
    Ok(ReasoningResult { value, write })
}
