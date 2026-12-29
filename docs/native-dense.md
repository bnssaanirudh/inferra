# Native dense exact search — development candidate

Native schema migration 003 adds model specifications, durable per-revision
embedding jobs, and immutable little-endian f32 embeddings to the same SQLite
database as the Rust revision log. New non-tombstone revisions enqueue jobs for
every registered model in the source mutation transaction; rolled-back
revisions leave no jobs. Registering a model backfills every historical
non-tombstone revision. Maximum 16 registered pinned model recipes.

## Local operator workflow

Use the existing private Rust server (loopback only) and JSON POST requests:

| Endpoint | JSON fields |
| --- | --- |
| /vectors/models | repository, revision (40 lowercase hex), dimension (1–4096), pooling (mean/cls/manual), normalization (l2) |
| /vectors/pending | model fingerprint, optional after_revision_id cursor, limit (1–128) |
| /vectors/job-content | model fingerprint, revision_id |
| /vectors/embedding | model fingerprint, document_id, version, content_hash, vector |
| /vectors/search | model fingerprint, explicit watermark, optional embedding_watermark, query_vector, top_k (1–100), optional allow_partial (default false) |

The embedding worker reads the exact job revision and verifies its SHA-256.
Supply vectors from the same external pinned embedding recipe, with finite
values and unit L2 norm within 1e-4. Uploads are immutable; identical retries
return the original embedding clock and a different embedding conflicts.
Job discovery is at-least-once with no exclusive lease; idempotent publication
provides safety for duplicate workers. This does not claim exactly-once model
inference or authenticated reviewer/model identity.

Native exact cosine uses the two pinned clocks `(W,E)`: W is committed source
history and E is the embedding publication watermark. A missing current revision
does not fall back to any earlier embedding. Strict mode returns 409; explicit
partial mode reports total visible and indexed counts, missing count, up to
100 missing document IDs, and exact hits. Order is descending cosine then
ascending document ID; the response returns both clocks and each hit's revision
and content hash. Later embedding arrivals cannot retroactively change a
pinned (W,E). Tombstones hide earlier live vectors but preserve history.

The migration is additive and native state participates in the existing SQLite
backup. Do not expose the private Rust API to untrusted networks; job-content
returns source bytes. Native exact retrieval is O(ND), not a durable ANN index.
The existing optional Python vector sidecar has its own model fingerprint,
storage and clock. It is not implicitly migrated or combined with native results.

Regression criteria: transactional enqueue/rollback, model backfill, duplicate
uploads, hash and dimension validation, model isolation, missing-current
fail-closed, late-arrival snapshots, tombstone/restore, reopen, HTTP contract
and the existing workspace suite. A persistent graph and automatic model
worker, incremental ANN update/outbox, and pinned neural benchmark through the
native API remain next steps.

## Pinned CPU worker

Install CPU PyTorch and the pinned benchmark dependencies described in
[snapshot-retrieval.md](snapshot-retrieval.md). The bounded worker accepts only
a literal loopback base, disables proxies and redirects, downloads the pinned
MiniLM recipe with remote code disabled, verifies every fetched revision hash,
validates numeric output and verifies the returned f32 byte digest.

```bash
PYTHONPATH=tools python -m retrieval.native_worker \
  --base http://127.0.0.1:8080 --batch-size 32 --max-jobs 1000
```

It resumes pending work safely after restart and prints aggregate counts only.
The full native SciFact workflow executes the worker on all 5,183 passages,
runs 300 judged queries through the actual Rust HTTP endpoint, independently
checks cosine scores and ranking membership, tests reopen, and records
retrieval metrics and p95 latency. No source texts or vector bytes are uploaded
as public evidence.
