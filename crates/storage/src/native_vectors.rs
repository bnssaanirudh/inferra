//! Exact snapshot-aware native dense retrieval. Embeddings come from a trusted
//! external worker; the store verifies revision identity and numeric integrity,
//! not model inference semantics. All durable state uses the source SQLite DB.
use inferra_core::{sha256_hex, validate_non_empty_id, MAX_ID_LEN, MAX_TOP_K};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use crate::{committed_watermark_tx, Storage, StorageError};

const MAX_MODELS: i64 = 16;
const MAX_DIMENSION: usize = 4096;
const MAX_PENDING: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSpec {
    pub repository: String,
    pub revision: String,
    pub dimension: usize,
    pub pooling: String,
    pub normalization: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ModelReceipt {
    pub fingerprint: String,
    pub created: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingInput {
    pub model: String,
    pub document_id: String,
    pub version: i64,
    pub content_hash: String,
    pub vector: Vec<f32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EmbeddingReceipt {
    pub embedding_watermark: i64,
    pub vector_hash: String,
    pub deduplicated: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingRequest {
    pub model: String,
    #[serde(default)]
    pub after_revision_id: i64,
    pub limit: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EmbeddingJob {
    pub revision_id: i64,
    pub document_id: String,
    pub version: i64,
    pub watermark: i64,
    pub content_hash: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobContentRequest {
    pub model: String,
    pub revision_id: i64,
}

#[derive(Debug, Serialize)]
pub struct JobContent {
    pub job: EmbeddingJob,
    pub content: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DenseSearchRequest {
    pub model: String,
    pub watermark: i64,
    pub embedding_watermark: Option<i64>,
    pub query_vector: Vec<f32>,
    pub top_k: usize,
    #[serde(default)]
    pub allow_partial: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DenseHit {
    pub document_id: String,
    pub version: i64,
    pub watermark: i64,
    pub content_hash: String,
    pub score: f64,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct DenseSearchResponse {
    pub model: String,
    pub watermark: i64,
    pub embedding_watermark: i64,
    pub total_live_documents: usize,
    pub indexed_documents: usize,
    pub missing_count: usize,
    pub missing_sample: Vec<String>,
    pub hits: Vec<DenseHit>,
}

fn invalid(message: &str) -> StorageError {
    StorageError::validation("INVALID_EMBEDDING_REQUEST", message)
}

fn validate_spec(spec: &ModelSpec) -> Result<(), StorageError> {
    validate_non_empty_id("repository", &spec.repository, MAX_ID_LEN)?;
    if spec.revision.len() != 40
        || !spec
            .revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !(1..=MAX_DIMENSION).contains(&spec.dimension)
        || !matches!(spec.pooling.as_str(), "mean" | "cls" | "manual")
        || spec.normalization != "l2"
    {
        return Err(invalid("model requires a lowercase 40-hex revision, dimension 1..4096, known pooling and l2 normalization"));
    }
    Ok(())
}

fn load_model(tx: &Transaction<'_>, fingerprint: &str) -> Result<ModelSpec, StorageError> {
    let stored: Option<String> = tx
        .query_row(
            "SELECT spec_json FROM native_embedding_models WHERE fingerprint=?1",
            [fingerprint],
            |r| r.get(0),
        )
        .optional()?;
    let json = stored
        .ok_or_else(|| StorageError::not_found("MODEL_NOT_FOUND", "unknown embedding model"))?;
    if sha256_hex(json.as_bytes()) != fingerprint {
        return Err(StorageError::Internal("model fingerprint mismatch".into()));
    }
    let model: ModelSpec = serde_json::from_str(&json)
        .map_err(|_| StorageError::Internal("invalid stored model".into()))?;
    validate_spec(&model)?;
    Ok(model)
}

fn vector_norm(vector: &[f32], dimension: usize) -> Result<f64, StorageError> {
    if vector.len() != dimension || vector.iter().any(|v| !v.is_finite()) {
        return Err(invalid("vector dimension or finiteness mismatch"));
    }
    let norm = vector
        .iter()
        .map(|&v| f64::from(v).powi(2))
        .sum::<f64>()
        .sqrt();
    if (norm - 1.0).abs() > 1e-4 {
        return Err(invalid("vector must be L2 normalized"));
    }
    Ok(norm)
}

fn encode(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn decode(bytes: &[u8], dimension: usize) -> Result<Vec<f32>, StorageError> {
    if bytes.len() != dimension * 4 {
        return Err(StorageError::Internal(
            "stored vector dimension mismatch".into(),
        ));
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect())
}

fn job_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<EmbeddingJob> {
    Ok(EmbeddingJob {
        revision_id: r.get(0)?,
        document_id: r.get(1)?,
        version: r.get(2)?,
        watermark: r.get(3)?,
        content_hash: r.get(4)?,
    })
}

impl Storage {
    pub fn register_embedding_model(&self, spec: ModelSpec) -> Result<ModelReceipt, StorageError> {
        validate_spec(&spec)?;
        let json =
            serde_json::to_string(&spec).map_err(|_| invalid("model serialization failed"))?;
        let fingerprint = sha256_hex(json.as_bytes());
        self.with_write_tx(|tx, _| {
            let prior: Option<String> = tx
                .query_row(
                    "SELECT spec_json FROM native_embedding_models WHERE fingerprint=?1",
                    [&fingerprint],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(prior) = prior {
                if prior != json {
                    return Err(StorageError::Internal("model fingerprint collision".into()));
                }
                return Ok(ModelReceipt {
                    fingerprint,
                    created: false,
                });
            }
            let count: i64 =
                tx.query_row("SELECT COUNT(*) FROM native_embedding_models", [], |r| {
                    r.get(0)
                })?;
            if count >= MAX_MODELS {
                return Err(StorageError::conflict(
                    "MODEL_LIMIT",
                    "model capacity reached",
                ));
            }
            tx.execute(
                "INSERT INTO native_embedding_models VALUES (?1,?2)",
                params![fingerprint, json],
            )?;
            tx.execute(
                "INSERT INTO native_embedding_jobs(model,revision_id)
                 SELECT ?1,revision_id FROM revisions WHERE tombstone=0",
                [&fingerprint],
            )?;
            Ok(ModelReceipt {
                fingerprint,
                created: true,
            })
        })
    }

    pub fn pending_embeddings(
        &self,
        req: PendingRequest,
    ) -> Result<Vec<EmbeddingJob>, StorageError> {
        if req.after_revision_id < 0 || !(1..=MAX_PENDING).contains(&req.limit) {
            return Err(invalid("pending job cursor/limit invalid"));
        }
        self.with_read_tx(|tx| {
            load_model(tx, &req.model)?;
            let mut stmt = tx.prepare(
                "SELECT r.revision_id,r.document_id,r.version,r.accepted_watermark,r.content_hash
                 FROM native_embedding_jobs j JOIN revisions r ON r.revision_id=j.revision_id
                 LEFT JOIN native_embeddings e ON e.model=j.model AND e.revision_id=j.revision_id
                 WHERE j.model=?1 AND j.revision_id>?2 AND e.embedding_id IS NULL
                 ORDER BY j.revision_id LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![req.model, req.after_revision_id, req.limit as i64],
                job_row,
            )?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub fn embedding_job_content(
        &self,
        req: JobContentRequest,
    ) -> Result<JobContent, StorageError> {
        self.with_read_tx(|tx| {
            load_model(tx, &req.model)?;
            let item = tx.query_row(
                "SELECT r.revision_id,r.document_id,r.version,r.accepted_watermark,r.content_hash,r.content
                 FROM native_embedding_jobs j JOIN revisions r ON r.revision_id=j.revision_id
                 WHERE j.model=?1 AND j.revision_id=?2",params![req.model,req.revision_id],
                |r| Ok(JobContent {job:job_row(r)?,content:r.get(5)?}),
            ).optional()?.ok_or_else(|| StorageError::not_found("JOB_NOT_FOUND", "unknown embedding job"))?;
            if sha256_hex(item.content.as_bytes()) != item.job.content_hash {
                return Err(StorageError::Internal("source content hash mismatch".into()));
            }
            Ok(item)
        })
    }

    pub fn put_embedding(&self, req: EmbeddingInput) -> Result<EmbeddingReceipt, StorageError> {
        self.with_write_tx(|tx, _| {
            let model = load_model(tx, &req.model)?;
            vector_norm(&req.vector, model.dimension)?;
            let vector = encode(&req.vector);
            let hash = sha256_hex(&vector);
            let (rev, content_hash, content): (i64, String, String) = tx.query_row(
                "SELECT r.revision_id,r.content_hash,r.content
                 FROM native_embedding_jobs j JOIN revisions r ON r.revision_id=j.revision_id
                 WHERE j.model=?1 AND r.document_id=?2 AND r.version=?3 AND r.tombstone=0",
                params![req.model,req.document_id,req.version], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
            ).optional()?.ok_or_else(|| StorageError::not_found("JOB_NOT_FOUND", "unknown live revision for model"))?;
            if sha256_hex(content.as_bytes()) != content_hash {
                return Err(StorageError::Internal("source content hash mismatch".into()));
            }
            if req.content_hash != content_hash {
                return Err(StorageError::conflict("CONTENT_HASH_MISMATCH", "embedding does not identify source revision bytes"));
            }
            let old = tx.query_row(
                "SELECT embedding_id,content_hash,vector_hash,vector FROM native_embeddings WHERE model=?1 AND revision_id=?2",
                params![req.model,rev],
                |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Vec<u8>>(3)?)),
            ).optional()?;
            if let Some((clock,old_content,old_hash,old_vector)) = old {
                if old_content != content_hash || old_hash != sha256_hex(&old_vector) {
                    return Err(StorageError::Internal("stored embedding integrity mismatch".into()));
                }
                if old_hash != hash || old_vector != vector {
                    return Err(StorageError::conflict("EMBEDDING_CONFLICT", "embedding already exists with different bytes"));
                }
                return Ok(EmbeddingReceipt { embedding_watermark:clock, vector_hash:hash, deduplicated:true });
            }
            tx.execute(
                "INSERT INTO native_embeddings(model,revision_id,content_hash,vector_hash,vector) VALUES (?1,?2,?3,?4,?5)",
                params![req.model,rev,content_hash,hash,vector],
            )?;
            Ok(EmbeddingReceipt { embedding_watermark:tx.last_insert_rowid(), vector_hash:hash, deduplicated:false })
        })
    }

    pub fn dense_search(
        &self,
        req: DenseSearchRequest,
    ) -> Result<DenseSearchResponse, StorageError> {
        if !(1..=MAX_TOP_K).contains(&req.top_k) {
            return Err(invalid("top_k outside allowed range"));
        }
        self.with_read_tx(|tx| {
            let model = load_model(tx, &req.model)?;
            let qnorm = vector_norm(&req.query_vector, model.dimension)?;
            let max_w = committed_watermark_tx(tx)?;
            let max_e: i64 = tx.query_row("SELECT COALESCE(MAX(embedding_id),0) FROM native_embeddings", [], |r| r.get(0))?;
            let e = req.embedding_watermark.unwrap_or(max_e);
            if !(0..=max_w).contains(&req.watermark) || !(0..=max_e).contains(&e) {
                return Err(invalid("requested source or embedding watermark is outside committed history"));
            }
            let mut stmt = tx.prepare(
                "WITH latest AS (
                    SELECT document_id,MAX(accepted_watermark) AS w FROM revisions
                    WHERE accepted_watermark<=?1 GROUP BY document_id
                 )
                 SELECT r.document_id,r.version,r.accepted_watermark,r.content_hash,e.content_hash,e.vector_hash,e.vector
                 FROM latest l JOIN revisions r ON r.document_id=l.document_id AND r.accepted_watermark=l.w
                 LEFT JOIN native_embeddings e ON e.model=?2 AND e.revision_id=r.revision_id AND e.embedding_id<=?3
                 WHERE r.tombstone=0 ORDER BY r.document_id",
            )?;
            let mut rows = stmt.query(params![req.watermark,req.model,e])?;
            let mut hits = Vec::new();
            let mut missing_count = 0;
            let mut missing_sample = Vec::new();
            while let Some(r) = rows.next()? {
                let doc: String = r.get(0)?;
                let content_hash: String = r.get(3)?;
                let bytes: Option<Vec<u8>> = r.get(6)?;
                let Some(bytes) = bytes else {
                    missing_count += 1;
                    if missing_sample.len() < 100 { missing_sample.push(doc); }
                    continue;
                };
                let bound_hash: String = r.get(4)?;
                let vector_hash: String = r.get(5)?;
                if content_hash != bound_hash || sha256_hex(&bytes) != vector_hash {
                    return Err(StorageError::Internal("embedding integrity mismatch".into()));
                }
                let vector = decode(&bytes, model.dimension)?;
                let norm = vector_norm(&vector, model.dimension)?;
                let dot: f64 = vector.iter().zip(&req.query_vector)
                    .map(|(&v,&q)| f64::from(v)*f64::from(q)).sum();
                hits.push(DenseHit {
                    document_id:doc, version:r.get(1)?, watermark:r.get(2)?, content_hash,
                    score:(dot/(norm*qnorm)).clamp(-1.0,1.0),
                });
            }
            if missing_count > 0 && !req.allow_partial {
                return Err(StorageError::conflict("INCOMPLETE_EMBEDDINGS", format!("{missing_count} visible revisions lack embeddings at the pinned clock")));
            }
            let indexed_documents = hits.len();
            hits.sort_by(|a,b| b.score.total_cmp(&a.score).then_with(|| a.document_id.cmp(&b.document_id)));
            hits.truncate(req.top_k);
            Ok(DenseSearchResponse {
                model:req.model, watermark:req.watermark, embedding_watermark:e,
                total_live_documents:indexed_documents+missing_count, indexed_documents, missing_count, missing_sample, hits,
            })
        })
    }
}
