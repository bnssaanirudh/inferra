"""CLI for bounded, resumable source acquisition; never commits raw data."""
from __future__ import annotations

import argparse
import datetime as dt
import json
import time
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import urlsplit

from .manifest import Manifest, sha256
from .wikimedia import acquire_page
from .edgar import acquire_issuer


class JsonFetcher:
    def __init__(self, cache: Path, user_agent: str, *, opener=urllib.request.urlopen,
                 sleep=time.sleep, min_interval=0.5, retries=3, max_bytes=20 * 1024 * 1024, timeout=30):
        if not user_agent.strip() or ("@" not in user_agent and "https://" not in user_agent):
            raise ValueError("descriptive User-Agent with contact email or project URL required")
        self.cache = cache
        cache.mkdir(parents=True, exist_ok=True)
        self.user_agent, self.opener, self.sleep = user_agent, opener, sleep
        self.min_interval, self.retries, self.max_bytes = min_interval, retries, max_bytes
        self.timeout = timeout
        self.last_request = float("-inf")

    def __call__(self, url):
        u = urlsplit(url)
        if u.scheme != "https" or u.netloc not in {"en.wikipedia.org", "data.sec.gov"}:
            raise ValueError("unsupported acquisition host")
        if u.netloc == "data.sec.gov" and "@" not in self.user_agent:
            raise ValueError("SEC acquisition requires a contact email")
        path = self.cache / (sha256(url.encode()) + ".json")
        if path.exists():
            cached = json.loads(path.read_text())
            encoded = json.dumps(cached["payload"], sort_keys=True, separators=(",", ":")).encode()
            if cached["sha256"] != sha256(encoded):
                raise ValueError("cached response digest mismatch")
            return cached["payload"], cached["retrieved_at_utc"]
        for attempt in range(self.retries + 1):
            self.sleep(max(0.0, self.min_interval - (time.monotonic() - self.last_request)))
            self.last_request = time.monotonic()
            req = urllib.request.Request(url, headers={"User-Agent": self.user_agent, "Accept": "application/json"})
            try:
                with self.opener(req, timeout=self.timeout) as response:
                    raw = response.read(self.max_bytes + 1)
                if len(raw) > self.max_bytes:
                    raise ValueError("response exceeds configured size cap")
                payload = json.loads(raw)
                if payload.get("error", {}).get("code") == "maxlag":
                    if attempt == self.retries:
                        raise ValueError("MediaWiki lag retry bound reached")
                    self.sleep(min(60, 2 ** attempt))
                    continue
                stamp = dt.datetime.now(dt.timezone.utc).isoformat().replace("+00:00", "Z")
                encoded = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode()
                tmp = path.with_suffix(".tmp")
                tmp.write_text(json.dumps({"payload": payload, "retrieved_at_utc": stamp, "sha256": sha256(encoded)}))
                tmp.replace(path)
                return payload, stamp
            except urllib.error.HTTPError as exc:
                if exc.code not in (429, 500, 502, 503, 504) or attempt == self.retries:
                    raise
                delay = exc.headers.get("Retry-After", "") if exc.headers else ""
                # Long or date-based rate limits are explicit failures rather than under-waiting.
                if delay and (not delay.isdecimal() or int(delay) > 120):
                    raise
                self.sleep(max(2 ** attempt, int(delay) if delay else 0))
            except urllib.error.URLError:
                if attempt == self.retries:
                    raise
                self.sleep(2 ** attempt)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--user-agent", required=True)
    p.add_argument("--wiki-title", action="append", default=[])
    p.add_argument("--cik", action="append", default=[])
    p.add_argument("--limit", type=int, default=2)
    args = p.parse_args()
    if not args.wiki_title and not args.cik:
        p.error("provide at least one --wiki-title or --cik")
    manifest = Manifest(args.out)
    fetch = JsonFetcher(args.out / "cache", args.user_agent)
    failed = 0
    for family, values, adapter in (("wikimedia", args.wiki_title, acquire_page),
                                    ("edgar", args.cik, acquire_issuer)):
        for value in values:
            try:
                adapter(manifest, fetch, value, args.limit)
            except (ValueError, KeyError, OSError) as exc:
                manifest.error(family, value, str(exc))
                failed += 1
    print(json.dumps({"records": len(manifest.records()), "errors": len(manifest.errors()),
                      "failed_sources": failed}))
    return int(failed > 0)


if __name__ == "__main__":
    raise SystemExit(main())
