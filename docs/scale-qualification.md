# Native lexical scale qualification

Run the deterministic 10k and 100k synthetic passage profiles (not real
corpus or 1,000 saved typed queries). The native Rust CLI writes all
documents and compacts the lexical index. Real HTTP client threads query
an explicit immutable watermark at 1, 8, 10 and 32 concurrent clients.
Each unique-token or equal-frequency bucket ranking is independently
predictable. Mixed updates include a replacement, tombstone, restore,
and one approximately 100KB revision while concurrent readers retain their
original watermark. Each accepted revision is checked for current visibility;
a retry and restart must preserve history. The first query after process
start is reported separately, not represented as an OS-cache-cold run.

```bash
cargo build --release --locked --bin inferra
python3 tools/scale_qualification.py --binary target/release/inferra \
  --documents 10000 --workspace data/raw/scale-work \
  --evidence data/raw/scale-evidence
```

Use fresh directories for 100000. The benchmark records actual timings,
workload hashes, hardware, per-client p50/p95/p99, correctness checks,
update visibility and target misses. The engineering p95 gates at 100k
are search-only under 300ms for ten clients and visibility under 60s with
targeted 1 update/s (achieved pacing is reported separately). No claim of
production performance, sustained long-duration load, or million documents.
