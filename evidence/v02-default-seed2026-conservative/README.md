# Evidence Run: v02-default-seed2026-conservative

- **Seed**: `2026` (`entities=1000`, `queries=100`, `revisions=1000`, `registry_mode=conservative`)
- **Inferra vs Independent SQL Oracle**: `0 / 10999` exact-track mismatches
- **Inferra Registry Work**: `candidate=88090`, `pruned_by_predicate=0`, `skipped_noop=0`, `reevaluated_queries=88090`, `entity_evaluations=130180`, `fallbacks=460`
- **Exhaustive Full-Refresh Work**: `query_evaluations=96400`, `entity_evaluations=65021100`
- **Citation-Only Baseline (deliberately incomplete)**: `membership_misses=51089/96400`, `unresolved_misses=64847/96400`, `provenance_misses=77550/96400`, `unseen_insertion_membership_misses=21959`
- **Update Latency (`apply_mutation`)**: `p50=66.6711 ms`, `p95=129.123 ms`
- **Single-Query Read Latency**: `p50=1.3056 ms`, `p95=2.5131 ms`
- **DB Size**: `39145472` bytes
