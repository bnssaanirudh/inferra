use rusqlite::{params, Connection};

use crate::error::StorageError;
use crate::lexical_segments::index_live_revision_tx;

pub const LATEST_SCHEMA_VERSION: i64 = 4;

const MIGRATION_0001: &str = include_str!("../../../migrations/0001_init.sql");
const MIGRATION_0002: &str =
    include_str!("../../../migrations/0002_v02_segments_and_watermarks.sql");

const MIGRATION_0003: &str = include_str!("../../../migrations/0003_native_embeddings.sql");

const MIGRATION_0004: &str = include_str!("../../../migrations/0004_native_typed.sql");

/// Apply embedded versioned SQL migrations idempotently inside transactions.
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

    if current < 2 {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATION_0002)?;

        // Backfill mutation_queue for any pre-existing v1 mutations (all materialized synchronously in v1).
        tx.execute(
            "INSERT OR IGNORE INTO mutation_queue (watermark, materialized)
             SELECT watermark, 1 FROM mutations",
            [],
        )?;

        // Backfill persistent lexical segments for any pre-existing v1 live revisions.
        let existing_live: Vec<(i64, String, Option<String>, i64, i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT revision_id, document_id, entity_id, version, accepted_watermark, content
                 FROM revisions
                 WHERE tombstone = 0
                   AND revision_id NOT IN (SELECT revision_id FROM lexical_doc_stats)
                 ORDER BY accepted_watermark ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            out
        };

        for (rev_id, doc_id, eid, ver, wm, content) in existing_live {
            index_live_revision_tx(&tx, rev_id, &doc_id, eid.as_deref(), ver, wm, &content)?;
        }

        tx.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (2, datetime('now'))",
            params![],
        )?;
        tx.commit()?;
    }

    if current < 3 {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATION_0003)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (3, datetime('now'))",
            [],
        )?;
        tx.commit()?;
    }

    if current < 4 {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATION_0004)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (4, datetime('now'))",
            [],
        )?;
        tx.commit()?;
    }

    Ok(())
}
