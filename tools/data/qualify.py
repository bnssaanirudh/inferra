"""Bounded live source acquisition and actual Rust replay; no raw artifact publication."""
from __future__ import annotations
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

from .acquire import JsonFetcher
from .edgar import acquire_issuer
from .manifest import Manifest
from .replay_real import plan_replay, write_jsonl, current_watermark
from .wikimedia import acquire_page, acquire_snapshot_pages

WIKI_TITLES = ("SQLite", "Information retrieval", "PostgreSQL", "Database",
               "Search engine", "Apache Lucene", "Machine learning",
               "Data mining", "Computer science", "Natural language processing")
EXPANSION_STARTS=("Algorithm","Biology","Computer","Database","Economics","Information","Machine",
                  "Mathematics","Physics","Software","Statistics","Technology","Engineering",
                  "Chemistry","Geography","History","Medicine","Network","Telecommunication")
CIKS = ("320193", "789019", "1652044", "1018724", "1045810")
PROJECT_AGENT = "Inferra research (https://github.com/bnssaanirudh/inferra)"


def summarize(manifest):
    records=manifest.records()
    keyed={}
    by_family={}
    for row in records:
        manifest.content(row)
        family,doc,rev=(row[k] for k in ('source_family','stable_document_id','external_revision_id'))
        key=(family,doc,rev)
        if key in keyed:
            raise ValueError('duplicate manifest identity')
        keyed[key]=row
        by_family.setdefault(family,{'records':0,'documents':set(),'parent_linked_events':0,'content_changed_events':0})
        by_family[family]['records']+=1
        by_family[family]['documents'].add(doc)
    for (family,doc,rev),row in keyed.items():
        parent=keyed.get((family,doc,row['previous_revision_id']))
        if parent is not None:
            if parent is row:
                raise ValueError('self-parent revision')
            by_family[family]['parent_linked_events']+=1
            by_family[family]['content_changed_events']+=parent['content_sha256']!=row['content_sha256']
    for values in by_family.values():
        values['distinct_documents']=len(values.pop('documents'))
    total_docs=sum(v['distinct_documents'] for v in by_family.values())
    events=sum(v['parent_linked_events'] for v in by_family.values())
    return dict(verified_records=len(records),distinct_documents=total_docs,parent_linked_events=events,
                content_changed_events=sum(v['content_changed_events'] for v in by_family.values()),
                by_family=by_family,manifest_error_count=len(manifest.errors()),
                gate_1000_documents_100_events=total_docs>=1000 and events>=100)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--workspace',type=Path,required=True)
    p.add_argument('--evidence',type=Path,required=True)
    p.add_argument('--binary',type=Path,required=True)
    p.add_argument('--wiki-revisions',type=int,default=12)
    p.add_argument('--target-documents',type=int,default=10)
    args=p.parse_args()
    if not 10<=args.target_documents<=1000:
        p.error('target-documents must be 10..1000')
    if not 2<=args.wiki_revisions<=25:
        p.error('bounded live qualification requires 2..25 revisions per page')
    args.workspace.mkdir(parents=True,exist_ok=False)
    args.evidence.mkdir(parents=True,exist_ok=False)
    manifest=Manifest(args.workspace/'sources')
    failures=[]
    wiki=JsonFetcher(args.workspace/'wiki-cache',PROJECT_AGENT,retries=0,timeout=12)
    contact=os.environ.get('INFERRA_SEC_CONTACT')
    sec=JsonFetcher(args.workspace/'sec-cache','Inferra research ('+contact+')',retries=0,timeout=12) if contact else None
    for family,values,adapter,fetch in (('wikimedia',WIKI_TITLES,acquire_page,wiki),
                                         ('edgar',CIKS,acquire_issuer,sec)):
        if fetch is None:
            failures.append({'family':family,'status':'contact_not_configured'})
            continue
        for value in values:
            try:
                adapter(manifest,fetch,value,args.wiki_revisions)
            except (ValueError,KeyError,OSError) as exc:
                failures.append({'family':family,'identity':value,'status':type(exc).__name__})
    initial=summarize(manifest)
    sample=initial['by_family'].get('wikimedia',{})
    sample_gate=(sample.get('distinct_documents',0)==len(WIKI_TITLES) and sample.get('parent_linked_events',0)>=100)
    if args.target_documents>10:
        for start in EXPANSION_STARTS:
            count=len({(r['source_family'],r['stable_document_id']) for r in manifest.records()})
            if count>=args.target_documents: break
            try:
                acquire_snapshot_pages(manifest,wiki,start,min(100,args.target_documents-count),max_requests=30)
            except (ValueError,KeyError,OSError) as exc:
                failures.append({'family':'wikimedia','identity':start,'status':type(exc).__name__})
    result=summarize(manifest)
    result['acquisition_failures']=failures
    result['source_scope']='public lexical revisions and SEC filing metadata only; not manually adjudicated'
    result['actual_replay']=False
    replay=plan_replay(manifest,True)
    result['planned_mutations']=len(replay['mutations'])
    result['skipped_replay']=len(replay['skipped'])
    if replay['mutations']:
        workload=args.workspace/'mutations.jsonl'
        write_jsonl(workload,replay['mutations'])
        db=args.workspace/'source.db'
        command=[str(args.binary.resolve()),'replay','--db',str(db.resolve()),'--workload',str(workload.resolve())]
        try:
            with (args.workspace/'replay.log').open('w') as log:
                subprocess.run(command,check=True,stdout=log,stderr=log)
                first=current_watermark(db)
                subprocess.run(command,check=True,stdout=log,stderr=log)
                second=current_watermark(db)
            result.update(actual_replay=True,first_watermark=first,retry_watermark=second)
        except (OSError,subprocess.CalledProcessError):
            result['replay_error']='engine execution failed'
        write_jsonl(args.evidence/'revision_mapping.jsonl',replay['mapping'])
    manifest_file=manifest.root/'manifest.jsonl'
    if manifest_file.exists():
        result['manifest_sha256']=hashlib.sha256(manifest_file.read_bytes()).hexdigest()
    result['sample_wiki_gate']=sample_gate
    result['replayed_distinct_documents']=len({m['document_id'] for m in replay['mapping']})
    result['target_documents']=args.target_documents
    result['target_documents_gate']=result['replayed_distinct_documents']>=args.target_documents
    result['replay_gate']=result.get('actual_replay') and result.get('first_watermark')==result['planned_mutations']==result.get('retry_watermark')
    (args.evidence/'source-report.json').write_text(json.dumps(result,indent=2,sort_keys=True))
    print(json.dumps(result,indent=2,sort_keys=True))
    return int(not (result['sample_wiki_gate'] and result['replay_gate'] and result['target_documents_gate']))

if __name__=='__main__':
    raise SystemExit(main())
