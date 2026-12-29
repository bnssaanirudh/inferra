"""CPU-only, fixed SciFact held-out retrieval benchmark on a real Rust snapshot."""
from __future__ import annotations
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import resource
import socket
import subprocess
import time
import urllib.request
import zipfile

from .hybrid import reciprocal_rank_fusion
from .metrics import evaluate_rankings, load_qrels
from .vector import ModelSpec, VectorCatalog

MODEL=ModelSpec('sentence-transformers/all-MiniLM-L6-v2','c9745ed1d9f207416be6d2e6f8de32d1f16199bf',384,'mean','l2')
DATASET_URL='https://public.ukp.informatik.tu-darmstadt.de/thakur/BEIR/datasets/scifact.zip'


def digest(path):
    h=hashlib.sha256()
    with path.open('rb') as f:
        for data in iter(lambda:f.read(1024*1024),b''):
            h.update(data)
    return h.hexdigest()


def extract_scifact(archive,root):
    root.mkdir(parents=True,exist_ok=False)
    files=('corpus.jsonl','queries.jsonl','qrels/test.tsv')
    with zipfile.ZipFile(archive) as z:
        for relative in files:
            info=z.getinfo('scifact/'+relative)
            if info.file_size>100*1024*1024:
                raise ValueError('unexpected SciFact archive size')
            path=root/relative
            path.parent.mkdir(parents=True,exist_ok=True)
            path.write_bytes(z.read(info))


def load_beir(root):
    paths=[root/'corpus.jsonl',root/'queries.jsonl',root/'qrels/test.tsv']
    def rows(path,documents):
        values={}
        with path.open(encoding='utf-8') as handle:
            for line in handle:
                row=json.loads(line)
                key,text=row['_id'],row['text']
                title=row.get('title','')
                if not isinstance(key,str) or not key or key in values or not isinstance(text,str) or not isinstance(title,str):
                    raise ValueError('invalid or duplicate BEIR identity/text')
                if documents and title:
                    text=title+'\n'+text
                if not text.strip():
                    raise ValueError('empty BEIR text')
                values[key]=text
        return values
    docs=rows(paths[0],True)
    queries=rows(paths[1],False)
    qrels=load_qrels(paths[2])
    if not qrels or set(qrels)-set(queries) or any(set(rels)-set(docs) for rels in qrels.values()):
        raise ValueError('qrel references unknown corpus or query identity')
    return docs,{qid:queries[qid] for qid in sorted(qrels)},qrels,{str(p.relative_to(root)):digest(p) for p in paths}


def dense_rank(ids,docs,q,k):
    import numpy as np
    scores=docs@q
    if len(ids)!=len(scores) or not np.isfinite(scores).all():
        raise ValueError('invalid cosine scores')
    return [
        ids[i] for i in sorted(range(len(ids)),key=lambda i:(-float(scores[i]),ids[i]))[:k]]


def ann_recall(exact,ann,k=10):
    if not exact or set(exact)!=set(ann):
        raise ValueError('ANN and exact queries must match')
    return sum(len(set(v[:k])&set(ann[q][:k]))/len(v[:k]) for q,v in exact.items())/len(exact)


def make_mutation(doc,text):
    payload=hashlib.sha256(json.dumps([doc,text],ensure_ascii=False,separators=(',',':')).encode()).hexdigest()
    return dict(document_id='beir-'+doc,entity_id=None,version=1,source_timestamp='2020-01-01T00:00:00Z',
                content=text,tombstone=False,facts=[],extractor_version='beir-lexical-only-v1',idempotency_key='beir-'+payload)


@contextmanager
def native_server(binary,db,log_path):
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0))
        port=sock.getsockname()[1]
    client=urllib.request.build_opener(urllib.request.ProxyHandler({}))
    base=f'http://127.0.0.1:{port}'
    with log_path.open('w') as log:
        proc=subprocess.Popen([str(binary),'serve','--db',str(db),'--listen',f'127.0.0.1:{port}'],stdout=log,stderr=log)
        try:
            for _ in range(200):
                if proc.poll() is not None:
                    raise RuntimeError('native server exited')
                try:
                    with client.open(base+'/health',timeout=1) as response:
                        if response.status==200: break
                except OSError:
                    time.sleep(.1)
            else:
                raise RuntimeError('native server readiness timed out')
            def search(query,watermark):
                req=urllib.request.Request(base+'/search',data=json.dumps(dict(text=query,top_k=100,watermark=watermark)).encode(),
                                           headers={'Content-Type':'application/json'})
                with client.open(req,timeout=60) as response:
                    result=json.load(response)
                if result['watermark']!=watermark or result['total_live_documents']!=watermark:
                    raise ValueError('unexpected native snapshot')
                if any(h['version']!=1 or not h['document_id'].startswith('beir-') for h in result['hits']):
                    raise ValueError('unexpected native revision identity')
                return [h['document_id'][5:] for h in result['hits']]
            yield search
        finally:
            proc.terminate()
            try: proc.wait(timeout=5)
            except subprocess.TimeoutExpired: proc.kill(); proc.wait()


def latency(samples):
    import numpy as np
    return {f'p{q}_ms':float(np.percentile(samples,q)) for q in (50,95,99)}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--archive',type=Path,required=True)
    p.add_argument('--workspace',type=Path,required=True)
    p.add_argument('--evidence',type=Path,required=True)
    p.add_argument('--binary',type=Path,required=True)
    args=p.parse_args()
    import numpy as np
    import hnswlib
    import torch
    import importlib.metadata as metadata
    from sentence_transformers import SentenceTransformer
    torch.set_num_threads(2)
    args.workspace.mkdir(parents=True,exist_ok=False)
    args.evidence.mkdir(parents=True,exist_ok=False)
    extract_scifact(args.archive,args.workspace/'dataset')
    docs,queries,qrels,hashes=load_beir(args.workspace/'dataset')
    if len(docs)!=5183 or len(qrels)!=300:
        raise ValueError('official SciFact corpus/test denominator mismatch')
    ids=sorted(docs); qids=sorted(queries)
    db=args.workspace/'native.db'; workload=args.workspace/'mutations.jsonl'
    with workload.open('w') as out:
        for did in ids: out.write(json.dumps(make_mutation(did,docs[did]),ensure_ascii=False)+'\n')
    binary=args.binary.resolve()
    start=time.perf_counter()
    with (args.workspace/'native-build.log').open('w') as log:
        subprocess.run([str(binary),'replay','--db',str(db),'--workload',str(workload),'--snapshot-every','1000000'],check=True,stdout=log,stderr=log)
        replay_ms=(time.perf_counter()-start)*1000
        start=time.perf_counter()
        subprocess.run([str(binary),'compact','--db',str(db)],check=True,stdout=log,stderr=log)
        compact_ms=(time.perf_counter()-start)*1000
    start=time.perf_counter()
    encoder=SentenceTransformer(MODEL.repository,revision=MODEL.revision,device='cpu',
        trust_remote_code=False,model_kwargs={'use_safetensors':True})
    model_load_ms=(time.perf_counter()-start)*1000
    start=time.perf_counter()
    matrix=np.asarray(encoder.encode([docs[x] for x in ids],batch_size=32,normalize_embeddings=True,show_progress_bar=False),dtype=np.float64)
    doc_encode_ms=(time.perf_counter()-start)*1000
    start=time.perf_counter()
    qmatrix=np.asarray(encoder.encode([queries[x] for x in qids],batch_size=32,normalize_embeddings=True,show_progress_bar=False),dtype=np.float64)
    query_encode_ms=(time.perf_counter()-start)*1000
    if matrix.shape!=(len(ids),MODEL.dimension) or qmatrix.shape!=(len(qids),MODEL.dimension):
        raise ValueError('model dimension mismatch')
    for values in (matrix,qmatrix):
        norms=np.linalg.norm(values,axis=1)
        if not np.isfinite(values).all() or np.any(norms==0): raise ValueError('invalid model output')
        values/=norms[:,None]
    # Persist actual generated embeddings and verify the snapshot-sidecar path.
    start=time.perf_counter()
    catalog=VectorCatalog(db,args.workspace/'vectors.db')
    try:
        model=catalog.register_model(MODEL)
        for did,vec in zip(ids,matrix,strict=True):
            catalog.put(model,'beir-'+did,1,vec.tolist())
        sidecar=catalog.search(model,qmatrix[0].tolist(),watermark=len(ids),top_k=10)
        sidecar_hits=[h['document_id'][5:] for h in sidecar['hits']]
        if sidecar_hits!=dense_rank(ids,matrix,qmatrix[0],10):
            raise ValueError('dense snapshot sidecar disagrees with exact array reference')
    finally:
        catalog.close()
    vector_write_ms=(time.perf_counter()-start)*1000
    start=time.perf_counter()
    index=hnswlib.Index(space='cosine',dim=MODEL.dimension)
    index.init_index(max_elements=len(ids),ef_construction=100,M=16,random_seed=17)
    index.add_items(matrix.astype(np.float32),np.arange(len(ids)),num_threads=1)
    index.set_ef(128)
    index.save_index(str(args.workspace/'hnsw.bin'))
    build_ms=(time.perf_counter()-start)*1000
    runs={k:{} for k in ('native_bm25','exact_dense','hnsw','hybrid_rrf')}
    times={k:[] for k in runs}
    with native_server(binary,db,args.workspace/'native-server.log') as search:
        for qid,qvector in zip(qids,qmatrix,strict=True):
            start=time.perf_counter(); lexical=search(queries[qid],len(ids))
            times['native_bm25'].append((time.perf_counter()-start)*1000)
            start=time.perf_counter(); exact=dense_rank(ids,matrix,qvector,100)
            times['exact_dense'].append((time.perf_counter()-start)*1000)
            start=time.perf_counter()
            labels,_=index.knn_query(qvector.astype(np.float32),k=100,num_threads=1)
            ranked=sorted(labels[0],key=lambda i:(-float(matrix[i]@qvector),ids[i]))
            ann=[ids[i] for i in ranked]
            times['hnsw'].append((time.perf_counter()-start)*1000)
            start=time.perf_counter()
            def hits(values): return [dict(document_id=x,version=1) for x in values]
            hybrid=[h['document_id'] for h in reciprocal_rank_fusion(hits(lexical),hits(ann),top_k=100)]
            times['hybrid_rrf'].append((time.perf_counter()-start)*1000)
            for name,values in zip(runs,(lexical,exact,ann,hybrid),strict=True):
                if set(values)-set(docs): raise ValueError('ranking contains unknown document')
                runs[name][qid]=values
    reports={}
    for name,rankings in runs.items():
        output=args.evidence/(name+'.jsonl')
        with output.open('w') as f:
            for qid,ids_ in rankings.items(): f.write(json.dumps(dict(query_id=qid,document_ids=ids_))+'\n')
        reports[name]={**evaluate_rankings(qrels,rankings),'ranking_only_latency':latency(times[name]),'ranking_sha256':digest(output)}
    recall=ann_recall(runs['exact_dense'],runs['hnsw'])
    result=dict(dataset='BEIR SciFact official test',dataset_url=DATASET_URL,archive_sha256=digest(args.archive),dataset_files=hashes,
        corpus_documents=len(docs),judged_test_queries=len(qids),model=dict(repository=MODEL.repository,revision=MODEL.revision,
        fingerprint=MODEL.fingerprint,dimension=MODEL.dimension,license='apache-2.0',device='cpu',max_seq_length=encoder.max_seq_length),
        native_watermark=len(docs),verified_sidecar_query=True,build_ms=dict(native_replay=replay_ms,native_compaction=compact_ms,
        model_load=model_load_ms,document_encode=doc_encode_ms,all_query_encode=query_encode_ms,vector_write_and_check=vector_write_ms,hnsw=build_ms),
        hnsw_config=dict(M=16,ef_construction=100,ef_search=128,seed=17,threads=1),ann_recall_at_10=recall,
        ann_recall_target_met=recall>=.95,metrics=reports,host=dict(platform=platform.platform(),cpu=platform.processor(),logical_cpus=os.cpu_count(),
        python=platform.python_version(),peak_parent_rss_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss),
        bytes=dict(native_db=db.stat().st_size,vectors_db=(args.workspace/'vectors.db').stat().st_size,hnsw=(args.workspace/'hnsw.bin').stat().st_size),
        dependencies={name:metadata.version(name) for name in ('torch','sentence-transformers','transformers','numpy','hnswlib')},
        caveats=['No tuning on test; no reranker. Timing stages exclude encoding from ranking latency.',
        'HNSW is one frozen in-memory generation; historical serving and persistent generation are separate qualification.',
        'Hybrid timing reports fusion only; end-to-end also includes lexical and ANN search. Native BM25 uses compacted segments.',
        'Relevance judgments are not real source revision/change labels.'])
    (args.evidence/'metrics.json').write_text(json.dumps(result,indent=2,sort_keys=True))
    print(json.dumps(result,indent=2,sort_keys=True))
    return int(not result['ann_recall_target_met'])

if __name__=='__main__':
    raise SystemExit(main())
