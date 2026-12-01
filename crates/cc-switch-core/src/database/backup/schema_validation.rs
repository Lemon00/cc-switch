//! Validate the structural guarantees used by DAOs, independently of row data.
//!
//! quick_check/foreign_key_check cannot detect a constraint that is absent from
//! the imported schema. Derive requirements from the current DDL after migration
//! instead of maintaining another table/column/constraint allowlist here.

use crate::database::Database;
use crate::error::AppError;
use rusqlite::Connection;
use std::collections::BTreeMap;

pub(super) fn validate_current_schema(conn: &Connection) -> Result<(), AppError> {
    let expected = Connection::open_in_memory()?;
    Database::create_tables_on_conn(&expected)?;
    let mut stmt = expected.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )?;
    let tables = stmt.query_map([], |row| row.get::<_, String>(0))?;
    for table in tables {
        let table = table?;
        let actual = Database::get_table_columns(conn, &table)?;
        for column in Database::get_table_columns(&expected, &table)? {
            if !actual.iter().any(|name| name.eq_ignore_ascii_case(&column)) {
                return Err(AppError::Database(format!(
                    "Database backup is missing required column {table}.{column}"
                )));
            }
        }

        if primary_key(conn, &table)? != primary_key(&expected, &table)? {
            return Err(AppError::Database(format!(
                "Database backup has an incompatible primary key on {table}"
            )));
        }

        let actual_keys = foreign_keys(conn, &table)?;
        for required in foreign_keys(&expected, &table)? {
            if !actual_keys.contains(&required) {
                return Err(AppError::Database(format!(
                    "Database backup is missing a required foreign key on {table}"
                )));
            }
        }

        let actual_indexes = unique_indexes(conn, &table)?;
        for required in unique_indexes(&expected, &table)? {
            if !actual_indexes.contains(&required) {
                return Err(AppError::Database(format!(
                    "Database backup is missing a required unique constraint on {table}"
                )));
            }
        }
    }
    Ok(())
}

fn primary_key(conn: &Connection, table: &str) -> Result<Vec<String>, AppError> {
    let mut stmt =
        conn.prepare("SELECT name FROM pragma_table_info(?1) WHERE pk > 0 ORDER BY pk")?;
    let columns = stmt.query_map([table], |row| {
        Ok(row.get::<_, String>(0)?.to_ascii_lowercase())
    })?;
    Ok(columns.collect::<Result<_, _>>()?)
}

#[derive(Debug, PartialEq, Eq)]
struct ForeignKeyColumn {
    target_table: String,
    from: String,
    to: Option<String>,
    on_update: String,
    on_delete: String,
    match_clause: String,
}

fn foreign_keys(conn: &Connection, table: &str) -> Result<Vec<Vec<ForeignKeyColumn>>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, seq, \"table\", \"from\", \"to\", on_update, on_delete, \"match\"
         FROM pragma_foreign_key_list(?1) ORDER BY id, seq",
    )?;
    let mut rows = stmt.query([table])?;
    let mut keys = BTreeMap::<i64, Vec<ForeignKeyColumn>>::new();
    while let Some(row) = rows.next()? {
        // Keep each compound FK together. Matching its columns independently
        // would also accept separate constraints with different semantics.
        keys.entry(row.get(0)?).or_default().push(ForeignKeyColumn {
            target_table: row.get::<_, String>(2)?.to_ascii_lowercase(),
            from: row.get::<_, String>(3)?.to_ascii_lowercase(),
            to: row
                .get::<_, Option<String>>(4)?
                .map(|s| s.to_ascii_lowercase()),
            on_update: row.get(5)?,
            on_delete: row.get(6)?,
            match_clause: row.get(7)?,
        });
    }
    Ok(keys.into_values().collect())
}

// Index names and column order are not part of a uniqueness guarantee. A
// partial index or a different collation cannot satisfy the canonical one.
type UniqueIndex = Vec<(Option<String>, String)>;

fn unique_indexes(conn: &Connection, table: &str) -> Result<Vec<UniqueIndex>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT name FROM pragma_index_list(?1)
         WHERE \"unique\" = 1 AND partial = 0 AND origin != 'pk'",
    )?;
    let indexes = stmt.query_map([table], |row| row.get::<_, String>(0))?;
    let mut result = Vec::new();
    for index in indexes {
        let mut columns = conn.prepare(
            "SELECT name, coll FROM pragma_index_xinfo(?1) WHERE key = 1 ORDER BY seqno",
        )?;
        let rows = columns.query_map([index?], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?
                    .map(|s| s.to_ascii_lowercase()),
                row.get::<_, String>(1)?.to_ascii_lowercase(),
            ))
        })?;
        let mut signature = rows.collect::<Result<UniqueIndex, _>>()?;
        signature.sort();
        result.push(signature);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        Database::create_tables_on_conn(&conn).unwrap();
        conn
    }

    #[test]
    fn accepts_extra_columns_tables_and_equivalent_unique_indexes() -> Result<(), AppError> {
        let conn = fixture();
        conn.execute_batch(
            "ALTER TABLE settings ADD COLUMN future_metadata TEXT;
             CREATE TABLE future_table (id TEXT PRIMARY KEY);
             DROP INDEX idx_provider_endpoints_unique;
             CREATE UNIQUE INDEX equivalent_endpoints ON provider_endpoints(url, app_type, provider_id);",
        )?;
        validate_current_schema(&conn)
    }

    #[test]
    fn rejects_missing_primary_key_even_when_integrity_checks_pass() -> Result<(), AppError> {
        let conn = fixture();
        conn.execute_batch("DROP TABLE settings; CREATE TABLE settings (key TEXT, value TEXT);")?;
        Database::validate_sqlite_integrity(&conn)?;
        Database::validate_foreign_keys(&conn)?;
        assert!(validate_current_schema(&conn)
            .unwrap_err()
            .to_string()
            .contains("primary key on settings"));
        Ok(())
    }

    #[test]
    fn rejects_missing_or_changed_foreign_key_actions() -> Result<(), AppError> {
        for constraint in [
            "",
            ", FOREIGN KEY(provider_id, app_type) REFERENCES providers(id, app_type) ON DELETE RESTRICT",
        ] {
            let conn = fixture();
            conn.execute_batch(&format!(
                "DROP TABLE provider_endpoints;
                 CREATE TABLE provider_endpoints (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   provider_id TEXT NOT NULL, app_type TEXT NOT NULL, url TEXT NOT NULL,
                   added_at INTEGER {constraint});
                 CREATE UNIQUE INDEX idx_provider_endpoints_unique ON provider_endpoints(provider_id, app_type, url);"
            ))?;
            Database::validate_sqlite_integrity(&conn)?;
            Database::validate_foreign_keys(&conn)?;
            assert!(validate_current_schema(&conn)
                .unwrap_err()
                .to_string()
                .contains("foreign key on provider_endpoints"));
        }
        Ok(())
    }

    #[test]
    fn rejects_indexes_that_do_not_enforce_the_required_uniqueness() -> Result<(), AppError> {
        for index_sql in [
            "CREATE INDEX idx_provider_endpoints_unique ON provider_endpoints(provider_id, app_type, url)",
            "CREATE UNIQUE INDEX idx_provider_endpoints_unique ON provider_endpoints(provider_id, app_type, url) WHERE added_at IS NOT NULL",
            "CREATE UNIQUE INDEX idx_provider_endpoints_unique ON provider_endpoints(provider_id, app_type, url COLLATE NOCASE)",
            "CREATE UNIQUE INDEX idx_provider_endpoints_unique ON provider_endpoints(provider_id, app_type, added_at)",
        ] {
            let conn = fixture();
            conn.execute_batch("DROP INDEX idx_provider_endpoints_unique;")?;
            conn.execute_batch(index_sql)?;
            assert!(validate_current_schema(&conn)
                .unwrap_err()
                .to_string()
                .contains("unique constraint on provider_endpoints"));
        }
        Ok(())
    }
}
