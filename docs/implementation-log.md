# Inferra Implementation Log (`v0.2.0`)

## Environment & Toolchain

- **Workspace**: `c:\Users\aniru\Downloads\project aegis` (initialized as a standalone local Git repository; no remote changes or tags created).
- **Toolchain**: WSL2 Ubuntu with `rustc 1.100.1`, `cargo 1.100.1`, `clippy 0.1.100`, `rustfmt 1.11.0`, `python3 3.14.4`, `sqlite3 3.46.1`.
- **Docker Status**: `docker --version` reports `29.2.0`, but the Docker Desktop daemon (`dockerDesktopLinuxEngine`) was not running, so `Dockerfile` could not be built or smoke-tested locally.

## Milestones Completed

- **I01-A (Workspace, Docs, Storage & Migrations)**:
  - Authored `docs/architecture.md`, `docs/semantics.md`, `docs/threat-model.md`, `docs/limitations.md`, `docs/api.md`.
  - Built `inferra-core` and `inferra-storage` with `migrations/0001_init.sql`, idempotency fingerprints, strict schema/UTF-8 span/interval validation, 1:1 `document_id <-> entity_id` enforcement, monotonic `W`, historical snapshot reads, and `FailureHook` rollback injection tests (`crates/storage/tests/storage_tests.rs`).
- **I01-B (Lexical Retrieval)**:
  - Implemented Unicode NFKC + lowercase alphanumeric tokenizer, postings index, deterministic BM25 (`k1=1.2, b=0.75`), tombstone exclusion, historical search, and `proptest` equivalence against `direct_scan_bm25` (`crates/core/src/lexical.rs`, `crates/engine/tests/spec_tests.rs`).
- **I01-C (Typed Query Compiler, Interpreter & Independent SQL Oracle)**:
  - Implemented canonical query compilation/hashing, Kleene 3-valued logic, half-open validity intervals, canonical `result_hash` / `provenance_hash` (`crates/core/src/query.rs`), and the independent parameterized SQL oracle (`tools/oracle.py`) querying only `revisions` and `revision_facts`.
- **I01-D (Registry & Delta Maintenance)**:
  - Implemented inverted `field -> query_id` registry, old/new fact & provenance diffing, safe all-query candidate fallback on entity insert/delete/restore, materialized memberships/evidence/unresolved reasons, and atomic `mutations` + `query_change_audit` publication (`crates/engine/src/engine.rs`).
- **I01-E (HTTP API, CLI & Restart/Negative-Path Checks)**:
  - Implemented `inferra-api` (Axum `0.7`, bounded 1 MiB bodies, structured errors, localhost defaults) and `inferra-cli` (`serve`, `demo`, `replay`, `inspect`), verified via `crates/api/tests/api_tests.rs` and `tests/test_oracle_and_e2e.py`.
- **I01-F (Evaluation, Baselines, Evidence & Packaging)**:
  - Implemented `tools/generate_workload.py`, `tools/evaluate.py`, `.github/workflows/ci.yml`, `Dockerfile`, `README.md`, and `Cargo.lock`.
  - Executed `smoke-seed17`, `smoke-seed42-fixed`, and `default-seed2026` with `0` Inferra exact-track mismatches against the independent SQL oracle and verified `SHA256SUMS`.

## Deviations & Incident Notes

1. **WSL Build Target Directory (`CARGO_TARGET_DIR`)**: Compilation artifacts were placed on Linux ext4 (`/home/aniru/.cache/inferra-target`) rather than Windows NTFS/9p (`/mnt/c/...`) for build speed and to keep the repository clean of build artifacts. All Cargo manifests, `Cargo.lock`, and source files live inside the repository.
2. **Configurable `max_active_queries`**: Default `EngineConfig` and `inferra serve` enforce `32` active queries per the initial spec limit, while `EngineConfig` and `inferra replay --max-queries` allow raising the cap (e.g., `256`) for the 100-query evaluation workload.
3. **Replay Watermark Diagnostic (`smoke-seed42` Incident)**: Initial evaluation run `smoke-seed42` surfaced `32 / 1,000` oracle mismatches because `cmd_replay` recorded `res.receipt.watermark` (the original watermark of an idempotently retried document) instead of `engine.current_watermark()` alongside current `query_answers`. Fixed `crates/cli/src/main.rs` to log both `watermark` (`current_watermark`) and `receipt_watermark`, retained `evidence/smoke-seed42/` as negative-outcome history, and re-ran `smoke-seed42-fixed` (`0 / 1,000` mismatches).
4. **Replay Snapshot Checkpointing (`--snapshot-every`)**: To avoid multi-gigabyte intermediate JSONL output on 1,000-entity / 100-query runs, `inferra replay` emits compact `QuerySummary` records (counts + `confirmed_hash`, `unresolved_hash`, `result_hash`, `provenance_hash`) on every step and full `QueryAnswer` payloads every `--snapshot-every` steps (plus `eligible-suppliers` on every step). `tools/evaluate.py` verifies `0` mismatches against the SQL oracle on checkpoints (`1,000/1,000` on smoke runs; `10,999` checks on `default-seed2026`) and compares every step's hashes for the citation-only baseline.

## v0.2.0 Upgrade Milestones

- **Dependency Security Fix**: Ran `cargo audit`, found `RUSTSEC-2026-0459` (CVE-2026-119375, medium 6.8) in `libsqlite3-sys 0.30.1` via `rusqlite 0.32.1`. Upgraded `rusqlite` to `0.44.0` (`libsqlite3-sys 0.41.0`); re-ran `cargo audit` → `0` vulnerabilities (`1` informational unmaintained warning on `chrono 0.4.46`, `RUSTSEC-2026-0543`, no fix available).
- **OpenAPI & Extended `T13` Tests**: Added `docs/openapi.yaml` (OpenAPI 3.1) and expanded `crates/api/tests/api_tests.rs` with `POST /documents/extract`, `/watermark` status fields, `/search` bounds, `/changes` pagination and validation, `409` conflicts, `TOO_MANY_PREDICATES`, contradictory valid query, duplicate attributes, out-of-range integers, invalid dates/intervals, lexical-doc-with-facts, and invalid tombstone tests.
- **Persistent Lexical Segments (`0002_v02_segments_and_watermarks.sql`)**: Added `lexical_segments`, `lexical_doc_stats`, `lexical_postings`, v1->v2 idempotent migration backfill, atomic write-tx indexing, lossless `inferra compact`, and `inferra bench-lexical` (`10,019` live docs verified `direct_scan_equivalence = "ok"` before and after `10,122 -> 1` compaction).
- **Selective Registry (`PredicateRefutationIndex`)**: Implemented `RegistryMode::Selective` (sound validity-aware predicate-refutation index on insert/restore, reverse-membership lookup on delete, skip-no-op on update) and verified equivalence against `RegistryMode::Conservative` via `proptest`. On matched `seed=2026` (`1,000/100/1,000`), `selective` reduced reevaluations from `88,090` to `29,883` (0 wasted vs `29,883` changed-provenance opportunities), eliminated all `460` fallbacks, halved DB size (`39.1 MB -> 19.9 MB`), and improved `apply` p50/p95 from `66.67 / 129.12 ms` to `32.18 / 73.30 ms` with `0 / 10,999` SQL oracle mismatches.
- **Deterministic Extraction & Dual Watermarks**: Added `StructuredKvExtractor` (`structured-kv-v1`), `POST /documents/extract`, explicit `committed_watermark`/`processed_watermark`/`lag`, and `MaterializeMode::Deferred` + `catch_up()`/`catch_up_to()` with rollback safety.
- **CI Enhancement**: Updated `.github/workflows/ci.yml` to run both `selective` and `conservative` smoke oracle evaluations plus a `docker-smoke` build/run job.

## v0.2.1 candidate — evidence qualification (20 December 2026)

- Replay coverage is reconciled against independently enumerated query IDs and workload events. Accepted-event and idempotent-retry checks have distinct expected/actual counts; initialization is explicitly excluded. Current and original receipt watermarks are checked separately.
- All-event oracle mode checks counts, membership digests and provenance digests on every event. Full evidence-bearing answers are compared at a configurable interval (default 100) plus the last event and the eligible-suppliers query. This reduces raw replay size; direct full-answer coverage is reported separately. Digests are not a substitute for verifying the underlying raw evidence at every event.
- Evidence manifest v2 records clean/dirty Git state before output, source and binary digests, command, workload and artifact hashes; use an external evidence directory and `--require-clean` for candidate runs. The verifier rejects missing/tampered artifacts, mismatches, incomplete denominators and sampled/dirty release candidates. Hashes attest integrity, not authorship.
- Citation-only reference metrics are compared against independent SQL, never engine output. Optional `--measure-baselines` runs actual independent SQL refresh policies (full, periodic 1/10/100, citation-only), with SQL-refresh-only timings. Analytical operation counts remain separate. No conventional Feldera/DBSP baseline or three-repeat host-controlled latency study yet.
- CI is configured to run seed 17/42 smoke workloads and seed 2026 default workloads with both registry modes; the full-workload job may take substantial time. Evidence artifacts stay out of Git.
- Local environment lacked Cargo/rustc and the compiled Inferra binary. Eleven Python regression tests passed locally; original Rust, HTTP end-to-end, Docker and full oracle evaluation require CI. No new benchmark numbers or release tags are asserted.

This candidate does not implement the v0.3 real-data acquisition gate, generic schemas, hybrid retrieval, uncertainty-aware refresh, secure multi-tenant service, or v1.0 scale gate.
