# Qualified release evidence closure — 29 December 2026

Source: successful GitHub Actions run [52534423551](https://github.com/bnssaanirudh/inferra/actions/runs/52534423551), commit `2ca71a4095b29afdd16bb1cae964a002b77f2796`, artifact `18150835587`.

Downloaded via the authenticated GitHub connector. Local SHA-256 independently
matched GitHub's archive metadata and the CI-reported extracted digest:

- ZIP: `078bd96b296d9a17c1a28643b97d867e5353cb1cdd6110472e73e908b1949041`
- Extracted JSON (20,300 bytes): `b14d02f412a115a162e080bc00db546a0fa3cc1daeadf7d41c0240b4fd1f02f4`

The real-artifact checker returned `digest_verified`, `origin_verified=true`
and `ALL_REAL_ARTIFACT_CHECKS_PASSED`. All 20 Node tests and 6 packaging
tests passed locally (including same-size tampering rejection and prevention
of qualification bypass). A local qualified bundle was generated with evidence
and a pinned digest; raw development source is deliberately unpinned.

The release and manually authorized Pages workflows now require a qualified
build. CI uploads the static bundle only after native replay, oracle checks
and exact digest verification. GitHub Pages headers and official conformance
must be checked on a real authorized HTTPS deployment.

This supersedes the artifact-download/pinning blocker in the earlier frozen
readiness report. No real LLM run, public site, official interoperability pass,
main merge or submission is claimed. Full Rust validation for this change is
delegated to CI because the local executor has no Cargo toolchain. A local browser smoke test could not launch: the Chromium executable behind the installed wrapper is missing. The previous mock browser qualification is not a new browser result.

## Public release follow-up

The owner authorized integration and a free public synthetic-only deployment.
The official upstream checker at `c1083748806d7c1d84fea06e85142630c39f73cb`
passed in **local scripted-only** mode in CI run
[52553410083](https://github.com/bnssaanirudh/inferra/actions/runs/52553410083)
(artifact `18157943288`). The default model is now OpenRouter's free-model
router, requiring a visitor-supplied key and subject to its free-tier limits.
No real model result is claimed.

The release was published via Sites because GitHub's Pages settings were
unreachable from the available browser. Public URL:
https://inferra-freshness-agent.badampudi-agasthya20.chatgpt.site/ .
The static bundle was built from commit `d7d9a7bcb1bd3ee9d19f8f7417b7c946d5489fdf`;
the packaged artifact matched the reviewed digest and passed built-bundle checks.
Official public scripted conformance and live-key qualification remain separate.


The static deployment's official public checker initially failed M2/N2:
the host did not honor `_headers`. Version 2 of the same public Site uses
the qualified read-only Worker serving unchanged assets, with explicit
CORS on manifest, network and links. Local Worker checks verified all file
digests, CORS, and rejection of unsupported paths/methods. The public checker
must still be rerun on the updated deployment. Per owner instruction, genuine
model inference remains pending; no keys or paid services will be obtained.
