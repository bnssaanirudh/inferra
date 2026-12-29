"""Acquire SEC submissions metadata without declaring successive filings to be revisions."""
import json
import re
from urllib.parse import quote

from .manifest import Manifest


def acquire_issuer(manifest: Manifest, fetch, cik: str, limit: int) -> None:
    if not re.fullmatch(r"[0-9]{1,10}", cik) or not 1 <= limit <= 1000:
        raise ValueError("invalid CIK or filing limit")
    padded = cik.zfill(10)
    payload, retrieved = fetch(f"https://data.sec.gov/submissions/CIK{padded}.json")
    recent = payload["filings"]["recent"]
    fields = ("accessionNumber", "acceptanceDateTime", "form", "reportDate", "filingDate", "primaryDocument")
    if len({len(recent[field]) for field in fields}) != 1:
        raise ValueError("SEC submissions arrays have inconsistent lengths")
    selected = list(zip(*(recent[f] for f in fields), strict=True))[:limit]
    for values in reversed(selected):
        metadata = dict(zip(fields, values, strict=True))
        accession = metadata["accessionNumber"]
        if not isinstance(accession, str) or not re.fullmatch(r"[0-9]{10}-[0-9]{2}-[0-9]{6}", accession):
            manifest.error("edgar", padded, "invalid accession identity")
            continue
        url = (f"https://www.sec.gov/Archives/edgar/data/{int(cik)}/"
               f"{accession.replace('-', '')}/{quote(metadata['primaryDocument'], safe='')}")
        record = {"source_family": "edgar", "stable_document_id": f"sec:{padded}:{accession}",
                  "external_revision_id": accession, "previous_revision_id": None,
                  "source_timestamp_utc": metadata["acceptanceDateTime"], "retrieved_at_utc": retrieved,
                  "source_url": url, "license_status": "public_filing_metadata_rights_review_required",
                  "metadata": {**metadata, "cik": padded, "accession": accession}}
        try:
            # Preserve only structured metadata, not third-party filing text or unverified facts.
            manifest.add(record, json.dumps(record["metadata"], sort_keys=True))
        except ValueError as exc:
            manifest.error("edgar", accession, str(exc))
