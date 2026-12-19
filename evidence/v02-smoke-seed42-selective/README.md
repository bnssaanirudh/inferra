# Evidence Run: v02-smoke-seed42-selective

- **Seed**: `42` (`entities=100`, `queries=10`, `revisions=100`, `registry_mode=selective`)
- **Inferra vs Independent SQL Oracle**: `0 / 1000` exact-track mismatches
- **Inferra Registry Work**: `candidate=618`, `pruned_by_predicate=268`, `skipped_noop=337`, `reevaluated_queries=281`, `entity_evaluations=1154`, `fallbacks=0`
- **Exhaustive Full-Refresh Work**: `query_evaluations=960`, `entity_evaluations=63220`
- **Citation-Only Baseline (deliberately incomplete)**: `membership_misses=296/960`, `unresolved_misses=545/960`, `provenance_misses=674/960`, `unseen_insertion_membership_misses=105`
- **Update Latency (`apply_mutation`)**: `p50=0.8123 ms`, `p95=1.7614 ms`
- **Single-Query Read Latency**: `p50=0.3186 ms`, `p95=0.5782 ms`
- **DB Size**: `684032` bytes
