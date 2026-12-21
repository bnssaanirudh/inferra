import hashlib
from pathlib import Path
import struct
import sys
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parent.parent/'tools'))
from retrieval.native_worker import LocalClient, drain
from retrieval.vector import ModelSpec

SPEC=ModelSpec('fixture/model','a'*40,2,'manual','l2')

class FakeClient:
    def __init__(self, corrupt=False):
        self.corrupt=corrupt
        self.jobs=[dict(revision_id=i,document_id=f'd{i}',version=1,watermark=i,
                        content_hash=hashlib.sha256(f'text{i}'.encode()).hexdigest()) for i in range(1,4)]
        self.writes=[]
    def __call__(self,path,body):
        if path=='/vectors/models': return {'fingerprint':'a'*64,'created':True}
        if path=='/vectors/pending': return self.jobs[:body['limit']]
        if path=='/vectors/job-content':
            job=next(j for j in self.jobs if j['revision_id']==body['revision_id'])
            return {'job':job,'content':'tampered' if self.corrupt else f'text{job["revision_id"]}'}
        if path=='/vectors/embedding':
            self.writes.append(body)
            self.jobs=[j for j in self.jobs if j['document_id']!=body['document_id']]
            return {'embedding_watermark':len(self.writes),'vector_hash':hashlib.sha256(struct.pack('<2f',*body['vector'])).hexdigest(),'deduplicated':False}
        raise AssertionError(path)

class WorkerTest(unittest.TestCase):
    def test_bounded_processing_and_resume(self):
        client=FakeClient()
        encoder=lambda texts:[[1.0,0.0] for _ in texts]
        a=drain(client,encoder,SPEC,batch_size=2,max_jobs=2)
        self.assertEqual(a['processed'],2)
        self.assertFalse(a['queue_empty'])
        b=drain(client,encoder,SPEC,batch_size=2,max_jobs=5)
        self.assertEqual(b['processed'],1)
        self.assertTrue(b['queue_empty'])
    def test_tampered_source_never_uploaded(self):
        client=FakeClient(corrupt=True)
        with self.assertRaises(ValueError):drain(client,lambda _: [[1.0,0.0]],SPEC,batch_size=1,max_jobs=1)
        self.assertEqual(client.writes,[])
    def test_invalid_vector_rejected_before_upload(self):
        client=FakeClient()
        with self.assertRaises(ValueError):drain(client,lambda _: [[2.0,0.0]],SPEC,batch_size=1,max_jobs=1)
        self.assertEqual(client.writes,[])
    def test_non_loopback_rejected(self):
        for url in ('https://example.com','http://localhost.example.com:123','http://user@127.0.0.1:8080','http://127.0.0.1:8080/path'):
            with self.assertRaises(ValueError):LocalClient(url)
