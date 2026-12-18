# Inferra v0.1.0-alpha Threat Model and Security Boundaries

## Deployment Assumptions

- Inferra `v0.1.0-alpha` is a local reference engine and evaluation service bound to `127.0.0.1` by default.
- It provides **no authentication, authorization, TLS termination, or multi-tenant isolation** and is **not intended to be exposed directly to the public internet**.

## Assets and Trust Boundaries

- **Trusted**: Local SQLite database file, compiled binary, local CLI user / localhost evaluation harness.
- **Untrusted Inputs**: JSON payloads sent to `POST /documents`, `POST /queries`, `POST /search`, and query parameters on `GET /queries/{id}` and `GET /changes`.

## Mitigations Implemented

1. **SQL Injection Prevention**:
   - All SQLite queries in both the Rust engine and the independent Python SQL oracle use bound parameters (`?1`, `?2`, ...).
   - Dynamic SQL fragments (field names and operators in the oracle) are resolved strictly through an explicit static allowlist mapping (`certification_active`, `contract_expiry`, `country`, `risk_score`; `eq`, `ne`, `lt`, `lte`, `gt`, `gte`). Untrusted strings are treated exclusively as bound values.
2. **Bounded Resource Use**:
   - Request bodies are bounded (`1 MiB` HTTP layer limit; `512 KiB` max document content; max `64` facts per mutation; max `16` predicates per query; max `32` default active registered queries, configurable; `top_k` bounded `1..=100`; `GET /changes` `limit` bounded `1..=500`).
   - Oversized HTTP bodies return `413 Payload Too Large`.
   - HTTP request timeouts are configured on the server.
3. **Input & Span Validation**:
   - UTF-8 byte spans are verified against `span.start <= span.end <= content.len()` and `content.is_char_boundary(...)` before persistence.
   - Numeric, date, boolean, and RFC3339 formats are strictly parsed; floats and null query literals are rejected (`422`).
4. **Log Redaction & Error Hygiene**:
   - Structured HTTP errors (`{code, message, details}`) avoid leaking internal SQLite schema paths, stack traces, or environment variables (`500` errors return a generic message while logging sanitized context).
   - No external API keys or credentials are read or used.

## Out-of-Scope Threats

- Malicious local root/filesystem users modifying the SQLite file directly outside Inferra.
- Denial-of-service from unauthenticated localhost callers within allowed rate/size limits (no rate limiter or auth middleware in v0.1).
- Hardware power-loss durability beyond SQLite `FULL` synchronous / transactional rollback guarantees tested in `T08`.
