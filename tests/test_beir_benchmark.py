import json
import sys
import tempfile
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'))
from retrieval.beir_bench import load_beir, dense_rank, ann_recall, make_mutation

class BenchmarkTests(unittest.TestCase):
    def make_data(self,root):
        (root/'qrels').mkdir()
        (root/'corpus.jsonl').write_text('{"_id":"10","title":"Title","text":"text"}\n{"_id":"20","text":"other"}\n')
        (root/'queries.jsonl').write_text('{"_id":"q","text":"query"}\n{"_id":"train","text":"not evaluated"}\n')
        (root/'qrels/test.tsv').write_text('query-id\tcorpus-id\tscore\nq\t10\t1\n')

    def test_official_split_excludes_other_queries_and_rejects_unknown_judgment(self):
        with tempfile.TemporaryDirectory() as work:
            root=Path(work); self.make_data(root)
            documents,queries,qrels,hashes=load_beir(root)
            self.assertEqual(documents,{'10':'Title\ntext','20':'other'})
            self.assertEqual(queries,{'q':'query'})
            self.assertEqual(qrels,{'q':{'10':1}})
            self.assertEqual(len(hashes),3)
            (root/'qrels/test.tsv').write_text('query-id\tcorpus-id\tscore\nq\tmissing\t1\n')
            with self.assertRaises(ValueError):
                load_beir(root)

    def test_ranking_ties_and_ann_recall(self):
        import numpy as np
        ids=['b','a','c']
        docs=np.array([[1.,0.],[1.,0.],[0.,1.]])
        self.assertEqual(dense_rank(ids,docs,np.array([1.,0.]),2),['a','b'])
        self.assertEqual(ann_recall({'q':['a','b']},{'q':['b','c']},2),0.5)

    def test_mutation_is_lexical_only_and_idempotent(self):
        first=make_mutation('10','text')
        self.assertEqual(first,make_mutation('10','text'))
        self.assertEqual(first['document_id'],'beir-10')
        self.assertEqual(first['facts'],[])
        self.assertIsNone(first['entity_id'])
        self.assertNotEqual(first['idempotency_key'],make_mutation('10','changed')['idempotency_key'])
