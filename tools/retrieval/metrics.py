"""Held-out ranking evaluator for BEIR-style test qrels; no model training."""
from __future__ import annotations
import argparse
import csv
import hashlib
import json
import math
from pathlib import Path


def evaluate_rankings(qrels,rankings):
    if not qrels or set(rankings)-set(qrels):
        raise ValueError("empty judgments or unexpected query IDs")
    totals={"recall@10":0.0,"recall@100":0.0,"ndcg@10":0.0,"mrr@10":0.0}
    missing=0
    for qid,judgments in qrels.items():
        if not judgments or any(type(rel) is not int or rel<0 for rel in judgments.values()):
            raise ValueError("invalid/empty judgments")
        positives={doc for doc,rel in judgments.items() if rel>0}
        if not positives:
            raise ValueError("queries without positive judgments need an explicit evaluation policy")
        ranked=rankings.get(qid,[])
        if not isinstance(ranked,list) or any(not isinstance(x,str) or not x for x in ranked) or len(set(ranked))!=len(ranked):
            raise ValueError("invalid or duplicate document ranking")
        missing+=not ranked
        for k in (10,100):
            totals[f"recall@{k}"]+=len(positives.intersection(ranked[:k]))/len(positives)
        def dcg(values):
            return math.fsum(rel/math.log2(rank+2) for rank,rel in enumerate(values))
        totals["ndcg@10"]+=dcg([judgments.get(doc,0) for doc in ranked[:10]])/dcg(sorted(judgments.values(),reverse=True)[:10])
        totals["mrr@10"]+=next((1/rank for rank,doc in enumerate(ranked[:10],1) if doc in positives),0)
    return {**{k:v/len(qrels) for k,v in totals.items()},"queries_expected":len(qrels),
            "queries_without_rankings":missing,"ndcg_gain":"linear_relevance"}


def load_qrels(path):
    out={}
    with path.open(encoding="utf-8") as f:
        for row in csv.DictReader(f,delimiter="\t"):
            qid,doc,score=row["query-id"],row["corpus-id"],int(row["score"])
            q=out.setdefault(qid,{})
            if doc in q:
                raise ValueError("duplicate qrel")
            q[doc]=score
    return out


def load_run(path):
    out={}
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        row=json.loads(line)
        if row["query_id"] in out:
            raise ValueError("duplicate ranking query")
        out[row["query_id"]]=row["document_ids"]
    return out


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--qrels",type=Path,required=True)
    p.add_argument("--run",type=Path,required=True)
    p.add_argument("--out",type=Path,required=True)
    args=p.parse_args()
    result=evaluate_rankings(load_qrels(args.qrels),load_run(args.run))
    result["qrels_sha256"]=hashlib.sha256(args.qrels.read_bytes()).hexdigest()
    result["run_sha256"]=hashlib.sha256(args.run.read_bytes()).hexdigest()
    with args.out.open("x",encoding="utf-8") as handle:
        json.dump(result,handle,indent=2,sort_keys=True)
    print(json.dumps(result,indent=2,sort_keys=True))
    return 0


if __name__=="__main__":
    raise SystemExit(main())
