//! 故障转移队列 DAO
//!
//! 管理代理模式下的故障转移队列（基于 providers 表的 in_failover_queue 字段）

use super::providers::{ProviderRow, PROVIDER_SELECT};
use crate::app_config::AppType;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::provider::Provider;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

/// 故障转移队列条目（简化版，用于前端展示）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailoverQueueItem {
    pub provider_id: String,
    pub provider_name: String,
    pub sort_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_notes: Option<String>,
}

impl Database {
    /// Reorder exactly the current queue in one transaction. A stale list must
    /// not remove a member another frontend just added.
    pub fn reorder_failover_queue(&self, app: &AppType, ids: &[String]) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let existing: std::collections::BTreeSet<String> = {
            let mut stmt =
                tx.prepare("SELECT id FROM providers WHERE app_type=?1 AND in_failover_queue=1")?;
            let rows = stmt
                .query_map([app], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            rows
        };
        let requested: std::collections::BTreeSet<_> = ids.iter().cloned().collect();
        if requested.len() != ids.len() || existing != requested {
            return Err(AppError::Message(
                "Queue changed or contains duplicate/unknown IDs; refresh before reordering".into(),
            ));
        }
        for (index, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE providers SET sort_index=?3 WHERE app_type=?1 AND id=?2",
                rusqlite::params![app, id, index],
            )?;
        }
        tx.commit()?;
        self.advance_route_revision(app);
        Ok(())
    }
    /// 获取故障转移队列（按 sort_index 排序）
    pub fn get_failover_queue(
        &self,
        app_type: &AppType,
    ) -> Result<Vec<FailoverQueueItem>, AppError> {
        self.project_failover_queue(app_type, |item, _| item)
    }

    /// Use the same ordered rows for display and eligibility. An unreadable
    /// configuration is not evidence that a member should be pruned.
    pub(crate) fn project_failover_queue<T>(
        &self,
        app_type: &AppType,
        project: impl Fn(FailoverQueueItem, Option<&Provider>) -> T,
    ) -> Result<Vec<T>, AppError> {
        let rows = {
            let conn = lock_conn!(self.conn);
            let mut stmt = conn.prepare_cached(&format!(
                "{PROVIDER_SELECT} WHERE app_type = ?1 AND in_failover_queue = 1
                 ORDER BY COALESCE(sort_index, 999999), id ASC"
            ))?;
            let rows = stmt.query_map([app_type], |row| {
                Ok((
                    FailoverQueueItem {
                        provider_id: row.get(0)?,
                        provider_name: row.get(1)?,
                        sort_index: row.get(6)?,
                        provider_notes: row.get(7)?,
                    },
                    ProviderRow::read(row).ok(),
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(rows
            .into_iter()
            .filter_map(|(item, raw)| {
                let provider = raw.and_then(|raw| raw.decode().ok());
                if provider.as_ref().is_some_and(Provider::is_retired_service) {
                    return None;
                }
                Some(project(item, provider.as_ref()))
            })
            .collect())
    }

    /// 获取故障转移队列中的供应商（完整 Provider 信息，与队列的排序一致）
    pub fn get_failover_providers(&self, app_type: &AppType) -> Result<Vec<Provider>, AppError> {
        // 路由不写库：一个成员读不出来就跳过它，用其余成员照常转发。
        Ok(self
            .load_providers(app_type, true)?
            .into_readable("故障转移队列")
            .into_values()
            .collect())
    }

    pub(crate) fn get_strict_failover_members(
        &self,
        app: &AppType,
    ) -> Result<indexmap::IndexMap<String, Provider>, AppError> {
        self.load_providers(app, true)?.into_strict()
    }

    /// Only touch the two routing flags. On enable, an optional initial queue
    /// member and the flags commit or roll back together, including on replay.
    pub(crate) fn commit_failover_flags(
        &self,
        app: &AppType,
        proxy_enabled: bool,
        target: Option<(&str, bool)>,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let previous: bool = tx.query_row(
            "SELECT auto_failover_enabled FROM proxy_config WHERE app_type = ?1",
            [app],
            |row| row.get(0),
        )?;
        if let Some((id, seed)) = target {
            let queued: Option<bool> = tx
                .query_row(
                    "SELECT in_failover_queue FROM providers WHERE app_type = ?1 AND id = ?2",
                    rusqlite::params![app, id],
                    |row| row.get(0),
                )
                .optional()?;
            match queued {
                Some(true) => {}
                Some(false) if seed => {
                    tx.execute(
                        "UPDATE providers SET in_failover_queue = 1 WHERE app_type = ?1 AND id = ?2",
                        rusqlite::params![app, id],
                    )?;
                }
                // An external edit removed the target. Replaying cannot make it
                // eligible again without overriding that edit.
                Some(false) => {
                    return Err(AppError::localized(
                        "failover.target_removed",
                        format!("故障转移队列已移除 {id}"),
                        format!("Failover target {id} was removed from the queue"),
                    ))
                }
                None => return Err(AppError::InvalidInput(format!("供应商不存在: {id}"))),
            }
        }
        let enabled = target.is_some();
        tx.execute(
            "UPDATE proxy_config SET enabled = ?2, auto_failover_enabled = ?3, updated_at = datetime('now')
             WHERE app_type = ?1 AND (enabled != ?2 OR auto_failover_enabled != ?3)",
            rusqlite::params![app, proxy_enabled, enabled],
        )?;
        tx.commit()?;
        if previous != enabled {
            self.advance_route_revision(app);
        }
        Ok(())
    }

    /// 添加供应商到故障转移队列
    pub fn add_to_failover_queue(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        let changed = conn
            .execute(
                "UPDATE providers SET in_failover_queue = 1
             WHERE id = ?1 AND app_type = ?2 AND in_failover_queue = 0",
                rusqlite::params![provider_id, app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        if changed > 0 {
            self.advance_route_revision(app_type);
        }

        Ok(())
    }

    /// 从故障转移队列中移除供应商
    pub fn remove_from_failover_queue(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let transaction = conn
            .transaction()
            .map_err(|error| AppError::Database(error.to_string()))?;

        // 1. 从队列中移除
        let removed = transaction
            .execute(
                "UPDATE providers SET in_failover_queue = 0
                 WHERE id = ?1 AND app_type = ?2 AND in_failover_queue = 1",
                rusqlite::params![provider_id, app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        // 2. 清除该供应商的健康状态（退出队列后不再需要健康监控）
        transaction
            .execute(
                "DELETE FROM provider_health WHERE provider_id = ?1 AND app_type = ?2",
                rusqlite::params![provider_id, app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        transaction
            .commit()
            .map_err(|error| AppError::Database(error.to_string()))?;

        if removed > 0 {
            self.advance_route_revision(app_type);
        }

        log::info!("已从故障转移队列移除供应商 {provider_id} ({app_type}), 并清除其健康状态");

        Ok(())
    }

    /// 清空故障转移队列
    pub fn clear_failover_queue(&self, app_type: &AppType) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        let changed = conn
            .execute(
                "UPDATE providers SET in_failover_queue = 0 WHERE app_type = ?1",
                [app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        if changed > 0 {
            self.advance_route_revision(app_type);
        }

        Ok(())
    }

    /// 检查供应商是否在故障转移队列中
    pub fn is_in_failover_queue(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);

        let in_queue: bool = conn
            .query_row(
                "SELECT in_failover_queue FROM providers WHERE id = ?1 AND app_type = ?2",
                rusqlite::params![provider_id, app_type],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| AppError::Database(error.to_string()))?
            .unwrap_or(false);

        Ok(in_queue)
    }

    /// 获取可添加到故障转移队列的供应商（不在队列中的）
    pub fn get_available_providers_for_failover(
        &self,
        app_type: &AppType,
    ) -> Result<Vec<Provider>, AppError> {
        let all_providers = self
            .get_provider_rows(app_type)?
            .into_readable("可加入故障转移队列的供应商");

        let available: Vec<Provider> = all_providers
            .into_values()
            .filter(|p| !p.in_failover_queue)
            .collect();

        Ok(available)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn queue_removal_rolls_back_when_health_cleanup_fails() {
        let db = Database::memory().unwrap();
        let provider = Provider::with_id("test".into(), "test".into(), json!({}), None);
        db.save_provider(&AppType::Claude, &provider).unwrap();
        db.add_to_failover_queue(&AppType::Claude, "test").unwrap();
        db.conn.lock().unwrap().execute_batch(
            "INSERT INTO provider_health (provider_id, app_type, updated_at) VALUES ('test', 'claude', '2026-11-23');
             CREATE TRIGGER reject_health_delete BEFORE DELETE ON provider_health
             BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
        ).unwrap();
        assert!(db
            .remove_from_failover_queue(&AppType::Claude, "test")
            .is_err());
        assert!(db.is_in_failover_queue(&AppType::Claude, "test").unwrap());
        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_health_delete")
            .unwrap();
        db.remove_from_failover_queue(&AppType::Claude, "test")
            .unwrap();
        assert!(!db.is_in_failover_queue(&AppType::Claude, "test").unwrap());
    }

    #[test]
    fn queue_lookup_distinguishes_missing_rows_from_database_errors() {
        let db = Database::memory().unwrap();
        assert!(!db
            .is_in_failover_queue(&AppType::Claude, "missing")
            .unwrap());
        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE providers")
            .unwrap();
        assert!(db
            .is_in_failover_queue(&AppType::Claude, "missing")
            .is_err());
    }

    #[test]
    fn provider_loading_preserves_list_and_queue_order_with_app_local_endpoints() {
        let db = Database::memory().unwrap();
        for (id, created_at, queued) in [("b", 1, true), ("a", 2, true), ("outside", 0, false)] {
            let mut provider =
                Provider::with_id(id.to_string(), id.to_string(), json!({"model": id}), None);
            provider.sort_index = Some(1);
            provider.created_at = Some(created_at);
            provider.in_failover_queue = queued;
            db.save_provider(&AppType::Claude, &provider).unwrap();
            db.add_custom_endpoint(&AppType::Claude, id, &format!("https://{id}.example.com"))
                .unwrap();
        }
        let other_app = Provider::with_id("a".into(), "other app".into(), json!({}), None);
        db.save_provider(&AppType::Codex, &other_app).unwrap();
        db.add_custom_endpoint(&AppType::Codex, "a", "https://codex.example.com")
            .unwrap();

        let all = db.get_all_providers(&AppType::Claude).unwrap();
        assert_eq!(
            all.keys().map(String::as_str).collect::<Vec<_>>(),
            ["outside", "b", "a"]
        );
        let queued = db.get_failover_providers(&AppType::Claude).unwrap();
        let queue = db.get_failover_queue(&AppType::Claude).unwrap();
        assert_eq!(
            queued.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            queue
                .iter()
                .map(|p| p.provider_id.as_str())
                .collect::<Vec<_>>()
        );
        assert_eq!(queued[0].id, "a");
        assert_eq!(queued[1].id, "b");
        for provider in &queued {
            let meta = provider.meta.as_ref().unwrap();
            let url = format!("https://{}.example.com", provider.id);
            assert_eq!(meta.custom_endpoints.len(), 1);
            assert_eq!(meta.custom_endpoints[&url].url, url);
            assert!(meta.custom_endpoints[&url].added_at > 0);
            assert_eq!(
                provider.settings_config["model"].as_str(),
                Some(provider.id.as_str())
            );
            assert!(provider.in_failover_queue);
            let listed = &all[&provider.id].meta.as_ref().unwrap().custom_endpoints;
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[&url].url, url);
            assert_eq!(listed[&url].added_at, meta.custom_endpoints[&url].added_at);
        }
    }
}
