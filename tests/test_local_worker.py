"""Local clock polling must refresh new and changed watched answers."""
import sys
from pathlib import Path
import unittest
import sqlite3
import hashlib
import json
import tempfile
from contextlib import ExitStack

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'tools'))
from generic.catalog import GenericCatalog
from watch.registry import WatchRegistry
from service.server import Config
from service.worker import tick


class WorkerTests(unittest.TestCase):
    def test_poll_refresh_once_per_clock_and_across_tenants(self):
        with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
            entries=[]
            registries=[]
            for name in ('alpha','beta'):
                root=Path(tmp)/name
                root.mkdir()
                path=root/'source.db'
                with sqlite3.connect(path) as connection:
                    connection.executescript((ROOT/'migrations/0001_init.sql').read_text())
                    connection.execute("""INSERT INTO revisions(document_id,version,accepted_watermark,source_timestamp,
                        content,content_hash,tombstone,extractor_version,request_fingerprint)
                        VALUES ('doc',1,1,'2026-01-01T00:00:00Z','15',?,0,'fixture','fixture')""",
                        (hashlib.sha256(b'15').hexdigest(),))
                item=dict(tenant_id=name,token_sha256=hashlib.sha256(name.encode()).hexdigest(),source=str(path),
                          catalog=str(root/'catalog.db'),vectors=str(root/'vector.db'),watches=str(root/'watch.db'))
                entries.append(item)
                catalog=GenericCatalog(path,Path(item['catalog']))
                stack.callback(catalog.close)
                catalog.register_schema('s',1,{'score':{'type':'integer'}})
                registry=WatchRegistry(catalog,Path(item['watches']))
                stack.callback(registry.close)
                registry.register('w',dict(schema_id='s',schema_version=1,as_of='2026-01-01',
                                            predicates=[dict(field='score',op='eq',value=15)]))
                registries.append((catalog,registry))
            cfg=Config(entries)
            report=tick(cfg,max_jobs=1)
            self.assertEqual([r['processed'] for r in report],[1,1])
            for catalog,registry in registries:
                self.assertEqual(registry.status('w')['qualification'],'needs_review')
            self.assertEqual([r['processed'] for r in tick(cfg,max_jobs=1)],[0,0])
            catalog,registry=registries[0]
            catalog.annotate('s',1,'doc',1,[dict(field='score',status='known',value=15,span=[0,2])],reviewer='test')
            self.assertEqual(registry.status('w')['freshness'],'stale')
            self.assertEqual([r['processed'] for r in tick(cfg,max_jobs=1)],[1,0])
            self.assertEqual(registry.status('w')['answer']['confirmed'],['doc'])
            self.assertEqual(registry.status('w')['freshness'],'current')
            self.assertEqual(registries[1][1].status('w')['qualification'],'needs_review')

    def test_invalid_job_budget(self):
        for budget in (0,-1,1001,True):
            with self.assertRaises(ValueError):
                tick(None,max_jobs=budget)
