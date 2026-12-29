# Inferra v0.2.0 HTTP API & CLI Specification

Default listen address: `127.0.0.1:8080` (no authentication; localhost/local evaluation only).
Max request body size: `1 MiB` (`1048576` bytes; oversized payloads return `413 Payload Too Large`).
Machine-readable OpenAPI 3.1 contract: [openapi.yaml](openapi.yaml).

## Structured Error Format

All error responses return JSON:
```json
{
  "code": "VALIDATION_ERROR",
  "message": "Human-readable error description",
  "details": {}
}
```

Status codes:
- `400 Bad Request`: Malformed JSON or invalid query parameter syntax
- `404 Not Found`: Unknown `query_id`, unknown `document_id`, or unknown/negative/future `watermark`
- `409 Conflict`: Stale/non-increasing `version`, reused `idempotency_key` with differing payload fingerprint, conflicting `entity_id <-> document_id` binding, or same `query_id` registered with a different canonical plan
- `413 Payload Too Large`: Request body exceeds limit
- `422 Unprocessable Entity`: Domain/schema validation failure (unknown field, unsupported operator, wrong literal type, out-of-range `risk_score`, invalid date/RFC3339, invalid UTF-8 span bounds, invalid tombstone, `top_k` out of `1..=100`, empty/oversized predicates)
- `500 Internal Server Error`: Unexpected internal error (sanitized)

## Endpoints

### `GET /health`
Returns service readiness, version, schema version, dual watermark lag state, and registry mode.
```json
{
  "status": "ok",
  "version": "0.2.0",
  "schema_version": 4,
  "current_watermark": 0,
  "committed_watermark": 0,
  "processed_watermark": 0,
  "watermark_lag": 0,
  "registry_mode": "selective",
  "scope_notice": "Exact relative to validated SQLite store, explicit as_of date, watermark W, and typed grammar."
}
```

### `GET /watermark`
Returns the latest committed watermark, materialized processing watermark, and lag.
```json
{
  "current_watermark": 4,
  "committed_watermark": 4,
  "processed_watermark": 4,
  "lag": 0
}
```

### `POST /documents`
Applies a complete document revision (or tombstone). Returns `201 Created` for a new accepted mutation, or `200 OK` for an identical idempotent retry (returning original `watermark`).
Request:
```json
{
  "document_id": "doc-A",
  "entity_id": "A",
  "version": 1,
  "source_timestamp": "2026-12-18T09:00:00Z",
  "content": "Supplier A certification_active=true contract_expiry=2027-03-01",
  "tombstone": false,
  "facts": [
    {
      "attribute": "certification_active",
      "status": "known",
      "value": true,
      "span": { "start": 11, "end": 36 },
      "valid_from": "2026-01-01",
      "valid_to": "2028-01-01"
    },
    {
      "attribute": "contract_expiry",
      "status": "known",
      "value": "2027-03-01",
      "span": { "start": 37, "end": 63 }
    }
  ],
  "extractor_version": "manual-fixture-v1",
  "idempotency_key": "req-doc-a-v1"
}
```
Response (`201` / `200`):
```json
{
  "document_id": "doc-A",
  "entity_id": "A",
  "version": 1,
  "watermark": 1,
  "content_hash": "...",
  "request_fingerprint": "...",
  "deduplicated": false
}
```

### `POST /documents/extract`
Extracts typed facts from UTF-8 text via the deterministic rule-based `structured-kv-v1` adapter (`key=value`, optional `[valid_from..valid_to]` half-open intervals, `unknown`/`pending`/`?` status) with exact UTF-8 byte spans, validates via the standard mutation pipeline, and ingests atomically (`201 Created` or `200 OK` on identical retry). **Not** a general NLP or LLM extractor.
Request:
```json
{
  "document_id": "doc-A",
  "entity_id": "A",
  "version": 1,
  "source_timestamp": "2026-12-18T09:00:00Z",
  "content": "Supplier A certification_active[2026-01-01..2028-01-01]=true contract_expiry=2027-06-30 country=IN risk_score=pending",
  "idempotency_key": "ext-doc-a-v1"
}
```

### `POST /queries`
Registers an immutable typed query at current committed watermark `W0`, evaluates all visible entities at `W0`, and returns the current answer (`201 Created`, or `200 OK` if identical `query_id` and canonical plan already exist; `409 Conflict` if `query_id` exists with a different canonical plan).
Request:
```json
{
  "query_id": "eligible-suppliers",
  "as_of": "2026-12-18",
  "predicates": [
    { "field": "certification_active", "op": "eq", "value": true },
    { "field": "contract_expiry", "op": "gte", "value": "2026-12-18" }
  ],
  "projection": "entities"
}
```

### `GET /queries/{id}?watermark=W`
Returns the query answer at `W` (defaults to current committed watermark).
- If `W == current_watermark`: returns the materialized registry view (`freshness: "current"`).
- If `0 <= W < current_watermark`: evaluates the immutable canonical plan over the historical snapshot at `W` (`freshness: "historical_snapshot"`).
- Rejects `W < 0` or `W > current_watermark` with `404` / `422` (`404` for unknown/future watermark per spec).

### `POST /search`
Deterministic BM25 lexical search at optional `watermark` (defaults to current `W`). `top_k` must be `1..=100`.
Request:
```json
{
  "text": "certification supplier",
  "top_k": 10,
  "watermark": 2
}
```
Response (`200 OK`):
```json
{
  "watermark": 2,
  "total_live_documents": 3,
  "hits": [
    { "document_id": "doc-C", "entity_id": "C", "version": 1, "score": 0.6931471805599453 }
  ]
}
```

### `GET /changes?after=W&limit=N`
Ordered audit log of committed mutations and affected queries for `watermark > after`, ordered ascending by committed `watermark`, returning whole mutation groups only (`limit` `1..=500`, default `50`).

## CLI Commands

- `inferra serve --db <path> [--listen 127.0.0.1:8080] [--max-queries 32] [--registry-mode selective|conservative]`
- `inferra demo [--db <path>] [--json]` (uses fresh temporary DB if `--db` omitted)
- `inferra replay --db <path> --workload <jsonl> [--queries <json>] [--registry-mode selective|conservative] [--snapshot-every N] [--out <jsonl>]`
- `inferra inspect --db <path> [--watermark W] [--query-id ID]`
- `inferra compact --db <path>` (losslessly compacts persistent lexical BM25 segments into 1 segment)
- `inferra bench-lexical --db <path> [--query TEXT] [--top-k 10] [--iterations 25] [--compact-first]`

### Native dense experimental endpoints

See [native dense exact retrieval](native-dense.md) for local-only model
registration, revision-bound embedding jobs, immutable uploads and pinned
two-clock cosine search. The existing lexical and typed query endpoints remain
unchanged.

### Native reviewed typed experimental endpoints

See [native reviewed typed queries](native-typed.md) for schema registration,
immutable revision-bound annotation and exact two-clock typed retrieval.
