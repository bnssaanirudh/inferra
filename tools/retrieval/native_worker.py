"""Bounded CPU worker for native revision-bound embedding jobs (local only)."""
from __future__ import annotations
import argparse
from dataclasses import asdict
import hashlib
import json
import math
import struct
import time
from urllib.parse import urlsplit
import urllib.request

from .vector import ModelSpec

MODEL=ModelSpec('sentence-transformers/all-MiniLM-L6-v2','c9745ed1d9f207416be6d2e6f8de32d1f16199bf',384,'mean','l2')


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,*args,**kwargs):
        return None


class LocalClient:
    def __init__(self,base):
        u=urlsplit(base)
        if u.scheme!='http' or u.hostname!='127.0.0.1' or not u.port or u.username or u.password or u.path not in ('','/') or u.query or u.fragment:
            raise ValueError('explicit loopback http://127.0.0.1:PORT required')
        self.base=f'http://127.0.0.1:{u.port}'
        self.opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect())

    def __call__(self,path,body):
        if path not in ('/vectors/models','/vectors/pending','/vectors/job-content','/vectors/embedding','/vectors/search'):
            raise ValueError('unknown worker endpoint')
        req=urllib.request.Request(self.base+path,data=json.dumps(body,allow_nan=False).encode(),headers={'Content-Type':'application/json'})
        with self.opener.open(req,timeout=60) as response:
            data=response.read(4*1024*1024+1)
            if len(data)>4*1024*1024:raise ValueError('response bound exceeded')
            return json.loads(data)


def f32_vector(value,dimension):
    if len(value)!=dimension:raise ValueError('embedding dimension mismatch')
    packed=struct.pack(f'<{dimension}f',*map(float,value))
    vec=list(struct.unpack(f'<{dimension}f',packed))
    if any(not math.isfinite(v) for v in vec) or abs(math.sqrt(sum(v*v for v in vec))-1)>1e-4:
        raise ValueError('embedding must be finite and normalized')
    return vec,hashlib.sha256(packed).hexdigest()


def drain(call,encode,spec=MODEL,*,batch_size=32,max_jobs=1000,on_vector=None):
    if not 1<=batch_size<=128 or not 1<=max_jobs<=100000:
        raise ValueError('invalid worker bounds')
    registered=call('/vectors/models',asdict(spec))
    model=registered['fingerprint']
    if not isinstance(model,str) or len(model)!=64 or any(x not in '0123456789abcdef' for x in model):
        raise ValueError('invalid native model identity')
    processed=duplicate=0
    clock=0
    start=time.perf_counter()
    while processed<max_jobs:
        jobs=call('/vectors/pending',dict(model=model,limit=min(batch_size,max_jobs-processed)))
        if not jobs:break
        if not isinstance(jobs,list) or len(jobs)>min(batch_size,max_jobs-processed) or len({j['revision_id'] for j in jobs})!=len(jobs):
            raise ValueError('invalid pending job response')
        texts=[]
        for job in jobs:
            payload=call('/vectors/job-content',dict(model=model,revision_id=job['revision_id']))
            if payload['job']!=job or not isinstance(payload['content'],str) or hashlib.sha256(payload['content'].encode()).hexdigest()!=job['content_hash']:
                raise ValueError('job revision or content hash mismatch')
            texts.append(payload['content'])
        vectors=encode(texts)
        if len(vectors)!=len(jobs):raise ValueError('model output count mismatch')
        # Validate whole batch before first publication.
        vectors=[f32_vector(v,spec.dimension) for v in vectors]
        for job,(vector,vector_hash) in zip(jobs,vectors,strict=True):
            receipt=call('/vectors/embedding',dict(model=model,document_id=job['document_id'],version=job['version'],content_hash=job['content_hash'],vector=vector))
            if receipt['vector_hash']!=vector_hash or type(receipt['embedding_watermark']) is not int or receipt['embedding_watermark']<1:
                raise ValueError('native embedding receipt integrity mismatch')
            clock=max(clock,receipt['embedding_watermark'])
            duplicate+=int(receipt['deduplicated'])
            processed+=1
            if on_vector is not None:on_vector(job,vector)
    empty=not call('/vectors/pending',dict(model=model,limit=1))
    return dict(model=model,processed=processed,deduplicated=duplicate,last_embedding_watermark=clock,
                queue_empty=empty,elapsed_seconds=time.perf_counter()-start)


def load_encoder():
    import torch
    from sentence_transformers import SentenceTransformer
    torch.set_num_threads(2)
    model=SentenceTransformer(MODEL.repository,revision=MODEL.revision,device='cpu',
        trust_remote_code=False,model_kwargs={'use_safetensors':True})
    def encode(texts):
        return model.encode(texts,batch_size=32,normalize_embeddings=True,show_progress_bar=False)
    return encode


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--base',required=True)
    p.add_argument('--batch-size',type=int,default=32)
    p.add_argument('--max-jobs',type=int,default=1000)
    a=p.parse_args()
    client=LocalClient(a.base)
    result=drain(client,load_encoder(),batch_size=a.batch_size,max_jobs=a.max_jobs)
    print(json.dumps(result,sort_keys=True))

if __name__=='__main__':main()
