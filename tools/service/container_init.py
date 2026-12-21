"""Initialize a new private demo workspace; never overwrite or delete an old one."""
from __future__ import annotations
import argparse
from contextlib import ExitStack
import os
from pathlib import Path
import subprocess
from generic.catalog import GenericCatalog
from retrieval.vector import VectorCatalog
from watch.registry import WatchRegistry
from .provision import provision


def initialize(root, binary, fixture):
    root=Path(root).resolve()
    root.mkdir(mode=0o700,exist_ok=False)
    source=root/'source.db'
    subprocess.run([str(binary),'replay','--db',str(source),'--workload',str(fixture)],
                   check=True,stdout=subprocess.DEVNULL)
    output=root/'tenant'
    token=provision(source,output)
    with ExitStack() as stack:
        cat=GenericCatalog(source,output/'catalog.db')
        stack.callback(cat.close)
        vec=VectorCatalog(source,output/'vectors.db')
        stack.callback(vec.close)
        watch=WatchRegistry(cat,output/'watches.db')
        stack.callback(watch.close)
    return token


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--root',type=Path,required=True)
    p.add_argument('--binary',default='/usr/local/bin/inferra')
    p.add_argument('--fixture',type=Path,required=True)
    args=p.parse_args()
    os.umask(0o077)
    print(initialize(args.root,args.binary,args.fixture),flush=True)


if __name__=='__main__':
    main()
