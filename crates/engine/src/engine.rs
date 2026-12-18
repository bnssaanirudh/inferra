use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};

use rusqlite::{params, Transaction};
use serde::{Deserialize, Serialize};

use inferra_core::{
    compute_provenance_hash, compute_result_hash, evaluate_entity, validate_search_request,
    Bm25Index, CanonicalQueryPlan, DocumentMutationInput, EntityEvalOutcome, EvidenceRef,
    FieldName, Projection, QueryAnswer, SearchHit, StoredFact, TypedQueryInput,
    UnresolvedReasonRef,
};
use inferra_storage::{
    current_watermark_tx, load_live_documents_at_tx, load_live_entity_revisions_at_tx,
    load_persisted_answer_tx, load_query_plan_tx, prepare_and_write_revision_tx,
    set_current_watermark_tx, ChangeGroup, FailureHook, MutationReceipt, Storage, StorageError,
    WriteRevisionOutcome,
};

pub const DEFAULT_MAX_ACTIVE_QUERIES: usize = 32;
pub const SCOPE_NOTICE: &str =
    "Exact relative to validated SQLite store, explicit as_of date, watermark W, and typed grammar.";

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub max_active_queries: usize,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_active_queries: DEFAULT_MAX_ACTIVE_QUERIES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationApplyResult {
    pub receipt: MutationReceipt,
    pub fallback_all_queries: bool,
    pub candidate_queries: usize,
    pub reevaluated_queries: usize,
    pub entity_evaluations: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResponse {
    pub watermark: i64,
    pub total_live_documents: usize,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuerySummary {
    pub query_id: String,
    pub projection: Projection,
    pub confirmed_count: usize,
    pub unresolved_count: usize,
    pub confirmed_hash: String,
    pub unresolved_hash: String,
    pub result_hash: String,
    pub provenance_hash: String,
}

#[derive(Clone)]
pub struct Engine {
    storage: Storage,
    config: EngineConfig,
    lexical_cache: Arc<RwLock<Option<(i64, Bm25Index)>>>,
}

impl Engine {
    pub fn open(
        path: impl AsRef<std::path::Path>,
        config: EngineConfig,
    ) -> Result<Self, StorageError> {
        let storage = Storage::open(path)?;
        Ok(Self {
            storage,
            config,
            lexical_cache: Arc::new(RwLock::new(None)),
        })
    }

    pub fn from_storage(storage: Storage, config: EngineConfig) -> Self {
        Self {
            storage,
            config,
            lexical_cache: Arc::new(RwLock::new(None)),
        }
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn current_watermark(&self) -> Result<i64, StorageError> {
        self.storage.current_watermark()
    }

    pub fn set_failure_hook(&self, hook: FailureHook) {
        self.storage.set_failure_hook(hook);
    }

    /// Apply a document mutation atomically with incremental registry & answer maintenance.
    pub fn apply_mutation(
        &self,
        input: DocumentMutationInput,
    ) -> Result<MutationApplyResult, StorageError> {
        let validated = input.validate()?;

        let result = self.storage.with_write_tx(|tx, storage| {
            let outcome = prepare_and_write_revision_tx(tx, &validated)?;
            match outcome {
                WriteRevisionOutcome::IdempotentHit(receipt) => Ok(MutationApplyResult {
                    receipt,
                    fallback_all_queries: false,
                    candidate_queries: 0,
                    reevaluated_queries: 0,
                    entity_evaluations: 0,
                }),
                WriteRevisionOutcome::Applied {
                    new_watermark,
                    receipt,
                    old_state,
                } => {
                    storage.check_failure_hook(FailureHook::BeforeCommitAfterHistoryWrite)?;

                    let new_facts: Vec<StoredFact> =
                        validated.facts.iter().map(StoredFact::from).collect();

                    let (candidate_ids, fallback_all, base_reason) = match validated.entity_id {
                        None => (Vec::new(), false, "lexical_only"),
                        Some(_) => {
                            let old_live = old_state.as_ref().is_some_and(|s| !s.tombstone);
                            let new_live = !validated.tombstone;

                            if !old_live && new_live {
                                let all_ids = load_all_query_ids_tx(tx)?;
                                let reason = if old_state.is_none() {
                                    "entity_inserted"
                                } else {
                                    "entity_restored"
                                };
                                (all_ids, true, reason)
                            } else if old_live && !new_live {
                                let all_ids = load_all_query_ids_tx(tx)?;
                                (all_ids, true, "entity_deleted")
                            } else if old_live && new_live {
                                let prev = old_state.as_ref().expect("old_live implies old_state");
                                let changed = diff_changed_fields(
                                    &prev.facts,
                                    &new_facts,
                                    prev.version != validated.version,
                                );
                                let candidates =
                                    load_candidate_queries_for_fields_tx(tx, &changed)?;
                                (candidates, false, "fact_or_provenance_delta")
                            } else {
                                (Vec::new(), false, "repeated_tombstone")
                            }
                        }
                    };

                    tx.execute(
                        "INSERT INTO mutations (
                            watermark, document_id, entity_id, version, tombstone,
                            fallback_all_queries, candidate_query_count, reevaluated_query_count
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            new_watermark,
                            &validated.document_id,
                            &validated.entity_id,
                            validated.version,
                            if validated.tombstone { 1 } else { 0 },
                            if fallback_all { 1 } else { 0 },
                            candidate_ids.len() as i64,
                            candidate_ids.len() as i64
                        ],
                    )?;

                    let mut entity_evaluations = 0usize;

                    if let Some(ref eid) = validated.entity_id {
                        let old_live = old_state.as_ref().is_some_and(|s| !s.tombstone);
                        let new_live = !validated.tombstone;

                        for qid in &candidate_ids {
                            let (plan, _) = load_query_plan_tx(tx, qid)?.ok_or_else(|| {
                                StorageError::Internal(format!("missing plan for query '{qid}'"))
                            })?;
                            let prev_answer =
                                load_persisted_answer_tx(tx, qid)?.ok_or_else(|| {
                                    StorageError::Internal(format!(
                                        "missing answer row for query '{qid}'"
                                    ))
                                })?;

                            let old_outcome = if old_live {
                                let prev = old_state.as_ref().unwrap();
                                entity_evaluations += 1;
                                Some(evaluate_entity(
                                    &plan,
                                    eid,
                                    &prev.document_id,
                                    prev.version,
                                    &prev.facts,
                                ))
                            } else {
                                None
                            };

                            let new_outcome = if new_live {
                                entity_evaluations += 1;
                                Some(evaluate_entity(
                                    &plan,
                                    eid,
                                    &validated.document_id,
                                    validated.version,
                                    &new_facts,
                                ))
                            } else {
                                None
                            };

                            apply_entity_outcome_tx(tx, qid, eid, new_outcome.as_ref())?;

                            let updated =
                                recompute_query_answer_from_members_tx(tx, &plan, new_watermark)?;

                            let old_kind = outcome_kind(old_outcome.as_ref());
                            let new_kind = outcome_kind(new_outcome.as_ref());
                            let membership_changed = (old_kind == OutcomeKind::Confirmed)
                                != (new_kind == OutcomeKind::Confirmed);
                            let unresolved_changed = (old_kind == OutcomeKind::Unresolved)
                                != (new_kind == OutcomeKind::Unresolved);
                            let provenance_changed =
                                prev_answer.provenance_hash != updated.provenance_hash;

                            let audit_reason = if !membership_changed
                                && !unresolved_changed
                                && !provenance_changed
                            {
                                "candidate_no_change"
                            } else if !membership_changed
                                && !unresolved_changed
                                && provenance_changed
                            {
                                "provenance_delta"
                            } else {
                                base_reason
                            };

                            tx.execute(
                                "INSERT INTO query_change_audit (
                                    watermark, query_id, reevaluated, membership_changed,
                                    unresolved_changed, provenance_changed, reason,
                                    old_result_hash, new_result_hash,
                                    old_provenance_hash, new_provenance_hash
                                 ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                                params![
                                    new_watermark,
                                    qid,
                                    if membership_changed { 1 } else { 0 },
                                    if unresolved_changed { 1 } else { 0 },
                                    if provenance_changed { 1 } else { 0 },
                                    audit_reason,
                                    Some(&prev_answer.result_hash),
                                    &updated.result_hash,
                                    Some(&prev_answer.provenance_hash),
                                    &updated.provenance_hash
                                ],
                            )?;
                        }
                    }

                    storage.check_failure_hook(FailureHook::BeforeCommitAfterAnswerUpdate)?;
                    set_current_watermark_tx(tx, new_watermark)?;

                    Ok(MutationApplyResult {
                        receipt,
                        fallback_all_queries: fallback_all,
                        candidate_queries: candidate_ids.len(),
                        reevaluated_queries: candidate_ids.len(),
                        entity_evaluations,
                    })
                }
            }
        })?;

        // Invalidate cached lexical index if watermark advanced.
        if !result.receipt.deduplicated {
            if let Ok(mut guard) = self.lexical_cache.write() {
                *guard = None;
            }
        }

        Ok(result)
    }

    /// Register an immutable query plan at current committed watermark W0.
    /// Returns `(answer, created_now)` where `created_now == false` indicates idempotent match.
    pub fn register_query(
        &self,
        input: TypedQueryInput,
    ) -> Result<(QueryAnswer, bool), StorageError> {
        let plan = CanonicalQueryPlan::compile(input)?;

        self.storage.with_write_tx(|tx, _| {
            if let Some((existing_plan, _)) = load_query_plan_tx(tx, &plan.query_id)? {
                if existing_plan.plan_hash == plan.plan_hash {
                    let current_w = current_watermark_tx(tx)?;
                    let answer = build_current_answer_tx(tx, &existing_plan, current_w)?;
                    return Ok((answer, false));
                }
                return Err(StorageError::conflict(
                    "QUERY_PLAN_CONFLICT",
                    format!(
                        "query_id '{}' already registered with a different canonical plan",
                        plan.query_id
                    ),
                ));
            }

            let active_count: i64 =
                tx.query_row("SELECT COUNT(*) FROM queries", [], |r| r.get(0))?;
            if active_count as usize >= self.config.max_active_queries {
                return Err(StorageError::validation(
                    "MAX_ACTIVE_QUERIES_EXCEEDED",
                    format!(
                        "active query limit {} reached",
                        self.config.max_active_queries
                    ),
                ));
            }

            let w0 = current_watermark_tx(tx)?;
            let preds_json = serde_json::to_string(&plan.predicates)
                .map_err(|e| StorageError::Internal(format!("serialize predicates: {e}")))?;

            tx.execute(
                "INSERT INTO queries (
                    query_id, as_of, projection, canonical_predicates_json,
                    plan_hash, registered_watermark
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &plan.query_id,
                    plan.as_of.format("%Y-%m-%d").to_string(),
                    plan.projection.as_str(),
                    preds_json,
                    &plan.plan_hash,
                    w0
                ],
            )?;

            for field in plan.referenced_fields() {
                tx.execute(
                    "INSERT INTO query_field_registry (field, query_id) VALUES (?1, ?2)",
                    params![field.as_str(), &plan.query_id],
                )?;
            }

            let live_entities = load_live_entity_revisions_at_tx(tx, w0)?;
            for rev in &live_entities {
                let eid = rev
                    .entity_id
                    .as_deref()
                    .expect("live entity revisions have entity_id");
                let outcome =
                    evaluate_entity(&plan, eid, &rev.document_id, rev.version, &rev.facts);
                apply_entity_outcome_tx(tx, &plan.query_id, eid, Some(&outcome))?;
            }

            let answer = init_query_answer_row_tx(tx, &plan, w0)?;
            Ok((answer, true))
        })
    }

    /// Retrieve current cached answer or historical snapshot evaluation at watermark W.
    pub fn get_query_answer(
        &self,
        query_id: &str,
        watermark: Option<i64>,
    ) -> Result<QueryAnswer, StorageError> {
        self.storage.with_read_tx(|tx| {
            let (plan, _) = load_query_plan_tx(tx, query_id)?.ok_or_else(|| {
                StorageError::not_found("QUERY_NOT_FOUND", format!("query '{query_id}' not found"))
            })?;
            let current_w = current_watermark_tx(tx)?;
            let target_w = watermark.unwrap_or(current_w);

            if target_w < 0 || target_w > current_w {
                return Err(StorageError::not_found(
                    "UNKNOWN_WATERMARK",
                    format!(
                        "requested watermark {target_w} is outside valid range 0..={current_w}"
                    ),
                ));
            }

            if target_w == current_w {
                build_current_answer_tx(tx, &plan, current_w)
            } else {
                evaluate_historical_snapshot_tx(tx, &plan, target_w, current_w)
            }
        })
    }

    /// Deterministic BM25 lexical search over visible non-tombstoned documents at watermark W.
    pub fn search(
        &self,
        text: &str,
        top_k: usize,
        watermark: Option<i64>,
    ) -> Result<SearchResponse, StorageError> {
        validate_search_request(text, top_k)?;

        self.storage.with_read_tx(|tx| {
            let current_w = current_watermark_tx(tx)?;
            let target_w = watermark.unwrap_or(current_w);

            if target_w < 0 || target_w > current_w {
                return Err(StorageError::not_found(
                    "UNKNOWN_WATERMARK",
                    format!(
                        "requested watermark {target_w} is outside valid range 0..={current_w}"
                    ),
                ));
            }

            if target_w == current_w {
                if let Ok(guard) = self.lexical_cache.read() {
                    if let Some((cached_w, ref idx)) = *guard {
                        if cached_w == current_w {
                            let hits = idx.search(text, top_k)?;
                            return Ok(SearchResponse {
                                watermark: target_w,
                                total_live_documents: idx.doc_count(),
                                hits,
                            });
                        }
                    }
                }
            }

            let docs = load_live_documents_at_tx(tx, target_w)?;
            let idx = Bm25Index::build(docs);
            let hits = idx.search(text, top_k)?;
            let total_live_documents = idx.doc_count();

            if target_w == current_w {
                if let Ok(mut guard) = self.lexical_cache.write() {
                    *guard = Some((current_w, idx));
                }
            }

            Ok(SearchResponse {
                watermark: target_w,
                total_live_documents,
                hits,
            })
        })
    }

    /// Return ordered mutation and affected-query audit groups after `after_wm`.
    pub fn changes_after(
        &self,
        after_wm: i64,
        limit: usize,
    ) -> Result<Vec<ChangeGroup>, StorageError> {
        if after_wm < 0 {
            return Err(StorageError::validation(
                "INVALID_WATERMARK",
                "after watermark must be >= 0",
            ));
        }
        if !(1..=500).contains(&limit) {
            return Err(StorageError::validation(
                "INVALID_LIMIT",
                "limit must be in 1..=500",
            ));
        }
        self.storage
            .with_read_tx(|tx| inferra_storage::load_changes_after_tx(tx, after_wm, limit))
    }

    pub fn list_query_ids(&self) -> Result<Vec<String>, StorageError> {
        self.storage.with_read_tx(load_all_query_ids_tx)
    }

    /// Return lightweight canonical hash & count summaries for all registered queries in one read tx.
    pub fn get_all_query_summaries(&self) -> Result<Vec<QuerySummary>, StorageError> {
        self.storage.with_read_tx(|tx| {
            let mut stmt = tx.prepare_cached(
                "SELECT q.query_id, q.projection, qa.confirmed_count, qa.unresolved_count,
                        qa.result_hash, qa.provenance_hash
                 FROM queries q
                 JOIN query_answers qa ON qa.query_id = q.query_id
                 ORDER BY q.query_id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? as usize,
                    r.get::<_, i64>(3)? as usize,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })?;

            let mut member_stmt = tx.prepare_cached(
                "SELECT entity_id, membership FROM query_answer_members
                 WHERE query_id = ?1 ORDER BY entity_id ASC",
            )?;

            let mut out = Vec::new();
            for row in rows {
                let (
                    query_id,
                    proj_s,
                    confirmed_count,
                    unresolved_count,
                    result_hash,
                    provenance_hash,
                ) = row?;
                let projection = match proj_s.as_str() {
                    "entities" => Projection::Entities,
                    "count" => Projection::Count,
                    other => {
                        return Err(StorageError::Internal(format!(
                            "invalid projection '{other}'"
                        )))
                    }
                };
                let mut confirmed_ids = Vec::new();
                let mut unresolved_ids = Vec::new();
                let mrows = member_stmt.query_map(params![&query_id], |mr| {
                    Ok((mr.get::<_, String>(0)?, mr.get::<_, String>(1)?))
                })?;
                for mr in mrows {
                    let (eid, m) = mr?;
                    if m == "confirmed" {
                        confirmed_ids.push(eid);
                    } else {
                        unresolved_ids.push(eid);
                    }
                }
                let confirmed_hash = inferra_core::sha256_hex(
                    serde_json::to_vec(&confirmed_ids)
                        .expect("confirmed list serializes")
                        .as_slice(),
                );
                let unresolved_hash = inferra_core::sha256_hex(
                    serde_json::to_vec(&unresolved_ids)
                        .expect("unresolved list serializes")
                        .as_slice(),
                );
                out.push(QuerySummary {
                    query_id,
                    projection,
                    confirmed_count,
                    unresolved_count,
                    confirmed_hash,
                    unresolved_hash,
                    result_hash,
                    provenance_hash,
                });
            }
            Ok(out)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutcomeKind {
    Confirmed,
    Unresolved,
    NonMatchOrAbsent,
}

fn outcome_kind(outcome: Option<&EntityEvalOutcome>) -> OutcomeKind {
    match outcome {
        Some(EntityEvalOutcome::Match { .. }) => OutcomeKind::Confirmed,
        Some(EntityEvalOutcome::Unknown { .. }) => OutcomeKind::Unresolved,
        Some(EntityEvalOutcome::NonMatch) | None => OutcomeKind::NonMatchOrAbsent,
    }
}

fn diff_changed_fields(
    old_facts: &[StoredFact],
    new_facts: &[StoredFact],
    version_changed: bool,
) -> Vec<FieldName> {
    let mut changed = Vec::new();
    for field in FieldName::ALL {
        let old_f = old_facts.iter().find(|f| f.attribute == field);
        let new_f = new_facts.iter().find(|f| f.attribute == field);
        let is_changed = match (old_f, new_f) {
            (None, None) => false,
            (Some(_), None) | (None, Some(_)) => true,
            (Some(a), Some(b)) => a != b || version_changed,
        };
        if is_changed {
            changed.push(field);
        }
    }
    changed
}

fn load_all_query_ids_tx(tx: &Transaction<'_>) -> Result<Vec<String>, StorageError> {
    let mut stmt = tx.prepare_cached("SELECT query_id FROM queries ORDER BY query_id ASC")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn load_candidate_queries_for_fields_tx(
    tx: &Transaction<'_>,
    fields: &[FieldName],
) -> Result<Vec<String>, StorageError> {
    let mut set = BTreeSet::new();
    let mut stmt = tx.prepare_cached(
        "SELECT query_id FROM query_field_registry WHERE field = ?1 ORDER BY query_id ASC",
    )?;
    for f in fields {
        let rows = stmt.query_map(params![f.as_str()], |r| r.get::<_, String>(0))?;
        for r in rows {
            set.insert(r?);
        }
    }
    Ok(set.into_iter().collect())
}

fn apply_entity_outcome_tx(
    tx: &Transaction<'_>,
    query_id: &str,
    entity_id: &str,
    outcome: Option<&EntityEvalOutcome>,
) -> Result<(), StorageError> {
    tx.execute(
        "DELETE FROM query_answer_members WHERE query_id = ?1 AND entity_id = ?2",
        params![query_id, entity_id],
    )?;
    tx.execute(
        "DELETE FROM query_answer_evidence WHERE query_id = ?1 AND entity_id = ?2",
        params![query_id, entity_id],
    )?;
    tx.execute(
        "DELETE FROM query_answer_unresolved_reasons WHERE query_id = ?1 AND entity_id = ?2",
        params![query_id, entity_id],
    )?;

    if let Some(out) = outcome {
        match out {
            EntityEvalOutcome::Match { evidence } => {
                tx.execute(
                    "INSERT INTO query_answer_members (query_id, entity_id, membership)
                     VALUES (?1, ?2, 'confirmed')",
                    params![query_id, entity_id],
                )?;
                for ev in evidence {
                    tx.execute(
                        "INSERT INTO query_answer_evidence (
                            query_id, entity_id, field, document_id, version, span_start, span_end
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            query_id,
                            &ev.entity_id,
                            ev.field.as_str(),
                            &ev.document_id,
                            ev.version,
                            ev.span.start as i64,
                            ev.span.end as i64
                        ],
                    )?;
                }
            }
            EntityEvalOutcome::Unknown { reasons } => {
                tx.execute(
                    "INSERT INTO query_answer_members (query_id, entity_id, membership)
                     VALUES (?1, ?2, 'unresolved')",
                    params![query_id, entity_id],
                )?;
                for ur in reasons {
                    tx.execute(
                        "INSERT INTO query_answer_unresolved_reasons (
                            query_id, entity_id, field, reason
                         ) VALUES (?1, ?2, ?3, ?4)",
                        params![
                            query_id,
                            &ur.entity_id,
                            ur.field.as_str(),
                            ur.reason.as_str()
                        ],
                    )?;
                }
            }
            EntityEvalOutcome::NonMatch => {}
        }
    }
    Ok(())
}

struct RecomputedState {
    confirmed: Vec<String>,
    unresolved: Vec<String>,
    evidence: Vec<EvidenceRef>,
    unresolved_reasons: Vec<UnresolvedReasonRef>,
    result_hash: String,
    provenance_hash: String,
}

fn collect_members_from_tables_tx(
    tx: &Transaction<'_>,
    plan: &CanonicalQueryPlan,
) -> Result<RecomputedState, StorageError> {
    let mut confirmed = Vec::new();
    let mut unresolved = Vec::new();
    {
        let mut stmt = tx.prepare_cached(
            "SELECT entity_id, membership
             FROM query_answer_members
             WHERE query_id = ?1
             ORDER BY entity_id ASC",
        )?;
        let rows = stmt.query_map(params![&plan.query_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for r in rows {
            let (eid, m) = r?;
            if m == "confirmed" {
                confirmed.push(eid);
            } else {
                unresolved.push(eid);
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
        let rows = stmt.query_map(params![&plan.query_id], |r| {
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
            evidence.push(EvidenceRef {
                entity_id,
                field: FieldName::parse(&field_s)?,
                document_id,
                version,
                span: inferra_core::Span {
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
        let rows = stmt.query_map(params![&plan.query_id], |r| {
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
                reason: inferra_core::UnknownReason::parse(&reason_s)?,
            });
        }
    }

    let result_hash = compute_result_hash(plan.projection, &confirmed, &unresolved);
    let provenance_hash = compute_provenance_hash(&evidence, &unresolved_reasons);

    Ok(RecomputedState {
        confirmed,
        unresolved,
        evidence,
        unresolved_reasons,
        result_hash,
        provenance_hash,
    })
}

fn init_query_answer_row_tx(
    tx: &Transaction<'_>,
    plan: &CanonicalQueryPlan,
    w0: i64,
) -> Result<QueryAnswer, StorageError> {
    let state = collect_members_from_tables_tx(tx, plan)?;
    tx.execute(
        "INSERT INTO query_answers (
            query_id, last_evaluated_watermark, confirmed_count, unresolved_count,
            result_hash, provenance_hash
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            &plan.query_id,
            w0,
            state.confirmed.len() as i64,
            state.unresolved.len() as i64,
            &state.result_hash,
            &state.provenance_hash
        ],
    )?;

    Ok(format_query_answer(
        plan,
        w0,
        w0,
        w0,
        "current",
        state.confirmed,
        state.unresolved,
        state.evidence,
        state.unresolved_reasons,
        state.result_hash,
        state.provenance_hash,
    ))
}

fn recompute_query_answer_from_members_tx(
    tx: &Transaction<'_>,
    plan: &CanonicalQueryPlan,
    watermark: i64,
) -> Result<RecomputedState, StorageError> {
    let state = collect_members_from_tables_tx(tx, plan)?;
    tx.execute(
        "UPDATE query_answers
         SET last_evaluated_watermark = ?1,
             confirmed_count = ?2,
             unresolved_count = ?3,
             result_hash = ?4,
             provenance_hash = ?5
         WHERE query_id = ?6",
        params![
            watermark,
            state.confirmed.len() as i64,
            state.unresolved.len() as i64,
            &state.result_hash,
            &state.provenance_hash,
            &plan.query_id
        ],
    )?;
    Ok(state)
}

fn build_current_answer_tx(
    tx: &Transaction<'_>,
    plan: &CanonicalQueryPlan,
    current_w: i64,
) -> Result<QueryAnswer, StorageError> {
    let persisted = load_persisted_answer_tx(tx, &plan.query_id)?.ok_or_else(|| {
        StorageError::Internal(format!("missing persisted answer for '{}'", plan.query_id))
    })?;
    Ok(format_query_answer(
        plan,
        current_w,
        current_w,
        persisted.last_evaluated_watermark,
        "current",
        persisted.confirmed_entities,
        persisted.unresolved_entities,
        persisted.evidence,
        persisted.unresolved_reasons,
        persisted.result_hash,
        persisted.provenance_hash,
    ))
}

fn evaluate_historical_snapshot_tx(
    tx: &Transaction<'_>,
    plan: &CanonicalQueryPlan,
    target_w: i64,
    current_w: i64,
) -> Result<QueryAnswer, StorageError> {
    let live_entities = load_live_entity_revisions_at_tx(tx, target_w)?;
    let mut confirmed = Vec::new();
    let mut unresolved = Vec::new();
    let mut evidence = Vec::new();
    let mut unresolved_reasons = Vec::new();

    for rev in &live_entities {
        let eid = rev
            .entity_id
            .as_deref()
            .expect("live entity revisions have entity_id");
        match evaluate_entity(plan, eid, &rev.document_id, rev.version, &rev.facts) {
            EntityEvalOutcome::Match { evidence: mut ev } => {
                confirmed.push(eid.to_owned());
                evidence.append(&mut ev);
            }
            EntityEvalOutcome::Unknown { mut reasons } => {
                unresolved.push(eid.to_owned());
                unresolved_reasons.append(&mut reasons);
            }
            EntityEvalOutcome::NonMatch => {}
        }
    }

    confirmed.sort();
    unresolved.sort();
    evidence.sort();
    unresolved_reasons.sort();

    let result_hash = compute_result_hash(plan.projection, &confirmed, &unresolved);
    let provenance_hash = compute_provenance_hash(&evidence, &unresolved_reasons);

    Ok(format_query_answer(
        plan,
        current_w,
        target_w,
        target_w,
        "historical_snapshot",
        confirmed,
        unresolved,
        evidence,
        unresolved_reasons,
        result_hash,
        provenance_hash,
    ))
}

#[allow(clippy::too_many_arguments)]
fn format_query_answer(
    plan: &CanonicalQueryPlan,
    processing_watermark: i64,
    requested_watermark: i64,
    last_evaluated_watermark: i64,
    freshness: &str,
    confirmed: Vec<String>,
    unresolved: Vec<String>,
    evidence: Vec<EvidenceRef>,
    unresolved_reasons: Vec<UnresolvedReasonRef>,
    result_hash: String,
    provenance_hash: String,
) -> QueryAnswer {
    let confirmed_count = confirmed.len();
    let unresolved_count = unresolved.len();
    let (confirmed_entities, unresolved_entities) = match plan.projection {
        Projection::Entities => (Some(confirmed), Some(unresolved)),
        Projection::Count => (None, None),
    };
    QueryAnswer {
        query_id: plan.query_id.clone(),
        plan_hash: plan.plan_hash.clone(),
        as_of: plan.as_of,
        projection: plan.projection,
        scope: SCOPE_NOTICE.to_owned(),
        processing_watermark,
        requested_watermark,
        last_evaluated_watermark,
        freshness: freshness.to_owned(),
        confirmed_entities,
        unresolved_entities,
        confirmed_count,
        unresolved_count,
        evidence,
        unresolved_reasons,
        result_hash,
        provenance_hash,
    }
}
