"""Extract unvalidated XBRL candidates with exact numeric values and explicit context."""
from __future__ import annotations

import argparse
import decimal
import json
from pathlib import Path

from .manifest import sha256


def pointer(value: str) -> str:
    return str(value).replace("~", "~0").replace("/", "~1")


def extract_candidates(payload: dict) -> list[dict]:
    rows = []
    values_by_context = {}
    for taxonomy, concepts in payload["facts"].items():
        for concept, definition in concepts.items():
            for unit, facts in definition["units"].items():
                for index, fact in enumerate(facts):
                    context = {"cik": str(payload["cik"]), "taxonomy": taxonomy, "concept": concept,
                               "unit": unit, "accession": fact.get("accn"), "start": fact.get("start"),
                               "end": fact.get("end"), "filed": fact.get("filed"), "form": fact.get("form"),
                               "fy": fact.get("fy"), "fp": fact.get("fp"), "frame": fact.get("frame")}
                    context_id = sha256(json.dumps(context, sort_keys=True, separators=(",", ":")).encode())
                    raw = fact.get("val")
                    value = None
                    if type(raw) is int or isinstance(raw, decimal.Decimal):
                        d = decimal.Decimal(raw)
                        if d.is_finite():
                            value = format(d, "f")
                    complete = bool(context["accession"] and context["end"] and context["filed"] and context["form"])
                    row = {**context, "context_id": context_id, "value_decimal": value,
                           "status": "unvalidated" if complete and value is not None else "unknown",
                           "json_pointer": "/" + "/".join(map(pointer, ("facts", taxonomy, concept, "units", unit, index))),
                           "extractor_version": "sec-companyfacts-candidates-v1"}
                    rows.append(row)
                    if row["status"] == "unvalidated":
                        values_by_context.setdefault(context_id, set()).add(decimal.Decimal(value))
    for row in rows:
        if row["status"] == "unvalidated" and len(values_by_context[row["context_id"]]) > 1:
            row["status"] = "conflict"
    return rows


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    raw = args.input.read_bytes()
    payload = json.loads(raw, parse_float=decimal.Decimal)
    rows = extract_candidates(payload)
    with args.out.open("x", encoding="utf-8") as out:
        for row in rows:
            out.write(json.dumps({**row, "source_sha256": sha256(raw)}, sort_keys=True) + "\n")
    print(json.dumps({"candidates": len(rows), "validated_facts": 0}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
