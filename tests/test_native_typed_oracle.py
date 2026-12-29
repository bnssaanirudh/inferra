"""Compare native typed HTTP results with the independent existing sidecar."""
import hashlib
import json
import os
from pathlib import Path
import random
import sys
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'tools'))
from generic.catalog import GenericCatalog
from scale_qualification import server

@unittest.skipUnless(os.environ.get('INFERRA_BIN'),'actual Rust executable required')
class NativeTypedOracle(unittest.TestCase):
    def test_two_clock_membership_review_and_revision_differential(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);db=root/'native.db'
            with server(Path(os.environ['INFERRA_BIN']).resolve(),db,root/'server.log') as call:
                fields={'amount':{'type':'decimal','unit':'EUR'},'flag':{'type':'boolean'},
                        'day':{'type':'date'},'points':{'type':'integer'}}
                call('/typed/schemas',dict(schema_id='filing',version=1,fields=fields))
                side=GenericCatalog(db,root/'oracle.db')
                try:
                    side.register_schema('filing',1,fields)
                    def revision(doc,ver,value,dead=False,review=True):
                        content='' if dead else value
                        receipt=call('/documents',dict(document_id=doc,entity_id=None,version=ver,source_timestamp='2026-01-01T00:00:00Z',
                            content=content,tombstone=dead,facts=[],extractor_version='synthetic',idempotency_key=f'{doc}-{ver}'))
                        clock=side.annotation_watermark()
                        if not dead and review:
                            n=int(value.split('.')[0])
                            facts=[dict(field='amount',status='known',value=value,unit='EUR',span=[0,len(value)],
                                        valid_from='2026-01-01',valid_to='2027-01-01'),
                                   dict(field='flag',status='known',value=n%2==0,span=[0,len(value)]),
                                   dict(field='day',status='known',value='2026-01-02',span=[0,len(value)]),
                                   dict(field='points',status='known',value=n,span=[0,len(value)])]
                            clock=side.annotate('filing',1,doc,ver,facts,reviewer='synthetic-fixture')
                            a=call('/typed/annotations',dict(schema_id='filing',schema_version=1,document_id=doc,document_version=ver,
                                content_hash=hashlib.sha256(content.encode()).hexdigest(),reviewer='synthetic-fixture',facts=facts))
                            self.assertEqual(a['annotation_watermark'],clock)
                        return receipt['watermark'],clock
                    for i in range(30):w,a=revision(f'd{i:02}',1,f'{i-10}.1234567890123456789',review=i%5!=0)
                    clocks=[(w,a)]
                    w,a=revision('d01',2,'100.50',review=False)
                    w,a=revision('d02',2,'',dead=True)
                    w,a=revision('d30',1,'-0.1234567899999999999')
                    clocks.append((w,a))
                    w,a=revision('d02',3,'200.99')
                    w,a=revision('d03',2,'-99.01')
                    clocks.append((w,a))
                    rng=random.Random(42);checks=0
                    for w,a in clocks:
                        for i in range(40):
                            p=[dict(field='amount',op=rng.choice(['eq','ne','lt','lte','gt','gte']),
                                    value=f'{rng.randrange(-20,40)}.1234567890123456789',unit='EUR')]
                            if i%3==0:p.append(dict(field='flag',op='eq',value=bool(i%2)))
                            if i%4==0:p.append(dict(field='points',op='gte',value=0))
                            if i%7==0:p.append(dict(field='day',op='lte',value='2026-01-02'))
                            req=dict(schema_id='filing',schema_version=1,watermark=w,annotation_watermark=a,
                                     as_of='2027-01-01' if i%11==0 else '2026-12-18',predicates=p)
                            if i%5==0:req['document_ids']=['d00','d01','d02','d30','absent']
                            actual=call('/typed/search',req);expected=side.query(**req)
                            for key in ('confirmed','unresolved','rejected_count','confirmed_count','unresolved_count','evidence','unresolved_reasons'):
                                self.assertEqual(actual[key],expected[key],(w,a,i,key))
                            checks+=1
                    self.assertEqual(checks,120)
                finally:side.close()
