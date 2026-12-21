use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::tempdir;
use tower::ServiceExt;

use inferra_api::{build_router, ErrorBody, MAX_HTTP_BODY_BYTES};
use inferra_engine::{Engine, EngineConfig};

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req_builder = Request::builder().method(method).uri(uri);
    let req = match body {
        Some(v) => req_builder
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => req_builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json_val: Value = serde_json::from_slice(&bytes).expect("response must be JSON");
    (status, json_val)
}

#[tokio::test]
async fn api_end_to_end_unseen_c_changes_and_historical_w() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("api_e2e.db"), EngineConfig::default()).unwrap();
    let app = build_router(engine);

    let (st, h) = send_json(&app, "GET", "/health", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h["current_watermark"], 0);

    // Insert A and B
    let (st, r_a) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "doc-A",
            "entity_id": "A",
            "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z",
            "content": "Supplier A active=true expiry=2027-01-01",
            "tombstone": false,
            "facts": [
                {"attribute": "certification_active", "status": "known", "value": true, "span": {"start": 11, "end": 22}},
                {"attribute": "contract_expiry", "status": "known", "value": "2027-01-01", "span": {"start": 23, "end": 40}}
            ],
            "extractor_version": "manual-fixture-v1",
            "idempotency_key": "api-a1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(r_a["watermark"], 1);

    let (st, r_b) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "doc-B",
            "entity_id": "B",
            "version": 1,
            "source_timestamp": "2026-12-18T09:01:00Z",
            "content": "Supplier B active=true expiry=2027-02-01",
            "tombstone": false,
            "facts": [
                {"attribute": "certification_active", "status": "known", "value": true, "span": {"start": 11, "end": 22}},
                {"attribute": "contract_expiry", "status": "known", "value": "2027-02-01", "span": {"start": 23, "end": 40}}
            ],
            "extractor_version": "manual-fixture-v1",
            "idempotency_key": "api-b1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(r_b["watermark"], 2);

    // Register query at W=2
    let (st, q_res) = send_json(
        &app,
        "POST",
        "/queries",
        Some(json!({
            "query_id": "eligible-suppliers",
            "as_of": "2026-12-18",
            "predicates": [
                {"field": "certification_active", "op": "eq", "value": true},
                {"field": "contract_expiry", "op": "gte", "value": "2026-12-18"}
            ],
            "projection": "entities"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(q_res["confirmed_entities"], json!(["A", "B"]));

    // Insert unseen qualifying C at W=3
    let c_payload = json!({
        "document_id": "doc-C",
        "entity_id": "C",
        "version": 1,
        "source_timestamp": "2026-12-18T09:02:00Z",
        "content": "Supplier C active=true expiry=2027-03-01",
        "tombstone": false,
        "facts": [
            {"attribute": "certification_active", "status": "known", "value": true, "span": {"start": 11, "end": 22}},
            {"attribute": "contract_expiry", "status": "known", "value": "2027-03-01", "span": {"start": 23, "end": 40}}
        ],
        "extractor_version": "manual-fixture-v1",
        "idempotency_key": "api-c1"
    });
    let (st, r_c) = send_json(&app, "POST", "/documents", Some(c_payload.clone())).await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(r_c["watermark"], 3);

    // Identical retry returns 200 OK with same W=3
    let (st, r_c_dup) = send_json(&app, "POST", "/documents", Some(c_payload)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r_c_dup["watermark"], 3);
    assert_eq!(r_c_dup["deduplicated"], true);

    // Query at current W=3 shows A, B, C; historical W=2 shows A, B
    let (st, q_cur) = send_json(&app, "GET", "/queries/eligible-suppliers", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(q_cur["confirmed_entities"], json!(["A", "B", "C"]));
    let (st, q_hist) =
        send_json(&app, "GET", "/queries/eligible-suppliers?watermark=2", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(q_hist["confirmed_entities"], json!(["A", "B"]));
    assert_eq!(q_hist["freshness"], "historical_snapshot");

    // Search endpoint
    let (st, sr) = send_json(
        &app,
        "POST",
        "/search",
        Some(json!({"text": "Supplier C", "top_k": 5})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sr["hits"][0]["document_id"], "doc-C");

    // Changes endpoint
    let (st, ch) = send_json(&app, "GET", "/changes?after=0&limit=10", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ch["changes"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn t13_api_validation_bounded_input_and_sql_injection_safety() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("t13.db"), EngineConfig::default()).unwrap();
    let app = build_router(engine);

    // 400 malformed JSON
    let req = Request::builder()
        .method("POST")
        .uri("/documents")
        .header("content-type", "application/json")
        .body(Body::from("{not valid json"))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // 413 oversized payload
    let big_body = "x".repeat(MAX_HTTP_BODY_BYTES + 128);
    let req = Request::builder()
        .method("POST")
        .uri("/documents")
        .header("content-type", "application/json")
        .body(Body::from(big_body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 422 invalid UTF-8 span out of bounds
    let (st, err) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "bad-span",
            "entity_id": "E_bad",
            "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z",
            "content": "é", // 2 bytes in UTF-8; byte index 1 is mid-char!
            "tombstone": false,
            "facts": [
                {"attribute": "country", "status": "known", "value": "FR", "span": {"start": 0, "end": 1}}
            ],
            "extractor_version": "manual-fixture-v1",
            "idempotency_key": "k-bad-span"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "INVALID_SPAN_UTF8");

    // 422 unsupported operator and float for integer
    let (st, err) = send_json(
        &app,
        "POST",
        "/queries",
        Some(json!({
            "query_id": "bad-op",
            "as_of": "2026-12-18",
            "predicates": [{"field": "country", "op": "regex", "value": ".*"}],
            "projection": "entities"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "UNSUPPORTED_OPERATOR");

    let (st, err) = send_json(
        &app,
        "POST",
        "/queries",
        Some(json!({
            "query_id": "float-risk",
            "as_of": "2026-12-18",
            "predicates": [{"field": "risk_score", "op": "lt", "value": 10.5}],
            "projection": "entities"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "INVALID_FACT_TYPE");

    // SQL-shaped strings in entity/country/query values are treated strictly as literal values
    let (st, _) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "doc-sql",
            "entity_id": "E'; DROP TABLE revisions; --",
            "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z",
            "content": "country=' OR 1=1 --",
            "tombstone": false,
            "facts": [
                {"attribute": "country", "status": "known", "value": "' OR 1=1 --", "span": {"start": 0, "end": 19}}
            ],
            "extractor_version": "manual-fixture-v1",
            "idempotency_key": "k-sql"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, q_sql) = send_json(
        &app,
        "POST",
        "/queries",
        Some(json!({
            "query_id": "q-sql-safe",
            "as_of": "2026-12-18",
            "predicates": [{"field": "country", "op": "eq", "value": "' OR 1=1 --"}],
            "projection": "entities"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        q_sql["confirmed_entities"],
        json!(["E'; DROP TABLE revisions; --"])
    );

    // 404 future watermark and unknown query
    let (st, _) = send_json(&app, "GET", "/queries/q-sql-safe?watermark=999", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send_json(&app, "GET", "/queries/nonexistent", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Unused ErrorBody import check
    let _check_schema: fn(ErrorBody) = |_| {};
}

#[tokio::test]
async fn t09_concurrent_query_registration_and_mutations_stay_consistent() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("concurrent.db"), EngineConfig::default()).unwrap();
    let app = build_router(engine);

    let mut handles = Vec::new();
    for i in 0..8 {
        let app_c = app.clone();
        handles.push(tokio::spawn(async move {
            send_json(
                &app_c,
                "POST",
                "/documents",
                Some(json!({
                    "document_id": format!("doc-{i}"),
                    "entity_id": format!("E{i}"),
                    "version": 1,
                    "source_timestamp": "2026-12-18T09:00:00Z",
                    "content": "active=true",
                    "tombstone": false,
                    "facts": [
                        {"attribute": "certification_active", "status": "known", "value": true, "span": {"start": 0, "end": 11}}
                    ],
                    "extractor_version": "manual-fixture-v1",
                    "idempotency_key": format!("conc-{i}")
                })),
            )
            .await
        }));
    }

    // Concurrently register query while mutations are running
    let app_q = app.clone();
    let q_handle = tokio::spawn(async move {
        send_json(
            &app_q,
            "POST",
            "/queries",
            Some(json!({
                "query_id": "conc-q",
                "as_of": "2026-12-18",
                "predicates": [{"field": "certification_active", "op": "eq", "value": true}],
                "projection": "entities"
            })),
        )
        .await
    });

    for h in handles {
        let (st, _) = h.await.unwrap();
        assert_eq!(st, StatusCode::CREATED);
    }
    let (q_st, _) = q_handle.await.unwrap();
    assert_eq!(q_st, StatusCode::CREATED);

    // After all concurrent tasks finish, query at final watermark MUST contain all 8 entities!
    let (st, final_q) = send_json(&app, "GET", "/queries/conc-q", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(final_q["processing_watermark"], 8);
    assert_eq!(final_q["confirmed_count"], 8);
}

#[tokio::test]
async fn v02_extract_endpoint_and_watermark_status() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("extract_api.db"), EngineConfig::default()).unwrap();
    let app = build_router(engine);

    let (st, wm0) = send_json(&app, "GET", "/watermark", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wm0["committed_watermark"], 0);
    assert_eq!(wm0["processed_watermark"], 0);
    assert_eq!(wm0["lag"], 0);

    let payload = json!({
        "document_id": "doc-ext-A",
        "entity_id": "A",
        "version": 1,
        "source_timestamp": "2026-12-18T10:00:00Z",
        "content": "Supplier A certification_active[2026-01-01..2028-01-01]=true contract_expiry=2027-06-30 country=IN risk_score=pending",
        "idempotency_key": "ext-a1"
    });
    let (st, res) = send_json(&app, "POST", "/documents/extract", Some(payload.clone())).await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(res["extractor_version"], "structured-kv-v1");
    assert_eq!(res["extracted_fact_count"], 4);
    assert_eq!(res["mutation"]["receipt"]["watermark"], 1);

    // Identical retry -> 200 OK
    let (st, dup) = send_json(&app, "POST", "/documents/extract", Some(payload)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dup["mutation"]["receipt"]["deduplicated"], true);

    // Malformed recognized schema field -> 422
    let (st, err) = send_json(
        &app,
        "POST",
        "/documents/extract",
        Some(json!({
            "document_id": "doc-ext-bad",
            "entity_id": "B",
            "version": 1,
            "source_timestamp": "2026-12-18T10:00:00Z",
            "content": "Supplier B risk_score=999",
            "idempotency_key": "ext-bad"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "VALUE_OUT_OF_RANGE");

    let (st, q) = send_json(
        &app,
        "POST",
        "/queries",
        Some(json!({
            "query_id": "q-ext",
            "as_of": "2026-12-18",
            "predicates": [
                {"field": "certification_active", "op": "eq", "value": true},
                {"field": "risk_score", "op": "lte", "value": 30}
            ],
            "projection": "entities"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(q["confirmed_entities"], json!([]));
    assert_eq!(q["unresolved_entities"], json!(["A"]));
}

#[tokio::test]
async fn t13_extended_validation_pagination_and_conflicts() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("t13_ext.db"), EngineConfig::default()).unwrap();
    let app = build_router(engine);

    // Invalid search top_k bounds & future watermark
    let (st, err) = send_json(
        &app,
        "POST",
        "/search",
        Some(json!({"text": "hi", "top_k": 0})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "INVALID_TOP_K");

    let (st, _) = send_json(
        &app,
        "POST",
        "/search",
        Some(json!({"text": "hi", "top_k": 101})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, _) = send_json(
        &app,
        "POST",
        "/search",
        Some(json!({"text": "hi", "top_k": 5, "watermark": 99})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Invalid changes query params
    let (st, _) = send_json(&app, "GET", "/changes?after=abc", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = send_json(&app, "GET", "/changes?after=-1", None).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _) = send_json(&app, "GET", "/changes?limit=0", None).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _) = send_json(&app, "GET", "/changes?limit=501", None).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Invalid document mutations (duplicate attr, bad risk_score, invalid calendar date, valid_from >= valid_to, lexical with facts, bad tombstone)
    let (st, err) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "d-dup", "entity_id": "E1", "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z", "content": "abc", "tombstone": false,
            "facts": [
                {"attribute": "country", "status": "known", "value": "IN", "span": {"start": 0, "end": 1}},
                {"attribute": "country", "status": "known", "value": "US", "span": {"start": 1, "end": 2}}
            ],
            "extractor_version": "v1", "idempotency_key": "k-dup"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "DUPLICATE_ATTRIBUTE");

    let (st, err) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "d-bad-int", "entity_id": "E1", "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z", "content": "abc", "tombstone": false,
            "facts": [{"attribute": "risk_score", "status": "known", "value": 101, "span": {"start": 0, "end": 1}}],
            "extractor_version": "v1", "idempotency_key": "k-bad-int"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "VALUE_OUT_OF_RANGE");

    let (st, err) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "d-bad-date", "entity_id": "E1", "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z", "content": "abc", "tombstone": false,
            "facts": [{"attribute": "contract_expiry", "status": "known", "value": "2026-02-30", "span": {"start": 0, "end": 1}}],
            "extractor_version": "v1", "idempotency_key": "k-bad-date"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "INVALID_DATE");

    let (st, err) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "d-bad-iv", "entity_id": "E1", "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z", "content": "abc", "tombstone": false,
            "facts": [{"attribute": "country", "status": "known", "value": "IN", "span": {"start": 0, "end": 1}, "valid_from": "2026-12-18", "valid_to": "2026-12-18"}],
            "extractor_version": "v1", "idempotency_key": "k-bad-iv"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "INVALID_VALIDITY_INTERVAL");

    let (st, err) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "d-lex", "entity_id": null, "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z", "content": "abc", "tombstone": false,
            "facts": [{"attribute": "country", "status": "known", "value": "IN", "span": {"start": 0, "end": 1}}],
            "extractor_version": "v1", "idempotency_key": "k-lex"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "LEXICAL_DOC_WITH_FACTS");

    let (st, err) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "d-missing", "entity_id": null, "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z", "content": "", "tombstone": true,
            "facts": [], "extractor_version": "v1", "idempotency_key": "k-tomb"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "TOMBSTONE_FOR_NONEXISTENT_DOCUMENT");

    // Insert 2 valid docs, verify /changes pagination returns whole mutation groups only
    for i in 1..=2 {
        let (st, _) = send_json(
            &app,
            "POST",
            "/documents",
            Some(json!({
                "document_id": format!("doc-p{i}"), "entity_id": format!("P{i}"), "version": 1,
                "source_timestamp": "2026-12-18T09:00:00Z", "content": "country=IN", "tombstone": false,
                "facts": [{"attribute": "country", "status": "known", "value": "IN", "span": {"start": 0, "end": 10}}],
                "extractor_version": "v1", "idempotency_key": format!("k-p{i}")
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    let (st, page1) = send_json(&app, "GET", "/changes?after=0&limit=1", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(page1["changes"].as_array().unwrap().len(), 1);
    assert_eq!(page1["changes"][0]["watermark"], 1);
    let (st, page2) = send_json(&app, "GET", "/changes?after=1&limit=1", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(page2["changes"].as_array().unwrap().len(), 1);
    assert_eq!(page2["changes"][0]["watermark"], 2);

    // 409 conflict on stale version & 409 on same query_id with different plan
    let (st, err) = send_json(
        &app,
        "POST",
        "/documents",
        Some(json!({
            "document_id": "doc-p1", "entity_id": "P1", "version": 1,
            "source_timestamp": "2026-12-18T09:00:00Z", "content": "country=US", "tombstone": false,
            "facts": [{"attribute": "country", "status": "known", "value": "US", "span": {"start": 0, "end": 10}}],
            "extractor_version": "v1", "idempotency_key": "k-p1-stale"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["code"], "STALE_VERSION");

    // 17 predicates rejected with TOO_MANY_PREDICATES
    let preds: Vec<Value> = (0..17)
        .map(|i| json!({"field": "risk_score", "op": "gte", "value": i}))
        .collect();
    let (st, err) = send_json(
        &app,
        "POST",
        "/queries",
        Some(json!({"query_id": "too-many", "as_of": "2026-12-18", "predicates": preds, "projection": "entities"})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["code"], "TOO_MANY_PREDICATES");

    // Contradictory query is valid and returns 0 confirmed members
    let (st, cq) = send_json(
        &app,
        "POST",
        "/queries",
        Some(json!({
            "query_id": "contra",
            "as_of": "2026-12-18",
            "predicates": [
                {"field": "risk_score", "op": "lt", "value": 10},
                {"field": "risk_score", "op": "gt", "value": 90}
            ],
            "projection": "entities"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(cq["confirmed_entities"], json!([]));

    let (st, err) = send_json(
        &app,
        "POST",
        "/queries",
        Some(json!({
            "query_id": "contra",
            "as_of": "2026-12-19",
            "predicates": [{"field": "risk_score", "op": "lt", "value": 10}],
            "projection": "entities"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["code"], "QUERY_PLAN_CONFLICT");

    // Bad watermark query syntax -> 400
    let (st, _) = send_json(&app, "GET", "/queries/contra?watermark=abc", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = send_json(&app, "GET", "/queries/contra?watermark=-1", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn native_dense_http_uses_pinned_revision_and_embedding_clocks() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("dense.db"), EngineConfig::default()).unwrap();
    let app = build_router(engine);
    let (st, model) = send_json(&app, "POST", "/vectors/models", Some(json!({
        "repository":"local/test", "revision":"a".repeat(40),"dimension":2,"pooling":"manual","normalization":"l2"
    }))).await;
    assert_eq!(st, StatusCode::OK);
    let fingerprint = model["fingerprint"].as_str().unwrap();
    let doc = |version| {
        json!({
            "document_id":"native-doc","version":version,"source_timestamp":"2026-12-18T09:00:00Z",
            "content":format!("revision {version}"),"tombstone":false,"facts":[],
            "extractor_version":"manual","idempotency_key":format!("native-{version}")
        })
    };
    let (st, receipt) = send_json(&app, "POST", "/documents", Some(doc(1))).await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, jobs) = send_json(
        &app,
        "POST",
        "/vectors/pending",
        Some(json!({"model":fingerprint,"limit":10})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(jobs.as_array().unwrap().len(), 1);
    let (st, payload) = send_json(
        &app,
        "POST",
        "/vectors/job-content",
        Some(json!({"model":fingerprint,"revision_id":jobs[0]["revision_id"]})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(payload["content"], "revision 1");
    assert_eq!(payload["job"]["content_hash"], receipt["content_hash"]);
    let (st,embedding)=send_json(&app,"POST","/vectors/embedding",Some(json!({
        "model":fingerprint,"document_id":"native-doc","version":1,"content_hash":receipt["content_hash"],"vector":[1.0,0.0]
    }))).await;
    assert_eq!(st, StatusCode::OK);
    let e = embedding["embedding_watermark"].as_i64().unwrap();
    let q = |w| json!({"model":fingerprint,"watermark":w,"embedding_watermark":e,"query_vector":[1.0,0.0],"top_k":10});
    let (st, first) = send_json(&app, "POST", "/vectors/search", Some(q(1))).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(first["hits"][0]["version"], 1);
    assert_eq!(first["hits"][0]["score"], 1.0);
    assert_eq!(
        send_json(&app, "POST", "/documents", Some(doc(2))).await.0,
        StatusCode::CREATED
    );
    let (st, missing) = send_json(&app, "POST", "/vectors/search", Some(q(2))).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(missing["code"], "INCOMPLETE_EMBEDDINGS");
    assert_eq!(
        send_json(&app, "POST", "/vectors/search", Some(q(1)))
            .await
            .1,
        first
    );
}

#[tokio::test]
async fn experimental_native_endpoints_are_disabled_on_non_loopback_listener() {
    let dir = tempdir().unwrap();
    let engine = Engine::open(dir.path().join("restricted.db"), EngineConfig::default()).unwrap();
    let app = inferra_api::routes::build_router_for_listener(engine, false);
    let (status, _) = send_json(&app, "GET", "/health", None).await;
    assert_eq!(status, StatusCode::OK);
    for uri in [
        "/vectors/job-content",
        "/vectors/models",
        "/typed/annotations",
        "/typed/search",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
}
