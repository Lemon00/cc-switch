//! Human-readable CLI fallback plus stable, language-neutral renderer messages.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReportText {
    Literal(String),
    Message {
        key: String,
        text: String,
        #[serde(default)]
        params: BTreeMap<String, Value>,
    },
}

impl ReportText {
    pub fn message(key: impl Into<String>, text: impl Into<String>) -> Self {
        Self::Message {
            key: key.into(),
            text: text.into(),
            params: BTreeMap::new(),
        }
    }

    pub fn param(mut self, name: &str, value: impl Into<Value>) -> Self {
        if let Self::Message { params, .. } = &mut self {
            params.insert(name.into(), value.into());
        }
        self
    }

    pub fn text(&self) -> &str {
        match self {
            Self::Literal(text) | Self::Message { text, .. } => text,
        }
    }

    pub fn redacted(&self) -> Self {
        let mut message = self.clone();
        match &mut message {
            Self::Literal(text) => *text = crate::diagnostic_text(text),
            Self::Message { text, params, .. } => {
                *text = crate::diagnostic_text(text);
                for value in params.values_mut() {
                    if let Value::String(text) = value {
                        *text = crate::diagnostic_text(text);
                    }
                }
            }
        }
        message
    }
}

impl std::fmt::Display for ReportText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text())
    }
}

impl From<String> for ReportText {
    fn from(text: String) -> Self {
        Self::Literal(text)
    }
}

impl From<&str> for ReportText {
    fn from(text: &str) -> Self {
        Self::Literal(text.into())
    }
}
