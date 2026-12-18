-- Inferra v0.1.0-alpha initial schema (schema_version = 1)

CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS metadata (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

INSERT OR IGNORE INTO metadata (key, value) VALUES ('current_watermark', '0');
INSERT OR IGNORE INTO metadata (key, value) VALUES ('schema_version', '1');

CREATE TABLE IF NOT EXISTS documents (
    document_id TEXT PRIMARY KEY,
    entity_id TEXT UNIQUE,
    latest_version INTEGER NOT NULL,
    latest_watermark INTEGER NOT NULL,
    latest_tombstone INTEGER NOT NULL CHECK (latest_tombstone IN (0, 1))
);

CREATE TABLE IF NOT EXISTS revisions (
    revision_id INTEGER PRIMARY KEY AUTOINCREMENT,
    document_id TEXT NOT NULL REFERENCES documents(document_id),
    entity_id TEXT,
    version INTEGER NOT NULL,
    accepted_watermark INTEGER NOT NULL UNIQUE,
    source_timestamp TEXT NOT NULL,
    content TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    tombstone INTEGER NOT NULL CHECK (tombstone IN (0, 1)),
    extractor_version TEXT NOT NULL,
    request_fingerprint TEXT NOT NULL,
    UNIQUE (document_id, version)
);

CREATE INDEX IF NOT EXISTS idx_revisions_doc_wm
    ON revisions (document_id, accepted_watermark DESC);
CREATE INDEX IF NOT EXISTS idx_revisions_wm
    ON revisions (accepted_watermark);
CREATE INDEX IF NOT EXISTS idx_revisions_entity_wm
    ON revisions (entity_id, accepted_watermark DESC);

CREATE TABLE IF NOT EXISTS revision_facts (
    fact_id INTEGER PRIMARY KEY AUTOINCREMENT,
    revision_id INTEGER NOT NULL REFERENCES revisions(revision_id) ON DELETE CASCADE,
    document_id TEXT NOT NULL,
    entity_id TEXT,
    accepted_watermark INTEGER NOT NULL,
    attribute TEXT NOT NULL CHECK (attribute IN ('certification_active', 'contract_expiry', 'country', 'risk_score')),
    status TEXT NOT NULL CHECK (status IN ('known', 'unknown')),
    value_type TEXT NOT NULL CHECK (value_type IN ('boolean', 'date', 'string', 'integer')),
    value_bool INTEGER CHECK (value_bool IN (0, 1)),
    value_date TEXT,
    value_str TEXT,
    value_int INTEGER,
    span_start INTEGER NOT NULL,
    span_end INTEGER NOT NULL,
    valid_from TEXT,
    valid_to TEXT,
    UNIQUE (revision_id, attribute)
);

CREATE INDEX IF NOT EXISTS idx_facts_rev
    ON revision_facts (revision_id);
CREATE INDEX IF NOT EXISTS idx_facts_wm
    ON revision_facts (accepted_watermark);
CREATE INDEX IF NOT EXISTS idx_facts_attr
    ON revision_facts (attribute);

CREATE TABLE IF NOT EXISTS idempotency_keys (
    idempotency_key TEXT PRIMARY KEY,
    request_fingerprint TEXT NOT NULL,
    document_id TEXT NOT NULL,
    entity_id TEXT,
    version INTEGER NOT NULL,
    accepted_watermark INTEGER NOT NULL,
    content_hash TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS queries (
    query_id TEXT PRIMARY KEY,
    as_of TEXT NOT NULL,
    projection TEXT NOT NULL CHECK (projection IN ('entities', 'count')),
    canonical_predicates_json TEXT NOT NULL,
    plan_hash TEXT NOT NULL,
    registered_watermark INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS query_field_registry (
    field TEXT NOT NULL CHECK (field IN ('certification_active', 'contract_expiry', 'country', 'risk_score')),
    query_id TEXT NOT NULL REFERENCES queries(query_id) ON DELETE CASCADE,
    PRIMARY KEY (field, query_id)
);

CREATE INDEX IF NOT EXISTS idx_registry_field
    ON query_field_registry (field);

CREATE TABLE IF NOT EXISTS query_answers (
    query_id TEXT PRIMARY KEY REFERENCES queries(query_id) ON DELETE CASCADE,
    last_evaluated_watermark INTEGER NOT NULL,
    confirmed_count INTEGER NOT NULL,
    unresolved_count INTEGER NOT NULL,
    result_hash TEXT NOT NULL,
    provenance_hash TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS query_answer_members (
    query_id TEXT NOT NULL REFERENCES queries(query_id) ON DELETE CASCADE,
    entity_id TEXT NOT NULL,
    membership TEXT NOT NULL CHECK (membership IN ('confirmed', 'unresolved')),
    PRIMARY KEY (query_id, entity_id)
);

CREATE INDEX IF NOT EXISTS idx_answer_members_query
    ON query_answer_members (query_id, membership, entity_id);

CREATE TABLE IF NOT EXISTS query_answer_evidence (
    query_id TEXT NOT NULL REFERENCES queries(query_id) ON DELETE CASCADE,
    entity_id TEXT NOT NULL,
    field TEXT NOT NULL,
    document_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    span_start INTEGER NOT NULL,
    span_end INTEGER NOT NULL,
    PRIMARY KEY (query_id, entity_id, field)
);

CREATE TABLE IF NOT EXISTS query_answer_unresolved_reasons (
    query_id TEXT NOT NULL REFERENCES queries(query_id) ON DELETE CASCADE,
    entity_id TEXT NOT NULL,
    field TEXT NOT NULL,
    reason TEXT NOT NULL CHECK (reason IN ('missing_fact', 'explicit_unknown', 'out_of_validity')),
    PRIMARY KEY (query_id, entity_id, field)
);

CREATE TABLE IF NOT EXISTS mutations (
    watermark INTEGER PRIMARY KEY,
    document_id TEXT NOT NULL,
    entity_id TEXT,
    version INTEGER NOT NULL,
    tombstone INTEGER NOT NULL CHECK (tombstone IN (0, 1)),
    fallback_all_queries INTEGER NOT NULL CHECK (fallback_all_queries IN (0, 1)),
    candidate_query_count INTEGER NOT NULL,
    reevaluated_query_count INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS query_change_audit (
    audit_id INTEGER PRIMARY KEY AUTOINCREMENT,
    watermark INTEGER NOT NULL REFERENCES mutations(watermark),
    query_id TEXT NOT NULL REFERENCES queries(query_id),
    reevaluated INTEGER NOT NULL CHECK (reevaluated IN (0, 1)),
    membership_changed INTEGER NOT NULL CHECK (membership_changed IN (0, 1)),
    unresolved_changed INTEGER NOT NULL CHECK (unresolved_changed IN (0, 1)),
    provenance_changed INTEGER NOT NULL CHECK (provenance_changed IN (0, 1)),
    reason TEXT NOT NULL,
    old_result_hash TEXT,
    new_result_hash TEXT NOT NULL,
    old_provenance_hash TEXT,
    new_provenance_hash TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_audit_wm
    ON query_change_audit (watermark);
