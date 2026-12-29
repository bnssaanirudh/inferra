"""Fixture-based source acquisition tests; no live network in tests."""
import json
import sys
import tempfile
import unittest
import urllib.error
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from data.manifest import Manifest
from data.wikimedia import acquire_page
from data.edgar import acquire_issuer
from data.acquire import JsonFetcher


class FakeResponse:
    def __init__(self, result):
        self.result = result

    def __enter__(self):
        return self

    def __exit__(self, *args):
        pass

    def read(self, size):
        return json.dumps(self.result).encode()[:size]


class SourceAdapterTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.manifest = Manifest(Path(self.tmp.name))

    def test_wiki_continuation_and_missing_content(self):
        responses = iter([
            {"continue": {"rvcontinue": "next", "continue": "||"},
             "query": {"pages": [{"pageid": 7, "title": "Page", "revisions": [
                 {"revid": 12, "parentid": 11, "timestamp": "2026-01-02T00:00:00Z",
                  "slots": {"main": {"content": "second"}}}]}]}},
            {"query": {"pages": [{"pageid": 7, "title": "Page", "revisions": [
                {"revid": 11, "parentid": 10, "timestamp": "2026-01-01T00:00:00Z",
                 "slots": {"main": {"content": "first"}}},
                {"revid": 10, "parentid": 9, "timestamp": "2025-12-31T00:00:00Z",
                 "slots": {"main": {"texthidden": True}}}]}]}},
        ])
        seen = []
        def get(url):
            seen.append(url)
            return next(responses), "2026-12-20T00:00:00Z"
        acquire_page(self.manifest, get, "Page", 3)
        records = self.manifest.records()
        self.assertEqual([(r["external_revision_id"], r["previous_revision_id"]) for r in records],
                         [("11", "10"), ("12", "11")])
        self.assertIn("rvcontinue=next", seen[1])
        self.assertEqual(len(self.manifest.errors()), 1)

    def test_duplicate_identity_and_tampered_content(self):
        metadata = dict(source_family="wikimedia", stable_document_id="wiki:7",
                        external_revision_id="12", previous_revision_id="11",
                        source_timestamp_utc="2026-01-02T00:00:00Z",
                        retrieved_at_utc="2026-12-20T00:00:00Z",
                        source_url="https://en.wikipedia.org/?oldid=12", license_status="attribution_required")
        self.assertTrue(self.manifest.add(metadata, "second"))
        self.assertFalse(self.manifest.add(metadata, "second"))
        self.assertEqual(len(self.manifest.records()), 1)
        with self.assertRaises(ValueError):
            self.manifest.add(metadata, "different")
        record = self.manifest.records()[0]
        (Path(self.tmp.name) / record["content_path"]).write_text("tampered")
        with self.assertRaises(ValueError):
            self.manifest.content(record)

    def test_sec_successive_filings_are_not_amendment_revisions(self):
        payload = {"cik": "123", "filings": {"recent": {
            "accessionNumber": ["0000000123-26-000002", "0000000123-26-000001"],
            "acceptanceDateTime": ["2026-02-01T12:00:00.000Z", "2026-01-01T12:00:00.000Z"],
            "form": ["10-K/A", "10-K"], "reportDate": ["2025-12-31", "2025-12-31"],
            "filingDate": ["2026-02-01", "2026-01-01"], "primaryDocument": ["amend.htm", "orig.htm"]}}}
        acquire_issuer(self.manifest, lambda url: (payload, "2026-12-20T00:00:00Z"), "123", 2)
        records = self.manifest.records()
        self.assertEqual(len(records), 2)
        self.assertNotEqual(records[0]["stable_document_id"], records[1]["stable_document_id"])
        self.assertTrue(all(r["previous_revision_id"] is None for r in records))
        self.assertEqual(records[1]["metadata"]["form"], "10-K/A")

    def test_429_retries_then_cache_avoids_network(self):
        attempts = []
        def open_(req, timeout):
            attempts.append(req.full_url)
            if len(attempts) == 1:
                raise urllib.error.HTTPError(req.full_url, 429, "limited", {"Retry-After": "0"}, None)
            return FakeResponse({"ok": True})
        fetch = JsonFetcher(Path(self.tmp.name) / "cache", "Inferra test contact@example.invalid",
                            opener=open_, sleep=lambda _: None, min_interval=0)
        first = fetch("https://data.sec.gov/submissions/CIK0000000123.json")
        second = fetch("https://data.sec.gov/submissions/CIK0000000123.json")
        self.assertEqual(first, second)
        self.assertEqual(first[0], {"ok": True})
        self.assertEqual(len(attempts), 2)
