"""Acquire bounded English Wikipedia revision histories with attribution links."""
from urllib.parse import urlencode

from .manifest import Manifest

API = "https://en.wikipedia.org/w/api.php"


def acquire_page(manifest: Manifest, fetch, title: str, limit: int) -> None:
    if not 1 <= limit <= 1000:
        raise ValueError("revision limit must be 1..1000")
    params = {"action": "query", "prop": "revisions", "titles": title, "rvprop": "ids|timestamp|content",
              "rvslots": "main", "rvdir": "older", "format": "json", "formatversion": 2,
              "maxlag": 5}
    found = []
    seen_continuations = set()
    remaining = limit
    continuation = {}
    while remaining:
        response, retrieved = fetch(API + "?" + urlencode({**params, **continuation, "rvlimit": min(remaining, 50)}))
        pages = response.get("query", {}).get("pages", [])
        if len(pages) != 1 or "pageid" not in pages[0]:
            manifest.error("wikimedia", title, "missing or ambiguous page")
            break
        page = pages[0]
        revisions = page.get("revisions", [])[:remaining]
        for revision in revisions:
            rid = str(revision.get("revid", "missing"))
            content = revision.get("slots", {}).get("main", {}).get("content")
            if not isinstance(content, str) or "revid" not in revision or "timestamp" not in revision:
                manifest.error("wikimedia", rid, "revision content/identity unavailable")
                continue
            metadata = {"source_family": "wikimedia", "stable_document_id": f"wiki:{page['pageid']}",
                        "external_revision_id": rid, "previous_revision_id": str(revision["parentid"])
                        if revision.get("parentid") else None, "source_timestamp_utc": revision["timestamp"],
                        "retrieved_at_utc": retrieved, "source_url": f"https://en.wikipedia.org/?oldid={rid}",
                        "license_status": "cc_by_sa_attribution_required",
                        "metadata": {"page_id": page["pageid"], "title": page["title"],
                                     "history_url": f"https://en.wikipedia.org/w/index.php?curid={page['pageid']}&action=history"}}
            found.append((metadata, content))
        remaining -= len(revisions)
        continuation = response.get("continue", {})
        token = str(sorted(continuation.items()))
        if not continuation or not revisions:
            break
        if token in seen_continuations:
            manifest.error("wikimedia", title, "repeated continuation")
            break
        seen_continuations.add(token)
    for metadata, content in reversed(found):
        manifest.add(metadata, content)
