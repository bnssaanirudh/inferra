-- Model-bound immutable embeddings and transactional work discovery.
UPDATE metadata SET value = '3' WHERE key = 'schema_version';

CREATE TABLE native_embedding_models (
    fingerprint TEXT PRIMARY KEY,
    spec_json TEXT NOT NULL
);
CREATE TABLE native_embedding_jobs (
    model TEXT NOT NULL REFERENCES native_embedding_models(fingerprint),
    revision_id INTEGER NOT NULL REFERENCES revisions(revision_id) ON DELETE CASCADE,
    PRIMARY KEY (model, revision_id)
);
CREATE TABLE native_embeddings (
    embedding_id INTEGER PRIMARY KEY AUTOINCREMENT,
    model TEXT NOT NULL,
    revision_id INTEGER NOT NULL,
    content_hash TEXT NOT NULL,
    vector_hash TEXT NOT NULL,
    vector BLOB NOT NULL,
    UNIQUE (model, revision_id),
    FOREIGN KEY (model, revision_id) REFERENCES native_embedding_jobs(model, revision_id)
);
-- The job is created in the same transaction as its source revision; a rollback
-- cannot publish a job for a nonexistent revision. Tombstones have no vectors.
CREATE TRIGGER native_embedding_enqueue AFTER INSERT ON revisions
WHEN NEW.tombstone = 0
BEGIN
    INSERT INTO native_embedding_jobs(model, revision_id)
    SELECT fingerprint, NEW.revision_id FROM native_embedding_models;
END;
