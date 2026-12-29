# INFERRA — Isolated Static Agentic Web Package (`public-agent/`)

This directory is an isolated, zero-build, zero-dependency static browser package
targeting **Worldwide Agentic Web MVP Profile 0.2** (pinned commit
`e4a8727d5c6807233b8976f28494bbdac7bc1c6e`).

It is **not** a proxy to any private INFERRA backend and does **not** contain
fabricated evidence, embedded API keys, or mandatory paid services.

## Public Artifacts

- `agent-manifest.json` — Site manifest declaring `inferra_freshness`,
  `front_man: "inferra_guide"`, `llm_router` (BYOK only, `mock: false`), closed
  `peer_policy`, `allowed_peers: []`, and read-only `actions.agentTools`.
- `inferra_freshness.network.json` — Resolved data-only JSON agent network with
  `inferra_guide` (front agent) delegating to `freshness_agent` and
  `evidence_agent`, plus `website_*` toolbox declarations and deny-by-default
  `sly_data: false` rules.
- `links.json` — Empty publisher default peer-link map.
- `site-actions.js` — Manifest-declared read-only site actions module.
- `_headers` — Reference CORS and security headers for static HTTPS hosting.
- `NOTICE.md` — Specification attribution and synthetic data notice.

## Replay Artifact Trust Boundary (Not Checked In)

The release candidate's authenticated CI artifact was independently downloaded
and hashed. See the repository file `public-agent/reviewed-evidence.json` for provenance
and the exact reviewed digest. Raw development source intentionally retains
a null pin; a qualified build requires the reviewed bytes and pins the digest
in the packaged runtime only.

```bash
python public-agent/build_release.py --qualified --out dist/public-agent --replay-json path/to/verified-replay.json
```

The qualified CI workflow also uploads a `qualified-public-agent` static
package after generating and checking the native replay. This package includes
the synthetic evidence and can be previewed locally without a model key.

**Important trust distinction:**

- `fixture_sha256`, `oracle_comparisons`, and `generation` inside the JSON
  artifact are **self-asserted**.
- Canonical `result_hash` and `provenance_hash` can be recomputed by anyone who
  modifies the artifact. They catch accidental corruption or naive edits, **not**
  deliberate tampering or forged origin.
- **`digest_verified` (`origin_verified: true`)** is returned **only** when the
  raw artifact bytes match an independently trusted full 64-hex SHA-256 digest
  (`trustedArtifactSha256`).
- **`structural_only_origin_unverified` (`origin_verified: false`)** is returned
  when schema, self-asserted fixture hashes, internal canonical hashes, span
  bounds, and `W4` → `W5` invariants pass without a matching independently
  trusted digest. Every action response and walkthrough output propagates
  `verification_level`, `origin_verified`, and `trust_warning`.
- If Web Crypto (`globalThis.crypto.subtle`) is unavailable, verification
  **fails closed** (`status: "invalid"`, `verification_level: "crypto_unavailable"`).
- Without an artifact, the UI fails closed and displays **Evidence: ABSENT**.

## Router URL Hardening

`parseAndValidateRouterUrl` (used by both `CredentialStore` and
`OpenAICompatibleClient`) rejects:

- Non-HTTPS URLs outside loopback hosts (`localhost`, `127.0.0.1`, `[::1]`).
- Embedded userinfo credentials (`user:pass@`, `user@`, `:pass@`).
- **Any** query string (`?`, even empty trailing `?`) or fragment (`#`, even empty trailing `#`).
- Whitespace or ASCII control characters.

Chat completions URLs are constructed strictly from `parsed.origin` and the
normalized `parsed.pathname` and re-verified before calling `fetch`.

## One-Command Local Dev Launch

Requires only Python 3 (already in the environment; no installs):

```bash
python public-agent/dev_server.py --port 8080
# Or mount a downloaded CI artifact strictly at /data/verified-replay.json:
python public-agent/dev_server.py --port 8080 --replay-json path/to/verified-replay.json
```

Then open `http://127.0.0.1:8080/`.

## Running Package Tests

Requires only Node.js 22+ (built-in `node:test`, zero npm packages):

```bash
node --test public-agent/tests/*.test.mjs
```

## Execution Modes & Honest Boundaries

1. **Live BYOK Multi-Agent Model Mode** — User enters any CORS-enabled
   OpenAI-compatible router URL, model name, and **session-only in-memory** API
   key. `inferra_guide` genuinely delegates to `freshness_agent` and
   `evidence_agent` using tool calls and executes only the 6 schema-validated
   read-only `website_*` actions.
2. **No-Key Deterministic Fixture Walkthrough** — Explicitly separate mode that
   invokes read-only site actions directly with no LLM call. It is **not** a
   model run and does **not** establish runtime conformance.

No conformance claim is made until a real multi-agent model run and official
stage validation are executed against an authorized static HTTPS deployment.
