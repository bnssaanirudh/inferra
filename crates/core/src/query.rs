use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::schema::{
    parse_strict_iso_date, sha256_hex, validate_non_empty_id, FactStatus, FieldName, Operator,
    Span, TypedValue, ValidatedFact, MAX_ID_LEN,
};

pub const MAX_PREDICATES_PER_QUERY: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    Entities,
    Count,
}

impl Projection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Entities => "entities",
            Self::Count => "count",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredicateInput {
    pub field: String,
    pub op: String,
    pub value: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedQueryInput {
    pub query_id: String,
    pub as_of: String,
    pub predicates: Vec<PredicateInput>,
    pub projection: Projection,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CanonicalPredicate {
    pub field: FieldName,
    pub op: Operator,
    pub value: TypedValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalQueryPlan {
    pub query_id: String,
    pub as_of: NaiveDate,
    pub predicates: Vec<CanonicalPredicate>,
    pub projection: Projection,
    pub plan_hash: String,
}

impl CanonicalQueryPlan {
    pub fn compile(input: TypedQueryInput) -> Result<Self, CoreError> {
        validate_non_empty_id("query_id", &input.query_id, MAX_ID_LEN)?;
        let as_of = parse_strict_iso_date(&input.as_of)?;

        if input.predicates.is_empty() {
            return Err(CoreError::validation(
                "EMPTY_PREDICATES",
                "query must contain at least one predicate",
            ));
        }
        if input.predicates.len() > MAX_PREDICATES_PER_QUERY {
            return Err(CoreError::validation(
                "TOO_MANY_PREDICATES",
                format!("query exceeds max {MAX_PREDICATES_PER_QUERY} predicates"),
            ));
        }

        let mut canonical_preds = BTreeSet::new();
        for pred in input.predicates {
            let field = FieldName::parse(&pred.field)?;
            let op = Operator::parse(&pred.op)?;
            if !op.is_allowed_for(field.field_type()) {
                return Err(CoreError::validation(
                    "UNSUPPORTED_OPERATOR",
                    format!(
                        "operator '{}' is not supported for field '{}'",
                        op.as_str(),
                        field.as_str()
                    ),
                ));
            }
            if pred.value.is_null() {
                return Err(CoreError::validation(
                    "NULL_PREDICATE_LITERAL",
                    format!(
                        "predicate for '{}' cannot have null literal",
                        field.as_str()
                    ),
                ));
            }
            let value = TypedValue::from_json_for_field(field, &pred.value)?;
            canonical_preds.insert(CanonicalPredicate { field, op, value });
        }

        let predicates: Vec<CanonicalPredicate> = canonical_preds.into_iter().collect();
        let plan_hash = compute_plan_hash(as_of, &predicates, input.projection);

        Ok(Self {
            query_id: input.query_id,
            as_of,
            predicates,
            projection: input.projection,
            plan_hash,
        })
    }

    pub fn referenced_fields(&self) -> BTreeSet<FieldName> {
        self.predicates.iter().map(|p| p.field).collect()
    }
}

#[derive(Serialize)]
struct PlanHashPayload<'a> {
    as_of: NaiveDate,
    predicates: &'a [CanonicalPredicate],
    projection: Projection,
}

fn compute_plan_hash(
    as_of: NaiveDate,
    predicates: &[CanonicalPredicate],
    projection: Projection,
) -> String {
    let payload = PlanHashPayload {
        as_of,
        predicates,
        projection,
    };
    let bytes = serde_json::to_vec(&payload).expect("canonical plan serializes");
    sha256_hex(&bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TruthValue {
    True,
    False,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    MissingFact,
    ExplicitUnknown,
    OutOfValidity,
}

impl UnknownReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingFact => "missing_fact",
            Self::ExplicitUnknown => "explicit_unknown",
            Self::OutOfValidity => "out_of_validity",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "missing_fact" => Ok(Self::MissingFact),
            "explicit_unknown" => Ok(Self::ExplicitUnknown),
            "out_of_validity" => Ok(Self::OutOfValidity),
            _ => Err(CoreError::validation(
                "INVALID_UNKNOWN_REASON",
                format!("unknown reason code '{s}'"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EvidenceRef {
    pub entity_id: String,
    pub field: FieldName,
    pub document_id: String,
    pub version: i64,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UnresolvedReasonRef {
    pub entity_id: String,
    pub field: FieldName,
    pub reason: UnknownReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityEvalOutcome {
    Match { evidence: Vec<EvidenceRef> },
    NonMatch,
    Unknown { reasons: Vec<UnresolvedReasonRef> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFact {
    pub attribute: FieldName,
    pub status: FactStatus,
    pub value: Option<TypedValue>,
    pub span: Span,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
}

impl From<&ValidatedFact> for StoredFact {
    fn from(f: &ValidatedFact) -> Self {
        Self {
            attribute: f.attribute,
            status: f.status,
            value: f.value.clone(),
            span: f.span,
            valid_from: f.valid_from,
            valid_to: f.valid_to,
        }
    }
}

/// Evaluate a canonical query plan against one live entity's visible facts using Kleene 3VL.
pub fn evaluate_entity(
    plan: &CanonicalQueryPlan,
    entity_id: &str,
    document_id: &str,
    version: i64,
    facts: &[StoredFact],
) -> EntityEvalOutcome {
    let fact_map: BTreeMap<FieldName, &StoredFact> =
        facts.iter().map(|f| (f.attribute, f)).collect();

    let mut evidence = Vec::new();
    let mut unknown_reasons = Vec::new();
    let mut has_false = false;

    for pred in &plan.predicates {
        match fact_map.get(&pred.field) {
            None => {
                unknown_reasons.push(UnresolvedReasonRef {
                    entity_id: entity_id.to_owned(),
                    field: pred.field,
                    reason: UnknownReason::MissingFact,
                });
            }
            Some(fact) => {
                if fact.status == FactStatus::Unknown {
                    unknown_reasons.push(UnresolvedReasonRef {
                        entity_id: entity_id.to_owned(),
                        field: pred.field,
                        reason: UnknownReason::ExplicitUnknown,
                    });
                    continue;
                }
                let in_validity = fact.valid_from.is_none_or(|vf| plan.as_of >= vf)
                    && fact.valid_to.is_none_or(|vt| plan.as_of < vt);
                if !in_validity {
                    unknown_reasons.push(UnresolvedReasonRef {
                        entity_id: entity_id.to_owned(),
                        field: pred.field,
                        reason: UnknownReason::OutOfValidity,
                    });
                    continue;
                }

                let val = fact
                    .value
                    .as_ref()
                    .expect("known validated fact must carry typed value");
                match val.eval_cmp(pred.op, &pred.value) {
                    Ok(true) => {
                        evidence.push(EvidenceRef {
                            entity_id: entity_id.to_owned(),
                            field: pred.field,
                            document_id: document_id.to_owned(),
                            version,
                            span: fact.span,
                        });
                    }
                    Ok(false) => {
                        has_false = true;
                        break;
                    }
                    Err(_) => {
                        has_false = true;
                        break;
                    }
                }
            }
        }
    }

    if has_false {
        EntityEvalOutcome::NonMatch
    } else if unknown_reasons.is_empty() {
        evidence.sort();
        evidence.dedup();
        EntityEvalOutcome::Match { evidence }
    } else {
        unknown_reasons.sort();
        unknown_reasons.dedup();
        EntityEvalOutcome::Unknown {
            reasons: unknown_reasons,
        }
    }
}

#[derive(Serialize)]
struct ResultHashEntitiesPayload<'a> {
    projection: Projection,
    confirmed_entities: &'a [String],
    unresolved_entities: &'a [String],
}

#[derive(Serialize)]
struct ResultHashCountPayload {
    projection: Projection,
    confirmed_count: usize,
    unresolved_count: usize,
}

/// Hash the canonical semantic answer payload, excluding timestamps and watermarks.
pub fn compute_result_hash(
    projection: Projection,
    confirmed_entities: &[String],
    unresolved_entities: &[String],
) -> String {
    let bytes = match projection {
        Projection::Entities => {
            let mut c = confirmed_entities.to_vec();
            c.sort();
            let mut u = unresolved_entities.to_vec();
            u.sort();
            serde_json::to_vec(&ResultHashEntitiesPayload {
                projection,
                confirmed_entities: &c,
                unresolved_entities: &u,
            })
            .expect("result hash payload serializes")
        }
        Projection::Count => serde_json::to_vec(&ResultHashCountPayload {
            projection,
            confirmed_count: confirmed_entities.len(),
            unresolved_count: unresolved_entities.len(),
        })
        .expect("result hash count payload serializes"),
    };
    sha256_hex(&bytes)
}

#[derive(Serialize)]
struct ProvenanceHashPayload<'a> {
    evidence: &'a [EvidenceRef],
    unresolved_reasons: &'a [UnresolvedReasonRef],
}

/// Hash supporting evidence references and unresolved field codes, excluding timestamps/watermarks.
pub fn compute_provenance_hash(
    evidence: &[EvidenceRef],
    unresolved_reasons: &[UnresolvedReasonRef],
) -> String {
    let mut ev = evidence.to_vec();
    ev.sort();
    ev.dedup();
    let mut ur = unresolved_reasons.to_vec();
    ur.sort();
    ur.dedup();
    let bytes = serde_json::to_vec(&ProvenanceHashPayload {
        evidence: &ev,
        unresolved_reasons: &ur,
    })
    .expect("provenance payload serializes");
    sha256_hex(&bytes)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryAnswer {
    pub query_id: String,
    pub plan_hash: String,
    pub as_of: NaiveDate,
    pub projection: Projection,
    pub scope: String,
    pub processing_watermark: i64,
    pub requested_watermark: i64,
    pub last_evaluated_watermark: i64,
    pub freshness: String,
    pub confirmed_entities: Option<Vec<String>>,
    pub unresolved_entities: Option<Vec<String>>,
    pub confirmed_count: usize,
    pub unresolved_count: usize,
    pub evidence: Vec<EvidenceRef>,
    pub unresolved_reasons: Vec<UnresolvedReasonRef>,
    pub result_hash: String,
    pub provenance_hash: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_valued_logic_handles_false_overriding_unknown_and_half_open_validity() {
        let plan = CanonicalQueryPlan::compile(TypedQueryInput {
            query_id: "q1".into(),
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
        })
        .unwrap();

        // Missing certification_active + known failing contract_expiry => NON_MATCH (FALSE overrides UNKNOWN)
        let facts = vec![StoredFact {
            attribute: FieldName::ContractExpiry,
            status: FactStatus::Known,
            value: Some(TypedValue::Date(
                NaiveDate::from_ymd_opt(2026, 12, 17).unwrap(),
            )),
            span: Span { start: 0, end: 10 },
            valid_from: None,
            valid_to: None,
        }];
        assert_eq!(
            evaluate_entity(&plan, "E1", "doc-1", 1, &facts),
            EntityEvalOutcome::NonMatch
        );

        // valid_to == as_of (2026-12-18) => half-open [valid_from, valid_to) excludes 2026-12-18 => UNKNOWN
        let facts_expired = vec![
            StoredFact {
                attribute: FieldName::CertificationActive,
                status: FactStatus::Known,
                value: Some(TypedValue::Boolean(true)),
                span: Span { start: 0, end: 5 },
                valid_from: Some(NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()),
                valid_to: Some(NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()),
            },
            StoredFact {
                attribute: FieldName::ContractExpiry,
                status: FactStatus::Known,
                value: Some(TypedValue::Date(
                    NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(),
                )),
                span: Span { start: 6, end: 16 },
                valid_from: None,
                valid_to: None,
            },
        ];
        match evaluate_entity(&plan, "E2", "doc-2", 1, &facts_expired) {
            EntityEvalOutcome::Unknown { reasons } => {
                assert_eq!(reasons.len(), 1);
                assert_eq!(reasons[0].field, FieldName::CertificationActive);
                assert_eq!(reasons[0].reason, UnknownReason::OutOfValidity);
            }
            other => panic!("expected Unknown, got {other:?}"),
        }
    }
}
