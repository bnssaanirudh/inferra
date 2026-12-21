use inferra_core::{sha256_hex, DocumentMutationInput};
use inferra_storage::{
    native_typed::{AnnotationInput, SchemaInput, TypedSearchInput},
    Storage,
};
use serde_json::{json, Value};
use tempfile::tempdir;

fn write(s: &Storage, id: &str, version: i64, content: &str, dead: bool) {
    s.apply_mutation_history_only(DocumentMutationInput {
        document_id: id.into(),
        entity_id: None,
        version,
        source_timestamp: "2026-12-18T10:00:00Z".into(),
        content: content.into(),
        tombstone: dead,
        facts: vec![],
        extractor_version: "typed-fixture".into(),
        idempotency_key: format!("{id}-{version}"),
    })
    .unwrap();
}
fn schema() -> SchemaInput {
    serde_json::from_value(json!({"schema_id":"filing","version":1,"fields":{
        "amount":{"type":"decimal","unit":"EUR"},"market":{"type":"string"},"active":{"type":"boolean"}
    }})).unwrap()
}
fn annotate(
    s: &Storage,
    id: &str,
    version: i64,
    content: &str,
    facts: Value,
    reviewer: &str,
) -> i64 {
    s.annotate_native(
        serde_json::from_value::<AnnotationInput>(json!({
            "schema_id":"filing","schema_version":1,"document_id":id,"document_version":version,
            "content_hash":sha256_hex(content.as_bytes()),"reviewer":reviewer,"facts":facts
        }))
        .unwrap(),
    )
    .unwrap()
    .annotation_watermark
}
fn query(
    s: &Storage,
    w: i64,
    a: i64,
    p: Value,
    as_of: &str,
) -> inferra_storage::native_typed::TypedSearchResponse {
    s.query_native(
        serde_json::from_value::<TypedSearchInput>(json!({
            "schema_id":"filing","schema_version":1,"watermark":w,"annotation_watermark":a,
            "as_of":as_of,"predicates":p
        }))
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn native_generic_decimal_units_history_unknown_and_utf8() {
    let d = tempdir().unwrap();
    let path = d.path().join("typed.db");
    let s = Storage::open(&path).unwrap();
    s.register_native_schema(schema()).unwrap();
    write(&s, "A", 1, "€ 123.450", false);
    write(&s, "B", 1, "150", false);
    let a = annotate(
        &s,
        "A",
        1,
        "€ 123.450",
        json!([{"field":"amount","status":"known","value":"123.450","unit":"EUR","span":[4,11],"valid_from":"2026-01-01","valid_to":"2027-01-01"}]),
        "reviewer",
    );
    assert_eq!(a, 1);
    let b = annotate(
        &s,
        "B",
        1,
        "150",
        json!([{"field":"amount","status":"known","value":"150","unit":"EUR","span":[0,3]}]),
        "reviewer",
    );
    let p = json!([{"field":"amount","op":"gte","value":"100","unit":"EUR"}]);
    let old = query(&s, 2, a, p.clone(), "2026-12-18");
    assert_eq!(old.confirmed, vec!["A"]);
    assert_eq!(old.unresolved, vec!["B"]);
    assert_eq!(old.evidence[0].quote, "123.450");
    assert_eq!(
        query(&s, 2, b, p.clone(), "2026-12-18").confirmed,
        vec!["A", "B"]
    );
    assert_eq!(
        query(
            &s,
            2,
            b,
            json!([{"field":"amount","op":"gt","value":"123.450000000000000001","unit":"EUR"}]),
            "2026-12-18"
        )
        .confirmed,
        vec!["B"]
    );
    assert_eq!(
        query(&s, 2, b, p.clone(), "2027-01-01").unresolved,
        vec!["A"]
    );
    let false_dominates = query(
        &s,
        2,
        b,
        json!([{"field":"amount","op":"lt","value":"100","unit":"EUR"},{"field":"market","op":"eq","value":"EU"}]),
        "2026-12-18",
    );
    assert_eq!(false_dominates.rejected_count, 2);
    assert!(false_dominates.unresolved.is_empty());
    write(&s, "A", 2, "90", false);
    assert_eq!(
        query(&s, 3, b, p.clone(), "2026-12-18").unresolved,
        vec!["A"]
    );
    let c = annotate(
        &s,
        "A",
        2,
        "90",
        json!([{"field":"amount","status":"known","value":"90","unit":"EUR","span":[0,2]}]),
        "reviewer",
    );
    assert_eq!(
        query(&s, 3, c, p.clone(), "2026-12-18").confirmed,
        vec!["B"]
    );
    write(&s, "B", 2, "", true);
    assert!(query(&s, 4, c, p.clone(), "2026-12-18")
        .confirmed
        .is_empty());
    drop(s);
    let reopen = Storage::open(&path).unwrap();
    assert_eq!(query(&reopen, 2, a, p, "2026-12-18"), old);
}

#[test]
fn invalid_annotations_schema_conflicts_and_corrections() {
    let d = tempdir().unwrap();
    let s = Storage::open(d.path().join("typed.db")).unwrap();
    let sc = schema();
    let first = s.register_native_schema(sc.clone()).unwrap();
    assert_eq!(
        s.register_native_schema(sc).unwrap().schema_hash,
        first.schema_hash
    );
    assert!(s
        .register_native_schema(
            serde_json::from_value(
                json!({"schema_id":"filing","version":1,"fields":{"x":{"type":"integer"}}})
            )
            .unwrap()
        )
        .is_err());
    assert!(s
        .register_native_schema(
            serde_json::from_value(
                json!({"schema_id":"filing","version":3,"fields":{"x":{"type":"integer"}}})
            )
            .unwrap()
        )
        .is_err());
    write(&s, "A", 1, "€ 100", false);
    for bad in [
        json!({"field":"amount","status":"known","value":100,"unit":"EUR","span":[4,7]}),
        json!({"field":"amount","status":"known","value":"100","unit":"USD","span":[4,7]}),
        json!({"field":"amount","status":"known","value":"100","unit":"EUR","span":[1,7]}),
    ] {
        let req=serde_json::from_value(json!({"schema_id":"filing","schema_version":1,"document_id":"A","document_version":1,"content_hash":sha256_hex("€ 100".as_bytes()),"reviewer":"r","facts":[bad]})).unwrap();
        assert!(s.annotate_native(req).is_err());
    }
    let facts =
        json!([{"field":"amount","status":"known","value":"100","unit":"EUR","span":[4,7]}]);
    let a = annotate(&s, "A", 1, "€ 100", facts.clone(), "r");
    assert_eq!(annotate(&s, "A", 1, "€ 100", facts, "r"), a);
    let b = annotate(
        &s,
        "A",
        1,
        "€ 100",
        json!([{"field":"amount","status":"unknown","reason":"conflicting_context"}]),
        "r2",
    );
    let p = json!([{"field":"amount","op":"eq","value":"100","unit":"EUR"}]);
    assert_eq!(
        query(&s, 1, a, p.clone(), "2026-12-18").confirmed,
        vec!["A"]
    );
    assert_eq!(query(&s, 1, b, p, "2026-12-18").unresolved, vec!["A"]);
}
