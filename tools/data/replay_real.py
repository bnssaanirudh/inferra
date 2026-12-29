"""Plan lexical-only, deterministic replay from a verified provider manifest."""
from __future__ import annotations

import argparse
import hashlib
import json
import sqlite3
import subprocess
from pathlib import Path

from .manifest import Manifest, utc


def identity(*parts):
    return hashlib.sha256(json.dumps(parts, separators=(",", ":"), ensure_ascii=False).encode()).hexdigest()


def plan_replay(manifest: Manifest, allow_anchors: bool = False) -> dict:
    mutations, mapping, skipped = [], [], []
    seen = {}
    head = {}
    for record in manifest.records():
        content = manifest.content(record)
        family, document, external = (record[k] for k in
                                       ("source_family", "stable_document_id", "external_revision_id"))
        group = (family, document)
        key = (*group, external)
        if key in seen:
            prior = seen[key]
            if any(prior[k] != record[k] for k in ("content_sha256", "source_timestamp_utc", "previous_revision_id")):
                raise ValueError("ambiguous external revision mapping")
            continue
        seen[key] = record
        parent = record["previous_revision_id"]
        previous = head.get(group)
        anchor = previous is None and parent is not None
        reason = None
        if previous is None and anchor and not allow_anchors:
            reason = "missing_parent_requires_explicit_anchor"
        elif previous is not None and parent != previous[0]:
            reason = "parent_not_current_head_or_missing"
        elif len(content.encode("utf-8")) > 512 * 1024:
            reason = "content_exceeds_engine_limit"
        elif record.get("tombstone"):
            reason = "provider_deletion_not_validated"
        if reason:
            skipped.append({"source_family": family, "stable_document_id": document,
                            "external_revision_id": external, "reason": reason})
            continue
        version = 1 if previous is None else previous[1] + 1
        doc_id = "external-" + identity(*group)
        mutation = {"document_id": doc_id, "entity_id": None, "version": version,
                    "source_timestamp": utc(record["source_timestamp_utc"]), "content": content,
                    "tombstone": False, "facts": [], "extractor_version": "external-lexical-only-v1",
                    "idempotency_key": "revision-" + identity(*key)}
        mutations.append(mutation)
        mapping.append({"source_family": family, "stable_document_id": document,
                        "external_revision_id": external, "previous_revision_id": parent,
                        "source_timestamp_utc": record["source_timestamp_utc"],
                        "retrieved_at_utc": record["retrieved_at_utc"], "content_sha256": record["content_sha256"],
                        "document_id": doc_id, "version": version, "idempotency_key": mutation["idempotency_key"],
                        "truncated_history_anchor": anchor})
        head[group] = (external, version)
    return {"mutations": mutations, "mapping": mapping, "skipped": skipped}


def write_jsonl(path: Path, records: list[dict]) -> None:
    with path.open("x", encoding="utf-8") as out:
        for record in records:
            out.write(json.dumps(record, ensure_ascii=False, sort_keys=True) + "\n")


def current_watermark(db: Path) -> int:
    with sqlite3.connect(db) as conn:
        return conn.execute("SELECT COALESCE(MAX(accepted_watermark),0) FROM revisions").fetchone()[0]


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--manifest-root", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--allow-anchors", action="store_true")
    p.add_argument("--binary", type=Path, help="Optional compiled Inferra CLI; performs actual replay and retry")
    p.add_argument("--db", type=Path, help="Fresh database for actual replay; existing path rejected")
    args = p.parse_args()
    if bool(args.binary) != bool(args.db):
        p.error("--binary and --db must be supplied together")
    if args.db and args.db.exists():
        p.error("actual verification requires a fresh database")
    result = plan_replay(Manifest(args.manifest_root), args.allow_anchors)
    if not result["mutations"]:
        p.error("no verified lexical revisions to replay")
    args.out.mkdir(parents=True, exist_ok=False)
    for name, records in result.items():
        write_jsonl(args.out / (name + ".jsonl"), records)
    report = {"planned_mutations": len(result["mutations"]), "skipped": len(result["skipped"]),
              "actual_replay": False}
    if args.binary:
        command = [str(args.binary.resolve()), "replay", "--db", str(args.db.resolve()),
                   "--workload", str((args.out / "mutations.jsonl").resolve())]
        subprocess.run(command, check=True)
        first = current_watermark(args.db)
        subprocess.run(command, check=True)
        second = current_watermark(args.db)
        report.update(actual_replay=True, first_watermark=first, retry_watermark=second)
        if first != len(result["mutations"]) or second != first:
            raise ValueError("actual replay did not preserve expected idempotent watermark")
    (args.out / "report.json").write_text(json.dumps(report, indent=2))
    print(json.dumps(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
