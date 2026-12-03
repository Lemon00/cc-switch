//! Owned database rows separate SQLite access from potentially expensive JSON decoding.

use super::super::UnreadableEntry;
use crate::provider::{Provider, ProviderMeta};

pub(in crate::database::dao) struct ProviderRow {
    id: String,
    name: String,
    settings: String,
    website_url: Option<String>,
    category: Option<String>,
    created_at: Option<i64>,
    sort_index: Option<usize>,
    notes: Option<String>,
    icon: Option<String>,
    icon_color: Option<String>,
    meta: String,
    in_failover_queue: bool,
}

impl ProviderRow {
    /// Column order is defined by `PROVIDER_SELECT`.
    pub(in crate::database::dao) fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            name: row.get(1)?,
            settings: row.get(2)?,
            website_url: row.get(3)?,
            category: row.get(4)?,
            created_at: row.get(5)?,
            sort_index: row.get(6)?,
            notes: row.get(7)?,
            icon: row.get(8)?,
            icon_color: row.get(9)?,
            meta: row.get(10)?,
            in_failover_queue: row.get(11)?,
        })
    }

    pub(in crate::database::dao) fn decode(self) -> rusqlite::Result<Provider> {
        fn json<T: serde::de::DeserializeOwned>(
            raw: &str,
            id: &str,
            index: usize,
            column: &str,
        ) -> rusqlite::Result<T> {
            serde_json::from_str(raw).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    index,
                    rusqlite::types::Type::Text,
                    format!("供应商 {id} 的 {column} 无法解析，已保持原样未改动: {error}").into(),
                )
            })
        }
        Ok(Provider {
            settings_config: json(&self.settings, &self.id, 2, "settings_config")?,
            meta: Some(json::<ProviderMeta>(&self.meta, &self.id, 10, "meta")?),
            id: self.id,
            name: self.name,
            website_url: self.website_url,
            category: self.category,
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes,
            icon: self.icon,
            icon_color: self.icon_color,
            in_failover_queue: self.in_failover_queue,
        })
    }

    pub(super) fn into_entry(self) -> Result<Provider, UnreadableEntry> {
        let id = self.id.clone();
        let name = self.name.clone();
        self.decode().map_err(|error| {
            let error = match error {
                rusqlite::Error::FromSqlConversionFailure(_, _, error) => error.to_string(),
                error => error.to_string(),
            };
            UnreadableEntry { id, name, error }
        })
    }
}
