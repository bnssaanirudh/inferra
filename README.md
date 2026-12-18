# Inferra (`v0.1.0-alpha`)

**Owner:** Badampudi Agasthya Anirudh · VIT Vellore  
**Reference Specification:** [Inferra_Implementation_01.md](Inferra_Implementation_01.md)

Inferra is a Rust-first versioned lexical retrieval and exact typed-query engine backed by SQLite. It detects when a previously valid query answer becomes incomplete after the corpus changes—including when a newly qualifying entity enters the corpus without altering any previously cited document.

## Quick Start (Clean Checkout)

```bash
# 1. Lint, format check, and run all Rust unit/integration tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 2. Build the release binary
cargo build --release --bin inferra

# 3. Run the executable end-to-end demo (fresh temp SQLite DB)
./target/release/inferra demo

# 4. Run Python manual-fixture, independent SQL oracle, and HTTP restart tests
INFERRA_BIN=./target/release/inferra python3 -m unittest discover -s tests -v

# 5. Start the localhost HTTP server (default 127.0.0.1:8080)
./target/release/inferra serve --db ./inferra.db --listen 127.0.0.1:8080
```

## Architecture & Documentation

- [docs/architecture.md](docs/architecture.md): Crate boundaries, write/read/snapshot data flow, lexical rebuild tradeoff
- [docs/semantics.md](docs/semantics.md): Ingestion watermark `W` vs `source_timestamp` vs `as_of`, tombstones, 3-valued logic, BM25, canonical hashing
- [docs/api.md](docs/api.md): HTTP endpoints, structured errors, bounded inputs, CLI commands
- [docs/threat-model.md](docs/threat-model.md): Localhost boundary, SQL parameterization/allowlisting, input bounds
- [docs/limitations.md](docs/limitations.md): Explicit scope exclusions and v0.1 boundaries
- [docs/implementation-log.md](docs/implementation-log.md): Milestone log and deviations

## Measured Evaluation Results (WSL2 Ubuntu Linux, Release Binary)

Evaluated using [tools/evaluate.py](tools/evaluate.py) and [tools/oracle.py](tools/oracle.py) against an independent parameterized SQL oracle over `revisions` and `revision_facts`:

| Run ID | Scale (`entities / queries / rev_stream`) | Inferra vs SQL Oracle Mismatches | Inferra Entity Evals | Full-Refresh Entity Evals | Citation-Only Membership Misses | Inferra `apply_mutation` p50 / p95 | Single-Query Read p50 / p95 |
|---|---|---:|---:|---:|---:|---:|---:|
| `smoke-seed17` | `100 / 10 / 100` (77 created) | `0 / 1,000` | `1,274` | `68,270` | `344 / 980` (`156` unseen inserts) | `2.09 ms / 3.35 ms` | `0.36 ms / 0.79 ms` |
| `smoke-seed42-fixed` | `100 / 10 / 100` (79 created) | `0 / 1,000` | `1,422` | `63,220` | `296 / 960` (`105` unseen inserts) | `1.83 ms / 3.11 ms` | `0.36 ms / 0.65 ms` |
| `default-seed2026` | `1,000 / 100 / 1,000` (860 created) | `0 / 10,999` | `130,180` | `65,021,100` | `51,089 / 96,400` (`21,959` unseen inserts) | `54.41 ms / 95.39 ms` | `1.10 ms / 1.999 ms` |

- Evidence artifacts (`manifest.json`, `events.jsonl`, `mismatches.jsonl`, `summary.json`, `timing.csv`, `README.md`, `SHA256SUMS`) are checked into [evidence/](evidence/).
- A retained pre-fix failed run (`evidence/smoke-seed42`, `32 / 1,000` mismatches) is preserved per spec to record a diagnosed bug in `inferra replay` logging (`receipt_watermark` vs `current_watermark` on idempotent retries), resolved prior to `smoke-seed42-fixed`.
- Note: Zero observed oracle mismatches across tested checkpoints demonstrates agreement under those seeded workloads, not universal formal verification.

## Design Targets vs. Remaining Limits

- **Measured & Verified (`v0.1.0-alpha`)**: Deterministic BM25 equivalence against direct scan (`T10`), Kleene 3-valued logic with half-open `[valid_from, valid_to)` intervals (`T05`–`T06`), atomic rollback on injected failure (`T08`), idempotency/version/plan conflict rejection (`T07`, `T09`), conservative registry detection of unseen qualifying `C` and provenance-only updates (`T02`, `T03`, `T11`), bounded HTTP validation (`T13`), and baseline comparison (`T14`).
- **Remaining Limits**: Frozen 4-field supplier schema, single authoritative document per entity, conjunction-only queries, in-snapshot BM25 construction (no persistent postings segments yet), single-writer SQLite lock, no auth/TLS (localhost only), and no dense/neural retrieval or LLM extraction.
- **Container Packaging**: [Dockerfile](Dockerfile) is provided and matches CI dependencies, but Docker image build/smoke execution was not run locally because the Docker Desktop Linux daemon (`dockerDesktopLinuxEngine`) was stopped in this environment.
