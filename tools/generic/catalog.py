"""Versioned, exact document-level typed annotations over an immutable Inferra database.

This separate SQLite catalog never mutates the Rust engine or promotes extracted
candidates automatically. Its independent annotation clock preserves late-review history.
"""
from __future__ import annotations

import datetime as dt
import decimal
import hashlib
import json
import operator
import re
import sqlite3
from contextlib import contextmanager
from pathlib import Path

OPS = {"eq": operator.eq, "ne": operator.ne, "gt": operator.gt,
       "gte": operator.ge, "lt": operator.lt, "lte": operator.le}
TYPES = {"boolean", "date", "string", "integer", "decimal"}
MAX_INT = 2**63 - 1


def canonical(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def digest(value):
    return hashlib.sha256(canonical(value).encode()).hexdigest()


def nonempty(value, label):
    if not isinstance(value, str) or not value.strip() or len(value.encode()) > 256:
        raise ValueError(f"invalid {label}")
    return value


def integer(value, label, minimum=0):
    if type(value) is not int or not minimum <= value <= MAX_INT:
        raise ValueError(f"invalid {label}")
    return value


def date(value):
    if not isinstance(value, str) or not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", value):
        raise ValueError("strict YYYY-MM-DD required")
    return dt.date.fromisoformat(value).isoformat()


def normalize(spec, value, unit):
    kind = spec["type"]
    if unit != spec.get("unit"):
        raise ValueError("explicit unit mismatch")
    if kind == "decimal":
        if not isinstance(value, str) or len(value) > 128 or not re.fullmatch(r"-?[0-9]+(?:\.[0-9]+)?", value):
            raise ValueError("decimal requires a bounded exact decimal string")
        number = decimal.Decimal(value)
        result = format(number, "f")
        if "." in result:
            result = result.rstrip("0").rstrip(".")
        return "0" if number == 0 else result
    if kind == "integer":
        return integer(value, "integer literal", -2**63)
    if kind == "boolean":
        if type(value) is not bool:
            raise ValueError("boolean literal required")
        return value
    if kind == "date":
        return date(value)
    if not isinstance(value, str) or len(value.encode()) > 4096:
        raise ValueError("bounded string literal required")
    return value


def compare(spec, value, op, literal):
    if spec["type"] == "decimal":
        value, literal = decimal.Decimal(value), decimal.Decimal(literal)
    return OPS[op](value, literal)


@contextmanager
def transaction(conn, write=False):
    conn.execute("BEGIN IMMEDIATE" if write else "BEGIN")
    try:
        yield
        conn.commit()
    except BaseException:
        conn.rollback()
        raise


class GenericCatalog:
    def __init__(self, source: Path, catalog: Path):
        source, catalog = Path(source).resolve(), Path(catalog).resolve()
        if not source.is_file() or source == catalog:
            raise ValueError("source must be a distinct existing Inferra database")
        self.source = sqlite3.connect(source.as_uri() + "?mode=ro", uri=True, isolation_level=None)
        self.db = sqlite3.connect(catalog, isolation_level=None)
        self.source.row_factory = self.db.row_factory = sqlite3.Row
        self.db.execute("PRAGMA foreign_keys=ON")
        self.db.executescript("""
            CREATE TABLE IF NOT EXISTS catalog_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS schemas(
                schema_id TEXT NOT NULL, version INTEGER NOT NULL, fields_json TEXT NOT NULL,
                schema_hash TEXT NOT NULL, PRIMARY KEY(schema_id,version));
            CREATE TABLE IF NOT EXISTS annotation_events(
                annotation_watermark INTEGER PRIMARY KEY AUTOINCREMENT,
                schema_id TEXT NOT NULL, schema_version INTEGER NOT NULL,
                document_id TEXT NOT NULL, document_version INTEGER NOT NULL,
                source_watermark INTEGER NOT NULL, content_hash TEXT NOT NULL,
                reviewer TEXT NOT NULL, facts_json TEXT NOT NULL,
                fingerprint TEXT NOT NULL UNIQUE,
                FOREIGN KEY(schema_id,schema_version) REFERENCES schemas(schema_id,version));
            CREATE INDEX IF NOT EXISTS idx_annotation_lookup ON annotation_events(
                schema_id,schema_version,document_id,document_version,annotation_watermark DESC);
        """)
        with transaction(self.db, True):
            existing = self.db.execute("SELECT value FROM catalog_meta WHERE key='source_path'").fetchone()
            if existing is not None and existing["value"] != str(source):
                raise ValueError("catalog cannot be rebound to another source path")
            self.db.execute("INSERT OR IGNORE INTO catalog_meta VALUES ('source_path',?)", (str(source),))
        self._source_watermark()

    def close(self):
        self.source.close()
        self.db.close()

    def _source_watermark(self):
        row = self.source.execute("SELECT COALESCE(MAX(accepted_watermark),0) AS w FROM revisions").fetchone()
        return row["w"]

    def annotation_watermark(self):
        return self.db.execute("SELECT COALESCE(MAX(annotation_watermark),0) FROM annotation_events").fetchone()[0]

    def register_schema(self, schema_id, version, fields):
        nonempty(schema_id, "schema id")
        integer(version, "schema version", 1)
        if not isinstance(fields, dict) or not 1 <= len(fields) <= 64:
            raise ValueError("schema requires 1..64 fields")
        normalized = {}
        for name, spec in fields.items():
            nonempty(name, "field name")
            if not isinstance(spec, dict) or set(spec) - {"type", "unit"} or spec.get("type") not in TYPES:
                raise ValueError("invalid field definition")
            unit = spec.get("unit")
            if unit is not None:
                nonempty(unit, "unit")
                if spec["type"] not in ("decimal", "integer"):
                    raise ValueError("units require numeric fields")
            normalized[name] = {"type": spec["type"], **({"unit": unit} if unit is not None else {})}
        payload = canonical(normalized)
        with transaction(self.db, True):
            found = self.db.execute("SELECT fields_json,schema_hash FROM schemas WHERE schema_id=? AND version=?",
                                    (schema_id, version)).fetchone()
            if found:
                if found["fields_json"] != payload:
                    raise ValueError("schema version is immutable")
                return found["schema_hash"]
            last = self.db.execute("SELECT COALESCE(MAX(version),0) FROM schemas WHERE schema_id=?",
                                   (schema_id,)).fetchone()[0]
            if version != last + 1:
                raise ValueError("schema versions must be consecutive")
            fingerprint = digest([schema_id, version, normalized])
            self.db.execute("INSERT INTO schemas VALUES (?,?,?,?)", (schema_id, version, payload, fingerprint))
            return fingerprint

    def _schema(self, schema_id, version):
        nonempty(schema_id, "schema id")
        integer(version, "schema version", 1)
        row = self.db.execute("SELECT fields_json,schema_hash FROM schemas WHERE schema_id=? AND version=?",
                              (schema_id, version)).fetchone()
        if row is None:
            raise ValueError("unknown schema version")
        return json.loads(row["fields_json"]), row["schema_hash"]

    def _revision(self, document_id, version):
        nonempty(document_id, "document id")
        integer(version, "document version", 1)
        row = self.source.execute("""SELECT document_id,version,accepted_watermark,content,content_hash,tombstone
            FROM revisions WHERE document_id=? AND version=?""", (document_id, version)).fetchone()
        if row is None or row["tombstone"]:
            raise ValueError("annotation requires a live source revision")
        self._verified_bytes(row)
        return row

    @staticmethod
    def _verified_bytes(row):
        body = row["content"].encode("utf-8")
        if hashlib.sha256(body).hexdigest() != row["content_hash"]:
            raise ValueError("source content hash mismatch")
        return body

    def annotate(self, schema_id, schema_version, document_id, document_version, facts, *, reviewer):
        nonempty(reviewer, "reviewer")
        if not isinstance(facts, list) or len(facts) > 64:
            raise ValueError("expected at most 64 facts")
        with transaction(self.source), transaction(self.db, True):
            row = self._revision(document_id, document_version)
            content = self._verified_bytes(row)
            fields, _ = self._schema(schema_id, schema_version)
            normalized = {}
            for fact in facts:
                if not isinstance(fact, dict):
                    raise ValueError("invalid fact record")
                name = fact.get("field")
                if not isinstance(name, str) or name not in fields or name in normalized:
                    raise ValueError("unknown or duplicate field")
                status = fact.get("status")
                if status not in ("known", "unknown"):
                    raise ValueError("unreviewed candidate cannot be annotated")
                if status == "unknown":
                    if set(fact) - {"field", "status", "reason"}:
                        raise ValueError("unknown fact may not carry a value or span")
                    reason = nonempty(fact.get("reason"), "unknown reason")
                    normalized[name] = {"status": status, "reason": reason}
                    continue
                if set(fact) - {"field", "status", "value", "unit", "span", "valid_from", "valid_to"}:
                    raise ValueError("unexpected known fact fields")
                value = normalize(fields[name], fact.get("value"), fact.get("unit"))
                span = fact.get("span")
                if not isinstance(span, list) or len(span) != 2 or any(type(x) is not int for x in span):
                    raise ValueError("invalid evidence span")
                start, end = span
                if not 0 <= start < end <= len(content):
                    raise ValueError("out-of-range or empty evidence span")
                try:
                    quote = content[start:end].decode("utf-8")
                except UnicodeDecodeError as exc:
                    raise ValueError("span splits UTF-8 codepoint") from exc
                start_date = date(fact["valid_from"]) if fact.get("valid_from") is not None else None
                end_date = date(fact["valid_to"]) if fact.get("valid_to") is not None else None
                if start_date and end_date and start_date >= end_date:
                    raise ValueError("invalid half-open validity interval")
                normalized[name] = {"status": status, "value": value, "unit": fact.get("unit"),
                                    "span": span, "quote": quote, "valid_from": start_date, "valid_to": end_date}
            fingerprint = digest([schema_id, schema_version, document_id, document_version,
                                  row["accepted_watermark"], row["content_hash"], reviewer, normalized])
            previous = self.db.execute("SELECT annotation_watermark FROM annotation_events WHERE fingerprint=?",
                                       (fingerprint,)).fetchone()
            if previous:
                return previous[0]
            cursor = self.db.execute("""INSERT INTO annotation_events
                (schema_id,schema_version,document_id,document_version,source_watermark,content_hash,reviewer,facts_json,fingerprint)
                VALUES (?,?,?,?,?,?,?,?,?)""", (schema_id, schema_version, document_id, document_version,
                row["accepted_watermark"], row["content_hash"], reviewer, canonical(normalized), fingerprint))
            return cursor.lastrowid

    def query(self, schema_id, schema_version, *, watermark, annotation_watermark, as_of,
              predicates, document_ids=None):
        integer(watermark, "document watermark")
        integer(annotation_watermark, "annotation watermark")
        as_of = date(as_of)
        if not isinstance(predicates, list) or not 1 <= len(predicates) <= 16:
            raise ValueError("query expects 1..16 predicates")
        if document_ids is not None:
            if not isinstance(document_ids, list) or len(document_ids) > 10000:
                raise ValueError("invalid explicit document scope")
            document_ids = sorted(set(nonempty(x, "document id") for x in document_ids))
        scope = set(document_ids) if document_ids is not None else None
        with transaction(self.source), transaction(self.db):
            if watermark > self._source_watermark() or annotation_watermark > self.annotation_watermark():
                raise ValueError("requested future watermark")
            fields, schema_hash = self._schema(schema_id, schema_version)
            compiled = {}
            for p in predicates:
                if not isinstance(p, dict) or set(p) - {"field", "op", "value", "unit"}:
                    raise ValueError("invalid predicate")
                name, op = p.get("field"), p.get("op")
                if not isinstance(name, str) or name not in fields or not isinstance(op, str) or op not in OPS:
                    raise ValueError("unknown field or operator")
                if fields[name]["type"] in ("boolean", "string") and op not in ("eq", "ne"):
                    raise ValueError("ordering unsupported for this field")
                literal = normalize(fields[name], p.get("value"), p.get("unit"))
                pred = {"field": name, "op": op, "value": literal, "unit": p.get("unit")}
                compiled[canonical(pred)] = pred
            plan = [compiled[k] for k in sorted(compiled)]
            rows = self.source.execute("""WITH ranked AS (
                SELECT *, ROW_NUMBER() OVER(PARTITION BY document_id ORDER BY accepted_watermark DESC) AS rn
                FROM revisions WHERE accepted_watermark<=?)
                SELECT document_id,version,accepted_watermark,content,content_hash
                FROM ranked WHERE rn=1 AND tombstone=0 ORDER BY document_id""", (watermark,))
            confirmed, unresolved, evidence, reasons = [], [], [], []
            rejected = 0
            for row in rows:
                doc = row["document_id"]
                if scope is not None and doc not in scope:
                    continue
                body = self._verified_bytes(row)
                event = self.db.execute("""SELECT * FROM annotation_events WHERE
                    schema_id=? AND schema_version=? AND document_id=? AND document_version=?
                    AND annotation_watermark<=? ORDER BY annotation_watermark DESC LIMIT 1""",
                    (schema_id, schema_version, doc, row["version"], annotation_watermark)).fetchone()
                if event and (event["source_watermark"] != row["accepted_watermark"] or event["content_hash"] != row["content_hash"]):
                    raise ValueError("annotation/source revision identity changed")
                facts = json.loads(event["facts_json"]) if event else {}
                failed, local_reasons, local_evidence = False, {}, {}
                for p in plan:
                    name = p["field"]
                    fact = facts.get(name)
                    if not fact or fact["status"] != "known":
                        local_reasons[name] = fact["reason"] if fact else "missing_annotation"
                    elif ((fact["valid_from"] and as_of < fact["valid_from"]) or
                          (fact["valid_to"] and as_of >= fact["valid_to"])):
                        local_reasons[name] = "out_of_validity"
                    elif not compare(fields[name], fact["value"], p["op"], p["value"]):
                        failed = True
                    else:
                        start, end = fact["span"]
                        if body[start:end].decode("utf-8") != fact["quote"]:
                            raise ValueError("evidence quote integrity mismatch")
                        local_evidence[name] = {"document_id": doc, "document_version": row["version"],
                            "source_watermark": row["accepted_watermark"], "content_hash": row["content_hash"],
                            "field": name, "value": fact["value"], "unit": fact["unit"], "span": fact["span"],
                            "quote": fact["quote"], "annotation_watermark": event["annotation_watermark"],
                            "reviewer": event["reviewer"]}
                if failed:
                    rejected += 1
                elif local_reasons:
                    unresolved.append(doc)
                    reasons.extend({"document_id": doc, "field": name, "reason": reason}
                                   for name, reason in sorted(local_reasons.items()))
                else:
                    confirmed.append(doc)
                    evidence.extend(local_evidence[k] for k in sorted(local_evidence))
            return {"scope": "live_documents_at_watermark", "document_ids": document_ids, "schema_id": schema_id,
                    "schema_version": schema_version, "schema_hash": schema_hash, "watermark": watermark,
                    "annotation_watermark": annotation_watermark, "as_of": as_of, "confirmed": confirmed,
                    "unresolved": unresolved, "confirmed_count": len(confirmed), "unresolved_count": len(unresolved),
                    "rejected_count": rejected, "evidence": evidence, "unresolved_reasons": reasons,
                    "plan_hash": digest([schema_hash, as_of, plan, document_ids]),
                    "result_hash": digest([confirmed, unresolved]),
                    "provenance_hash": digest([evidence, reasons])}
