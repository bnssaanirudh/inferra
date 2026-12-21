import sys
import tempfile
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'))
from data.manifest import Manifest
from data.wikimedia import acquire_snapshot_pages

class ExpansionTests(unittest.TestCase):
    def test_snapshot_generator_continuation_distinct_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest=Manifest(Path(tmp))
            calls=[]
            def page(pid):
                return dict(pageid=pid,title=f'Page {pid}',revisions=[dict(revid=100+pid,parentid=99+pid,
                    timestamp='2026-01-01T00:00:00Z',slots={'main':{'content':'title text'}})])
            responses=iter([{'continue':{'gapcontinue':'next','continue':'||'},'query':{'pages':[page(1),page(2)]}},
                            {'query':{'pages':[page(2),page(3)]}}])
            def get(url):
                calls.append(url)
                return next(responses),'2026-12-21T00:00:00Z'
            self.assertEqual(acquire_snapshot_pages(manifest,get,'Topic',3,max_requests=2),3)
            self.assertEqual(len(manifest.records()),3)
            self.assertEqual(len({r['stable_document_id'] for r in manifest.records()}),3)
            self.assertIn('gapcontinue=next',calls[1])

    def test_small_batches_require_continuation_until_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest=Manifest(Path(tmp))
            calls=[]
            def get(url):
                i=len(calls)+1; calls.append(url)
                return {'continue':{'gapcontinue':str(i)},'query':{'pages':[dict(pageid=i,title=f'Page {i}',
                    revisions=[dict(revid=i,parentid=0,timestamp='2026-01-01T00:00:00Z',slots={'main':{'content':'text'}})])]}},'2026-12-21T00:00:00Z'
            self.assertEqual(acquire_snapshot_pages(manifest,get,'Topic',15,max_requests=30),15)
            self.assertEqual(len(calls),15)
