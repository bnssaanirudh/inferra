import sys
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'))
from watch.risk_benchmark import grouped_split, fit_risk, select_threshold, evaluate_policy, label_pair, score

class RiskTests(unittest.TestCase):
    def test_groups_never_cross_splits_and_are_deterministic(self):
        ids=[f'wiki:{i}' for i in range(10)]
        split=grouped_split(ids)
        self.assertEqual(split,grouped_split(list(reversed(ids))))
        self.assertEqual([len(split[k]) for k in ('train','dev','test')],[6,2,2])
        self.assertEqual(len(set.union(*(set(v) for v in split.values()))),10)

    def test_label_at_risk_of_unseen_insertion(self):
        row=label_pair('wiki:1',1,'old','new','placeholder','placeholder added','added')
        self.assertFalse(row['old_member'])
        self.assertTrue(row['changed'])
        self.assertTrue(row['feature'][1])
        result=evaluate_policy([row],lambda r:r['old_member'])
        self.assertEqual(result['missed_changes'],1)
        self.assertEqual(result['change_recall'],0.0)

    def test_development_tuning_fails_conservative_on_no_positives(self):
        pos=dict(feature=(True,True,1,False),changed=True)
        neg=dict(feature=(False,False,0,False),changed=False)
        model=fit_risk([pos,neg,neg])
        self.assertGreater(score(model,pos),score(model,neg))
        self.assertEqual(score(model,dict(feature=(False,True,3,False))),1.0)
        self.assertEqual(select_threshold(model,[neg]),0.0)
        threshold=select_threshold(model,[pos,neg])
        result=evaluate_policy([pos,neg],lambda r:score(model,r)>=threshold)
        self.assertEqual(result['missed_changes'],0)
        self.assertEqual(result['refreshes'],1)
