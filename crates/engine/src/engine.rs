use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use rusqlite::{params, Transaction};
use serde::{Deserialize, Serialize};

use inferra_core::{
    compute_provenance_hash, compute_result_hash, evaluate_entity, validate_search_request,
    Bm25Index, CanonicalQueryPlan, DocumentMutationInput, EntityEvalOutcome, EvidenceRef,
    FactExtractor, FieldName, Projection, QueryAnswer, SearchHit, StoredFact,
    StructuredKvExtractor, TypedQueryInput, UnresolvedReasonRef,
};
use inferra_storage::{
    committed_watermark_tx, lexical_corpus_stats_tx, load_all_query_plans_tx,
    load_document_revision_at_tx,
    load_live_documents_at_tx, load_live_entity_revisions_at_tx, load_persisted_answer_tx,
    load_query_plan_tx, prepare_and_write_revision_tx, processed_watermark_tx,
    search_persistent_segments_with_stats_tx, set_committed_watermark_tx, set_processed_watermark_tx,
    watermark_status_tx, ChangeGroup, FailureHook, LexicalCorpusStats, MutationReceipt,
    SegmentCompactionResult,
    SegmentStats, Storage, StorageError, WatermarkStatus, WriteRevisionOutcome,
};

use crate::predicate_index::PredicateRefutationIndex;

pub const DEFAULT_MAX_ACTIVE_QUERIES: usize = 32;
pub const SCOPE_NOTICE: &str =
    "Exact relative to validated SQLite store, explicit as_of date, watermark W, and typed grammar.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegistryMode {
    Conservative,
    #[default]
    Selective,
}

impl RegistryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Conservative => "conservative",
            Self::Selective => "selective",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MaterializeMode {
    #[default]
    Sync,
    Deferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    PersistentSegments,
    SnapshotRebuild,
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub max_active_queries: usize,
    pub registry_mode: RegistryMode,
    pub materialize_mode: MaterializeMode,
    pub search_mode: SearchMode,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_active_queries: DEFAULT_MAX_ACTIVE_QUERIES,
            registry_mode: RegistryMode::Selective,
            materialize_mode: MaterializeMode::Sync,
            search_mode: SearchMode::PersistentSegments,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationApplyResult {
    pub receipt: MutationReceipt,
    pub fallback_all_queries: bool,
    pub candidate_queries: usize,
    pub pruned_by_predicate: usize,
    pub skipped_noop_queries: usize,
    pub reevaluated_queries: usize,
    pub entity_evaluations: usize,
    pub materialized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractAndIngestInput {
    pub document_id: String,
    #[serde(default)]
    pub entity_id: Option<String>,
    pub version: i64,
    pub source_timestamp: String,
    pub content: String,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractApplyResult {
    pub extractor_version: String,
    pub extracted_fact_count: usize,
    pub mutation: MutationApplyResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatchUpResult {
    pub previous_processed_watermark: i64,
    pub new_processed_watermark: i64,
    pub committed_watermark: i64,
    pub mutations_materialized: usize,
    pub total_reevaluated_queries: usize,
    pub total_entity_evaluations: usize,
    pub total_pruned_by_predicate: usize,
    pub total_skipped_noop_queries: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResponse {
    pub watermark: i64,
    pub total_live_documents: usize,
    pub search_mode: SearchMode,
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
    lexical_stats_cache: Arc<RwLock<BTreeMap<i64, LexicalCorpusStats>>>,
    predicate_index: Arc<RwLock<Option<PredicateRefutationIndex>>>,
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
            lexical_stats_cache: Arc::new(RwLock::new(BTreeMap::new())),
            predicate_index: Arc::new(RwLock::new(None)),
        })
    }

    pub fn from_storage(storage: Storage, config: EngineConfig) -> Self {
        Self {
            storage,
            config,
            lexical_cache: Arc::new(RwLock::new(None)),
            lexical_stats_cache: Arc::new(RwLock::new(BTreeMap::new())),
            predicate_index: Arc::new(RwLock::new(None)),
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

    pub fn watermark_status(&self) -> Result<WatermarkStatus, StorageError> {
        self.storage.watermark_status()
    }

    pub fn set_failure_hook(&self, hook: FailureHook) {
        self.storage.set_failure_hook(hook);
    }

    pub fn compact_lexical_segments(&self) -> Result<SegmentCompactionResult, StorageError> {
        self.storage.compact_lexical_segments()
    }

    pub fn lexical_segment_stats(&self) -> Result<SegmentStats, StorageError> {
        self.storage.lexical_segment_stats()
    }

    /// Extract structured supplier facts using the deterministic `structured-kv-v1` adapter
    /// and ingest the resulting revision through the standard validated mutation pipeline.
    pub fn extract_and_apply_mutation(
        &self,
        input: ExtractAndIngestInput,
    ) -> Result<ExtractApplyResult, StorageError> {
        let extractor = StructuredKvExtractor;
        let facts = if input.entity_id.is_some() {
            extractor.extract(&input.content)?
        } else {
            Vec::new()
        };
        let extracted_fact_count = facts.len();
        let mutation_input = DocumentMutationInput {
            document_id: input.document_id,
            entity_id: input.entity_id,
            version: input.version,
            source_timestamp: input.source_timestamp,
            content: input.content,
            tombstone: false,
            facts,
            extractor_version: extractor.version().to_owned(),
            idempotency_key: input.idempotency_key,
        };
        let mutation = self.apply_mutation(mutation_input)?;
        Ok(ExtractApplyResult {
            extractor_version: extractor.version().to_owned(),
            extracted_fact_count,
            mutation,
        })
    }

    /// Apply a document mutation atomically with persistent lexical segment indexing.
    /// In `MaterializeMode::Sync`, also updates typed query answers and advances both
    /// `committed_watermark` and `processed_watermark` atomically.
    /// In `MaterializeMode::Deferred`, enqueues the mutation in `mutation_queue` and only
    /// advances `committed_watermark`, leaving `processed_watermark` until `catch_up*` runs.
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
                    pruned_by_predicate: 0,
                    skipped_noop_queries: 0,
                    reevaluated_queries: 0,
                    entity_evaluations: 0,
                    materialized: true,
                }),
                WriteRevisionOutcome::Applied {
                    new_watermark,
                    receipt,
                    old_state,
                } => {
                    storage.check_failure_hook(FailureHook::BeforeCommitAfterHistoryWrite)?;

                    match self.config.materialize_mode {
                        MaterializeMode::Deferred => {
                            tx.execute(
                                "INSERT INTO mutations (
                                    watermark, document_id, entity_id, version, tombstone,
                                    fallback_all_queries, candidate_query_count, reevaluated_query_count
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0)",
                                params![
                                    new_watermark,
                                    &validated.document_id,
                                    &validated.entity_id,
                                    validated.version,
                                    if validated.tombstone { 1 } else { 0 }
                                ],
                            )?;
                            tx.execute(
                                "INSERT INTO mutation_queue (watermark, materialized) VALUES (?1, 0)",
                                params![new_watermark],
                            )?;
                            storage.check_failure_hook(
                                FailureHook::BeforeCommitAfterAnswerUpdate,
                            )?;
                            set_committed_watermark_tx(tx, new_watermark)?;

                            Ok(MutationApplyResult {
                                receipt,
                                fallback_all_queries: false,
                                candidate_queries: 0,
                                pruned_by_predicate: 0,
                                skipped_noop_queries: 0,
                                reevaluated_queries: 0,
                                entity_evaluations: 0,
                                materialized: false,
                            })
                        }
                        MaterializeMode::Sync => {
                            let new_facts: Vec<StoredFact> =
                                validated.facts.iter().map(StoredFact::from).collect();
                            let stats = self.materialize_delta_tx(
                                tx,
                                new_watermark,
                                &validated.document_id,
                                validated.entity_id.as_deref(),
                                validated.version,
                                validated.tombstone,
                                old_state.as_ref(),
                                &new_facts,
                                false,
                            )?;
                            tx.execute(
                                "INSERT INTO mutation_queue (watermark, materialized) VALUES (?1, 1)",
                                params![new_watermark],
                            )?;

                            storage.check_failure_hook(
                                FailureHook::BeforeCommitAfterAnswerUpdate,
                            )?;
                            set_committed_watermark_tx(tx, new_watermark)?;
                            set_processed_watermark_tx(tx, new_watermark)?;

                            Ok(MutationApplyResult {
                                receipt,
                                fallback_all_queries: stats.fallback_all_queries,
                                candidate_queries: stats.candidate_queries,
                                pruned_by_predicate: stats.pruned_by_predicate,
                                skipped_noop_queries: stats.skipped_noop_queries,
                                reevaluated_queries: stats.reevaluated_queries,
                                entity_evaluations: stats.entity_evaluations,
                                materialized: true,
                            })
                        }
                    }
                }
            }
        })?;

        if !result.receipt.deduplicated {
            if let Ok(mut guard) = self.lexical_cache.write() {
                *guard = None;
            }
        }

        Ok(result)
    }

    /// Materialize all queued unmaterialized mutations up to `committed_watermark`.
    pub fn catch_up(&self) -> Result<CatchUpResult, StorageError> {
        let committed = self.storage.with_read_tx(committed_watermark_tx)?;
        self.catch_up_to(committed)
    }

    /// Materialize queued mutations in ascending watermark order up to `target_watermark`.
    pub fn catch_up_to(&self, target_watermark: i64) -> Result<CatchUpResult, StorageError> {
        self.storage.with_write_tx(|tx, storage| {
            let committed_w = committed_watermark_tx(tx)?;
            let prev_processed = processed_watermark_tx(tx)?;
            if target_watermark < prev_processed || target_watermark > committed_w {
                return Err(StorageError::validation(
                    "INVALID_CATCHUP_WATERMARK",
                    format!(
                        "catch-up target {target_watermark} must be in {prev_processed}..={committed_w}"
                    ),
                ));
            }
            if target_watermark == prev_processed {
                return Ok(CatchUpResult {
                    previous_processed_watermark: prev_processed,
                    new_processed_watermark: prev_processed,
                    committed_watermark: committed_w,
                    mutations_materialized: 0,
                    total_reevaluated_queries: 0,
                    total_entity_evaluations: 0,
                    total_pruned_by_predicate: 0,
                    total_skipped_noop_queries: 0,
                });
            }

            let pending: Vec<(i64, String, Option<String>, i64, bool)> = {
                let mut stmt = tx.prepare(
                    "SELECT m.watermark, m.document_id, m.entity_id, m.version, m.tombstone
                     FROM mutations m
                     JOIN mutation_queue mq ON mq.watermark = m.watermark
                     WHERE mq.materialized = 0 AND m.watermark > ?1 AND m.watermark <= ?2
                     ORDER BY m.watermark ASC",
                )?;
                let rows = stmt.query_map(params![prev_processed, target_watermark], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, i64>(4)? != 0,
                    ))
                })?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                out
            };

            let mut total_reeval = 0usize;
            let mut total_ent_eval = 0usize;
            let mut total_pruned = 0usize;
            let mut total_skipped = 0usize;
            let mut count = 0usize;

            for (wm, doc_id, eid, ver, tombstone) in pending {
                let old_state = if wm > 1 {
                    load_document_revision_at_tx(tx, &doc_id, wm - 1)?
                } else {
                    None
                };
                let new_state = load_document_revision_at_tx(tx, &doc_id, wm)?
                    .ok_or_else(|| StorageError::Internal(format!("missing revision for '{doc_id}' at W={wm}")))?;

                let stats = self.materialize_delta_tx(
                    tx,
                    wm,
                    &doc_id,
                    eid.as_deref(),
                    ver,
                    tombstone,
                    old_state.as_ref(),
                    &new_state.facts,
                    true,
                )?;
                tx.execute(
                    "UPDATE mutation_queue SET materialized = 1 WHERE watermark = ?1",
                    params![wm],
                )?;

                count += 1;
                total_reeval += stats.reevaluated_queries;
                total_ent_eval += stats.entity_evaluations;
                total_pruned += stats.pruned_by_predicate;
                total_skipped += stats.skipped_noop_queries;
            }

            storage.check_failure_hook(FailureHook::BeforeCommitAfterAnswerUpdate)?;
            set_processed_watermark_tx(tx, target_watermark)?;

            Ok(CatchUpResult {
                previous_processed_watermark: prev_processed,
                new_processed_watermark: target_watermark,
                committed_watermark: committed_w,
                mutations_materialized: count,
                total_reevaluated_queries: total_reeval,
                total_entity_evaluations: total_ent_eval,
                total_pruned_by_predicate: total_pruned,
                total_skipped_noop_queries: total_skipped,
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn materialize_delta_tx(
        &self,
        tx: &Transaction<'_>,
        watermark: i64,
        document_id: &str,
        entity_id: Option<&str>,
        version: i64,
        tombstone: bool,
        old_state: Option<&inferra_storage::VisibleRevision>,
        new_facts: &[StoredFact],
        update_existing_mutation_row: bool,
    ) -> Result<MaterializeStats, StorageError> {
        let mut fallback_all = false;
        let mut pruned_by_predicate = 0usize;
        let mut skipped_noop_queries = 0usize;
        let mut reevaluated_queries = 0usize;
        let mut entity_evaluations = 0usize;
        let mut candidate_count = 0usize;

        // Collect candidate work according to RegistryMode.
        let (candidate_ids, base_reason): (Vec<String>, &'static str) = match entity_id {
            None => (Vec::new(), "lexical_only"),
            Some(eid) => {
                let old_live = old_state.is_some_and(|s| !s.tombstone);
                let new_live = !tombstone;

                match self.config.registry_mode {
                    RegistryMode::Conservative => {
                        if !old_live && new_live {
                            fallback_all = true;
                            let all_ids = load_all_query_ids_tx(tx)?;
                            let reason = if old_state.is_none() {
                                "entity_inserted"
                            } else {
                                "entity_restored"
                            };
                            (all_ids, reason)
                        } else if old_live && !new_live {
                            fallback_all = true;
                            (load_all_query_ids_tx(tx)?, "entity_deleted")
                        } else if old_live && new_live {
                            let prev = old_state.expect("old_live implies old_state");
                            let changed = diff_changed_fields(
                                &prev.facts,
                                new_facts,
                                prev.version != version,
                            );
                            (
                                load_candidate_queries_for_fields_tx(tx, &changed)?,
                                "fact_or_provenance_delta",
                            )
                        } else {
                            (Vec::new(), "repeated_tombstone")
                        }
                    }
                    RegistryMode::Selective => {
                        if !old_live && new_live {
                            let pred_idx = self.ensure_predicate_index_tx(tx)?;
                            let total_q = pred_idx.all_query_ids().count();
                            let surviving = pred_idx.surviving_queries(new_facts);
                            pruned_by_predicate = total_q.saturating_sub(surviving.len());
                            let reason = if old_state.is_none() {
                                "entity_inserted"
                            } else {
                                "entity_restored"
                            };
                            (surviving, reason)
                        } else if old_live && !new_live {
                            // Reverse membership lookup: only queries holding `eid` as confirmed or
                            // unresolved can possibly change when `eid` is tombstoned.
                            let total_q: i64 =
                                tx.query_row("SELECT COUNT(*) FROM queries", [], |r| r.get(0))?;
                            let affected = load_queries_holding_entity_tx(tx, eid)?;
                            pruned_by_predicate = (total_q as usize).saturating_sub(affected.len());
                            (affected, "entity_deleted")
                        } else if old_live && new_live {
                            let prev = old_state.expect("old_live implies old_state");
                            let changed = diff_changed_fields(
                                &prev.facts,
                                new_facts,
                                prev.version != version,
                            );
                            (
                                load_candidate_queries_for_fields_tx(tx, &changed)?,
                                "fact_or_provenance_delta",
                            )
                        } else {
                            (Vec::new(), "repeated_tombstone")
                        }
                    }
                }
            }
        };

        candidate_count = candidate_count.max(candidate_ids.len());

        if !update_existing_mutation_row {
            tx.execute(
                "INSERT INTO mutations (
                    watermark, document_id, entity_id, version, tombstone,
                    fallback_all_queries, candidate_query_count, reevaluated_query_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
                params![
                    watermark,
                    document_id,
                    entity_id,
                    version,
                    if tombstone { 1 } else { 0 },
                    if fallback_all { 1 } else { 0 },
                    candidate_count as i64
                ],
            )?;
        }

        if let Some(eid) = entity_id {
            let old_live = old_state.is_some_and(|s| !s.tombstone);
            let new_live = !tombstone;

            for qid in &candidate_ids {
                let (plan, _) = load_query_plan_tx(tx, qid)?.ok_or_else(|| {
                    StorageError::Internal(format!("missing plan for query '{qid}'"))
                })?;

                let old_outcome = if old_live {
                    let prev = old_state.unwrap();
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
                    Some(evaluate_entity(&plan, eid, document_id, version, new_facts))
                } else {
                    None
                };

                // In Selective mode, skip SQLite table writes, full-member rescans, and audit
                // noise when the entity outcome is provably unchanged (e.g. NON_MATCH->NON_MATCH,
                // or identical unresolved reasons).
                if self.config.registry_mode == RegistryMode::Selective {
                    let unchanged = match (&old_outcome, &new_outcome) {
                        (None, None) => true,
                        (None, Some(EntityEvalOutcome::NonMatch)) => true,
                        (Some(EntityEvalOutcome::NonMatch), None) => true,
                        (Some(a), Some(b)) => a == b,
                        _ => false,
                    };
                    if unchanged {
                        skipped_noop_queries += 1;
                        continue;
                    }
                }

                let prev_answer = load_persisted_answer_tx(tx, qid)?.ok_or_else(|| {
                    StorageError::Internal(format!("missing answer row for query '{qid}'"))
                })?;

                apply_entity_outcome_tx(tx, qid, eid, new_outcome.as_ref())?;
                let updated = recompute_query_answer_from_members_tx(tx, &plan, watermark)?;
                reevaluated_queries += 1;

                let old_kind = outcome_kind(old_outcome.as_ref());
                let new_kind = outcome_kind(new_outcome.as_ref());
                let membership_changed =
                    (old_kind == OutcomeKind::Confirmed) != (new_kind == OutcomeKind::Confirmed);
                let unresolved_changed =
                    (old_kind == OutcomeKind::Unresolved) != (new_kind == OutcomeKind::Unresolved);
                let provenance_changed = prev_answer.provenance_hash != updated.provenance_hash;

                let audit_reason =
                    if !membership_changed && !unresolved_changed && !provenance_changed {
                        "candidate_no_change"
                    } else if !membership_changed && !unresolved_changed && provenance_changed {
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
                        watermark,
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

        tx.execute(
            "UPDATE mutations
             SET fallback_all_queries = ?1,
                 candidate_query_count = ?2,
                 reevaluated_query_count = ?3
             WHERE watermark = ?4",
            params![
                if fallback_all { 1 } else { 0 },
                candidate_count as i64,
                reevaluated_queries as i64,
                watermark
            ],
        )?;

        Ok(MaterializeStats {
            fallback_all_queries: fallback_all,
            candidate_queries: candidate_count,
            pruned_by_predicate,
            skipped_noop_queries,
            reevaluated_queries,
            entity_evaluations,
        })
    }

    fn ensure_predicate_index_tx(
        &self,
        tx: &Transaction<'_>,
    ) -> Result<PredicateRefutationIndex, StorageError> {
        if let Ok(guard) = self.predicate_index.read() {
            if let Some(ref idx) = *guard {
                return Ok(idx.clone());
            }
        }
        let plans = load_all_query_plans_tx(tx)?;
        let built = PredicateRefutationIndex::build_from_plans(plans);
        if let Ok(mut guard) = self.predicate_index.write() {
            *guard = Some(built.clone());
        }
        Ok(built)
    }

    /// Register an immutable query plan initialized at `processed_watermark` (`W0`).
    /// Initializing at `processed_watermark` keeps registration consistent even when
    /// `MaterializeMode::Deferred` has queued lag (`committed_watermark > processed_watermark`).
    pub fn register_query(
        &self,
        input: TypedQueryInput,
    ) -> Result<(QueryAnswer, bool), StorageError> {
        let plan = CanonicalQueryPlan::compile(input)?;

        let (answer, created) = self.storage.with_write_tx(|tx, _| {
            let wm_status = watermark_status_tx(tx)?;
            if let Some((existing_plan, _)) = load_query_plan_tx(tx, &plan.query_id)? {
                if existing_plan.plan_hash == plan.plan_hash {
                    let answer = build_current_answer_tx(tx, &existing_plan, wm_status)?;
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

            let w0 = wm_status.processed_watermark;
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

            let answer = init_query_answer_row_tx(tx, &plan, wm_status)?;
            Ok((answer, true))
        })?;

        if created {
            if let Ok(mut guard) = self.predicate_index.write() {
                if let Some(ref mut idx) = *guard {
                    idx.insert_plan(plan);
                }
            }
        }

        Ok((answer, created))
    }

    /// Retrieve current materialized answer or historical snapshot evaluation at watermark W.
    pub fn get_query_answer(
        &self,
        query_id: &str,
        watermark: Option<i64>,
    ) -> Result<QueryAnswer, StorageError> {
        self.storage.with_read_tx(|tx| {
            let (plan, _) = load_query_plan_tx(tx, query_id)?.ok_or_else(|| {
                StorageError::not_found("QUERY_NOT_FOUND", format!("query '{query_id}' not found"))
            })?;
            let wm_status = watermark_status_tx(tx)?;

            match watermark {
                None => build_current_answer_tx(tx, &plan, wm_status),
                Some(target_w) => {
                    if target_w < 0 || target_w > wm_status.committed_watermark {
                        return Err(StorageError::not_found(
                            "UNKNOWN_WATERMARK",
                            format!(
                                "requested watermark {target_w} is outside valid range 0..={}",
                                wm_status.committed_watermark
                            ),
                        ));
                    }
                    if target_w == wm_status.processed_watermark && wm_status.lag == 0 {
                        build_current_answer_tx(tx, &plan, wm_status)
                    } else {
                        evaluate_historical_snapshot_tx(
                            tx,
                            &plan,
                            target_w,
                            wm_status.processed_watermark,
                        )
                    }
                }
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
        self.search_with_mode(text, top_k, watermark, self.config.search_mode)
    }

    pub fn search_with_mode(
        &self,
        text: &str,
        top_k: usize,
        watermark: Option<i64>,
        mode: SearchMode,
    ) -> Result<SearchResponse, StorageError> {
        validate_search_request(text, top_k)?;

        self.storage.with_read_tx(|tx| {
            let committed_w = committed_watermark_tx(tx)?;
            let target_w = watermark.unwrap_or(committed_w);

            if target_w < 0 || target_w > committed_w {
                return Err(StorageError::not_found(
                    "UNKNOWN_WATERMARK",
                    format!(
                        "requested watermark {target_w} is outside valid range 0..={committed_w}"
                    ),
                ));
            }

            match mode {
                SearchMode::PersistentSegments => {
                    let cached = self
                        .lexical_stats_cache
                        .read()
                        .ok()
                        .and_then(|guard| guard.get(&target_w).copied());
                    let stats = match cached {
                        Some(stats) => stats,
                        None => {
                            let stats = lexical_corpus_stats_tx(tx, target_w)?;
                            if let Ok(mut guard) = self.lexical_stats_cache.write() {
                                guard.insert(target_w, stats);
                                while guard.len() > 8 {
                                    let _ = guard.pop_first();
                                }
                            }
                            stats
                        }
                    };
                    let (total_live_documents, hits) = search_persistent_segments_with_stats_tx(
                        tx, text, top_k, target_w, stats,
                    )?;
                    Ok(SearchResponse {
                        watermark: target_w,
                        total_live_documents,
                        search_mode: SearchMode::PersistentSegments,
                        hits,
                    })
                }
                SearchMode::SnapshotRebuild => {
                    if target_w == committed_w {
                        if let Ok(guard) = self.lexical_cache.read() {
                            if let Some((cached_w, ref idx)) = *guard {
                                if cached_w == committed_w {
                                    let hits = idx.search(text, top_k)?;
                                    return Ok(SearchResponse {
                                        watermark: target_w,
                                        total_live_documents: idx.doc_count(),
                                        search_mode: SearchMode::SnapshotRebuild,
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

                    if target_w == committed_w {
                        if let Ok(mut guard) = self.lexical_cache.write() {
                            *guard = Some((committed_w, idx));
                        }
                    }

                    Ok(SearchResponse {
                        watermark: target_w,
                        total_live_documents,
                        search_mode: SearchMode::SnapshotRebuild,
                        hits,
                    })
                }
            }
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

struct MaterializeStats {
    fallback_all_queries: bool,
    candidate_queries: usize,
    pruned_by_predicate: usize,
    skipped_noop_queries: usize,
    reevaluated_queries: usize,
    entity_evaluations: usize,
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

fn load_queries_holding_entity_tx(
    tx: &Transaction<'_>,
    entity_id: &str,
) -> Result<Vec<String>, StorageError> {
    let mut stmt = tx.prepare_cached(
        "SELECT query_id FROM query_answer_members WHERE entity_id = ?1 ORDER BY query_id ASC",
    )?;
    let rows = stmt.query_map(params![entity_id], |r| r.get::<_, String>(0))?;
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
    wm_status: WatermarkStatus,
) -> Result<QueryAnswer, StorageError> {
    let w0 = wm_status.processed_watermark;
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

    let freshness = if wm_status.lag > 0 {
        "stale_lagging"
    } else {
        "current"
    };

    Ok(format_query_answer(
        plan,
        w0,
        w0,
        w0,
        freshness,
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
    wm_status: WatermarkStatus,
) -> Result<QueryAnswer, StorageError> {
    let persisted = load_persisted_answer_tx(tx, &plan.query_id)?.ok_or_else(|| {
        StorageError::Internal(format!("missing persisted answer for '{}'", plan.query_id))
    })?;
    let freshness = if wm_status.lag > 0 {
        "stale_lagging"
    } else {
        "current"
    };
    Ok(format_query_answer(
        plan,
        wm_status.processed_watermark,
        wm_status.processed_watermark,
        persisted.last_evaluated_watermark,
        freshness,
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
    processing_w: i64,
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
        processing_w,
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
