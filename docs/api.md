# Inferra v0.1.0-alpha HTTP API & CLI Specification

Default listen address: `127.0.0.1:8080` (no authentication; localhost/local evaluation only).
Max request body size: `1 MiB` (`1048576` bytes; oversized payloads return `413 Payload Too Large`).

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
Returns service readiness, version, schema version, and current watermark.
```json
{
  "status": "ok",
  "version": "0.1.0-alpha.0",
  "schema_version": 1,
  "current_watermark": 0,
  "scope_notice": "Closed-store exact evaluation over validated SQLite facts; not internet-facing."
}
```

### `GET /watermark`
Returns the latest committed/processed watermark `W`.
```json
{
  "current_watermark": 4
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

- `inferra serve --db <path> [--listen 127.0.0.1:8080] [--max-queries 32]`
- `inferra demo [--db <path>]` (uses fresh temporary DB if `--db` omitted)
- `inferra replay --db <path> --workload <jsonl> [--queries <json>]`
- `inferra inspect --db <path> [--watermark W] [--query-id ID]`
