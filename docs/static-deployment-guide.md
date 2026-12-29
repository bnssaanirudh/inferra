# Static HTTPS Deployment Guide (`public-agent/`)

Do **not** deploy publicly without explicit project authorization.

## 1. Obtain & Independently Verify the CI Artifact

Download `verified-synthetic-replay` (artifact `18147975982`) from CI run
`52527305983`:
https://github.com/bnssaanirudh/inferra/actions/runs/52527305983

Extract `verified-replay.json` and independently verify its SHA-256:

```powershell
Get-FileHash -Algorithm SHA256 path\to\verified-replay.json | Select-Object -ExpandProperty Hash
```

Confirm it matches the CI-reported digest:
`b14d02f412a115a162e080bc00db546a0fa3cc1daeadf7d41c0240b4fd1f02f4`.

## 2. Build the Reproducible Static Release Bundle

```bash
python public-agent/build_release.py \
  --out dist/public-agent \
  --replay-json path/to/verified-replay.json \
  --expected-sha256 b14d02f412a115a162e080bc00db546a0fa3cc1daeadf7d41c0240b4fd1f02f4 \
  --pin-digest
```

This command:

1. Independently hashes the extracted file and aborts on mismatch or missing file.
2. Runs `public-agent/tests/check_real_artifact.mjs` against it with `--trusted-sha256`.
3. Copies only static runtime assets (excludes `tests/`, `dev_server.py`, `build_release.py`, `package.json`).
4. Pins `TRUSTED_ARTIFACT_SHA256` inside the **built** `dist/public-agent/runtime/evidence.js` copy only.
5. Writes `dist/public-agent/data/verified-replay.json` and a deterministic `RELEASE_MANIFEST.json`.

## 3. Free Static HTTPS Hosting Options

- **Cloudflare Pages** (recommended for `_headers` support): upload `dist/public-agent/`. `_headers` automatically applies CORS (`Access-Control-Allow-Origin: *` on manifest, network JSON, `links.json`), CSP, `nosniff`, and `no-referrer`.
- **Netlify:** deploy `dist/public-agent/`; `_headers` is honored natively.
- **GitHub Pages:** serve from an authorized branch/artifact (note GitHub Pages does not read `_headers`; verify CORS response headers on `agent-manifest.json`, `inferra_freshness.network.json`, and `links.json` via `curl -I`).

## 4. Post-Deployment Verification (after authorization)

1. Confirm `GET /agent-manifest.json`, `GET /inferra_freshness.network.json`, and `GET /links.json` return `200`, valid JSON, HTTPS, and `Access-Control-Allow-Origin: *`.
2. Confirm the page badge displays **`Evidence: DIGEST-VERIFIED`** (not `STRUCTURAL ONLY` or `ABSENT`).
3. Confirm a real BYOK multi-agent model query delegates `inferra_guide` → `freshness_agent` / `evidence_agent` → read-only `website_*` actions without persisting credentials.
4. Run the official Open Agentic Web Stage 1 conformance check against the live HTTPS URL.
