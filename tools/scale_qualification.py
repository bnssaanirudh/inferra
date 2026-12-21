"""Native 10k/100k **synthetic** lexical workload, concurrency and restart validation."""
from __future__ import annotations
import argparse
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import random
import socket
import subprocess
import time
import urllib.request


def mutation(index,version=1,*,tombstone=False,large=False):
    text='' if tombstone else f"passage {'anchor' if version==1 else 'updated'}{index:06d} bucket{index%100:03d} common evidence source corpus deterministic synthetic record"
    if large and not tombstone:
        text+=' padding'*((100*1024-len(text))//8)
    return dict(document_id=f'scale-{index:06d}',entity_id=None,version=version,
        source_timestamp='2026-01-01T00:00:00Z',content=text,tombstone=tombstone,facts=[],
        extractor_version='scale-synthetic-v1',idempotency_key=f'scale-{index:06d}-v{version}')


def expected_hits(text,size,k=10):
    if text.startswith('anchor') and text[6:].isdigit():
        index=int(text[6:])
        return [f'scale-{index:06d}'] if 0<=index<size else []
    if text.startswith('bucket') and text[6:].isdigit():
        bucket=int(text[6:])
        return [f'scale-{i:06d}' for i in range(bucket,size,100)][:k] if 0<=bucket<100 else []
    raise ValueError('unknown synthetic oracle query')


def verify_search(result,watermark,live,expected,version=1):
    if (result.get('watermark')!=watermark or result.get('total_live_documents')!=live
        or [h['document_id'] for h in result['hits']]!=expected
        or any(h['version']!=version for h in result['hits'])):
        raise ValueError('lexical result differs from independent synthetic oracle')


def percentile(values,q):
    if not values or not 0<q<=100: raise ValueError('empty timing data or invalid percentile')
    return sorted(values)[math.ceil(len(values)*q/100)-1]


def timing(values):
    return dict(count=len(values),p50_ms=percentile(values,50),p95_ms=percentile(values,95),
                p99_ms=percentile(values,99),max_ms=max(values))


@contextmanager
def server(binary,db,logpath):
    with socket.socket() as s:
        s.bind(('127.0.0.1',0)); port=s.getsockname()[1]
    base=f'http://127.0.0.1:{port}'
    def request(path,payload=None):
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
        req=urllib.request.Request(base+path,data=None if payload is None else json.dumps(payload).encode(),
           headers={'Content-Type':'application/json'})
        with opener.open(req,timeout=120) as response:
            return json.load(response)
    with logpath.open('a') as log:
        proc=subprocess.Popen([str(binary),'serve','--db',str(db),'--listen',f'127.0.0.1:{port}'],stdout=log,stderr=log)
        try:
            for _ in range(300):
                if proc.poll() is not None: raise RuntimeError('engine exited during readiness')
                try:
                    if request('/health')['status']=='ok': break
                except OSError:
                    time.sleep(.1)
            else: raise RuntimeError('engine readiness timeout')
            yield request
        finally:
            proc.terminate()
            try: proc.wait(timeout=10)
            except subprocess.TimeoutExpired: proc.kill(); proc.wait()


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary',type=Path,required=True)
    p.add_argument('--workspace',type=Path,required=True)
    p.add_argument('--evidence',type=Path,required=True)
    p.add_argument('--documents',type=int,choices=(10000,100000),required=True)
    p.add_argument('--per-client',type=int,default=4)
    args=p.parse_args()
    if not 1<=args.per_client<=30:p.error('per-client must be 1..30')
    args.workspace.mkdir(parents=True,exist_ok=False);args.evidence.mkdir(parents=True,exist_ok=False)
    n=args.documents;binary=args.binary.resolve()
    workload=args.workspace/'workload.jsonl';db=args.workspace/'scale.db'
    digest=hashlib.sha256(); text_bytes=0
    with workload.open('wb') as f:
        for i in range(n):
            row=mutation(i); text_bytes+=len(row['content'].encode())
            b=(json.dumps(row,separators=(',',':'))+'\n').encode();f.write(b);digest.update(b)
    report={'workload':'synthetic fixed-length lexical passages; no real-world or typed query scale claim',
        'seed':2026,'documents':n,'workload_sha256':digest.hexdigest(),'mean_content_bytes':text_bytes/n,
        'host':{'platform':platform.platform(),'cpu':platform.processor(),'logical_cpus':os.cpu_count(),
                'python':platform.python_version()},'concurrency':{},'checks':0}
    if Path('/proc/cpuinfo').exists():
        report['host']['cpu_model']=next((line.split(':',1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines() if line.startswith('model name')),None)
    records=[]
    try:
        start=time.perf_counter()
        with (args.workspace/'build.log').open('w') as log:
            subprocess.run([str(binary),'replay','--db',str(db),'--workload',str(workload)],check=True,stdout=log,stderr=log)
            report['replay_seconds']=time.perf_counter()-start
            start=time.perf_counter()
            subprocess.run([str(binary),'compact','--db',str(db)],check=True,stdout=log,stderr=log)
            report['compaction_seconds']=time.perf_counter()-start
        rng=random.Random(2026)
        def query(request,text,watermark=n,live=n,expected=None,version=1):
            start=time.perf_counter()
            result=request('/search',dict(text=text,top_k=10,watermark=watermark))
            ms=(time.perf_counter()-start)*1000
            verify_search(result,watermark,live,expected_hits(text,n) if expected is None else expected,version)
            return ms
        with server(binary,db,args.workspace/'serve.log') as request:
            report['first_after_server_start_ms']=query(request,'anchor000000')
            report['checks']+=1
            for clients in (1,8,10,32):
                texts=[f'anchor{rng.randrange(n):06d}' if i%2==0 else f'bucket{rng.randrange(100):03d}'
                       for i in range(clients*args.per_client)]
                start=time.perf_counter()
                with ThreadPoolExecutor(max_workers=clients) as pool:
                    samples=list(pool.map(lambda t:query(request,t),texts))
                wall=time.perf_counter()-start
                report['concurrency'][str(clients)]={**timing(samples),'requests_per_second':len(samples)/wall,'wall_seconds':wall}
                report['checks']+=len(samples)
                records.extend(dict(phase='warm',clients=clients,query=t,elapsed_ms=v) for t,v in zip(texts,samples))
            # Mixed writes: readers remain explicitly pinned to the initial snapshot.
            writes=[mutation(0,2),mutation(0,3,tombstone=True),mutation(0,4),
                    mutation(1,2,large=True),mutation(2,2),mutation(3,2)]
            wm=n;live=n;updates=[];mixed_read=[]
            pace=time.perf_counter()
            for index,body in enumerate(writes):
                time.sleep(max(0,pace+index-time.perf_counter()))
                doc=body['document_id'];did=int(doc.rsplit('-',1)[1])
                texts=[f'anchor{rng.randrange(n):06d}' for _ in range(10)]
                started=time.perf_counter()
                with ThreadPoolExecutor(max_workers=11) as pool:
                    write=pool.submit(request,'/documents',body)
                    reads=[pool.submit(query,request,t) for t in texts]
                    receipt=write.result()
                    ack_ms=(time.perf_counter()-started)*1000
                    wm+=1
                    if receipt['watermark']!=wm or receipt['deduplicated']:
                        raise ValueError('unexpected write receipt')
                    if body['tombstone']:live-=1
                    elif body['version']==4:live+=1
                    expected=[] if body['tombstone'] else [doc]
                    query(request,f'updated{did:06d}',wm,live,expected,body['version'])
                    visible_ms=(time.perf_counter()-started)*1000
                    query(request,f'anchor{did:06d}',wm,live,[],body['version'])
                    mixed_read.extend(f.result() for f in reads)
                report['checks']+=12
                updates.append(dict(watermark=wm,document_id=doc,version=body['version'],tombstone=body['tombstone'],
                                    payload_bytes=len(body['content'].encode()),ack_ms=ack_ms,visible_ms=visible_ms))
            retry=request('/documents',writes[-1])
            if not retry['deduplicated'] or retry['watermark']!=wm:raise ValueError('last mutation retry did not preserve original watermark')
            status=request('/watermark')
            if status['committed_watermark']!=wm or status['processed_watermark']!=wm:raise ValueError('watermark lag or mismatch')
            report['mixed']={'target_updates_per_second':1,'actual_wall_seconds':time.perf_counter()-pace,
                             'updates':updates,'pinned_read_latency':timing(mixed_read),
                             'visibility_latency':timing([u['visible_ms'] for u in updates]),'idempotent_retry':True}
        with server(binary,db,args.workspace/'serve.log') as request:
            query(request,'anchor000000',n,n,['scale-000000'],1)
            query(request,'updated000000',wm,live,['scale-000000'],4)
            query(request,'anchor000000',wm,live,[],4)
            if request('/watermark')['committed_watermark']!=wm:raise ValueError('restart lost accepted history')
            report['checks']+=3
        report['restart_verified']=True
        report['db_bytes']=db.stat().st_size
        report['gate_search_p95_under_300ms_at_10_clients']=report['concurrency']['10']['p95_ms']<300
        report['gate_visibility_p95_under_60s']=report['mixed']['visibility_latency']['p95_ms']<60000
        report['correctness_gate']=True
    except Exception as error:
        report['correctness_gate']=False
        report['error_type']=type(error).__name__
        raise
    finally:
        with (args.evidence/'raw-timings.jsonl').open('w') as out:
            for row in records:out.write(json.dumps(row)+'\n')
        (args.evidence/'scale-report.json').write_text(json.dumps(report,indent=2,sort_keys=True))
        print(json.dumps(report,indent=2,sort_keys=True),flush=True)
    return int(n==100000 and not (report['gate_search_p95_under_300ms_at_10_clients'] and report['gate_visibility_p95_under_60s']))

if __name__=='__main__':
    raise SystemExit(main())
