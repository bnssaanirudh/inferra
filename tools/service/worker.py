"""Bounded local polling worker; exact refresh at frozen revision clocks."""
from __future__ import annotations

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import time

from generic.catalog import GenericCatalog
from watch.registry import WatchRegistry
from service.server import Config


def tick(config, *, max_jobs=32):
    if type(max_jobs) is not int or not 1 <= max_jobs <= 1000:
        raise ValueError('max_jobs per tenant must be 1..1000')
    summaries=[]
    for tenant in config.tenants:
        summary={'tenant':tenant['tenant_id'],'processed':0,'failed':0,'error':None}
        try:
            with ExitStack() as stack:
                catalog=GenericCatalog(tenant['source'],tenant['catalog'])
                stack.callback(catalog.close)
                registry=WatchRegistry(catalog,tenant['watches'])
                stack.callback(registry.close)
                # A full queue must not prevent existing jobs from being drained.
                try:
                    registry.enqueue_all()
                except ValueError:
                    summary['error']='enqueue_rejected'
                for _ in range(max_jobs):
                    result=registry.run_one()
                    if result is None:
                        break
                    summary['processed']+=1
                    if result['outcome']=='failed':
                        summary['failed']+=1
        except Exception as error:
            # Report only type (never include local paths, source text or tokens).
            summary['error']=type(error).__name__
        summaries.append(summary)
    return summaries


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--config',type=Path,required=True)
    p.add_argument('--interval',type=int,default=5)
    p.add_argument('--max-jobs',type=int,default=32)
    p.add_argument('--once',action='store_true')
    args=p.parse_args()
    if not 1<=args.interval<=3600 or not 1<=args.max_jobs<=1000:
        p.error('interval must be 1..3600 seconds and max-jobs 1..1000')
    config=Config(json.loads(args.config.read_text())['tenants'])
    try:
        while True:
            summaries=tick(config,max_jobs=args.max_jobs)
            print(json.dumps({'processed':sum(x['processed'] for x in summaries),
                'failed':sum(x['failed'] for x in summaries),
                'tenant_errors':sum(x['error'] is not None for x in summaries)}),flush=True)
            if args.once:
                return int(any(x['error'] is not None or x['failed'] for x in summaries))
            time.sleep(args.interval)
    except KeyboardInterrupt:
        return 0


if __name__=='__main__':
    raise SystemExit(main())
