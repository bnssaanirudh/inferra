# Evidence Run: v02-smoke-seed17-selective

- **Seed**: `17` (`entities=100`, `queries=10`, `revisions=100`, `registry_mode=selective`)
- **Inferra vs Independent SQL Oracle**: `0 / 1000` exact-track mismatches
- **Inferra Registry Work**: `candidate=566`, `pruned_by_predicate=321`, `skipped_noop=243`, `reevaluated_queries=323`, `entity_evaluations=953`, `fallbacks=0`
- **Exhaustive Full-Refresh Work**: `query_evaluations=980`, `entity_evaluations=68270`
- **Citation-Only Baseline (deliberately incomplete)**: `membership_misses=344/980`, `unresolved_misses=565/980`, `provenance_misses=681/980`, `unseen_insertion_membership_misses=156`
- **Update Latency (`apply_mutation`)**: `p50=1.0321 ms`, `p95=1.8794 ms`
- **Single-Query Read Latency**: `p50=0.3271 ms`, `p95=0.5645 ms`
- **DB Size**: `729088` bytes
