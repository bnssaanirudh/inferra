use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::NaiveDate;

use inferra_core::{CanonicalQueryPlan, FactStatus, FieldName, Operator, StoredFact, TypedValue};

#[derive(Debug, Clone)]
struct QueryRef {
    query_id: String,
    as_of: NaiveDate,
}

#[derive(Debug, Clone, Default)]
struct OrderedRefutationIndex<T: Ord> {
    eq_lit: BTreeMap<T, Vec<QueryRef>>,
    ne_lit: BTreeMap<T, Vec<QueryRef>>,
    lt_lit: BTreeMap<T, Vec<QueryRef>>,
    lte_lit: BTreeMap<T, Vec<QueryRef>>,
    gt_lit: BTreeMap<T, Vec<QueryRef>>,
    gte_lit: BTreeMap<T, Vec<QueryRef>>,
}

impl<T: Ord + Clone> OrderedRefutationIndex<T> {
    fn insert(&mut self, op: Operator, val: T, qref: QueryRef) {
        match op {
            Operator::Eq => self.eq_lit.entry(val).or_default().push(qref),
            Operator::Ne => self.ne_lit.entry(val).or_default().push(qref),
            Operator::Lt => self.lt_lit.entry(val).or_default().push(qref),
            Operator::Lte => self.lte_lit.entry(val).or_default().push(qref),
            Operator::Gt => self.gt_lit.entry(val).or_default().push(qref),
            Operator::Gte => self.gte_lit.entry(val).or_default().push(qref),
        }
    }

    /// Collect all query IDs whose predicate on this field is guaranteed FALSE given a known,
    /// in-validity fact value `fact_val` with half-open validity `[vf, vt)`.
    fn collect_refuted(
        &self,
        fact_val: &T,
        vf: Option<NaiveDate>,
        vt: Option<NaiveDate>,
        out: &mut BTreeSet<String>,
    ) {
        let valid_for =
            |as_of: NaiveDate| vf.is_none_or(|d| as_of >= d) && vt.is_none_or(|d| as_of < d);

        // eq T is refuted by fact_val != T
        for (lit, qrefs) in &self.eq_lit {
            if lit != fact_val {
                for qr in qrefs {
                    if valid_for(qr.as_of) {
                        out.insert(qr.query_id.clone());
                    }
                }
            }
        }
        // ne T is refuted by fact_val == T
        if let Some(qrefs) = self.ne_lit.get(fact_val) {
            for qr in qrefs {
                if valid_for(qr.as_of) {
                    out.insert(qr.query_id.clone());
                }
            }
        }
        // lt T is refuted when fact_val >= T (i.e. T <= fact_val)
        for (_, qrefs) in self.lt_lit.range(..=fact_val) {
            for qr in qrefs {
                if valid_for(qr.as_of) {
                    out.insert(qr.query_id.clone());
                }
            }
        }
        // lte T is refuted when fact_val > T (i.e. T < fact_val)
        for (_, qrefs) in self.lte_lit.range(..fact_val) {
            for qr in qrefs {
                if valid_for(qr.as_of) {
                    out.insert(qr.query_id.clone());
                }
            }
        }
        // gt T is refuted when fact_val <= T (i.e. T >= fact_val)
        for (_, qrefs) in self.gt_lit.range(fact_val..) {
            for qr in qrefs {
                if valid_for(qr.as_of) {
                    out.insert(qr.query_id.clone());
                }
            }
        }
        // gte T is refuted when fact_val < T (i.e. T > fact_val)
        use std::ops::Bound;
        for (_, qrefs) in self
            .gte_lit
            .range((Bound::Excluded(fact_val), Bound::Unbounded))
        {
            for qr in qrefs {
                if valid_for(qr.as_of) {
                    out.insert(qr.query_id.clone());
                }
            }
        }
    }
}

/// Inverted predicate-refutation index mapping known-valid facts to queries they provably falsify.
///
/// Soundness invariant: a query `Q` is placed in the refuted set for entity `E` only when at least
/// one predicate `P` in `Q` evaluates to `FALSE` against a known fact of `E` whose `[valid_from,
/// valid_to)` interval contains `Q.as_of`. Missing, explicit-unknown, and out-of-validity facts
/// never refute any query.
#[derive(Debug, Clone, Default)]
pub struct PredicateRefutationIndex {
    bool_eq_true: Vec<QueryRef>,
    bool_eq_false: Vec<QueryRef>,
    str_eq: HashMap<String, Vec<QueryRef>>,
    str_ne: HashMap<String, Vec<QueryRef>>,
    date_idx: OrderedRefutationIndex<NaiveDate>,
    int_idx: OrderedRefutationIndex<i64>,
    plans: BTreeMap<String, CanonicalQueryPlan>,
}

impl PredicateRefutationIndex {
    pub fn build_from_plans(plans: impl IntoIterator<Item = CanonicalQueryPlan>) -> Self {
        let mut idx = Self::default();
        for plan in plans {
            idx.insert_plan(plan);
        }
        idx
    }

    pub fn insert_plan(&mut self, plan: CanonicalQueryPlan) {
        if self.plans.contains_key(&plan.query_id) {
            return;
        }
        let qref = QueryRef {
            query_id: plan.query_id.clone(),
            as_of: plan.as_of,
        };
        for pred in &plan.predicates {
            match (pred.field, &pred.value) {
                (FieldName::CertificationActive, TypedValue::Boolean(b)) => {
                    // `eq true` and `ne false` both demand true; `eq false` and `ne true` demand false.
                    let demands_true = match pred.op {
                        Operator::Eq => *b,
                        Operator::Ne => !*b,
                        _ => continue,
                    };
                    if demands_true {
                        self.bool_eq_true.push(qref.clone());
                    } else {
                        self.bool_eq_false.push(qref.clone());
                    }
                }
                (FieldName::Country, TypedValue::String(s)) => match pred.op {
                    Operator::Eq => self.str_eq.entry(s.clone()).or_default().push(qref.clone()),
                    Operator::Ne => self.str_ne.entry(s.clone()).or_default().push(qref.clone()),
                    _ => {}
                },
                (FieldName::ContractExpiry, TypedValue::Date(d)) => {
                    self.date_idx.insert(pred.op, *d, qref.clone());
                }
                (FieldName::RiskScore, TypedValue::Integer(n)) => {
                    self.int_idx.insert(pred.op, *n, qref.clone());
                }
                _ => {}
            }
        }
        self.plans.insert(plan.query_id.clone(), plan);
    }

    pub fn get_plan(&self, query_id: &str) -> Option<&CanonicalQueryPlan> {
        self.plans.get(query_id)
    }

    pub fn all_query_ids(&self) -> impl Iterator<Item = &str> {
        self.plans.keys().map(String::as_str)
    }

    /// Return all query IDs provably falsified (`NON_MATCH`) by at least one known-valid fact.
    pub fn refuted_queries(&self, facts: &[StoredFact]) -> BTreeSet<String> {
        let mut refuted = BTreeSet::new();

        for fact in facts {
            if fact.status != FactStatus::Known {
                continue;
            }
            let Some(ref val) = fact.value else {
                continue;
            };
            let vf = fact.valid_from;
            let vt = fact.valid_to;
            let valid_for =
                |as_of: NaiveDate| vf.is_none_or(|d| as_of >= d) && vt.is_none_or(|d| as_of < d);

            match (fact.attribute, val) {
                (FieldName::CertificationActive, TypedValue::Boolean(b)) => {
                    let victims = if *b {
                        &self.bool_eq_false
                    } else {
                        &self.bool_eq_true
                    };
                    for qr in victims {
                        if valid_for(qr.as_of) {
                            refuted.insert(qr.query_id.clone());
                        }
                    }
                }
                (FieldName::Country, TypedValue::String(s)) => {
                    for (lit, qrefs) in &self.str_eq {
                        if lit != s {
                            for qr in qrefs {
                                if valid_for(qr.as_of) {
                                    refuted.insert(qr.query_id.clone());
                                }
                            }
                        }
                    }
                    if let Some(qrefs) = self.str_ne.get(s) {
                        for qr in qrefs {
                            if valid_for(qr.as_of) {
                                refuted.insert(qr.query_id.clone());
                            }
                        }
                    }
                }
                (FieldName::ContractExpiry, TypedValue::Date(d)) => {
                    self.date_idx.collect_refuted(d, vf, vt, &mut refuted);
                }
                (FieldName::RiskScore, TypedValue::Integer(n)) => {
                    self.int_idx.collect_refuted(n, vf, vt, &mut refuted);
                }
                _ => {}
            }
        }

        refuted
    }

    /// Return all query IDs that are NOT provably falsified by `facts` (must be evaluated).
    pub fn surviving_queries(&self, facts: &[StoredFact]) -> Vec<String> {
        let refuted = self.refuted_queries(facts);
        self.plans
            .keys()
            .filter(|qid| !refuted.contains(*qid))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inferra_core::{
        evaluate_entity, EntityEvalOutcome, PredicateInput, Projection, Span, TypedQueryInput,
    };

    #[test]
    fn refutation_index_never_refutes_match_or_unknown() {
        let q1 = CanonicalQueryPlan::compile(TypedQueryInput {
            query_id: "q1".into(),
            as_of: "2026-12-18".into(),
            predicates: vec![
                PredicateInput {
                    field: "certification_active".into(),
                    op: "eq".into(),
                    value: serde_json::json!(true),
                },
                PredicateInput {
                    field: "risk_score".into(),
                    op: "lte".into(),
                    value: serde_json::json!(30),
                },
            ],
            projection: Projection::Entities,
        })
        .unwrap();
        let q2 = CanonicalQueryPlan::compile(TypedQueryInput {
            query_id: "q2".into(),
            as_of: "2026-12-18".into(),
            predicates: vec![PredicateInput {
                field: "contract_expiry".into(),
                op: "gte".into(),
                value: serde_json::json!("2026-12-18"),
            }],
            projection: Projection::Entities,
        })
        .unwrap();
        let idx = PredicateRefutationIndex::build_from_plans([q1.clone(), q2.clone()]);

        // Known false cert_active=false refutes q1, NOT q2.
        let f_false = vec![StoredFact {
            attribute: FieldName::CertificationActive,
            status: FactStatus::Known,
            value: Some(TypedValue::Boolean(false)),
            span: Span { start: 0, end: 5 },
            valid_from: None,
            valid_to: None,
        }];
        let refuted = idx.refuted_queries(&f_false);
        assert!(refuted.contains("q1"));
        assert!(!refuted.contains("q2"));
        assert_eq!(
            evaluate_entity(&q1, "E", "d", 1, &f_false),
            EntityEvalOutcome::NonMatch
        );

        // Out-of-validity fact (valid_to == as_of) MUST NOT refute q1!
        let f_expired = vec![StoredFact {
            attribute: FieldName::CertificationActive,
            status: FactStatus::Known,
            value: Some(TypedValue::Boolean(false)),
            span: Span { start: 0, end: 5 },
            valid_from: Some(NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()),
            valid_to: Some(NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()),
        }];
        assert!(idx.refuted_queries(&f_expired).is_empty());

        // Risk score 31 refutes <= 30; risk score 30 does NOT refute <= 30.
        let f_31 = vec![StoredFact {
            attribute: FieldName::RiskScore,
            status: FactStatus::Known,
            value: Some(TypedValue::Integer(31)),
            span: Span { start: 0, end: 2 },
            valid_from: None,
            valid_to: None,
        }];
        assert!(idx.refuted_queries(&f_31).contains("q1"));
        let f_30 = vec![StoredFact {
            attribute: FieldName::RiskScore,
            status: FactStatus::Known,
            value: Some(TypedValue::Integer(30)),
            span: Span { start: 0, end: 2 },
            valid_from: None,
            valid_to: None,
        }];
        assert!(!idx.refuted_queries(&f_30).contains("q1"));
    }
}
