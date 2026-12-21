# Snapshot-aware dense + hybrid retrieval (v0.4 candidate)

The optional vector catalog is a separate SQLite store bound to an existing Rust source database, opened read-only. Each vector is immutable for a specific pinned model revision, source document ID and document version. It records the source content digest, accepted watermark, vector digest and unit normalization.

Exact cosine is the correctness reference. A historical query evaluates only the latest non-tombstoned revision visible at the requested W. Missing vectors from the visible version fail by default; partial exact search requires explicit opt-in and returns missing-document IDs, coverage and snapshot hash. No old/future vector substitutes for a missing vector. Model revision, pooling, dimension and normalization are bound by a fingerprint. This accepts **externally generated embeddings**; it does not yet verify a GPU/model training or embedding-generation pipeline.

## Local CLI
```bash
PYTHONPATH=tools python3 -m retrieval.cli --source inferra.db --catalog vectors.db register-model --input model.json
PYTHONPATH=tools python3 -m retrieval.cli --source inferra.db --catalog vectors.db put --input vector.json
PYTHONPATH=tools python3 -m retrieval.cli --source inferra.db --catalog vectors.db search --input query.json
PYTHONPATH=tools python3 -m retrieval.cli --source inferra.db --catalog vectors.db hybrid --input hybrid.json
```

The model JSON takes repository, immutable 40-hex revision, dimension, pooling (mean/cls/manual), normalization (l2). The vector JSON takes model (fingerprint), document_id, version and vector. The query JSON takes model, query_vector, watermark, top_k, backend (exact or hnsw), and optional document_ids, require_complete. These vectors must derive from the same pinned embedding recipe; the sidecar validates consistency, not semantics.

HNSW is optional: `pip install numpy==1.26.4 hnswlib==0.8.0`. It creates an in-memory generation specifically from the requested complete visible snapshot and reranks a bounded ANN candidate set using exact cosine. It does not publish mixed-watermark generations. This initial reference rebuilds per query; durable graph generation, cache lifecycle, memory/latency/recall characterization and production scale are outstanding.

Hybrid accepts a JSON object with dense (the above query), lexical (a trusted Rust POST /search response for the **same source DB and explicit watermark**), and top_k. Reciprocal rank fusion (k=60) validates snapshot watermark, live document count, returned revision IDs and rank uniqueness. Rust lexical responses do not expose full content hashes, so the operator must ensure the response is from that same DB; there is no remote cryptographic binding. Scoped lexical ranking filters a global candidate set after retrieval and may miss scoped candidates outside that set. Ranked retrieval never certifies exact typed facts.

## Held-out metrics

```bash
PYTHONPATH=tools python3 -m retrieval.metrics --qrels path/to/qrels/test.tsv --run predictions.jsonl --out metrics.json
```

Predictions use one JSONL row per judged query: `{"query_id":"q1","document_ids":["d1","d2"]}`. Report macro recall@10/100, nDCG@10 with linear relevance gain, MRR@10 including missing judged-query rankings as zero, and SHA-256 input identities. Extra queries, duplicates, and no-positive judgment sets are rejected. Use official BEIR SciFact test qrels and frozen held-out predictions; no actual BEIR retrieval run is asserted here. Timing, build cost and memory, ANN recall against exact cosine, and additional domain validation remain to be measured.

## Full SciFact neural benchmark

The v0.7 qualification command pins the Apache-2.0 MiniLM model
`sentence-transformers/all-MiniLM-L6-v2@c9745ed1d9f207416be6d2e6f8de32d1f16199bf`
(384-dimensional output). The official BEIR archive is obtained from the
[BEIR project download host](https://public.ukp.informatik.tu-darmstadt.de/thakur/BEIR/datasets/scifact.zip).
Use Python 3.11, CPU PyTorch 2.7.1, and the checked-in benchmark dependencies.
The full 5,183-document / 300-judged-query denominator is mandatory.
```bash
python -m pip install torch==2.7.1 --index-url https://download.pytorch.org/whl/cpu
python -m pip install -r tools/retrieval/requirements-benchmark.txt
PYTHONPATH=tools OPENBLAS_NUM_THREADS=2 python -m retrieval.beir_bench \
  --archive /path/to/scifact.zip --workspace data/raw/beir-work \
  --evidence data/raw/beir-evidence --binary target/release/inferra
```
The benchmark replays title+text as lexical-only revisions using a fixed
benchmark timestamp, compacts the native index, and queries the actual Rust
HTTP BM25 endpoint. The MiniLM model generates normalized embeddings in
batches and persists them in the version-bound vector catalog; the first
query is cross-checked against an independent exact array reference.
It builds one pinned HNSW generation and evaluates native BM25, exact dense,
HNSW and RRF on the same official test judgments. The fixed initial HNSW
parameters are M=16, efConstruction=100, efSearch=128, seed=17. No test-set
tuning or reranking; the report contains ranking hashes, model revision,
dataset hashes, software versions, latency per ranking stage, build
timings, and measured relevance / exact-neighbor recall. No raw corpus is
published. The benchmark is not a historical HNSW serving benchmark;
the native catalog remains the snapshot-visibility reference.
