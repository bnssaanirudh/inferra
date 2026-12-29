//! Reviewed generic facts in the native revision database. The supplied reviewer
//! is a local operator assertion, not proof of identity or source-truth.
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use inferra_core::{
    parse_strict_iso_date, sha256_hex, validate_non_empty_id, Operator, MAX_ID_LEN,
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{committed_watermark_tx, Storage, StorageError};

const MAX_FIELDS: usize = 64;
const MAX_SCOPE: usize = 10_000;
const MAX_SPAN_BYTES: usize = 4096;
const MAX_OUTPUT_RECORDS: usize = 10_000;
const MAX_QUOTE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Boolean,
    Integer,
    Decimal,
    String,
    Date,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldSpec {
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaInput {
    pub schema_id: String,
    pub version: i64,
    pub fields: BTreeMap<String, FieldSpec>,
}

#[derive(Debug, Serialize)]
pub struct SchemaReceipt {
    pub schema_hash: String,
    pub created: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase", deny_unknown_fields)]
pub enum ReviewFact {
    Known {
        field: String,
        value: Value,
        unit: Option<String>,
        span: [usize; 2],
        valid_from: Option<String>,
        valid_to: Option<String>,
    },
    Unknown {
        field: String,
        reason: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationInput {
    pub schema_id: String,
    pub schema_version: i64,
    pub document_id: String,
    pub document_version: i64,
    pub content_hash: String,
    pub reviewer: String,
    pub facts: Vec<ReviewFact>,
}

#[derive(Debug, Serialize)]
pub struct AnnotationReceipt {
    pub annotation_watermark: i64,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Reviewed {
    Known {
        value: Value,
        unit: Option<String>,
        span: [usize; 2],
        quote: String,
        valid_from: Option<String>,
        valid_to: Option<String>,
    },
    Unknown {
        reason: String,
    },
}
type Facts = BTreeMap<String, Reviewed>;
type Fields = BTreeMap<String, FieldSpec>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenericPredicate {
    pub field: String,
    pub op: Operator,
    pub value: Value,
    pub unit: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedSearchInput {
    pub schema_id: String,
    pub schema_version: i64,
    pub watermark: i64,
    pub annotation_watermark: i64,
    pub as_of: String,
    pub predicates: Vec<GenericPredicate>,
    pub document_ids: Option<Vec<String>>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct GenericEvidence {
    pub document_id: String,
    pub document_version: i64,
    pub source_watermark: i64,
    pub content_hash: String,
    pub field: String,
    pub value: Value,
    pub unit: Option<String>,
    pub span: [usize; 2],
    pub quote: String,
    pub annotation_watermark: i64,
    pub reviewer: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct GenericReason {
    pub document_id: String,
    pub field: String,
    pub reason: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct TypedSearchResponse {
    pub schema_id: String,
    pub schema_version: i64,
    pub schema_hash: String,
    pub watermark: i64,
    pub annotation_watermark: i64,
    pub as_of: String,
    pub confirmed: Vec<String>,
    pub unresolved: Vec<String>,
    pub rejected_count: usize,
    pub confirmed_count: usize,
    pub unresolved_count: usize,
    pub evidence: Vec<GenericEvidence>,
    pub unresolved_reasons: Vec<GenericReason>,
    pub plan_hash: String,
    pub result_hash: String,
    pub provenance_hash: String,
}

fn invalid(msg: &str) -> StorageError {
    StorageError::validation("INVALID_NATIVE_TYPED_REQUEST", msg)
}
fn serialize<T: Serialize>(value: &T) -> Result<String, StorageError> {
    serde_json::to_string(value)
        .map_err(|_| StorageError::Internal("native typed serialization failed".into()))
}
fn hash<T: Serialize>(value: &T) -> Result<String, StorageError> {
    Ok(sha256_hex(serialize(value)?.as_bytes()))
}

fn decimal(raw: &str) -> Result<String, StorageError> {
    if raw.is_empty() || raw.len() > 128 {
        return Err(invalid("invalid decimal length"));
    }
    let (neg, raw) = raw.strip_prefix('-').map_or((false, raw), |s| (true, s));
    let (whole, frac) = raw
        .split_once('.')
        .map_or((raw, None), |(w, f)| (w, Some(f)));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || frac.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(invalid(
            "decimal requires a signed base-10 string without exponent",
        ));
    }
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let frac = frac.unwrap_or("").trim_end_matches('0');
    let sign = if neg && (whole != "0" || !frac.is_empty()) {
        "-"
    } else {
        ""
    };
    Ok(if frac.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{frac}")
    })
}

fn decimal_cmp(a: &str, b: &str) -> Ordering {
    fn parts(s: &str) -> (bool, &str, &str) {
        let (neg, s) = s.strip_prefix('-').map_or((false, s), |x| (true, x));
        let (w, f) = s.split_once('.').unwrap_or((s, ""));
        (neg, w, f)
    }
    let (an, aw, af) = parts(a);
    let (bn, bw, bf) = parts(b);
    if an != bn {
        return if an {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let ord = aw
        .len()
        .cmp(&bw.len())
        .then_with(|| aw.cmp(bw))
        .then_with(|| af.cmp(bf));
    if an {
        ord.reverse()
    } else {
        ord
    }
}

fn checked_date(date: &str) -> Result<(), StorageError> {
    if date.starts_with("0000-") {
        return Err(invalid(
            "year zero is not an ISO calendar date in this catalog",
        ));
    }
    parse_strict_iso_date(date)?;
    Ok(())
}

fn normalize(spec: &FieldSpec, value: Value, unit: &Option<String>) -> Result<Value, StorageError> {
    if &spec.unit != unit {
        return Err(invalid("explicit unit mismatch"));
    }
    match spec.kind {
        Kind::Boolean if value.is_boolean() => Ok(value),
        Kind::Integer if value.as_i64().is_some() => Ok(value),
        Kind::String if value.as_str().is_some_and(|s| s.len() <= 4096) => Ok(value),
        Kind::Date => {
            checked_date(
                value
                    .as_str()
                    .ok_or_else(|| invalid("date must be a string"))?,
            )?;
            Ok(value)
        }
        Kind::Decimal => Ok(Value::String(decimal(
            value
                .as_str()
                .ok_or_else(|| invalid("decimal must be a string"))?,
        )?)),
        _ => Err(invalid("typed literal has invalid type or length")),
    }
}

fn compare(spec: &FieldSpec, a: &Value, op: Operator, b: &Value) -> Result<bool, StorageError> {
    let ord = match spec.kind {
        Kind::Integer => a
            .as_i64()
            .ok_or_else(|| invalid("invalid stored integer"))?
            .cmp(&b.as_i64().ok_or_else(|| invalid("invalid integer"))?),
        Kind::Boolean => a
            .as_bool()
            .ok_or_else(|| invalid("invalid stored boolean"))?
            .cmp(&b.as_bool().ok_or_else(|| invalid("invalid boolean"))?),
        Kind::Decimal => decimal_cmp(
            a.as_str()
                .ok_or_else(|| invalid("invalid stored decimal"))?,
            b.as_str().ok_or_else(|| invalid("invalid decimal"))?,
        ),
        _ => a
            .as_str()
            .ok_or_else(|| invalid("invalid stored string"))?
            .cmp(b.as_str().ok_or_else(|| invalid("invalid string"))?),
    };
    Ok(match op {
        Operator::Eq => ord == Ordering::Equal,
        Operator::Ne => ord != Ordering::Equal,
        Operator::Lt => ord == Ordering::Less,
        Operator::Lte => ord != Ordering::Greater,
        Operator::Gt => ord == Ordering::Greater,
        Operator::Gte => ord != Ordering::Less,
    })
}

fn load_schema(tx: &Transaction<'_>, id: &str, v: i64) -> Result<(Fields, String), StorageError> {
    let (raw, fingerprint): (String, String) = tx
        .query_row(
            "SELECT fields_json,schema_hash FROM native_schemas WHERE schema_id=?1 AND version=?2",
            params![id, v],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| {
            StorageError::not_found("SCHEMA_NOT_FOUND", "unknown native schema version")
        })?;
    let fields: Fields = serde_json::from_str(&raw)
        .map_err(|_| StorageError::Internal("stored schema invalid".into()))?;
    if hash(&(&id, v, &fields))? != fingerprint {
        return Err(StorageError::Internal("schema hash mismatch".into()));
    }
    Ok((fields, fingerprint))
}

impl Storage {
    pub fn register_native_schema(&self, req: SchemaInput) -> Result<SchemaReceipt, StorageError> {
        validate_non_empty_id("schema_id", &req.schema_id, MAX_ID_LEN)?;
        if req.version < 1 || !(1..=MAX_FIELDS).contains(&req.fields.len()) {
            return Err(invalid("schema version/field count invalid"));
        }
        for (name, spec) in &req.fields {
            validate_non_empty_id("field", name, MAX_ID_LEN)?;
            if let Some(unit) = &spec.unit {
                validate_non_empty_id("unit", unit, MAX_ID_LEN)?;
                if !matches!(spec.kind, Kind::Integer | Kind::Decimal) {
                    return Err(invalid("units require numeric fields"));
                }
            }
        }
        let raw = serialize(&req.fields)?;
        let fingerprint = hash(&(&req.schema_id, req.version, &req.fields))?;
        self.with_write_tx(|tx, _| {
            let prior: Option<String> = tx
                .query_row(
                    "SELECT schema_hash FROM native_schemas WHERE schema_id=?1 AND version=?2",
                    params![req.schema_id, req.version],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(prior) = prior {
                if prior != fingerprint {
                    return Err(StorageError::conflict(
                        "SCHEMA_CONFLICT",
                        "schema version is immutable",
                    ));
                }
                load_schema(tx, &req.schema_id, req.version)?;
                return Ok(SchemaReceipt {
                    schema_hash: fingerprint,
                    created: false,
                });
            }
            let last: i64 = tx.query_row(
                "SELECT COALESCE(MAX(version),0) FROM native_schemas WHERE schema_id=?1",
                [&req.schema_id],
                |r| r.get(0),
            )?;
            if last.checked_add(1) != Some(req.version) {
                return Err(invalid("schema versions must be consecutive"));
            }
            tx.execute(
                "INSERT INTO native_schemas VALUES (?1,?2,?3,?4)",
                params![req.schema_id, req.version, raw, fingerprint],
            )?;
            Ok(SchemaReceipt {
                schema_hash: fingerprint,
                created: true,
            })
        })
    }

    pub fn annotate_native(&self, req: AnnotationInput) -> Result<AnnotationReceipt, StorageError> {
        validate_non_empty_id("reviewer", &req.reviewer, MAX_ID_LEN)?;
        if req.facts.len() > MAX_FIELDS {
            return Err(invalid("too many reviewed facts"));
        }
        self.with_write_tx(|tx,_|{
            let (fields,_)=load_schema(tx,&req.schema_id,req.schema_version)?;
            let (rev,content,content_hash):(i64,String,String)=tx.query_row(
                "SELECT revision_id,content,content_hash FROM revisions WHERE document_id=?1 AND version=?2 AND tombstone=0",params![req.document_id,req.document_version],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
            ).optional()?.ok_or_else(||StorageError::not_found("REVISION_NOT_FOUND","review requires a non-tombstone revision"))?;
            if sha256_hex(content.as_bytes())!=content_hash{return Err(StorageError::Internal("source content hash mismatch".into()));}
            if req.content_hash!=content_hash{return Err(StorageError::conflict("CONTENT_HASH_MISMATCH","review does not identify source revision bytes"));}
            let mut facts=Facts::new();
            for fact in req.facts{
                let (field,reviewed)=match fact{
                    ReviewFact::Unknown{field,reason}=>{validate_non_empty_id("reason",&reason,MAX_ID_LEN)?;(field,Reviewed::Unknown{reason})},
                    ReviewFact::Known{field,value,unit,span,valid_from,valid_to}=>{
                        let spec=fields.get(&field).ok_or_else(||invalid("unknown review field"))?;
                        let value=normalize(spec,value,&unit)?;
                        let quote=content.get(span[0]..span[1]).filter(|s|!s.is_empty()&&s.len()<=MAX_SPAN_BYTES).ok_or_else(||invalid("invalid UTF-8 span"))?.to_owned();
                        for date in [&valid_from,&valid_to].into_iter().flatten(){checked_date(date)?;}
                        if valid_from.as_ref().zip(valid_to.as_ref()).is_some_and(|(a,b)|a>=b){return Err(invalid("invalid half-open validity"));}
                        (field,Reviewed::Known{value,unit,span,quote,valid_from,valid_to})
                    },
                };
                if !fields.contains_key(&field)||facts.insert(field,reviewed).is_some(){return Err(invalid("unknown or duplicate review field"));}
            }
            let fingerprint=hash(&(&req.schema_id,req.schema_version,rev,&content_hash,&req.reviewer,&facts))?;
            if let Some(id)=tx.query_row("SELECT annotation_id FROM native_annotations WHERE fingerprint=?1",[&fingerprint],|r|r.get(0)).optional()?{
                return Ok(AnnotationReceipt{annotation_watermark:id,deduplicated:true});
            }
            tx.execute("INSERT INTO native_annotations(schema_id,schema_version,revision_id,content_hash,reviewer,facts_json,fingerprint) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![req.schema_id,req.schema_version,rev,content_hash,req.reviewer,serialize(&facts)?,fingerprint])?;
            Ok(AnnotationReceipt{annotation_watermark:tx.last_insert_rowid(),deduplicated:false})
        })
    }

    pub fn query_native(&self, req: TypedSearchInput) -> Result<TypedSearchResponse, StorageError> {
        checked_date(&req.as_of)?;
        if !(1..=16).contains(&req.predicates.len()) {
            return Err(invalid("query needs 1..16 predicates"));
        }
        let scope = req
            .document_ids
            .map(|ids| ids.into_iter().collect::<BTreeSet<_>>());
        if let Some(scope) = &scope {
            if scope.len() > MAX_SCOPE {
                return Err(invalid("document scope exceeds 10000"));
            }
            for doc in scope {
                validate_non_empty_id("document_id", doc, MAX_ID_LEN)?;
            }
        }
        self.with_read_tx(|tx|{
            let max_w=committed_watermark_tx(tx)?;
            let max_a:i64=tx.query_row("SELECT COALESCE(MAX(annotation_id),0) FROM native_annotations",[],|r|r.get(0))?;
            if !(0..=max_w).contains(&req.watermark)||!(0..=max_a).contains(&req.annotation_watermark){return Err(invalid("requested clocks exceed committed history"));}
            let (fields,schema_hash)=load_schema(tx,&req.schema_id,req.schema_version)?;
            let mut plan=BTreeMap::new();
            for mut p in req.predicates{
                let spec=fields.get(&p.field).ok_or_else(||invalid("unknown predicate field"))?;
                if matches!(spec.kind,Kind::Boolean|Kind::String)&&!matches!(p.op,Operator::Eq|Operator::Ne){return Err(invalid("ordered comparison unsupported for field"));}
                p.value=normalize(spec,p.value,&p.unit)?;
                plan.insert(serialize(&p)?,p);
            }
            let plan:Vec<_>=plan.into_values().collect();
            let plan_hash=hash(&(&schema_hash,&req.as_of,&scope,&plan))?;
            let mut stmt=tx.prepare(
                "WITH latest AS (SELECT document_id,MAX(accepted_watermark) w FROM revisions WHERE accepted_watermark<=?1 GROUP BY document_id)
                 SELECT r.revision_id,r.document_id,r.version,r.accepted_watermark,r.content,r.content_hash,a.annotation_id,a.content_hash,a.reviewer,a.facts_json,a.fingerprint
                 FROM latest l JOIN revisions r ON r.document_id=l.document_id AND r.accepted_watermark=l.w
                 LEFT JOIN native_annotations a ON a.annotation_id=(SELECT MAX(annotation_id) FROM native_annotations
                  WHERE schema_id=?2 AND schema_version=?3 AND revision_id=r.revision_id AND annotation_id<=?4)
                 WHERE r.tombstone=0 ORDER BY r.document_id")?;
            let mut rows=stmt.query(params![req.watermark,req.schema_id,req.schema_version,req.annotation_watermark])?;
            let (mut confirmed,mut unresolved,mut evidence,mut reasons)=(Vec::new(),Vec::new(),Vec::new(),Vec::new());
            let (mut rejected,mut count,mut quote_bytes)=(0,0,0);
            while let Some(r)=rows.next()?{
                let doc:String=r.get(1)?;if scope.as_ref().is_some_and(|scope|!scope.contains(&doc)){continue;}
                count+=1;if count>MAX_SCOPE{return Err(invalid("native reviewed query exceeds 10000 visible documents; use explicit scope"));}
                let rev:i64=r.get(0)?;let body:String=r.get(4)?;let content_hash:String=r.get(5)?;
                if sha256_hex(body.as_bytes())!=content_hash{return Err(StorageError::Internal("source content digest changed".into()));}
                let annotation:Option<i64>=r.get(6)?;
                let (facts,reviewer)=if annotation.is_some(){
                    let bound:String=r.get(7)?;let reviewer:String=r.get(8)?;let raw:String=r.get(9)?;let fingerprint:String=r.get(10)?;
                    let facts:Facts=serde_json::from_str(&raw).map_err(|_|StorageError::Internal("stored annotation invalid".into()))?;
                    if bound!=content_hash||hash(&(&req.schema_id,req.schema_version,rev,&content_hash,&reviewer,&facts))?!=fingerprint{return Err(StorageError::Internal("annotation digest mismatch".into()));}
                    (facts,reviewer)
                }else{(Facts::new(),String::new())};
                let mut local_reasons=BTreeMap::new();let mut local_evidence=BTreeMap::new();let mut failed=false;
                for p in &plan{
                    let reason=match facts.get(&p.field){
                        None=>Some("missing_annotation".to_owned()),
                        Some(Reviewed::Unknown{reason})=>Some(reason.clone()),
                        Some(Reviewed::Known{value,unit,span,quote,valid_from,valid_to})=>{
                            let spec=fields.get(&p.field).ok_or_else(||invalid("unknown stored field"))?;
                            let value=normalize(spec,value.clone(),unit)?;
                            if valid_from.as_ref().is_some_and(|x|&req.as_of<x)||valid_to.as_ref().is_some_and(|x|&req.as_of>=x){Some("out_of_validity".to_owned())}
                            else if !compare(spec,&value,p.op,&p.value)?{failed=true;None}
                            else{
                                if body.get(span[0]..span[1])!=Some(quote.as_str()){return Err(StorageError::Internal("evidence span integrity mismatch".into()));}
                                local_evidence.insert(p.field.clone(),GenericEvidence{document_id:doc.clone(),document_version:r.get(2)?,source_watermark:r.get(3)?,content_hash:content_hash.clone(),field:p.field.clone(),value,unit:unit.clone(),span:*span,quote:quote.clone(),annotation_watermark:annotation.ok_or_else(||StorageError::Internal("missing annotation clock".into()))?,reviewer:reviewer.clone()});
                                None
                            }
                        },
                    };
                    if let Some(reason)=reason{local_reasons.insert(p.field.clone(),reason);}
                }
                if failed{rejected+=1;}else if local_reasons.is_empty(){
                    quote_bytes+=local_evidence.values().map(|e|e.quote.len()).sum::<usize>();
                    if quote_bytes>MAX_QUOTE_BYTES||evidence.len()+local_evidence.len()>MAX_OUTPUT_RECORDS{return Err(invalid("native reviewed evidence response exceeds bounds; narrow document scope"));}
                    confirmed.push(doc);evidence.extend(local_evidence.into_values());
                }
                else{
                    if reasons.len()+local_reasons.len()>MAX_OUTPUT_RECORDS{return Err(invalid("native reviewed reasons response exceeds bounds; narrow document scope"));}
                    unresolved.push(doc.clone());reasons.extend(local_reasons.into_iter().map(|(field,reason)|GenericReason{document_id:doc.clone(),field,reason}));
                }
            }
            let result_hash=hash(&(&confirmed,&unresolved))?;let provenance_hash=hash(&(&evidence,&reasons))?;
            Ok(TypedSearchResponse{schema_id:req.schema_id,schema_version:req.schema_version,schema_hash,watermark:req.watermark,annotation_watermark:req.annotation_watermark,as_of:req.as_of,
                confirmed_count:confirmed.len(),unresolved_count:unresolved.len(),confirmed,unresolved,rejected_count:rejected,evidence,unresolved_reasons:reasons,plan_hash,result_hash,provenance_hash})
        })
    }
}
