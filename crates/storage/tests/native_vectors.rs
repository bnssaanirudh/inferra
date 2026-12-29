use inferra_core::{sha256_hex, DocumentMutationInput};
use inferra_storage::native_vectors::{
    DenseSearchRequest, EmbeddingInput, ModelSpec, PendingRequest,
};
use inferra_storage::{FailureHook, Storage, StorageError};
use tempfile::tempdir;

fn mutation(id: &str, version: i64, tombstone: bool) -> DocumentMutationInput {
    DocumentMutationInput {
        document_id: id.to_owned(),
        entity_id: None,
        version,
        source_timestamp: "2026-12-18T10:00:00Z".into(),
        content: if tombstone {
            String::new()
        } else {
            format!("{id} revision {version}")
        },
        tombstone,
        facts: vec![],
        extractor_version: "manual".into(),
        idempotency_key: format!("{id}-{version}"),
    }
}

fn model(revision: char) -> ModelSpec {
    ModelSpec {
        repository: "local/test-model".into(),
        revision: revision.to_string().repeat(40),
        dimension: 2,
        pooling: "manual".into(),
        normalization: "l2".into(),
    }
}

fn put(store: &Storage, model: &str, doc: &str, version: i64, vector: Vec<f32>) -> i64 {
    store
        .put_embedding(EmbeddingInput {
            model: model.into(),
            document_id: doc.into(),
            version,
            content_hash: sha256_hex(format!("{doc} revision {version}").as_bytes()),
            vector,
        })
        .unwrap()
        .embedding_watermark
}

fn search(
    store: &Storage,
    model: &str,
    w: i64,
    e: Option<i64>,
    partial: bool,
) -> Result<inferra_storage::native_vectors::DenseSearchResponse, StorageError> {
    store.dense_search(DenseSearchRequest {
        model: model.into(),
        watermark: w,
        embedding_watermark: e,
        query_vector: vec![1.0, 0.0],
        top_k: 100,
        allow_partial: partial,
    })
}

#[test]
fn transactional_jobs_and_two_clock_snapshot_search() {
    let d = tempdir().unwrap();
    let path = d.path().join("dense.db");
    let s = Storage::open(&path).unwrap();
    s.apply_mutation_history_only(mutation("a", 1, false))
        .unwrap();
    let m = s.register_embedding_model(model('a')).unwrap().fingerprint;
    let pending = || {
        s.pending_embeddings(PendingRequest {
            model: m.clone(),
            after_revision_id: 0,
            limit: 100,
        })
        .unwrap()
    };
    assert_eq!(pending().len(), 1);
    s.set_failure_hook(FailureHook::BeforeCommitAfterHistoryWrite);
    assert!(s
        .apply_mutation_history_only(mutation("b", 1, false))
        .is_err());
    assert_eq!(pending().len(), 1);
    s.apply_mutation_history_only(mutation("b", 1, false))
        .unwrap();
    assert_eq!(pending().len(), 2);
    let e1 = put(&s, &m, "a", 1, vec![1.0, 0.0]);
    assert_eq!(put(&s, &m, "a", 1, vec![1.0, 0.0]), e1);
    let e2 = put(&s, &m, "b", 1, vec![0.0, 1.0]);
    assert!(pending().is_empty());
    let old = search(&s, &m, 2, Some(e2), false).unwrap();
    assert_eq!(
        old.hits
            .iter()
            .map(|h| h.document_id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(old.hits[0].score, 1.0);

    s.apply_mutation_history_only(mutation("a", 2, false))
        .unwrap();
    assert!(matches!(
        search(&s, &m, 3, None, false),
        Err(StorageError::Conflict {
            code: "INCOMPLETE_EMBEDDINGS",
            ..
        })
    ));
    let partial = search(&s, &m, 3, None, true).unwrap();
    assert_eq!(partial.missing_count, 1);
    assert_eq!(partial.hits[0].document_id, "b");
    let e3 = put(&s, &m, "a", 2, vec![-1.0, 0.0]);
    assert_eq!(
        search(&s, &m, 3, None, false).unwrap().hits[0].document_id,
        "b"
    );
    assert!(search(&s, &m, 3, Some(e2), false).is_err());
    assert_eq!(search(&s, &m, 2, Some(e2), false).unwrap(), old);
    s.apply_mutation_history_only(mutation("b", 2, true))
        .unwrap();
    assert!(pending().is_empty());
    assert_eq!(search(&s, &m, 4, Some(e3), false).unwrap().hits.len(), 1);
    s.apply_mutation_history_only(mutation("b", 3, false))
        .unwrap();
    assert_eq!(pending().len(), 1);
    drop(s);
    let reopened = Storage::open(&path).unwrap();
    assert_eq!(search(&reopened, &m, 2, Some(e2), false).unwrap(), old);
    assert_eq!(
        reopened
            .pending_embeddings(PendingRequest {
                model: m,
                after_revision_id: 0,
                limit: 100
            })
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn conflicting_vectors_hashes_and_models_are_isolated() {
    let d = tempdir().unwrap();
    let s = Storage::open(d.path().join("dense.db")).unwrap();
    s.apply_mutation_history_only(mutation("a", 1, false))
        .unwrap();
    let m = s.register_embedding_model(model('a')).unwrap().fingerprint;
    let m2 = s.register_embedding_model(model('b')).unwrap().fingerprint;
    assert_ne!(m, m2);
    assert_eq!(
        s.register_embedding_model(model('a')).unwrap().fingerprint,
        m
    );
    let input = EmbeddingInput {
        model: m.clone(),
        document_id: "a".into(),
        version: 1,
        content_hash: "bad".into(),
        vector: vec![1.0, 0.0],
    };
    assert!(s.put_embedding(input.clone()).is_err());
    let mut input = input;
    input.content_hash = sha256_hex(b"a revision 1");
    input.vector = vec![2.0, 0.0];
    assert!(s.put_embedding(input.clone()).is_err());
    input.vector = vec![1.0, 0.0];
    s.put_embedding(input.clone()).unwrap();
    input.vector = vec![0.0, 1.0];
    assert!(matches!(
        s.put_embedding(input),
        Err(StorageError::Conflict {
            code: "EMBEDDING_CONFLICT",
            ..
        })
    ));
    assert!(search(&s, &m2, 1, None, false).is_err());
    assert!(search(&s, &m, 2, None, false).is_err());
    assert!(search(&s, &m, 1, Some(100), false).is_err());
    s.with_write_tx(|tx, _| {
        tx.execute("UPDATE native_embeddings SET vector_hash='bad'", [])?;
        Ok(())
    })
    .unwrap();
    assert!(search(&s, &m, 1, None, false).is_err());
}

#[test]
fn v2_database_upgrades_and_backfills_existing_revision_jobs() {
    let d = tempdir().unwrap();
    let path = d.path().join("v2.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("../../../migrations/0001_init.sql"))
            .unwrap();
        conn.execute_batch(include_str!(
            "../../../migrations/0002_v02_segments_and_watermarks.sql"
        ))
        .unwrap();
        conn.execute_batch("INSERT INTO schema_migrations VALUES (1,'fixture'),(2,'fixture');
            INSERT INTO documents VALUES ('old',NULL,1,1,0);
            UPDATE metadata SET value='1' WHERE key IN ('current_watermark','committed_watermark','processed_watermark');").unwrap();
        conn.execute("INSERT INTO revisions(document_id,entity_id,version,accepted_watermark,source_timestamp,content,content_hash,tombstone,extractor_version,request_fingerprint)
            VALUES ('old',NULL,1,1,'2026-12-18T10:00:00Z','old revision 1',?1,0,'manual','fixture')",
            [sha256_hex(b"old revision 1")]).unwrap();
    }
    let store = Storage::open(&path).unwrap();
    assert_eq!(store.schema_version(), 4);
    assert_eq!(store.current_watermark().unwrap(), 1);
    let fingerprint = store
        .register_embedding_model(model('a'))
        .unwrap()
        .fingerprint;
    assert_eq!(
        store
            .pending_embeddings(PendingRequest {
                model: fingerprint.clone(),
                after_revision_id: 0,
                limit: 10
            })
            .unwrap()
            .len(),
        1
    );
    put(&store, &fingerprint, "old", 1, vec![1.0, 0.0]);
    assert_eq!(
        search(&store, &fingerprint, 1, None, false).unwrap().hits[0].document_id,
        "old"
    );
    drop(store);
    assert_eq!(Storage::open(&path).unwrap().schema_version(), 4);
}
