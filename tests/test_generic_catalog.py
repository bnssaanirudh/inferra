import hashlib
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from generic.catalog import GenericCatalog


class GenericCatalogTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root = Path(self.temp.name)
        self.source = root / "source.db"
        with sqlite3.connect(self.source) as conn:
            conn.executescript((ROOT / "migrations/0001_init.sql").read_text())
            for w, doc, version, body, dead in [(1, "A", 1, "€ Revenue 123.450", 0),
                                                (2, "B", 1, "Revenue 150", 0),
                                                (3, "A", 2, "Revenue 90", 0),
                                                (4, "B", 2, "", 1)]:
                conn.execute("""INSERT INTO revisions
                    (document_id,version,accepted_watermark,source_timestamp,content,content_hash,tombstone,extractor_version,request_fingerprint)
                    VALUES (?,?,?,'2026-01-01T00:00:00Z',?,?,?,'fixture','fixture')""",
                    (doc, version, w, body, hashlib.sha256(body.encode()).hexdigest(), dead))
            conn.execute("UPDATE metadata SET value='4' WHERE key='current_watermark'")
        self.catalog = GenericCatalog(self.source, root / "catalog.db")
        self.addCleanup(self.catalog.close)
        self.fields = {"revenue": {"type": "decimal", "unit": "EUR"},
                       "market": {"type": "string"}, "filing_date": {"type": "date"}}
        self.catalog.register_schema("filing", 1, self.fields)

    def annotate(self, doc, version, value, start, end, **kwargs):
        return self.catalog.annotate("filing", 1, doc, version, [
            {"field": "revenue", "status": "known", "value": value, "unit": "EUR",
             "span": [start, end], **kwargs}
        ], reviewer="reviewer-1")

    def query(self, w, a, value="100", as_of="2026-01-01"):
        return self.catalog.query("filing", 1, watermark=w, annotation_watermark=a, as_of=as_of,
                                  predicates=[{"field": "revenue", "op": "gte", "value": value, "unit": "EUR"}])

    def test_exact_decimal_history_and_annotation_clock(self):
        a = self.annotate("A", 1, "123.450", 12, 19)
        b = self.annotate("B", 1, "150", 8, 11)
        c = self.annotate("A", 2, "90", 8, 10)
        self.assertEqual((a, b, c), (1, 2, 3))
        before = self.query(2, a)
        self.assertEqual(before["confirmed"], ["A"])
        self.assertEqual(before["unresolved"], ["B"])
        at_two = self.query(2, b)
        self.assertEqual(at_two["confirmed"], ["A", "B"])
        self.assertEqual(at_two["confirmed_count"], 2)
        self.assertEqual(at_two["evidence"][0]["quote"], "123.450")
        self.assertEqual(self.query(3, c)["confirmed"], ["B"])
        self.assertEqual(self.query(4, c)["confirmed"], [])
        self.assertEqual(self.query(2, b, "123.4500000000000000001")["confirmed"], ["B"])

    def test_revision_replacement_and_reviewer_events_are_immutable(self):
        a = self.annotate("A", 1, "123.45", 12, 19)
        repeat = self.annotate("A", 1, "123.45", 12, 19)
        self.assertEqual(a, repeat)
        correction = self.catalog.annotate("filing", 1, "A", 1,
            [{"field": "revenue", "status": "unknown", "reason": "conflicting_context"}],
            reviewer="reviewer-2")
        self.assertEqual(correction, 2)
        self.assertEqual(self.query(1, a)["confirmed"], ["A"])
        self.assertEqual(self.query(1, correction)["unresolved"], ["A"])
        self.assertEqual(self.query(3, correction)["unresolved"], ["A", "B"])

    def test_reject_invalid_unit_float_span_and_schema_mutation(self):
        with self.assertRaises(ValueError):
            self.catalog.register_schema("filing", 1, {"revenue": {"type": "integer"}})
        self.catalog.register_schema("filing", 2, {"revenue": {"type": "integer"}})
        for fact in [
            {"field": "revenue", "status": "known", "value": 123.45, "unit": "EUR", "span": [12, 19]},
            {"field": "revenue", "status": "known", "value": "123.45", "unit": "USD", "span": [12, 19]},
            {"field": "revenue", "status": "known", "value": "123.45", "unit": "EUR", "span": [1, 19]},
        ]:
            with self.assertRaises(ValueError):
                self.catalog.annotate("filing", 1, "A", 1, [fact], reviewer="reviewer-1")
        self.assertEqual(self.catalog.annotation_watermark(), 0)
        with self.assertRaises(ValueError):
            self.annotate("B", 2, "150", 0, 0)

    def test_three_valued_conjunction_and_half_open_validity(self):
        a = self.annotate("A", 1, "123.45", 12, 19, valid_from="2026-01-01", valid_to="2026-02-01")
        self.assertEqual(self.query(1, a, as_of="2026-02-01")["unresolved"], ["A"])
        outcome = self.catalog.query("filing", 1, watermark=1, annotation_watermark=a, as_of="2026-01-01",
                      predicates=[{"field": "revenue", "op": "lt", "value": "100", "unit":"EUR"},
                                  {"field": "market", "op": "eq", "value": "EU"}])
        self.assertEqual(outcome["confirmed"], [])
        self.assertEqual(outcome["unresolved"], [])
        self.assertEqual(outcome["rejected_count"], 1)

    def test_future_clocks_and_wrong_units_fail(self):
        for w,a in [(5,0),(1,1),(-1,0)]:
            with self.assertRaises(ValueError):
                self.query(w,a)
        with self.assertRaises(ValueError):
            self.catalog.query("filing",1,watermark=1,annotation_watermark=0,as_of="2026-01-01",
                predicates=[{"field":"revenue","op":"gte","value":"100","unit":"USD"}])

    def test_cli_and_reopen_preserve_schema_annotations_and_scope(self):
        import json
        import os
        import subprocess
        annotation = self.annotate("A", 1, "123.45", 12, 19)
        query = Path(self.temp.name) / "query.json"
        query.write_text(json.dumps({"schema_id":"filing","schema_version":1,
            "watermark":2,"annotation_watermark":annotation,"as_of":"2026-01-01",
            "document_ids":["A"],"predicates":[{"field":"revenue","op":"gte","value":"100","unit":"EUR"}]}))
        result = subprocess.run([sys.executable,"-m","generic.cli",
            "--source",str(self.source),"--catalog",str(Path(self.temp.name)/"catalog.db"),
            "query","--input",str(query)], capture_output=True,text=True,
            env={**os.environ,"PYTHONPATH":str(ROOT/"tools")})
        self.assertEqual(result.returncode,0,result.stderr)
        answer = json.loads(result.stdout)
        self.assertEqual(answer["document_ids"],["A"])
        self.assertEqual(answer["confirmed"],["A"])
        self.assertEqual(answer["unresolved"],[])

    def test_real_engine_catalog_integration(self):
        import os
        import subprocess
        binary = os.environ.get("INFERRA_BIN")
        if not binary:
            self.skipTest("compiled Inferra binary required")
        db = Path(self.temp.name) / "actual-engine.db"
        subprocess.run([binary, "replay", "--db", str(db), "--workload",
                        str(ROOT / "fixtures/manual_mutations.jsonl")], check=True)
        catalog = GenericCatalog(db, Path(self.temp.name) / "actual-catalog.db")
        self.addCleanup(catalog.close)
        catalog.register_schema("supplier-extra",1,{"score":{"type":"integer","unit":"points"}})
        label_clock = catalog.annotate("supplier-extra",1,"doc-A",1,
            [{"field":"score","status":"known","value":15,"unit":"points","span":[57,59]}],
            reviewer="fixture-review")
        result = catalog.query("supplier-extra",1,watermark=1,annotation_watermark=label_clock,as_of="2026-12-18",
            predicates=[{"field":"score","op":"eq","value":15,"unit":"points"}])
        self.assertEqual(result["confirmed"],["doc-A"])
        self.assertEqual(result["evidence"][0]["quote"],"15")
