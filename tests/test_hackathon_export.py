"""Unit-gate checks; actual Rust replay is separately required by CI."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from hackathon_export import demonstrate_unseen_insertion, indexed_events


class HackathonExportGateTest(unittest.TestCase):
    def setUp(self):
        self.events = [
            {"watermark": w, "query_answers": [{"query_id": "q"}]}
            for w in range(1, 11)
        ]

    def test_requires_every_watermark(self):
        self.assertEqual(len(indexed_events(self.events, {"q"})), 10)
        with self.assertRaises(ValueError):
            indexed_events(self.events[:-1], {"q"})

    def test_rejects_duplicate_and_missing_queries(self):
        self.events[0]["query_answers"].append({"query_id": "q"})
        with self.assertRaises(ValueError):
            indexed_events(self.events, {"q", "other"})

    def test_rejects_changed_prior_evidence(self):
        key = "eligible-suppliers"
        a, b, c = ({"document_id": f"doc-{x}", "version": 1} for x in "ABC")
        before = {"confirmed_entities": ["A", "B"], "evidence": [a, b]}
        after = {"confirmed_entities": ["A", "B", "C"],
                 "evidence": [a, b, c], "unresolved_entities": ["U"]}
        indexed = {4: {key: before}, 5: {key: after}}
        self.assertEqual(demonstrate_unseen_insertion(indexed)["added"], ["C"])
        after["evidence"] = [dict(a, version=2), b, c]
        with self.assertRaises(ValueError):
            demonstrate_unseen_insertion(indexed)


if __name__ == "__main__":
    unittest.main()
