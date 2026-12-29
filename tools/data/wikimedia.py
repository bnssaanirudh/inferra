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


def acquire_snapshot_pages(manifest,fetch,start_title,target,*,max_requests=12):
    """Bounded alphabetical, nonredirect namespace-zero latest-revision sample.

    This is a convenience sample, not an unbiased population sample. Existing
    histories are never extended with potentially noncontiguous latest rows.
    """
    if not 1<=target<=1000 or not 1<=max_requests<=100:
        raise ValueError('invalid snapshot acquisition budget')
    seen={r['stable_document_id'] for r in manifest.records() if r['source_family']=='wikimedia'}
    params={'action':'query','generator':'allpages','gapfrom':start_title,'gapnamespace':0,
            'gapfilterredir':'nonredirects','gaplimit':20,'prop':'revisions',
            'rvprop':'ids|timestamp|content','rvslots':'main','format':'json','formatversion':2,'maxlag':5}
    continuation={}; tokens=set(); acquired=0
    for _ in range(max_requests):
        response,retrieved=fetch(API+'?'+urlencode({**params,**continuation}))
        pages=response.get('query',{}).get('pages',[])
        if not isinstance(pages,list):
            raise ValueError('unexpected generator response')
        for page in pages:
            if acquired>=target: return acquired
            if type(page.get('pageid')) is not int or not isinstance(page.get('title'),str):
                manifest.error('wikimedia',start_title,'missing generated page identity')
                continue
            doc=f"wiki:{page['pageid']}"
            if doc in seen: continue
            revisions=page.get('revisions',[])
            revision=revisions[0] if len(revisions)==1 else {}
            content=revision.get('slots',{}).get('main',{}).get('content')
            if (not isinstance(content,str) or len(content.encode('utf-8'))>512*1024 or
                'revid' not in revision or 'timestamp' not in revision):
                manifest.error('wikimedia',doc,'missing or oversized latest content')
                continue
            rid=str(revision['revid'])
            metadata={'source_family':'wikimedia','stable_document_id':doc,'external_revision_id':rid,
                'previous_revision_id':str(revision['parentid']) if revision.get('parentid') else None,
                'source_timestamp_utc':revision['timestamp'],'retrieved_at_utc':retrieved,
                'source_url':f'https://en.wikipedia.org/?oldid={rid}',
                'license_status':'cc_by_sa_attribution_required','metadata':{'page_id':page['pageid'],
                'title':page['title'],'history_url':f"https://en.wikipedia.org/w/index.php?curid={page['pageid']}&action=history"}}
            manifest.add(metadata,content)
            seen.add(doc); acquired+=1
        continuation=response.get('continue',{})
        key=str(sorted(continuation.items()))
        if not continuation or not pages or acquired>=target: break
        if key in tokens:
            manifest.error('wikimedia',start_title,'repeated generator continuation')
            break
        tokens.add(key)
    return acquired
