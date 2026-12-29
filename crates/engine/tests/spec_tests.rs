use proptest::prelude::*;
use tempfile::tempdir;

use inferra_core::{
    direct_scan_bm25, DocumentMutationInput, FactInput, FactStatus, LiveDocument, PredicateInput,
    Projection, Span, TypedQueryInput, UnknownReason,
};
use inferra_engine::{Engine, EngineConfig};
use inferra_storage::{FailureHook, StorageError};

fn doc_mut(
    doc_id: &str,
    entity_id: Option<&str>,
    version: i64,
    source_ts: &str,
    content: &str,
    facts: Vec<FactInput>,
    idem: &str,
) -> DocumentMutationInput {
    DocumentMutationInput {
        document_id: doc_id.into(),
        entity_id: entity_id.map(str::to_owned),
        version,
        source_timestamp: source_ts.into(),
        content: content.into(),
        tombstone: false,
        facts,
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: idem.into(),
    }
}

fn tombstone_mut(
    doc_id: &str,
    entity_id: Option<&str>,
    version: i64,
    idem: &str,
) -> DocumentMutationInput {
    DocumentMutationInput {
        document_id: doc_id.into(),
        entity_id: entity_id.map(str::to_owned),
        version,
        source_timestamp: "2026-12-18T12:00:00Z".into(),
        content: String::new(),
        tombstone: true,
        facts: vec![],
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: idem.into(),
    }
}

fn fact_known(
    attr: &str,
    val: serde_json::Value,
    start: usize,
    end: usize,
    valid_from: Option<&str>,
    valid_to: Option<&str>,
) -> FactInput {
    FactInput {
        attribute: attr.into(),
        status: FactStatus::Known,
        value: Some(val),
        span: Span { start, end },
        valid_from: valid_from.map(str::to_owned),
        valid_to: valid_to.map(str::to_owned),
    }
}

fn fact_unknown(attr: &str, start: usize, end: usize) -> FactInput {
    FactInput {
        attribute: attr.into(),
        status: FactStatus::Unknown,
        value: None,
        span: Span { start, end },
        valid_from: None,
        valid_to: None,
    }
}

fn eligible_suppliers_query(id: &str, as_of: &str, projection: Projection) -> TypedQueryInput {
    TypedQueryInput {
        query_id: id.into(),
        as_of: as_of.into(),
        predicates: vec![
            PredicateInput {
                field: "certification_active".into(),
                op: "eq".into(),
                value: serde_json::json!(true),
            },
            PredicateInput {
                field: "contract_expiry".into(),
                op: "gte".into(),
                value: serde_json::json!("2026-12-18"),
            },
        ],
        projection,
    }
}

#[test]
fn t01_genesis_empty_corpus_and_search() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("t01.db"), EngineConfig::default()).unwrap();

    assert_eq!(engine.current_watermark().unwrap(), 0);
    let sr = engine.search("supplier certification", 10, None).unwrap();
    assert_eq!(sr.watermark, 0);
    assert_eq!(sr.total_live_documents, 0);
    assert!(sr.hits.is_empty());

    let (ans, created) = engine
        .register_query(eligible_suppliers_query(
            "eligible-suppliers",
            "2026-12-18",
            Projection::Entities,
        ))
        .unwrap();
    assert!(created);
    assert_eq!(ans.processing_watermark, 0);
    assert_eq!(ans.confirmed_entities.unwrap(), Vec::<String>::new());
    assert_eq!(ans.unresolved_entities.unwrap(), Vec::<String>::new());
}

#[test]
fn t02_t03_t04_unseen_c_memo_correction_delete_restore_and_count() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("t02_04.db"), EngineConfig::default()).unwrap();

    // Insert A (qualifies) and B (qualifies)
    engine
        .apply_mutation(doc_mut(
            "doc-A",
            Some("A"),
            1,
            "2026-12-18T09:00:00Z",
            "Supplier A active=true expiry=2027-01-01",
            vec![
                fact_known(
                    "certification_active",
                    serde_json::json!(true),
                    11,
                    22,
                    None,
                    None,
                ),
                fact_known(
                    "contract_expiry",
                    serde_json::json!("2027-01-01"),
                    23,
                    40,
                    None,
                    None,
                ),
            ],
            "k-a1",
        ))
        .unwrap();
    engine
        .apply_mutation(doc_mut(
            "doc-B",
            Some("B"),
            1,
            "2026-12-18T09:01:00Z",
            "Supplier B active=true expiry=2026-12-18",
            vec![
                fact_known(
                    "certification_active",
                    serde_json::json!(true),
                    11,
                    22,
                    None,
                    None,
                ),
                fact_known(
                    "contract_expiry",
                    serde_json::json!("2026-12-18"),
                    23,
                    40,
                    None,
                    None,
                ),
            ],
            "k-b1",
        ))
        .unwrap();
    // Non-qualifying D (T04)
    engine
        .apply_mutation(doc_mut(
            "doc-D",
            Some("D"),
            1,
            "2026-12-18T09:02:00Z",
            "Supplier D active=false expiry=2027-05-01",
            vec![
                fact_known(
                    "certification_active",
                    serde_json::json!(false),
                    11,
                    23,
                    None,
                    None,
                ),
                fact_known(
                    "contract_expiry",
                    serde_json::json!("2027-05-01"),
                    24,
                    41,
                    None,
                    None,
                ),
            ],
            "k-d1",
        ))
        .unwrap();

    // Register entities + count queries at W=3
    let (ans_w3, _) = engine
        .register_query(eligible_suppliers_query(
            "q-entities",
            "2026-12-18",
            Projection::Entities,
        ))
        .unwrap();
    assert_eq!(ans_w3.confirmed_entities.unwrap(), vec!["A", "B"]);
    let (cnt_w3, _) = engine
        .register_query(eligible_suppliers_query(
            "q-count",
            "2026-12-18",
            Projection::Count,
        ))
        .unwrap();
    assert_eq!(cnt_w3.confirmed_count, 2);
    assert!(cnt_w3.confirmed_entities.is_none());

    // T04: Irrelevant lexical-only memo does not enter candidate universe or trigger query reeval
    let memo_res = engine
        .apply_mutation(doc_mut(
            "memo-1",
            None,
            1,
            "2026-12-18T09:03:00Z",
            "General procurement memo about supplier certifications.",
            vec![],
            "k-memo1",
        ))
        .unwrap();
    assert_eq!(memo_res.candidate_queries, 0);
    assert_eq!(memo_res.receipt.watermark, 4);

    // T02: Unseen qualifying C enters at W=5; A and B unchanged!
    let c_res = engine
        .apply_mutation(doc_mut(
            "doc-C",
            Some("C"),
            1,
            "2026-12-18T09:04:00Z",
            "Supplier C active=true expiry=2027-03-01",
            vec![
                fact_known(
                    "certification_active",
                    serde_json::json!(true),
                    11,
                    22,
                    None,
                    None,
                ),
                fact_known(
                    "contract_expiry",
                    serde_json::json!("2027-03-01"),
                    23,
                    40,
                    None,
                    None,
                ),
            ],
            "k-c1",
        ))
        .unwrap();
    assert_eq!(c_res.receipt.watermark, 5);
    let ans_w5 = engine.get_query_answer("q-entities", None).unwrap();
    assert_eq!(ans_w5.confirmed_entities.unwrap(), vec!["A", "B", "C"]);
    assert_eq!(
        engine
            .get_query_answer("q-count", None)
            .unwrap()
            .confirmed_count,
        3
    );

    // T03: Correct C to non-qualifying (W=6)
    engine
        .apply_mutation(doc_mut(
            "doc-C",
            Some("C"),
            2,
            "2026-12-18T09:05:00Z",
            "Supplier C active=true expiry=2026-12-17",
            vec![
                fact_known(
                    "certification_active",
                    serde_json::json!(true),
                    11,
                    22,
                    None,
                    None,
                ),
                fact_known(
                    "contract_expiry",
                    serde_json::json!("2026-12-17"),
                    23,
                    40,
                    None,
                    None,
                ),
            ],
            "k-c2",
        ))
        .unwrap();
    assert_eq!(
        engine
            .get_query_answer("q-entities", None)
            .unwrap()
            .confirmed_entities
            .unwrap(),
        vec!["A", "B"]
    );

    // T03: Delete C via tombstone (W=7) then restore C as qualifying (W=8)
    engine
        .apply_mutation(tombstone_mut("doc-C", Some("C"), 3, "k-c3"))
        .unwrap();
    assert_eq!(
        engine
            .get_query_answer("q-entities", None)
            .unwrap()
            .confirmed_entities
            .unwrap(),
        vec!["A", "B"]
    );

    engine
        .apply_mutation(doc_mut(
            "doc-C",
            Some("C"),
            4,
            "2026-12-18T09:07:00Z",
            "Supplier C restored active=true expiry=2028-01-01",
            vec![
                fact_known(
                    "certification_active",
                    serde_json::json!(true),
                    20,
                    31,
                    None,
                    None,
                ),
                fact_known(
                    "contract_expiry",
                    serde_json::json!("2028-01-01"),
                    32,
                    49,
                    None,
                    None,
                ),
            ],
            "k-c4",
        ))
        .unwrap();
    assert_eq!(
        engine
            .get_query_answer("q-entities", None)
            .unwrap()
            .confirmed_entities
            .unwrap(),
        vec!["A", "B", "C"]
    );

    // Historical check at W=5 (C was active) and W=6 (C was disqualified)
    assert_eq!(
        engine
            .get_query_answer("q-entities", Some(5))
            .unwrap()
            .confirmed_entities
            .unwrap(),
        vec!["A", "B", "C"]
    );
    assert_eq!(
        engine
            .get_query_answer("q-entities", Some(6))
            .unwrap()
            .confirmed_entities
            .unwrap(),
        vec!["A", "B"]
    );
}

#[test]
fn t05_t06_three_valued_logic_half_open_validity_and_timestamp_isolation() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("t05_06.db"), EngineConfig::default()).unwrap();

    // E_known_neg: country=US, query is country ne "US" -> NON_MATCH (FALSE)
    // E_missing: country missing -> UNKNOWN (missing_fact), even for `ne`!
    // E_unknown: country explicit unknown -> UNKNOWN (explicit_unknown)
    // E_expired: country="IN", valid_from=2026-01-01, valid_to=2026-12-18 -> at as_of=2026-12-18 it is OUT_OF_VALIDITY (half-open)!
    // E_valid: country="IN", valid_from=2026-12-18, valid_to=2027-01-01 -> at as_of=2026-12-18 it is MATCH!
    engine
        .apply_mutation(doc_mut(
            "d1",
            Some("E_known_neg"),
            1,
            "2026-12-20T00:00:00Z", // later source_timestamp, ingested at W=1
            "country=US",
            vec![fact_known(
                "country",
                serde_json::json!("US"),
                0,
                10,
                None,
                None,
            )],
            "k1",
        ))
        .unwrap();
    engine
        .apply_mutation(doc_mut(
            "d2",
            Some("E_missing"),
            1,
            "2026-12-01T00:00:00Z", // earlier source_timestamp, ingested at W=2
            "no country listed",
            vec![],
            "k2",
        ))
        .unwrap();
    engine
        .apply_mutation(doc_mut(
            "d3",
            Some("E_unknown"),
            1,
            "2026-12-02T00:00:00Z",
            "country=pending",
            vec![fact_unknown("country", 0, 15)],
            "k3",
        ))
        .unwrap();
    engine
        .apply_mutation(doc_mut(
            "d4",
            Some("E_expired"),
            1,
            "2026-12-03T00:00:00Z",
            "country=IN",
            vec![fact_known(
                "country",
                serde_json::json!("IN"),
                0,
                10,
                Some("2026-01-01"),
                Some("2026-12-18"),
            )],
            "k4",
        ))
        .unwrap();
    engine
        .apply_mutation(doc_mut(
            "d5",
            Some("E_valid"),
            1,
            "2026-12-04T00:00:00Z",
            "country=IN",
            vec![fact_known(
                "country",
                serde_json::json!("IN"),
                0,
                10,
                Some("2026-12-18"),
                Some("2027-01-01"),
            )],
            "k5",
        ))
        .unwrap();

    // Update d5 at W=6 with an EARLIER source_timestamp than W=1, verifying watermark controls visibility
    engine
        .apply_mutation(doc_mut(
            "d5",
            Some("E_valid"),
            2,
            "2025-01-01T00:00:00Z",
            "country=CA",
            vec![fact_known(
                "country",
                serde_json::json!("CA"),
                0,
                10,
                Some("2026-12-18"),
                Some("2027-01-01"),
            )],
            "k5-v2",
        ))
        .unwrap();

    let (ans, _) = engine
        .register_query(TypedQueryInput {
            query_id: "not-us".into(),
            as_of: "2026-12-18".into(),
            predicates: vec![PredicateInput {
                field: "country".into(),
                op: "ne".into(),
                value: serde_json::json!("US"),
            }],
            projection: Projection::Entities,
        })
        .unwrap();

    // Current W=6: E_valid (country=CA != US) is confirmed; E_known_neg (country=US) is non-match;
    // E_missing, E_unknown, E_expired are all unresolved!
    assert_eq!(ans.confirmed_entities.unwrap(), vec!["E_valid"]);
    assert_eq!(
        ans.unresolved_entities.unwrap(),
        vec!["E_expired", "E_missing", "E_unknown"]
    );
    assert!(ans
        .unresolved_reasons
        .iter()
        .any(|r| { r.entity_id == "E_expired" && r.reason == UnknownReason::OutOfValidity }));

    // Historical W=5 (before d5 v2 was ingested): E_valid had country=IN, still confirmed with version=1
    let hist5 = engine.get_query_answer("not-us", Some(5)).unwrap();
    assert_eq!(hist5.evidence[0].version, 1);
    assert_eq!(hist5.freshness, "historical_snapshot");

    // Past as_of query: at 2026-12-17, E_expired is VALID and E_valid is OUT_OF_VALIDITY!
    let (past_ans, _) = engine
        .register_query(TypedQueryInput {
            query_id: "not-us-dec17".into(),
            as_of: "2026-12-17".into(),
            predicates: vec![PredicateInput {
                field: "country".into(),
                op: "ne".into(),
                value: serde_json::json!("US"),
            }],
            projection: Projection::Entities,
        })
        .unwrap();
    assert_eq!(past_ans.confirmed_entities.unwrap(), vec!["E_expired"]);
    assert_eq!(
        past_ans.unresolved_entities.unwrap(),
        vec!["E_missing", "E_unknown", "E_valid"]
    );
}

#[test]
fn t08_t09_t11_rollback_restart_plan_conflict_and_provenance_only() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("t08_09_11.db");
    let engine = Engine::open(&db_path, EngineConfig::default()).unwrap();

    engine
        .apply_mutation(doc_mut(
            "doc-A",
            Some("A"),
            1,
            "2026-12-18T09:00:00Z",
            "Supplier A active=true",
            vec![fact_known(
                "certification_active",
                serde_json::json!(true),
                11,
                22,
                None,
                None,
            )],
            "k-a1",
        ))
        .unwrap();

    let q_in = TypedQueryInput {
        query_id: "cert-only".into(),
        as_of: "2026-12-18".into(),
        predicates: vec![PredicateInput {
            field: "certification_active".into(),
            op: "eq".into(),
            value: serde_json::json!(true),
        }],
        projection: Projection::Entities,
    };
    let (ans1, created) = engine.register_query(q_in.clone()).unwrap();
    assert!(created);

    // T09: Identical registration is idempotent (created=false)
    let (_, created2) = engine.register_query(q_in).unwrap();
    assert!(!created2);

    // T09: Same query_id with different plan -> Conflict
    let conflict = engine.register_query(TypedQueryInput {
        query_id: "cert-only".into(),
        as_of: "2026-12-19".into(),
        predicates: vec![PredicateInput {
            field: "certification_active".into(),
            op: "eq".into(),
            value: serde_json::json!(true),
        }],
        projection: Projection::Entities,
    });
    assert!(matches!(
        conflict,
        Err(StorageError::Conflict {
            code: "QUERY_PLAN_CONFLICT",
            ..
        })
    ));

    // T08: Rollback after answer update leaves W=1 intact
    engine.set_failure_hook(FailureHook::BeforeCommitAfterAnswerUpdate);
    let m_a2 = doc_mut(
        "doc-A",
        Some("A"),
        2,
        "2026-12-18T09:10:00Z",
        "Prefix text Supplier A active=true",
        vec![fact_known(
            "certification_active",
            serde_json::json!(true),
            23,
            34,
            None,
            None,
        )],
        "k-a2",
    );
    let err = engine.apply_mutation(m_a2.clone()).unwrap_err();
    assert!(matches!(err, StorageError::InjectedFailure(_)));
    assert_eq!(engine.current_watermark().unwrap(), 1);
    assert_eq!(
        engine
            .get_query_answer("cert-only", None)
            .unwrap()
            .provenance_hash,
        ans1.provenance_hash
    );

    // T11: Retry m_a2 -> membership unchanged, result_hash unchanged, provenance_hash UPDATED!
    engine.apply_mutation(m_a2).unwrap();
    let ans2 = engine.get_query_answer("cert-only", None).unwrap();
    assert_eq!(ans2.confirmed_entities, ans1.confirmed_entities);
    assert_eq!(ans2.result_hash, ans1.result_hash);
    assert_ne!(ans2.provenance_hash, ans1.provenance_hash);
    assert_eq!(ans2.evidence[0].version, 2);
    assert_eq!(ans2.evidence[0].span, Span { start: 23, end: 34 });

    // T08: Restart from disk preserves state
    drop(engine);
    let reopened = Engine::open(&db_path, EngineConfig::default()).unwrap();
    let ans_reopen = reopened.get_query_answer("cert-only", None).unwrap();
    assert_eq!(ans_reopen.result_hash, ans2.result_hash);
    assert_eq!(ans_reopen.provenance_hash, ans2.provenance_hash);
}

#[test]
fn t07_and_query_predicate_limits() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(
        dir.path().join("t07_limits.db"),
        EngineConfig {
            max_active_queries: 2,
            ..EngineConfig::default()
        },
    )
    .unwrap();

    let m = doc_mut(
        "doc-A",
        Some("A"),
        1,
        "2026-12-18T09:00:00Z",
        "Supplier A active=true",
        vec![fact_known(
            "certification_active",
            serde_json::json!(true),
            11,
            22,
            None,
            None,
        )],
        "idem-a1",
    );
    let r1 = engine.apply_mutation(m.clone()).unwrap();
    assert_eq!(r1.receipt.watermark, 1);
    assert!(!r1.receipt.deduplicated);

    // Identical retry -> no double W
    let r1_dup = engine.apply_mutation(m).unwrap();
    assert_eq!(r1_dup.receipt.watermark, 1);
    assert!(r1_dup.receipt.deduplicated);
    assert_eq!(engine.current_watermark().unwrap(), 1);

    // Conflicting idempotency key -> Conflict
    let m_conflict = doc_mut(
        "doc-A",
        Some("A"),
        2,
        "2026-12-18T09:01:00Z",
        "Supplier A active=false",
        vec![fact_known(
            "certification_active",
            serde_json::json!(false),
            11,
            23,
            None,
            None,
        )],
        "idem-a1",
    );
    assert!(matches!(
        engine.apply_mutation(m_conflict),
        Err(StorageError::Conflict {
            code: "IDEMPOTENCY_CONFLICT",
            ..
        })
    ));

    // Register up to max_active_queries = 2, then reject 3rd
    for idx in 1..=2 {
        engine
            .register_query(eligible_suppliers_query(
                &format!("q-{idx}"),
                "2026-12-18",
                Projection::Entities,
            ))
            .unwrap();
    }
    let third = engine.register_query(eligible_suppliers_query(
        "q-3",
        "2026-12-18",
        Projection::Entities,
    ));
    assert!(matches!(
        third,
        Err(StorageError::Validation {
            code: "MAX_ACTIVE_QUERIES_EXCEEDED",
            ..
        })
    ));
}

#[test]
fn t10_lexical_tombstone_exclusion_and_historical_snapshot() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("t10.db"), EngineConfig::default()).unwrap();

    engine
        .apply_mutation(doc_mut(
            "doc-1",
            None,
            1,
            "2026-12-18T09:00:00Z",
            "alpha supplier contract",
            vec![],
            "k1",
        ))
        .unwrap();
    engine
        .apply_mutation(doc_mut(
            "doc-2",
            None,
            1,
            "2026-12-18T09:01:00Z",
            "alpha supplier contract",
            vec![],
            "k2",
        ))
        .unwrap();

    let s2 = engine.search("alpha supplier", 10, None).unwrap();
    assert_eq!(s2.hits.len(), 2);
    assert_eq!(s2.hits[0].document_id, "doc-1");
    assert_eq!(s2.hits[1].document_id, "doc-2");

    // Tombstone doc-1 at W=3 -> excluded from current search, still present at W=2!
    engine
        .apply_mutation(tombstone_mut("doc-1", None, 2, "k3"))
        .unwrap();
    let s3 = engine.search("alpha supplier", 10, None).unwrap();
    assert_eq!(s3.total_live_documents, 1);
    assert_eq!(s3.hits.len(), 1);
    assert_eq!(s3.hits[0].document_id, "doc-2");

    let s_hist2 = engine.search("alpha supplier", 10, Some(2)).unwrap();
    assert_eq!(s_hist2.total_live_documents, 2);
    assert_eq!(s_hist2.hits.len(), 2);
}

proptest! {
    #[test]
    fn proptest_bm25_matches_direct_scan_over_arbitrary_docs(
        contents in prop::collection::vec("[a-zA-Z0-9 _-]{0,80}", 1..15),
        query in "[a-zA-Z0-9 _-]{0,30}",
        top_k in 1usize..20usize
    ) {
        let dir = tempdir().unwrap();
        let engine = Engine::open(dir.path().join("prop.db"), EngineConfig::default()).unwrap();
        let mut live_docs = Vec::new();
        for (idx, text) in contents.iter().enumerate() {
            let doc_id = format!("doc-{idx:02}");
            engine.apply_mutation(doc_mut(
                &doc_id,
                None,
                1,
                "2026-12-18T00:00:00Z",
                text,
                vec![],
                &format!("k-{idx}"),
            )).unwrap();
            live_docs.push(LiveDocument {
                document_id: doc_id,
                entity_id: None,
                version: 1,
                content: text.clone(),
            });
        }
        let eng_res = engine.search(&query, top_k, None).unwrap();
        let ref_res = direct_scan_bm25(&live_docs, &query, top_k).unwrap();
        prop_assert_eq!(eng_res.hits.len(), ref_res.len());
        for (a, b) in eng_res.hits.iter().zip(ref_res.iter()) {
            prop_assert_eq!(&a.document_id, &b.document_id);
            prop_assert!(!a.score.is_nan());
            prop_assert!((a.score - b.score).abs() < 1e-12);
        }
    }
}

#[test]
fn retry_after_later_revision_preserves_current_and_historical_answers() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("late-retry.db"), EngineConfig::default()).unwrap();
    let first = doc_mut(
        "doc-A",
        Some("A"),
        1,
        "2026-12-18T09:00:00Z",
        "active=true expiry=2027-01-01",
        vec![
            fact_known(
                "certification_active",
                serde_json::json!(true),
                0,
                11,
                None,
                None,
            ),
            fact_known(
                "contract_expiry",
                serde_json::json!("2027-01-01"),
                12,
                29,
                None,
                None,
            ),
        ],
        "late-retry-a1",
    );
    assert_eq!(
        engine
            .apply_mutation(first.clone())
            .unwrap()
            .receipt
            .watermark,
        1
    );
    engine
        .register_query(eligible_suppliers_query(
            "late-retry",
            "2026-12-18",
            Projection::Entities,
        ))
        .unwrap();
    engine
        .apply_mutation(tombstone_mut("doc-A", Some("A"), 2, "late-retry-a2"))
        .unwrap();
    let before = engine.get_query_answer("late-retry", None).unwrap();
    assert_eq!(before.confirmed_count, 0);
    let retry = engine.apply_mutation(first).unwrap();
    assert!(retry.receipt.deduplicated);
    assert_eq!(retry.receipt.watermark, 1);
    assert_eq!(retry.reevaluated_queries, 0);
    assert_eq!(engine.current_watermark().unwrap(), 2);
    let after = engine.get_query_answer("late-retry", None).unwrap();
    assert_eq!(after.requested_watermark, 2);
    assert_eq!(before.result_hash, after.result_hash);
    assert_eq!(before.provenance_hash, after.provenance_hash);
    assert_eq!(
        engine
            .get_query_answer("late-retry", Some(1))
            .unwrap()
            .confirmed_entities
            .unwrap(),
        vec!["A"]
    );
}
