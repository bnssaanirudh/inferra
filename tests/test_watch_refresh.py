import hashlib
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/"tools"))
from generic.catalog import GenericCatalog
from watch.registry import WatchRegistry


class WatchTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        self.source=self.root/"source.db"
        with sqlite3.connect(self.source) as c:
            c.executescript((ROOT/"migrations/0001_init.sql").read_text())
        self.revise("A",1,1,"100")
        self.catalog=GenericCatalog(self.source,self.root/"catalog.db")
        self.addCleanup(self.catalog.close)
        self.catalog.register_schema("demo",1,{"amount":{"type":"decimal","unit":"USD"}})
        self.time=100
        self.registry=WatchRegistry(self.catalog,self.root/"watch.db",clock=lambda:self.time,max_attempts=2)
        self.addCleanup(self.registry.close)
        self.plan={"schema_id":"demo","schema_version":1,"as_of":"2026-01-01",
                   "predicates":[{"field":"amount","op":"gte","value":"100","unit":"USD"}]}
        self.registry.register("watch1",self.plan)

    def revise(self,doc,version,w,body,dead=0):
        with sqlite3.connect(self.source) as c:
            c.execute("""INSERT INTO revisions(document_id,version,accepted_watermark,source_timestamp,
                content,content_hash,tombstone,extractor_version,request_fingerprint)
                VALUES (?,?,?,'2026-01-01T00:00:00Z',?,?,?,'fixture','fixture')""",
                (doc,version,w,body,hashlib.sha256(body.encode()).hexdigest(),dead))

    def review(self,doc,version,value):
        return self.catalog.annotate("demo",1,doc,version,[{"field":"amount","status":"known",
               "value":value,"unit":"USD","span":[0,len(value)]}],reviewer="fixture-review")

    def test_stale_then_review_and_new_unseen_document(self):
        self.assertEqual(self.registry.status("watch1")["freshness"],"not_evaluated")
        first=self.registry.enqueue("watch1")
        self.assertEqual(first,self.registry.enqueue("watch1"))
        self.registry.run_one()
        status=self.registry.status("watch1")
        self.assertEqual(status["freshness"],"current")
        self.assertEqual(status["qualification"],"needs_review")
        self.assertEqual(status["answer"]["unresolved"],["A"])
        self.review("A",1,"100")
        self.assertEqual(self.registry.status("watch1")["freshness"],"stale")
        self.registry.enqueue("watch1")
        self.registry.run_one()
        self.assertEqual(self.registry.status("watch1")["answer"]["confirmed"],["A"])
        self.revise("B",1,2,"120")
        self.review("B",1,"120")
        self.registry.enqueue("watch1")
        self.registry.run_one()
        self.assertEqual(self.registry.status("watch1")["answer"]["confirmed"],["A","B"])

    def test_lease_expiry_recovery_and_fencing(self):
        job=self.registry.enqueue("watch1")
        old=self.registry.claim(lease_seconds=5)
        self.assertEqual(old["job_id"],job)
        self.assertIsNone(self.registry.claim())
        self.time+=6
        new=self.registry.claim()
        self.assertNotEqual(old["lease_token"],new["lease_token"])
        answer=self.catalog.query(**self.plan,watermark=1,annotation_watermark=0)
        with self.assertRaises(ValueError):
            self.registry.complete(old,answer)
        self.registry.complete(new,answer)
        self.assertEqual(self.registry.status("watch1")["freshness"],"current")

    def test_old_job_cannot_overwrite_newer_answer(self):
        self.registry.enqueue("watch1")
        old=self.registry.claim()
        self.review("A",1,"100")
        self.registry.enqueue("watch1")
        new=self.registry.claim()
        new_answer=self.catalog.query(**self.plan,watermark=1,annotation_watermark=1)
        self.registry.complete(new,new_answer)
        old_answer=self.catalog.query(**self.plan,watermark=1,annotation_watermark=0)
        self.registry.complete(old,old_answer)
        self.assertEqual(self.registry.status("watch1")["answer"]["confirmed"],["A"])
        self.assertEqual(self.registry.status("watch1")["answer"]["annotation_watermark"],1)

    def test_bounded_retries_and_immutable_watch_plan(self):
        self.registry.enqueue("watch1")
        job=self.registry.claim()
        self.registry.fail(job,"temporary")
        self.assertIsNone(self.registry.claim())
        self.time+=10
        job=self.registry.claim()
        self.registry.fail(job,"permanent")
        self.time+=100
        self.assertIsNone(self.registry.claim())
        self.assertEqual(self.registry.jobs()[0]["state"],"dead")
        with self.assertRaises(ValueError):
            self.registry.register("watch1",{**self.plan,"as_of":"2026-02-01"})
