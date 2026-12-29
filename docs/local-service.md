# Local application (v0.6 reference)

This application is a local operator dashboard for a Rust-engine source database,
the reviewed generic catalog, revision-bound embeddings and saved-answer refresh.
It is not a production or Internet-facing service. Its HTTP listener binds
exclusively to 127.0.0.1. Keep the standalone Rust service and source database
private as well. It does not ingest external data or run inference models.

## Run using the curated Rust fixture

Requires a built Inferra binary and Python 3.11 or later; no third-party dependencies
for the exact query path. From the repository root, use a new private workspace.

```bash
cargo build --release --locked --bin inferra
mkdir -m 700 local-workspace
target/release/inferra replay --db local-workspace/source.db \
  --workload fixtures/manual_mutations.jsonl
PYTHONPATH=tools python3 -m service.provision \
  --source local-workspace/source.db --output local-workspace/tenant
PYTHONPATH=tools python3 -m service.server \
  --config local-workspace/tenant/config.json --port 8081
```

The provision command prints the new bearer token once. Keep it private; do
not commit it, paste it into a URL or reuse it for another tenant. Open
http://127.0.0.1:8081/ and supply the token. To reproduce an exact historical
query select **Catalog & vectors** and register the following schema:

```json
{"schema_id":"supplier","version":1,"fields":{"score":{"type":"integer","unit":"points"}}}
```

Add an annotation:

```json
{"schema_id":"supplier","schema_version":1,"document_id":"doc-A","document_version":1,"facts":[{"field":"score","status":"known","value":15,"unit":"points","span":[57,59]}]}
```

Then select **Query & evidence** and run:

```json
{"schema_id":"supplier","schema_version":1,"watermark":1,"annotation_watermark":1,"as_of":"2026-12-18","predicates":[{"field":"score","op":"eq","value":15,"unit":"points"}]}
```

The confirmed result is doc-A with exact source quote 15. The annotation
watermark is independent of the engine watermark. The schema, vector and watch
endpoints accept the documented JSON parameters in generic-catalog.md,
snapshot-retrieval.md and watch-refresh.md. Watch refresh is manually enqueued
and processed from the dashboard; it is not automatically scheduled. Generic
queries and dense retrieval are separate operations, not an automatic fusion
or autonomous question-answering pipeline.

## Security and qualification boundary

The service resolves tenant identity from a high-entropy bearer token digest,
not a client-supplied tenant name. Each tenant requires four distinct database
paths, and startup rejects existing shared inodes as well as shared paths.
The source is read-only to the sidecars. Tokens are held only in memory by
the browser; HTTP responses prohibit caching and use a restrictive CSP.
This assumes a trusted local operator and private filesystem. It has no
production OIDC/RBAC, TLS, remote-access support, rate limiting, audit exports,
background scheduler or protection against an attacker with local filesystem
access. Do not expose through a public proxy.

Local tests exercise actual HTTP isolation and authorization, static response
security, and the watch lifecycle. CI additionally builds the Rust executable,
replays a curated fixture and tests the HTTP path end to end. The browser
qualification requires Playwright and Chromium. These tests do not constitute
external-data, load, production-security or scale qualification.

### Optional local polling worker

The later automatic-refresh change adds an optional separate process. Follow
[local-worker.md](local-worker.md) to configure automatic polling and bounded
job processing. This is not a production event-driven scheduler.

### Recovery

Use the [offline backup and recovery command](backup-recovery.md) after
stopping the service, worker and source ingestion. Restore into a new
workspace with a fresh credential.
