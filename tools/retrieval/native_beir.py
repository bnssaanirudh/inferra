"""Native Rust exact dense qualification on full pinned BEIR SciFact held-out set."""
from __future__ import annotations
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import time

from scale_qualification import server
from .beir_bench import digest, extract_scifact, load_beir, make_mutation, latency
from .metrics import evaluate_rankings
from .native_worker import MODEL, drain, f32_vector, load_encoder

TOL=1e-10


def verify_response(response,ids,doc_hashes,scores,w,e,model,k=100):
    if (response['watermark']!=w or response['embedding_watermark']!=e or response['model']!=model
        or response['total_live_documents']!=len(ids) or response['indexed_documents']!=len(ids)
        or response['missing_count']!=0 or len(response['hits'])!=min(k,len(ids))):
        raise ValueError('native response snapshot/coverage mismatch')
    lookup=dict(zip(ids,map(float,scores),strict=True))
    expected=sorted(ids,key=lambda d:(-lookup[d],d))[:k]
    actual=[]
    previous=None
    for h in response['hits']:
        doc=h['document_id']
        if not doc.startswith('beir-'):raise ValueError('unexpected document namespace')
        doc=doc[5:]
        if doc not in lookup or h['version']!=1 or h['content_hash']!=doc_hashes[doc]:
            raise ValueError('native revision identity mismatch')
        if not abs(h['score']-lookup[doc])<=TOL:raise ValueError('native score differs from independent cosine')
        order=(-h['score'],doc)
        if previous is not None and order<previous:raise ValueError('non-deterministic score ordering')
        previous=order
        actual.append(doc)
    if len(actual)!=len(set(actual)):raise ValueError('duplicate native document')
    # Allow only numerical boundary ties, never materially different ranking.
    for a,b in zip(actual,expected,strict=True):
        if abs(lookup[a]-lookup[b])>TOL:raise ValueError('native rank differs from independent cosine')
    return actual,actual==expected


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--archive',type=Path,required=True);p.add_argument('--workspace',type=Path,required=True)
    p.add_argument('--evidence',type=Path,required=True);p.add_argument('--binary',type=Path,required=True)
    a=p.parse_args()
    import numpy as np
    import importlib.metadata as metadata
    a.workspace.mkdir(parents=True,exist_ok=False);a.evidence.mkdir(parents=True,exist_ok=False)
    extract_scifact(a.archive,a.workspace/'dataset')
    docs,queries,qrels,hashes=load_beir(a.workspace/'dataset')
    if len(docs)!=5183 or len(qrels)!=300:raise ValueError('official SciFact universe mismatch')
    ids=sorted(docs);qids=sorted(queries);doc_hashes={d:hashlib.sha256(docs[d].encode()).hexdigest() for d in ids}
    db=a.workspace/'native.db';work=a.workspace/'mutations.jsonl'
    with work.open('w') as f:
        for d in ids:f.write(json.dumps(make_mutation(d,docs[d]),ensure_ascii=False)+'\n')
    start=time.perf_counter()
    subprocess.run([str(a.binary.resolve()),'replay','--db',str(db),'--workload',str(work),'--snapshot-every','1000000'],check=True,stdout=subprocess.DEVNULL)
    replay=time.perf_counter()-start
    start=time.perf_counter();encode=load_encoder();load=time.perf_counter()-start
    vectors={};native={};exact_equal=0;times=[];ref_times=[]
    def capture(job,vector):
        d=job['document_id'][5:]
        if d not in docs or d in vectors or job['content_hash']!=doc_hashes[d] or job['version']!=1:raise ValueError('worker job universe mismatch')
        vectors[d]=vector
    with server(a.binary.resolve(),db,a.workspace/'server.log') as request:
        worker=drain(request,encode,MODEL,batch_size=32,max_jobs=len(docs),on_vector=capture)
        if worker['processed']!=len(docs) or not worker['queue_empty'] or set(vectors)!=set(docs) or worker['deduplicated']!=0:
            raise ValueError('worker coverage mismatch')
        start=time.perf_counter();query_rows=encode([queries[x] for x in qids]);query_encode=time.perf_counter()-start
        matrix=np.asarray([vectors[d] for d in ids],dtype=np.float64)
        matrix/=np.linalg.norm(matrix,axis=1)[:,None]
        for qid,vector in zip(qids,query_rows,strict=True):
            vector,_=f32_vector(vector,MODEL.dimension)
            q=np.asarray(vector,dtype=np.float64);q/=np.linalg.norm(q)
            start=time.perf_counter();scores=matrix@q;ref_times.append((time.perf_counter()-start)*1000)
            query=dict(model=worker['model'],watermark=len(docs),embedding_watermark=worker['last_embedding_watermark'],query_vector=vector,top_k=100)
            start=time.perf_counter();response=request('/vectors/search',query);times.append((time.perf_counter()-start)*1000)
            actual,identical=verify_response(response,ids,doc_hashes,scores,len(docs),worker['last_embedding_watermark'],worker['model'])
            native[qid]=actual;exact_equal+=int(identical)
            if qid==qids[0]:first_query=query;first_response=response
    with server(a.binary.resolve(),db,a.workspace/'restart.log') as request:
        if request('/vectors/search',first_query)!=first_response:raise ValueError('pinned native result changed on restart')
        if request('/vectors/pending',dict(model=worker['model'],limit=1)):raise ValueError('completed queue revived after restart')
    rankings=a.evidence/'native_dense.jsonl'
    with rankings.open('w') as f:
        for qid in qids:f.write(json.dumps(dict(query_id=qid,document_ids=native[qid]))+'\n')
    report=dict(dataset='BEIR SciFact official test',archive_sha256=digest(a.archive),dataset_files=hashes,
        corpus_documents=len(docs),judged_test_queries=len(qids),model=worker['model'],model_repository=MODEL.repository,
        model_revision=MODEL.revision,dimension=MODEL.dimension,source_watermark=len(docs),
        embedding_watermark=worker['last_embedding_watermark'],worker=worker,exact_rank_agreement_queries=exact_equal,
        all_scores_and_ranks_agree_within_tolerance=True,score_tolerance=TOL,restart_verified=True,
        ranking_sha256=digest(rankings),metrics=evaluate_rankings(qrels,native),native_http_search_latency=latency(times),
        array_dot_only_latency=latency(ref_times),p95_under_300ms_gate=latency(times)['p95_ms']<300,
        replay_seconds=replay,model_load_seconds=load,query_encode_seconds=query_encode,native_db_bytes=db.stat().st_size,
        host=dict(cpu=platform.processor(),logical_cpus=os.cpu_count(),platform=platform.platform()),
        dependencies={x:metadata.version(x) for x in ('torch','sentence-transformers','transformers','numpy')},
        limitations=['Exact native cosine, not a persisted ANN index. Sequential loopback 5,183-document workload.',
        'Worker writes embeddings from actual immutable pinned model output. No real-world change labels.'])
    (a.evidence/'native_beir_metrics.json').write_text(json.dumps(report,sort_keys=True,indent=2))
    print(json.dumps(report,sort_keys=True,indent=2))
    return int(not report['p95_under_300ms_gate'])

if __name__=='__main__':raise SystemExit(main())
