"""Verify the independent baseline uses oracle truth, not engine predictions."""
import sqlite3
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from baselines import BaselineRunner


class BaselineTests(unittest.TestCase):
    def test_unseen_insertion_stales_citation_and_periodic_views(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript((ROOT / "migrations/0001_init.sql").read_text())
        for w, eid in [(1, "A"), (2, "B"), (3, "C")]:
            db.execute("INSERT INTO revisions VALUES (?, ?, ?, 1, ?, ?, '', '', 0, '', '')",
                       (w, "doc-" + eid, eid, w, "2026-12-18T00:00:00Z"))
            db.execute("""INSERT INTO revision_facts
                (revision_id,document_id,entity_id,accepted_watermark,attribute,status,value_type,value_bool,span_start,span_end)
                VALUES (?,?,?,?,'certification_active','known','boolean',1,0,1)""",
                (w, "doc-" + eid, eid, w))
        q = {"query_id": "q", "projection": "entities", "as_of": "2026-12-18",
             "predicates": [{"field": "certification_active", "op": "eq", "value": True}]}
        runner = BaselineRunner(db, {"q": q}, 2)
        runner.observe(3, "doc-C")
        stats = runner.summary()
        self.assertEqual(stats["full_refresh"]["result_misses"], 0)
        self.assertEqual(stats["full_refresh"]["refreshes"], 1)
        self.assertEqual(stats["periodic_1"]["result_misses"], 0)
        self.assertEqual(stats["periodic_10"]["result_misses"], 1)
        self.assertEqual(stats["periodic_100"]["result_misses"], 1)
        self.assertEqual(stats["citation_only"]["result_misses"], 1)
        self.assertEqual(stats["citation_only"]["refreshes"], 0)
        self.assertEqual(stats["citation_only"]["stale_views"], 1)
