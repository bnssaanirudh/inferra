#!/usr/bin/env python3
"""Export only the checked-in synthetic demo after native replay and oracle checks."""
from __future__ import annotations

import argparse
import hashlib
import json
import sqlite3
import subprocess
import tempfile
from pathlib import Path

from oracle import compare_engine_and_oracle, evaluate_query_sql_oracle

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "fixtures"
QUERY_ID = "eligible-suppliers"
ANSWER_FIELDS = (
    "query_id", "plan_hash", "as_of", "projection", "scope",
    "processing_watermark", "requested_watermark", "last_evaluated_watermark",
    "freshness", "confirmed_entities", "unresolved_entities",
    "confirmed_count", "unresolved_count", "evidence", "unresolved_reasons",
    "result_hash", "provenance_hash",
)


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def indexed_events(events: list[dict], query_ids: set[str]) -> dict[int, dict]:
    require([e["watermark"] for e in events] == list(range(1, 11)),
            "Expected ten consecutive fixture watermarks")
    indexed = {}
    for event in events:
        answers = event["query_answers"]
        ids = [a["query_id"] for a in answers]
        require(len(ids) == len(query_ids) and set(ids) == query_ids,
                f"Incomplete or duplicate query answers at W{event['watermark']}")
        indexed[event["watermark"]] = {a["query_id"]: a for a in answers}
    return indexed


def verified_snapshots(indexed: dict, expected: dict) -> list[dict]:
    fields = {"confirmed": "confirmed_entities", "unresolved": "unresolved_entities"}
    snapshots = []
    for snapshot in expected["snapshots"]:
        wm = snapshot["watermark"]
        for qid, expected_fields in snapshot["queries"].items():
            for key, value in expected_fields.items():
                require(indexed[wm][qid][fields.get(key, key)] == value,
                        f"Hand-checked fixture mismatch at W{wm}: {qid}/{key}")
        answer = indexed[wm][QUERY_ID]
        snapshots.append({"watermark": wm, "note": snapshot["note"],
                          "answer": {k: answer[k] for k in ANSWER_FIELDS}})
    return snapshots


def demonstrate_unseen_insertion(indexed: dict) -> dict:
    before, after = indexed[4][QUERY_ID], indexed[5][QUERY_ID]
    before_docs = {e["document_id"] for e in before["evidence"]}
    require(before_docs == {"doc-A", "doc-B"}, "Unexpected prior citations")
    require(before["confirmed_entities"] == ["A", "B"] and
            after["confirmed_entities"] == ["A", "B", "C"], "Insertion not detected")
    require(before["evidence"] ==
            [e for e in after["evidence"] if e["document_id"] in before_docs],
            "Prior citation evidence changed")
    require({e["document_id"] for e in after["evidence"]} ==
            {"doc-A", "doc-B", "doc-C"}, "New entity evidence missing")
    return {"before_watermark": 4, "after_watermark": 5,
            "previous_citation_documents": sorted(before_docs),
            "citation_only_baseline": before["confirmed_entities"],
            "native_confirmed": after["confirmed_entities"],
            "added": sorted(set(after["confirmed_entities"]) - set(before["confirmed_entities"])),
            "unresolved": after["unresolved_entities"],
            "prior_evidence_unchanged": True}


def build_export(binary: Path) -> dict:
    names = ("manual_mutations.jsonl", "manual_queries.json", "manual_expected.json")
    inputs = {name: (FIXTURES / name).read_bytes() for name in names}
    queries = {q["query_id"]: q for q in json.loads(inputs[names[1]])}
    with tempfile.TemporaryDirectory(prefix="inferra-public-fixture-") as temp:
        work = Path(temp)
        for name, data in inputs.items():
            (work / name).write_bytes(data)
        db, events_path = work / "fixture.db", work / "events.jsonl"
        subprocess.run(
            [str(binary.resolve()), "replay", "--db", str(db),
             "--workload", str(work / names[0]), "--queries", str(work / names[1]),
             "--out", str(events_path)],
            check=True, capture_output=True, text=True, timeout=120,
        )
        events = [json.loads(line) for line in events_path.read_text("utf-8").splitlines() if line.strip()]
        indexed = indexed_events(events, set(queries))
        checked = 0
        with sqlite3.connect(db) as conn:
            for wm, answers in indexed.items():
                for qid, answer in answers.items():
                    differences = compare_engine_and_oracle(
                        answer, evaluate_query_sql_oracle(conn, queries[qid], wm))
                    require(not differences, f"Oracle mismatch W{wm}/{qid}: {differences}")
                    checked += 1
        snapshots = verified_snapshots(indexed, json.loads(inputs[names[2]]))
        insertion = demonstrate_unseen_insertion(indexed)
    return {
        "schema_version": 1,
        "data_scope": "synthetic_fixture_only",
        "generation": "native_cli_replay_and_independent_sql_oracle",
        "fixture_sha256": {name: hashlib.sha256(data).hexdigest() for name, data in inputs.items()},
        "oracle_comparisons": checked,
        "query": queries[QUERY_ID],
        "snapshots": snapshots,
        "unseen_insertion": insertion,
        "documents": [
            {k: row[k] for k in ("document_id", "entity_id", "version", "content", "tombstone")}
            for row in map(json.loads, inputs[names[0]].decode().splitlines())
        ],
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    data = build_export(args.binary)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"Exported {data['oracle_comparisons']} verified oracle comparisons")


if __name__ == "__main__":
    main()
