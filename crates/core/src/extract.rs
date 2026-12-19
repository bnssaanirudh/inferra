use std::collections::BTreeSet;

use crate::error::CoreError;
use crate::schema::{parse_strict_iso_date, FactInput, FactStatus, FieldName, FieldType, Span};

pub const STRUCTURED_KV_EXTRACTOR_VERSION: &str = "structured-kv-v1";

/// Deterministic trait for turning UTF-8 document text into validated fact inputs with byte spans.
pub trait FactExtractor {
    fn version(&self) -> &'static str;
    fn extract(&self, content: &str) -> Result<Vec<FactInput>, CoreError>;
}

/// Rule-based deterministic `key=value` extractor for the frozen supplier schema.
///
/// Supported token forms (whitespace-separated):
/// - `certification_active=true|false|unknown|pending|?`
/// - `contract_expiry=YYYY-MM-DD|unknown|pending|?`
/// - `country=IN|unknown|pending|?` or `country="United States"`
/// - `risk_score=0..100|unknown|pending|?`
/// - Optional half-open validity bracket on the key:
///   `certification_active[2026-01-01..2028-01-01]=true`
///   `contract_expiry[2026-01-01..]=2027-06-30`
///   `country[..2027-01-01]=IN`
///
/// Non-matching prose words and unknown keys are skipped. Recognized schema keys with
/// malformed values, duplicates, or invalid intervals return explicit `CoreError::Validation`.
/// This is NOT a general NLP or LLM extractor.
#[derive(Debug, Clone, Default)]
pub struct StructuredKvExtractor;

impl FactExtractor for StructuredKvExtractor {
    fn version(&self) -> &'static str {
        STRUCTURED_KV_EXTRACTOR_VERSION
    }

    fn extract(&self, content: &str) -> Result<Vec<FactInput>, CoreError> {
        let mut facts = Vec::new();
        let mut seen = BTreeSet::new();
        let bytes = content.as_bytes();
        let mut i = 0usize;

        while i < bytes.len() {
            // Skip leading whitespace.
            while i < bytes.len() && content[i..].starts_with(char::is_whitespace) {
                let ch = content[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
            if i >= bytes.len() {
                break;
            }

            let tok_start = i;
            // Read key up to whitespace or '='.
            while i < bytes.len() {
                let ch = content[i..].chars().next().unwrap();
                if ch == '=' || ch.is_whitespace() {
                    break;
                }
                i += ch.len_utf8();
            }

            if i >= bytes.len() || bytes[i] != b'=' {
                // Not a key=value token; skip rest of word.
                while i < bytes.len() {
                    let ch = content[i..].chars().next().unwrap();
                    if ch.is_whitespace() {
                        break;
                    }
                    i += ch.len_utf8();
                }
                continue;
            }

            let raw_key = &content[tok_start..i];
            i += 1; // consume '='

            // Read value (supports double-quoted strings with spaces).
            let raw_val_start = i;
            let (raw_val, tok_end, quoted) = if i < bytes.len() && bytes[i] == b'"' {
                i += 1; // opening quote
                let inner_start = i;
                let mut closed = false;
                while i < bytes.len() {
                    let ch = content[i..].chars().next().unwrap();
                    if ch == '"' {
                        closed = true;
                        break;
                    }
                    i += ch.len_utf8();
                }
                if !closed {
                    return Err(CoreError::validation(
                        "EXTRACT_UNTERMINATED_QUOTE",
                        format!(
                            "unterminated quoted value for key '{raw_key}' at byte {raw_val_start}"
                        ),
                    ));
                }
                let val_slice = &content[inner_start..i];
                i += 1; // closing quote
                (val_slice, i, true)
            } else {
                while i < bytes.len() {
                    let ch = content[i..].chars().next().unwrap();
                    if ch.is_whitespace() {
                        break;
                    }
                    i += ch.len_utf8();
                }
                let trimmed = content[raw_val_start..i].trim_end_matches([',', ';', '.']);
                let end = raw_val_start + trimmed.len();
                (trimmed, end, false)
            };

            let (attr_name, valid_from, valid_to) = parse_key_and_validity(raw_key)?;
            let Ok(field) = FieldName::parse(attr_name) else {
                // Ignore non-schema key=value tokens cleanly.
                continue;
            };

            if !seen.insert(field) {
                return Err(CoreError::validation(
                    "DUPLICATE_ATTRIBUTE",
                    format!(
                        "duplicate extracted attribute '{}' in content",
                        field.as_str()
                    ),
                ));
            }

            let is_unknown = !quoted
                && matches!(
                    raw_val.to_ascii_lowercase().as_str(),
                    "unknown" | "pending" | "?"
                );

            let (status, value) = if is_unknown {
                (FactStatus::Unknown, None)
            } else {
                let json_val = parse_value_for_field(field, raw_val)?;
                (FactStatus::Known, Some(json_val))
            };

            facts.push(FactInput {
                attribute: field.as_str().to_owned(),
                status,
                value,
                span: Span {
                    start: tok_start,
                    end: tok_end,
                },
                valid_from,
                valid_to,
            });
        }

        facts.sort_by(|a, b| a.attribute.cmp(&b.attribute));
        Ok(facts)
    }
}

fn parse_key_and_validity(
    raw_key: &str,
) -> Result<(&str, Option<String>, Option<String>), CoreError> {
    let Some(open_idx) = raw_key.find('[') else {
        return Ok((raw_key, None, None));
    };
    if !raw_key.ends_with(']') {
        return Err(CoreError::validation(
            "EXTRACT_INVALID_VALIDITY",
            format!("malformed validity bracket on key '{raw_key}'"),
        ));
    }
    let attr = &raw_key[..open_idx];
    let inner = &raw_key[open_idx + 1..raw_key.len() - 1];
    let Some((vf_raw, vt_raw)) = inner.split_once("..") else {
        return Err(CoreError::validation(
            "EXTRACT_INVALID_VALIDITY",
            format!("expected [from..to] validity interval on key '{raw_key}'"),
        ));
    };
    let vf = if vf_raw.is_empty() {
        None
    } else {
        parse_strict_iso_date(vf_raw)?;
        Some(vf_raw.to_owned())
    };
    let vt = if vt_raw.is_empty() {
        None
    } else {
        parse_strict_iso_date(vt_raw)?;
        Some(vt_raw.to_owned())
    };
    if let (Some(ref a), Some(ref b)) = (&vf, &vt) {
        if parse_strict_iso_date(a)? >= parse_strict_iso_date(b)? {
            return Err(CoreError::validation(
                "INVALID_VALIDITY_INTERVAL",
                format!("half-open interval [{a}, {b}) requires valid_from < valid_to"),
            ));
        }
    }
    Ok((attr, vf, vt))
}

fn parse_value_for_field(field: FieldName, raw_val: &str) -> Result<serde_json::Value, CoreError> {
    match field.field_type() {
        FieldType::Boolean => match raw_val.to_ascii_lowercase().as_str() {
            "true" => Ok(serde_json::Value::Bool(true)),
            "false" => Ok(serde_json::Value::Bool(false)),
            _ => Err(CoreError::validation(
                "EXTRACT_INVALID_VALUE",
                format!(
                    "field '{}' expects true/false/unknown, got '{raw_val}'",
                    field.as_str()
                ),
            )),
        },
        FieldType::Date => {
            parse_strict_iso_date(raw_val)?;
            Ok(serde_json::Value::String(raw_val.to_owned()))
        }
        FieldType::String => Ok(serde_json::Value::String(raw_val.to_owned())),
        FieldType::Integer => {
            let n = raw_val.parse::<i64>().map_err(|_| {
                CoreError::validation(
                    "EXTRACT_INVALID_VALUE",
                    format!(
                        "field '{}' expects integer 0..=100 or unknown, got '{raw_val}'",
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
            Ok(serde_json::Value::Number(n.into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extractor_parses_typed_facts_spans_validity_and_unknown() {
        let content = "Supplier A café certification_active[2026-01-01..2028-01-01]=true, contract_expiry=2027-06-30. country=\"IN\" risk_score=pending note=ignore_me";
        let ext = StructuredKvExtractor;
        let facts = ext.extract(content).unwrap();
        assert_eq!(facts.len(), 4);

        let cert = facts
            .iter()
            .find(|f| f.attribute == "certification_active")
            .unwrap();
        assert_eq!(cert.status, FactStatus::Known);
        assert_eq!(cert.value, Some(serde_json::json!(true)));
        assert_eq!(cert.valid_from.as_deref(), Some("2026-01-01"));
        assert_eq!(cert.valid_to.as_deref(), Some("2028-01-01"));
        assert_eq!(
            &content[cert.span.start..cert.span.end],
            "certification_active[2026-01-01..2028-01-01]=true"
        );

        let risk = facts.iter().find(|f| f.attribute == "risk_score").unwrap();
        assert_eq!(risk.status, FactStatus::Unknown);
        assert_eq!(risk.value, None);
        assert_eq!(
            &content[risk.span.start..risk.span.end],
            "risk_score=pending"
        );

        let country = facts.iter().find(|f| f.attribute == "country").unwrap();
        assert_eq!(country.value, Some(serde_json::json!("IN")));
        assert_eq!(
            &content[country.span.start..country.span.end],
            "country=\"IN\""
        );
    }

    #[test]
    fn extractor_rejects_bad_numeric_and_duplicate_schema_fields() {
        let ext = StructuredKvExtractor;
        assert_eq!(
            ext.extract("risk_score=150").unwrap_err().code(),
            "VALUE_OUT_OF_RANGE"
        );
        assert_eq!(
            ext.extract("country=IN country=US").unwrap_err().code(),
            "DUPLICATE_ATTRIBUTE"
        );
        assert_eq!(
            ext.extract("contract_expiry=2026-02-30")
                .unwrap_err()
                .code(),
            "INVALID_DATE"
        );
    }
}
