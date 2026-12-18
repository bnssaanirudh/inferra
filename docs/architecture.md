# Inferra v0.1.0-alpha Architecture

## Overview

Inferra is a versioned lexical retrieval and exact typed-query engine built in Rust (2021 edition) with SQLite as the durable single-writer source of truth. Its core design goal is **reverse change detection**: when a corpus mutation adds, updates, restores, or deletes a document, Inferra identifies and updates every registered typed query whose answer or provenance could be affected—including newly qualifying entities that were never cited by the previous answer.

## Workspace Crate Boundaries

```text
inferra/
  crates/
    core/       # Domain types, schema validation, Unicode NFKC tokenizer, BM25, 3VL typed-query compiler & interpreter, canonical hashing
    storage/    # SQLite migrations, serialized mutation transactions, immutable revision/fact history, historical snapshot reads, rollback injection
    engine/     # Inverted field->query registry, old/new fact delta analysis, materialized membership/evidence maintenance, audit log, snapshot orchestrator
    api/        # Axum HTTP routes, bounded request parsing, structured error mapping, localhost-only server builder
    cli/        # `inferra` binary: serve, demo, replay, inspect
  migrations/   # Versioned SQL DDL (embedded/executed by inferra-storage)
  fixtures/     # Deterministic JSONL mutation streams and manual expected query fixtures
  tools/        # Independent SQLite/Python oracle, synthetic workload generator, baseline comparison & benchmark runner
  docs/         # Architecture, semantics, API, threat model, limitations, implementation log
  evidence/     # Generated run manifests, raw metrics, mismatch logs, timing CSVs, SHA256SUMS
```

Core storage and query evaluation (`inferra-core`, `inferra-storage`, `inferra-engine`) have zero dependency on Axum or HTTP transport.

## Data Flow

### 1. Serialized Write Path (Mutations)

1. Caller submits a document revision (`POST /documents` or `Engine::apply_mutation`).
2. `inferra-core` validates schema fields, typed values, `risk_score` bounds (`0..=100`), `YYYY-MM-DD` dates, half-open validity intervals (`valid_from < valid_to`), RFC3339 `source_timestamp`, UTF-8 byte spans, tombstone invariants, and computes:
   - `content_hash`: SHA-256 of UTF-8 `content`
   - `request_fingerprint`: SHA-256 of the canonicalized mutation payload excluding `idempotency_key`
3. `inferra-storage` acquires the single serialized writer lock and opens an `IMMEDIATE` SQLite transaction:
   - Checks `idempotency_keys`: identical fingerprint returns the original `(document_id, version, watermark)` with HTTP `200`; differing fingerprint returns `409 Conflict`.
   - Enforces stable `1:1` `document_id <-> entity_id` mapping and strictly increasing positive `version`.
   - Captures the previous visible state (`old_live`, `old_version`, `old_facts`) of `document_id`.
   - Advances `W_new = current_watermark + 1`, appends immutable rows to `revisions` and `revision_facts`, and updates `documents.latest_version` / `latest_watermark`.
   - `inferra-engine` computes candidate queries via the inverted `field -> query_id` registry (falling back to all registered queries on entity creation, deletion, or restoration), evaluates the entity under old and new facts using 3-valued logic, updates materialized `query_answer_members` / `query_answer_evidence` / `query_answers`, and records `query_change_audit` entries.
   - Injectable test failure hook (if armed) aborts before commit to verify zero partial publication.
   - Updates `metadata.current_watermark = W_new` and commits atomically.

### 2. Query Registration Path

1. Caller submits a typed query (`POST /queries`).
2. `inferra-core` validates `query_id`, `as_of`, `projection`, field/operator allowlist, literal types, and predicate bounds (`1..=16`), then canonicalizes predicate order and computes `plan_hash`.
3. Under the serialized writer lock and one SQLite transaction at committed watermark `W0`:
   - If `query_id` already exists: returns `200` if `plan_hash` matches, or `409 Conflict` if different.
   - Enforces active query cap (configurable, default `32`).
   - Initializes `query_field_registry`, evaluates all live entities at `W0`, and stores initial `query_answers`, memberships, evidence, and audit row atomically at `W0`.

### 3. Consistent Read & Snapshot Path

- **Current query read (`GET /queries/{id}` without `watermark`, or `watermark == current_W`)**: runs inside a single SQLite read transaction, returning the materialized `query_answers`, confirmed/unresolved entity IDs, supporting evidence spans, unknown field reasons, `result_hash`, and `provenance_hash`.
- **Historical query read (`GET /queries/{id}?watermark=W` where `W < current_W`)**: runs inside a single read transaction, rejects negative or future `W`, reconstructs the visible entity snapshot at `accepted_watermark <= W` (excluding tombstones), and evaluates the immutable canonical plan over that historical snapshot without touching current materialized views.
- **Lexical search (`POST /search`)**: inside a single read transaction at requested `W` (defaulting to current `W`), constructs postings over visible non-tombstoned documents (`accepted_watermark <= W`) and scores via deterministic BM25 (`k1 = 1.2`, `b = 0.75`).

### 4. Lexical Rebuild vs. Persistence Tradeoff

In `v0.1.0-alpha`, lexical search derives postings directly from the visible snapshot in SQLite (or a watermark-keyed in-memory cache rebuilt whenever `watermark` changes). This eliminates stale-postings drift across tombstones, edits, and historical `W` queries at the cost of `O(corpus_tokens)` work per uncached snapshot. Persistent segmented postings are explicitly deferred to the next release boundary after G1.

## Scope Exclusions

Explicitly deferred from `v0.1.0-alpha`:
- Neural/dense retrieval, embeddings, HNSW, PyTorch training
- Automatic NLP/LLM text extraction from raw prose
- Arbitrary Boolean trees (`OR`, nested `NOT`), cross-entity joins, entity-to-entity comparisons
- Unconstrained RAG or LLM answer generation
- Distributed workers, multi-node consensus, background async queue lag
- Production authentication/TLS/RBAC, OpenTelemetry exporters, and web UI
