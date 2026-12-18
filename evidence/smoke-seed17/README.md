# Evidence Run: smoke-seed17

- **Seed**: `17` (`entities=100`, `queries=10`, `revisions=100`)
- **Inferra vs Independent SQL Oracle**: `0 / 1000` exact-track mismatches
- **Inferra Conservative Registry Work**: `reevaluated_queries=887`, `entity_evaluations=1274`, `fallbacks=50`
- **Exhaustive Full-Refresh Work**: `query_evaluations=980`, `entity_evaluations=68270`
- **Citation-Only Baseline (deliberately incomplete)**: `membership_misses=344/980`, `unresolved_misses=565/980`, `provenance_misses=681/980`, `unseen_insertion_membership_misses=156`
- **Update Latency (`apply_mutation`)**: `p50=2.0941 ms`, `p95=3.3531 ms`
- **DB Size**: `708608` bytes
