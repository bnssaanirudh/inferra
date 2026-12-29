import json
import sys
import tempfile
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'))
from data.manifest import Manifest
from data.acquire import JsonFetcher
from data.qualify import summarize

class SourceQualificationTests(unittest.TestCase):
    def test_counts_only_verified_parent_edges_separates_sec_accessions(self):
        with tempfile.TemporaryDirectory() as tmp:
            m=Manifest(Path(tmp))
            def add(family,doc,rid,parent,text):
                m.add(dict(source_family=family,stable_document_id=doc,external_revision_id=rid,
                    previous_revision_id=parent,source_timestamp_utc='2026-01-01T00:00:00Z',
                    retrieved_at_utc='2026-12-21T00:00:00Z',source_url='https://example.invalid/'+rid,
                    license_status='fixture'),text)
            add('wikimedia','wiki:1','11','10','A')
            add('wikimedia','wiki:1','12','11','B')
            add('wikimedia','wiki:1','13','12','B')
            add('edgar','sec:1:a','a',None,'metadata')
            add('edgar','sec:1:b','b',None,'metadata')
            result=summarize(m)
            self.assertEqual(result['verified_records'],5)
            self.assertEqual(result['distinct_documents'],3)
            self.assertEqual(result['parent_linked_events'],2)
            self.assertEqual(result['content_changed_events'],1)
            self.assertEqual(result['by_family']['edgar']['parent_linked_events'],0)
            self.assertEqual(result['by_family']['wikimedia']['distinct_documents'],1)
            self.assertFalse(result['gate_1000_documents_100_events'])
            rec=m.records()[0]
            (m.root/rec['content_path']).write_text('bad')
            with self.assertRaises(ValueError):
                summarize(m)

    def test_wiki_project_url_not_accepted_for_sec(self):
        with tempfile.TemporaryDirectory() as tmp:
            class Response:
                def __enter__(self): return self
                def __exit__(self,*args): pass
                def read(self,*args): return b'{"ok":true}'
            fetch=JsonFetcher(Path(tmp),'Inferra (https://github.com/bnssaanirudh/inferra)',
                opener=lambda *a,**kw:Response(),min_interval=0)
            self.assertEqual(fetch('https://en.wikipedia.org/w/api.php')[0],{'ok':True})
            with self.assertRaises(ValueError):
                fetch('https://data.sec.gov/submissions/CIK0000000123.json')
