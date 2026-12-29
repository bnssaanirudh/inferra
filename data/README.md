# Inferra real-source acquisition candidate

This stage is **lexical only**. No text or filing value is certified as a known typed fact.

## Bounded sample
Run from the repository root, with a valid project contact address in the User-Agent:
```bash
PYTHONPATH=tools python3 -m data.acquire --out data/raw/sample \
  --user-agent "Inferra research (YOUR_VALID_CONTACT_EMAIL)" \
  --wiki-title "SQLite" --wiki-title "Information retrieval" \
  --cik 320193 --cik 789019 --limit 3
PYTHONPATH=tools python3 -m data.replay_real --manifest-root data/raw/sample \
  --out data/raw/replay --allow-anchors \
  --binary target/release/inferra --db data/raw/sample.db
```
The explicit anchor flag permits a bounded history to start with a revision whose parent was not downloaded; it does not permit later gaps or fabricate deletions. Re-run the same acquisition root to reuse cached responses and preserve original retrieval times. Use a new root to intentionally acquire a fresh snapshot; review histories before combining them. Replays emit immutable document identities, ascending accepted local versions, distinct acquisition/source clocks, checksums, and an auditable skip list. When a binary is supplied, the replay tool checks actual first/second watermarks in a fresh database.

The SEC adapter captures **filing metadata only** from recent submissions. Accessions are distinct documents, including 10-K/A; it does not infer amendment linkage or treat different filing periods as revised versions. Companyfacts candidate extraction is separate:
```bash
PYTHONPATH=tools python3 -m data.extract_edgar --input data/raw/companyfacts.json --out data/raw/facts.jsonl
```
Obtain the raw companyfacts JSON under SEC fair-access requirements. Extraction preserves taxonomy, concept, unit, period, accession, filing and frame context and exact decimal values. Every candidate is unvalidated, conflicting, or unknown. No typed supplier facts are produced; manual validation and the versioned generic schema are future gates.

## Integrity and rights
- Raw responses, content, and outputs are local and ignored by Git; no real-source content is included in the test fixtures.
- Only one writer may operate an acquisition root at a time. Caches are frozen by URL and checked by payload hash. Identical source revision identity is idempotent; divergent content/metadata raises an error.
- Wikipedia wikitext requires attribution and applicable share-alike review before redistribution. Keep the oldid and history links; do not claim all filing text is freely redistributable. SEC metadata is not a blanket permission to redistribute third-party material.
- MediaWiki documentation: https://www.mediawiki.org/wiki/API:Revisions
- SEC APIs: https://www.sec.gov/search-filings/edgar-application-programming-interfaces
- SEC access guidelines: https://www.sec.gov/search-filings/edgar-search-assistance/accessing-edgar-data

The fixtures prove adapter behavior, not actual acquisition coverage. Live sample acquisition, 1,000 actual documents, 100 real revision events, manually adjudicated labels, full filing download and generic-schema integration remain unverified.

## Live-source qualification

```bash
PYTHONPATH=tools python3 -m data.qualify --workspace data/raw/live-qualification \
  --evidence data/raw/live-evidence --binary target/release/inferra
```

The default profiles acquire up to 12 revisions per each of ten Wikipedia
pages with a public project URL as User-Agent contact. Optionally set
`INFERRA_SEC_CONTACT` in your private environment or GitHub Actions secret
for five SEC issuers; the address is used only for the SEC User-Agent.
The report separately counts distinct acquired documents, verified parent
links, actual content changes, and replay skips and idempotency. It does
not claim that SEC accessions are revisions. It never uploads raw content,
response caches or the contact address; outputs are small metadata-only
evidence. Live failures are explicitly reported and the sample gate requires
all ten wiki pages, at least 100 acquired parent links, and actual successful
idempotent replay. This is not the 1,000-document or adjudicated-label gate.

After the initial sample succeeds, the expansion command accepts
`--target-documents 1000`. It preserves the ten history cohorts and uses
bounded alphabetical nonredirect-page batches with fixed start titles for
the remainder. Existing history identities are skipped rather than
connecting an unrelated latest revision. Acquisition and replay document
counts are both reported, and the gate requires the replayed target.
This is a convenience sampling strategy, not statistically representative;
only the history cohorts supply parent-linked revision events.
