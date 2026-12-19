pub mod error;
pub mod extract;
pub mod lexical;
pub mod query;
pub mod schema;

pub use error::CoreError;
pub use extract::{FactExtractor, StructuredKvExtractor, STRUCTURED_KV_EXTRACTOR_VERSION};
pub use lexical::{
    direct_scan_bm25, tokenize, validate_search_request, Bm25Index, LiveDocument, SearchHit,
    BM25_B, BM25_K1, MAX_SEARCH_QUERY_BYTES, MAX_TOP_K,
};
pub use query::{
    compute_provenance_hash, compute_result_hash, evaluate_entity, CanonicalPredicate,
    CanonicalQueryPlan, EntityEvalOutcome, EvidenceRef, PredicateInput, Projection, QueryAnswer,
    StoredFact, TruthValue, TypedQueryInput, UnknownReason, UnresolvedReasonRef,
    MAX_PREDICATES_PER_QUERY,
};
pub use schema::{
    parse_strict_iso_date, sha256_hex, validate_non_empty_id, DocumentMutationInput, FactInput,
    FactStatus, FieldName, FieldType, Operator, Span, TypedValue, ValidatedFact, ValidatedMutation,
    MAX_CONTENT_BYTES, MAX_FACTS_PER_MUTATION, MAX_ID_LEN,
};
