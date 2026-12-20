"""Rank fusion only; approximate ranked results are not verified typed facts."""
from __future__ import annotations

from generic.catalog import integer, nonempty


def reciprocal_rank_fusion(lexical,dense,*,top_k=10,k=60):
    integer(top_k,"top_k",1)
    integer(k,"RRF constant",1)
    if top_k>1000:
        raise ValueError("top_k exceeds limit")
    scores={}
    for source,hits in (("lexical",lexical),("dense",dense)):
        seen=set()
        for rank,hit in enumerate(hits,1):
            doc=nonempty(hit.get("document_id"),"document id")
            version=integer(hit.get("version"),"document version",1)
            if doc in seen:
                raise ValueError("duplicate document in source ranking")
            seen.add(doc)
            if doc in scores and scores[doc]["version"]!=version:
                raise ValueError("rankings reference different revisions")
            row=scores.setdefault(doc,{"document_id":doc,"version":version,"score":0.0,"ranks":{}})
            row["ranks"][source]=rank
            row["score"]+=1/(k+rank)
    return sorted(scores.values(),key=lambda row:(-row["score"],row["document_id"]))[:top_k]


def fuse_snapshot_response(catalog, lexical, dense, *, top_k=10):
    """Join an explicit-watermark response from the same trusted local Rust DB."""
    watermark=integer(dense.get("watermark"),"dense watermark")
    if lexical.get("watermark") != watermark:
        raise ValueError("lexical and dense snapshots differ")
    visible=catalog.visible_versions(watermark)
    if lexical.get("total_live_documents") != len(visible):
        raise ValueError("lexical snapshot's document count differs from source DB")
    for h in [*lexical["hits"],*dense["hits"]]:
        if visible.get(h["document_id"]) != h["version"]:
            raise ValueError("ranked result is not visible at requested snapshot")
    scope=dense.get("document_ids")
    if scope is not None:
        scope=set(scope)
        lex=[hit for hit in lexical["hits"] if hit["document_id"] in scope]
    else:
        lex=lexical["hits"]
    hits=reciprocal_rank_fusion(lex,dense["hits"],top_k=top_k)
    return {"watermark":watermark,"dense_coverage":dense["coverage"],
            "snapshot_hash":dense["snapshot_hash"],"model_fingerprint":dense["model_fingerprint"],
            "scope":dense.get("document_ids"),"ranker":"rrf",
            "lexical_scope_filtered_after_candidate_retrieval":scope is not None,
            "hits":hits}
