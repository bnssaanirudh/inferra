#!/usr/bin/env python3
"""Deterministic seed-driven workload generator for Inferra v0.1.0-alpha."""

from __future__ import annotations

import argparse
import datetime as dt
import json
import random
from pathlib import Path
from typing import Any

COUNTRIES = ["IN", "US", "DE", "JP", "SG", "GB"]


def _make_entity_doc(
    rng: random.Random,
    entity_idx: int,
    version: int,
    ts_offset_min: int,
    idem_key: str,
    force_qualifying: bool = False,
    provenance_only_shift: bool = False,
    prev_state: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], dict[str, Any]]:
    doc_id = f"doc-E{entity_idx:04d}"
    entity_id = f"E{entity_idx:04d}"
    ts = (
        dt.datetime(2026, 12, 18, 8, 0, 0, tzinfo=dt.timezone.utc)
        + dt.timedelta(minutes=ts_offset_min)
    ).strftime("%Y-%m-%dT%H:%M:%SZ")

    if provenance_only_shift and prev_state is not None:
        state = dict(prev_state)
        prefix = f"Revised narrative v{version}: "
    elif force_qualifying:
        state = {
            "certification_active": ("known", True, None, None),
            "contract_expiry": ("known", "2027-06-30", None, None),
            "country": ("known", "IN", None, None),
            "risk_score": ("known", 15, None, None),
        }
        prefix = ""
    else:
        state = {}
        # certification_active
        r = rng.random()
        if r < 0.60:
            state["certification_active"] = ("known", True, None, None)
        elif r < 0.85:
            state["certification_active"] = ("known", False, None, None)
        elif r < 0.93:
            state["certification_active"] = ("unknown", None, None, None)
        # else omitted (missing_fact)

        # contract_expiry
        r = rng.random()
        if r < 0.80:
            day_offset = rng.randint(-60, 365)
            exp = (dt.date(2026, 12, 18) + dt.timedelta(days=day_offset)).isoformat()
            vf = "2026-01-01" if rng.random() < 0.25 else None
            vt = "2026-12-18" if (vf is not None and rng.random() < 0.15) else None
            state["contract_expiry"] = ("known", exp, vf, vt)
        elif r < 0.90:
            state["contract_expiry"] = ("unknown", None, None, None)

        # country
        r = rng.random()
        if r < 0.85:
            state["country"] = ("known", rng.choice(COUNTRIES), None, None)
        elif r < 0.92:
            state["country"] = ("unknown", None, None, None)

        # risk_score
        r = rng.random()
        if r < 0.85:
            state["risk_score"] = ("known", rng.randint(0, 100), None, None)
        elif r < 0.92:
            state["risk_score"] = ("unknown", None, None, None)

        prefix = ""

    parts: list[str] = [f"{prefix}Supplier {entity_id}"]
    facts: list[dict[str, Any]] = []
    content = parts[0]

    for attr in ("certification_active", "contract_expiry", "country", "risk_score"):
        if attr not in state:
            continue
        status, val, vf, vt = state[attr]
        snippet = f" {attr}={'pending' if status == 'unknown' else val}"
        start = len(content.encode("utf-8")) + 1
        content += snippet
        end = len(content.encode("utf-8"))
        fact_obj: dict[str, Any] = {
            "attribute": attr,
            "status": status,
            "value": val if status == "known" else None,
            "span": {"start": start, "end": end},
        }
        if vf is not None:
            fact_obj["valid_from"] = vf
        if vt is not None:
            fact_obj["valid_to"] = vt
        facts.append(fact_obj)

    mutation = {
        "document_id": doc_id,
        "entity_id": entity_id,
        "version": version,
        "source_timestamp": ts,
        "content": content,
        "tombstone": False,
        "facts": facts,
        "extractor_version": "workload-gen-v1",
        "idempotency_key": idem_key,
    }
    return mutation, state


def generate_queries(rng: random.Random, count: int) -> list[dict[str, Any]]:
    queries: list[dict[str, Any]] = [
        {
            "query_id": "eligible-suppliers",
            "as_of": "2026-12-18",
            "predicates": [
                {"field": "certification_active", "op": "eq", "value": True},
                {"field": "contract_expiry", "op": "gte", "value": "2026-12-18"},
            ],
            "projection": "entities",
        }
    ]
    as_ofs = ["2026-12-18", "2026-12-01", "2027-01-15"]
    for idx in range(1, count):
        qid = f"q-{idx:03d}"
        as_of = rng.choice(as_ofs)
        projection = "entities" if idx % 3 != 0 else "count"
        k = rng.randint(1, 4)
        chosen_fields = rng.sample(
            ["certification_active", "contract_expiry", "country", "risk_score"], k
        )
        preds = []
        for f in chosen_fields:
            if f == "certification_active":
                preds.append(
                    {"field": f, "op": rng.choice(["eq", "ne"]), "value": rng.choice([True, False])}
                )
            elif f == "country":
                preds.append(
                    {"field": f, "op": rng.choice(["eq", "ne"]), "value": rng.choice(COUNTRIES)}
                )
            elif f == "contract_expiry":
                d = (dt.date(2026, 12, 18) + dt.timedelta(days=rng.randint(-30, 180))).isoformat()
                preds.append(
                    {"field": f, "op": rng.choice(["gte", "gt", "lte", "lt"]), "value": d}
                )
            elif f == "risk_score":
                preds.append(
                    {
                        "field": f,
                        "op": rng.choice(["lte", "lt", "gte", "gt", "eq"]),
                        "value": rng.randint(10, 90),
                    }
                )
        queries.append(
            {
                "query_id": qid,
                "as_of": as_of,
                "predicates": preds,
                "projection": projection,
            }
        )
    return queries


def generate_workload(
    seed: int,
    total_entities: int,
    num_queries: int,
    stream_revisions: int,
    out_dir: Path,
) -> dict[str, Any]:
    rng = random.Random(seed)
    out_dir.mkdir(parents=True, exist_ok=True)

    init_entities = max(2, total_entities // 2)
    queries = generate_queries(rng, num_queries)

    versions: dict[int, int] = {}
    live_states: dict[int, dict[str, Any]] = {}
    tombstoned: set[int] = set()
    init_mutations: list[dict[str, Any]] = []
    stream_mutations: list[dict[str, Any]] = []
    history_for_retry: list[dict[str, Any]] = []

    ts_step = 0
    for eid_num in range(init_entities):
        ts_step += 1
        mut, st = _make_entity_doc(
            rng,
            eid_num,
            version=1,
            ts_offset_min=ts_step,
            idem_key=f"s{seed}-init-{eid_num}-v1",
            force_qualifying=(eid_num < 2),
        )
        versions[eid_num] = 1
        live_states[eid_num] = st
        init_mutations.append(mut)

    next_new_entity = init_entities
    memo_counter = 0

    for rev_idx in range(stream_revisions):
        ts_step += 1
        # Guarantee at least several unseen qualifying insertions early in the stream
        if next_new_entity < total_entities and (rev_idx < 5 or rng.random() < 0.35):
            eid_num = next_new_entity
            next_new_entity += 1
            mut, st = _make_entity_doc(
                rng,
                eid_num,
                version=1,
                ts_offset_min=ts_step,
                idem_key=f"s{seed}-stream-{rev_idx}-new-{eid_num}",
                force_qualifying=(rev_idx < 3),
            )
            versions[eid_num] = 1
            live_states[eid_num] = st
            stream_mutations.append(mut)
            history_for_retry.append(mut)
            continue

        choice = rng.random()
        if choice < 0.12:
            # Lexical-only memo
            memo_counter += 1
            mut = {
                "document_id": f"memo-{memo_counter:04d}",
                "entity_id": None,
                "version": 1,
                "source_timestamp": (
                    dt.datetime(2026, 12, 18, 8, 0, 0, tzinfo=dt.timezone.utc)
                    + dt.timedelta(minutes=ts_step)
                ).strftime("%Y-%m-%dT%H:%M:%SZ"),
                "content": f"Procurement policy memo #{memo_counter} covering supplier audits and risk.",
                "tombstone": False,
                "facts": [],
                "extractor_version": "workload-gen-v1",
                "idempotency_key": f"s{seed}-memo-{memo_counter}",
            }
            stream_mutations.append(mut)
        elif choice < 0.17 and history_for_retry:
            # Identical idempotent retry
            stream_mutations.append(rng.choice(history_for_retry))
        elif choice < 0.25 and live_states:
            # Delete a live entity via tombstone
            live_ids = [k for k in live_states if k not in tombstoned]
            if live_ids:
                eid_num = rng.choice(live_ids)
                versions[eid_num] += 1
                mut = {
                    "document_id": f"doc-E{eid_num:04d}",
                    "entity_id": f"E{eid_num:04d}",
                    "version": versions[eid_num],
                    "source_timestamp": (
                        dt.datetime(2026, 12, 18, 8, 0, 0, tzinfo=dt.timezone.utc)
                        + dt.timedelta(minutes=ts_step)
                    ).strftime("%Y-%m-%dT%H:%M:%SZ"),
                    "content": "",
                    "tombstone": True,
                    "facts": [],
                    "extractor_version": "workload-gen-v1",
                    "idempotency_key": f"s{seed}-del-{eid_num}-v{versions[eid_num]}",
                }
                tombstoned.add(eid_num)
                stream_mutations.append(mut)
                continue
        elif choice < 0.32 and tombstoned:
            # Restore a tombstoned entity
            eid_num = rng.choice(sorted(tombstoned))
            tombstoned.remove(eid_num)
            versions[eid_num] += 1
            mut, st = _make_entity_doc(
                rng,
                eid_num,
                version=versions[eid_num],
                ts_offset_min=ts_step,
                idem_key=f"s{seed}-restore-{eid_num}-v{versions[eid_num]}",
            )
            live_states[eid_num] = st
            stream_mutations.append(mut)
            history_for_retry.append(mut)
        else:
            # Update existing live entity (either fact delta or provenance-only)
            live_ids = [k for k in live_states if k not in tombstoned]
            if not live_ids:
                continue
            eid_num = rng.choice(live_ids)
            versions[eid_num] += 1
            prov_only = rng.random() < 0.25
            mut, st = _make_entity_doc(
                rng,
                eid_num,
                version=versions[eid_num],
                ts_offset_min=ts_step,
                idem_key=f"s{seed}-upd-{eid_num}-v{versions[eid_num]}",
                provenance_only_shift=prov_only,
                prev_state=live_states[eid_num],
            )
            live_states[eid_num] = st
            stream_mutations.append(mut)
            history_for_retry.append(mut)

    (out_dir / "queries.json").write_text(json.dumps(queries, indent=2), encoding="utf-8")
    with (out_dir / "init.jsonl").open("w", encoding="utf-8") as f:
        for m in init_mutations:
            f.write(json.dumps(m) + "\n")
    with (out_dir / "stream.jsonl").open("w", encoding="utf-8") as f:
        for m in stream_mutations:
            f.write(json.dumps(m) + "\n")

    meta = {
        "seed": seed,
        "total_entities_created": next_new_entity,
        "init_mutations": len(init_mutations),
        "stream_mutations": len(stream_mutations),
        "num_queries": len(queries),
    }
    (out_dir / "workload_meta.json").write_text(json.dumps(meta, indent=2), encoding="utf-8")
    return meta


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--seed", type=int, required=True)
    parser.add_argument("--entities", type=int, default=100)
    parser.add_argument("--queries", type=int, default=10)
    parser.add_argument("--revisions", type=int, default=100)
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()
    meta = generate_workload(args.seed, args.entities, args.queries, args.revisions, args.out_dir)
    print(json.dumps(meta))


if __name__ == "__main__":
    main()
