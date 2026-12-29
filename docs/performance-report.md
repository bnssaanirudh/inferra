# INFERRA `public-agent/` — Measured Performance Qualification

Measured directly with:

```bash
node public-agent/tests/perf_benchmark.mjs
```

## Environment & Conditions

- **Runtime:** Node.js `v22.13.0` (`win32-x64`, `12` CPUs)
- **Artifact size:** `11,490` bytes (test-only structurally valid synthetic fixture; excludes network round-trips and live LLM inference)
- **Process memory after benchmark:** RSS `53.13 MB`, heap used `5.95 MB`
- **Warmup:** `5` iterations discarded per operation before measurement

## Measured Latencies

| Operation | Iterations | p50 (ms) | p95 (ms) | max (ms) |
|---|---:|---:|---:|---:|
| `validateManifest + validateNetwork` | `200` | `0.033` | `0.362` | `1.706` |
| `verifyReplayArtifact` (full SHA-256 + 7 snapshots) | `100` | `25.373` | `323.359` | `714.918` |
| `website_get_evidence_status` | `200` | `0.004` | `0.010` | `0.411` |
| `website_list_snapshots` | `200` | `0.005` | `0.013` | `0.028` |
| `website_get_snapshot(W5)` | `200` | `0.321` | `0.975` | `2.210` |
| `website_compare_watermarks(W4->W5)` | `200` | `0.031` | `0.133` | `1.444` |
| `website_get_entity_evidence(W5, C)` | `200` | `0.030` | `0.182` | `1.164` |
| `website_get_unseen_insertion` | `200` | `0.008` | `0.038` | `0.381` |

## Limitations & Baselines

- These are **local microbenchmarks** over the small 10-mutation synthetic replay artifact, **not** production hosting or large-scale corpus benchmarks.
- `verifyReplayArtifact` p95/max (`323–715 ms`) reflects repeated tight-loop Web Crypto `subtle.digest` calls across 100 consecutive verifications; normal page load verifies once (`p50 ~25 ms`).
- **Not measured here:** live HTTPS CDN cold-start TTFB, live external LLM router inference latency, and large-scale browser memory under 10k+ documents.
- Historical native Rust engine measurements remain documented separately in [README.md](../README.md) (`v0.2.0` WSL2 runs) and are **not** re-stated as new hackathon measurements.
