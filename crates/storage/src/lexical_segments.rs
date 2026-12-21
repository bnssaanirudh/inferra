use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, types::Value, Transaction};
use serde::{Deserialize, Serialize};

use inferra_core::{tokenize, validate_search_request, SearchHit, BM25_B, BM25_K1};

use crate::error::StorageError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentStats {
    pub segment_count: usize,
    pub compacted_segments: usize,
    pub uncompacted_segments: usize,
    pub doc_stats_rows: usize,
    pub postings_rows: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentCompactionResult {
    pub segments_before: usize,
    pub segments_after: usize,
    pub docs_indexed: usize,
    pub postings_count: usize,
}

/// Persist token length and term-frequency postings for a newly accepted live revision.
/// Runs inside the caller's atomic mutation transaction.
pub fn index_live_revision_tx(
    tx: &Transaction<'_>,
    revision_id: i64,
    document_id: &str,
    entity_id: Option<&str>,
    version: i64,
    accepted_watermark: i64,
    content: &str,
) -> Result<(), StorageError> {
    let tokens = tokenize(content);
    let doc_len = tokens.len() as i64;

    tx.execute(
        "INSERT INTO lexical_segments (min_watermark, max_watermark, compacted, doc_count)
         VALUES (?1, ?2, 0, 1)",
        params![accepted_watermark, accepted_watermark],
    )?;
    let segment_id = tx.last_insert_rowid();

    tx.execute(
        "INSERT INTO lexical_doc_stats (
            revision_id, segment_id, document_id, entity_id, version, accepted_watermark, doc_len
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            revision_id,
            segment_id,
            document_id,
            entity_id,
            version,
            accepted_watermark,
            doc_len
        ],
    )?;

    if !tokens.is_empty() {
        let mut tf_map: HashMap<String, i64> = HashMap::new();
        for tok in tokens {
            *tf_map.entry(tok).or_insert(0) += 1;
        }
        let mut stmt = tx.prepare_cached(
            "INSERT INTO lexical_postings (
                segment_id, term, revision_id, document_id, accepted_watermark, tf
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for (term, tf) in tf_map {
            stmt.execute(params![
                segment_id,
                term,
                revision_id,
                document_id,
                accepted_watermark,
                tf
            ])?;
        }
    }

    Ok(())
}

/// Corpus normalization at a specific immutable watermark. Only reuse this
/// value against the same database; later writes do not change historical W.
#[derive(Debug, Clone, Copy)]
pub struct LexicalCorpusStats {
    watermark: i64,
    n_docs: i64,
    total_len: i64,
}

pub fn lexical_corpus_stats_tx(
    tx: &Transaction<'_>,
    target_watermark: i64,
) -> Result<LexicalCorpusStats, StorageError> {
    let (n_docs, total_len): (i64, i64) =
        if target_watermark == crate::store::committed_watermark_tx(tx)? {
            tx.query_row(
                "SELECT COUNT(*), COALESCE(SUM(lds.doc_len), 0)
                 FROM documents d
                 JOIN lexical_doc_stats lds
                   ON lds.document_id = d.document_id
                  AND lds.accepted_watermark = d.latest_watermark
                 WHERE d.latest_tombstone = 0",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
        } else {
            tx.query_row(
                "WITH ranked AS (
                    SELECT revision_id, tombstone,
                           ROW_NUMBER() OVER (PARTITION BY document_id ORDER BY accepted_watermark DESC) AS rn
                    FROM revisions
                    WHERE accepted_watermark <= ?1
                 )
                 SELECT COUNT(*), COALESCE(SUM(lds.doc_len), 0)
                 FROM ranked r
                 JOIN lexical_doc_stats lds ON lds.revision_id = r.revision_id
                 WHERE r.rn = 1 AND r.tombstone = 0",
                params![target_watermark],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
        };
    Ok(LexicalCorpusStats {
        watermark: target_watermark,
        n_docs,
        total_len,
    })
}

/// Execute deterministic BM25 retrieval directly over persistent SQLite lexical segments
/// at `target_watermark`, without fetching or re-tokenizing document content.
pub fn search_persistent_segments_tx(
    tx: &Transaction<'_>,
    query: &str,
    top_k: usize,
    target_watermark: i64,
) -> Result<(usize, Vec<SearchHit>), StorageError> {
    validate_search_request(query, top_k)?;
    let stats = lexical_corpus_stats_tx(tx, target_watermark)?;
    search_persistent_segments_with_stats_tx(tx, query, top_k, target_watermark, stats)
}

/// Equivalent retrieval with precomputed normalization for this same database.
pub fn search_persistent_segments_with_stats_tx(
    tx: &Transaction<'_>,
    query: &str,
    top_k: usize,
    target_watermark: i64,
    stats: LexicalCorpusStats,
) -> Result<(usize, Vec<SearchHit>), StorageError> {
    validate_search_request(query, top_k)?;
    if stats.watermark != target_watermark {
        return Err(StorageError::Internal("lexical stats watermark mismatch".into()));
    }
    let LexicalCorpusStats {
        n_docs, total_len, ..
    } = stats;

    let total_live_documents = n_docs as usize;
    if total_live_documents == 0 || total_len == 0 {
        return Ok((total_live_documents, Vec::new()));
    }

    let distinct_terms: BTreeSet<String> = tokenize(query).into_iter().collect();
    if distinct_terms.is_empty() {
        return Ok((total_live_documents, Vec::new()));
    }

    let avgdl = total_len as f64 / total_live_documents as f64;
    let n_f = total_live_documents as f64;

    // Build parameterized IN clause for the bounded distinct query terms.
    let placeholders: Vec<String> = (0..distinct_terms.len())
        .map(|i| format!("?{}", i + 2))
        .collect();
    let sql = format!(
        "SELECT lp.term, lds.document_id, lds.entity_id, lds.version, lds.doc_len, lp.tf
         FROM lexical_postings lp
         JOIN lexical_doc_stats lds ON lds.revision_id = lp.revision_id
         WHERE lp.term IN ({})
           AND lp.accepted_watermark <= ?1
           AND NOT EXISTS (
               SELECT 1 FROM revisions later
               WHERE later.document_id = lp.document_id
                 AND later.accepted_watermark > lp.accepted_watermark
                 AND later.accepted_watermark <= ?1
           )",
        placeholders.join(", ")
    );

    let mut bind_params: Vec<Value> = Vec::with_capacity(1 + distinct_terms.len());
    bind_params.push(Value::Integer(target_watermark));
    for term in &distinct_terms {
        bind_params.push(Value::Text(term.clone()));
    }

    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(bind_params), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
        ))
    })?;

    struct PostingRow {
        doc_id: String,
        entity_id: Option<String>,
        version: i64,
        doc_len: i64,
        tf: i64,
    }
    let mut term_postings: BTreeMap<String, Vec<PostingRow>> = BTreeMap::new();
    for r in rows {
        let (term, doc_id, entity_id, version, doc_len, tf) = r?;
        term_postings.entry(term).or_default().push(PostingRow {
            doc_id,
            entity_id,
            version,
            doc_len,
            tf,
        });
    }

    struct Acc {
        entity_id: Option<String>,
        version: i64,
        score: f64,
    }
    let mut scores: HashMap<String, Acc> = HashMap::new();

    for plist in term_postings.into_values() {
        let df = plist.len() as f64;
        let idf = (1.0 + (n_f - df + 0.5) / (df + 0.5)).ln();
        for p in plist {
            let tf_f = p.tf as f64;
            let dl_f = p.doc_len as f64;
            let norm = BM25_K1 * (1.0 - BM25_B + BM25_B * (dl_f / avgdl));
            let term_score = idf * (tf_f * (BM25_K1 + 1.0)) / (tf_f + norm);
            let entry = scores.entry(p.doc_id).or_insert(Acc {
                entity_id: p.entity_id,
                version: p.version,
                score: 0.0,
            });
            entry.score += term_score;
        }
    }

    let mut hits: Vec<SearchHit> = scores
        .into_iter()
        .map(|(document_id, acc)| SearchHit {
            document_id,
            entity_id: acc.entity_id,
            version: acc.version,
            score: acc.score,
        })
        .collect();

    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.document_id.cmp(&b.document_id))
    });
    hits.truncate(top_k);
    Ok((total_live_documents, hits))
}

/// Losslessly compact all lexical segments into a single compacted segment, preserving every
/// historical revision required for `watermark=W` searches.
pub fn compact_lexical_segments_tx(
    tx: &Transaction<'_>,
) -> Result<SegmentCompactionResult, StorageError> {
    let stats = segment_stats_tx(tx)?;
    if stats.segment_count <= 1 {
        if stats.segment_count == 1 && stats.uncompacted_segments == 1 {
            tx.execute("UPDATE lexical_segments SET compacted = 1", [])?;
        }
        return Ok(SegmentCompactionResult {
            segments_before: stats.segment_count,
            segments_after: stats.segment_count,
            docs_indexed: stats.doc_stats_rows,
            postings_count: stats.postings_rows,
        });
    }

    let (min_wm, max_wm): (i64, i64) = tx.query_row(
        "SELECT MIN(min_watermark), MAX(max_watermark) FROM lexical_segments",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    tx.execute(
        "INSERT INTO lexical_segments (min_watermark, max_watermark, compacted, doc_count)
         VALUES (?1, ?2, 1, ?3)",
        params![min_wm, max_wm, stats.doc_stats_rows as i64],
    )?;
    let new_seg_id = tx.last_insert_rowid();

    tx.execute(
        "UPDATE lexical_doc_stats SET segment_id = ?1 WHERE segment_id != ?1",
        params![new_seg_id],
    )?;
    tx.execute(
        "UPDATE lexical_postings SET segment_id = ?1 WHERE segment_id != ?1",
        params![new_seg_id],
    )?;
    tx.execute(
        "DELETE FROM lexical_segments WHERE segment_id != ?1",
        params![new_seg_id],
    )?;

    let after = segment_stats_tx(tx)?;
    Ok(SegmentCompactionResult {
        segments_before: stats.segment_count,
        segments_after: after.segment_count,
        docs_indexed: after.doc_stats_rows,
        postings_count: after.postings_rows,
    })
}

pub fn segment_stats_tx(tx: &Transaction<'_>) -> Result<SegmentStats, StorageError> {
    let (segment_count, compacted_segments): (i64, i64) = tx.query_row(
        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN compacted = 1 THEN 1 ELSE 0 END), 0)
         FROM lexical_segments",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let doc_stats_rows: i64 =
        tx.query_row("SELECT COUNT(*) FROM lexical_doc_stats", [], |r| r.get(0))?;
    let postings_rows: i64 =
        tx.query_row("SELECT COUNT(*) FROM lexical_postings", [], |r| r.get(0))?;
    Ok(SegmentStats {
        segment_count: segment_count as usize,
        compacted_segments: compacted_segments as usize,
        uncompacted_segments: (segment_count - compacted_segments) as usize,
        doc_stats_rows: doc_stats_rows as usize,
        postings_rows: postings_rows as usize,
    })
}
