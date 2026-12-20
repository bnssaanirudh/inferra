"""Exercise source -> catalog -> retrieval -> saved watch over actual HTTP."""
import hashlib
import json
import os
import subprocess
import tempfile
import threading
import unittest
import urllib.request
from pathlib import Path
import sys

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'tools'))
from service.server import Config, create_server


@unittest.skipUnless(os.environ.get('INFERRA_BIN'), 'compiled Inferra binary required')
class EngineServiceIntegration(unittest.TestCase):
    def test_replay_to_reviewed_answer(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            workload=root/'workload.jsonl'
            workload.write_text((ROOT/'fixtures/manual_mutations.jsonl').read_text().splitlines()[0]+'\n')
            source=root/'source.db'
            subprocess.run([os.environ['INFERRA_BIN'],'replay','--db',str(source),'--workload',str(workload)],check=True)
            token='fixture-token-'+'x'*48
            config=Config([dict(tenant_id='integration',token_sha256=hashlib.sha256(token.encode()).hexdigest(),
                source=str(source),catalog=str(root/'catalog.db'),vectors=str(root/'vectors.db'),watches=str(root/'watch.db'))])
            with create_server(config,0) as server:
                thread=threading.Thread(target=server.serve_forever,daemon=True)
                thread.start()
                client=urllib.request.build_opener(urllib.request.ProxyHandler({}))
                def request(path, payload=None):
                    req=urllib.request.Request(f'http://127.0.0.1:{server.server_port}'+path,
                        data=None if payload is None else json.dumps(payload).encode(),
                        headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
                    with client.open(req,timeout=5) as response:
                        return json.load(response)
                try:
                    self.assertEqual(request('/api/overview')['source_watermark'],1)
                    request('/api/schema',dict(schema_id='supplier',version=1,fields={'score':{'type':'integer','unit':'points'}}))
                    self.assertEqual(request('/api/annotate',dict(schema_id='supplier',schema_version=1,document_id='doc-A',document_version=1,
                        facts=[dict(field='score',status='known',value=15,unit='points',span=[57,59])]))['annotation_watermark'],1)
                    plan=dict(schema_id='supplier',schema_version=1,as_of='2026-12-18',predicates=[dict(field='score',op='eq',value=15,unit='points')])
                    answer=request('/api/query',dict(**plan,watermark=1,annotation_watermark=1))
                    self.assertEqual(answer['confirmed'],['doc-A'])
                    self.assertEqual(answer['evidence'][0]['quote'],'15')
                    model=request('/api/vector/model',dict(repository='test/model',revision='a'*40,dimension=2,pooling='manual',normalization='l2'))['model_fingerprint']
                    request('/api/vector/put',dict(model=model,document_id='doc-A',version=1,vector=[1,0]))
                    dense=request('/api/search/dense',dict(model=model,query_vector=[1,0],watermark=1,top_k=1))
                    self.assertEqual(dense['hits'][0]['document_id'],'doc-A')
                    request('/api/watch/register',dict(watch_id='supplier-watch',plan=plan))
                    request('/api/watch/enqueue',dict(watch_id='supplier-watch'))
                    request('/api/watch/run',{})
                    watch=request('/api/watch/status',dict(watch_id='supplier-watch'))
                    self.assertEqual(watch['answer']['confirmed'],['doc-A'])
                    self.assertEqual(watch['freshness'],'current')
                finally:
                    server.shutdown(); thread.join(3)
