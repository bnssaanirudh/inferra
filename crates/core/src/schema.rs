use std::collections::BTreeSet;

use chrono::{DateTime, NaiveDate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::CoreError;

pub const MAX_ID_LEN: usize = 256;
pub const MAX_CONTENT_BYTES: usize = 512 * 1024;
pub const MAX_FACTS_PER_MUTATION: usize = 64;
pub const MAX_EXTRACTOR_LEN: usize = 128;

/// Frozen supplier schema fields for v0.1.0-alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldName {
    CertificationActive,
    ContractExpiry,
    Country,
    RiskScore,
}

impl FieldName {
    pub const ALL: [FieldName; 4] = [
        FieldName::CertificationActive,
        FieldName::ContractExpiry,
        FieldName::Country,
        FieldName::RiskScore,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CertificationActive => "certification_active",
            Self::ContractExpiry => "contract_expiry",
            Self::Country => "country",
            Self::RiskScore => "risk_score",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "certification_active" => Ok(Self::CertificationActive),
            "contract_expiry" => Ok(Self::ContractExpiry),
            "country" => Ok(Self::Country),
            "risk_score" => Ok(Self::RiskScore),
            _ => Err(CoreError::validation(
                "UNKNOWN_FIELD",
                format!("unsupported schema field: {s}"),
            )),
        }
    }

    pub fn field_type(self) -> FieldType {
        match self {
            Self::CertificationActive => FieldType::Boolean,
            Self::ContractExpiry => FieldType::Date,
            Self::Country => FieldType::String,
            Self::RiskScore => FieldType::Integer,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Boolean,
    Date,
    String,
    Integer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operator {
    Eq,
    Ne,
    Lt,
    Lte,
    Gt,
    Gte,
}

impl Operator {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Lt => "lt",
            Self::Lte => "lte",
            Self::Gt => "gt",
            Self::Gte => "gte",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "eq" => Ok(Self::Eq),
            "ne" => Ok(Self::Ne),
            "lt" => Ok(Self::Lt),
            "lte" => Ok(Self::Lte),
            "gt" => Ok(Self::Gt),
            "gte" => Ok(Self::Gte),
            _ => Err(CoreError::validation(
                "UNSUPPORTED_OPERATOR",
                format!("unsupported operator: {s}"),
            )),
        }
    }

    pub fn is_allowed_for(self, field_type: FieldType) -> bool {
        match field_type {
            FieldType::Boolean | FieldType::String => matches!(self, Self::Eq | Self::Ne),
            FieldType::Date | FieldType::Integer => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum TypedValue {
    Boolean(bool),
    Date(NaiveDate),
    String(String),
    Integer(i64),
}

impl TypedValue {
    /// Parse a JSON literal according to the expected schema field type.
    pub fn from_json_for_field(
        field: FieldName,
        value: &serde_json::Value,
    ) -> Result<Self, CoreError> {
        match field.field_type() {
            FieldType::Boolean => value.as_bool().map(TypedValue::Boolean).ok_or_else(|| {
                CoreError::validation(
                    "INVALID_FACT_TYPE",
                    format!("field '{}' expects a boolean value", field.as_str()),
                )
            }),
            FieldType::Date => {
                let s = value.as_str().ok_or_else(|| {
                    CoreError::validation(
                        "INVALID_FACT_TYPE",
                        format!(
                            "field '{}' expects a YYYY-MM-DD date string",
                            field.as_str()
                        ),
                    )
                })?;
                let d = parse_strict_iso_date(s)?;
                Ok(TypedValue::Date(d))
            }
            FieldType::String => {
                let s = value.as_str().ok_or_else(|| {
                    CoreError::validation(
                        "INVALID_FACT_TYPE",
                        format!("field '{}' expects a string value", field.as_str()),
                    )
                })?;
                if s.len() > MAX_ID_LEN {
                    return Err(CoreError::validation(
                        "VALUE_TOO_LONG",
                        format!(
                            "string value for '{}' exceeds {MAX_ID_LEN} bytes",
                            field.as_str()
                        ),
                    ));
                }
                Ok(TypedValue::String(s.to_owned()))
            }
            FieldType::Integer => {
                let n = value.as_i64().ok_or_else(|| {
                    CoreError::validation(
                        "INVALID_FACT_TYPE",
                        format!(
                            "field '{}' expects an exact integer (floats/strings disallowed)",
                            field.as_str()
                        ),
                    )
                })?;
                if !(0..=100).contains(&n) {
                    return Err(CoreError::validation(
                        "VALUE_OUT_OF_RANGE",
                        format!(
                            "field '{}' integer must be in 0..=100, got {n}",
                            field.as_str()
                        ),
                    ));
                }
                Ok(TypedValue::Integer(n))
            }
        }
    }

    pub fn to_json_value(&self) -> serde_json::Value {
        match self {
            Self::Boolean(b) => serde_json::Value::Bool(*b),
            Self::Date(d) => serde_json::Value::String(d.format("%Y-%m-%d").to_string()),
            Self::String(s) => serde_json::Value::String(s.clone()),
            Self::Integer(i) => serde_json::Value::Number((*i).into()),
        }
    }

    pub fn eval_cmp(&self, op: Operator, rhs: &TypedValue) -> Result<bool, CoreError> {
        match (self, rhs) {
            (Self::Boolean(a), Self::Boolean(b)) => match op {
                Operator::Eq => Ok(a == b),
                Operator::Ne => Ok(a != b),
                _ => Err(CoreError::validation(
                    "UNSUPPORTED_OPERATOR",
                    "ordering operators are not valid for boolean",
                )),
            },
            (Self::String(a), Self::String(b)) => match op {
                Operator::Eq => Ok(a == b),
                Operator::Ne => Ok(a != b),
                _ => Err(CoreError::validation(
                    "UNSUPPORTED_OPERATOR",
                    "ordering operators are not valid for string",
                )),
            },
            (Self::Date(a), Self::Date(b)) => Ok(match op {
                Operator::Eq => a == b,
                Operator::Ne => a != b,
                Operator::Lt => a < b,
                Operator::Lte => a <= b,
                Operator::Gt => a > b,
                Operator::Gte => a >= b,
            }),
            (Self::Integer(a), Self::Integer(b)) => Ok(match op {
                Operator::Eq => a == b,
                Operator::Ne => a != b,
                Operator::Lt => a < b,
                Operator::Lte => a <= b,
                Operator::Gt => a > b,
                Operator::Gte => a >= b,
            }),
            _ => Err(CoreError::validation(
                "TYPE_MISMATCH",
                "fact type does not match predicate literal type",
            )),
        }
    }
}

/// Strictly parse YYYY-MM-DD UTC date.
pub fn parse_strict_iso_date(s: &str) -> Result<NaiveDate, CoreError> {
    let bytes = s.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(|b| b.is_ascii_digit())
        || !bytes[5..7].iter().all(|b| b.is_ascii_digit())
        || !bytes[8..10].iter().all(|b| b.is_ascii_digit())
    {
        return Err(CoreError::validation(
            "INVALID_DATE",
            format!("expected strict YYYY-MM-DD date, got '{s}'"),
        ));
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|_| CoreError::validation("INVALID_DATE", format!("invalid calendar date '{s}'")))
}

pub fn validate_non_empty_id(field: &str, value: &str, max_len: usize) -> Result<(), CoreError> {
    if value.is_empty() || value.trim().is_empty() {
        return Err(CoreError::validation(
            "EMPTY_IDENTIFIER",
            format!("{field} must be non-empty"),
        ));
    }
    if value.len() > max_len {
        return Err(CoreError::validation(
            "IDENTIFIER_TOO_LONG",
            format!("{field} exceeds max length {max_len}"),
        ));
    }
    if value.chars().any(|c| c.is_control()) {
        return Err(CoreError::validation(
            "INVALID_IDENTIFIER",
            format!("{field} must not contain control characters"),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactStatus {
    Known,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactInput {
    pub attribute: String,
    pub status: FactStatus,
    #[serde(default)]
    pub value: Option<serde_json::Value>,
    pub span: Span,
    #[serde(default)]
    pub valid_from: Option<String>,
    #[serde(default)]
    pub valid_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidatedFact {
    pub attribute: FieldName,
    pub status: FactStatus,
    pub value: Option<TypedValue>,
    pub span: Span,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentMutationInput {
    pub document_id: String,
    #[serde(default)]
    pub entity_id: Option<String>,
    pub version: i64,
    pub source_timestamp: String,
    pub content: String,
    pub tombstone: bool,
    #[serde(default)]
    pub facts: Vec<FactInput>,
    pub extractor_version: String,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedMutation {
    pub document_id: String,
    pub entity_id: Option<String>,
    pub version: i64,
    pub source_timestamp: String,
    pub content: String,
    pub content_hash: String,
    pub tombstone: bool,
    pub facts: Vec<ValidatedFact>,
    pub extractor_version: String,
    pub idempotency_key: String,
    pub request_fingerprint: String,
}

impl DocumentMutationInput {
    /// Validate all structural, domain, temporal, and UTF-8 span invariants.
    pub fn validate(self) -> Result<ValidatedMutation, CoreError> {
        validate_non_empty_id("document_id", &self.document_id, MAX_ID_LEN)?;
        if let Some(ref eid) = self.entity_id {
            validate_non_empty_id("entity_id", eid, MAX_ID_LEN)?;
        }
        if self.version < 1 {
            return Err(CoreError::validation(
                "INVALID_VERSION",
                "version must be a positive integer >= 1",
            ));
        }
        DateTime::parse_from_rfc3339(&self.source_timestamp).map_err(|_| {
            CoreError::validation(
                "INVALID_TIMESTAMP",
                format!(
                    "source_timestamp must be valid RFC3339, got '{}'",
                    self.source_timestamp
                ),
            )
        })?;
        validate_non_empty_id(
            "extractor_version",
            &self.extractor_version,
            MAX_EXTRACTOR_LEN,
        )?;
        validate_non_empty_id("idempotency_key", &self.idempotency_key, MAX_ID_LEN)?;

        if self.content.len() > MAX_CONTENT_BYTES {
            return Err(CoreError::validation(
                "CONTENT_TOO_LARGE",
                format!("content exceeds {MAX_CONTENT_BYTES} bytes"),
            ));
        }

        if self.tombstone {
            if !self.content.is_empty() {
                return Err(CoreError::validation(
                    "INVALID_TOMBSTONE",
                    "tombstone mutation must carry empty content",
                ));
            }
            if !self.facts.is_empty() {
                return Err(CoreError::validation(
                    "INVALID_TOMBSTONE",
                    "tombstone mutation must carry no facts",
                ));
            }
        }

        if self.entity_id.is_none() && !self.facts.is_empty() {
            return Err(CoreError::validation(
                "LEXICAL_DOC_WITH_FACTS",
                "lexical-only documents (entity_id=null) cannot carry typed facts",
            ));
        }

        if self.facts.len() > MAX_FACTS_PER_MUTATION {
            return Err(CoreError::validation(
                "TOO_MANY_FACTS",
                format!("facts exceed max {MAX_FACTS_PER_MUTATION}"),
            ));
        }

        let mut seen_attrs = BTreeSet::new();
        let mut validated_facts = Vec::with_capacity(self.facts.len());

        for fact in self.facts {
            let attr = FieldName::parse(&fact.attribute)?;
            if !seen_attrs.insert(attr) {
                return Err(CoreError::validation(
                    "DUPLICATE_ATTRIBUTE",
                    format!("duplicate fact attribute '{}' in mutation", attr.as_str()),
                ));
            }

            if fact.span.start > fact.span.end || fact.span.end > self.content.len() {
                return Err(CoreError::validation(
                    "INVALID_SPAN_BOUNDS",
                    format!(
                        "span {}..{} out of content bounds (len={})",
                        fact.span.start,
                        fact.span.end,
                        self.content.len()
                    ),
                ));
            }
            if !self.content.is_char_boundary(fact.span.start)
                || !self.content.is_char_boundary(fact.span.end)
            {
                return Err(CoreError::validation(
                    "INVALID_SPAN_UTF8",
                    format!(
                        "span {}..{} does not fall on UTF-8 char boundaries",
                        fact.span.start, fact.span.end
                    ),
                ));
            }

            let valid_from = fact
                .valid_from
                .as_deref()
                .map(parse_strict_iso_date)
                .transpose()?;
            let valid_to = fact
                .valid_to
                .as_deref()
                .map(parse_strict_iso_date)
                .transpose()?;
            if let (Some(vf), Some(vt)) = (valid_from, valid_to) {
                if vf >= vt {
                    return Err(CoreError::validation(
                        "INVALID_VALIDITY_INTERVAL",
                        format!("half-open interval [{vf}, {vt}) requires valid_from < valid_to"),
                    ));
                }
            }

            let typed_val = match fact.status {
                FactStatus::Known => {
                    let raw = fact.value.as_ref().ok_or_else(|| {
                        CoreError::validation(
                            "MISSING_FACT_VALUE",
                            format!("known fact '{}' requires a non-null value", attr.as_str()),
                        )
                    })?;
                    if raw.is_null() {
                        return Err(CoreError::validation(
                            "MISSING_FACT_VALUE",
                            format!("known fact '{}' cannot have null value", attr.as_str()),
                        ));
                    }
                    Some(TypedValue::from_json_for_field(attr, raw)?)
                }
                FactStatus::Unknown => {
                    if let Some(ref raw) = fact.value {
                        if !raw.is_null() {
                            return Err(CoreError::validation(
                                "UNEXPECTED_FACT_VALUE",
                                format!(
                                    "unknown fact '{}' must omit value or set it to null",
                                    attr.as_str()
                                ),
                            ));
                        }
                    }
                    None
                }
            };

            validated_facts.push(ValidatedFact {
                attribute: attr,
                status: fact.status,
                value: typed_val,
                span: fact.span,
                valid_from,
                valid_to,
            });
        }

        // Canonicalize fact order for deterministic request fingerprinting.
        validated_facts.sort_by_key(|f| f.attribute);

        let content_hash = sha256_hex(self.content.as_bytes());
        let request_fingerprint = compute_mutation_fingerprint(
            &self.document_id,
            self.entity_id.as_deref(),
            self.version,
            &self.source_timestamp,
            &self.content,
            self.tombstone,
            &validated_facts,
            &self.extractor_version,
        );

        Ok(ValidatedMutation {
            document_id: self.document_id,
            entity_id: self.entity_id,
            version: self.version,
            source_timestamp: self.source_timestamp,
            content: self.content,
            content_hash,
            tombstone: self.tombstone,
            facts: validated_facts,
            extractor_version: self.extractor_version,
            idempotency_key: self.idempotency_key,
            request_fingerprint,
        })
    }
}

#[derive(Serialize)]
struct CanonicalMutationFingerprintPayload<'a> {
    document_id: &'a str,
    entity_id: Option<&'a str>,
    version: i64,
    source_timestamp: &'a str,
    content: &'a str,
    tombstone: bool,
    facts: &'a [ValidatedFact],
    extractor_version: &'a str,
}

#[allow(clippy::too_many_arguments)]
fn compute_mutation_fingerprint(
    document_id: &str,
    entity_id: Option<&str>,
    version: i64,
    source_timestamp: &str,
    content: &str,
    tombstone: bool,
    facts: &[ValidatedFact],
    extractor_version: &str,
) -> String {
    let payload = CanonicalMutationFingerprintPayload {
        document_id,
        entity_id,
        version,
        source_timestamp,
        content,
        tombstone,
        facts,
        extractor_version,
    };
    let bytes = serde_json::to_vec(&payload).expect("canonical mutation payload serializes");
    sha256_hex(&bytes)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
