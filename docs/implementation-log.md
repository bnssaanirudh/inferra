# Inferra Implementation Log (`v0.1.0-alpha`)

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
