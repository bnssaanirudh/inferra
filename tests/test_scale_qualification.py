import sys
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'))
from scale_qualification import mutation, expected_hits, verify_search, percentile

class ScaleQualificationTests(unittest.TestCase):
    def test_deterministic_identifiers_and_exact_oracle(self):
        self.assertEqual(mutation(12),mutation(12))
        self.assertEqual(mutation(12)['document_id'],'scale-000012')
        self.assertEqual(expected_hits('anchor000012',1000),['scale-000012'])
        self.assertEqual(expected_hits('bucket012',1000),[f'scale-{i:06d}' for i in range(12,1000,100)])
        self.assertEqual(expected_hits('anchor999999',1000),[])
        self.assertEqual(mutation(12,2,tombstone=True)['content'],'')
        self.assertNotEqual(mutation(12,2)['idempotency_key'],mutation(12)['idempotency_key'])

    def test_null_and_wrong_revision_fail_closed(self):
        expected=['scale-000012']
        result=dict(watermark=1000,total_live_documents=1000,hits=[dict(document_id=expected[0],version=1)])
        verify_search(result,1000,1000,expected)
        result['hits'][0]['version']=2
        with self.assertRaises(ValueError):
            verify_search(result,1000,1000,expected)
        self.assertEqual(percentile([1,2,3,4],95),4)
