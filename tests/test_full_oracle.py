"""Coverage must derive from input queries/events rather than whatever the engine emits."""
import copy
import json
import sqlite3
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import evaluate
from oracle import evaluate_query_sql_oracle


class FullOracleTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.executescript((ROOT / "migrations/0001_init.sql").read_text())
        self.queries = {
            name: {"query_id": name, "projection": "entities", "as_of": "2026-12-18",
                   "predicates": [{"field": "certification_active", "op": "eq", "value": True}]}
            for name in ("q1", "q2")
        }
        for w in range(1, 4):
            self.db.execute("INSERT INTO revisions VALUES (?, ?, ?, 1, ?, ?, '', '', 0, '', '')",
                            (w, f"d{w}", f"e{w}", w, "2026-12-18T00:00:00Z"))
            self.db.execute("""INSERT INTO revision_facts
                (revision_id,document_id,entity_id,accepted_watermark,attribute,status,value_type,value_bool,span_start,span_end)
                VALUES (?,?,?,?,'certification_active','known','boolean',1,0,1)""",
                (w, f"d{w}", f"e{w}", w))

    def event(self, w):
        answers = []
        for qid, q in self.queries.items():
            a = evaluate_query_sql_oracle(self.db, q, w)
            answers.append({"query_id": qid, **a, "requested_watermark": w})
        return {"watermark": w, "deduplicated": False, "query_answers": answers,
                "query_summaries": [{**a, "confirmed_hash": evaluate.hash_list(a["confirmed_entities"]),
                                     "unresolved_hash": evaluate.hash_list(a["unresolved_entities"])}
                                    for a in answers]}

    def test_all_events_all_queries_checked(self):
        expected = actual = 0
        for w in range(1, 4):
            result = evaluate.check_oracle_event(self.db, self.queries, self.event(w), True)
            expected += result["expected"]
            actual += result["actual"]
            self.assertEqual(result["mismatches"], [])
        self.assertEqual((expected, actual), (6, 6))

    def test_missing_or_duplicate_summary_cannot_pass(self):
        ev = self.event(1)
        ev["query_summaries"].pop()
        result = evaluate.check_oracle_event(self.db, self.queries, ev, True)
        self.assertEqual(result["expected"], 2)
        self.assertEqual(result["actual"], 1)
        self.assertTrue(result["mismatches"])
        ev["query_summaries"].append(copy.deepcopy(ev["query_summaries"][0]))
        with self.assertRaises(ValueError):
            evaluate.check_oracle_event(self.db, self.queries, ev, True)

    def test_corrupted_digest_fails(self):
        ev = self.event(2)
        ev["query_summaries"][0]["provenance_hash"] = "0" * 64
        result = evaluate.check_oracle_event(self.db, self.queries, ev, True)
        self.assertEqual(result["actual"], 2)
        self.assertEqual(len(result["mismatches"]), 1)
        self.assertIn("provenance_hash", str(result["mismatches"][0]))

    def test_retry_receipt_is_original_but_answer_snapshot_is_current(self):
        ledger = evaluate.ReplayLedger(0)
        m = {"idempotency_key": "m1", "document_id": "d", "version": 1, "entity_id": None}
        n = {**m, "idempotency_key": "m2", "version": 2}
        ledger.observe(m, {**m, "watermark": 1, "receipt_watermark": 1, "deduplicated": False})
        ledger.observe(n, {**n, "watermark": 2, "receipt_watermark": 2, "deduplicated": False})
        with self.assertRaises(ValueError):
            ledger.observe(m, {**m, "watermark": 1, "receipt_watermark": 1, "deduplicated": True})
        ledger.observe(m, {**m, "watermark": 2, "receipt_watermark": 1, "deduplicated": True})
        self.assertEqual((ledger.accepted, ledger.retries, ledger.watermark), (2, 1, 2))


if __name__ == "__main__":
    unittest.main()
