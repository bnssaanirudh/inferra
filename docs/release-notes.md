# INFERRA Hackathon Release Notes (`hackathon/open-agentic-web`)

## Release Candidate Summary

Adds the isolated, zero-dependency **MVP Profile 0.2 static browser agent package** (`public-agent/`), strict trust/privacy hardening, interactive demonstration UX, automated adversarial & headless Chrome E2E verification, manual-only static Pages deployment workflow, and submission documentation — without altering the native Rust engine, existing dashboard, or `main`.

## Fixes Resolved During Final Audit

- **P0 — Linux CI failure on `029eafe` (run `52531089976`):** `findPython()` in `external_consumer_interop.mjs` and `browser_e2e.mjs` had `"C:\\Python313\\python.exe"` unconditionally in the probe list; on POSIX `path.isAbsolute()` returns `false`, causing `spawn ENOENT`. Fixed by gating Windows paths behind `process.platform === "win32"` and probing with `spawnSync(p, ["--version"])`.
- **P1 — Trace mode honesty:** `app.js` now labels loopback router runs `loopback_router` instead of `external_byok_model`.
- **P1 — Concurrency & cancellation:** Added `isChatRunning` re-entrancy guard and an `AbortController`-backed **Cancel** button to the chat form.
- **P1 — Malformed LLM responses & prompt injection:** `orchestrator.js` validates non-object model returns and malformed tool-call shapes; `evidence_agent` explicitly treats all retrieved document `content` as untrusted data.
- **P2 — Guided 90-second judging flow:** Added an accessible 6-step **Guided 90-Second Judge Walkthrough** synced to the real timeline and entity inspector.
- **P2 — Prior bug caught by real Chrome E2E:** Fixed `Failed to execute 'fetch' on 'Window': Illegal invocation` in `llm.js`, `evidence.js`, and `orchestrator.js`.

## Deployment & Rollback

- **Workflow:** `.github/workflows/deploy-pages.yml` is strictly **manual-only** (`workflow_dispatch`, requiring `confirm_publish: "PUBLISH"`). No automatic public deployment occurs.
- **Rollback:** Re-run `workflow_dispatch` on the previous known-good commit SHA (or restore the previous deployment in Cloudflare Pages / Netlify dashboard). The static package holds zero server-side state or database migrations.
