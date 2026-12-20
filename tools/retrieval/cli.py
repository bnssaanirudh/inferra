"""Local vector catalog CLI; external embeddings are accepted only with pinned model identity."""
from __future__ import annotations

import argparse
import json
from pathlib import Path

from .hybrid import fuse_snapshot_response
from .vector import ModelSpec,VectorCatalog


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source",required=True,type=Path)
    parser.add_argument("--catalog",required=True,type=Path)
    sub=parser.add_subparsers(dest="command",required=True)
    for command in ("register-model","put","search","hybrid"):
        p=sub.add_parser(command)
        p.add_argument("--input",required=True,type=Path)
    args=parser.parse_args()
    catalog=VectorCatalog(args.source,args.catalog)
    try:
        payload=json.loads(args.input.read_text())
        if args.command=="register-model":
            result={"model_fingerprint":catalog.register_model(ModelSpec(**payload))}
        elif args.command=="put":
            result={"inserted":catalog.put(**payload)}
        elif args.command=="search":
            result=catalog.search(**payload)
        else:
            dense=catalog.search(**payload["dense"])
            result=fuse_snapshot_response(catalog,payload["lexical"],dense,top_k=payload.get("top_k",10))
        print(json.dumps(result,ensure_ascii=False,sort_keys=True,indent=2))
    finally:
        catalog.close()
    return 0


if __name__=="__main__":
    raise SystemExit(main())
