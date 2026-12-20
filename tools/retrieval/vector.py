"""Immutable model/version-bound dense vectors over exact Rust-engine snapshots."""
from __future__ import annotations

import dataclasses
import hashlib
import json
import math
import re
import sqlite3
import struct
from pathlib import Path

from generic.catalog import canonical, digest, integer, nonempty, transaction


class MissingVectors(ValueError):
    pass


@dataclasses.dataclass(frozen=True)
class ModelSpec:
    repository: str
    revision: str
    dimension: int
    pooling: str
    normalization: str

    def __post_init__(self):
        nonempty(self.repository, "model repository")
        if not isinstance(self.revision,str) or not re.fullmatch(r"[0-9a-f]{40}",self.revision):
            raise ValueError("pin a 40-character immutable model revision")
        integer(self.dimension, "model dimension", 1)
        if self.dimension > 4096 or self.pooling not in ("mean","cls","manual") or self.normalization != "l2":
            raise ValueError("unsupported model dimension/pooling/normalization")

    @property
    def fingerprint(self):
        return digest(dataclasses.asdict(self))


def normalized(vector, dim):
    if not isinstance(vector,(tuple,list)) or len(vector) != dim:
        raise ValueError("vector dimension mismatch")
    if any(type(x) not in (int,float) or not math.isfinite(x) for x in vector):
        raise ValueError("vectors must have finite numeric coordinates")
    peak = max(abs(x) for x in vector)
    if not peak:
        raise ValueError("zero vector has no cosine similarity")
    scaled = [x/peak for x in vector]
    norm = math.sqrt(math.fsum(x*x for x in scaled))
    return tuple((x/norm) if x else 0.0 for x in scaled)


def packed(vector):
    return struct.pack(f"<{len(vector)}d",*vector)


def cosine(query,vector):
    return max(-1.0,min(1.0,math.fsum(a*b for a,b in zip(query,vector,strict=True))))


class VectorCatalog:
    def __init__(self,source:Path,catalog:Path):
        source,catalog=Path(source).resolve(),Path(catalog).resolve()
        if not source.is_file() or source == catalog:
            raise ValueError("distinct existing Inferra source database required")
        self.source=sqlite3.connect(source.as_uri()+"?mode=ro",uri=True,isolation_level=None)
        self.db=sqlite3.connect(catalog,isolation_level=None)
        self.source.row_factory=self.db.row_factory=sqlite3.Row
        self.db.execute("PRAGMA foreign_keys=ON")
        self.db.executescript("""
            CREATE TABLE IF NOT EXISTS vector_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS vector_models(fingerprint TEXT PRIMARY KEY,spec_json TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS vectors(
                model TEXT NOT NULL REFERENCES vector_models(fingerprint),
                document_id TEXT NOT NULL, version INTEGER NOT NULL,
                source_watermark INTEGER NOT NULL, content_hash TEXT NOT NULL,
                coordinates BLOB NOT NULL, vector_hash TEXT NOT NULL,
                PRIMARY KEY(model,document_id,version));
        """)
        with transaction(self.db,True):
            found=self.db.execute("SELECT value FROM vector_meta WHERE key='source_path'").fetchone()
            if found and found["value"] != str(source):
                raise ValueError("vector catalog cannot be rebound")
            self.db.execute("INSERT OR IGNORE INTO vector_meta VALUES('source_path',?)",(str(source),))

    def close(self):
        self.source.close()
        self.db.close()

    def register_model(self,model:ModelSpec):
        with transaction(self.db,True):
            self.db.execute("INSERT OR IGNORE INTO vector_models VALUES(?,?)",
                            (model.fingerprint,canonical(dataclasses.asdict(model))))
        return model.fingerprint

    def _model(self,model):
        row=self.db.execute("SELECT spec_json FROM vector_models WHERE fingerprint=?",(model,)).fetchone()
        if not row:
            raise ValueError("unknown model fingerprint")
        spec=ModelSpec(**json.loads(row["spec_json"]))
        if spec.fingerprint != model:
            raise ValueError("model fingerprint mismatch")
        return spec

    @staticmethod
    def _verify_source(row):
        if hashlib.sha256(row["content"].encode("utf-8")).hexdigest() != row["content_hash"]:
            raise ValueError("source content hash mismatch")

    def put(self,model,document_id,version,vector):
        nonempty(document_id,"document id")
        integer(version,"document version",1)
        with transaction(self.source),transaction(self.db,True):
            spec=self._model(model)
            body=packed(normalized(vector,spec.dimension))
            vector_hash=hashlib.sha256(body).hexdigest()
            row=self.source.execute("""SELECT document_id,version,content,content_hash,accepted_watermark,tombstone
                FROM revisions WHERE document_id=? AND version=?""",(document_id,version)).fetchone()
            if row is None or row["tombstone"]:
                raise ValueError("vector must reference non-tombstoned source revision")
            self._verify_source(row)
            old=self.db.execute("SELECT * FROM vectors WHERE model=? AND document_id=? AND version=?",
                                (model,document_id,version)).fetchone()
            if old:
                if (old["source_watermark"] != row["accepted_watermark"] or old["content_hash"] != row["content_hash"]
                        or old["vector_hash"] != vector_hash or old["coordinates"] != body):
                    raise ValueError("conflicting vector for immutable model/revision identity")
                return False
            self.db.execute("INSERT INTO vectors VALUES(?,?,?,?,?,?,?)",
                (model,document_id,version,row["accepted_watermark"],row["content_hash"],body,vector_hash))
            return True

    def visible_versions(self, watermark):
        integer(watermark,"watermark")
        with transaction(self.source):
            maximum=self.source.execute("SELECT COALESCE(MAX(accepted_watermark),0) FROM revisions").fetchone()[0]
            if watermark>maximum:
                raise ValueError("future watermark")
            return {r["document_id"]:r["version"] for r in self.source.execute("""WITH ranked AS (
                SELECT document_id,version,tombstone,ROW_NUMBER() OVER(PARTITION BY document_id
                ORDER BY accepted_watermark DESC) AS rn FROM revisions WHERE accepted_watermark<=?)
                SELECT document_id,version FROM ranked WHERE rn=1 AND tombstone=0""",(watermark,))}

    def search(self,model,query_vector,*,watermark,top_k=10,require_complete=True,document_ids=None,
               backend="exact",hnsw_m=16,hnsw_ef_construction=100,hnsw_ef_search=64):
        integer(watermark,"watermark")
        integer(top_k,"top_k",1)
        if top_k > 1000 or backend not in ("exact","hnsw"):
            raise ValueError("invalid top_k or retrieval backend")
        if document_ids is not None:
            if not isinstance(document_ids,list) or len(document_ids)>10000:
                raise ValueError("invalid explicit document scope")
            document_ids=sorted(set(nonempty(x,"document id") for x in document_ids))
        scope=set(document_ids) if document_ids is not None else None
        with transaction(self.source),transaction(self.db):
            maximum=self.source.execute("SELECT COALESCE(MAX(accepted_watermark),0) FROM revisions").fetchone()[0]
            if watermark > maximum:
                raise ValueError("future watermark")
            spec=self._model(model)
            query=normalized(query_vector,spec.dimension)
            rows=self.source.execute("""WITH ranked AS (
                SELECT *,ROW_NUMBER() OVER(PARTITION BY document_id ORDER BY accepted_watermark DESC) AS rn
                FROM revisions WHERE accepted_watermark<=?)
                SELECT document_id,version,accepted_watermark,content_hash,content FROM ranked
                WHERE rn=1 AND tombstone=0 ORDER BY document_id""",(watermark,))
            available,missing,identity=[],[],[]
            for row in rows:
                doc=row["document_id"]
                if scope is not None and doc not in scope:
                    continue
                self._verify_source(row)
                vec=self.db.execute("SELECT * FROM vectors WHERE model=? AND document_id=? AND version=?",
                                    (model,doc,row["version"])).fetchone()
                base={"document_id":doc,"version":row["version"],"source_watermark":row["accepted_watermark"],
                      "content_hash":row["content_hash"]}
                if vec is None:
                    missing.append(doc)
                    identity.append([base,None])
                    continue
                raw=vec["coordinates"]
                if (vec["source_watermark"] != row["accepted_watermark"] or vec["content_hash"] != row["content_hash"]
                        or len(raw)!=8*spec.dimension or hashlib.sha256(raw).hexdigest()!=vec["vector_hash"]):
                    raise ValueError("vector/source identity or checksum mismatch")
                coords=struct.unpack(f"<{spec.dimension}d",raw)
                if any(not math.isfinite(x) for x in coords) or not math.isclose(math.fsum(x*x for x in coords),1,abs_tol=1e-10):
                    raise ValueError("invalid stored vector normalization")
                available.append((base,coords))
                identity.append([base,vec["vector_hash"]])
            if missing and require_complete:
                raise MissingVectors(f"missing current-revision vectors for {len(missing)} documents")
            if backend=="hnsw" and missing:
                raise MissingVectors("HNSW generation requires complete snapshot coverage; use explicitly partial exact retrieval")
            candidates=list(range(len(available)))
            if backend=="hnsw" and available:
                candidates=self._hnsw_candidates(available,query,top_k,spec.dimension,
                                                 hnsw_m,hnsw_ef_construction,hnsw_ef_search)
            hits=[{**available[i][0],"score":cosine(query,available[i][1])} for i in candidates]
            hits.sort(key=lambda h:(-h["score"],h["document_id"],h["version"]))
            return {"model_fingerprint":model,"watermark":watermark,"document_ids":document_ids,
                    "snapshot_hash":digest([model,watermark,document_ids,identity]),
                    "backend":backend,"coverage":"complete" if not missing else "partial",
                    "live_documents":len(available)+len(missing),"indexed_documents":len(available),
                    "missing_documents":missing,"hits":hits[:top_k]}

    @staticmethod
    def _hnsw_candidates(available,query,top_k,dimension,m,construction,search):
        if not (4<=m<=64 and m<=construction<=1000 and 1<=search<=1000):
            raise ValueError("invalid HNSW configuration")
        try:
            import hnswlib
            import numpy as np
        except ImportError as exc:
            raise ValueError("HNSW requires optional pinned hnswlib/numpy dependencies") from exc
        count=len(available)
        k=min(count,max(top_k,min(top_k*4,1000)))
        index=hnswlib.Index(space="cosine",dim=dimension)
        index.init_index(max_elements=count,ef_construction=construction,M=m,random_seed=2026)
        index.set_num_threads(1)
        index.add_items(np.asarray([coords for _,coords in available],dtype=np.float32),np.arange(count))
        index.set_ef(max(search,k))
        labels,_=index.knn_query(np.asarray([query],dtype=np.float32),k=k)
        return [int(label) for label in labels[0]]
