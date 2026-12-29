"""SEC facts with different context metadata must not silently merge."""
import decimal
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from data.extract_edgar import extract_candidates


class EdgarExtractionTests(unittest.TestCase):
    def test_same_value_different_unit_period_accession_remain_distinct(self):
        base = {"accn": "0000000123-26-000001", "end": "2025-12-31",
                "filed": "2026-01-01", "form": "10-K", "val": decimal.Decimal("123.45")}
        payload = {"cik": 123, "facts": {"us-gaap": {"Revenue": {"units": {
            "USD": [base, {**base, "end": "2025-09-30"},
                    {**base, "accn": "0000000123-26-000002", "form": "10-K/A"}],
            "EUR": [base],
        }}}}}
        rows = extract_candidates(payload)
        self.assertEqual(len(rows), 4)
        self.assertEqual(len({r["context_id"] for r in rows}), 4)
        self.assertTrue(all(r["status"] == "unvalidated" for r in rows))
        self.assertEqual({r["value_decimal"] for r in rows}, {"123.45"})

    def test_conflicting_values_same_context_marked_unknown(self):
        base = {"accn": "0000000123-26-000001", "end": "2025-12-31",
                "filed": "2026-01-01", "form": "10-K", "val": 10}
        payload = {"cik": 123, "facts": {"us-gaap": {"Assets": {"units": {
            "USD": [base, {**base, "val": 20}, {**base, "val": None}],
        }}}}}
        rows = extract_candidates(payload)
        self.assertEqual(len(rows), 3)
        self.assertEqual([r["status"] for r in rows], ["conflict", "conflict", "unknown"])
        self.assertTrue(all(r["json_pointer"].startswith("/facts/") for r in rows))
