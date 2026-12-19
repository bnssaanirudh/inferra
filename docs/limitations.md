# Inferra v0.2.0 Known Limitations

1. **Frozen Supplier Schema**: Only the four schema attributes (`certification_active`, `contract_expiry`, `country`, `risk_score`) are supported.
2. **Single Authoritative Document per Entity**: Cross-document fact merging and conflict resolution are out of scope; each `entity_id` maps 1:1 to a single `document_id`.
3. **Restricted Query Grammar**: Conjunctions (`AND`) of field-vs-literal predicates only. No `OR`, nested Boolean formulas, negation over unknown facts, joins, aggregations beyond `count`, or entity-to-entity comparisons.
4. **Closed-Store Exactness Only**: "Exact" means exact relative to the validated SQLite store, explicit `as_of`, watermark `W`, and grammar—not real-world completeness.
5. **Deterministic KV Extraction Only**: `POST /documents/extract` (`structured-kv-v1`) parses explicit `key=value` tokens only; it is not general NLP or LLM-based extraction from unstructured prose.
6. **SQLite Persistent Lexical Segment Scaling**: Persistent segments eliminate document re-tokenization and support lossless compaction and historical `W` queries, but broad multi-term queries matching nearly all 10k documents still perform SQLite window-function visibility resolution per query (`~60 ms` p50 measured at 10,019 live docs). High-QPS million-document search requires an external/custom mmap postings engine.
7. **Single-Process Serialized Writer**: All mutations, compactions, catch-ups, and query registrations serialize through one SQLite writer mutex. No horizontal scaling or distributed consensus.
8. **No Auth / Not Internet-Facing**: Binds to `127.0.0.1` by default without authentication or TLS.
9. **No Dense / Neural Retrieval**: Vector embeddings, HNSW, PyTorch training, and BEIR SciFact evaluation remain deferred.
10. **Upstream Informational Advisory**: `cargo audit` reports zero security vulnerabilities after upgrading `rusqlite` to `0.44.0` (`libsqlite3-sys 0.41.0`), and one informational unmaintained warning for `chrono 0.4.46` (`RUSTSEC-2026-0543`, no patched release available).
