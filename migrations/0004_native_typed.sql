UPDATE metadata SET value = '4' WHERE key = 'schema_version';

CREATE TABLE native_schemas (
    schema_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    fields_json TEXT NOT NULL,
    schema_hash TEXT NOT NULL,
    PRIMARY KEY (schema_id, version)
);

CREATE TABLE native_annotations (
    annotation_id INTEGER PRIMARY KEY AUTOINCREMENT,
    schema_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    revision_id INTEGER NOT NULL REFERENCES revisions(revision_id),
    content_hash TEXT NOT NULL,
    reviewer TEXT NOT NULL,
    facts_json TEXT NOT NULL,
    fingerprint TEXT NOT NULL UNIQUE,
    FOREIGN KEY (schema_id, schema_version) REFERENCES native_schemas(schema_id, version)
);

CREATE INDEX native_annotation_snapshot ON native_annotations
(schema_id, schema_version, revision_id, annotation_id DESC);
