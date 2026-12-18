# Evidence Run: smoke-seed42-fixed

- **Seed**: `42` (`entities=100`, `queries=10`, `revisions=100`)
- **Inferra vs Independent SQL Oracle**: `0 / 1000` exact-track mismatches
- **Inferra Conservative Registry Work**: `reevaluated_queries=886`, `entity_evaluations=1422`, `fallbacks=35`
- **Exhaustive Full-Refresh Work**: `query_evaluations=960`, `entity_evaluations=63220`
- **Citation-Only Baseline (deliberately incomplete)**: `membership_misses=296/960`, `unresolved_misses=545/960`, `provenance_misses=674/960`, `unseen_insertion_membership_misses=105`
- **Update Latency (`apply_mutation`)**: `p50=1.8349 ms`, `p95=3.1064 ms`
- **DB Size**: `684032` bytes
