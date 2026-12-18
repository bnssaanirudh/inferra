# Inferra — Implementation 01
## Versioned retrieval engine and exact query-delta reference system

**Owner:** Badampudi Agasthya Anirudh · VIT Vellore  
**Release target:** v0.1.0-alpha · G0/G1 reference implementation  
**Source:** Six Flagship Engineering Systems, 11 December 2026, Chapter 2, pp. 2–7 (printed pagination).

## 1. Objective and scope

Build the first executable vertical slice of Inferra: a Rust-first search and structured-query engine that can detect when a previously correct answer becomes incomplete after the corpus changes, including when the new evidence was never cited by the old answer.

Example: query for eligible suppliers whose certification is active and contract expiry is on or after 2026-12-18. Snapshot 1 contains A and B. A new qualifying supplier C enters snapshot 2. The engine must update the answer to A, B, C even though A and B's documents did not change. Deleting or disqualifying C must remove it. An irrelevant memo must not affect this query.

This release implements work package 1 and the minimum exact-track portion of work package 2 from the proposal. It is not yet a general natural-language QA engine. The differentiating capability must work without an LLM, API key, GPU, or network.

### In scope
- Versioned documents, validated typed facts, tombstones, immutable accepted mutation history, monotonic watermarks and idempotent writes.
- Deterministic lexical retrieval: tokenizer, inverted postings, BM25 and stable ranking.
- Typed query compiler/interpreter, exact selections and counts; multiple predicates on one entity.
- Registered queries, conservative delta candidate matching using old/new entity facts, cached result maintenance, explicit unknowns, and historical snapshot queries.
- Independent SQL oracle, citation-only and exhaustive-refresh baselines, seeded revision-stream tests and reproducible evidence outputs.
- Local HTTP API, command-line demo, health endpoint, CI and Docker packaging.

### Explicitly deferred
Neural retrieval / HNSW, PyTorch training, automatic text extraction, arbitrary Boolean logic, joins, comparisons between entities, unconstrained RAG, distributed workers, production authentication, OpenTelemetry exporters and a full web UI. These are later releases; do not fake implementations or make claims about them.

## 2. Architecture

```mermaid
flowchart LR
  W[Validated document revisions] --> V[SQLite version history]
  V --> P[Lexical postings and BM25]
  V --> F[Validated typed facts]
  Q[Typed query] --> C[Compiler and canonical plan]
  C --> R[Predicate registry]
  F --> D[Old/new fact delta]
  D --> R
  R --> M[Exact entity membership maintenance]
  M --> A[Answer view and change audit]
  F --> O[Independent SQL full recompute]
  O --> T[Oracle comparison in test/benchmark]
  A --> T
  P --> S[Search API]
```

Use a modular Cargo workspace with Rust 2021 edition; pin dependencies via Cargo.lock. Use Axum, Tokio, Serde, rusqlite (bundled SQLite), tracing, sha2, uuid or caller-supplied IDs, chrono, thiserror, clap and proptest as needed. Keep core storage and query evaluation independent of the HTTP transport. Use Python 3 standard library sqlite3 for the external harness/oracle if useful; do not make Python required to run the Rust server. SQLite is the durable source of truth. Do not use an external vector database.

Suggested layout:

```text
inferra/
  Cargo.toml
  Cargo.lock
  crates/
    core/       # models, tokenizer, BM25, typed grammar, interpreter
    storage/    # migrations, history, transactional writes
    engine/     # registry, query views, delta maintenance
    api/        # routes, validation, error mapping
    cli/        # serve, demo, replay, inspect
  migrations/
  fixtures/     # immutable JSONL mutations and query cases
  tools/        # independent oracle, generation and benchmark harness
  tests/        # end-to-end and regression tests
  docs/         # architecture, semantics, threat model, limitations, API
  evidence/     # generated run manifest, raw metrics and checksums
  .github/workflows/ci.yml
  Dockerfile
  README.md
```

## 3. Exact semantics and storage contract

### 3.1 Mutation and snapshot

A source supplies a complete entity fact snapshot, not a patch; the first release has one authoritative document per entity (enforce a stable entity/document mapping), plus optional lexical-only documents. A newer revision replaces the prior facts; no cross-document conflict resolution in v0.1.

Each mutation includes document_id, entity_id (nullable for text-only docs), version (positive monotonically increasing integer per document; gaps allowed), source_timestamp (RFC3339), content (UTF-8), tombstone (boolean), facts, extractor_version (e.g. manual-fixture-v1), and idempotency_key. Each fact has attribute, typed value or explicit unknown status, source span (UTF-8 byte start/end in document), optional valid_from/valid_to UTC dates (half-open interval). The document has SHA-256 content hash; validate span bounds and UTF-8 boundaries. Compute a canonical request fingerprint over the full payload, excluding the idempotency key. Reject duplicate attributes, wrong types, invalid dates, inconsistent tombstones and invalid spans. Versions are ordered by accepted ingestion, not source event time. A deletion must be a newer tombstone of an existing document and carries no facts or content. A later higher-version live revision may restore it.

Store revisions, fact rows, idempotency keys, registry plans, answer memberships, change records and metadata in SQLite. Use foreign keys and indexed history. All accepted mutations receive a globally increasing integer watermark W; genesis is 0. An identical idempotency retry returns the original W even after later mutations, without new effects; reused key with a different fingerprint returns 409. Reject non-increasing versions with 409 (except exact idempotent retries).

Run mutations under one serialized writer and one SQLite transaction: validate current version, append revision/facts, update registry memberships, record changes, update published watermark, commit. Reads use a single consistent SQLite read transaction. Lexical retrieval can derive postings from the chosen visible snapshot in v0.1; if an in-memory index is used, synchronize by watermark or rebuild on mismatch, never publish stale data as fresh. On transaction failure, roll back everything. Use an injectable failure point in tests. Restore state from SQLite on restart; do not claim crash tolerance beyond tested evidence.

At W, select per-document latest revision with accepted_watermark <= W; exclude tombstones. Current query answers use registry views caught up to W. Historical queries evaluate full snapshot W, not the latest cached memberships. Unknown or future W is rejected. Query registration at W0 must initialize from W0 (current committed watermark) in a serialized transaction; it must not miss concurrent document changes.

### 3.2 Fact and query language

Frozen schema for supplier demo:
- certification_active: boolean
- contract_expiry: date YYYY-MM-DD
- country: string
- risk_score: integer 0..100

Use a registry of schema fields. No floating-point equality, arbitrary expressions, regex, free-form SQL, or open-world negation. Supported predicate operators: eq/ne for booleans and strings (ne requires known value); eq/ne/lt/lte/gt/gte for dates and integers. Use AND only. Require explicit as_of date, including when the query is evaluated at a historic corpus snapshot; never silently use wall clock. As-of controls validity interval eligibility, not which revision was known: W controls revision visibility. Use at least one predicate; enforce limits (e.g. 16 predicates, 32 active queries initially optional configurable higher). Canonicalize predicate ordering, reject conflicting duplicate literal fields only if invalid grammar; contradictory conditions are valid and yield no confirmed members.

Example:
```json
{
  "query_id": "eligible-suppliers",
  "as_of": "2026-12-18",
  "predicates": [
    {"field":"certification_active","op":"eq","value":true},
    {"field":"contract_expiry","op":"gte","value":"2026-12-18"}
  ],
  "projection":"entities"
}
```

The interpreter uses three-valued logic. Missing, explicit unknown or out-of-validity facts are UNKNOWN. For each entity: any FALSE predicate gives NON_MATCH; all TRUE gives MATCH; otherwise UNKNOWN. Never interpret no record as false or conclude a known exclusion from absent evidence. Return sorted confirmed entity IDs and separately sorted unresolved IDs (for count, return confirmed count and unresolved count). Text-only documents are outside the candidate universe. Facts are exact only relative to the validated store, as-of date, watermark and grammar. Do not claim completeness of any external corpus.

### 3.3 Answer and provenance

Persist compiled canonical plan + plan hash; current result IDs and unresolved IDs; answer watermark and result hash (hash canonical semantic payload, excluding timestamps and watermark so unchanged results compare equal); source document/version/span references supporting each matched predicate, and unknown field codes for unresolved entities. Return scope, processing watermark, requested watermark, freshness and reasons. Keep a separate provenance hash if evidence changes without membership changes. Record membership, unresolved and provenance changes independently. A registry entry with new source evidence but same entity IDs is not a membership miss; evidence changes are still auditable.

## 4. Algorithms

### BM25
Normalize Unicode consistently (document exact tokenizer decisions; v0.1 may use Unicode alphanumerics + lowercase), count term frequencies and document lengths, construct postings, compute corpus N/df/avgdl at snapshot W. Use k1=1.2, b=0.75 and IDF = ln(1+(N-df+0.5)/(df+0.5)); sum over distinct query terms. Score only matching documents, sort descending score then document_id, enforce top_k 1..100. Empty corpus/query returns empty results with documented behavior. Test against an independently written direct scan reference; tolerate only declared float rounding tolerance, no NaN and no stale tombstones.

### Incremental registry
Index field -> registered query IDs, plus explicit universe-dependent registration. For existing entity revisions, compute changed facts (value, knowledge status, validity or provenance) from old/new state and union field registry candidates; for entity creation/deletion/restore always include all registered queries (safe reference fallback). For every candidate, evaluate the affected entity under both old and new facts using the canonical interpreter, replace/remove its membership, update unresolved set, evidence and change record. Lexical-only edits need not touch typed query membership if authoritative entity facts/evidence are unchanged. For the initial conservative release, field matching may over-invalidate; never optimize by relying on prior result citations alone. Queries excluded from reevaluation still become logically current when the enclosing transaction publishes W; distinguish reevaluated queries from merely advanced watermarks. No background lag in this reference system.

### Independent oracle
Write parameterized SQL directly over revision/fact tables, selecting visible state via SQL window functions or independently written aggregation. Evaluate typed predicates through separate SQL CASE logic with explicit UNKNOWN handling; do not reuse engine evaluator, registry, cached answer or membership data. Validate SQL field/operator mappings against allowlist; no untrusted SQL interpolation. Compare confirmed, unresolved, counts and supported evidence at identical W/as_of. Supplement with manually expected fixtures to reduce correlated mistakes.

## 5. API contracts

| Endpoint | Behavior |
|---|---|
| GET /health | service readiness and schema version |
| GET /watermark | latest committed/processed W |
| POST /documents | mutation; 201 accepted or 200 identical retry, returns document/version/W |
| POST /queries | register immutable plan at current W; return current answer; conflict on same ID/different canonical plan |
| GET /queries/{id}?watermark=W | current cached answer when W is current, historical recompute otherwise; include scope/provenance |
| POST /search | {text, top_k, watermark?}; ranked IDs/version/score and W |
| GET /changes?after=W&limit=N | ordered mutation/affected-query audit; pagination by committed W, whole mutation groups only |

Use structured errors {code,message,details}; 400 malformed JSON, 422 domain validation, 404 nonexistent ID, 409 conflict, 413 oversized payload, 500 unexpected error. Bound body and query sizes; explicit timeouts where applicable. Bind localhost by default; note no auth, not internet-facing. SQL parameterization, log redaction and bounded resource use required. Add OpenAPI or checked-in request/response examples. CLI should provide serve, demo, replay and inspect commands with explicit db path.

## 6. Implementation milestones (in order)

| ID | Deliverable | Gate |
|---|---|---|
| I01-A | Workspace, semantic contracts, migration, deterministic fixture | clean compile + storage unit tests |
| I01-B | Tokenizer, postings, BM25 and direct-scan reference | rank/score equivalence tests |
| I01-C | Typed plan compiler, snapshot interpreter, independent SQL oracle | fixture equivalence |
| I01-D | Registry, old/new changes, materialized memberships, audit | insert/delete/restore and unknown regression tests |
| I01-E | API, CLI, restart/rollback checks | end-to-end demo |
| I01-F | Citation-only/full-refresh baselines, seeded replay, evidence, CI/container | reproducible test and benchmark commands |

## 7. Required test and evidence matrix

| Test | Expected property |
|---|---|
| T01 genesis, empty lexical index | no panic; W=0 |
| T02 A/B then qualifying C | C appears without original citations changing |
| T03 C corrected then deleted/restored | removed/readded at appropriate watermarks |
| T04 nonqualifying entity and irrelevant memo | no spurious confirmed membership; memo outside typed universe |
| T05 known negative vs unknown, missing vs expired fact | correct three-valued semantics |
| T06 past as-of and past watermark | no future-revision leakage; half-open interval boundaries |
| T07 idempotent retry and conflict | no double W; reject different payload/stale version |
| T08 rollback and restart | no partial publish; reopened database matches oracle |
| T09 same ID plan conflict and concurrent registration/mutation | serialized consistent snapshot |
| T10 search ranking determinism and tombstone | BM25 reference equivalence; stable ties |
| T11 provenance-only change | membership unchanged, provenance updated |
| T12 seed-driven mixed stream | zero exact-track mismatches across all registered queries and every W tested |
| T13 API validation and bounded input | structured errors; malformed fields and SQL-shaped strings do not alter SQL |
| T14 baseline comparison | deliberately demonstrate at least one missed insertion under citation-only invalidation |

Synthetic workloads: 100 entities/10 queries smoke, 1,000 entities/100 queries/1,000 revisions default evaluation; optional 10k+ documents stress. Use fixed, recorded seeds (e.g. 17, 42, 2026). Baselines share corpus, queries, interpreter semantics and mutation stream: full recomputation after each W, citation-only recomputation when a prior supporting document changes (label deliberately incomplete), conservative registry maintenance. Do not use the oracle to repair the system under test. Measure changed-answer opportunities, missed updates (membership/unresolved), provenance misses separately, unnecessary query reevaluations, entity evaluations, p50/p95 per-update and query latency, wall time, DB size, and any fallbacks. Separate correctness validation cost from timed maintenance.

Outputs: evidence/<run-id>/manifest.json (commit, platform, dependency versions, seeds, configuration, commands, raw data digests), events.jsonl, mismatches.jsonl, summary.json, timing.csv, README.md, SHA256SUMS. Report denominator for every miss rate; zero observed mismatches is not proof of universal correctness. Report no speedup unless measured under equivalent workloads. Retain negative outcomes and failed runs.

## 8. Acceptance and demonstration

Required before tagging or claiming v0.1:
- cargo fmt --all -- --check, cargo clippy --workspace --all-targets -- -D warnings, cargo test --workspace all succeed; external harness exits nonzero on exact-track mismatch.
- Clean checkout can run migration, demo and default benchmark using documented commands; Docker build/smoke test if runtime is available.
- Every fixture and seeded evaluation produces zero exact-track oracle mismatches for confirmed and unresolved states; manual fixtures independently verify key edge cases. No ignored failing tests.
- API shows A/B -> A/B/C -> A/B and historic snapshots; citation-only baseline demonstrably misses the unseen C insertion.
- No future data leakage, stale freshness claims, partial writes, fabricated metrics, hidden network requirement or unimplemented endpoint posing as working.
- README distinguishes measured results, design targets and remaining limits.

Demo script must create a fresh temporary database, insert A/B, register query, insert C, replay identical retry, insert unrelated text memo, correct/delete C, query historical watermark, show changes and oracle reconciliation. Output deterministic semantic IDs; latency varies.

## 9. Next release boundary

After verifiable G1, implement efficient persistent lexical segments, more selective dependency matching, queue watermarks, HNSW vs exact nearest-neighbor, a versioned text extraction adapter and uncertainty-triggered retrieval/abstention. Later test BEIR SciFact for retrieval quality, separate from revision-stream correctness. No claim of novelty beyond the stated bridge between typed evidence dependencies and changing corpus retrieval until matched experiments support it.
