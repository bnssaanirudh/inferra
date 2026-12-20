"""Initialize an isolated local service configuration and print its token once."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets


def provision(source, output, tenant='local'):
    source=Path(source).resolve(strict=True)
    output=Path(output).resolve()
    if not source.is_file() or not tenant or len(tenant)>100:
        raise ValueError('existing source file and nonempty tenant required')
    output.mkdir(mode=0o700, parents=False, exist_ok=False)
    token=secrets.token_urlsafe(48)
    config={'tenants':[{'tenant_id':tenant,'token_sha256':hashlib.sha256(token.encode()).hexdigest(),
        'source':str(source),'catalog':str(output/'catalog.db'),
        'vectors':str(output/'vectors.db'),'watches':str(output/'watches.db')}]}
    with os.fdopen(os.open(output/'config.json',os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600),'w') as out:
        json.dump(config,out,indent=2)
        out.write('\n')
    return token


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--source',type=Path,required=True)
    p.add_argument('--output',type=Path,required=True)
    p.add_argument('--tenant',default='local')
    args=p.parse_args()
    print(provision(args.source,args.output,args.tenant))


if __name__=='__main__':
    main()
