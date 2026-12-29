from pathlib import Path
import sys
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'))
from retrieval.native_beir import verify_response

class NativeOracleTest(unittest.TestCase):
    def test_correct_response_and_material_rank_failure(self):
        ids=['a','b'];hashes={'a':'ha','b':'hb'}
        response=dict(watermark=2,embedding_watermark=2,model='m',total_live_documents=2,
                      indexed_documents=2,missing_count=0,hits=[
                          dict(document_id='beir-a',version=1,content_hash='ha',score=.9),
                          dict(document_id='beir-b',version=1,content_hash='hb',score=.1)])
        self.assertEqual(verify_response(response,ids,hashes,[.9,.1],2,2,'m',2),(['a','b'],True))
        response['hits'].reverse()
        with self.assertRaises(ValueError):verify_response(response,ids,hashes,[.9,.1],2,2,'m',2)
