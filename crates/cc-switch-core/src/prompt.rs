use serde::{Deserialize, Serialize};

/// Read-only catalog entry. Statistics and name checks never load prompt bodies
/// or reconcile the native prompt file as a side effect.
#[derive(Debug, Clone, Serialize)]
pub struct PromptSummary {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    pub id: String,
    pub name: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(rename = "createdAt", skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(rename = "updatedAt", skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptWriteExpectation {
    pub prompt: Option<Prompt>,
    pub file_content: Option<String>,
}

/// The editor's saved selection and native contents from one service operation.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSnapshot {
    pub prompts: indexmap::IndexMap<String, Prompt>,
    pub file_content: Option<String>,
}
