use inferra_core::{DocumentMutationInput, FactInput, FactStatus, Span};
use inferra_storage::{FailureHook, Storage, StorageError};
use tempfile::tempdir;

fn make_supplier_mutation(
    doc_id: &str,
    entity_id: Option<&str>,
    version: i64,
    content: &str,
    active: bool,
    idem: &str,
) -> DocumentMutationInput {
    DocumentMutationInput {
        document_id: doc_id.into(),
        entity_id: entity_id.map(str::to_owned),
        version,
        source_timestamp: "2026-12-18T10:00:00Z".into(),
        content: content.into(),
        tombstone: false,
        facts: vec![FactInput {
            attribute: "certification_active".into(),
            status: FactStatus::Known,
            value: Some(serde_json::json!(active)),
            span: Span {
                start: 0,
                end: content.len().min(10),
            },
            valid_from: None,
            valid_to: None,
        }],
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: idem.into(),
    }
}

#[test]
fn rollback_injection_leaves_no_partial_state_and_retry_succeeds() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("rollback.db");
    let store = Storage::open(&db_path).unwrap();

    assert_eq!(store.current_watermark().unwrap(), 0);

    // First valid write -> W=1
    let r1 = store
        .apply_mutation_history_only(make_supplier_mutation(
            "doc-A",
            Some("A"),
            1,
            "Supplier A active",
            true,
            "k1",
        ))
        .unwrap();
    assert_eq!(r1.watermark, 1);

    // Inject failure before commit on second write
    store.set_failure_hook(FailureHook::BeforeCommitAfterHistoryWrite);
    let m2 = make_supplier_mutation("doc-B", Some("B"), 1, "Supplier B active", true, "k2");
    let err = store.apply_mutation_history_only(m2.clone()).unwrap_err();
    assert!(matches!(err, StorageError::InjectedFailure(_)));

    // Watermark must still be 1 and doc-B / k2 must not exist!
    assert_eq!(store.current_watermark().unwrap(), 1);
    store
        .with_read_tx(|tx| {
            let b = inferra_storage::load_document_revision_at_tx(tx, "doc-B", 1)?;
            assert!(b.is_none());
            Ok(())
        })
        .unwrap();

    // Retry with same idempotency_key succeeds cleanly at W=2
    let r2 = store.apply_mutation_history_only(m2).unwrap();
    assert_eq!(r2.watermark, 2);
    assert!(!r2.deduplicated);

    // Reopen from disk and confirm W=2
    drop(store);
    let reopened = Storage::open(&db_path).unwrap();
    assert_eq!(reopened.current_watermark().unwrap(), 2);
}

#[test]
fn idempotency_and_entity_document_mapping_conflicts() {
    let dir = tempdir().unwrap();
    let store = Storage::open(dir.path().join("conflicts.db")).unwrap();

    let m1 = make_supplier_mutation("doc-A", Some("A"), 1, "Supplier A v1", true, "idem-a1");
    let r1 = store.apply_mutation_history_only(m1.clone()).unwrap();
    assert_eq!(r1.watermark, 1);

    // Identical retry returns original watermark=1 with deduplicated=true
    let r1_dup = store.apply_mutation_history_only(m1).unwrap();
    assert_eq!(r1_dup.watermark, 1);
    assert!(r1_dup.deduplicated);
    assert_eq!(store.current_watermark().unwrap(), 1);

    // Same idempotency_key with different payload -> Conflict
    let m1_diff = make_supplier_mutation("doc-A", Some("A"), 2, "Supplier A v2", false, "idem-a1");
    let err = store.apply_mutation_history_only(m1_diff).unwrap_err();
    assert!(matches!(
        err,
        StorageError::Conflict {
            code: "IDEMPOTENCY_CONFLICT",
            ..
        }
    ));

    // Stale version -> Conflict
    let m_stale = make_supplier_mutation(
        "doc-A",
        Some("A"),
        1,
        "Supplier A stale",
        false,
        "idem-stale",
    );
    let err = store.apply_mutation_history_only(m_stale).unwrap_err();
    assert!(matches!(
        err,
        StorageError::Conflict {
            code: "STALE_VERSION",
            ..
        }
    ));

    // Another document claiming entity A -> Conflict
    let m_steal = make_supplier_mutation(
        "doc-A-2",
        Some("A"),
        1,
        "Other doc for A",
        true,
        "idem-steal",
    );
    let err = store.apply_mutation_history_only(m_steal).unwrap_err();
    assert!(matches!(
        err,
        StorageError::Conflict {
            code: "ENTITY_ALREADY_MAPPED",
            ..
        }
    ));

    // Existing document trying to switch entity_id -> Conflict
    let m_switch =
        make_supplier_mutation("doc-A", Some("B"), 2, "Switch entity", true, "idem-switch");
    let err = store.apply_mutation_history_only(m_switch).unwrap_err();
    assert!(matches!(
        err,
        StorageError::Conflict {
            code: "ENTITY_DOCUMENT_MAPPING_CONFLICT",
            ..
        }
    ));
}
