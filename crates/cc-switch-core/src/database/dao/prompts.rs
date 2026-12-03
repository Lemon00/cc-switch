//! 提示词数据访问对象
//!
//! 提供提示词（Prompt）的 CRUD 操作。

use crate::app_config::AppType;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::prompt::{Prompt, PromptSummary};
use indexmap::IndexMap;
use rusqlite::{params, OptionalExtension};

fn db_error(err: rusqlite::Error) -> AppError {
    AppError::Database(err.to_string())
}
fn prompt_changed() -> AppError {
    AppError::Conflict("Prompt changed; reload before trying again".into())
}
fn prompt_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Prompt> {
    Ok(Prompt {
        id: row.get(0)?,
        name: row.get(1)?,
        content: row.get(2)?,
        description: row.get(3)?,
        enabled: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}
fn lookup_prompt(
    conn: &rusqlite::Connection,
    app: &AppType,
    id: &str,
) -> Result<Option<Prompt>, AppError> {
    conn.prepare_cached("SELECT id,name,content,description,enabled,created_at,updated_at FROM prompts WHERE id=?1 AND app_type=?2").map_err(db_error)?.query_row(params![id,app],prompt_row).optional().map_err(db_error)
}

// Single and batch writes share field ordering and null-safe change detection.
// Activating one template must not rewrite every unchanged template or emit
// unnecessary database-change notifications for automatic sync.
const UPSERT_PROMPT: &str = "INSERT INTO prompts (
    id, app_type, name, content, description, enabled, created_at, updated_at
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
ON CONFLICT(id, app_type) DO UPDATE SET
    name = excluded.name,
    content = excluded.content,
    description = excluded.description,
    enabled = excluded.enabled,
    created_at = excluded.created_at,
    updated_at = excluded.updated_at
WHERE prompts.name IS NOT excluded.name
   OR prompts.content IS NOT excluded.content
   OR prompts.description IS NOT excluded.description
   OR prompts.enabled IS NOT excluded.enabled
   OR prompts.created_at IS NOT excluded.created_at
   OR prompts.updated_at IS NOT excluded.updated_at";

fn save_prompt_row(
    statement: &mut rusqlite::Statement<'_>,
    app_type: &AppType,
    prompt: &Prompt,
) -> Result<(), AppError> {
    statement
        .execute(params![
            prompt.id,
            app_type,
            prompt.name,
            prompt.content,
            prompt.description,
            prompt.enabled,
            prompt.created_at,
            prompt.updated_at,
        ])
        .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(id: &str) -> Prompt {
        Prompt {
            id: id.into(),
            name: id.into(),
            content: "  中文\r\n".into(),
            description: None,
            enabled: false,
            created_at: None,
            updated_at: None,
        }
    }

    fn changes(db: &Database) -> i64 {
        db.conn
            .lock()
            .unwrap()
            .query_row("SELECT total_changes()", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn summaries_are_read_only_and_omit_bodies_with_app_isolation() {
        let db = Database::memory().unwrap();
        let mut first = prompt("same");
        first.content = "正文".repeat(100_000);
        db.save_prompt(&AppType::Claude, &first).unwrap();
        first.name = "Other app".into();
        db.save_prompt(&AppType::Codex, &first).unwrap();
        let before = changes(&db);
        let summaries = db.get_prompt_summaries(&AppType::Claude).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries["same"].name, "same");
        let json = serde_json::to_value(summaries).unwrap();
        assert!(json["same"].get("content").is_none());
        assert!(serde_json::to_vec(&json).unwrap().len() < 100);
        assert_eq!(changes(&db), before);
        assert_eq!(
            db.get_prompts(&AppType::Claude).unwrap()["same"].content,
            first.content
        );
    }

    #[test]
    fn batch_prompt_writes_only_change_modified_or_new_rows() {
        let db = Database::memory().unwrap();
        let mut prompts: IndexMap<_, _> = (0..80)
            .map(|index| {
                let id = format!("prompt-{index:02}");
                (id.clone(), prompt(&id))
            })
            .collect();
        db.save_prompts(&AppType::Codex, &prompts).unwrap();
        let before = changes(&db);
        db.save_prompts(&AppType::Codex, &prompts).unwrap();
        db.save_prompt(&AppType::Codex, &prompts["prompt-00"])
            .unwrap();
        assert_eq!(changes(&db), before);
        prompts["prompt-00"].enabled = true;
        prompts["prompt-79"].content = "updated".into();
        prompts.insert("new".into(), prompt("new"));
        db.save_prompts(&AppType::Codex, &prompts).unwrap();
        assert_eq!(changes(&db) - before, 3);
        assert_eq!(db.get_prompts(&AppType::Codex).unwrap(), prompts);
    }

    #[test]
    fn prompt_upsert_preserves_row_identity_and_handles_nullable_fields() {
        let db = Database::memory().unwrap();
        let mut value = prompt("shared");
        db.save_prompt(&AppType::Claude, &value).unwrap();
        db.save_prompt(&AppType::Codex, &value).unwrap();
        let rowid = || -> i64 {
            db.conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT rowid FROM prompts WHERE id = 'shared' AND app_type = 'codex'",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let original_rowid = rowid();
        for present in [true, false] {
            value.description = present.then(|| "".into());
            value.created_at = present.then_some(0);
            value.updated_at = present.then_some(2);
            db.save_prompt(&AppType::Codex, &value).unwrap();
            assert_eq!(db.get_prompts(&AppType::Codex).unwrap()["shared"], value);
            assert_eq!(rowid(), original_rowid);
            assert_eq!(
                db.get_prompts(&AppType::Claude).unwrap()["shared"],
                prompt("shared")
            );
        }
    }

    #[test]
    fn stale_undo_cannot_remove_or_overwrite_an_edited_copy() {
        let db = Database::memory().unwrap();
        let mut created = prompt("copy");
        created.enabled = false;
        let mut edited = created.clone();
        edited.content.push('!');
        let app = AppType::Codex;
        assert!(db
            .save_inactive_if_unselected(&app, &created, Some(None))
            .unwrap());
        db.save_prompt(&app, &edited).unwrap();
        assert!(matches!(
            db.delete_inactive_prompt(&app, "copy", Some(&created)),
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            db.save_inactive_if_unselected(&app, &created, Some(None)),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(db.get_prompts(&app).unwrap()["copy"], edited);
        db.delete_inactive_prompt(&app, "copy", Some(&edited))
            .unwrap();
        assert!(db.get_prompts(&app).unwrap().is_empty());
    }

    #[test]
    fn failed_prompt_batch_rolls_back_prior_updates() {
        let db = Database::memory().unwrap();
        let mut prompts = IndexMap::from([("a".into(), prompt("a")), ("z".into(), prompt("z"))]);
        db.save_prompts(&AppType::Codex, &prompts).unwrap();
        let original = db.get_prompts(&AppType::Codex).unwrap();
        db.conn.lock().unwrap().execute_batch(
            "CREATE TRIGGER reject_prompt BEFORE UPDATE ON prompts WHEN NEW.id = 'z' BEGIN SELECT RAISE(ABORT, 'injected'); END;"
        ).unwrap();
        for prompt in prompts.values_mut() {
            prompt.enabled = true;
        }
        assert!(db.save_prompts(&AppType::Codex, &prompts).is_err());
        assert_eq!(db.get_prompts(&AppType::Codex).unwrap(), original);
    }
}

impl Database {
    /// Profile capture needs a selection, not the bodies of inactive drafts.
    /// Imported libraries can contain several enabled rows: keep the same
    /// stable first selection as get_prompts().values().find(...).
    pub(crate) fn active_prompt_id(&self, app: &AppType) -> Result<Option<String>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn.prepare_cached("SELECT id FROM prompts WHERE app_type = ?1 AND enabled ORDER BY created_at, id LIMIT 1")?;
        Ok(stmt.query_row([app], |row| row.get(0)).optional()?)
    }

    pub fn get_prompt_summaries(
        &self,
        app_type: &AppType,
    ) -> Result<IndexMap<String, PromptSummary>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut statement = conn.prepare_cached(
            "SELECT id, name, enabled FROM prompts WHERE app_type = ?1 ORDER BY created_at ASC, id ASC"
        ).map_err(|e| AppError::Database(e.to_string()))?;
        let rows = statement
            .query_map([app_type], |row| {
                Ok(PromptSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    enabled: row.get(2)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.map(|row| row.map(|summary| (summary.id.clone(), summary)))
            .collect::<Result<_, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    /// Only the selected rows and the target can change during a live projection.
    pub(crate) fn prompt_write_set(
        &self,
        app: &AppType,
        id: &str,
    ) -> Result<IndexMap<String, Prompt>, AppError> {
        self.select_prompts(app, Some(id))
    }

    pub fn get_prompts(&self, app: &AppType) -> Result<IndexMap<String, Prompt>, AppError> {
        self.select_prompts(app, None)
    }

    fn select_prompts(
        &self,
        app: &AppType,
        target: Option<&str>,
    ) -> Result<IndexMap<String, Prompt>, AppError> {
        let conn = lock_conn!(self.conn);
        let sql = if target.is_some() {
            "SELECT id,name,content,description,enabled,created_at,updated_at FROM prompts WHERE app_type=?1 AND (enabled OR id=?2) ORDER BY created_at,id"
        } else {
            "SELECT id,name,content,description,enabled,created_at,updated_at FROM prompts WHERE app_type=?1 ORDER BY created_at,id"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(db_error)?;
        let mut rows = match target {
            Some(id) => stmt.query(params![app, id]),
            None => stmt.query([app]),
        }
        .map_err(db_error)?;
        let mut prompts = IndexMap::new();
        while let Some(row) = rows.next().map_err(db_error)? {
            let prompt = prompt_row(row).map_err(db_error)?;
            prompts.insert(prompt.id.clone(), prompt);
        }
        Ok(prompts)
    }

    /// Rare first activation: compare native text with all saved bodies without
    /// materializing the catalog. Rust trim (not SQLite trim) is intentional.
    pub(crate) fn contains_prompt_text(&self, app: &AppType, text: &str) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare_cached("SELECT content FROM prompts WHERE app_type=?1")
            .map_err(db_error)?;
        let mut rows = stmt.query([app]).map_err(db_error)?;
        while let Some(row) = rows.next().map_err(db_error)? {
            if row.get::<_, String>(0).map_err(db_error)?.trim() == text.trim() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// None (outer) = legacy unconditional write; Some(None) = insert only.
    /// Check and commit in one SQLite transaction, including across processes.
    pub(crate) fn save_inactive_if_unselected(
        &self,
        app: &AppType,
        prompt: &Prompt,
        expected: Option<Option<&Prompt>>,
    ) -> Result<bool, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction().map_err(db_error)?;
        let old = lookup_prompt(&tx, app, &prompt.id)?;
        if expected.is_some_and(|value| value != old.as_ref()) {
            return Err(prompt_changed());
        }
        if old.is_some_and(|value| value.enabled) {
            return Ok(false);
        }
        {
            let mut stmt = tx.prepare_cached(UPSERT_PROMPT).map_err(db_error)?;
            save_prompt_row(&mut stmt, app, prompt)?;
        }
        tx.commit().map_err(db_error)?;
        Ok(true)
    }

    pub(crate) fn delete_inactive_prompt(
        &self,
        app: &AppType,
        id: &str,
        expected: Option<&Prompt>,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction().map_err(db_error)?;
        let current = lookup_prompt(&tx, app, id)?;
        if expected.is_some() && current.as_ref() != expected {
            return Err(prompt_changed());
        }
        if current.is_some_and(|row| row.enabled) {
            return Err(AppError::InvalidInput("无法删除已启用的提示词".into()));
        }
        tx.execute(
            "DELETE FROM prompts WHERE id=?1 AND app_type=?2",
            params![id, app],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    /// 保存提示词
    pub fn save_prompt(&self, app_type: &AppType, prompt: &Prompt) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let mut statement = conn
            .prepare_cached(UPSERT_PROMPT)
            .map_err(|e| AppError::Database(e.to_string()))?;
        save_prompt_row(&mut statement, app_type, prompt)
    }

    pub fn save_prompts(
        &self,
        app_type: &AppType,
        prompts: &IndexMap<String, Prompt>,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let transaction = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        {
            let mut statement = transaction
                .prepare_cached(UPSERT_PROMPT)
                .map_err(|e| AppError::Database(e.to_string()))?;
            for prompt in prompts.values() {
                save_prompt_row(&mut statement, app_type, prompt)?;
            }
        }
        transaction
            .commit()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 删除提示词
    pub fn delete_prompt(&self, app_type: &AppType, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM prompts WHERE id = ?1 AND app_type = ?2",
            params![id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}
