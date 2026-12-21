# Native reviewed typed queries — development candidate

Schema migration 004 stores immutable field definitions and full reviewed
annotation events in the same SQLite database as the source revision log.
The native generic search has a source watermark W and independent annotation
watermark A. A new revision never inherits the old reviewed facts.

Local-only JSON POST endpoints:
- `/typed/schemas`: schema_id, consecutive version, fields (boolean, integer,
  decimal, string, date; optional exact unit only for numeric fields).
- `/typed/annotations`: schema_id, schema_version, document_id, document_version,
  exact content_hash, reviewer and full facts. Each known fact has field,
  status=known, value, optional unit, nonempty byte span [start,end] and optional
  valid_from/valid_to; an unknown fact has field, status=unknown and reason.
- `/typed/search`: schema_id, schema_version, explicit watermark,
  annotation_watermark, as_of, predicates (field/op/value/optional unit), optional
  document_ids. Up to 16 conjunction predicates. All current visible documents
  in scope, including unreviewed revisions, participate.

Decimals are exact canonical base-10 strings up to 128 bytes (not f64);
no exponent or implicit unit conversion. UTF-8 spans are verified and
reconstructed from the revision. Missing, explicitly unknown and invalid-time
facts are unresolved, with false dominating unknown for conjunction.
Reviewed facts and schema hashes, result membership and provenance hashes are
deterministic and tied to exact clocks. Reviewer strings assert a trusted local
reviewer and do not authenticate human identity or prove source truth. The
test compares memberships, reasons and evidence with the independent existing
Python reference across 120 queries with historical versions and corrections.

The initial native generic path limits queries to 10,000 visible in-scope
documents (use explicit scope on larger corpora), uses a full snapshot scan,
does not yet supply a native watch registry or selective index, and does not
auto-migrate the separate Python catalog or its hashes. Never expose the
private native HTTP listener publicly.

The native reviewed query also bounds each evidence span to 4 KiB, cumulative
confirmed quote bytes to 8 MiB and evidence/reason records to 10,000 per
query. A query exceeding a bound returns an explicit error; narrow its scope.
The CLI HTTP server omits the experimental native vector and typed routes when
bound to a non-loopback address. Existing legacy routes are unchanged; this
is a local protection, not OIDC/RBAC or a production security boundary.
