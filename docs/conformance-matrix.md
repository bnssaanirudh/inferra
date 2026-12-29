# Open Agentic Web MVP Profile 0.2 — Conformance Matrix

Pinned specification: `cognizant-ai-labs/agentic-web` commit
`e4a8727d5c6807233b8976f28494bbdac7bc1c6e` (`docs/worldwide_agentic_web_mvp_spec.md`).

> **Disclaimer:** Local checks below were run with our own offline checker
> (`public-agent/tests/check_mvp02_conformance.mjs`), unit tests, and headless
> Chrome E2E tests (`public-agent/tests/browser_e2e.mjs` using a loopback mock
> router). The official external `conformance/check_site.mjs` runner was **not**
> executed here, and no live LLM model call has run yet.

## Stage 1 Criteria Matrix

| Code | Check ID | Status | Notes |
|---|---|---|---|
| S1 | `site.url` | **UNTESTED** | Requires authorized public HTTPS deployment URL. |
| S2 | `site.https` | **UNTESTED** | Local verification uses loopback HTTP; HTTPS required for production. |
| M1 | `manifest.read` | **PASS** | `public-agent/agent-manifest.json` is valid JSON object. |
| M2 | `manifest.cors` | **PASS (config)** | `_headers` and `dev_server.py` set `Access-Control-Allow-Origin: *`. Must re-verify on live HTTPS host. |
| M3 | `manifest.networks` | **PASS** | Lists `inferra_freshness` with `name`, `front_man`, `hocon`. |
| M4 | `manifest.router` | **PASS** | Declares `byok_router: "https://openrouter.ai/api/v1"`, `mock: false`, no embedded key. |
| M5 | `manifest.peer_policy` | **PASS** | Closed by default (`allowed_peers: []`, `peer_policy.mode: "closed"`). |
| L1 | `links.read` | **PASS** | `public-agent/links.json` is valid public JSON (`version: 1`). |
| N1 | `network.read` | **PASS** | `./inferra_freshness.network.json` exists and is readable. |
| N2 | `network.cors` | **PASS (config)** | `_headers` and `dev_server.py` set `Access-Control-Allow-Origin: *` for `/*.network.json`. |
| N3 | `network.parse` | **PASS** | Valid JSON object matching Neuro SAN data model. |
| N4 | `network.data_only` | **PASS** | Zero `${...}` substitutions or publisher-local paths. |
| N5 | `network.agents` | **PASS** | 3 agents (`inferra_guide`, `freshness_agent`, `evidence_agent`) + 6 `website_*` toolbox declarations. |
| N6 | `network.front_agent` | **PASS** | `front_man` is `inferra_guide` (an LLM agent, not a tool). |
| N7 | `network.model` | **PASS** | All 3 agents carry non-empty `instructions` and `function.description`. |
| N8 | `network.references` | **PASS** | All agent tool references resolve cleanly. |
| N9 | `network.peers` | **INFO** | No external partner network URLs declared in default network JSON. |
| N10 | `network.grounded` | **PASS** | 6 strictly read-only site actions declared under `actions.agentTools`. |
| N11 | `network.private_context` | **PASS** | All `sly_data` rules (`to_downstream`, `to_upstream`, `from_downstream`) explicitly set to `false`. |
| N12 | `network.coded_tools` | **PASS** | Pure portable data profile; no coded tools declared. |
| F1 | `files.secrets` | **PASS** | Zero API keys or secret patterns in public files. |
| P1 | `page.runs` | **UNTESTED** | Mock loopback E2E passes; live model/official runner required for Stage 1 PASS. |
| P2 | `page.model` | **UNTESTED** | No authorized API key or local model server available in this environment. |
| P3 | `page.grounded` | **UNTESTED** | Read-only site actions invoked in unit + mock E2E tests; live model run pending. |
| P4 | `page.asks` | **PASS** | No write or irreversible actions exist (all 6 actions are strictly read-only). |
| P5 | `page.partner` | **INFO** | Closed peer policy verified in Chrome E2E; `ConsentGate` & `executePeerNetwork` tested in unit tests. |
| P6 | `page.key` | **PASS (local)** | Memory-only `CredentialStore`, strict origin-scoped disclosure, userinfo/query/fragment URL rejection, key redaction, zero `localStorage`/`sessionStorage`/`cookie` persistence verified in Chrome E2E. |
