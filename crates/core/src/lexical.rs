use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::error::CoreError;

pub const BM25_K1: f64 = 1.2;
pub const BM25_B: f64 = 0.75;
pub const MAX_TOP_K: usize = 100;
pub const MAX_SEARCH_QUERY_BYTES: usize = 4096;

/// Deterministic Unicode NFKC + lowercase + alphanumeric tokenizer.
/// Splits on any character where `!char::is_alphanumeric()`, discarding empty tokens.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();

    for ch in text.nfkc() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveDocument {
    pub document_id: String,
    pub entity_id: Option<String>,
    pub version: i64,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub document_id: String,
    pub entity_id: Option<String>,
    pub version: i64,
    pub score: f64,
}

/// Inverted postings index for deterministic BM25 over a consistent snapshot.
#[derive(Debug, Clone)]
pub struct Bm25Index {
    docs: Vec<LiveDocument>,
    doc_lengths: Vec<usize>,
    postings: HashMap<String, Vec<(usize, usize)>>,
    avgdl: f64,
}

impl Bm25Index {
    pub fn build(docs: Vec<LiveDocument>) -> Self {
        let n = docs.len();
        let mut doc_lengths = Vec::with_capacity(n);
        let mut postings: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        let mut total_len: usize = 0;

        for (doc_idx, doc) in docs.iter().enumerate() {
            let tokens = tokenize(&doc.content);
            let dl = tokens.len();
            total_len += dl;
            doc_lengths.push(dl);

            let mut tf_map: HashMap<String, usize> = HashMap::new();
            for tok in tokens {
                *tf_map.entry(tok).or_insert(0) += 1;
            }
            for (term, tf) in tf_map {
                postings.entry(term).or_default().push((doc_idx, tf));
            }
        }

        let avgdl = if n == 0 {
            0.0
        } else {
            total_len as f64 / n as f64
        };

        Self {
            docs,
            doc_lengths,
            postings,
            avgdl,
        }
    }

    pub fn doc_count(&self) -> usize {
        self.docs.len()
    }

    pub fn search(&self, query: &str, top_k: usize) -> Result<Vec<SearchHit>, CoreError> {
        validate_search_request(query, top_k)?;

        if self.docs.is_empty() || self.avgdl == 0.0 {
            return Ok(Vec::new());
        }

        let distinct_terms: BTreeSet<String> = tokenize(query).into_iter().collect();
        if distinct_terms.is_empty() {
            return Ok(Vec::new());
        }

        let n = self.docs.len() as f64;
        let mut scores: HashMap<usize, f64> = HashMap::new();

        for term in distinct_terms {
            if let Some(plist) = self.postings.get(&term) {
                let df = plist.len() as f64;
                let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                for &(doc_idx, tf) in plist {
                    let tf_f = tf as f64;
                    let dl_f = self.doc_lengths[doc_idx] as f64;
                    let norm = BM25_K1 * (1.0 - BM25_B + BM25_B * (dl_f / self.avgdl));
                    let term_score = idf * (tf_f * (BM25_K1 + 1.0)) / (tf_f + norm);
                    *scores.entry(doc_idx).or_insert(0.0) += term_score;
                }
            }
        }

        let mut hits: Vec<SearchHit> = scores
            .into_iter()
            .map(|(doc_idx, score)| {
                let doc = &self.docs[doc_idx];
                SearchHit {
                    document_id: doc.document_id.clone(),
                    entity_id: doc.entity_id.clone(),
                    version: doc.version,
                    score,
                }
            })
            .collect();

        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.document_id.cmp(&b.document_id))
        });
        hits.truncate(top_k);
        Ok(hits)
    }
}

pub fn validate_search_request(query: &str, top_k: usize) -> Result<(), CoreError> {
    if query.len() > MAX_SEARCH_QUERY_BYTES {
        return Err(CoreError::validation(
            "SEARCH_QUERY_TOO_LONG",
            format!("search text exceeds {MAX_SEARCH_QUERY_BYTES} bytes"),
        ));
    }
    if !(1..=MAX_TOP_K).contains(&top_k) {
        return Err(CoreError::validation(
            "INVALID_TOP_K",
            format!("top_k must be in 1..={MAX_TOP_K}, got {top_k}"),
        ));
    }
    Ok(())
}

/// Independent direct-scan BM25 reference implementation (no inverted postings).
/// Scans every document directly for testing equivalence against `Bm25Index`.
pub fn direct_scan_bm25(
    docs: &[LiveDocument],
    query: &str,
    top_k: usize,
) -> Result<Vec<SearchHit>, CoreError> {
    validate_search_request(query, top_k)?;
    if docs.is_empty() {
        return Ok(Vec::new());
    }

    let distinct_terms: BTreeSet<String> = tokenize(query).into_iter().collect();
    if distinct_terms.is_empty() {
        return Ok(Vec::new());
    }

    let tokenized_docs: Vec<Vec<String>> = docs.iter().map(|d| tokenize(&d.content)).collect();
    let total_tokens: usize = tokenized_docs.iter().map(|t| t.len()).sum();
    if total_tokens == 0 {
        return Ok(Vec::new());
    }
    let avgdl = total_tokens as f64 / docs.len() as f64;
    let n = docs.len() as f64;

    let mut df_map: HashMap<String, usize> = HashMap::new();
    for term in &distinct_terms {
        let df = tokenized_docs
            .iter()
            .filter(|tokens| tokens.iter().any(|t| t == term))
            .count();
        df_map.insert(term.clone(), df);
    }

    let mut hits = Vec::new();
    for (idx, doc) in docs.iter().enumerate() {
        let tokens = &tokenized_docs[idx];
        let dl = tokens.len() as f64;
        let mut score = 0.0_f64;
        let mut matched = false;
        for term in &distinct_terms {
            let tf = tokens.iter().filter(|t| *t == term).count();
            if tf > 0 {
                matched = true;
                let df = df_map[term] as f64;
                let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                let tf_f = tf as f64;
                let norm = BM25_K1 * (1.0 - BM25_B + BM25_B * (dl / avgdl));
                score += idf * (tf_f * (BM25_K1 + 1.0)) / (tf_f + norm);
            }
        }
        if matched {
            hits.push(SearchHit {
                document_id: doc.document_id.clone(),
                entity_id: doc.entity_id.clone(),
                version: doc.version,
                score,
            });
        }
    }

    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.document_id.cmp(&b.document_id))
    });
    hits.truncate(top_k);
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_normalizes_unicode_and_punctuation() {
        let tokens = tokenize("Café-42, Supplier_A! ﬁnance");
        assert_eq!(tokens, vec!["café", "42", "supplier", "a", "finance"]);
    }

    #[test]
    fn bm25_matches_direct_scan_and_breaks_ties_stably() {
        let docs = vec![
            LiveDocument {
                document_id: "doc-b".into(),
                entity_id: Some("B".into()),
                version: 1,
                content: "active supplier certification".into(),
            },
            LiveDocument {
                document_id: "doc-a".into(),
                entity_id: Some("A".into()),
                version: 1,
                content: "active supplier certification".into(),
            },
            LiveDocument {
                document_id: "doc-c".into(),
                entity_id: Some("C".into()),
                version: 1,
                content: "inactive memo".into(),
            },
        ];

        let index = Bm25Index::build(docs.clone());
        let idx_hits = index.search("supplier active supplier", 10).unwrap();
        let ref_hits = direct_scan_bm25(&docs, "supplier active supplier", 10).unwrap();

        assert_eq!(idx_hits.len(), 2);
        assert_eq!(idx_hits[0].document_id, "doc-a");
        assert_eq!(idx_hits[1].document_id, "doc-b");
        for (a, b) in idx_hits.iter().zip(ref_hits.iter()) {
            assert_eq!(a.document_id, b.document_id);
            assert!((a.score - b.score).abs() < 1e-12);
        }
    }
}
