# Static HTTPS Deployment Guide (`public-agent/`)

Do **not** deploy publicly without explicit project authorization.

## 1. Obtain & Independently Verify the CI Artifact

The reviewed reference is artifact `18150835587` from
[CI run 52534423551](https://github.com/bnssaanirudh/inferra/actions/runs/52534423551)
at commit `2ca71a4`. Both downloaded ZIP and extracted JSON were independently
hashed, with exact matches to GitHub's artifact metadata and CI logs. See
[`public-agent/reviewed-evidence.json`](../public-agent/reviewed-evidence.json).
Future builds must reproduce those exact 20,300 bytes, not trust a digest
computed only from their own output.

## 2. Build the Reproducible Static Release Bundle

```bash
python public-agent/build_release.py --qualified --out dist/public-agent --replay-json path/to/verified-replay.json
```

This mode rejects missing or changed bytes, runs the real-artifact checker
against the independently reviewed digest, pins that digest in the built
runtime and includes the replay. It disallows operator digest overrides
and skipping verification. CI regenerates the native replay, compares two
runs byte for byte and uploads `qualified-public-agent` for preview or
authorized static deployment. The manual Pages workflow regenerates the
replay and invokes the same qualified build before upload; the old unused
optional digest parameter has been removed.

## 3. Free Static HTTPS Hosting Options

- **Cloudflare Pages** (recommended for `_headers` support): upload `dist/public-agent/`. `_headers` automatically applies CORS (`Access-Control-Allow-Origin: *` on manifest, network JSON, `links.json`), CSP, `nosniff`, and `no-referrer`.
- **Netlify:** deploy `dist/public-agent/`; `_headers` is honored natively.
- **GitHub Pages:** serve from an authorized branch/artifact (note GitHub Pages does not read `_headers`; verify CORS response headers on `agent-manifest.json`, `inferra_freshness.network.json`, and `links.json` via `curl -I`).

## 4. Post-Deployment Verification (after authorization)

1. Confirm `GET /agent-manifest.json`, `GET /inferra_freshness.network.json`, and `GET /links.json` return `200`, valid JSON, HTTPS, and `Access-Control-Allow-Origin: *`.
2. Confirm the page badge displays **`Evidence: DIGEST-VERIFIED`** (not `STRUCTURAL ONLY` or `ABSENT`).
3. Confirm a real BYOK multi-agent model query delegates `inferra_guide` → `freshness_agent` / `evidence_agent` → read-only `website_*` actions without persisting credentials.
4. Run the official Open Agentic Web Stage 1 conformance check against the live HTTPS URL.


## 5. Fallback for hosts that ignore static headers

If a hosting platform ignores `_headers`, generate a read-only Worker from the
same qualified static package:

```bash
python public-agent/build_worker.py --bundle dist/public-agent --output dist-worker/index.mjs
node public-agent/tests/check_worker.mjs dist-worker/index.mjs
```

The module serves the exact packaged asset bytes with explicit CORS on the
three public agent discovery artifacts, MIME, privacy and CSP headers. It has
no inference backend, credentials, writes, or external requests. The public
Sites deployment uses this fallback at
https://inferra-freshness-agent.badampudi-agasthya20.chatgpt.site/ .
