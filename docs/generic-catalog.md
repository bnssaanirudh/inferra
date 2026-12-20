# Generic typed-fact catalog — v0.3 candidate

The optional Python/SQLite sidecar reads committed immutable Rust engine revisions **read-only**. Existing Rust supplier semantics, API, indexes and query hashes are unchanged. It makes a document-level exact query over separately reviewed typed annotations, not a new Rust selective registry or a source-truth guarantee.

## Two independent clocks

- Document watermark W selects the latest visible, non-tombstoned revision of every in-scope document.
- Annotation watermark A selects the latest full annotation event at or before A for that **exact** revision and schema version. An annotation on revision 1 never carries forward into revision 2 without another review.
- Missing reviewed facts, explicit unknowns and out-of-validity facts produce UNKNOWN. False dominates UNKNOWN under AND. Source identity, hash, UTF-8 span and evidence quote are verified.
- Schema versions are immutable and consecutive. Numeric units must match exactly; there is no implicit conversion. Decimal literals are exact strings, not floats.

## Local commands

With an existing Inferra database use:

```bash
PYTHONPATH=tools python3 -m generic.cli --source inferra.db --catalog annotations.db register-schema --input schema.json
PYTHONPATH=tools python3 -m generic.cli --source inferra.db --catalog annotations.db annotate --input review.json
PYTHONPATH=tools python3 -m generic.cli --source inferra.db --catalog annotations.db query --input query.json
PYTHONPATH=tools python3 -m generic.cli --source inferra.db --catalog annotations.db status
```

Example schema:
```json
{"schema_id":"filing","version":1,"fields":{"revenue":{"type":"decimal","unit":"USD"},"filing_date":{"type":"date"}}}
```

Example human-reviewed annotation (the span must match the actual revision's UTF-8 bytes; these illustrative offsets are not verified real filing evidence):
```json
{"schema_id":"filing","schema_version":1,"document_id":"document-1","document_version":1,"reviewer":"local-reviewer","facts":[{"field":"revenue","status":"known","value":"123.45","unit":"USD","span":[0,6]}]}
```

Example query:
```json
{"schema_id":"filing","schema_version":1,"watermark":10,"annotation_watermark":3,"as_of":"2026-01-01","document_ids":["document-1"],"predicates":[{"field":"revenue","op":"gte","value":"100","unit":"USD"}]}
```

An omitted document scope means every currently visible document, including those without annotations; they remain unresolved rather than silently excluded. The result contains membership and counts, audit evidence, reasons, and canonical plan/result/provenance hashes.

## Boundaries

The sidecar is single-machine and trusted-operator only; the reviewer string is an assertion, **not authenticated identity**. It cannot certify real-world truth, parse or validate financial contexts automatically, or infer typed facts from SEC candidates. A later corrected annotation creates a new annotation-clock event; an exact repeated submission returns its original event. Full fact-set replacement is intentional. No production authorization, distinct tenant isolation, incremental generic registry, or independent generic SQL oracle is claimed. The source database path is pinned, and source-revision hashes are checked. Keep source and annotation databases in a coordinated backup. The tests cover historical clocks, precise decimal comparisons, unknowns, validity, evidence spans, idempotency, schema immutability, scope, and CLI persistence; CI also replays Rust fixtures.
