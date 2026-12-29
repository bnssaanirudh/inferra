# Third-Party Notices & Specification Attribution

## Worldwide Agentic Web MVP Profile 0.2

This isolated `public-agent/` static package is an independent JavaScript
implementation designed to interoperate with the **Worldwide Agentic Web MVP
Profile 0.2** specification published by Cognizant AI Lab:

- Repository: https://github.com/cognizant-ai-labs/agentic-web
- Pinned specification commit: `e4a8727d5c6807233b8976f28494bbdac7bc1c6e`
- Specification document: `docs/worldwide_agentic_web_mvp_spec.md`
- Upstream license: Apache License, Version 2.0 (see upstream `LICENSE`)

No upstream `nsdeploy` or `agentic-web` runtime JavaScript code is vendored or
copied into this package. All modules under `public-agent/` were authored
independently for INFERRA using standard Web APIs (ES modules, Fetch, Web
Crypto SHA-256, HTML `<dialog>`) with zero npm dependencies.

## Synthetic Data Boundary

All query evidence inspected by this package is strictly scoped to
`synthetic_fixture_only` generated from INFERRA's checked-in repository
fixtures (`fixtures/manual_mutations.jsonl`, `fixtures/manual_queries.json`,
`fixtures/manual_expected.json`) by `tools/hackathon_export.py` after native
CLI replay and independent SQL oracle verification.
