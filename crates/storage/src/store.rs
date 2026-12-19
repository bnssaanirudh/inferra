use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use inferra_core::{
    parse_strict_iso_date, CanonicalPredicate, CanonicalQueryPlan, DocumentMutationInput,
    EvidenceRef, FactStatus, FieldName, FieldType, LiveDocument, Projection, Span, StoredFact,
    TypedValue, UnknownReason, UnresolvedReasonRef, ValidatedMutation,
};

use crate::error::StorageError;
use crate::migrations::{run_migrations, LATEST_SCHEMA_VERSION};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FailureHook {
    None = 0,
    BeforeCommitAfterHistoryWrite = 1,
    BeforeCommitAfterAnswerUpdate = 2,
}

impl FailureHook {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::BeforeCommitAfterHistoryWrite,
            2 => Self::BeforeCommitAfterAnswerUpdate,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationReceipt {
    pub document_id: String,
    pub entity_id: Option<String>,
    pub version: i64,
    pub watermark: i64,
    pub content_hash: String,
    pub request_fingerprint: String,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleRevision {
    pub revision_id: i64,
    pub document_id: String,
    pub entity_id: Option<String>,
    pub version: i64,
    pub accepted_watermark: i64,
    pub source_timestamp: String,
    pub content: String,
    pub content_hash: String,
    pub tombstone: bool,
    pub facts: Vec<StoredFact>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentMeta {
    pub document_id: String,
    pub entity_id: Option<String>,
    pub latest_version: i64,
    pub latest_watermark: i64,
    pub latest_tombstone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedAnswerState {
    pub query_id: String,
    pub last_evaluated_watermark: i64,
    pub confirmed_entities: Vec<String>,
    pub unresolved_entities: Vec<String>,
    pub evidence: Vec<EvidenceRef>,
    pub unresolved_reasons: Vec<UnresolvedReasonRef>,
    pub result_hash: String,
    pub provenance_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffectedQueryAudit {
    pub query_id: String,
    pub reevaluated: bool,
    pub membership_changed: bool,
    pub unresolved_changed: bool,
    pub provenance_changed: bool,
    pub reason: String,
    pub old_result_hash: Option<String>,
    pub new_result_hash: String,
    pub old_provenance_hash: Option<String>,
    pub new_provenance_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeGroup {
    pub watermark: i64,
    pub document_id: String,
    pub entity_id: Option<String>,
    pub version: i64,
    pub tombstone: bool,
    pub fallback_all_queries: bool,
    pub candidate_query_count: usize,
    pub reevaluated_query_count: usize,
    pub affected_queries: Vec<AffectedQueryAudit>,
}

#[derive(Debug, Clone)]
pub struct Storage {
    db_path: std::path::PathBuf,
    writer_conn: Arc<Mutex<Connection>>,
    failure_hook: Arc<AtomicU8>,
}

impl Storage {
    /// Open or create the SQLite store and apply embedded migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let db_path = path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| StorageError::Internal(format!("failed creating db dir: {e}")))?;
            }
        }
        let mut conn = Self::open_conn(&db_path)?;
        run_migrations(&mut conn)?;
        Ok(Self {
            db_path,
            writer_conn: Arc::new(Mutex::new(conn)),
            failure_hook: Arc::new(AtomicU8::new(0)),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn schema_version(&self) -> i64 {
        LATEST_SCHEMA_VERSION
    }

    pub fn set_failure_hook(&self, hook: FailureHook) {
        self.failure_hook.store(hook as u8, Ordering::SeqCst);
    }

    pub fn check_failure_hook(&self, expected: FailureHook) -> Result<(), StorageError> {
        let current = FailureHook::from_u8(self.failure_hook.load(Ordering::SeqCst));
        if current == expected && current != FailureHook::None {
            self.failure_hook.store(0, Ordering::SeqCst);
            return Err(StorageError::InjectedFailure(match expected {
                FailureHook::BeforeCommitAfterHistoryWrite => "before_commit_after_history_write",
                FailureHook::BeforeCommitAfterAnswerUpdate => "before_commit_after_answer_update",
                FailureHook::None => "none",
            }));
        }
        Ok(())
    }

    fn open_conn(path: &Path) -> Result<Connection, StorageError> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;",
        )?;
        Ok(conn)
    }

    pub fn read_conn(&self) -> Result<Connection, StorageError> {
        Self::open_conn(&self.db_path)
    }

    /// Execute a closure inside a single consistent SQLite read transaction.
    pub fn with_read_tx<F, T>(&self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, StorageError>,
    {
        let mut conn = self.read_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let res = f(&tx)?;
        tx.commit()?;
        Ok(res)
    }

    /// Execute a closure under the serialized writer lock and one IMMEDIATE SQLite transaction.
    pub fn with_write_tx<F, T>(&self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&Transaction<'_>, &Self) -> Result<T, StorageError>,
    {
        let mut conn = self
            .writer_conn
            .lock()
            .map_err(|_| StorageError::Internal("writer lock poisoned".into()))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let res = f(&tx, self)?;
        tx.commit()?;
        Ok(res)
    }

    pub fn current_watermark(&self) -> Result<i64, StorageError> {
        self.with_read_tx(current_watermark_tx)
    }

    pub fn watermark_status(&self) -> Result<WatermarkStatus, StorageError> {
        self.with_read_tx(watermark_status_tx)
    }

    pub fn compact_lexical_segments(
        &self,
    ) -> Result<crate::lexical_segments::SegmentCompactionResult, StorageError> {
        self.with_write_tx(|tx, _| crate::lexical_segments::compact_lexical_segments_tx(tx))
    }

    pub fn lexical_segment_stats(
        &self,
    ) -> Result<crate::lexical_segments::SegmentStats, StorageError> {
        self.with_read_tx(crate::lexical_segments::segment_stats_tx)
    }

    /// Standalone mutation application (primarily for storage-level tests without registry).
    pub fn apply_mutation_history_only(
        &self,
        input: DocumentMutationInput,
    ) -> Result<MutationReceipt, StorageError> {
        let validated = input.validate()?;
        self.with_write_tx(|tx, storage| {
            let outcome = prepare_and_write_revision_tx(tx, &validated)?;
            match outcome {
                WriteRevisionOutcome::IdempotentHit(receipt) => Ok(receipt),
                WriteRevisionOutcome::Applied {
                    new_watermark,
                    receipt,
                    ..
                } => {
                    storage.check_failure_hook(FailureHook::BeforeCommitAfterHistoryWrite)?;
                    set_current_watermark_tx(tx, new_watermark)?;
                    Ok(receipt)
                }
            }
        })
    }
}

pub enum WriteRevisionOutcome {
    IdempotentHit(MutationReceipt),
    Applied {
        new_watermark: i64,
        receipt: MutationReceipt,
        old_state: Option<VisibleRevision>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatermarkStatus {
    pub current_watermark: i64,
    pub committed_watermark: i64,
    pub processed_watermark: i64,
    pub lag: i64,
}

fn read_meta_i64_tx(tx: &Transaction<'_>, key: &str) -> Result<i64, StorageError> {
    let val: String = tx.query_row(
        "SELECT value FROM metadata WHERE key = ?1",
        params![key],
        |r| r.get(0),
    )?;
    val.parse::<i64>()
        .map_err(|e| StorageError::Internal(format!("invalid watermark in metadata[{key}]: {e}")))
}

fn set_meta_i64_tx(tx: &Transaction<'_>, key: &str, wm: i64) -> Result<(), StorageError> {
    tx.execute(
        "INSERT INTO metadata (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, wm.to_string()],
    )?;
    Ok(())
}

pub fn current_watermark_tx(tx: &Transaction<'_>) -> Result<i64, StorageError> {
    read_meta_i64_tx(tx, "committed_watermark")
}

pub fn committed_watermark_tx(tx: &Transaction<'_>) -> Result<i64, StorageError> {
    read_meta_i64_tx(tx, "committed_watermark")
}

pub fn processed_watermark_tx(tx: &Transaction<'_>) -> Result<i64, StorageError> {
    read_meta_i64_tx(tx, "processed_watermark")
}

pub fn watermark_status_tx(tx: &Transaction<'_>) -> Result<WatermarkStatus, StorageError> {
    let committed = committed_watermark_tx(tx)?;
    let processed = processed_watermark_tx(tx)?;
    Ok(WatermarkStatus {
        current_watermark: committed,
        committed_watermark: committed,
        processed_watermark: processed,
        lag: committed.saturating_sub(processed),
    })
}

pub fn set_committed_watermark_tx(tx: &Transaction<'_>, wm: i64) -> Result<(), StorageError> {
    set_meta_i64_tx(tx, "current_watermark", wm)?;
    set_meta_i64_tx(tx, "committed_watermark", wm)
}

pub fn set_processed_watermark_tx(tx: &Transaction<'_>, wm: i64) -> Result<(), StorageError> {
    set_meta_i64_tx(tx, "processed_watermark", wm)
}

/// Synchronously advance committed, current, and processed watermarks together.
pub fn set_current_watermark_tx(tx: &Transaction<'_>, wm: i64) -> Result<(), StorageError> {
    set_committed_watermark_tx(tx, wm)?;
    set_processed_watermark_tx(tx, wm)
}

/// Validate idempotency, document-entity mapping, version monotonicity, and append immutable history.
pub fn prepare_and_write_revision_tx(
    tx: &Transaction<'_>,
    m: &ValidatedMutation,
) -> Result<WriteRevisionOutcome, StorageError> {
    // 1. Check idempotency key first (so identical retries succeed even after later versions).
    let existing_idem: Option<(String, String, Option<String>, i64, i64, String)> = tx
        .query_row(
            "SELECT request_fingerprint, document_id, entity_id, version, accepted_watermark, content_hash
             FROM idempotency_keys WHERE idempotency_key = ?1",
            params![&m.idempotency_key],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;

    if let Some((fp, doc_id, eid, ver, wm, content_hash)) = existing_idem {
        if fp == m.request_fingerprint {
            return Ok(WriteRevisionOutcome::IdempotentHit(MutationReceipt {
                document_id: doc_id,
                entity_id: eid,
                version: ver,
                watermark: wm,
                content_hash,
                request_fingerprint: fp,
                deduplicated: true,
            }));
        }
        return Err(StorageError::conflict(
            "IDEMPOTENCY_CONFLICT",
            format!(
                "idempotency_key '{}' already used with a different payload",
                m.idempotency_key
            ),
        ));
    }

    // 2. Check existing document state and stable entity mapping.
    let doc_meta: Option<DocumentMeta> = tx
        .query_row(
            "SELECT document_id, entity_id, latest_version, latest_watermark, latest_tombstone
             FROM documents WHERE document_id = ?1",
            params![&m.document_id],
            |r| {
                let tomb: i64 = r.get(4)?;
                Ok(DocumentMeta {
                    document_id: r.get(0)?,
                    entity_id: r.get(1)?,
                    latest_version: r.get(2)?,
                    latest_watermark: r.get(3)?,
                    latest_tombstone: tomb != 0,
                })
            },
        )
        .optional()?;

    if let Some(ref meta) = doc_meta {
        if meta.entity_id != m.entity_id {
            return Err(StorageError::conflict(
                "ENTITY_DOCUMENT_MAPPING_CONFLICT",
                format!(
                    "document '{}' is bound to entity {:?} and cannot change to {:?}",
                    m.document_id, meta.entity_id, m.entity_id
                ),
            ));
        }
        if m.version <= meta.latest_version {
            return Err(StorageError::conflict(
                "STALE_VERSION",
                format!(
                    "version {} for document '{}' must be > latest version {}",
                    m.version, m.document_id, meta.latest_version
                ),
            ));
        }
    } else {
        if m.tombstone {
            return Err(StorageError::validation(
                "TOMBSTONE_FOR_NONEXISTENT_DOCUMENT",
                format!(
                    "tombstone mutation requires an existing document; '{}' does not exist",
                    m.document_id
                ),
            ));
        }
        if let Some(ref eid) = m.entity_id {
            let conflicting_doc: Option<String> = tx
                .query_row(
                    "SELECT document_id FROM documents WHERE entity_id = ?1",
                    params![eid],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(other_doc) = conflicting_doc {
                return Err(StorageError::conflict(
                    "ENTITY_ALREADY_MAPPED",
                    format!(
                        "entity '{}' is already owned by authoritative document '{}'",
                        eid, other_doc
                    ),
                ));
            }
        }
    }

    // 3. Load previous visible revision state (if document existed) before advancing watermark.
    let current_wm = current_watermark_tx(tx)?;
    let new_wm = current_wm + 1;

    let old_state = if doc_meta.is_some() {
        load_document_revision_at_tx(tx, &m.document_id, current_wm)?
    } else {
        None
    };

    // 4. Upsert documents table & append immutable revision + facts.
    if doc_meta.is_none() {
        tx.execute(
            "INSERT INTO documents (document_id, entity_id, latest_version, latest_watermark, latest_tombstone)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                &m.document_id,
                &m.entity_id,
                m.version,
                new_wm,
                if m.tombstone { 1 } else { 0 }
            ],
        )?;
    } else {
        tx.execute(
            "UPDATE documents
             SET latest_version = ?1, latest_watermark = ?2, latest_tombstone = ?3
             WHERE document_id = ?4",
            params![
                m.version,
                new_wm,
                if m.tombstone { 1 } else { 0 },
                &m.document_id
            ],
        )?;
    }

    tx.execute(
        "INSERT INTO revisions (
            document_id, entity_id, version, accepted_watermark, source_timestamp,
            content, content_hash, tombstone, extractor_version, request_fingerprint
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            &m.document_id,
            &m.entity_id,
            m.version,
            new_wm,
            &m.source_timestamp,
            &m.content,
            &m.content_hash,
            if m.tombstone { 1 } else { 0 },
            &m.extractor_version,
            &m.request_fingerprint
        ],
    )?;
    let revision_id = tx.last_insert_rowid();

    // Atomically persist lexical segment statistics & postings for live revisions.
    if !m.tombstone {
        crate::lexical_segments::index_live_revision_tx(
            tx,
            revision_id,
            &m.document_id,
            m.entity_id.as_deref(),
            m.version,
            new_wm,
            &m.content,
        )?;
    }

    for f in &m.facts {
        let (vtype, vbool, vdate, vstr, vint) = encode_fact_columns(f.attribute, f.value.as_ref());
        let status_str = match f.status {
            FactStatus::Known => "known",
            FactStatus::Unknown => "unknown",
        };
        let vf_str = f.valid_from.map(|d| d.format("%Y-%m-%d").to_string());
        let vt_str = f.valid_to.map(|d| d.format("%Y-%m-%d").to_string());

        tx.execute(
            "INSERT INTO revision_facts (
                revision_id, document_id, entity_id, accepted_watermark, attribute,
                status, value_type, value_bool, value_date, value_str, value_int,
                span_start, span_end, valid_from, valid_to
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                revision_id,
                &m.document_id,
                &m.entity_id,
                new_wm,
                f.attribute.as_str(),
                status_str,
                vtype,
                vbool,
                vdate,
                vstr,
                vint,
                f.span.start as i64,
                f.span.end as i64,
                vf_str,
                vt_str
            ],
        )?;
    }

    tx.execute(
        "INSERT INTO idempotency_keys (
            idempotency_key, request_fingerprint, document_id, entity_id,
            version, accepted_watermark, content_hash
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            &m.idempotency_key,
            &m.request_fingerprint,
            &m.document_id,
            &m.entity_id,
            m.version,
            new_wm,
            &m.content_hash
        ],
    )?;

    Ok(WriteRevisionOutcome::Applied {
        new_watermark: new_wm,
        receipt: MutationReceipt {
            document_id: m.document_id.clone(),
            entity_id: m.entity_id.clone(),
            version: m.version,
            watermark: new_wm,
            content_hash: m.content_hash.clone(),
            request_fingerprint: m.request_fingerprint.clone(),
            deduplicated: false,
        },
        old_state,
    })
}

fn encode_fact_columns(
    attr: FieldName,
    val: Option<&TypedValue>,
) -> (
    &'static str,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<i64>,
) {
    let vtype = match attr.field_type() {
        FieldType::Boolean => "boolean",
        FieldType::Date => "date",
        FieldType::String => "string",
        FieldType::Integer => "integer",
    };
    match val {
        None => (vtype, None, None, None, None),
        Some(TypedValue::Boolean(b)) => (vtype, Some(if *b { 1 } else { 0 }), None, None, None),
        Some(TypedValue::Date(d)) => (
            vtype,
            None,
            Some(d.format("%Y-%m-%d").to_string()),
            None,
            None,
        ),
        Some(TypedValue::String(s)) => (vtype, None, None, Some(s.clone()), None),
        Some(TypedValue::Integer(i)) => (vtype, None, None, None, Some(*i)),
    }
}

fn decode_fact_row(row: &rusqlite::Row<'_>) -> Result<StoredFact, rusqlite::Error> {
    let attr_str: String = row.get(0)?;
    let status_str: String = row.get(1)?;
    let vbool: Option<i64> = row.get(2)?;
    let vdate: Option<String> = row.get(3)?;
    let vstr: Option<String> = row.get(4)?;
    let vint: Option<i64> = row.get(5)?;
    let span_start: i64 = row.get(6)?;
    let span_end: i64 = row.get(7)?;
    let vf_str: Option<String> = row.get(8)?;
    let vt_str: Option<String> = row.get(9)?;

    let attribute = FieldName::parse(&attr_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let status = match status_str.as_str() {
        "known" => FactStatus::Known,
        "unknown" => FactStatus::Unknown,
        other => {
            return Err(rusqlite::Error::FromSqlConversionFailure(
                1,
                rusqlite::types::Type::Text,
                format!("invalid fact status '{other}'").into(),
            ))
        }
    };
    let value = match status {
        FactStatus::Unknown => None,
        FactStatus::Known => match attribute.field_type() {
            FieldType::Boolean => Some(TypedValue::Boolean(vbool.unwrap_or(0) != 0)),
            FieldType::Date => {
                let d_str = vdate.ok_or_else(|| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Text,
                        "missing value_date".into(),
                    )
                })?;
                let d = parse_strict_iso_date(&d_str).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?;
                Some(TypedValue::Date(d))
            }
            FieldType::String => Some(TypedValue::String(vstr.unwrap_or_default())),
            FieldType::Integer => Some(TypedValue::Integer(vint.unwrap_or_default())),
        },
    };
    let valid_from = vf_str
        .map(|s| parse_strict_iso_date(&s))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, Box::new(e))
        })?;
    let valid_to = vt_str
        .map(|s| parse_strict_iso_date(&s))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(e))
        })?;

    Ok(StoredFact {
        attribute,
        status,
        value,
        span: Span {
            start: span_start as usize,
            end: span_end as usize,
        },
        valid_from,
        valid_to,
    })
}

pub fn load_facts_for_revision_tx(
    tx: &Transaction<'_>,
    revision_id: i64,
) -> Result<Vec<StoredFact>, StorageError> {
    let mut stmt = tx.prepare_cached(
        "SELECT attribute, status, value_bool, value_date, value_str, value_int,
                span_start, span_end, valid_from, valid_to
         FROM revision_facts
         WHERE revision_id = ?1
         ORDER BY attribute ASC",
    )?;
    let rows = stmt.query_map(params![revision_id], decode_fact_row)?;
    let mut facts = Vec::new();
    for r in rows {
        facts.push(r?);
    }
    Ok(facts)
}

/// Load a single document's latest revision with accepted_watermark <= watermark (including tombstones).
pub fn load_document_revision_at_tx(
    tx: &Transaction<'_>,
    document_id: &str,
    watermark: i64,
) -> Result<Option<VisibleRevision>, StorageError> {
    let row = tx
        .query_row(
            "SELECT revision_id, document_id, entity_id, version, accepted_watermark,
                    source_timestamp, content, content_hash, tombstone
             FROM revisions
             WHERE document_id = ?1 AND accepted_watermark <= ?2
             ORDER BY accepted_watermark DESC
             LIMIT 1",
            params![document_id, watermark],
            |r| {
                let tomb: i64 = r.get(8)?;
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    tomb != 0,
                ))
            },
        )
        .optional()?;

    match row {
        None => Ok(None),
        Some((
            revision_id,
            doc_id,
            entity_id,
            version,
            accepted_watermark,
            source_timestamp,
            content,
            content_hash,
            tombstone,
        )) => {
            let facts = if tombstone {
                Vec::new()
            } else {
                load_facts_for_revision_tx(tx, revision_id)?
            };
            Ok(Some(VisibleRevision {
                revision_id,
                document_id: doc_id,
                entity_id,
                version,
                accepted_watermark,
                source_timestamp,
                content,
                content_hash,
                tombstone,
                facts,
            }))
        }
    }
}

/// Load all live (non-tombstoned) documents visible at watermark W.
pub fn load_live_documents_at_tx(
    tx: &Transaction<'_>,
    watermark: i64,
) -> Result<Vec<LiveDocument>, StorageError> {
    let mut stmt = tx.prepare_cached(
        "WITH ranked AS (
            SELECT document_id, entity_id, version, content, tombstone,
                   ROW_NUMBER() OVER (PARTITION BY document_id ORDER BY accepted_watermark DESC) AS rn
            FROM revisions
            WHERE accepted_watermark <= ?1
         )
         SELECT document_id, entity_id, version, content
         FROM ranked
         WHERE rn = 1 AND tombstone = 0
         ORDER BY document_id ASC",
    )?;
    let rows = stmt.query_map(params![watermark], |r| {
        Ok(LiveDocument {
            document_id: r.get(0)?,
            entity_id: r.get(1)?,
            version: r.get(2)?,
            content: r.get(3)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Load all live entity revisions (with their facts) visible at watermark W.
pub fn load_live_entity_revisions_at_tx(
    tx: &Transaction<'_>,
    watermark: i64,
) -> Result<Vec<VisibleRevision>, StorageError> {
    let mut stmt = tx.prepare_cached(
        "WITH ranked AS (
            SELECT revision_id, document_id, entity_id, version, accepted_watermark,
                   source_timestamp, content, content_hash, tombstone,
                   ROW_NUMBER() OVER (PARTITION BY document_id ORDER BY accepted_watermark DESC) AS rn
            FROM revisions
            WHERE accepted_watermark <= ?1 AND entity_id IS NOT NULL
         )
         SELECT revision_id, document_id, entity_id, version, accepted_watermark,
                source_timestamp, content, content_hash, tombstone
         FROM ranked
         WHERE rn = 1 AND tombstone = 0
         ORDER BY entity_id ASC",
    )?;

    let mut revs = Vec::new();
    let rows = stmt.query_map(params![watermark], |r| {
        let tomb: i64 = r.get(8)?;
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            tomb != 0,
        ))
    })?;

    for row in rows {
        let (
            revision_id,
            document_id,
            entity_id,
            version,
            accepted_watermark,
            source_timestamp,
            content,
            content_hash,
            tombstone,
        ) = row?;
        let facts = load_facts_for_revision_tx(tx, revision_id)?;
        revs.push(VisibleRevision {
            revision_id,
            document_id,
            entity_id,
            version,
            accepted_watermark,
            source_timestamp,
            content,
            content_hash,
            tombstone,
            facts,
        });
    }
    Ok(revs)
}

pub fn load_query_plan_tx(
    tx: &Transaction<'_>,
    query_id: &str,
) -> Result<Option<(CanonicalQueryPlan, i64)>, StorageError> {
    let row = tx
        .query_row(
            "SELECT as_of, projection, canonical_predicates_json, plan_hash, registered_watermark
             FROM queries WHERE query_id = ?1",
            params![query_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;

    match row {
        None => Ok(None),
        Some((as_of_s, proj_s, preds_json, plan_hash, reg_wm)) => {
            let as_of: NaiveDate = parse_strict_iso_date(&as_of_s)?;
            let projection = match proj_s.as_str() {
                "entities" => Projection::Entities,
                "count" => Projection::Count,
                other => {
                    return Err(StorageError::Internal(format!(
                        "invalid projection '{other}' in DB"
                    )))
                }
            };
            let predicates: Vec<CanonicalPredicate> = serde_json::from_str(&preds_json)
                .map_err(|e| StorageError::Internal(format!("corrupt predicates json: {e}")))?;
            Ok(Some((
                CanonicalQueryPlan {
                    query_id: query_id.to_owned(),
                    as_of,
                    predicates,
                    projection,
                    plan_hash,
                },
                reg_wm,
            )))
        }
    }
}

pub fn load_all_query_plans_tx(
    tx: &Transaction<'_>,
) -> Result<Vec<CanonicalQueryPlan>, StorageError> {
    let mut stmt = tx.prepare_cached(
        "SELECT query_id, as_of, projection, canonical_predicates_json, plan_hash
         FROM queries ORDER BY query_id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (query_id, as_of_s, proj_s, preds_json, plan_hash) = r?;
        let as_of = parse_strict_iso_date(&as_of_s)?;
        let projection = match proj_s.as_str() {
            "entities" => Projection::Entities,
            "count" => Projection::Count,
            other => {
                return Err(StorageError::Internal(format!(
                    "invalid projection '{other}' in DB"
                )))
            }
        };
        let predicates: Vec<CanonicalPredicate> = serde_json::from_str(&preds_json)
            .map_err(|e| StorageError::Internal(format!("corrupt predicates json: {e}")))?;
        out.push(CanonicalQueryPlan {
            query_id,
            as_of,
            predicates,
            projection,
            plan_hash,
        });
    }
    Ok(out)
}

pub fn load_persisted_answer_tx(
    tx: &Transaction<'_>,
    query_id: &str,
) -> Result<Option<PersistedAnswerState>, StorageError> {
    let summary = tx
        .query_row(
            "SELECT last_evaluated_watermark, result_hash, provenance_hash
             FROM query_answers WHERE query_id = ?1",
            params![query_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;

    let Some((last_evaluated_watermark, result_hash, provenance_hash)) = summary else {
        return Ok(None);
    };

    let mut confirmed_entities = Vec::new();
    let mut unresolved_entities = Vec::new();
    {
        let mut stmt = tx.prepare_cached(
            "SELECT entity_id, membership
             FROM query_answer_members
             WHERE query_id = ?1
             ORDER BY entity_id ASC",
        )?;
        let rows = stmt.query_map(params![query_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for r in rows {
            let (eid, membership) = r?;
            match membership.as_str() {
                "confirmed" => confirmed_entities.push(eid),
                "unresolved" => unresolved_entities.push(eid),
                other => {
                    return Err(StorageError::Internal(format!(
                        "invalid membership '{other}'"
                    )))
                }
            }
        }
    }

    let mut evidence = Vec::new();
    {
        let mut stmt = tx.prepare_cached(
            "SELECT entity_id, field, document_id, version, span_start, span_end
             FROM query_answer_evidence
             WHERE query_id = ?1
             ORDER BY entity_id ASC, field ASC",
        )?;
        let rows = stmt.query_map(params![query_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?;
        for r in rows {
            let (entity_id, field_s, document_id, version, start, end) = r?;
            let field = FieldName::parse(&field_s)?;
            evidence.push(EvidenceRef {
                entity_id,
                field,
                document_id,
                version,
                span: Span {
                    start: start as usize,
                    end: end as usize,
                },
            });
        }
    }

    let mut unresolved_reasons = Vec::new();
    {
        let mut stmt = tx.prepare_cached(
            "SELECT entity_id, field, reason
             FROM query_answer_unresolved_reasons
             WHERE query_id = ?1
             ORDER BY entity_id ASC, field ASC",
        )?;
        let rows = stmt.query_map(params![query_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for r in rows {
            let (entity_id, field_s, reason_s) = r?;
            unresolved_reasons.push(UnresolvedReasonRef {
                entity_id,
                field: FieldName::parse(&field_s)?,
                reason: UnknownReason::parse(&reason_s)?,
            });
        }
    }

    Ok(Some(PersistedAnswerState {
        query_id: query_id.to_owned(),
        last_evaluated_watermark,
        confirmed_entities,
        unresolved_entities,
        evidence,
        unresolved_reasons,
        result_hash,
        provenance_hash,
    }))
}

pub fn load_changes_after_tx(
    tx: &Transaction<'_>,
    after_wm: i64,
    limit: usize,
) -> Result<Vec<ChangeGroup>, StorageError> {
    let mut stmt = tx.prepare_cached(
        "SELECT watermark, document_id, entity_id, version, tombstone,
                fallback_all_queries, candidate_query_count, reevaluated_query_count
         FROM mutations
         WHERE watermark > ?1
         ORDER BY watermark ASC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![after_wm, limit as i64], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)? != 0,
            r.get::<_, i64>(5)? != 0,
            r.get::<_, i64>(6)? as usize,
            r.get::<_, i64>(7)? as usize,
        ))
    })?;

    let mut groups = Vec::new();
    for r in rows {
        let (
            watermark,
            document_id,
            entity_id,
            version,
            tombstone,
            fallback_all_queries,
            candidate_query_count,
            reevaluated_query_count,
        ) = r?;

        let mut audit_stmt = tx.prepare_cached(
            "SELECT query_id, reevaluated, membership_changed, unresolved_changed,
                    provenance_changed, reason, old_result_hash, new_result_hash,
                    old_provenance_hash, new_provenance_hash
             FROM query_change_audit
             WHERE watermark = ?1
             ORDER BY audit_id ASC",
        )?;
        let audit_rows = audit_stmt.query_map(params![watermark], |ar| {
            Ok(AffectedQueryAudit {
                query_id: ar.get(0)?,
                reevaluated: ar.get::<_, i64>(1)? != 0,
                membership_changed: ar.get::<_, i64>(2)? != 0,
                unresolved_changed: ar.get::<_, i64>(3)? != 0,
                provenance_changed: ar.get::<_, i64>(4)? != 0,
                reason: ar.get(5)?,
                old_result_hash: ar.get(6)?,
                new_result_hash: ar.get(7)?,
                old_provenance_hash: ar.get(8)?,
                new_provenance_hash: ar.get(9)?,
            })
        })?;
        let mut affected_queries = Vec::new();
        for ar in audit_rows {
            affected_queries.push(ar?);
        }

        groups.push(ChangeGroup {
            watermark,
            document_id,
            entity_id,
            version,
            tombstone,
            fallback_all_queries,
            candidate_query_count,
            reevaluated_query_count,
            affected_queries,
        });
    }
    Ok(groups)
}
