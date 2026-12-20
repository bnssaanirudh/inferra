import hashlib
import importlib.util
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from retrieval.vector import VectorCatalog, MissingVectors, ModelSpec
from retrieval.hybrid import reciprocal_rank_fusion


class SnapshotRetrievalTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root = Path(self.temp.name)
        self.source = root / "source.db"
        with sqlite3.connect(self.source) as conn:
            conn.executescript((ROOT / "migrations/0001_init.sql").read_text())
            for w,doc,v,body,dead in [(1,"A",1,"first",0),(2,"B",1,"second",0),
                                    (3,"A",2,"updated",0),(4,"B",2,"",1),(5,"C",1,"new",0)]:
                conn.execute("""INSERT INTO revisions(document_id,version,accepted_watermark,source_timestamp,
                    content,content_hash,tombstone,extractor_version,request_fingerprint)
                    VALUES (?,?,?,'2026-01-01T00:00:00Z',?,?,?,'fixture','fixture')""",
                    (doc,v,w,body,hashlib.sha256(body.encode()).hexdigest(),dead))
        self.index = VectorCatalog(self.source,root/"vectors.db")
        self.addCleanup(self.index.close)
        self.model = ModelSpec("fixture/manual-vectors","a"*40,2,"mean","l2")
        self.index.register_model(self.model)
        self.index.put(self.model.fingerprint,"A",1,[1,0])
        self.index.put(self.model.fingerprint,"B",1,[0,1])
        self.index.put(self.model.fingerprint,"A",2,[-1,0])
        self.index.put(self.model.fingerprint,"C",1,[1,0])

    def test_history_delete_restore_and_no_future_leakage(self):
        m = self.model.fingerprint
        old = self.index.search(m,[1,0],watermark=2,top_k=10)
        self.assertEqual([(h["document_id"],h["version"]) for h in old["hits"]],[("A",1),("B",1)])
        self.assertEqual(old["hits"][0]["score"],1.0)
        self.assertEqual(self.index.search(m,[1,0],watermark=3,top_k=10)["hits"][0]["document_id"],"B")
        deleted = self.index.search(m,[1,0],watermark=4,top_k=10)
        self.assertEqual([h["document_id"] for h in deleted["hits"]],["A"])
        newer = self.index.search(m,[1,0],watermark=5,top_k=10)
        self.assertEqual([h["document_id"] for h in newer["hits"]],["C","A"])
        self.assertNotEqual(old["snapshot_hash"],newer["snapshot_hash"])
        self.assertEqual(old,self.index.search(m,[1,0],watermark=2,top_k=10))

    def test_missing_revision_never_uses_old_vector(self):
        m = ModelSpec("fixture/other","b"*40,2,"mean","l2")
        self.index.register_model(m)
        self.index.put(m.fingerprint,"A",1,[1,0])
        with self.assertRaises(MissingVectors):
            self.index.search(m.fingerprint,[1,0],watermark=3,top_k=2)
        partial = self.index.search(m.fingerprint,[1,0],watermark=3,top_k=2,require_complete=False)
        self.assertEqual(partial["missing_documents"],["A","B"])
        self.assertEqual(partial["hits"],[])
        self.assertEqual(partial["coverage"],"partial")

    def test_model_and_vector_identity(self):
        m = self.model.fingerprint
        self.assertFalse(self.index.put(m,"A",1,[2,0]))  # same normalized representation
        for vector in ([1,1],[float("nan"),0],[0,0],[1],[True,0]):
            with self.assertRaises(ValueError):
                self.index.put(m,"A",1,vector)
        with self.assertRaises(ValueError):
            self.index.put(m,"B",2,[1,0])  # tombstone
        with self.assertRaises(ValueError):
            self.index.search(m,[1,0],watermark=99,top_k=2)

    def test_rrf_is_deterministic_and_rejects_inconsistent_revision(self):
        bm25=[{"document_id":"A","version":1,"score":4},{"document_id":"B","version":1,"score":2}]
        dense=[{"document_id":"B","version":1,"score":1},{"document_id":"A","version":1,"score":0}]
        out = reciprocal_rank_fusion(bm25,dense,top_k=2)
        self.assertEqual([h["document_id"] for h in out],["A","B"])
        self.assertAlmostEqual(out[0]["score"],1/61+1/62)
        with self.assertRaises(ValueError):
            reciprocal_rank_fusion(bm25,[{"document_id":"A","version":2}],top_k=2)

    @unittest.skipUnless(importlib.util.find_spec("hnswlib"),"optional HNSW dependencies not installed")
    def test_hnsw_index_is_built_for_requested_snapshot(self):
        m=self.model.fingerprint
        answer=self.index.search(m,[1,0],watermark=2,top_k=2,backend="hnsw")
        self.assertEqual(answer["backend"],"hnsw")
        self.assertEqual([(h["document_id"],h["version"]) for h in answer["hits"]],[("A",1),("B",1)])
        self.assertNotIn("C",[h["document_id"] for h in answer["hits"]])
        self.assertEqual(self.index.search(m,[1,0],watermark=4,top_k=2,backend="hnsw")["hits"][0]["document_id"],"A")

    def test_hybrid_response_snapshot_check(self):
        from retrieval.hybrid import fuse_snapshot_response
        dense=self.index.search(self.model.fingerprint,[1,0],watermark=2,top_k=2)
        lex={"watermark":2,"total_live_documents":2,"hits":[{"document_id":"B","version":1,"score":3}]}
        result=fuse_snapshot_response(self.index,lex,dense,top_k=2)
        self.assertEqual(result["watermark"],2)
        self.assertEqual(result["hits"][0]["document_id"],"B")
        bad={**lex,"hits":[{"document_id":"C","version":1,"score":3}]}
        with self.assertRaises(ValueError):
            fuse_snapshot_response(self.index,bad,dense,top_k=2)
        with self.assertRaises(ValueError):
            fuse_snapshot_response(self.index,{**lex,"watermark":3},dense,top_k=2)
