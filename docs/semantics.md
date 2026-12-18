# Inferra v0.1.0-alpha Semantics Contract

## 1. Ingestion Watermark vs. Source Timestamp vs. As-Of Validity

Inferra strictly separates three temporal concepts:

1. **Ingestion Watermark (`W`)**:
   - A globally monotonic integer (`0` at genesis, incremented by `1` for every accepted non-duplicate mutation).
   - Assigned strictly in serialized SQLite transaction commit order.
   - Controls **revision visibility**: at watermark `W`, a document's visible state is its latest revision with `accepted_watermark <= W`. If that revision has `tombstone = true`, the document is excluded from both the typed entity universe and lexical search at `W`.
2. **Source Timestamp (`source_timestamp`)**:
   - Caller-supplied RFC3339 timestamp recorded as immutable metadata on each revision.
   - Never used to order revisions, determine `W`, or control snapshot visibility.
3. **As-Of Date (`as_of`)**:
   - Required `YYYY-MM-DD` UTC date on every typed query; the wall clock is never implicitly consulted.
   - Controls **fact validity eligibility** within the visible revision: a fact with optional `[valid_from, valid_to)` is valid at `as_of` iff `(valid_from IS NULL OR as_of >= valid_from)` AND `(valid_to IS NULL OR as_of < valid_to)`.
   - Both endpoints follow half-open interval semantics: `valid_from` is inclusive, `valid_to` is exclusive (`as_of == valid_to` is out-of-validity).

## 2. Document, Entity, and Tombstone Rules

- **Authoritative 1:1 Entity Mapping**: Each non-null `entity_id` maps to at most one `document_id`, and a `document_id` cannot change its `entity_id` (or switch between entity-bearing and lexical-only) across revisions. Violations fail with `409 Conflict`.
- **Lexical-only Documents**: Mutations with `entity_id = null` must carry `facts = []` (otherwise `422`). They participate in lexical BM25 retrieval and are excluded from the typed entity candidate universe.
- **Version Monotonicity**: `version` must be a positive integer (`>= 1`) strictly greater than the document's prior accepted `version` (gaps allowed). Non-increasing versions (when not an exact idempotent retry) fail with `409 Conflict`.
- **Tombstones**: A mutation with `tombstone = true` must target an existing `document_id` (having at least one prior revision), must have empty `content` (`""`) and empty `facts` (`[]`), and preserves the document's `entity_id`. A subsequent higher-version revision with `tombstone = false` restores the document and entity.
- **Idempotency**: Each mutation supplies an `idempotency_key` and yields a canonical `request_fingerprint` (SHA-256 of the validated payload excluding `idempotency_key`). Retrying with the same key and fingerprint returns `200 OK` and the original `W` without side effects; reusing the key with a different fingerprint returns `409 Conflict`.

## 3. Typed Schema and Three-Valued Logic (3VL)

### Frozen Supplier Schema

| Field | Type | Allowed Operators | Domain Constraints |
|---|---|---|---|
| `certification_active` | `boolean` | `eq`, `ne` | JSON boolean |
| `contract_expiry` | `date` | `eq`, `ne`, `lt`, `lte`, `gt`, `gte` | `YYYY-MM-DD` UTC date |
| `country` | `string` | `eq`, `ne` | UTF-8 string |
| `risk_score` | `integer` | `eq`, `ne`, `lt`, `lte`, `gt`, `gte` | Integer `0..=100` |

Queries are conjunctions (`AND` only) of `1..=16` predicates over schema fields with an explicit `as_of` date and `projection` (`"entities"` or `"count"`). Unsupported operators, unknown fields, mismatched literal types, floats, or null literals are rejected (`422`).

### Fact Truth Evaluation

For a live entity `E` at watermark `W` and query predicate `P` on field `F`:
1. If `E`'s visible revision has no fact row for `F` -> `UNKNOWN` (`missing_fact`).
2. Else if the fact row has `status = "unknown"` -> `UNKNOWN` (`explicit_unknown`).
3. Else if `as_of` falls outside `[valid_from, valid_to)` -> `UNKNOWN` (`out_of_validity`).
4. Else evaluate `fact.value <op> P.value` -> `TRUE` or `FALSE`.
   - Note: `ne` requires a known, in-validity fact value; missing/unknown/expired facts evaluate to `UNKNOWN`, never `TRUE`.

### Entity Conjunction (Kleene 3VL)

Across all predicates `P_1 ... P_k` of query `Q`:
- If **any** `P_i` evaluates to `FALSE` -> entity outcome is `NON_MATCH` (even if other predicates are `UNKNOWN`).
- Else if **all** `P_i` evaluate to `TRUE` -> entity outcome is `MATCH` (confirmed).
- Else (no `FALSE`, at least one `UNKNOWN`) -> entity outcome is `UNKNOWN` (unresolved).

Inferra never treats missing records as negation (`FALSE`) and never claims open-world completeness outside the validated store at `(W, as_of)`.

## 4. Atomic Publication, Canonicalization, and Provenance

- **Canonical Plan**: Predicates are sorted deterministically by `(field, op, canonical_value)` and deduplicated; `plan_hash` is the SHA-256 of `{as_of, predicates, projection}`.
- **Result Hash (`result_hash`)**: SHA-256 of the canonical semantic answer payload (`confirmed_entities` and `unresolved_entities` sorted lexicographically for `"entities"`, or `confirmed_count` and `unresolved_count` for `"count"`), excluding timestamps and watermarks.
- **Provenance Hash (`provenance_hash`)**: SHA-256 of sorted supporting evidence references `(entity_id, field, document_id, version, span_start, span_end)` for confirmed entities and `(entity_id, field, reason)` for unresolved entities. If a document revision updates evidence spans or version without changing confirmed/unresolved entity sets, `result_hash` stays constant while `provenance_hash` updates.
- **Atomic Publication**: Every mutation transaction commits revision history, fact rows, registry delta updates, materialized answers, audit records, and `current_watermark` together. No reader ever observes partial writes or a watermark ahead of materialized registry answers.

## 5. Deterministic Lexical Retrieval (BM25)

- **Tokenizer**: Unicode NFKC normalization, `char::to_lowercase()`, split on `!char::is_alphanumeric()`, discarding empty tokens.
- **Scoring**: At snapshot `W`, over all live non-tombstoned documents (`N`, average token length `avgdl`):
  - `k1 = 1.2`, `b = 0.75`
  - `IDF(t) = ln(1 + (N - df(t) + 0.5) / (df(t) + 0.5))`
  - `score(d, Q) = sum_{t in distinct(Q), tf(t, d) > 0} IDF(t) * (tf * (k1 + 1)) / (tf + k1 * (1 - b + b * dl / avgdl))`
- **Ordering**: Descending `score`, tie-broken ascending by `document_id`. `top_k` is bounded to `1..=100`.
