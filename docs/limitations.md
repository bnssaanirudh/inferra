# Inferra v0.1.0-alpha Known Limitations

1. **Frozen Supplier Schema**: Only the four schema attributes (`certification_active`, `contract_expiry`, `country`, `risk_score`) are supported. Adding new attributes requires code/schema registry updates.
2. **Single Authoritative Document per Entity**: Cross-document fact merging and conflict resolution are out of scope; each `entity_id` maps 1:1 to a single `document_id`.
3. **Restricted Query Grammar**: Conjunctions (`AND`) of field-vs-literal predicates only. No `OR`, nested Boolean formulas, negation over unknown facts, joins, aggregations beyond `count`, or entity-to-entity comparisons.
4. **Closed-Store Exactness Only**: "Exact" means exact relative to the validated SQLite store, explicit `as_of`, watermark `W`, and grammar. Inferra makes no claim of real-world completeness.
5. **In-Snapshot Lexical Construction**: BM25 computes postings from visible documents at snapshot `W` rather than maintaining persistent incremental inverted segments. Suitable for reference/demo/1k–10k scale, not million-document low-latency indexing.
6. **Conservative Registry Fallback on Universe Change**: Entity creation, deletion, and restoration fall back to evaluating all registered queries (for the affected entity) because a newly introduced or removed entity affects every query's candidate universe (including `unresolved` sets).
7. **Single-Process Serialized Writer**: All mutations and query registrations serialize through one SQLite writer mutex. No horizontal scaling or distributed consensus.
8. **No Auth / Not Internet-Facing**: Binds to `127.0.0.1` by default without authentication or TLS.
