//! Per-database change notifications. Persistence does not select cloud backends.
//!
//! Table notifications are conservative dirty signals from SQLite's update hook,
//! not committed domain events: a later rollback can still produce a signal.
//! Observers must not query this connection, and must defer snapshot reads until
//! after the database lock is released. Full replacements emit a separate signal.

pub trait DatabaseChangeObserver: Send + Sync {
    fn table_changed(&self, table: &str);
    fn database_replaced(&self);
}

pub struct NoOpDatabaseChangeObserver;

impl DatabaseChangeObserver for NoOpDatabaseChangeObserver {
    fn table_changed(&self, _table: &str) {}
    fn database_replaced(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    impl DatabaseChangeObserver for Recorder {
        fn table_changed(&self, table: &str) {
            self.0.lock().unwrap().push(table.into());
        }

        fn database_replaced(&self) {
            self.0.lock().unwrap().push("replaced".into());
        }
    }

    #[test]
    fn notifications_belong_to_the_database_instance() {
        let first = Arc::new(Recorder::default());
        let second = Arc::new(Recorder::default());
        let first_db = Database::memory_with_observer(first.clone()).unwrap();
        let second_db = Database::memory_with_observer(second.clone()).unwrap();
        first.0.lock().unwrap().clear();
        second.0.lock().unwrap().clear();

        first_db.set_setting("observer-test", "first").unwrap();
        assert_eq!(*first.0.lock().unwrap(), ["settings"]);
        assert!(second.0.lock().unwrap().is_empty());
        second_db.set_setting("observer-test", "second").unwrap();
        assert_eq!(*second.0.lock().unwrap(), ["settings"]);
        assert_eq!(*first.0.lock().unwrap(), ["settings"]);
        assert_eq!(
            first_db.get_setting("observer-test").unwrap().as_deref(),
            Some("first")
        );
    }

    #[test]
    fn rollback_signals_dirty_tables_but_never_a_completed_replacement() {
        let recorder = Arc::new(Recorder::default());
        let db = Database::memory_with_observer(recorder.clone()).unwrap();
        recorder.0.lock().unwrap().clear();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch("BEGIN; INSERT INTO settings (key, value) VALUES ('rolled-back', 'value'); ROLLBACK;").unwrap();
        }
        assert_eq!(db.get_setting("rolled-back").unwrap(), None);
        assert_eq!(*recorder.0.lock().unwrap(), ["settings"]);
    }

    #[test]
    fn identical_settings_do_not_write_or_notify_but_changed_values_do() {
        let recorder = Arc::new(Recorder::default());
        let db = Database::memory_with_observer(recorder.clone()).unwrap();
        recorder.0.lock().unwrap().clear();
        db.set_setting("common_config_claude", "first").unwrap();
        let changes = || {
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        let before = changes();
        for _ in 0..20 {
            db.set_setting("common_config_claude", "first").unwrap();
        }
        assert_eq!(changes(), before);
        assert_eq!(*recorder.0.lock().unwrap(), ["settings"]);

        db.set_setting("common_config_claude", "second").unwrap();
        assert_eq!(*recorder.0.lock().unwrap(), ["settings", "settings"]);
        assert_eq!(
            db.get_setting("common_config_claude").unwrap().as_deref(),
            Some("second")
        );
    }

    #[test]
    fn setting_update_preserves_row_identity_extra_columns_and_dependents() {
        let db = Database::memory().unwrap();
        db.set_setting("parent", "before").unwrap();
        let row_id: i64 = {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "ALTER TABLE settings ADD COLUMN future_metadata TEXT;
                 UPDATE settings SET future_metadata = 'keep' WHERE key = 'parent';
                 CREATE TABLE setting_reference (
                   key TEXT REFERENCES settings(key) ON DELETE CASCADE);
                 INSERT INTO setting_reference VALUES ('parent');",
            )
            .unwrap();
            conn.query_row(
                "SELECT rowid FROM settings WHERE key = 'parent'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        db.set_setting("parent", "after").unwrap();
        let conn = db.conn.lock().unwrap();
        let stored: (i64, String, String) = conn
            .query_row(
                "SELECT rowid, value, future_metadata FROM settings WHERE key = 'parent'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(stored, (row_id, "after".into(), "keep".into()));
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM setting_reference", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn setting_update_handles_null_and_preserves_previous_value_on_failure() {
        let db = Database::memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "INSERT INTO settings (key, value) VALUES ('nullable', NULL);
             CREATE TRIGGER reject_setting_update BEFORE UPDATE ON settings
             WHEN NEW.key = 'nullable' AND NEW.value = 'reject'
             BEGIN SELECT RAISE(ABORT, 'injected update failure'); END;",
            )
            .unwrap();
        db.set_setting("nullable", "").unwrap();
        assert_eq!(db.get_setting("nullable").unwrap().as_deref(), Some(""));
        assert!(db.set_setting("nullable", "reject").is_err());
        assert_eq!(db.get_setting("nullable").unwrap().as_deref(), Some(""));
        assert!(db.conn.lock().unwrap().is_autocommit());
        db.set_setting("nullable", "later").unwrap();
        assert_eq!(
            db.get_setting("nullable").unwrap().as_deref(),
            Some("later")
        );
    }
}
