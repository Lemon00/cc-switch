use super::{Rows, UnreadableEntry};
use crate::app_config::AppType;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::provider::{Provider, ProviderMeta};
use indexmap::IndexMap;
use rusqlite::{params, OptionalExtension};
use std::collections::HashSet;

#[cfg(test)]
#[path = "providers_tests.rs"]
mod tests;

#[path = "providers_row.rs"]
mod row;
pub(super) use row::ProviderRow;

type OmoProviderRow = (
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<usize>,
    Option<String>,
    String,
);

pub(super) const PROVIDER_SELECT: &str = "SELECT id, name, settings_config, website_url, category, created_at, sort_index, notes, icon, icon_color, meta, in_failover_queue FROM providers";

/// Normalize away fields with independent writers (`in_failover_queue`,
/// `meta.custom_endpoints`) and absent/default metadata before comparing an
/// editor's expected snapshot against the stored row.
pub(crate) fn validate_provider_edit_snapshot(
    app: &AppType,
    current: Option<&Provider>,
    expected: Option<&Provider>,
) -> Result<(), AppError> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let snapshot = |provider: &Provider| -> Result<serde_json::Value, AppError> {
        let mut provider = provider.clone();
        provider.in_failover_queue = false;
        let mut meta = provider.meta.take().unwrap_or_default();
        meta.custom_endpoints.clear();
        provider.meta = Some(meta);
        serde_json::to_value(provider).map_err(|e| AppError::Config(e.to_string()))
    };
    let settings_changed = *app == AppType::OpenCode
        && current.is_some_and(|row| {
            !crate::opencode_config::same_provider_settings(
                &expected.id,
                &row.settings_config,
                &expected.settings_config,
            )
        });
    if settings_changed || current.map(snapshot).transpose()?.as_ref() != Some(&snapshot(expected)?)
    {
        return Err(AppError::localized(
            "provider.edit.conflict",
            "供应商在编辑期间已被修改或删除。草稿已保留，请重新打开并核对最新配置后保存。",
            "This provider changed or was deleted while you were editing. Your draft is retained; reopen and review the latest configuration before saving.",
        ));
    }
    Ok(())
}

impl Database {
    /// Detach Codex providers bound to these deleted local accounts, atomically.
    /// Only this device's account IDs are passed in: provider rows sync across
    /// devices, and a row bound to another device's account must stay bound.
    /// Keep raw JSON so unrelated and future metadata survives the update.
    pub fn unbind_codex_managed_accounts(
        &self,
        account_ids: &[String],
    ) -> Result<Vec<String>, AppError> {
        if account_ids.is_empty() {
            return Ok(Vec::new());
        }
        let account_ids: HashSet<_> = account_ids.iter().map(|id| id.trim()).collect();
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, meta, settings_config, category FROM providers
                     WHERE app_type = 'codex'
                     ORDER BY id",
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                })
                .map_err(|e| AppError::Database(e.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Database(e.to_string()))?
        };
        let mut affected = Vec::new();
        for (id, meta_text, settings_text, category) in rows {
            let parse_error = |error: serde_json::Error| {
                AppError::Database(format!("供应商 {id} 配置无效: {error}"))
            };
            let Ok(meta) = serde_json::from_str::<ProviderMeta>(&meta_text) else {
                log::warn!("跳过无法解析 meta 的 Codex 供应商 {id}");
                continue;
            };
            let bound = meta.managed_account_id_for("codex_oauth");
            if !bound.is_some_and(|bound| account_ids.contains(bound.as_str())) {
                continue;
            }
            let mut settings: serde_json::Value =
                serde_json::from_str(&settings_text).map_err(parse_error)?;
            let mut meta_json: serde_json::Value =
                serde_json::from_str(&meta_text).map_err(parse_error)?;
            let mut provider = Provider::with_id(id.clone(), String::new(), settings.clone(), None);
            provider.category = category;
            provider.meta = Some(meta);
            if provider.category.is_none()
                && crate::provider_identity::is_codex_official_provider(&provider)
            {
                provider.category = Some("official".to_string());
            }
            meta_json
                .as_object_mut()
                .ok_or_else(|| AppError::Config(format!("供应商 {id} 的 meta 必须是对象")))?
                .remove("authBinding");
            settings
                .as_object_mut()
                .ok_or_else(|| {
                    AppError::Config(format!("供应商 {id} 的 settings_config 必须是对象"))
                })?
                .insert("auth".to_string(), serde_json::json!({}));
            tx.execute(
                "UPDATE providers SET meta = ?1, settings_config = ?2, category = ?3
                 WHERE app_type = 'codex' AND id = ?4",
                params![
                    meta_json.to_string(),
                    settings.to_string(),
                    provider.category,
                    id
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
            affected.push(id);
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected)
    }

    /// 一行读不出来就整体报错（见 [`super::Rows::into_strict`]）。只展示、不写的地方用
    /// [`Self::get_provider_rows`]。
    pub fn get_all_providers(
        &self,
        app_type: &AppType,
    ) -> Result<IndexMap<String, Provider>, AppError> {
        self.load_providers(app_type, false)?.into_strict()
    }

    /// 能读的供应商照常返回，读不出来的单独列出，不让一行坏数据拖垮整个列表。
    pub fn get_provider_rows(&self, app_type: &AppType) -> Result<Rows<Provider>, AppError> {
        self.load_providers(app_type, false)
    }

    /// 这一行在库里、但存的 JSON 读不出来。
    pub fn get_unreadable_provider(
        &self,
        app_type: &AppType,
        id: &str,
    ) -> Result<Option<UnreadableEntry>, AppError> {
        Ok(self.read_provider(app_type, id)?.and_then(Result::err))
    }

    /// 按 id 读一行，读不出来时放在内层的 `Err` 里：调用方可以把它当成跳过的一项，
    /// 不必让整个操作失败。
    pub fn read_provider(
        &self,
        app_type: &AppType,
        id: &str,
    ) -> Result<Option<Result<Provider, UnreadableEntry>>, AppError> {
        let conn = lock_conn!(self.conn);
        let row = conn
            .query_row(
                &format!("{PROVIDER_SELECT} WHERE id = ?1 AND app_type = ?2"),
                params![id, app_type],
                |row| super::read_row(row, ProviderRow::read),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?;
        drop(conn);
        Ok(row
            .map(|row| row.and_then(ProviderRow::into_entry))
            .filter(|entry| !matches!(entry, Ok(provider) if provider.is_retired_service())))
    }

    /// 库里有没有这一行，不解析它存的 JSON：只问「在不在」的地方（指针校验、种子、
    /// 起名查重）不该因为这一行读不出来就失败。
    pub fn provider_exists(&self, id: &str, app_type: &AppType) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM providers WHERE id = ?1 AND app_type = ?2)",
            params![id, app_type],
            |row| row.get(0),
        )
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 路由只加载故障转移队列；端点一次批量读取，避免每张卡再查一次。
    pub(super) fn load_providers(
        &self,
        app_type: &AppType,
        failover_only: bool,
    ) -> Result<Rows<Provider>, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        let query = if failover_only {
            format!(
                "{PROVIDER_SELECT} WHERE app_type = ?1 AND in_failover_queue = 1
                 ORDER BY COALESCE(sort_index, 999999), id ASC"
            )
        } else {
            format!(
                "{PROVIDER_SELECT} WHERE app_type = ?1
                 ORDER BY COALESCE(sort_index, 999999), created_at ASC, id ASC"
            )
        };
        let mut stmt = tx
            .prepare_cached(&query)
            .map_err(|e| AppError::Database(e.to_string()))?;

        let provider_iter = stmt
            .query_map(params![app_type], |row| {
                super::read_row(row, ProviderRow::read)
            })
            .map_err(|e| AppError::Database(e.to_string()))?;

        let rows = provider_iter
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))?;
        drop(stmt);
        let mut stmt_endpoints = tx
            .prepare_cached(
                "SELECT e.provider_id, e.url, e.added_at
             FROM provider_endpoints e
             INNER JOIN providers p ON p.id = e.provider_id AND p.app_type = e.app_type
             WHERE e.app_type = ?1 AND (?2 = 0 OR p.in_failover_queue = 1)
             ORDER BY e.added_at ASC, e.url ASC",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let endpoints = stmt_endpoints
            .query_map(params![app_type, failover_only], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;

        let endpoints = endpoints
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))?;
        drop(stmt_endpoints);
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        drop(conn);

        // Decode after releasing the shared connection, from the same read snapshot
        // as the endpoint rows. Consume raw strings instead of cloning large JSON.
        let mut providers = IndexMap::new();
        let mut unreadable = Vec::new();
        for row in rows {
            let mut provider = match row.and_then(ProviderRow::into_entry) {
                Ok(provider) => provider,
                Err(entry) => {
                    unreadable.push(entry);
                    continue;
                }
            };
            if provider.is_retired_service() {
                continue;
            }
            if let Some(meta) = &mut provider.meta {
                meta.custom_endpoints.clear();
            }
            providers.insert(provider.id.clone(), provider);
        }

        for (provider_id, url, added_at) in endpoints {
            if let Some(meta) = providers
                .get_mut(&provider_id)
                .and_then(|provider| provider.meta.as_mut())
            {
                meta.custom_endpoints.insert(
                    url.clone(),
                    crate::settings::CustomEndpoint {
                        url,
                        added_at: added_at.unwrap_or(0),
                        last_used: None,
                    },
                );
            }
        }

        Ok(Rows {
            readable: providers,
            unreadable,
        })
    }

    pub fn get_current_provider(&self, app_type: &AppType) -> Result<Option<String>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT id FROM providers WHERE app_type = ?1 AND is_current = 1 LIMIT 1")
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut rows = stmt
            .query(params![app_type])
            .map_err(|e| AppError::Database(e.to_string()))?;

        if let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
            Ok(Some(
                row.get(0).map_err(|e| AppError::Database(e.to_string()))?,
            ))
        } else {
            Ok(None)
        }
    }

    pub fn get_provider_by_id(
        &self,
        id: &str,
        app_type: &AppType,
    ) -> Result<Option<Provider>, AppError> {
        let conn = lock_conn!(self.conn);
        let result = conn.query_row(
            &format!("{PROVIDER_SELECT} WHERE id = ?1 AND app_type = ?2"),
            params![id, app_type],
            ProviderRow::read,
        );
        drop(conn);
        match result {
            Ok(row) => {
                let provider = row
                    .decode()
                    .map_err(|e| AppError::Database(e.to_string()))?;
                Ok((!provider.is_retired_service()).then_some(provider))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 只改排序：一个事务里按 id 更新 `sort_index`，不存在的行跳过。不经整行快照保存，
    /// 和删除、编辑并发时既不会复活删掉的行，也不会盖掉别处刚存的字段。
    pub fn update_provider_sort_indexes(
        &self,
        app_type: &AppType,
        updates: &[(String, usize)],
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        for (id, sort_index) in updates {
            tx.execute(
                "UPDATE providers SET sort_index = ?1 WHERE id = ?2 AND app_type = ?3",
                params![sort_index, id, app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        self.advance_route_revision(app_type);
        Ok(())
    }

    pub fn save_provider(&self, app_type: &AppType, provider: &Provider) -> Result<(), AppError> {
        self.save_providers(app_type, std::slice::from_ref(provider))
    }

    /// Save a provider atomically after verifying its stored row still matches
    /// `expected` inside an `IMMEDIATE` SQLite write transaction. This closes
    /// cross-process TOCTOU races between snapshot comparison and update.
    pub fn save_provider_checked(
        &self,
        app_type: &AppType,
        provider: &Provider,
        expected: Option<&Provider>,
    ) -> Result<(), AppError> {
        let normalized;
        let provider = if *app_type == AppType::OpenCode {
            normalized = Self::normalized_opencode_provider(provider)?;
            &normalized
        } else {
            provider
        };
        provider.validate_service_support()?;
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| AppError::Database(e.to_string()))?;
        Self::check_stored_snapshot(&tx, app_type, &provider.id, expected)?;
        Self::save_provider_in_transaction(&tx, app_type, provider)?;
        tx.commit().map_err(|e| AppError::Database(e.to_string()))
    }

    fn check_stored_snapshot(
        tx: &rusqlite::Transaction<'_>,
        app_type: &AppType,
        id: &str,
        expected: Option<&Provider>,
    ) -> Result<(), AppError> {
        if expected.is_some() {
            let current = match tx.query_row(
                &format!("{PROVIDER_SELECT} WHERE id = ?1 AND app_type = ?2"),
                params![id, app_type],
                ProviderRow::read,
            ) {
                Ok(row) => {
                    let decoded = row
                        .decode()
                        .map_err(|e| AppError::Database(e.to_string()))?;
                    (!decoded.is_retired_service()).then_some(decoded)
                }
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => return Err(AppError::Database(e.to_string())),
            };
            validate_provider_edit_snapshot(app_type, current.as_ref(), expected)?;
        }
        Ok(())
    }

    /// Only undo our own write. A different process may already have edited this card.
    pub(crate) fn rollback_provider_write(
        &self,
        app: &AppType,
        saved: &Provider,
        previous: Option<&Provider>,
    ) -> Result<(), AppError> {
        let normalized;
        let saved = if *app == AppType::OpenCode {
            normalized = Self::normalized_opencode_provider(saved)?;
            &normalized
        } else {
            saved
        };
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::check_stored_snapshot(&tx, app, &saved.id, Some(saved))?;
        if let Some(previous) = previous {
            Self::save_provider_in_transaction(&tx, app, previous)?;
        } else {
            tx.execute(
                "DELETE FROM providers WHERE id=?1 AND app_type=?2",
                params![saved.id, app],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Commit a reconciled catalog together, retaining ordinary save semantics.
    pub fn save_providers(
        &self,
        app_type: &AppType,
        providers: &[Provider],
    ) -> Result<(), AppError> {
        self.save_providers_with_current(app_type, providers, None)
    }

    pub(crate) fn normalized_opencode_provider(provider: &Provider) -> Result<Provider, AppError> {
        if matches!(provider.category.as_deref(), Some("omo") | Some("omo-slim")) {
            return Ok(provider.clone());
        }
        let fragment =
            crate::opencode_config::provider_fragment(&provider.id, &provider.settings_config)?;
        let mut normalized = provider.clone();
        normalized.settings_config = fragment.clone();
        crate::opencode_config::normalize_native_provider_packages(&mut normalized.settings_config);
        crate::opencode_config::validate_native_provider(
            &provider.id,
            &normalized.settings_config,
        )?;
        Ok(normalized)
    }

    pub(crate) fn save_providers_with_current(
        &self,
        app_type: &AppType,
        providers: &[Provider],
        current: Option<&str>,
    ) -> Result<(), AppError> {
        if providers.is_empty() && current.is_none() {
            return Ok(());
        }
        let normalized_providers;
        let providers = if *app_type == AppType::OpenCode {
            normalized_providers = providers
                .iter()
                .map(Self::normalized_opencode_provider)
                .collect::<Result<Vec<_>, AppError>>()?;
            normalized_providers.as_slice()
        } else {
            providers
        };
        for provider in providers {
            provider.validate_service_support()?;
        }
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        for provider in providers {
            Self::save_provider_in_transaction(&tx, app_type, provider)?;
        }
        if let Some(id) = current {
            Self::set_current_in_transaction(&tx, app_type, id)?;
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))
    }

    fn save_provider_in_transaction(
        tx: &rusqlite::Transaction<'_>,
        app_type: &AppType,
        provider: &Provider,
    ) -> Result<(), AppError> {
        let mut meta_clone = provider.meta.clone().unwrap_or_default();
        let endpoints = std::mem::take(&mut meta_clone.custom_endpoints);
        let mut meta_json = serde_json::to_string(&meta_clone)
            .map_err(|e| AppError::Database(format!("Failed to serialize meta: {e}")))?;

        let existing_row: Option<(bool, bool, String, bool)> = match tx.query_row(
            "SELECT id, name, settings_config, website_url, category, created_at, sort_index, notes, icon, icon_color, meta, in_failover_queue, is_current FROM providers WHERE id = ?1 AND app_type = ?2",
            params![provider.id, app_type],
            |row| {
                let current: bool = row.get(12)?;
                let queued: bool = row.get(11)?;
                let stored_meta: String = row.get(10)?;
                let is_retired = ProviderRow::read(row)
                    .ok()
                    .and_then(|decoded| decoded.decode().ok())
                    .is_some_and(|decoded| decoded.is_retired_service());
                Ok((current, queued, stored_meta, is_retired))
            },
        ) {
            Ok(row) => Some(row),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(AppError::Database(e.to_string())),
        };

        let existing = match existing_row {
            Some((_, _, _, true)) => {
                // Hidden retired rows may be replaced by a valid card with the
                // same ID; drop the retired row and its endpoints so the new
                // card does not inherit `is_current` or `in_failover_queue`.
                tx.execute(
                    "DELETE FROM provider_endpoints WHERE provider_id = ?1 AND app_type = ?2",
                    params![provider.id, app_type],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
                tx.execute(
                    "DELETE FROM providers WHERE id = ?1 AND app_type = ?2",
                    params![provider.id, app_type],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
                None
            }
            Some((current, queued, stored_meta, false)) => Some((current, queued, stored_meta)),
            None => None,
        };

        let is_update = existing.is_some();
        let (is_current, in_failover_queue) = match existing {
            Some((current, queued, stored_meta)) => {
                // Metadata contains HashMaps (headers/model routes), whose key
                // order can change after every read. Keep equivalent stored JSON
                // so the no-op UPDATE predicate does not emit a spurious change.
                // Only parse on a byte mismatch; normal refreshes stay cheap.
                if meta_json != stored_meta
                    && matches!(
                        (
                            serde_json::from_str::<serde_json::Value>(&meta_json),
                            serde_json::from_str::<serde_json::Value>(&stored_meta),
                        ),
                        (Ok(new), Ok(old)) if new == old
                    )
                {
                    meta_json = stored_meta;
                }
                (current, queued)
            }
            None => (false, provider.in_failover_queue),
        };

        if is_update {
            // Native-provider list refreshes also pass through this method. An
            // unchanged row must not dirty the database or enqueue cloud sync.
            tx.execute(
                "UPDATE providers SET
                    name = ?1,
                    settings_config = ?2,
                    website_url = ?3,
                    category = ?4,
                    created_at = ?5,
                    sort_index = ?6,
                    notes = ?7,
                    icon = ?8,
                    icon_color = ?9,
                    meta = ?10,
                    is_current = ?11,
                    in_failover_queue = ?12
                WHERE id = ?13 AND app_type = ?14
                  AND (name IS NOT ?1 OR settings_config IS NOT ?2
                       OR website_url IS NOT ?3 OR category IS NOT ?4
                       OR created_at IS NOT ?5 OR sort_index IS NOT ?6
                       OR notes IS NOT ?7 OR icon IS NOT ?8 OR icon_color IS NOT ?9
                       OR meta IS NOT ?10 OR is_current IS NOT ?11
                       OR in_failover_queue IS NOT ?12)",
                params![
                    provider.name,
                    serde_json::to_string(&provider.settings_config).map_err(|e| {
                        AppError::Database(format!("Failed to serialize settings_config: {e}"))
                    })?,
                    provider.website_url,
                    provider.category,
                    provider.created_at,
                    provider.sort_index,
                    provider.notes,
                    provider.icon,
                    provider.icon_color,
                    meta_json,
                    is_current,
                    in_failover_queue,
                    provider.id,
                    app_type,
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
            // Existing endpoint membership has dedicated add/remove commands.
            // Ordinary edits and native refreshes can carry missing or stale
            // metadata; they must never clear or restore endpoint rows.
        } else {
            tx.execute(
                "INSERT INTO providers (
                    id, app_type, name, settings_config, website_url, category,
                    created_at, sort_index, notes, icon, icon_color, meta, is_current, in_failover_queue
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    provider.id,
                    app_type,
                    provider.name,
                    serde_json::to_string(&provider.settings_config)
                        .map_err(|e| AppError::Database(format!("Failed to serialize settings_config: {e}")))?,
                    provider.website_url,
                    provider.category,
                    provider.created_at,
                    provider.sort_index,
                    provider.notes,
                    provider.icon,
                    provider.icon_color,
                    meta_json,
                    is_current,
                    in_failover_queue,
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

            for (url, endpoint) in endpoints {
                tx.execute(
                    "INSERT INTO provider_endpoints (provider_id, app_type, url, added_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![provider.id, app_type, url, endpoint.added_at],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            }
        }

        Ok(())
    }

    /// Replace a provider row under a new ID without exposing an intermediate
    /// duplicate or missing row. Existing endpoint and health references move
    /// with the provider, while its current-state bit is preserved.
    pub fn replace_provider_id(
        &self,
        app_type: &AppType,
        original_id: &str,
        provider: &Provider,
    ) -> Result<(), AppError> {
        self.replace_provider_id_checked(app_type, original_id, provider, None)
    }

    pub(crate) fn replace_provider_id_checked(
        &self,
        app_type: &AppType,
        original_id: &str,
        provider: &Provider,
        expected: Option<&Provider>,
    ) -> Result<(), AppError> {
        if original_id == provider.id {
            return self.save_provider_checked(app_type, provider, expected);
        }
        let normalized;
        let provider = if *app_type == AppType::OpenCode {
            normalized = Self::normalized_opencode_provider(provider)?;
            &normalized
        } else {
            provider
        };
        provider.validate_service_support()?;

        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::check_stored_snapshot(&tx, app_type, original_id, expected)?;

        let (is_current, in_failover_queue) = tx
            .query_row(
                "SELECT is_current, in_failover_queue FROM providers WHERE id = ?1 AND app_type = ?2",
                params![original_id, app_type],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?
            .ok_or_else(|| {
                AppError::Database(format!(
                    "Provider '{original_id}' does not exist in app '{app_type}'"
                ))
            })?;

        let target_exists = tx
            .query_row(
                "SELECT 1 FROM providers WHERE id = ?1 AND app_type = ?2",
                params![provider.id, app_type],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?
            .is_some();
        if target_exists {
            return Err(AppError::Database(format!(
                "Provider '{}' already exists in app '{app_type}'",
                provider.id
            )));
        }

        let mut meta = provider.meta.clone().unwrap_or_default();
        meta.custom_endpoints.clear();
        tx.execute(
            "INSERT INTO providers (
                id, app_type, name, settings_config, website_url, category,
                created_at, sort_index, notes, icon, icon_color, meta,
                is_current, in_failover_queue
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                provider.id,
                app_type,
                provider.name,
                serde_json::to_string(&provider.settings_config).map_err(|e| {
                    AppError::Database(format!("Failed to serialize settings_config: {e}"))
                })?,
                provider.website_url,
                provider.category,
                provider.created_at,
                provider.sort_index,
                provider.notes,
                provider.icon,
                provider.icon_color,
                serde_json::to_string(&meta).map_err(|e| {
                    AppError::Database(format!("Failed to serialize meta: {e}"))
                })?,
                is_current,
                in_failover_queue,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        tx.execute(
            "UPDATE provider_endpoints SET provider_id = ?1 WHERE provider_id = ?2 AND app_type = ?3",
            params![provider.id, original_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "UPDATE provider_health SET provider_id = ?1 WHERE provider_id = ?2 AND app_type = ?3",
            params![provider.id, original_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "DELETE FROM providers WHERE id = ?1 AND app_type = ?2",
            params![original_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_provider(&self, app_type: &AppType, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM providers WHERE id = ?1 AND app_type = ?2",
            params![id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn set_current_provider(&self, app_type: &AppType, id: &str) -> Result<(), AppError> {
        self.save_providers_with_current(app_type, &[], Some(id))
    }

    fn set_current_in_transaction(
        tx: &rusqlite::Transaction<'_>,
        app_type: &AppType,
        id: &str,
    ) -> Result<(), AppError> {
        tx.execute(
            "UPDATE providers SET is_current = 0 WHERE app_type = ?1",
            params![app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        let updated = tx
            .execute(
                "UPDATE providers SET is_current = 1 WHERE id = ?1 AND app_type = ?2",
                params![id, app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        if updated != 1 {
            // 目标行不存在时回滚，避免「全部 is_current=0」的悬空状态。
            return Err(AppError::Message(format!(
                "供应商 {id} 不存在，无法设为当前"
            )));
        }

        Ok(())
    }

    pub fn update_provider_settings_config(
        &self,
        app_type: &AppType,
        provider_id: &str,
        settings_config: &serde_json::Value,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE providers SET settings_config = ?1 WHERE id = ?2 AND app_type = ?3",
            params![
                serde_json::to_string(settings_config).map_err(|e| AppError::Database(format!(
                    "Failed to serialize settings_config: {e}"
                )))?,
                provider_id,
                app_type
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn add_custom_endpoint(
        &self,
        app_type: &AppType,
        provider_id: &str,
        url: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let added_at = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "INSERT OR IGNORE INTO provider_endpoints (provider_id, app_type, url, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![provider_id, app_type, url, added_at],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn remove_custom_endpoint(
        &self,
        app_type: &AppType,
        provider_id: &str,
        url: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM provider_endpoints WHERE provider_id = ?1 AND app_type = ?2 AND url = ?3",
            params![provider_id, app_type, url],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn set_omo_provider_current(
        &self,
        app_type: &AppType,
        provider_id: &str,
        category: &str,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "UPDATE providers SET is_current = 0 WHERE app_type = ?1 AND category = ?2",
            params![app_type, category],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        // OMO ↔ OMO Slim mutually exclusive: deactivate the opposite category
        let opposite = match category {
            "omo" => Some("omo-slim"),
            "omo-slim" => Some("omo"),
            _ => None,
        };
        if let Some(opp) = opposite {
            tx.execute(
                "UPDATE providers SET is_current = 0 WHERE app_type = ?1 AND category = ?2",
                params![app_type, opp],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        let updated = tx
            .execute(
                "UPDATE providers SET is_current = 1 WHERE id = ?1 AND app_type = ?2 AND category = ?3",
                params![provider_id, app_type, category],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        if updated != 1 {
            return Err(AppError::Database(format!(
                "Failed to set {category} provider current: provider '{provider_id}' not found in app '{app_type}'"
            )));
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn is_omo_provider_current(
        &self,
        app_type: &AppType,
        provider_id: &str,
        category: &str,
    ) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        match conn.query_row(
            "SELECT is_current FROM providers
             WHERE id = ?1 AND app_type = ?2 AND category = ?3",
            params![provider_id, app_type, category],
            |row| row.get(0),
        ) {
            Ok(is_current) => Ok(is_current),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    pub fn clear_omo_provider_current(
        &self,
        app_type: &AppType,
        provider_id: &str,
        category: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE providers SET is_current = 0
             WHERE id = ?1 AND app_type = ?2 AND category = ?3",
            params![provider_id, app_type, category],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn clear_omo_category_current(
        &self,
        app_type: &AppType,
        category: &str,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let transaction = conn.transaction()?;
        transaction.execute(
            "UPDATE providers SET is_current = 0 WHERE app_type = ?1 AND category = ?2 AND is_current = 1",
            params![app_type, category],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn get_current_omo_provider(
        &self,
        app_type: &AppType,
        category: &str,
    ) -> Result<Option<Provider>, AppError> {
        let conn = lock_conn!(self.conn);
        let row_data: Result<OmoProviderRow, rusqlite::Error> = conn.query_row(
            "SELECT id, name, settings_config, category, created_at, sort_index, notes, meta
             FROM providers
             WHERE app_type = ?1 AND category = ?2 AND is_current = 1
             LIMIT 1",
            params![app_type, category],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        );

        let (id, name, settings_config_str, _row_category, created_at, sort_index, notes, meta_str) =
            match row_data {
                Ok(v) => v,
                Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
                Err(e) => return Err(AppError::Database(e.to_string())),
            };

        let settings_config = serde_json::from_str(&settings_config_str).map_err(|e| {
            AppError::Database(format!(
                "Failed to parse {category} provider settings_config (provider_id={id}): {e}"
            ))
        })?;
        let meta: crate::provider::ProviderMeta = if meta_str.trim().is_empty() {
            crate::provider::ProviderMeta::default()
        } else {
            serde_json::from_str(&meta_str).map_err(|e| {
                AppError::Database(format!(
                    "Failed to parse {category} provider meta (provider_id={id}): {e}"
                ))
            })?
        };

        let provider = Provider {
            id,
            name,
            settings_config,
            website_url: None,
            category: Some(category.to_string()),
            created_at,
            sort_index,
            notes,
            meta: Some(meta),
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        };
        Ok((!provider.is_retired_service()).then_some(provider))
    }

    /// 判断 providers 表是否为空（全 app_type 一起算）。
    ///
    /// 用于区分"全新安装"和"升级用户"：在启动流程 import/seed 之前调用。
    /// 使用 `EXISTS` 短路查询，比 `COUNT(*)` 在将来表变大时更高效。
    pub fn is_providers_empty(&self) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let exists: bool = conn
            .query_row("SELECT EXISTS(SELECT 1 FROM providers)", [], |row| {
                row.get(0)
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(!exists)
    }

    /// 仅获取指定 app 下所有 provider 的 id 集合。
    ///
    /// 比 `get_all_providers` 轻量得多：只读 id 列、无 endpoint 子查询。
    /// 用于只需要做存在性检查的场景（如 additive 模式的 live 同步去重）。
    pub fn get_provider_ids(&self, app_type: &AppType) -> Result<HashSet<String>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT id FROM providers WHERE app_type = ?1")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![app_type], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut ids = HashSet::new();
        for row in rows {
            ids.insert(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(ids)
    }

    /// 判断指定 app 下是否已存在任意 provider。
    ///
    /// 启动阶段的 live import 需要使用这个更严格的判断：
    /// 只要该 app 已经有任何 provider（包括官方 seed），就不应再自动导入 `default`。
    pub fn has_any_provider_for_app(&self, app_type: &AppType) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM providers WHERE app_type = ?1)",
                params![app_type],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(exists)
    }

    /// 判断指定 app 下是否存在非官方种子的供应商。
    ///
    /// 比 `get_all_providers` 轻量得多：只读 id 列、无 endpoint 子查询、首条命中即返回。
    /// 用于 `import_default_config` 决定是否跳过 live 导入。
    pub fn has_non_official_seed_provider(&self, app_type: &AppType) -> Result<bool, AppError> {
        use crate::database::dao::providers_seed::is_official_seed_id;
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT id FROM providers WHERE app_type = ?1")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = stmt
            .query(params![app_type])
            .map_err(|e| AppError::Database(e.to_string()))?;
        while let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
            let id: String = row.get(0).map_err(|e| AppError::Database(e.to_string()))?;
            if !is_official_seed_id(&id) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Insert only; callers hold an IMMEDIATE transaction across existence,
    /// ordering and insertion so another process cannot overwrite a user row.
    fn insert_official_seed_on_conn(
        conn: &rusqlite::Connection,
        seed: &super::providers_seed::OfficialProviderSeed,
    ) -> Result<bool, AppError> {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM providers WHERE id = ?1 AND app_type = ?2)",
            params![seed.id, seed.app_type],
            |row| row.get(0),
        )?;
        if exists {
            return Ok(false);
        }
        let max: Option<i64> = conn.query_row(
            "SELECT MAX(sort_index) FROM providers WHERE app_type = ?1",
            [&seed.app_type],
            |row| row.get(0),
        )?;
        let sort_index = max
            .unwrap_or(-1)
            .max(-1)
            .checked_add(1)
            .ok_or_else(|| AppError::Database("Provider sort index overflow".into()))?;
        let inserted = conn.execute(
            "INSERT INTO providers
             (id, app_type, name, settings_config, website_url, category,
              icon, icon_color, sort_index, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'official', ?6, ?7, ?8, ?9)
             ON CONFLICT(id, app_type) DO NOTHING",
            params![
                seed.id,
                seed.app_type,
                seed.name,
                seed.settings_config_json,
                seed.website_url,
                seed.icon,
                seed.icon_color,
                sort_index,
                chrono::Utc::now().timestamp_millis()
            ],
        )?;
        Ok(inserted > 0)
    }

    /// Seed missing official providers once, committing the rows and marker
    /// together. Existing rows and explicitly deleted seeds remain untouched.
    pub fn init_default_official_providers(&self) -> Result<usize, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let initialized: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings
             WHERE key = 'official_providers_seeded' AND value IN ('true', '1'))",
            [],
            |row| row.get(0),
        )?;
        if initialized {
            return Ok(0);
        }
        let mut inserted = 0;
        for seed in super::providers_seed::OFFICIAL_SEEDS {
            inserted += usize::from(Self::insert_official_seed_on_conn(&tx, seed)?);
        }
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('official_providers_seeded', 'true')",
            [],
        )?;
        tx.commit()?;
        Ok(inserted)
    }

    /// Ensure one official seed without changing the global initialization
    /// marker or overwriting an existing (possibly customized) provider.
    pub fn ensure_official_seed_by_id(
        &self,
        seed_id: &str,
        app_type: AppType,
    ) -> Result<bool, AppError> {
        let seed = super::providers_seed::OFFICIAL_SEEDS
            .iter()
            .find(|s| s.id == seed_id && s.app_type == app_type)
            .ok_or_else(|| {
                AppError::Database(format!(
                    "unknown official seed: id={seed_id}, app_type={app_type}"
                ))
            })?;
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let inserted = Self::insert_official_seed_on_conn(&tx, seed)?;
        tx.commit()?;
        Ok(inserted)
    }
}

#[cfg(test)]
mod ensure_official_seed_tests {
    use crate::app_config::AppType;
    use crate::database::{Database, CODEX_OFFICIAL_PROVIDER_ID};

    #[test]
    fn ensure_recreates_codex_official_seed_after_deletion() {
        let db = Database::memory().expect("memory db");
        db.init_default_official_providers().expect("seed");
        db.delete_provider(&AppType::Codex, CODEX_OFFICIAL_PROVIDER_ID)
            .expect("delete Codex official");

        let inserted = db
            .ensure_official_seed_by_id(CODEX_OFFICIAL_PROVIDER_ID, AppType::Codex)
            .expect("ensure Codex official");
        assert!(inserted);
        let provider = db
            .get_provider_by_id(CODEX_OFFICIAL_PROVIDER_ID, &AppType::Codex)
            .expect("query")
            .expect("Codex official restored");
        assert_eq!(provider.category.as_deref(), Some("official"));
        assert_eq!(provider.settings_config["auth"], serde_json::json!({}));
    }

    #[test]
    fn ensure_rejects_seed_app_type_mismatch() {
        let db = Database::memory().expect("memory db");
        let result = db.ensure_official_seed_by_id(CODEX_OFFICIAL_PROVIDER_ID, AppType::Claude);
        assert!(result.is_err(), "(id, app_type) mismatch should be Err");
    }
}
