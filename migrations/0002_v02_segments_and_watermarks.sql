-- Inferra v0.2.0 schema extension (schema_version = 2)
-- Adds persistent lexical BM25 segments and explicit committed/processed watermark tracking.

INSERT OR IGNORE INTO metadata (key, value)
SELECT 'committed_watermark', value FROM metadata WHERE key = 'current_watermark';

INSERT OR IGNORE INTO metadata (key, value)
SELECT 'processed_watermark', value FROM metadata WHERE key = 'current_watermark';

UPDATE metadata SET value = '2' WHERE key = 'schema_version';

CREATE TABLE IF NOT EXISTS mutation_queue (
    watermark INTEGER PRIMARY KEY REFERENCES mutations(watermark) ON DELETE CASCADE,
    materialized INTEGER NOT NULL CHECK (materialized IN (0, 1)) DEFAULT 1
);

CREATE TABLE IF NOT EXISTS lexical_segments (
    segment_id INTEGER PRIMARY KEY AUTOINCREMENT,
    min_watermark INTEGER NOT NULL,
    max_watermark INTEGER NOT NULL,
    compacted INTEGER NOT NULL CHECK (compacted IN (0, 1)) DEFAULT 0,
    doc_count INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS lexical_doc_stats (
    revision_id INTEGER PRIMARY KEY REFERENCES revisions(revision_id) ON DELETE CASCADE,
    segment_id INTEGER NOT NULL REFERENCES lexical_segments(segment_id) ON DELETE CASCADE,
    document_id TEXT NOT NULL,
    entity_id TEXT,
    version INTEGER NOT NULL,
    accepted_watermark INTEGER NOT NULL,
    doc_len INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_lex_doc_stats_seg
    ON lexical_doc_stats (segment_id);
CREATE INDEX IF NOT EXISTS idx_lex_doc_stats_doc_wm
    ON lexical_doc_stats (document_id, accepted_watermark DESC);
CREATE INDEX IF NOT EXISTS idx_lex_doc_stats_wm
    ON lexical_doc_stats (accepted_watermark);

CREATE TABLE IF NOT EXISTS lexical_postings (
    segment_id INTEGER NOT NULL REFERENCES lexical_segments(segment_id) ON DELETE CASCADE,
    term TEXT NOT NULL,
    revision_id INTEGER NOT NULL REFERENCES revisions(revision_id) ON DELETE CASCADE,
    document_id TEXT NOT NULL,
    accepted_watermark INTEGER NOT NULL,
    tf INTEGER NOT NULL CHECK (tf > 0),
    PRIMARY KEY (segment_id, term, revision_id)
);

CREATE INDEX IF NOT EXISTS idx_lex_postings_term_wm
    ON lexical_postings (term, accepted_watermark);
CREATE INDEX IF NOT EXISTS idx_lex_postings_rev
    ON lexical_postings (revision_id);
