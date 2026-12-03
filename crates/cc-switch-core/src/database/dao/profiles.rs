//! 项目 Profile 数据访问对象
//!
//! profiles 表存放全应用共享的项目实体（供应商/MCP/Skills/Prompt 快照），
//! payload 为原始 JSON 文本（按 app 分槽），解析在 service 层进行。
//! 各应用分组（scope）独立的 current 标记存放于 settings 表（key-value）。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use rusqlite::params;

/// 每个 scope 的 current 标记 key = 前缀 + scope（如 current_profile_id_claude）
const CURRENT_PROFILE_ID_KEY_PREFIX: &str = "current_profile_id_";

const PROFILE_LIST_ORDER: &str = "ORDER BY sort_order IS NULL, sort_order, created_at, id";

fn current_profile_key(scope: &str) -> String {
    format!("{CURRENT_PROFILE_ID_KEY_PREFIX}{scope}")
}

fn pending_profile_key(scope: &str) -> String {
    format!("pending_profile_apply_{scope}")
}

/// 项目 Profile 记录（全应用共享，无所属分组）
#[derive(Debug, Clone)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// 原始 JSON 快照文本（ProfilePayload），解析在 service 层
    pub payload: String,
    pub sort_order: Option<i64>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
}

#[derive(Default, Debug, serde::Serialize)]
pub struct ProfileScopeIds {
    pub claude: Option<String>,
    pub codex: Option<String>,
}

pub struct ProfileListSnapshot<T> {
    pub items: Vec<T>,
    pub current: ProfileScopeIds,
    pub pending: ProfileScopeIds,
}

fn read_profiles(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<Profile>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT id, name, payload, sort_order, created_at, updated_at FROM profiles {PROFILE_LIST_ORDER}"
    ))?;
    let rows = stmt.query_map([], |row| {
        Ok(Profile {
            id: row.get(0)?,
            name: row.get(1)?,
            payload: row.get(2)?,
            sort_order: row.get(3)?,
            created_at: row.get(4)?,
            updated_at: row.get(5)?,
        })
    })?;
    rows.collect()
}

fn read_labels(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT id, name FROM profiles {PROFILE_LIST_ORDER}"
    ))?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

impl Database {
    pub fn get_all_profiles(&self) -> Result<Vec<Profile>, AppError> {
        let conn = lock_conn!(self.conn);
        Ok(read_profiles(&conn)?)
    }

    /// Both UI projections read their list and markers at the same SQLite
    /// revision, including when a different connection commits in between.
    fn profile_snapshot<T>(
        &self,
        read_items: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<Vec<T>>,
    ) -> Result<ProfileListSnapshot<T>, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let items = read_items(&tx)?;
        let keys = [
            current_profile_key("claude"),
            current_profile_key("codex"),
            pending_profile_key("claude"),
            pending_profile_key("codex"),
        ];
        let mut values = {
            let mut stmt =
                tx.prepare_cached("SELECT key, value FROM settings WHERE key IN (?1, ?2, ?3, ?4)")?;
            let rows = stmt.query_map(rusqlite::params_from_iter(&keys), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?
        };
        tx.commit()?;
        Ok(ProfileListSnapshot {
            items,
            current: ProfileScopeIds {
                claude: values.remove(&keys[0]),
                codex: values.remove(&keys[1]),
            },
            pending: ProfileScopeIds {
                claude: values.remove(&keys[2]),
                codex: values.remove(&keys[3]),
            },
        })
    }

    pub fn profile_list_snapshot(&self) -> Result<ProfileListSnapshot<Profile>, AppError> {
        self.profile_snapshot(read_profiles)
    }

    pub fn profile_label_snapshot(
        &self,
    ) -> Result<ProfileListSnapshot<(String, String)>, AppError> {
        self.profile_snapshot(read_labels)
    }

    /// 获取单个项目
    pub fn get_profile(&self, id: &str) -> Result<Option<Profile>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, name, payload, sort_order, created_at, updated_at
                 FROM profiles WHERE id = ?1",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        match stmt.query_row(params![id], |row| {
            Ok(Profile {
                id: row.get(0)?,
                name: row.get(1)?,
                payload: row.get(2)?,
                sort_order: row.get(3)?,
                created_at: row.get(4)?,
                updated_at: row.get(5)?,
            })
        }) {
            Ok(profile) => Ok(Some(profile)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 保存项目（插入或整行替换）
    pub fn save_profile(&self, profile: &Profile) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT OR REPLACE INTO profiles
             (id, name, payload, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                profile.id,
                profile.name,
                profile.payload,
                profile.sort_order,
                profile.created_at,
                profile.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 删除项目，返回是否实际删除了记录
    pub fn delete_profile(&self, id: &str) -> Result<bool, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        let affected = tx
            .execute("DELETE FROM profiles WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "DELETE FROM settings WHERE substr(key, 1, length(?1)) = ?1 AND value = ?2",
            params![CURRENT_PROFILE_ID_KEY_PREFIX, id],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// 读取某分组当前激活的项目 id（未使用项目时为 None）
    pub fn get_current_profile_id(&self, scope: &str) -> Result<Option<String>, AppError> {
        self.get_setting(&current_profile_key(scope))
    }

    /// A durable marker protects snapshots if applying a profile stops midway.
    pub fn get_pending_profile_id(&self, scope: &str) -> Result<Option<String>, AppError> {
        self.get_setting(&pending_profile_key(scope))
    }

    pub fn begin_profile_apply(&self, scope: &str, id: &str) -> Result<(), AppError> {
        self.set_setting(&pending_profile_key(scope), id)
    }

    /// Publish the pointer and completion together. Partial applies retain the
    /// marker even when best-effort semantics advance the current pointer.
    pub fn finish_profile_apply(
        &self,
        scope: &str,
        id: Option<&str>,
        complete: bool,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        match id {
            Some(id) => tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![current_profile_key(scope), id],
            ),
            None => tx.execute(
                "DELETE FROM settings WHERE key = ?1",
                params![current_profile_key(scope)],
            ),
        }
        .map_err(|e| AppError::Database(e.to_string()))?;
        if complete {
            tx.execute(
                "DELETE FROM settings WHERE key = ?1",
                params![pending_profile_key(scope)],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))
    }

    /// 设置某分组当前激活的项目 id；None 表示"不使用项目"（删除 key）
    pub fn set_current_profile_id(&self, scope: &str, id: Option<&str>) -> Result<(), AppError> {
        let key = current_profile_key(scope);
        match id {
            Some(id) => self.set_setting(&key, id),
            None => {
                let conn = lock_conn!(self.conn);
                conn.execute("DELETE FROM settings WHERE key = ?1", params![key])
                    .map_err(|e| AppError::Database(e.to_string()))?;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_completion_and_pending_marker_commit_together() -> Result<(), AppError> {
        let db = Database::memory()?;
        db.set_current_profile_id("claude", Some("old"))?;
        db.begin_profile_apply("claude", "target")?;
        db.begin_profile_apply("codex", "independent")?;
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_profile_completion BEFORE DELETE ON settings
             WHEN OLD.key = 'pending_profile_apply_claude'
             BEGIN SELECT RAISE(ABORT, 'fixture completion failure'); END;",
            )
            .unwrap();
        assert!(db
            .finish_profile_apply("claude", Some("target"), true)
            .is_err());
        assert_eq!(db.get_current_profile_id("claude")?.as_deref(), Some("old"));
        assert_eq!(
            db.get_pending_profile_id("claude")?.as_deref(),
            Some("target")
        );
        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_profile_completion;")
            .unwrap();
        db.finish_profile_apply("claude", Some("target"), false)?;
        assert_eq!(
            db.get_pending_profile_id("claude")?.as_deref(),
            Some("target")
        );
        db.finish_profile_apply("claude", Some("target"), true)?;
        assert_eq!(
            db.get_current_profile_id("claude")?.as_deref(),
            Some("target")
        );
        assert_eq!(db.get_pending_profile_id("claude")?, None);
        assert_eq!(
            db.get_pending_profile_id("codex")?.as_deref(),
            Some("independent")
        );
        Ok(())
    }

    fn sample(id: &str, name: &str, sort_order: Option<i64>) -> Profile {
        Profile {
            id: id.to_string(),
            name: name.to_string(),
            payload: r#"{"providers":{"claude":null,"codex":null}}"#.to_string(),
            sort_order,
            created_at: Some(1_000),
            updated_at: Some(1_000),
        }
    }

    #[test]
    fn selector_labels_match_full_order_without_reading_payload() -> Result<(), AppError> {
        let db = Database::memory()?;
        for (id, order) in [("c", None), ("b", Some(0)), ("a", Some(0))] {
            db.save_profile(&sample(id, id, order))?;
        }
        let expected: Vec<_> = db
            .get_all_profiles()?
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect();
        db.conn
            .lock()
            .unwrap()
            .execute("UPDATE profiles SET payload = zeroblob(1048576)", [])?;
        assert!(db.get_all_profiles().is_err());
        db.set_current_profile_id("codex", Some("b"))?;
        db.begin_profile_apply("claude", "c")?;
        let snapshot = db.profile_label_snapshot()?;
        assert_eq!(snapshot.items, expected);
        assert_eq!(snapshot.current.codex.as_deref(), Some("b"));
        assert_eq!(snapshot.pending.claude.as_deref(), Some("c"));
        assert!(snapshot.current.claude.is_none() && snapshot.pending.codex.is_none());
        Ok(())
    }

    #[test]
    fn test_profile_crud_roundtrip() -> Result<(), AppError> {
        let db = Database::memory()?;

        db.save_profile(&sample("a", "Dev", Some(2)))?;
        db.save_profile(&sample("b", "Draw", Some(1)))?;
        db.save_profile(&sample("c", "Misc", None))?;

        // sort_order 优先，NULL 排最后
        let all = db.get_all_profiles()?;
        assert_eq!(
            all.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "a", "c"]
        );

        let got = db.get_profile("a")?.expect("profile a exists");
        assert_eq!(got.name, "Dev");
        assert!(got.payload.contains("providers"));

        // 整行替换更新
        let mut updated = sample("a", "Dev Renamed", Some(2));
        updated.updated_at = Some(2_000);
        db.save_profile(&updated)?;
        let got = db.get_profile("a")?.expect("profile a exists");
        assert_eq!(got.name, "Dev Renamed");
        assert_eq!(got.updated_at, Some(2_000));

        assert!(db.delete_profile("a")?);
        assert!(!db.delete_profile("a")?);
        assert!(db.get_profile("a")?.is_none());
        Ok(())
    }

    #[test]
    fn test_current_profile_id_is_scoped() -> Result<(), AppError> {
        let db = Database::memory()?;

        assert_eq!(db.get_current_profile_id("claude")?, None);
        assert_eq!(db.get_current_profile_id("codex")?, None);

        // 两个分组的标记互不影响
        db.set_current_profile_id("claude", Some("a"))?;
        db.set_current_profile_id("codex", Some("b"))?;
        assert_eq!(db.get_current_profile_id("claude")?, Some("a".to_string()));
        assert_eq!(db.get_current_profile_id("codex")?, Some("b".to_string()));

        db.set_current_profile_id("claude", None)?;
        assert_eq!(db.get_current_profile_id("claude")?, None);
        assert_eq!(db.get_current_profile_id("codex")?, Some("b".to_string()));

        // 重复清除应幂等
        db.set_current_profile_id("claude", None)?;
        assert_eq!(db.get_current_profile_id("claude")?, None);
        Ok(())
    }

    #[test]
    fn deleting_profile_clears_only_its_current_references_atomically() -> Result<(), AppError> {
        let db = Database::memory()?;
        db.save_profile(&sample("a", "A", None))?;
        db.set_current_profile_id("claude", Some("a"))?;
        db.set_current_profile_id("future-app", Some("a"))?;
        db.set_current_profile_id("codex", Some("b"))?;
        db.set_setting("unrelated", "a")?;
        db.delete_profile("a")?;
        assert_eq!(db.get_current_profile_id("claude")?, None);
        assert_eq!(db.get_current_profile_id("future-app")?, None);
        assert_eq!(db.get_current_profile_id("codex")?.as_deref(), Some("b"));
        assert_eq!(db.get_setting("unrelated")?.as_deref(), Some("a"));
        Ok(())
    }
}
