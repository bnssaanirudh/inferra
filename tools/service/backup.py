"""Quiesced local tenant backup and relocation; private data, no online snapshot promise."""
from __future__ import annotations
import argparse
from contextlib import ExitStack, closing
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import sqlite3

from .server import Config
from generic.catalog import canonical

KINDS=('source','catalog','vectors','watches')


def sha(path):
    h=hashlib.sha256()
    with path.open('rb') as file:
        for chunk in iter(lambda:file.read(1024*1024),b''): h.update(chunk)
    return h.hexdigest()


def ro(path):
    return sqlite3.connect(Path(path).resolve().as_uri()+'?mode=ro',uri=True,timeout=5)


def paths_at(root):
    return {kind:root/(kind+'.db') for kind in KINDS}


def validate(paths,original=None):
    """Check SQLite integrity, sidecar bindings, clocks, and cross-store revision references."""
    for path in paths.values():
        if not path.is_file() or path.is_symlink():
            raise ValueError('missing or unsafe database file')
        with closing(ro(path)) as c:
            if c.execute('PRAGMA integrity_check').fetchall()!=[('ok',)] or c.execute('PRAGMA foreign_key_check').fetchall():
                raise ValueError('database integrity check failed')
    with closing(ro(paths['source'])) as source:
        w=source.execute('SELECT COALESCE(MAX(accepted_watermark),0) FROM revisions').fetchone()[0]
        committed=source.execute("SELECT value FROM metadata WHERE key='current_watermark'").fetchone()
        if not committed or int(committed[0])!=w:
            raise ValueError('source committed watermark differs from revision history')
    bindings={}
    for kind,table,meta in (('catalog','annotation_events','catalog_meta'),('vectors','vectors','vector_meta')):
        with closing(ro(paths[kind])) as c:
            binding=c.execute(f"SELECT value FROM {meta} WHERE key='source_path'").fetchone()
            if not binding: raise ValueError('missing source binding')
            bindings[kind]=binding[0]
            c.execute('ATTACH DATABASE ? AS source',(paths['source'].resolve().as_uri()+'?mode=ro',))
            version='document_version' if kind=='catalog' else 'version'
            mismatch=c.execute(f"""SELECT COUNT(*) FROM {table} AS t LEFT JOIN source.revisions AS r
                ON r.document_id=t.document_id AND r.version=t.{version}
                WHERE r.document_id IS NULL OR r.tombstone!=0 OR r.accepted_watermark!=t.source_watermark
                      OR r.content_hash!=t.content_hash""").fetchone()[0]
            if mismatch: raise ValueError('sidecar references a missing or mismatched revision')
            if kind=='catalog':
                a=c.execute('SELECT COALESCE(MAX(annotation_watermark),0) FROM annotation_events').fetchone()[0]
    with closing(ro(paths['watches'])) as c:
        binding=c.execute("SELECT value FROM watch_meta WHERE key='binding'").fetchone()
        if not binding: raise ValueError('missing watch binding')
        watch_binding=json.loads(binding[0])
        if not isinstance(watch_binding,list) or len(watch_binding)!=2 or bindings['catalog']!=bindings['vectors'] or watch_binding[0]!=bindings['catalog']:
            raise ValueError('inconsistent sidecar bindings')
        if original and (bindings['catalog']!=str(original['source']) or watch_binding!=[str(original['source']),str(original['catalog'])]):
            raise ValueError('sidecar bound to different source or catalog')
        for table in ('jobs','published'):
            if c.execute(f'SELECT COUNT(*) FROM {table} WHERE w<0 OR w>? OR a<0 OR a>?',(w,a)).fetchone()[0]:
                raise ValueError('watch clock outside snapshot')
        for pw,pa,answer in c.execute('SELECT w,a,answer_json FROM published'):
            value=json.loads(answer)
            if (value.get('watermark'),value.get('annotation_watermark'))!=(pw,pa):
                raise ValueError('published answer clock mismatch')
    return {'source_watermark':w,'annotation_watermark':a}


def write_private_json(path,value):
    with os.fdopen(os.open(path,os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600),'w') as out:
        json.dump(value,out,indent=2,sort_keys=True)
        out.write('\n')


def backup(tenant,output):
    output=Path(output).resolve()
    paths={k:Path(tenant[k]).resolve() for k in KINDS}
    if any(not p.is_file() for p in paths.values()) or len(set(paths.values()))!=4:
        raise ValueError('four distinct initialized databases required')
    output.mkdir(mode=0o700,exist_ok=False)
    copies=paths_at(output)
    try:
        # Quiesce all services first. Reserved write locks then prevent another
        # ordinary SQLite writer from changing any store during the copy.
        with ExitStack() as stack:
            for path in paths.values():
                lock=stack.enter_context(closing(sqlite3.connect(path,timeout=2,isolation_level=None)))
                lock.execute('BEGIN IMMEDIATE')
                stack.callback(lock.rollback)
            validate(paths,original=tenant)
            for kind,path in paths.items():
                with closing(ro(path)) as source, closing(sqlite3.connect(copies[kind])) as dest:
                    source.backup(dest)
                copies[kind].chmod(0o600)
        clocks=validate(copies,original=tenant)
        report={'format':'inferra-local-backup-v1','tenant_id':tenant['tenant_id'],'clocks':clocks,
                'files':{k:{'sha256':sha(p),'bytes':p.stat().st_size} for k,p in copies.items()}}
        write_private_json(output/'manifest.json',report)
        return report
    except BaseException:
        shutil.rmtree(output)
        raise


def restore(snapshot,output):
    snapshot=Path(snapshot).resolve()
    output=Path(output).resolve()
    manifest_path=snapshot/'manifest.json'
    if not manifest_path.is_file() or manifest_path.is_symlink():
        raise ValueError('complete backup manifest required')
    manifest=json.loads(manifest_path.read_text())
    if manifest.get('format')!='inferra-local-backup-v1' or set(manifest.get('files',{}))!=set(KINDS):
        raise ValueError('unsupported backup manifest')
    copies=paths_at(snapshot)
    def verify_files(paths):
        for kind,path in paths.items():
            if not path.is_file() or path.is_symlink() or manifest['files'][kind]!={'sha256':sha(path),'bytes':path.stat().st_size}:
                raise ValueError('backup file digest/size mismatch')
    verify_files(copies)
    if validate(copies)!=manifest.get('clocks'):
        raise ValueError('backup clocks differ from manifest')
    output.mkdir(mode=0o700,exist_ok=False)
    restored=paths_at(output)
    try:
        for kind,path in restored.items():
            shutil.copyfile(copies[kind],path); path.chmod(0o600)
        verify_files(restored)
        with closing(sqlite3.connect(restored['catalog'])) as c, c:
            c.execute("UPDATE catalog_meta SET value=? WHERE key='source_path'",(str(restored['source']),))
        with closing(sqlite3.connect(restored['vectors'])) as c, c:
            c.execute("UPDATE vector_meta SET value=? WHERE key='source_path'",(str(restored['source']),))
        with closing(sqlite3.connect(restored['watches'])) as c, c:
            c.execute("UPDATE watch_meta SET value=? WHERE key='binding'",(canonical([str(restored['source']),str(restored['catalog'])]),))
            # A restored instance never honors old in-flight lease tokens.
            c.execute("""UPDATE jobs SET state=CASE WHEN attempts>=5 THEN 'dead' ELSE 'pending' END,
                available_at=0,lease_until=NULL,lease_token=NULL,last_error='lease invalidated by restore' WHERE state='leased'""")
        token=secrets.token_urlsafe(48)
        entry={'tenant_id':manifest['tenant_id'],'token_sha256':hashlib.sha256(token.encode()).hexdigest(),
               **{k:str(p) for k,p in restored.items()}}
        Config([entry])
        if validate(restored,original=restored)!=manifest['clocks']:
            raise ValueError('restored clocks differ')
        write_private_json(output/'config.json',{'tenants':[entry]})
        return token
    except BaseException:
        shutil.rmtree(output)
        raise


def main():
    p=argparse.ArgumentParser(description=__doc__)
    sub=p.add_subparsers(dest='command',required=True)
    b=sub.add_parser('backup')
    b.add_argument('--config',type=Path,required=True); b.add_argument('--tenant',required=True)
    b.add_argument('--output',type=Path,required=True)
    r=sub.add_parser('restore')
    r.add_argument('--snapshot',type=Path,required=True); r.add_argument('--output',type=Path,required=True)
    a=p.parse_args()
    if a.command=='backup':
        config=Config(json.loads(a.config.read_text())['tenants'])
        tenant=next((t for t in config.tenants if t['tenant_id']==a.tenant),None)
        if tenant is None: p.error('unknown tenant')
        print(json.dumps(backup(tenant,a.output),indent=2))
    else:
        print(restore(a.snapshot,a.output))

if __name__=='__main__':
    main()
