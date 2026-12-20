"""Trusted local watch operator CLI; leases are internal and never exposed."""
from __future__ import annotations
import argparse
import json
from pathlib import Path
from generic.catalog import GenericCatalog
from .registry import WatchRegistry


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source",required=True,type=Path)
    p.add_argument("--catalog",required=True,type=Path)
    p.add_argument("--watch-db",required=True,type=Path)
    sub=p.add_subparsers(dest="command",required=True)
    register=sub.add_parser("register")
    register.add_argument("watch_id")
    register.add_argument("--input",required=True,type=Path)
    for cmd in ("enqueue","status"):
        s=sub.add_parser(cmd)
        s.add_argument("watch_id")
    for cmd in ("enqueue-all","run-one","jobs"):
        sub.add_parser(cmd)
    args=p.parse_args()
    catalog=GenericCatalog(args.source,args.catalog)
    registry=WatchRegistry(catalog,args.watch_db)
    try:
        if args.command=="register":
            result={"created":registry.register(args.watch_id,json.loads(args.input.read_text()))}
        elif args.command=="enqueue":
            result={"job_id":registry.enqueue(args.watch_id)}
        elif args.command=="status":
            result=registry.status(args.watch_id)
        elif args.command=="enqueue-all":
            result={"job_ids":registry.enqueue_all()}
        elif args.command=="run-one":
            result=registry.run_one()
        else:
            result=registry.jobs()
        print(json.dumps(result,ensure_ascii=False,sort_keys=True,indent=2))
    finally:
        registry.close()
        catalog.close()
    return 0


if __name__=="__main__":
    raise SystemExit(main())
