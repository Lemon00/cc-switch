//! 提示词数据访问对象
//!
//! 提供提示词（Prompt）的 CRUD 操作。

use crate::app_config::AppType;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::prompt::{Prompt, PromptSummary};
use indexmap::IndexMap;
use rusqlite::params;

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

    /// 获取指定应用类型的所有提示词
    pub fn get_prompts(&self, app_type: &AppType) -> Result<IndexMap<String, Prompt>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, name, content, description, enabled, created_at, updated_at
             FROM prompts WHERE app_type = ?1
             ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        let prompt_iter = stmt
            .query_map(params![app_type], |row| {
                let id: String = row.get(0)?;
                let name: String = row.get(1)?;
                let content: String = row.get(2)?;
                let description: Option<String> = row.get(3)?;
                let enabled: bool = row.get(4)?;
                let created_at: Option<i64> = row.get(5)?;
                let updated_at: Option<i64> = row.get(6)?;

                Ok((
                    id.clone(),
                    Prompt {
                        id,
                        name,
                        content,
                        description,
                        enabled,
                        created_at,
                        updated_at,
                    },
                ))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut prompts = IndexMap::new();
        for prompt_res in prompt_iter {
            let (id, prompt) = prompt_res.map_err(|e| AppError::Database(e.to_string()))?;
            prompts.insert(id, prompt);
        }
        Ok(prompts)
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
