"""Synthetic 1,000 distinct saved typed watches on a real Rust revision store.

A deterministic numeric oracle, not the catalog, decides membership. Annotation
labels are constructed fixtures, not human judgments or real-world labels.
"""
from __future__ import annotations
import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import threading
import time

from generic.catalog import GenericCatalog
from watch.registry import WatchRegistry
from scale_qualification import timing


def bounds(i):
    lower=i%100
    return lower,lower+5*(1+i//100)


def plan_for(i):
    lo,hi=bounds(i)
    return dict(schema_id='points',schema_version=1,as_of='2026-12-18',
                predicates=[dict(field='score',op='gte',value=lo,unit='points'),
                            dict(field='score',op='lte',value=hi,unit='points')])


def expected(values,lo,hi):
    return sorted(d for d,v in values.items() if v is not None and lo<=v<=hi),sorted(d for d,v in values.items() if v is None)


def verify(status,w,a,values,lo,hi):
    yes,unknown=expected(values,lo,hi)
    answer=status['answer']
    if (status['freshness']!='current' or status['qualification']!=('needs_review' if unknown else 'resolved_against_reviewed_annotations')
        or (answer['watermark'],answer['annotation_watermark'])!=(w,a)
        or answer['confirmed']!=yes or answer['unresolved']!=unknown):
        raise ValueError('saved answer differs from independent numeric oracle')


def mutation(doc,version,value,dead=False):
    return dict(document_id=doc,entity_id=None,version=version,source_timestamp='2026-12-18T00:00:00Z',
                content='' if dead else str(value),tombstone=dead,facts=[],extractor_version='watch-scale-fixture',
                idempotency_key=f'{doc}-{version}')


def replay(binary,source,root,name,rows):
    workload=root/(name+'.jsonl')
    payload=''.join(json.dumps(r,sort_keys=True)+'\n' for r in rows)
    workload.write_text(payload)
    subprocess.run([str(binary),'replay','--db',str(source),'--workload',str(workload)],
                   check=True,stdout=subprocess.DEVNULL)
    return hashlib.sha256(payload.encode()).hexdigest()


def annotate(catalog,doc,version,value):
    catalog.annotate('points',1,doc,version,[dict(field='score',status='known',value=value,
        unit='points',span=[0,len(str(value))])],reviewer='synthetic-fixture')


def open_pair(stack,source,root,clock):
    catalog=GenericCatalog(source,root/'catalog.db')
    stack.callback(catalog.close)
    registry=WatchRegistry(catalog,root/'watch.db',clock=clock)
    stack.callback(registry.close)
    return catalog,registry


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',type=Path,required=True)
    parser.add_argument('--workspace',type=Path,required=True)
    parser.add_argument('--evidence',type=Path,required=True)
    parser.add_argument('--watches',type=int,choices=(100,1000),default=1000)
    args=parser.parse_args()
    root=args.workspace;root.mkdir(parents=True,exist_ok=False)
    args.evidence.mkdir(parents=True,exist_ok=False)
    n=args.watches;source=root/'source.db';clock=[100.0]
    values={f'doc-{i:03}':i for i in range(100)}
    report=dict(scope='synthetic actual Rust store and local Python typed-watch registry; not native Rust saved-query scale or human labels',
                watches=n,initial_documents=len(values),host=dict(platform=platform.platform(),cpus=os.cpu_count()),
                phases=[],checks=0,workload_hashes={},cold_restart_fencing=False)
    report['workload_hashes']['initial']=replay(args.binary,source,root,'initial',
        [mutation(doc,1,value) for doc,value in values.items()])
    def now(): return clock[0]
    try:
        with ExitStack() as stack:
            catalog,registry=open_pair(stack,source,root,now)
            catalog.register_schema('points',1,{'score':{'type':'integer','unit':'points'}})
            for doc,value in values.items():annotate(catalog,doc,1,value)
            t=time.perf_counter()
            for i in range(n):registry.register(f'w-{i:04}',plan_for(i))
            report['register_seconds']=time.perf_counter()-t
        for phase in range(4):
            with ExitStack() as stack:
                catalog,registry=open_pair(stack,source,root,now)
                if phase==1:
                    rows=[mutation('doc-000',2,90),mutation('doc-001',2,None,True),mutation('doc-100',1,42)]
                    report['workload_hashes']['changed']=replay(args.binary,source,root,'changed',rows)
                    values['doc-000']=None;del values['doc-001'];values['doc-100']=42
                    annotate(catalog,'doc-100',1,42)
                elif phase==2:
                    annotate(catalog,'doc-000',2,90);values['doc-000']=90
                elif phase==3:
                    rows=[mutation('doc-001',3,25),mutation('doc-101',1,50)]
                    report['workload_hashes']['restored']=replay(args.binary,source,root,'restored',rows)
                    values.update({'doc-001':25,'doc-101':50})
                    annotate(catalog,'doc-001',3,25);annotate(catalog,'doc-101',1,50)
                w,a=registry.clocks();started=time.perf_counter()
                for i in range(n):
                    if registry.status(f'w-{i:04}')['freshness']!=('not_evaluated' if phase==0 else 'stale'):
                        raise ValueError('old answer incorrectly reported current')
                    report['checks']+=1
                ids=registry.enqueue_all()
                if len(set(ids))!=n or registry.enqueue_all()!=ids:
                    raise ValueError('enqueue retries were not idempotent')
                if phase==1:
                    old=registry.claim(lease_seconds=1)
                    clock[0]+=2
                    # Reopen as a simulated worker restart, then reclaim the expired lease.
                    with ExitStack() as restart:
                        rc,rr=open_pair(restart,source,root,now)
                        new=rr.claim()
                        if new['job_id']!=old['job_id'] or new['lease_token']==old['lease_token']:
                            raise ValueError('expired lease not reclaimed')
                        answer=rc.query(**rr._plan(new['watch_id']),watermark=w,annotation_watermark=a)
                        try:rr.complete(old,answer)
                        except ValueError:pass
                        else:raise ValueError('old worker token was accepted')
                        rr.complete(new,answer)
                        report['cold_restart_fencing']=True
                stop=threading.Event();read_samples=[];read_errors=[]
                def reader():
                    try:
                        with ExitStack() as read_stack:
                            _,read_registry=open_pair(read_stack,source,root,now)
                            i=0
                            while not stop.is_set():
                                before=time.perf_counter();status=read_registry.status(f'w-{i%n:04}')
                                if status['freshness']=='current':verify(status,w,a,values,*bounds(i%n))
                                elif status['freshness'] not in ('stale','not_evaluated'):raise ValueError('invalid freshness')
                                read_samples.append((time.perf_counter()-before)*1000)
                                i+=1;stop.wait(.005)
                    except Exception as error:read_errors.append(type(error).__name__)
                thread=threading.Thread(target=reader);thread.start()
                completion=[]
                try:
                    while True:
                        result=registry.run_one()
                        if result is None:break
                        if result['outcome']!='published_or_superseded':raise ValueError('failed refresh')
                        completion.append((time.perf_counter()-started)*1000)
                finally:
                    stop.set();thread.join()
                if read_errors or not read_samples:raise ValueError('concurrent read error or no concurrent samples')
                for i in range(n):
                    verify(registry.status(f'w-{i:04}'),w,a,values,*bounds(i));report['checks']+=1
                jobs=registry.jobs()
                if any(j['state']!='done' for j in jobs) or len(jobs)!=(phase+1)*n:
                    raise ValueError('unfinished or duplicate jobs')
                report['phases'].append(dict(phase=phase,watermark=w,annotation_watermark=a,
                    live_documents=len(values),unreviewed=sum(value is None for value in values.values()),
                    cumulative_jobs=len(jobs),processed_in_normal_worker=len(completion),
                    completion_since_observed_change=timing(completion),concurrent_status_latency=timing(read_samples),
                    wall_seconds=time.perf_counter()-started))
        report['correctness_gate']=True
        report['p95_refresh_under_60s_gate']=all(p['completion_since_observed_change']['p95_ms']<60000 for p in report['phases'])
    except Exception as error:
        report['correctness_gate']=False
        report['error_type']=type(error).__name__
        raise
    finally:
        (args.evidence/'watch-scale-report.json').write_text(json.dumps(report,sort_keys=True,indent=2))
        print(json.dumps(report,sort_keys=True,indent=2),flush=True)
    return int(not report['p95_refresh_under_60s_gate'])


if __name__=='__main__':raise SystemExit(main())
