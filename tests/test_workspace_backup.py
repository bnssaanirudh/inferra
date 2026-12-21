import hashlib
import json
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path
from contextlib import ExitStack
ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'tools'))
from generic.catalog import GenericCatalog
from retrieval.vector import ModelSpec,VectorCatalog
from watch.registry import WatchRegistry
from service.server import Config
from service.backup import backup,restore

class RecoveryTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(); self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        source=self.root/'source.db'
        with sqlite3.connect(source) as con:
            con.executescript((ROOT/'migrations/0001_init.sql').read_text())
            con.execute("INSERT INTO documents VALUES ('a',NULL,1,1,0)")
            con.execute("UPDATE metadata SET value='1' WHERE key='current_watermark'")
            con.execute("""INSERT INTO revisions(document_id,version,accepted_watermark,source_timestamp,
            content,content_hash,tombstone,extractor_version,request_fingerprint)
            VALUES ('a',1,1,'2026-01-01T00:00:00Z','15',?,0,'fixture','fixture')""",
            (hashlib.sha256(b'15').hexdigest(),))
        self.original=Config([dict(tenant_id='example',token_sha256=hashlib.sha256(b'original-token').hexdigest(),
            source=str(source),catalog=str(self.root/'catalog.db'),vectors=str(self.root/'vectors.db'),watches=str(self.root/'watches.db'))]).tenants[0]
        with ExitStack() as stack:
            c=GenericCatalog(source,self.original['catalog']); stack.callback(c.close)
            c.register_schema('finance',1,{'score':{'type':'integer'}})
            c.annotate('finance',1,'a',1,[dict(field='score',status='known',value=15,span=[0,2])],reviewer='reviewer')
            v=VectorCatalog(source,self.original['vectors']); stack.callback(v.close)
            self.model=v.register_model(ModelSpec('fixture/model','a'*40,2,'manual','l2'))
            v.put(self.model,'a',1,[1,0])
            w=WatchRegistry(c,self.original['watches']); stack.callback(w.close)
            w.register('w',dict(schema_id='finance',schema_version=1,as_of='2026-01-01',predicates=[dict(field='score',op='eq',value=15)]))
            w.enqueue('w'); w.run_one()
            self.answer=w.status('w')['answer']
            # queue a second job at the new annotation clock; simulate a crashed worker with a leased job
            c.annotate('finance',1,'a',1,[dict(field='score',status='known',value=15,span=[0,2])],reviewer='another')
            w.enqueue('w'); self.lease=w.claim()
            self.assertIsNotNone(self.lease)

    def test_relocated_restore_keeps_answers_and_recovers_leases(self):
        snapshot=self.root/'snapshot'; backup(self.original,snapshot)
        output=self.root/'restored'
        token=restore(snapshot,output)
        config=Config(json.loads((output/'config.json').read_text())['tenants'])
        tenant=config.authenticate('Bearer '+token)
        self.assertIsNotNone(tenant)
        self.assertNotEqual(tenant['token_sha256'],self.original['token_sha256'])
        with ExitStack() as stack:
            c=GenericCatalog(tenant['source'],tenant['catalog']); stack.callback(c.close)
            w=WatchRegistry(c,tenant['watches']); stack.callback(w.close)
            v=VectorCatalog(tenant['source'],tenant['vectors']); stack.callback(v.close)
            self.assertEqual(w.status('w')['answer'],self.answer)
            self.assertEqual(w.status('w')['freshness'],'stale')
            self.assertEqual(v.search(self.model,[1,0],watermark=1,top_k=1)['hits'][0]['document_id'],'a')
            self.assertEqual(w.jobs()[-1]['state'],'pending')
            w.run_one()
            self.assertEqual(w.status('w')['freshness'],'current')
            self.assertEqual(w.status('w')['answer']['confirmed'],['a'])
        with sqlite3.connect(self.original['watches']) as original:
            self.assertEqual(original.execute("SELECT state,lease_token FROM jobs WHERE job_id=?",(self.lease['job_id'],)).fetchone(),('leased',self.lease['lease_token']))

    def test_tampered_backup_and_existing_destination_rejected(self):
        snapshot=self.root/'snapshot'; backup(self.original,snapshot)
        with (snapshot/'catalog.db').open('ab') as f: f.write(b'bad')
        output=self.root/'restored'
        with self.assertRaises(ValueError): restore(snapshot,output)
        self.assertFalse(output.exists())
        with self.assertRaises(FileExistsError): backup(self.original,snapshot)
