# Inferra — v1.0 development candidate

> **Open Agentic Web Challenge Entry Point (Branch: `hackathon/open-agentic-web`)**  
> **Problem in 1 sentence:** Citation-only monitoring misses newly qualifying records when previously cited documents stay unchanged — INFERRA detects stale answers using an exact versioned engine and explains them via a portable MVP Profile 0.2 multi-agent browser package.  
> - **Start here:** [docs/FINAL_SUBMISSION_READINESS.md](docs/FINAL_SUBMISSION_READINESS.md) · [docs/submission-package.md](docs/submission-package.md) · [public-agent/README.md](public-agent/README.md)  
> - **Public synthetic demo:** https://inferra-freshness-agent.badampudi-agasthya20.chatgpt.site/
> - **Try locally (no installs):** `python public-agent/dev_server.py --port 8080` → open `http://127.0.0.1:8080/`  
> - **Note:** Demo scope is `synthetic_fixture_only`; the qualified release build includes independently digest-pinned evidence. The public HTTPS demo is deployed; live BYOK execution and official full conformance remain pending.

**Owner:** Badampudi Agasthya Anirudh · VIT Vellore  
**Reference Specification:** [Inferra_Implementation_01.md](Inferra_Implementation_01.md)  
**Repository:** https://github.com/bnssaanirudh/inferra

Inferra is a Rust-first versioned lexical retrieval and exact typed-query engine backed by SQLite (`rusqlite 0.44` / bundled `libsqlite3-sys 0.41`). It detects when a previously valid query answer becomes incomplete after the corpus changes—including when a newly qualifying entity enters the corpus without altering any previously cited document.

## Current development candidate

The stacked development drafts extend the native v0.2 engine with actual-source
acquisition/replay, reviewed generic schemas, revision-bound dense retrieval,
reference HNSW/hybrid benchmarking, saved-watch polling, a localhost dashboard,
offline recovery and a containerized local demo. These are not all native
Rust features. The latest measured evidence, explicit failures and remaining
release gates are tracked in the [qualification ledger](docs/release-qualification-plan.md).
No production deployment or release tag is implied.

The v1.0 draft adds [native transactional exact dense retrieval](docs/native-dense.md)
with an external pinned embedding worker, plus [native reviewed generic typed
facts and temporal queries](docs/native-typed.md). These are bounded local
operator interfaces. Exact native retrieval is measured on SciFact; independent
differential tests qualify native typed membership and evidence.

**Try the local operator application:** see the [native quick start](docs/local-service.md)
or the [Linux Docker Compose package](docs/local-container.md).
The earlier dashboard uses separate local stores for reviewed annotations,
vectors and watches; native v1.0 retrieval and typed endpoints are available separately. Keep credentials and source data private.

## Key Capabilities (`v0.2.0`)

- **Immutable Version History & Temporal Separation**: Strictly separates ingestion watermark `W`, caller-supplied `source_timestamp`, and query-required `as_of` validity (`[valid_from, valid_to)` half-open intervals), with tombstones, restores, 1:1 `document_id <-> entity_id` mapping, and canonical idempotency fingerprints.
- **Exact Three-Valued Typed Queries**: Kleene 3VL (`TRUE` / `FALSE` / `UNKNOWN`) over the frozen 4-field supplier schema with explicit `missing_fact` / `explicit_unknown` / `out_of_validity` provenance, canonical `plan_hash`, `result_hash`, and `provenance_hash`.
- **Sound Selective Registry (`RegistryMode::Selective`, default)**: Combines a validity-aware `PredicateRefutationIndex` (insert/restore pruning), reverse-membership lookups (tombstone delete pruning), and skip-no-op maintenance (eliminating unchanged SQLite writes and audit rows), benchmarked head-to-head against `RegistryMode::Conservative`.
- **Persistent Segmented Lexical BM25 (`schema_version = 2`)**: Atomically persists token lengths and term-frequency postings inside SQLite (`lexical_segments`, `lexical_doc_stats`, `lexical_postings`) with lossless compaction (`inferra compact`) and exact equivalence to `direct_scan_bm25` across live and historical `W`.
- **Deterministic Extraction Adapter (`structured-kv-v1`)**: `POST /documents/extract` parses explicit `key=value` tokens (including `[valid_from..valid_to]` intervals and `unknown`/`pending`/`?`) with exact UTF-8 byte spans. *Not* a general NLP or LLM extractor.
- **Dual Queue/Processing Watermarks**: Tracks `committed_watermark`, `processed_watermark`, and `lag` in `GET /health` and `GET /watermark`, with `MaterializeMode::Deferred` + `catch_up()` reporting `freshness: "stale_lagging"` until caught up.
- **Independent SQL Oracle**: [tools/oracle.py](tools/oracle.py) queries only `revisions` and `revision_facts` using parameterized SQL window functions and `CASE` 3VL logic with static field/operator allowlists.

## Quick Start (Clean Checkout)

```bash
# 1. Format check, Clippy, Rust tests (23 tests incl. proptest), and release build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --bin inferra

# 2. Run the executable end-to-end demo (fresh temp SQLite DB)
./target/release/inferra demo

# 3. Run Python manual-fixture, independent SQL oracle, and HTTP restart tests
INFERRA_BIN=./target/release/inferra python3 -m unittest discover -s tests -v

# 4. Start the localhost HTTP server (default 127.0.0.1:8080, selective mode)
./target/release/inferra serve --db ./inferra.db --listen 127.0.0.1:8080 --registry-mode selective

# 5. Compact persistent lexical segments or benchmark against direct scan
./target/release/inferra compact --db ./inferra.db
./target/release/inferra bench-lexical --db ./inferra.db --query "supplier certification" --iterations 25 --compact-first
```

## Documentation

- [docs/architecture.md](docs/architecture.md): Crate boundaries, write/read/snapshot data flow, selective vs conservative registry
- [docs/semantics.md](docs/semantics.md): Ingestion watermark `W` vs `source_timestamp` vs `as_of`, tombstones, 3VL, BM25, canonical hashing
- [docs/api.md](docs/api.md) & [docs/openapi.yaml](docs/openapi.yaml): HTTP API, OpenAPI 3.1 contract, structured errors, CLI commands
- [docs/threat-model.md](docs/threat-model.md): Localhost boundary, SQL parameterization/allowlisting, input bounds
- [docs/limitations.md](docs/limitations.md): Explicit scope exclusions and measured scaling boundaries
- [docs/implementation-log.md](docs/implementation-log.md): Milestone history, security fix, incidents, and deviations

## Measured Evaluation Results (WSL2 Ubuntu Linux, Release Binary)

### A. Matched `v0.2.0` Head-to-Head (`seed=2026`, `1,000` entities / `100` queries / `1,000` revisions, `860` created)

| System / Mode | Inferra vs SQL Oracle Mismatches | Fallbacks | Pruned by Predicate | Skipped No-Op | Reevals (vs `29,883` changes) | Entity Evals (vs `65,021,100` full) | `apply` p50 / p95 | DB Size |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `v02-default-seed2026-conservative` | `0 / 10,999` | `460` | `0` | `0` | `88,090` | `130,180` | `66.67 ms / 129.12 ms` | `39,145,472 B` |
| `v02-default-seed2026-selective` | **`0 / 10,999`** | **`0`** | **`32,163`** | **`26,044`** | **`29,883`** | **`98,017`** | **`32.18 ms / 73.30 ms`** | **`19,947,520 B`** |
| Citation-only baseline (`deliberately_incomplete`) | `51,089 / 96,400` membership misses (`21,959` unseen inserts) | — | — | — | `8,682` | — | — | — |

### B. `v0.2.0` Smoke Runs (`100` entities / `10` queries / `100` revisions, `--oracle-every 1`)

| Run ID | Inferra vs SQL Oracle | Fallbacks | Pruned / Skipped | Reevals | Entity Evals (vs Full) | Citation-Only Membership Misses | `apply` p50 / p95 |
|---|---:|---:|---:|---:|---:|---:|---:|
| `v02-smoke-seed17-selective` | `0 / 1,000` | `0` | `321 / 243` | `323` | `953` (vs `68,270`) | `344 / 980` (`156` unseen) | `1.03 ms / 1.88 ms` |
| `v02-smoke-seed42-selective` | `0 / 1,000` | `0` | `268 / 337` | `281` | `1,154` (vs `63,220`) | `296 / 960` (`105` unseen) | `0.81 ms / 1.76 ms` |

### C. `10k` Persistent Lexical Segment Stress (`v02-stress-10k-lexical`)

- `10,019` live docs (`10,122` indexed revisions, `144,784` postings rows, DB size `63,414,272 B`, ingest `34.39 s`).
- Lossless compaction: `10,122 -> 1` segment; `direct_scan_equivalence = "ok"` both before and after compaction.
- Broad 3-term query (`"supplier certification contract"`, matching nearly all 10k docs, 25 iterations):
  - Before compaction: persistent segments `p50=57.13 ms / p95=70.99 ms` vs cold snapshot rebuild `p50=58.45 ms / p95=72.43 ms`.
  - After compaction: persistent segments `p50=59.73 ms / p95=104.82 ms` vs cold snapshot rebuild `p50=69.02 ms / p95=120.35 ms`.

Historical `v0.1.0-alpha` runs (`smoke-seed17`, `smoke-seed42-fixed`, `default-seed2026`, and retained pre-fix diagnostic run `smoke-seed42`) are preserved in [evidence/](evidence/) with verified `SHA256SUMS`. Zero observed mismatches demonstrate agreement on the tested workloads, not universal formal proof.

## Security & Remaining Limits

- **`cargo audit`**: `0` security vulnerabilities after upgrading `rusqlite` `0.32.1 -> 0.44.0` (`libsqlite3-sys 0.41.0`, resolving `RUSTSEC-2026-0459` / CVE-2026-119375). One informational unmaintained warning remains for `chrono 0.4.46` (`RUSTSEC-2026-0543`, no patched release available).
- **Local Docker validation**: [Dockerfile](Dockerfile) is included and wired into `.github/workflows/ci.yml` (`docker-smoke` job), but was not built locally because the Windows `com.docker.service` daemon was stopped in this environment.
- **Remaining production limits**: durable native ANN, native generic watch integration, dashboard integration, autonomous general NLP extraction, arbitrary Boolean logic/joins, distributed consensus, production auth/TLS, and managed deployment. See the qualification ledger for the measured Python-sidecar and benchmark scope.
