# Inferra release qualification ledger — 2026-12-21 (v1.0 development drafts)

**Scope:** stacked drafts; no merge, public deployment or tag authorized. Keep
existing exact-engine semantics unchanged. Evidence is attached to immutable CI
runs. Passing execution is not equivalent to passing a scientific hypothesis.

| Work package | Status | Evidence / acceptance |
|---|---|---|
| Q01 Actual source acquisition/replay | Wikipedia PASS; SEC pending | [120 revisions](https://github.com/bnssaanirudh/inferra/actions/runs/50719592264), [1,000 pages / W1110](https://github.com/bnssaanirudh/inferra/actions/runs/50720982376). 110 parent-linked events, 108 content changes, zero skips, identical retry watermark. SEC requires private Actions contact secret; no raw source in evidence. |
| Q02 Neural retrieval benchmark | PASS within offline/reference scope | [Full BEIR SciFact test](https://github.com/bnssaanirudh/inferra/actions/runs/50719909666); pinned CPU MiniLM, native BM25, exact dense, HNSW and RRF rankings, hashes, quality and timings. Not native incremental neural indexing. |
| Q03 Offline recovery | PASS | [60 integrated tests](https://github.com/bnssaanirudh/inferra/actions/runs/50720296522). Four-store backup and new workspace restore with digest and relationship validation, fresh token, lease invalidation. |
| Q04 Scale/mixed load | Correctness and optimized latency PASS | [Initial 10k/100k benchmark](https://github.com/bnssaanirudh/inferra/actions/runs/50720723357); [optimized native path](https://github.com/bnssaanirudh/inferra/actions/runs/50721806664). 280 checks per size; optimized 100k at ten clients p95 40.55 ms (target 300 ms), 32 clients p95 191.85 ms; mixed visibility p95 59.67 ms. Different hosts; not a matched speedup comparison. Synthetic passages only. |
| Q05 Reconcile tests and package local service | PASS: local package and integrated suite | [Local package / integration](https://github.com/bnssaanirudh/inferra/actions/runs/50722227754): 24 Rust tests, 69 Python tests, Docker build, authenticated local dashboard, worker and non-overwrite smoke all passed. Strict cumulative review runs independently. |
| Q07 Thousand saved watches | PASS within single-tenant synthetic scope | [1,000 distinct watches](https://github.com/bnssaanirudh/inferra/actions/runs/50722569235), 4 clocks, 4,000 jobs and 8,000 correctness checks; worst phase p95 refresh 2.505 seconds, expired lease fencing, idempotent enqueue and concurrent status reads. 100–102 live documents; no 100k-document watch claim. |
| Q06 Exploratory learned revision risk | Experimental run PASS; policy hypothesis FAIL | [Held-out risk experiment](https://github.com/bnssaanirudh/inferra/actions/runs/50721197265). The learned policy missed the only positive held-out automatic lexical change. Do not deploy; conservative refresh remains enabled. |

| Q08 Native revision-bound dense storage | PASS | [Native dense integration](https://github.com/bnssaanirudh/inferra/actions/runs/50724138490): 28 Rust tests, 71 Python tests, fmt and strict Clippy. Additive migration, transactional embedding jobs, two-clock cosine, reopen, content and vector digest verification. |
| Q09 Native pinned-model worker / full neural test | PASS | [Actual native SciFact](https://github.com/bnssaanirudh/inferra/actions/runs/50724170566): 5,183 actual embeddings, 300/300 exact rankings, complete coverage, p95 48.12 ms, nDCG@10 0.6451, Recall@100 92.50%, reopened pinned query identical. Sequential loopback 5k corpus, not ANN scale. |
| Q10 Native reviewed generic facts and local route protection | PASS (bounded local candidate) | [Typed cumulative CI](https://github.com/bnssaanirudh/inferra/actions/runs/50724961910): 31 Rust and 77 Python tests passed, including 120 independent differential queries; formatting, strict Clippy and release build passed. Native schema versions, exact decimal/units, temporal evidence, independent annotation clock, local-only routes and explicit output bounds. |

## Remaining gates, in order

1. **P0: close qualification on the latest cumulative draft.** Verify every
   required Rust regression, Python integration and local container smoke
   check; inspect performance retest artifacts. Reconcile stacked PRs in order
   after owner review; no unreviewed merge. Re-run checks on the actual release
   commit and remeasure latency on a matched host before claiming speedup.
2. **P0: SEC acquisition.** An owner with repository settings access adds
   `INFERRA_SEC_CONTACT` as a private Actions secret (approved SEC-only contact),
   then runs Live source qualification. Respect SEC identifying-header and
   rate-limit requirements. Record metadata, source and revision IDs,
   manifest and replay results. Never put the contact in code or artifacts.
3. **P0: independent semantic change validation.** Collect reviewed labels on
   at least 1,000 actual change events, with sufficient positive change cases,
   grouped source/time splits, blinded adjudication, disagreement analysis, and
   immutable held-out cohort. Compare sound selective, full, periodic and
   citation-only refresh with misses, p95 staleness, and measured cost; require
   no observed held-out misses at the stated efficiency target, report
   uncertainty and abstention. Keep the conservative policy until qualified.
4. **P1: finish native integration.** Native exact dense storage with transactional
   job discovery and real CPU worker is implemented and qualified. Native reviewed
   annotation/query storage is implemented and qualified against an independent differential oracle.
   Remaining: durable native ANN generation with restart, atomic publication and
   exact fallback; native generic selective invalidation and watch scheduling;
   independent migration from sidecars, hybrid API and dashboard integration.
   Re-run adversarial revisions, fault injection and model-pinned evaluation.
   Existing isolated HNSW benchmark is not proof of durable native graph updates.
5. **P1: watch scale.** The single-tenant 1,000-watch synthetic qualification passed four clocks with independent exact numeric membership checks. Still qualify sustained 1,000 saved typed queries using
   realistic revisions, multiple tenants, cold/hot restart, mixed concurrent
   reads/writes, stale exposure and job retry/lease behavior. Freeze workload,
   budgets and measured thresholds before testing.
6. **P1: production hardening and deployment.** Choose target hosting, implement
   OIDC, role- and tenant-scoped authorization, TLS, rate limiting, security
   audit logs, secrets rotation, encrypted independent backups, health/SLOs,
   managed deployment, rollback and load/security testing. Confirm cost and
   exposure boundaries with owner before deploying.

These are release gates, not claims of universal correctness. The local
environment cannot compile Rust or run Docker; actual checks run on GitHub
Actions. A reference local product and a production distributed service have
different acceptance criteria.
