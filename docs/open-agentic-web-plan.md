# INFERRA — Freshness & Answer Integrity Agent

Decision date: 2026-12-29. Target: Open Agentic Web Challenge, 11 January
2027, 21:30 IST. Recheck the official submission rules before submission.

## Baseline and scope

Build on `feature/v1.0-native-typed` at
`617d75d45003884b865bbdbff67e2f23dff45f28`, not the older v0.2 main.
The existing native typed engine, immutable revisions, watch refresh, evidence
hashes, and independent SQL oracle are the technical foundation. Existing
qualification is documented in `docs/release-qualification-plan.md`.
No hardware, paid infrastructure, fabricated results, private operator data,
or production security claims. Keep main untouched until review.

The challenge: ordinary citation monitoring misses newly qualifying records
when all previously cited documents remain unchanged. Make that failure
visible, then use the existing exact query engine's verified evidence to
explain the repaired answer. This is a demonstration of the checked-in
synthetic scenario, not a live procurement feed or real supplier decision.

## Milestones

| Target | Deliverable | Acceptance gate |
|---|---|---|
| Dec 29 | Native evidence exporter and CI | Actual CLI replays all 10 mutations; all 30 query/watermark comparisons agree with independent oracle; expected snapshots pass; W4/W5 prior evidence unchanged and C added; repeat export byte-identical. |
| Dec 30–31 | Public agent contract + genuine browser orchestration | Manifest + resolved data-only network validate against the pinned spec; front agent delegates to specialized evidence and freshness agents in browser; typed read-only actions use generated evidence; actual trace, not scripted imitation. |
| Jan 1–3 | Demonstration UX | Clear before/after, slider or scenario timeline, citation/version/span evidence, unresolved entity, provenance-only and irrelevant changes; visible synthetic label; mobile and accessibility checks. |
| Jan 4–6 | Conformance/security qualification | Official conformance checks as applicable; browser end-to-end test incl. real model run, consent, schema, timeout, private-context deny-by-default, invalid input, CORS/HTTPS and peer loading requirements. |
| Jan 7–8 | Release candidate | Reproducible build, documentation, licenses, no secret or private data, reviewed static deployment plan; obtain permission before public release. |
| Jan 9–10 | Submission package | Working authorized public URL, screenshot, short entrant-narrated demo per rules, exact repository/manifest URLs and evidence statements. |
| Jan 11 | Final submission | Recheck deployment and challenge gate; submit before deadline, with buffer. |

## First slice (this branch)

`python tools/hackathon_export.py --binary target/release/inferra --output dist/verified-replay.json`
after `cargo build --release --locked --bin inferra`. Only fixed repository
fixtures are accepted; no operator database input or dynamic backend. The export
contains revisions, evidence, hashes, unresolved reasons and a computed W4/W5
comparison. It is generated, not checked in as an invented native result.
CI uploads it only after tests, actual replay, and deterministic comparison.
Local Python unit checks are not a substitute for this CI gate.

## Next Antigravity implementation slice

Work on `hackathon/open-agentic-web`. Read the exporter and CI first; wait for
the native gate to pass. Pin the official challenge's MVP Profile 0.2:
https://github.com/cognizant-ai-labs/agentic-web/blob/e4a8727d5c6807233b8976f28494bbdac7bc1c6e/docs/worldwide_agentic_web_mvp_spec.md
and compare against current official validation tooling
(https://github.com/cognizant-ai-labs/agentic-web).
Preserve any upstream runtime license/notice and pin its version.

Create an isolated static web package, not a proxy to the private service.
Publish `agent-manifest.json` and a resolved compatible JSON network with a
front agent and specialized freshness/evidence agents. Implement genuine
browser execution using the official runtime or a compatible implementation;
follow the full pinned spec including peer metadata, consent, private context,
execution bounds and pluggable inference. A graph pictured on a page without
working execution is not conformance. Use only a user-selected inference
router and session-only credentials if BYOK is enabled; do not persist or
forward keys to peers, logs, analytics or our API. A deterministic no-key
fixture walkthrough is useful but must be labeled separately from model mode.
Test a real multi-agent model invocation before claiming runtime conformance.

Expose read-only, schema-validated site actions for fixture snapshots, evidence
and comparisons. No arbitrary file, URL, SQL, mutation, shell, or admin
endpoint. The model can explain facts but must not be the source of truth.
Run browser tests for valid and invalid requests, unknown watermark, canceled
consent, timeout and privacy boundaries. Verify the evidence artifact's
synthetic scope and hashes; reject absent or malformed artifacts. Provide a
one-command dev launch, package/build tests and an exact acceptance report.
No public deployment, merge to main, or submission until authorized.

## Demo narrative

At W4 A and B qualify; U is unresolved. At W5 new qualifying C is inserted
without changing A/B's prior citation evidence. Citation-only monitoring
would retain A/B, whereas the native engine detects A/B/C. At W6 a memo
changes no typed answer; W7 changes evidence without membership; W8
disqualifies C; W9 tombstones C; W10 restores C. Show the engine's actual
export, not imagined model results.

## Honest validation boundaries

Native ANNs at broader scale, real source qualification gaps, production
authentication, and full browser interoperability are separate from the
synthetic demo. Do not use prior benchmarks as new hackathon performance
measurements. Nothing here requires physical hardware.
