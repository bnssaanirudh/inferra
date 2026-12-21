import sys
from pathlib import Path
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'))
from watch.scale_qualification import expected, plan_for, verify

class WatchScaleTest(unittest.TestCase):
    def test_distinct_plans_and_oracle(self):
        plans=[plan_for(i) for i in range(1000)]
        self.assertEqual(len({str(x) for x in plans}),1000)
        self.assertEqual(expected({'a':3,'b':None,'c':99},2,5),(['a'],['b']))
        self.assertEqual(expected({'z':3,'a':4},2,5),(['a','z'],[]))
    def test_mismatch_rejected(self):
        with self.assertRaises(ValueError):
            verify({'freshness':'current','qualification':'resolved_against_reviewed_annotations',
                    'answer':{'watermark':5,'annotation_watermark':4,'confirmed':[],'unresolved':[]}},
                   5,4,{'a':3},2,5)
