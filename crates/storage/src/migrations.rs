use rusqlite::Connection;

use crate::error::StorageError;

pub const LATEST_SCHEMA_VERSION: i64 = 1;

const MIGRATION_0001: &str = include_str!("../../../migrations/0001_init.sql");

/// Apply embedded versioned SQL migrations idempotently inside a transaction.
pub fn run_migrations(conn: &mut Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL
        );",
    )?;

    let current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |r| r.get(0),
    )?;

    if current < 1 {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATION_0001)?;
        tx.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (1, datetime('now'))",
            [],
        )?;
        tx.commit()?;
    }

    Ok(())
}
