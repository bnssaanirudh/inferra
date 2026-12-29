use proptest::prelude::*;
use tempfile::tempdir;

use inferra_core::{
    direct_scan_bm25, DocumentMutationInput, FactInput, FactStatus, PredicateInput, Projection,
    Span, TypedQueryInput,
};
use inferra_engine::{
    Engine, EngineConfig, ExtractAndIngestInput, MaterializeMode, RegistryMode, SearchMode,
};
use inferra_storage::{load_live_documents_at_tx, FailureHook, StorageError};

fn fact_known(
    attr: &str,
    val: serde_json::Value,
    start: usize,
    end: usize,
    vf: Option<&str>,
    vt: Option<&str>,
) -> FactInput {
    FactInput {
        attribute: attr.into(),
        status: FactStatus::Known,
        value: Some(val),
        span: Span { start, end },
        valid_from: vf.map(str::to_owned),
        valid_to: vt.map(str::to_owned),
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

fn sample_queries() -> Vec<TypedQueryInput> {
    vec![
        TypedQueryInput {
            query_id: "eligible".into(),
            as_of: "2026-12-18".into(),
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
            projection: Projection::Entities,
        },
        TypedQueryInput {
            query_id: "low-risk-in".into(),
            as_of: "2026-12-18".into(),
            predicates: vec![
                PredicateInput {
                    field: "country".into(),
                    op: "eq".into(),
                    value: serde_json::json!("IN"),
                },
                PredicateInput {
                    field: "risk_score".into(),
                    op: "lte".into(),
                    value: serde_json::json!(30),
                },
            ],
            projection: Projection::Entities,
        },
        TypedQueryInput {
            query_id: "not-us-count".into(),
            as_of: "2026-12-18".into(),
            predicates: vec![PredicateInput {
                field: "country".into(),
                op: "ne".into(),
                value: serde_json::json!("US"),
            }],
            projection: Projection::Count,
        },
        TypedQueryInput {
            query_id: "high-risk-dec17".into(),
            as_of: "2026-12-17".into(),
            predicates: vec![
                PredicateInput {
                    field: "risk_score".into(),
                    op: "gt".into(),
                    value: serde_json::json!(50),
                },
                PredicateInput {
                    field: "certification_active".into(),
                    op: "ne".into(),
                    value: serde_json::json!(false),
                },
            ],
            projection: Projection::Entities,
        },
        TypedQueryInput {
            query_id: "contradictory".into(),
            as_of: "2026-12-18".into(),
            predicates: vec![
                PredicateInput {
                    field: "risk_score".into(),
                    op: "lt".into(),
                    value: serde_json::json!(10),
                },
                PredicateInput {
                    field: "risk_score".into(),
                    op: "gt".into(),
                    value: serde_json::json!(90),
                },
            ],
            projection: Projection::Entities,
        },
    ]
}

#[test]
fn persistent_segments_match_direct_scan_across_edits_tombstones_history_and_compaction() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("segments.db");
    let engine = Engine::open(&db_path, EngineConfig::default()).unwrap();

    // W=1, W=2, W=3 (including Unicode and an empty live doc)
    engine
        .apply_mutation(DocumentMutationInput {
            document_id: "d1".into(),
            entity_id: Some("E1".into()),
            version: 1,
            source_timestamp: "2026-12-18T09:00:00Z".into(),
            content: "Café supplier active certification risk audit".into(),
            tombstone: false,
            facts: vec![],
            extractor_version: "manual-fixture-v1".into(),
            idempotency_key: "seg-1".into(),
        })
        .unwrap();
    engine
        .apply_mutation(DocumentMutationInput {
            document_id: "d2".into(),
            entity_id: None,
            version: 1,
            source_timestamp: "2026-12-18T09:01:00Z".into(),
            content: "Supplier procurement café finance policy".into(),
            tombstone: false,
            facts: vec![],
            extractor_version: "manual-fixture-v1".into(),
            idempotency_key: "seg-2".into(),
        })
        .unwrap();
    engine
        .apply_mutation(DocumentMutationInput {
            document_id: "d3".into(),
            entity_id: None,
            version: 1,
            source_timestamp: "2026-12-18T09:02:00Z".into(),
            content: "".into(),
            tombstone: false,
            facts: vec![],
            extractor_version: "manual-fixture-v1".into(),
            idempotency_key: "seg-3".into(),
        })
        .unwrap();
    // Warm corpus statistics before the next mutation; an older snapshot must
    // remain correct after the new version becomes visible.
    let warm = engine
        .search_with_mode("supplier", 10, None, SearchMode::PersistentSegments)
        .unwrap();
    assert_eq!(warm.watermark, 3);
    assert_eq!(warm.total_live_documents, 3);

    // W=4: tombstone d1
    engine
        .apply_mutation(DocumentMutationInput {
            document_id: "d1".into(),
            entity_id: Some("E1".into()),
            version: 2,
            source_timestamp: "2026-12-18T09:03:00Z".into(),
            content: "".into(),
            tombstone: true,
            facts: vec![],
            extractor_version: "manual-fixture-v1".into(),
            idempotency_key: "seg-4".into(),
        })
        .unwrap();
    // Warm corpus statistics before the next mutation; an older snapshot must
    // remain correct after the new version becomes visible.
    let warm = engine
        .search_with_mode("supplier", 10, None, SearchMode::PersistentSegments)
        .unwrap();
    assert_eq!(warm.watermark, 4);
    assert_eq!(warm.total_live_documents, 2);

    // W=5: restore d1 with new text
    engine
        .apply_mutation(DocumentMutationInput {
            document_id: "d1".into(),
            entity_id: Some("E1".into()),
            version: 3,
            source_timestamp: "2026-12-18T09:04:00Z".into(),
            content: "Restored supplier ﬁnance certification".into(),
            tombstone: false,
            facts: vec![],
            extractor_version: "manual-fixture-v1".into(),
            idempotency_key: "seg-5".into(),
        })
        .unwrap();

    let stats_before = engine.lexical_segment_stats().unwrap();
    assert_eq!(stats_before.segment_count, 4);

    let check_all_watermarks = |eng: &Engine| {
        for wm in 0..=5 {
            let docs = eng
                .storage()
                .with_read_tx(|tx| load_live_documents_at_tx(tx, wm))
                .unwrap();
            for q in ["café supplier", "finance", "nonexistent", ""] {
                let ref_hits = direct_scan_bm25(&docs, q, 10).unwrap();
                let seg_res = eng
                    .search_with_mode(q, 10, Some(wm), SearchMode::PersistentSegments)
                    .unwrap();
                let reb_res = eng
                    .search_with_mode(q, 10, Some(wm), SearchMode::SnapshotRebuild)
                    .unwrap();
                assert_eq!(seg_res.total_live_documents, docs.len());
                assert_eq!(reb_res.total_live_documents, docs.len());
                assert_eq!(seg_res.hits.len(), ref_hits.len(), "wm={wm} q={q}");
                for (a, b) in seg_res.hits.iter().zip(ref_hits.iter()) {
                    assert_eq!(a.document_id, b.document_id, "wm={wm} q={q}");
                    assert_eq!(a.version, b.version, "wm={wm} q={q}");
                    assert!(
                        (a.score - b.score).abs() < 1e-12,
                        "wm={wm} q={q}: {} vs {}",
                        a.score,
                        b.score
                    );
                }
            }
        }
    };

    check_all_watermarks(&engine);

    // Compact segments into 1 segment and verify historical watermarks remain 100% intact!
    let compacted = engine.compact_lexical_segments().unwrap();
    assert_eq!(compacted.segments_before, 4);
    assert_eq!(compacted.segments_after, 1);
    check_all_watermarks(&engine);

    // Reopen from disk and re-verify.
    drop(engine);
    let reopened = Engine::open(&db_path, EngineConfig::default()).unwrap();
    assert_eq!(reopened.lexical_segment_stats().unwrap().segment_count, 1);
    check_all_watermarks(&reopened);
}

#[test]
fn deferred_queue_watermark_lag_registration_rollback_and_catch_up() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("deferred.db");
    let sync_path = dir.path().join("sync.db");

    let def_eng = Engine::open(
        &db_path,
        EngineConfig {
            max_active_queries: 32,
            registry_mode: RegistryMode::Selective,
            materialize_mode: MaterializeMode::Deferred,
            search_mode: SearchMode::PersistentSegments,
        },
    )
    .unwrap();
    let sync_eng = Engine::open(&sync_path, EngineConfig::default()).unwrap();

    for q in sample_queries() {
        sync_eng.register_query(q.clone()).unwrap();
        def_eng.register_query(q).unwrap();
    }

    let muts = vec![
        ExtractAndIngestInput {
            document_id: "doc-A".into(),
            entity_id: Some("A".into()),
            version: 1,
            source_timestamp: "2026-12-18T09:00:00Z".into(),
            content: "Supplier A certification_active=true contract_expiry=2027-06-30 country=IN risk_score=15".into(),
            idempotency_key: "d-a1".into(),
        },
        ExtractAndIngestInput {
            document_id: "doc-B".into(),
            entity_id: Some("B".into()),
            version: 1,
            source_timestamp: "2026-12-18T09:01:00Z".into(),
            content: "Supplier B certification_active=false contract_expiry=2027-01-01 country=US risk_score=80".into(),
            idempotency_key: "d-b1".into(),
        },
        ExtractAndIngestInput {
            document_id: "doc-C".into(),
            entity_id: Some("C".into()),
            version: 1,
            source_timestamp: "2026-12-18T09:02:00Z".into(),
            content: "Supplier C certification_active=true contract_expiry=pending country=IN risk_score=20".into(),
            idempotency_key: "d-c1".into(),
        },
    ];

    for m in muts {
        def_eng.extract_and_apply_mutation(m.clone()).unwrap();
        sync_eng.extract_and_apply_mutation(m).unwrap();
    }

    let wm = def_eng.watermark_status().unwrap();
    assert_eq!(wm.committed_watermark, 3);
    assert_eq!(wm.processed_watermark, 0);
    assert_eq!(wm.lag, 3);

    // Current answer MUST report stale_lagging (never pretend stale data is current!).
    let stale = def_eng.get_query_answer("eligible", None).unwrap();
    assert_eq!(stale.freshness, "stale_lagging");
    assert_eq!(stale.processing_watermark, 0);
    assert_eq!(stale.confirmed_entities.unwrap(), Vec::<String>::new());

    // Explicit historical query at W=3 evaluates committed snapshot cleanly.
    let hist3 = def_eng.get_query_answer("eligible", Some(3)).unwrap();
    assert_eq!(hist3.freshness, "historical_snapshot");
    assert_eq!(hist3.confirmed_entities.unwrap(), vec!["A"]);

    // Register a new query WHILE lagging -> initializes at processed_watermark=0 so catch_up replays cleanly!
    let late_q = TypedQueryInput {
        query_id: "late-registered".into(),
        as_of: "2026-12-18".into(),
        predicates: vec![PredicateInput {
            field: "country".into(),
            op: "eq".into(),
            value: serde_json::json!("IN"),
        }],
        projection: Projection::Entities,
    };
    let (late_init, _) = def_eng.register_query(late_q.clone()).unwrap();
    assert_eq!(late_init.freshness, "stale_lagging");
    assert_eq!(late_init.processing_watermark, 0);
    sync_eng.register_query(late_q).unwrap();

    // Inject rollback failure during catch_up_to(2) -> processed_watermark must stay 0!
    def_eng.set_failure_hook(FailureHook::BeforeCommitAfterAnswerUpdate);
    let err = def_eng.catch_up_to(2).unwrap_err();
    assert!(matches!(err, StorageError::InjectedFailure(_)));
    assert_eq!(def_eng.watermark_status().unwrap().processed_watermark, 0);

    // Now catch up to W=2, then all the way to W=3!
    let c2 = def_eng.catch_up_to(2).unwrap();
    assert_eq!(c2.mutations_materialized, 2);
    assert_eq!(def_eng.watermark_status().unwrap().lag, 1);

    let c3 = def_eng.catch_up().unwrap();
    assert_eq!(c3.mutations_materialized, 1);
    assert_eq!(def_eng.watermark_status().unwrap().lag, 0);

    for qid in sync_eng.list_query_ids().unwrap() {
        let a = def_eng.get_query_answer(&qid, None).unwrap();
        let b = sync_eng.get_query_answer(&qid, None).unwrap();
        assert_eq!(a.freshness, "current");
        assert_eq!(a.result_hash, b.result_hash, "qid={qid}");
        assert_eq!(a.provenance_hash, b.provenance_hash, "qid={qid}");
        assert_eq!(a.confirmed_entities, b.confirmed_entities, "qid={qid}");
        assert_eq!(a.unresolved_entities, b.unresolved_entities, "qid={qid}");
    }
}

#[derive(Debug, Clone)]
enum RandOp {
    Upsert {
        entity_idx: usize,
        cert: Option<Result<bool, ()>>,
        expiry_days: Option<Result<i64, ()>>,
        country: Option<Result<&'static str, ()>>,
        risk: Option<Result<i64, ()>>,
        bounded_validity: bool,
    },
    Delete {
        entity_idx: usize,
    },
    Memo,
}

fn arb_opt_fact<T: Clone + std::fmt::Debug + 'static>(
    inner: impl Strategy<Value = T> + 'static,
) -> impl Strategy<Value = Option<Result<T, ()>>> {
    prop_oneof![
        Just(None),
        Just(Some(Err(()))),
        inner.prop_map(|v| Some(Ok(v))),
    ]
}

fn arb_op() -> impl Strategy<Value = RandOp> {
    prop_oneof![
        7 => (
            0usize..6usize,
            arb_opt_fact(any::<bool>()),
            arb_opt_fact(-10i64..40i64),
            arb_opt_fact(prop_oneof![Just("IN"), Just("US"), Just("DE")]),
            arb_opt_fact(0i64..100i64),
            any::<bool>(),
        ).prop_map(|(entity_idx, cert, expiry_days, country, risk, bounded_validity)| {
            RandOp::Upsert { entity_idx, cert, expiry_days, country, risk, bounded_validity }
        }),
        2 => (0usize..6usize).prop_map(|entity_idx| RandOp::Delete { entity_idx }),
        1 => Just(RandOp::Memo),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    #[test]
    fn selective_and_conservative_modes_match_identically(ops in prop::collection::vec(arb_op(), 1..30)) {
        let dir = tempdir().unwrap();
        let cons = Engine::open(
            dir.path().join("cons.db"),
            EngineConfig {
                max_active_queries: 32,
                registry_mode: RegistryMode::Conservative,
                materialize_mode: MaterializeMode::Sync,
                search_mode: SearchMode::PersistentSegments,
            },
        ).unwrap();
        let sel = Engine::open(
            dir.path().join("sel.db"),
            EngineConfig {
                max_active_queries: 32,
                registry_mode: RegistryMode::Selective,
                materialize_mode: MaterializeMode::Sync,
                search_mode: SearchMode::PersistentSegments,
            },
        ).unwrap();

        let queries = sample_queries();
        for q in &queries {
            cons.register_query(q.clone()).unwrap();
            sel.register_query(q.clone()).unwrap();
        }

        let mut versions = [0i64; 6];
        let mut existed = [false; 6];
        let mut memo_idx = 0usize;

        for (step, op) in ops.into_iter().enumerate() {
            let mut_input = match op {
                RandOp::Memo => {
                    memo_idx += 1;
                    DocumentMutationInput {
                        document_id: format!("memo-{memo_idx}"),
                        entity_id: None,
                        version: 1,
                        source_timestamp: "2026-12-18T10:00:00Z".into(),
                        content: "unrelated supplier memo".into(),
                        tombstone: false,
                        facts: vec![],
                        extractor_version: "proptest-v1".into(),
                        idempotency_key: format!("p-memo-{step}"),
                    }
                }
                RandOp::Delete { entity_idx } => {
                    if !existed[entity_idx] {
                        continue;
                    }
                    versions[entity_idx] += 1;
                    DocumentMutationInput {
                        document_id: format!("doc-E{entity_idx}"),
                        entity_id: Some(format!("E{entity_idx}")),
                        version: versions[entity_idx],
                        source_timestamp: "2026-12-18T10:00:00Z".into(),
                        content: String::new(),
                        tombstone: true,
                        facts: vec![],
                        extractor_version: "proptest-v1".into(),
                        idempotency_key: format!("p-del-{step}"),
                    }
                }
                RandOp::Upsert { entity_idx, cert, expiry_days, country, risk, bounded_validity } => {
                    existed[entity_idx] = true;
                    versions[entity_idx] += 1;
                    let content = "0123456789abcdefghijklmnopqrstuvwxyz";
                    let vf = if bounded_validity { Some("2026-01-01") } else { None };
                    let vt = if bounded_validity { Some("2026-12-18") } else { None };
                    let mut facts = Vec::new();
                    match cert {
                        None => {}
                        Some(Err(())) => facts.push(fact_unknown("certification_active", 0, 4)),
                        Some(Ok(b)) => facts.push(fact_known("certification_active", serde_json::json!(b), 0, 4, vf, vt)),
                    }
                    match expiry_days {
                        None => {}
                        Some(Err(())) => facts.push(fact_unknown("contract_expiry", 5, 10)),
                        Some(Ok(d)) => {
                            let base = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
                            let dt = base + chrono::Duration::days(d);
                            facts.push(fact_known("contract_expiry", serde_json::json!(dt.format("%Y-%m-%d").to_string()), 5, 10, vf, vt));
                        }
                    }
                    match country {
                        None => {}
                        Some(Err(())) => facts.push(fact_unknown("country", 11, 15)),
                        Some(Ok(c)) => facts.push(fact_known("country", serde_json::json!(c), 11, 15, vf, vt)),
                    }
                    match risk {
                        None => {}
                        Some(Err(())) => facts.push(fact_unknown("risk_score", 16, 20)),
                        Some(Ok(r)) => facts.push(fact_known("risk_score", serde_json::json!(r), 16, 20, vf, vt)),
                    }
                    DocumentMutationInput {
                        document_id: format!("doc-E{entity_idx}"),
                        entity_id: Some(format!("E{entity_idx}")),
                        version: versions[entity_idx],
                        source_timestamp: "2026-12-18T10:00:00Z".into(),
                        content: content.into(),
                        tombstone: false,
                        facts,
                        extractor_version: "proptest-v1".into(),
                        idempotency_key: format!("p-up-{step}"),
                    }
                }
            };

            cons.apply_mutation(mut_input.clone()).unwrap();
            sel.apply_mutation(mut_input).unwrap();

            for q in &queries {
                let a = cons.get_query_answer(&q.query_id, None).unwrap();
                let b = sel.get_query_answer(&q.query_id, None).unwrap();
                prop_assert_eq!(a.result_hash, b.result_hash, "q={} step={}", q.query_id, step);
                prop_assert_eq!(a.provenance_hash, b.provenance_hash, "q={} step={}", q.query_id, step);
                prop_assert_eq!(a.confirmed_entities, b.confirmed_entities);
                prop_assert_eq!(a.unresolved_entities, b.unresolved_entities);
                prop_assert_eq!(a.evidence, b.evidence);
                prop_assert_eq!(a.unresolved_reasons, b.unresolved_reasons);
            }
        }
    }
}
