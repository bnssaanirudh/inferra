#!/usr/bin/env python3
"""Independent SQL oracle for Inferra v0.1.0-alpha.

Queries ONLY the immutable `revisions` and `revision_facts` tables using
independently authored SQL window functions and CASE three-valued logic.
Never calls the Rust engine evaluator or reads `queries` / `query_answers` /
`query_answer_members` / `query_field_registry`.
"""

from __future__ import annotations

import datetime as dt
import hashlib
import json
import sqlite3
from typing import Any

ALLOWED_FIELDS: dict[str, tuple[str, str]] = {
    "certification_active": ("boolean", "value_bool"),
    "contract_expiry": ("date", "value_date"),
    "country": ("string", "value_str"),
    "risk_score": ("integer", "value_int"),
}

ALLOWED_OPS: dict[str, str] = {
    "eq": "=",
    "ne": "!=",
    "lt": "<",
    "lte": "<=",
    "gt": ">",
    "gte": ">=",
}

TYPE_ALLOWED_OPS: dict[str, set[str]] = {
    "boolean": {"eq", "ne"},
    "string": {"eq", "ne"},
    "date": {"eq", "ne", "lt", "lte", "gt", "gte"},
    "integer": {"eq", "ne", "lt", "lte", "gt", "gte"},
}


def _validate_iso_date(s: Any) -> str:
    if not isinstance(s, str) or len(s) != 10 or s[4] != "-" or s[7] != "-":
        raise ValueError(f"invalid YYYY-MM-DD date: {s!r}")
    dt.date.fromisoformat(s)
    return s


def _validate_and_bind_literal(field_type: str, value: Any) -> Any:
    if value is None:
        raise ValueError("predicate literal cannot be null")
    if field_type == "boolean":
        if not isinstance(value, bool):
            raise ValueError(f"expected boolean, got {type(value).__name__}")
        return 1 if value else 0
    if field_type == "date":
        return _validate_iso_date(value)
    if field_type == "string":
        if not isinstance(value, str):
            raise ValueError(f"expected string, got {type(value).__name__}")
        return value
    if field_type == "integer":
        if isinstance(value, bool) or not isinstance(value, int):
            raise ValueError(f"expected exact integer, got {value!r}")
        if value < 0 or value > 100:
            raise ValueError(f"risk_score out of 0..=100: {value}")
        return value
    raise ValueError(f"unsupported field_type: {field_type}")


def _sha256_canonical(obj: Any) -> str:
    raw = json.dumps(obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    return hashlib.sha256(raw).hexdigest()


def _canonical_value_for_hash(field_type: str, value: Any) -> dict[str, Any]:
    return {"type": field_type, "value": value}


def evaluate_query_sql_oracle(
    conn: sqlite3.Connection,
    query: dict[str, Any],
    watermark: int,
) -> dict[str, Any]:
    """Evaluate a typed query at `watermark` directly over `revisions` and `revision_facts`."""
    if not isinstance(watermark, int) or watermark < 0:
        raise ValueError(f"invalid watermark: {watermark!r}")

    as_of = _validate_iso_date(query["as_of"])
    projection = query["projection"]
    if projection not in ("entities", "count"):
        raise ValueError(f"invalid projection: {projection!r}")

    raw_predicates = query["predicates"]
    if not raw_predicates:
        raise ValueError("predicates must be non-empty")

    # Canonicalize predicates using the same deduplication & ordering rules as core.
    seen_canonical: dict[tuple[str, str, str], dict[str, Any]] = {}
    for p in raw_predicates:
        field = p["field"]
        op = p["op"]
        if field not in ALLOWED_FIELDS:
            raise ValueError(f"disallowed field: {field!r}")
        field_type, _ = ALLOWED_FIELDS[field]
        if op not in ALLOWED_OPS or op not in TYPE_ALLOWED_OPS[field_type]:
            raise ValueError(f"disallowed operator {op!r} for field {field!r}")
        bound_val = _validate_and_bind_literal(field_type, p["value"])
        key = (field, op, json.dumps(p["value"], sort_keys=True))
        seen_canonical[key] = {
            "field": field,
            "op": op,
            "raw_value": p["value"],
            "bound_value": bound_val,
            "field_type": field_type,
        }

    predicates = sorted(
        seen_canonical.values(),
        key=lambda x: (x["field"], x["op"], str(x["raw_value"])),
    )

    # Build pure parameterized SQL union across predicates over visible_entities CTE.
    per_pred_selects: list[str] = []
    params: list[Any] = [watermark]

    for pred in predicates:
        field = pred["field"]
        field_type, col_name = ALLOWED_FIELDS[field]
        sql_op = ALLOWED_OPS[pred["op"]]
        bound_val = pred["bound_value"]

        # Assert col_name and sql_op came strictly from static whitelists.
        assert col_name in {"value_bool", "value_date", "value_str", "value_int"}
        assert sql_op in {"=", "!=", "<", "<=", ">", ">="}

        per_pred_selects.append(
            f"""
            SELECT
                ve.entity_id AS entity_id,
                ve.document_id AS document_id,
                ve.version AS version,
                ? AS field,
                rf.span_start AS span_start,
                rf.span_end AS span_end,
                CASE
                    WHEN rf.fact_id IS NULL THEN 'UNKNOWN'
                    WHEN rf.status = 'unknown' THEN 'UNKNOWN'
                    WHEN (rf.valid_from IS NOT NULL AND ? < rf.valid_from)
                      OR (rf.valid_to IS NOT NULL AND ? >= rf.valid_to) THEN 'UNKNOWN'
                    WHEN rf.{col_name} IS NULL THEN 'UNKNOWN'
                    WHEN rf.{col_name} {sql_op} ? THEN 'TRUE'
                    ELSE 'FALSE'
                END AS truth,
                CASE
                    WHEN rf.fact_id IS NULL THEN 'missing_fact'
                    WHEN rf.status = 'unknown' THEN 'explicit_unknown'
                    WHEN (rf.valid_from IS NOT NULL AND ? < rf.valid_from)
                      OR (rf.valid_to IS NOT NULL AND ? >= rf.valid_to) THEN 'out_of_validity'
                    ELSE NULL
                END AS unknown_reason
            FROM visible_entities ve
            LEFT JOIN revision_facts rf
                ON rf.revision_id = ve.revision_id AND rf.attribute = ?
            """
        )
        params.extend([field, as_of, as_of, bound_val, as_of, as_of, field])

    union_sql = "\nUNION ALL\n".join(per_pred_selects)
    full_sql = f"""
        WITH ranked_revisions AS (
            SELECT
                revision_id,
                document_id,
                entity_id,
                version,
                accepted_watermark,
                tombstone,
                ROW_NUMBER() OVER (
                    PARTITION BY document_id
                    ORDER BY accepted_watermark DESC
                ) AS rn
            FROM revisions
            WHERE accepted_watermark <= ?
        ),
        visible_entities AS (
            SELECT revision_id, document_id, entity_id, version
            FROM ranked_revisions
            WHERE rn = 1 AND tombstone = 0 AND entity_id IS NOT NULL
        ),
        pred_eval AS (
            {union_sql}
        ),
        entity_outcomes AS (
            SELECT
                entity_id,
                CASE
                    WHEN SUM(CASE WHEN truth = 'FALSE' THEN 1 ELSE 0 END) > 0 THEN 'NON_MATCH'
                    WHEN SUM(CASE WHEN truth = 'UNKNOWN' THEN 1 ELSE 0 END) = 0 THEN 'MATCH'
                    ELSE 'UNKNOWN'
                END AS outcome
            FROM pred_eval
            GROUP BY entity_id
        )
        SELECT
            eo.entity_id,
            eo.outcome,
            pe.field,
            pe.document_id,
            pe.version,
            pe.span_start,
            pe.span_end,
            pe.truth,
            pe.unknown_reason
        FROM entity_outcomes eo
        JOIN pred_eval pe ON pe.entity_id = eo.entity_id
        WHERE eo.outcome IN ('MATCH', 'UNKNOWN')
        ORDER BY eo.entity_id ASC, pe.field ASC
    """

    rows = conn.execute(full_sql, params).fetchall()

    confirmed_set: set[str] = set()
    unresolved_set: set[str] = set()
    evidence: list[dict[str, Any]] = []
    unresolved_reasons: list[dict[str, Any]] = []

    for (
        entity_id,
        outcome,
        field,
        document_id,
        version,
        span_start,
        span_end,
        truth,
        unknown_reason,
    ) in rows:
        if outcome == "MATCH":
            confirmed_set.add(entity_id)
            evidence.append(
                {
                    "entity_id": entity_id,
                    "field": field,
                    "document_id": document_id,
                    "version": version,
                    "span": {"start": span_start, "end": span_end},
                }
            )
        elif outcome == "UNKNOWN":
            unresolved_set.add(entity_id)
            if truth == "UNKNOWN" and unknown_reason is not None:
                unresolved_reasons.append(
                    {
                        "entity_id": entity_id,
                        "field": field,
                        "reason": unknown_reason,
                    }
                )

    confirmed = sorted(confirmed_set)
    unresolved = sorted(unresolved_set)
    # Deduplicate identically to the canonical engine (multiple predicates can reference the same field).
    seen_ev: dict[tuple[str, str, str, int, int, int], dict[str, Any]] = {}
    for e in evidence:
        k = (
            e["entity_id"],
            e["field"],
            e["document_id"],
            e["version"],
            e["span"]["start"],
            e["span"]["end"],
        )
        seen_ev[k] = e
    evidence = [seen_ev[k] for k in sorted(seen_ev)]

    seen_ur: dict[tuple[str, str, str], dict[str, Any]] = {}
    for u in unresolved_reasons:
        k = (u["entity_id"], u["field"], u["reason"])
        seen_ur[k] = u
    unresolved_reasons = [seen_ur[k] for k in sorted(seen_ur)]

    if projection == "entities":
        result_hash = _sha256_canonical(
            {
                "projection": "entities",
                "confirmed_entities": confirmed,
                "unresolved_entities": unresolved,
            }
        )
    else:
        result_hash = _sha256_canonical(
            {
                "projection": "count",
                "confirmed_count": len(confirmed),
                "unresolved_count": len(unresolved),
            }
        )

    provenance_hash = _sha256_canonical(
        {
            "evidence": evidence,
            "unresolved_reasons": unresolved_reasons,
        }
    )

    return {
        "watermark": watermark,
        "as_of": as_of,
        "projection": projection,
        "all_confirmed_entities": confirmed,
        "all_unresolved_entities": unresolved,
        "confirmed_entities": confirmed if projection == "entities" else None,
        "unresolved_entities": unresolved if projection == "entities" else None,
        "confirmed_count": len(confirmed),
        "unresolved_count": len(unresolved),
        "evidence": evidence,
        "unresolved_reasons": unresolved_reasons,
        "result_hash": result_hash,
        "provenance_hash": provenance_hash,
    }


def compare_engine_and_oracle(
    engine_answer: dict[str, Any], oracle_answer: dict[str, Any]
) -> list[str]:
    """Return a list of mismatch descriptions (empty list == exact agreement)."""
    mismatches: list[str] = []
    for field in ("confirmed_count", "unresolved_count", "result_hash", "provenance_hash"):
        if engine_answer.get(field) != oracle_answer.get(field):
            mismatches.append(
                f"{field} mismatch: engine={engine_answer.get(field)!r} oracle={oracle_answer.get(field)!r}"
            )
    if engine_answer.get("projection") == "entities":
        for field in ("confirmed_entities", "unresolved_entities"):
            if engine_answer.get(field) != oracle_answer.get(field):
                mismatches.append(
                    f"{field} mismatch: engine={engine_answer.get(field)!r} oracle={oracle_answer.get(field)!r}"
                )
    if engine_answer.get("evidence") != oracle_answer.get("evidence"):
        mismatches.append(
            f"evidence mismatch: engine={engine_answer.get('evidence')!r} oracle={oracle_answer.get('evidence')!r}"
        )
    if engine_answer.get("unresolved_reasons") != oracle_answer.get("unresolved_reasons"):
        mismatches.append(
            f"unresolved_reasons mismatch: engine={engine_answer.get('unresolved_reasons')!r} oracle={oracle_answer.get('unresolved_reasons')!r}"
        )
    return mismatches
