# Evidence Run: v02-default-seed2026-selective

- **Seed**: `2026` (`entities=1000`, `queries=100`, `revisions=1000`, `registry_mode=selective`)
- **Inferra vs Independent SQL Oracle**: `0 / 10999` exact-track mismatches
- **Inferra Registry Work**: `candidate=55927`, `pruned_by_predicate=32163`, `skipped_noop=26044`, `reevaluated_queries=29883`, `entity_evaluations=98017`, `fallbacks=0`
- **Exhaustive Full-Refresh Work**: `query_evaluations=96400`, `entity_evaluations=65021100`
- **Citation-Only Baseline (deliberately incomplete)**: `membership_misses=51089/96400`, `unresolved_misses=64847/96400`, `provenance_misses=77550/96400`, `unseen_insertion_membership_misses=21959`
- **Update Latency (`apply_mutation`)**: `p50=32.1844 ms`, `p95=73.2958 ms`
- **Single-Query Read Latency**: `p50=1.2088 ms`, `p95=1.9947 ms`
- **DB Size**: `19947520` bytes
