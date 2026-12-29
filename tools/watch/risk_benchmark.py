"""Exploratory lexical answer-change policy experiment on actual revision pairs.

Automatic token-membership labels are not manually reviewed semantic facts.
The learned policy is NEVER used to certify or publish an exact answer.
"""
from __future__ import annotations
import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import re

from data.manifest import Manifest

FIXED_TERMS=('database','retrieval','model','algorithm','software','hardware','information','machine',
             'learning','data','system','science','computer','index','storage','query','network','research',
             'document','search','text','language','performance','security','training','testing','python',
             'memory','analysis','implementation','evaluation','architecture','application','framework')


def hashed(value):
    return hashlib.sha256(('inferra-risk-split-17:'+str(value)).encode()).hexdigest()


def grouped_split(ids):
    unique=sorted(set(ids),key=hashed)
    if len(unique)<5: raise ValueError('at least five independent document histories required')
    n=len(unique); train=max(1,int(n*.6)); dev=max(1,int(n*.2))
    return {'train':unique[:train],'dev':unique[train:train+dev],'test':unique[train+dev:]}


def tokens(text):
    return set(re.findall(r'[a-z][a-z0-9]{2,}',text.lower()))


def feature_row(doc,event,old_id,new_id,term,old_words,new_words,old_prefix,new_prefix,delta,same):
    old=term in old_words; new=term in new_words
    return dict(document_id=doc,event_index=event,old_revision_id=old_id,new_revision_id=new_id,term=term,
                old_member=old,changed=old!=new,feature=(old,(term in old_prefix)!=(term in new_prefix),delta,same))


def features(old,new):
    ratio=abs(len(new)-len(old))/max(1,len(old))
    delta=0 if ratio==0 else 1 if ratio<.01 else 2 if ratio<.05 else 3
    return tokens(old),tokens(new),tokens(old[:4096]),tokens(new[:4096]),delta,old==new


def label_pair(doc,event,old_id,new_id,old,new,term):
    return feature_row(doc,event,old_id,new_id,term,*features(old,new))


def fit_risk(rows):
    bins=defaultdict(lambda:[0,0])
    for row in rows:
        counts=bins[tuple(row['feature'])]
        counts[0]+=1;counts[1]+=int(row['changed'])
    return dict(bins)


def score(model,row):
    counts=model.get(tuple(row['feature']))
    if counts is None: return 1.0  # unseen features conservatively refresh
    return (counts[1]+1)/(counts[0]+2)  # Laplace-smoothed empirical probability


def evaluate_policy(rows,decide):
    if not rows:raise ValueError('no evaluated query-events')
    total=changes=misses=refreshes=unnecessary=0
    for row in rows:
        total+=1; positive=row['changed']; refresh=bool(decide(row))
        changes+=positive;refreshes+=refresh
        misses+=positive and not refresh;unnecessary+=refresh and not positive
    return dict(query_events=total,changed_query_events=changes,refreshes=refreshes,
                missed_changes=misses,unnecessary_refreshes=unnecessary,
                change_recall=(changes-misses)/changes if changes else None,
                missed_change_fraction=misses/changes if changes else None,
                omitted_refresh_fraction=(total-refreshes)/total)


def select_threshold(model,dev):
    if not any(r['changed'] for r in dev): return 0.0
    candidates=sorted({0.0,*[score(model,r) for r in dev]})
    valid=[(evaluate_policy(dev,lambda r:score(model,r)>=t)['refreshes'], -t) for t in candidates
           if evaluate_policy(dev,lambda r:score(model,r)>=t)['missed_changes']==0]
    return -min(valid)[1]


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--manifest-root',type=Path,required=True)
    p.add_argument('--evidence',type=Path,required=True)
    args=p.parse_args();args.evidence.mkdir(parents=True,exist_ok=False)
    manifest=Manifest(args.manifest_root)
    histories=defaultdict(list)
    for row in manifest.records():
        if row['source_family']=='wikimedia':
            histories[row['stable_document_id']].append((row,manifest.content(row)))
    histories={doc:rs for doc,rs in histories.items() if len(rs)>1}
    split=grouped_split(list(histories))
    # Only training revisions contribute data-selected shared vocabulary.
    train_changed=set()
    for doc in split['train']:
        for (_,old),(_,new) in zip(histories[doc],histories[doc][1:]):
            train_changed.update(tokens(old)^tokens(new))
    shared=set(FIXED_TERMS)|set(sorted(train_changed,key=hashed)[:128])
    data={};edge_counts={};group_counts={}
    for name,ids in split.items():
        rows=[];edges=0
        for doc in ids:
            revisions=histories[doc]
            # Anchor terms were available before the first evaluated revision;
            # sample rare words from that anchor without using future labels.
            anchor_words=Counter(re.findall(r'[a-z][a-z0-9]{2,}',revisions[0][1].lower()))
            anchor_terms=sorted((w for w,c in anchor_words.items() if c==1),key=hashed)[:64]
            terms=sorted(shared|set(anchor_terms))
            for event,((old_record,old),(new_record,new)) in enumerate(zip(revisions,revisions[1:]),1):
                if new_record['previous_revision_id']!=old_record['external_revision_id']: continue
                edges+=1;fts=features(old,new)
                for term in terms:
                    rows.append(feature_row(doc,event,old_record['external_revision_id'],
                        new_record['external_revision_id'],term,*fts))
        data[name]=rows;edge_counts[name]=edges;group_counts[name]=len(ids)
    if sum(edge_counts.values())<100:raise ValueError('less than 100 verified parent-linked actual revision events')
    model=fit_risk(data['train']);threshold=select_threshold(model,data['dev'])
    test=data['test']
    policies={'full_refresh':lambda r:True,'citation_only':lambda r:r['old_member'],
              'periodic_three_events':lambda r:r['event_index']%3==0,
              'learned_risk':lambda r:score(model,r)>=threshold,
              'oracle_lower_bound':lambda r:r['changed']}
    results={key:evaluate_policy(test,policy) for key,policy in policies.items()}
    risk=results['learned_risk'];dev=evaluate_policy(data['dev'],lambda r:score(model,r)>=threshold)
    qualified=(risk['changed_query_events']>0 and dev['changed_query_events']>0 and
               risk['missed_changes']==0 and risk['omitted_refresh_fraction']>=.2)
    result={'labels':'automatic ASCII word-membership change, not semantic or human-adjudicated labels',
            'split_by_document':split,'actual_parent_edges':edge_counts,'group_counts':group_counts,
            'train_query_events':len(data['train']),'development':dev,'threshold_frozen_from_development':threshold,
            'held_out':results,'held_out_brier':sum((score(model,r)-int(r['changed']))**2 for r in test)/len(test),
            'model_bins':[dict(feature=list(k),examples=v[0],positive=v[1]) for k,v in sorted(model.items())],
            'matched_zero_miss_20pct_refresh_count_target_met':qualified,
            'manifest_sha256':hashlib.sha256((manifest.root/'manifest.jsonl').read_bytes()).hexdigest(),
            'limitations':['Small convenience cohort, only two held-out page groups in the default profile.',
                           'Refresh counts, not matched wall-time or production cost; no cumulative stale exposure.',
                           'Oracle lower bound computes the full label, not a cheap implementable policy.',
                           'No semantic labels or production deployment; conservative refresh remains default.']}
    (args.evidence/'risk-report.json').write_text(json.dumps(result,indent=2,sort_keys=True))
    with (args.evidence/'held-out-label-index.jsonl').open('w') as out:
        for row in test:
            if row['changed']:
                out.write(json.dumps({k:row[k] for k in ('document_id','old_revision_id','new_revision_id','term','old_member','changed')})+'\n')
    print(json.dumps(result,indent=2,sort_keys=True))
    return 0  # A valid negative experiment is still a successful execution.

if __name__=='__main__':
    raise SystemExit(main())
