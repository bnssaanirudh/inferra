pub mod error;
pub mod lexical_segments;
pub mod migrations;
pub mod native_vectors;
pub mod native_typed;
pub mod store;

pub use error::StorageError;
pub use lexical_segments::{
    compact_lexical_segments_tx, index_live_revision_tx, lexical_corpus_stats_tx,
    search_persistent_segments_tx, search_persistent_segments_with_stats_tx, segment_stats_tx,
    LexicalCorpusStats, SegmentCompactionResult, SegmentStats,
};
pub use migrations::{run_migrations, LATEST_SCHEMA_VERSION};
pub use store::{
    committed_watermark_tx, current_watermark_tx, load_all_query_plans_tx, load_changes_after_tx,
    load_document_revision_at_tx, load_facts_for_revision_tx, load_live_documents_at_tx,
    load_live_entity_revisions_at_tx, load_persisted_answer_tx, load_query_plan_tx,
    prepare_and_write_revision_tx, processed_watermark_tx, set_committed_watermark_tx,
    set_current_watermark_tx, set_processed_watermark_tx, watermark_status_tx, AffectedQueryAudit,
    ChangeGroup, DocumentMeta, FailureHook, MutationReceipt, PersistedAnswerState, Storage,
    VisibleRevision, WatermarkStatus, WriteRevisionOutcome,
};
