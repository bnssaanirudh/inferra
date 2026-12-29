# INFERRA — Release Acceptance Report (Hackathon Candidate)

Date: 2026-12-29  
Branch: `hackathon/open-agentic-web`  
Baseline CI commit: `98a0dfbd53d8bbd8e05ac1e37a2701e8da98314d`  
Baseline CI run: https://github.com/bnssaanirudh/inferra/actions/runs/52527305983 (`completed` / `success`)  
Target: Open Agentic Web Challenge (deadline 2027-01-11, 21:30 IST)

## Scope & Honest Verdict

This package is a **release-candidate static web bundle** demonstrating INFERRA's
synthetic freshness scenario (`synthetic_fixture_only`). It is **NOT** yet
submitted, publicly deployed, or claimed conformant with Stage 1 live-model
criteria.

| Phase | Status | Evidence / Remaining Blocker |
|---|---|---|
| Native engine & oracle gate | **PASS (CI)** | Run `52527305983` passed `cargo fmt`, `cargo test --workspace --locked`, `cargo clippy -- -D warnings`, release build, Python unittest suite, dual deterministic replay & `cmp`, and `check_real_artifact.mjs` on real CI output. |
| Phase 1 — Evidence trust verification | **PARTIAL / BLOCKED** | Archive `18147975982` (`2280` B, `sha256:832a942207f83d33d509007c6cce0c35f60b785fb628bba46510248c9f9ec881`) exists on GitHub Actions. Download requires GitHub auth (`401` unauthenticated) and no `GITHUB_TOKEN`/`gh` CLI is available locally, so the extracted `verified-replay.json` digest (`b14d02f412a115a162e080bc00db546a0fa3cc1daeadf7d41c0240b4fd1f02f4` reported by user/CI) could **not** be independently re-hashed inside this environment and remains unpinned in source (`TRUSTED_ARTIFACT_SHA256 = null`). Reproducible bundler `public-agent/build_release.py` independently hashes and pins the digest in release output once supplied. |
| Phase 2 — Genuine live model execution | **BLOCKED** | Zero LLM API keys are set in environment and no loopback model server (`127.0.0.1:11434` / `127.0.0.1:1234`) is running. Mocked loopback E2E tests are **explicitly labeled** `TEST_MOCK_NOT_LIVE_MODEL` and are **not** counted as live inference. |
| Phase 3 — Interoperability & peer execution | **PASS (local static)** | `check_mvp02_conformance.mjs`: `20 PASS, 0 FAIL, 5 UNTESTED`. `executePeerNetwork` completed with untrusted instruction framing, caller router enforcement, empty peer action catalog, cross-origin redirect rejection, and deny-by-default `sly_data`. External official conformance runner was **not** executed without permission. |
| Phase 4 — Browser E2E tests | **PASS (headless Chrome)** | `public-agent/tests/browser_e2e.mjs` passed against real Chrome (CDP) on desktop (`1280x800`) and mobile (`390x844`): absent evidence, tampered evidence, structural-only unverified badge, W4/W5 diff, W7 provenance-only diff, entity U/C span highlighting, invalid watermark rejection, mock-router delegation trace, zero storage persistence, key redaction, and closed peer-policy blocking. Fixed real-browser `fetch` illegal-invocation bug caught by Chrome E2E! |
| Phase 5 — Static release package & docs | **PASS** | `public-agent/build_release.py` produced byte-identical repeat builds (`RELEASE_MANIFEST.json`, `1891` B, `18` static files, excludes tests/dev server/bundler). Release guide, conformance matrix, and 2-minute storyboard added. Not deployed publicly or merged to `main`. |

## Measured Local Test Results (this session)

| Command | Result |
|---|---|
| `node --test public-agent/tests/manifest_and_network.test.mjs public-agent/tests/evidence_and_actions.test.mjs public-agent/tests/orchestrator_and_privacy.test.mjs` | **15/15 PASS** (`154.10 ms`) |
| `python -m unittest discover -s public-agent/tests -p "test_*.py" -v` | **4/4 PASS** (`0.264 s`) |
| `node public-agent/tests/check_mvp02_conformance.mjs` | **20 PASS, 0 FAIL, 5 UNTESTED** |
| `node public-agent/tests/browser_e2e.mjs` | **PASS** (real headless Chrome; mock loopback router, NOT live model) |
| `python public-agent/build_release.py --out dist/public-agent` (dual build diff) | **PASS** (`18` files, byte-identical `RELEASE_MANIFEST.json`) |

## Bug Caught & Fixed by Real Chrome E2E

- Calling `this.#fetchImpl(...)` or default `fetchImpl(...)` when equal to `globalThis.fetch` throws `TypeError: Failed to execute 'fetch' on 'Window': Illegal invocation` in browsers (even though it passes in Node.js). Fixed in `public-agent/runtime/llm.js`, `public-agent/runtime/evidence.js`, and `public-agent/runtime/orchestrator.js`.

## Remaining Blockers Before Final Submission

1. Download and extract artifact `18147975982` from CI run `52527305983`, independently confirm SHA-256 `b14d02f412a115a162e080bc00db546a0fa3cc1daeadf7d41c0240b4fd1f02f4`, and build the release bundle with `--replay-json ... --expected-sha256 ... --pin-digest`.
2. Run a genuine live BYOK multi-agent model invocation (e.g., OpenRouter free-tier, Gemini AI Studio, Groq, or local Ollama) and verify `inferra_guide` → `freshness_agent` / `evidence_agent` → `website_*` read actions end-to-end.
3. Obtain authorization to deploy `dist/public-agent/` to a free static HTTPS host with CORS headers from `_headers`, then run the official Stage 1 conformance check against the live HTTPS URL.
4. Record the 2-minute entrant-narrated demo video and capture final screenshots.
