# Inferra v0.2.0 Architecture

## Overview

Inferra is a versioned lexical retrieval and exact typed-query engine built in Rust (2021 edition) with SQLite (`rusqlite 0.44` / bundled `libsqlite3-sys 0.41`) as the durable single-writer source of truth. Its core design goal is **reverse change detection**: when a corpus mutation adds, updates, restores, or deletes a document, Inferra identifies and updates every registered typed query whose answer or provenance changes—including newly qualifying entities never cited by the previous answer.

## Workspace Crate Boundaries

```text
inferra/
  crates/
    core/       # Domain types, schema validation, deterministic structured-kv-v1 extractor, Unicode NFKC tokenizer, BM25, 3VL query compiler & interpreter, canonical hashing
    storage/    # SQLite migrations (v1 + v2), persistent lexical BM25 segments & compaction, serialized transactions, dual committed/processed watermarks, rollback injection
    engine/     # PredicateRefutationIndex, RegistryMode (selective | conservative), MaterializeMode (sync | deferred + catch_up), audit log, snapshot orchestrator
    api/        # Axum HTTP routes, bounded request parsing, structured error mapping, localhost-only server builder
    cli/        # `inferra` binary: serve, demo, replay, inspect, compact, bench-lexical
  migrations/   # 0001_init.sql and 0002_v02_segments_and_watermarks.sql (embedded & backfilled idempotently)
  fixtures/     # Deterministic JSONL mutation streams and manual expected query fixtures
  tools/        # Independent SQLite/Python oracle, workload generator, comparative evaluator, 10k lexical benchmark
  docs/         # Architecture, semantics, API, OpenAPI 3.1, threat model, limitations, implementation log
  evidence/     # Generated run manifests, raw metrics, mismatch logs, timing CSVs, SHA256SUMS
```

Core storage and query evaluation (`inferra-core`, `inferra-storage`, `inferra-engine`) have zero dependency on Axum or HTTP transport.

## Data Flow

### 1. Serialized Write Path (Mutations & Persistent Lexical Segments)

1. Caller submits a document revision (`POST /documents`, `POST /documents/extract` via `structured-kv-v1`, or `Engine::apply_mutation`).
2. `inferra-core` validates schema fields, typed values, `risk_score` (`0..=100`), `YYYY-MM-DD` dates, half-open validity intervals (`valid_from < valid_to`), RFC3339 `source_timestamp`, UTF-8 byte spans, tombstone invariants, and computes `content_hash` and `request_fingerprint`.
3. `inferra-storage` acquires the single serialized writer connection and opens an `IMMEDIATE` SQLite transaction:
   - Checks `idempotency_keys` (`200` identical retry; `409` reused key with different fingerprint).
   - Enforces stable `1:1` `document_id <-> entity_id` mapping and strictly increasing positive `version`.
   - Advances `W_new = committed_watermark + 1`, appends immutable rows to `revisions` and `revision_facts`, and updates `documents`.
   - For non-tombstoned revisions, atomically persists `lexical_segments`, `lexical_doc_stats` (`doc_len`), and `lexical_postings` (`term, tf`) inside the same transaction.
   - In `MaterializeMode::Sync` (default): `inferra-engine` updates materialized typed query answers atomically and advances both `committed_watermark` and `processed_watermark` to `W_new` (`lag = 0`).
   - In `MaterializeMode::Deferred`: appends `(W_new, materialized=0)` to `mutation_queue` and advances only `committed_watermark`, exposing explicit `lag` and `freshness: "stale_lagging"` until `catch_up()` / `catch_up_to(W)` runs.
   - Injectable `FailureHook` (if armed) aborts before commit to verify zero partial publication.

### 2. Registry Modes: `Selective` vs. `Conservative`

- **`RegistryMode::Conservative` (v0.1 baseline)**: Entity create/delete/restore falls back to all registered queries; existing entity updates re-materialize every query referencing any changed field.
- **`RegistryMode::Selective` (v0.2 default)**:
  - **Insert / Restore**: Uses the sound in-memory `PredicateRefutationIndex` (`BTreeMap` ranges for dates/integers, equality/inequality buckets for booleans/strings, strictly respecting `[valid_from, valid_to)` vs `Q.as_of`) to prune queries provably falsified (`NON_MATCH`) by at least one known-valid fact. Only surviving queries are evaluated.
  - **Delete (Tombstone)**: Queries the reverse membership index (`SELECT query_id FROM query_answer_members WHERE entity_id = ?1`)—removing an entity cannot affect queries where it was neither `confirmed` nor `unresolved`.
  - **Update**: Uses field-registry candidates and skips SQLite writes, table rescans, and audit noise whenever `old_outcome == new_outcome` (e.g., `NON_MATCH -> NON_MATCH` or identical unresolved reasons).

### 3. Consistent Read, Historical Snapshot & Lexical Search Paths

- **Current query read (`GET /queries/{id}`)**: Single SQLite read transaction. Returns `freshness: "current"` when `lag == 0`, or `"stale_lagging"` with `committed_watermark`, `processed_watermark`, and `lag` when deferred materialization lags behind commits.
- **Historical query read (`GET /queries/{id}?watermark=W`)**: Evaluates the immutable canonical plan over visible revisions (`accepted_watermark <= W`, `tombstone = 0`) without touching current materialized views.
- **Lexical search (`POST /search`)**: Default `SearchMode::PersistentSegments` queries `lexical_doc_stats` and `lexical_postings` directly via parameterized SQL at `target_watermark` without fetching or re-tokenizing `revisions.content`. `inferra compact` losslessly collapses segment headers into 1 compacted segment while preserving every historical revision.

## Scope Exclusions

Explicitly deferred beyond `v0.2.0`:
- Neural/dense retrieval, embeddings, HNSW, PyTorch training, BEIR SciFact evaluation
- General NLP/LLM text extraction from arbitrary prose (`structured-kv-v1` is strictly a deterministic `key=value` adapter)
- Arbitrary Boolean trees (`OR`, nested `NOT`), cross-entity joins, entity-to-entity comparisons
- Distributed multi-node consensus, production auth/TLS/RBAC, OpenTelemetry exporters, and web UI
