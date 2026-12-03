//! 统一供应商 (Universal Provider) DAO
//!
//! 提供统一供应商的 CRUD 操作。

use crate::database::{lock_conn, to_json_string, Database};
use crate::error::AppError;
use crate::provider::UniversalProvider;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// 统一供应商的 Settings Key
const UNIVERSAL_PROVIDERS_KEY: &str = "universal_providers";

fn invalid_catalog(error: serde_json::Error) -> AppError {
    AppError::Database(format!("解析统一供应商数据失败: {error}"))
}

/// Apply only the changes visible to this client. Siblings and unknown object
/// keys stay raw; removing a previously known optional field really clears it.
fn apply_known_changes(raw: &mut Value, before: &Value, after: &Value) {
    if before == after {
        return;
    }
    if let (Some(raw), Some(before), Some(after)) =
        (raw.as_object_mut(), before.as_object(), after.as_object())
    {
        for key in before.keys().filter(|key| !after.contains_key(*key)) {
            raw.remove(key);
        }
        for (key, next) in after {
            if let (Some(old), Some(stored)) = (before.get(key), raw.get_mut(key)) {
                apply_known_changes(stored, old, next);
            } else if before.get(key) != Some(next) {
                raw.insert(key.clone(), next.clone());
            }
        }
    } else {
        *raw = after.clone();
    }
}

impl Database {
    /// 获取所有统一供应商
    pub fn get_all_universal_providers(
        &self,
    ) -> Result<HashMap<String, UniversalProvider>, AppError> {
        self.get_setting(UNIVERSAL_PROVIDERS_KEY)?
            .map(|raw| serde_json::from_str(&raw).map_err(invalid_catalog))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    /// 获取单个统一供应商
    pub fn get_universal_provider(&self, id: &str) -> Result<Option<UniversalProvider>, AppError> {
        let providers = self.get_all_universal_providers()?;
        Ok(providers.get(id).cloned())
    }

    /// 保存统一供应商（添加或更新）
    pub fn save_universal_provider(&self, provider: &UniversalProvider) -> Result<(), AppError> {
        self.mutate_universal_providers(|providers| {
            let next = serde_json::to_value(provider).map_err(invalid_catalog)?;
            if let Some(raw) = providers.get_mut(&provider.id) {
                let old = UniversalProvider::deserialize(&*raw).map_err(invalid_catalog)?;
                let old = serde_json::to_value(old).map_err(invalid_catalog)?;
                apply_known_changes(raw, &old, &next);
            } else {
                providers.insert(provider.id.clone(), next);
            }
            Ok(())
        })
    }

    /// 删除统一供应商
    pub fn delete_universal_provider(&self, id: &str) -> Result<bool, AppError> {
        let mut existed = false;
        self.mutate_universal_providers(|providers| {
            existed = providers.remove(id).is_some();
            Ok(())
        })?;
        Ok(existed)
    }

    /// 在同一事务内读改写 settings.universal_providers，避免并发 Lost Update。
    fn mutate_universal_providers(
        &self,
        mutate: impl FnOnce(&mut Map<String, Value>) -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        let mut guard = lock_conn!(self.conn);
        let conn = guard
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare("SELECT value FROM settings WHERE key = ?")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let raw: Option<String> = match stmt.query_row([UNIVERSAL_PROVIDERS_KEY], |row| row.get(0))
        {
            Ok(value) => Some(value),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => {
                return Err(AppError::Database(format!("读取统一供应商数据失败: {e}")));
            }
        };
        drop(stmt);
        let mut providers: Map<String, Value> = match raw {
            Some(json) => serde_json::from_str(&json)
                .map_err(|e| AppError::Database(format!("解析统一供应商数据失败: {e}")))?,
            None => Map::new(),
        };
        // Keep the previous strict validation (including for delete), but never
        // serialize those typed views over untouched records.
        for row in providers.values() {
            UniversalProvider::deserialize(row).map_err(invalid_catalog)?;
        }
        mutate(&mut providers)?;
        let json = to_json_string(&providers)?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
            [UNIVERSAL_PROVIDERS_KEY, &json],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        conn.commit().map_err(|e| AppError::Database(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn universal_provider_edit_and_delete_preserve_extensions() {
        let db = Database::memory().unwrap();
        let row = |id| json!({"id":id,"name":id,"providerType":"custom","baseUrl":"","apiKey":"", "notes":"clear", "future":{"version":2}, "apps":{"codex":true,"newApp":true},"models":{"codex":{"model":"old","futureLimit":77}}});
        let sibling = row("a");
        let input = json!({"a":sibling,"b":row("b")});
        db.set_setting(UNIVERSAL_PROVIDERS_KEY, &input.to_string())
            .unwrap();
        let mut edit = db.get_universal_provider("b").unwrap().unwrap();
        edit.name = "Edited".into();
        edit.notes = None;
        edit.apps.codex = false;
        edit.models.codex.as_mut().unwrap().model = Some("new".into());
        db.save_universal_provider(&edit).unwrap();
        let read = || {
            serde_json::from_str::<Value>(
                &db.get_setting(UNIVERSAL_PROVIDERS_KEY).unwrap().unwrap(),
            )
            .unwrap()
        };
        let mut expected = input.clone();
        let b = &mut expected["b"];
        b["name"] = json!("Edited");
        b.as_object_mut().unwrap().remove("notes");
        b["apps"]["codex"] = json!(false);
        b["models"]["codex"]["model"] = json!("new");
        assert_eq!(read(), expected);
        assert!(db.delete_universal_provider("b").unwrap());
        assert_eq!(read(), json!({"a":sibling}));
    }

    #[test]
    fn universal_provider_mutation_never_replaces_a_corrupt_catalog() {
        let db = Database::memory().unwrap();
        for raw in ["{", "[]", r#"{"bad":{"apps":false}}"#] {
            db.set_setting(UNIVERSAL_PROVIDERS_KEY, raw).unwrap();
            assert!(db.delete_universal_provider("bad").is_err());
            assert_eq!(
                db.get_setting(UNIVERSAL_PROVIDERS_KEY).unwrap().as_deref(),
                Some(raw)
            );
        }
    }
}
