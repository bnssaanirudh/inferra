import math
import sys
import unittest
from pathlib import Path

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"tools"))
from retrieval.metrics import evaluate_rankings


class RetrievalMetricsTests(unittest.TestCase):
    def test_missing_query_penalized_and_graded_ndcg(self):
        result=evaluate_rankings({"q1":{"d1":2,"d2":1},"q2":{"d3":1}},
                                 {"q1":["d2","d1"]})
        ideal=2+1/math.log2(3)
        observed=1+2/math.log2(3)
        self.assertAlmostEqual(result["ndcg@10"],(observed/ideal)/2)
        self.assertEqual(result["recall@10"],0.5)
        self.assertEqual(result["mrr@10"],0.5)
        self.assertEqual(result["queries_expected"],2)
        self.assertEqual(result["queries_without_rankings"],1)

    def test_duplicate_documents_and_extra_queries_rejected(self):
        for run in ({"q":["d","d"]},{"other":["d"]}):
            with self.assertRaises(ValueError):
                evaluate_rankings({"q":{"d":1}},run)
