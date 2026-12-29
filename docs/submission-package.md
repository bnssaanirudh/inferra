# INFERRA — Open Agentic Web Challenge Submission Package

**Project:** INFERRA — Freshness & Answer Integrity Agent  
**Owner:** Badampudi Agasthya Anirudh (VIT Vellore)  
**Repository:** https://github.com/bnssaanirudh/inferra  
**Branch:** `hackathon/open-agentic-web`  
**Target Challenge:** Open Agentic Web Challenge (deadline 2027-01-11, 21:30 IST)  
**Specification Profile:** Worldwide Agentic Web MVP Profile 0.2 (pinned commit `e4a8727d5c6807233b8976f28494bbdac7bc1c6e`)

---

## 1. Compelling Project Description

**INFERRA detects when an AI agent's previously valid answer quietly becomes incomplete — even when every document it cited before stays completely unchanged.**

Most RAG and citation-monitoring systems watch only the documents already cited in an answer. If suppliers `A` and `B` qualified at `W4` and supplier `C` newly qualifies at `W5` without touching `doc-A` or `doc-B`, citation-only monitoring reports "all citations unchanged" and keeps serving a stale `[A, B]` answer.

INFERRA combines a Rust-first versioned exact typed-query engine (two-clock ingestion watermark `W` vs. `as_of` validity, Kleene three-valued logic, immutable revisions, tombstones, independent SQL oracle) with an isolated, zero-dependency **MVP Profile 0.2 static browser agent package** (`public-agent/`). Its front agent (`inferra_guide`) genuinely delegates to specialist `freshness_agent` and `evidence_agent` sub-agents in the browser, backed solely by 6 schema-validated read-only site actions over generated replay evidence.

## 2. Problem, Solution & Technical Innovation

- **Problem:** Autonomous AI agents rely on answers whose correctness depends on *set completeness* over changing data, not just whether previously cited pages changed. Unseen insertions (`W4 → W5`) and entity restorations (`W9 → W10`) are invisible to citation-only monitors, while irrelevant memos (`W6`) and provenance-only edits (`W7`) trigger false alarms.
- **Solution:** Separate **answer membership** (`result_hash`) from **supporting lineage** (`provenance_hash`), preserve immutable document revisions and tombstones, treat missing/pending/out-of-validity facts with exact Kleene 3VL (`TRUE` / `FALSE` / `UNKNOWN`), and expose verified read-only evidence through a portable MVP Profile 0.2 multi-agent graph that runs directly in the visitor's browser.
- **Innovation:**
  - **Honest trust boundary:** Internal fixture digests and canonical hashes are labeled *self-asserted / structural consistency only* unless raw artifact bytes match an independently trusted full 64-hex SHA-256 digest. Missing Web Crypto fails closed.
  - **Zero-credential-leakage browser orchestration:** Session-only in-memory BYOK `CredentialStore` (origin-scoped, rejects userinfo/`?`/`#` in router URLs, redacts keys from traces/errors), deny-by-default `sly_data: false`, closed `peer_policy`, interactive consent gate, and untrusted peer instruction framing.
  - **No hidden backend or fabricated claims:** The static web bundle never proxies to private services, never ships embedded keys, and cleanly separates its no-key deterministic walkthrough from live BYOK LLM mode.

## 3. Technical Architecture

### A. End-to-End Evidence & Browser Agent Architecture

```mermaid
flowchart LR
  subgraph Native["Native CI Gate (Rust + SQLite + Python Oracle)"]
    FIX["fixtures/manual_*.json*"] --> CLI["inferra replay (release bin)"]
    CLI --> DB["Immutable revisions & revision_facts"]
    DB --> ORACLE["tools/oracle.py (30/30 comparisons)"]
    DB --> EXP["tools/hackathon_export.py"]
    EXP --> ART["verified-replay.json (dual-replay cmp)"]
  end

  subgraph Browser["Isolated Static Package (public-agent/)"]
    VER["runtime/evidence.js (Web Crypto SHA-256)"]
    ART -. "raw bytes + trusted SHA-256" .-> VER
    ACT["site-actions.js (6 read-only schema actions)"]
    VER --> ACT
    GUIDE["inferra_guide (front agent)"]
    FRESH["freshness_agent"]
    EVID["evidence_agent"]
    GUIDE --> FRESH
    GUIDE --> EVID
    GUIDE --> ACT
    FRESH --> ACT
    EVID --> ACT
    UI["Dashboard & Trace UI (index.html + app.js)"]
    ACT --> UI
    GUIDE --> UI
  end

  subgraph Inference["Pluggable Inference (BYOK, memory-only)"]
    ROUTER["User-selected HTTPS OpenAI-compatible router"]
  end

  GUIDE <-->|"Authorization only to router origin"| ROUTER
  FRESH <--> ROUTER
  EVID <--> ROUTER
```

### B. Cross-Origin Peer Composition Trust Boundary (MVP §3.2)

```mermaid
sequenceDiagram
  participant Caller as Caller Site (Browser Runtime)
  participant Gate as ConsentGate & peer_policy
  participant Peer as Peer Origin (public-agent/)
  participant Router as Caller's Active Router

  Caller->>Gate: Request load https://peer/inferra_freshness
  Gate-->>Caller: Closed policy or Decline -> ABORT (0 requests)
  Gate-->>Caller: Explicitly Allowed Origin
  Caller->>Peer: GET /agent-manifest.json (credentials: omit, NO API key)
  Peer-->>Caller: 200 JSON (Access-Control-Allow-Origin: *)
  Caller->>Peer: GET /inferra_freshness.network.json (credentials: omit, NO API key)
  Peer-->>Caller: 200 resolved data-only JSON
  Caller->>Caller: Validate schema & wrap instructions as UNTRUSTED
  Caller->>Router: Execute peer locally using caller router, limits & sly_data=false
  Router-->>Caller: Bounded answer (zero caller site actions exposed to peer)
```

## 4. Dashboard Screenshots

> **Screenshot provenance:** Captured automatically via `CAPTURE_SCREENSHOTS=1 node public-agent/tests/browser_e2e.mjs` in headless Chrome (`deviceScaleFactor: 2`). Shows a **test-only** structurally valid replay artifact (`Evidence: STRUCTURAL ONLY (ORIGIN UNVERIFIED)`) and a clearly labeled mock loopback router (`[TEST_MOCK_NOT_LIVE_MODEL]`) — **not** a live third-party LLM run or public HTTPS deployment.

### Desktop (`1280×800` @ 2×)
![INFERRA Desktop Dashboard](screenshots/dashboard-desktop.png)

### Mobile (`390×844` @ 2×)
![INFERRA Mobile Dashboard](screenshots/dashboard-mobile.png)

## 5. Two-Minute Entrant-Narrated Demo Script

See [docs/demo-storyboard.md](demo-storyboard.md) for the beat-by-beat table:
- **0:00–0:15:** Problem — citation monitoring misses unseen qualifying records; synthetic disclaimer.
- **0:15–0:30:** Artifact trust boundary — raw SHA-256 verification vs. self-asserted internal hashes.
- **0:30–0:55:** Core demo (`W4 → W5`) — `doc-A`/`doc-B` untouched, `C` added (`prior_evidence_unchanged: true`).
- **0:55–1:15:** Lifecycle (`W6` irrelevant memo, `W7` provenance-only `doc-A@v2`, `W8` disqualified, `W9` tombstoned, `W10` restored) + unresolved `U` (`explicit_unknown`) with `<mark>` byte-span highlighting.
- **1:15–1:45:** Live BYOK multi-agent run (`inferra_guide` → `freshness_agent` / `evidence_agent` → read-only `website_*` actions) with live node states & trace. *(Must use a real authorized model when recording final video.)*
- **1:45–2:00:** Peer policy fail-closed denial, memory-only credential boundary, and `agent-manifest.json`.

## 6. Judge Walkthrough (Exact Reproducible Steps)

```bash
# 1. Clone and check out branch
git clone https://github.com/bnssaanirudh/inferra.git
cd inferra
git checkout hackathon/open-agentic-web

# 2. Run all public-agent unit, release-bundler, conformance, interop & Chrome E2E tests
node --test public-agent/tests/manifest_and_network.test.mjs \
            public-agent/tests/evidence_and_actions.test.mjs \
            public-agent/tests/orchestrator_and_privacy.test.mjs
python -m unittest discover -s public-agent/tests -p "test_*.py" -v
node public-agent/tests/check_mvp02_conformance.mjs
node public-agent/tests/external_consumer_interop.mjs
node public-agent/tests/browser_e2e.mjs

# 3. Run Python fixture gate unit tests (and full suite if INFERRA_BIN is built)
python -m unittest discover -s tests -p "test_hackathon_export.py" -v

# 4. Build reproducible static release bundle (with optional downloaded CI artifact)
python public-agent/build_release.py --out dist/public-agent

# 5. Launch local read-only demo server
python public-agent/dev_server.py --port 8080
# Open http://127.0.0.1:8080/
```

## 7. Official Conformance Checklist Summary

Full matrix in [docs/conformance-matrix.md](conformance-matrix.md):
- **Local static self-check (`check_mvp02_conformance.mjs`):** `20 PASS, 0 FAIL, 5 UNTESTED`
- **Verified locally:** `M1–M5`, `L1`, `N1–N8`, `N10–N12`, `F1`, `P4`, `P6` (`N9`, `P5` `INFO`).
- **Pending live HTTPS + real model run:** `S1`, `S2`, `P1`, `P2`, `P3` (and external `conformance/check_site.mjs` run).

## 8. Verified Benchmark & Test Summary

Only measured repository/CI outputs are reported below:

- **Latest verified CI run (`52529826615`, commit `9a15203`):** `completed` / **`success`**
  - `cargo fmt --all -- --check`: PASS
  - `cargo test --workspace --locked`: PASS (31 Rust tests)
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS
  - `cargo build --release --locked --bin inferra`: PASS
  - `INFERRA_BIN=... python -m unittest discover -s tests -v`: PASS (80 Python tests)
  - Dual deterministic replay & `cmp`: PASS (30 native oracle comparisons)
  - `public-agent/` syntax, Node tests (15/15), `test_build_release.py` (4/4), `check_mvp02_conformance.mjs`, `check_real_artifact.mjs` on real CI output: PASS
- **Local suite (this session):**
  - Node unit & boundary tests: **15/15 PASS** (`181.17 ms`)
  - Python release-bundler tests: **4/4 PASS** (`0.141 s`)
  - Python `test_hackathon_export.py`: **3/3 PASS** (`0.000 s`)
  - Independent two-origin HTTP consumer interop (`external_consumer_interop.mjs`): **PASS** (`peer_requests=4`, zero auth header leaked, untrusted framing verified, execution limit enforced)
  - Headless Chrome E2E (`browser_e2e.mjs`): **PASS** (desktop `1280×800`, mobile `390×844`, zero console/page errors, zero broken internal links, live agent-graph states, 6 differentiation rows, mock loopback router)
- **Prior native engine benchmark (README.md, `v0.2.0` measured on WSL2, NOT re-run as a new hackathon benchmark):**
  - `v02-default-seed2026-selective`: `0 / 10,999` oracle mismatches vs. citation-only baseline `51,089 / 96,400` membership misses (`21,959` unseen inserts).

## 9. Dependencies, Licenses & Security Boundaries

- **Runtime dependencies in `public-agent/`:** **Zero** npm packages, **zero** external CDNs, **zero** build tools, **zero** analytics/trackers. Uses only native browser ES modules, Fetch, Web Crypto (`crypto.subtle`), and HTML `<dialog>`.
- **Upstream attribution:** References `cognizant-ai-labs/agentic-web` MVP Profile 0.2 (Apache-2.0) as specification only; no upstream `nsdeploy` runtime code copied. See [public-agent/NOTICE.md](../public-agent/NOTICE.md).
- **Security boundaries:**
  - Read-only actions only (6 strict JSON Schema actions with `additionalProperties: false`).
  - No arbitrary file, URL, SQL, shell, mutation, or admin tools.
  - Strict CSP (`script-src 'self'`, `object-src 'none'`, `base-uri 'none'`, `form-action 'none'`).
  - Router URL rejects embedded userinfo, any `?`, any `#`, whitespace/control chars, and non-loopback `http:`.
  - Session-only memory credentials; safe `globalThis.fetch` binding; `credentials: "omit"` on public/peer fetches.

## 10. Known Limitations, Future Roadmap & Remaining Blockers

**Remaining submission blockers:**
1. **Pin real extracted CI artifact digest:** Independently download artifact `18147975982` (run `52527305983`), verify SHA-256 `b14d02f412a115a162e080bc00db546a0fa3cc1daeadf7d41c0240b4fd1f02f4`, and run `build_release.py --replay-json ... --expected-sha256 ... --pin-digest`.
2. **Execute live BYOK multi-agent model run:** No authorized API key or local Ollama server was available in this environment; live model evidence must be recorded before claiming runtime conformance.
3. **Authorized public HTTPS deployment & official conformance check:** Deploy `dist/public-agent/` per [docs/static-deployment-guide.md](static-deployment-guide.md) once authorized, then run official Stage 1 validation.
4. **Final video & submission:** Record 2-minute entrant-narrated demo video and submit before `2027-01-11 21:30 IST`.

**Known limitations & roadmap:**
- Demo is scoped strictly to the checked-in synthetic 10-mutation procurement fixture, not live feeds or real supplier decisions.
- Production authentication, multi-tenant isolation, durable native ANN at larger scale, and cross-site authenticated write actions are outside this static demo's scope.
