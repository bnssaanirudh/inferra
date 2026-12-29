#!/usr/bin/env python3
"""Inferra v0.1.0-alpha evaluation, independent SQL oracle verification, and baseline runner."""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import hashlib
import json
import math
import platform
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

from generate_workload import generate_workload
from oracle import compare_engine_and_oracle, evaluate_query_sql_oracle
from verify_evidence import ARTIFACTS
from baselines import BaselineRunner


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def percentile(sorted_vals: list[float], pct: float) -> float:
    if not sorted_vals:
        return 0.0
    if len(sorted_vals) == 1:
        return sorted_vals[0]
    k = (len(sorted_vals) - 1) * (pct / 100.0)
    f = math.floor(k)
    c = math.ceil(k)
    if f == c:
        return sorted_vals[int(k)]
    return sorted_vals[f] + (sorted_vals[c] - sorted_vals[f]) * (k - f)


def run_cmd(cmd: list[str], cwd: Path) -> tuple[int, str, str, float]:
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    dt_s = time.perf_counter() - t0
    if proc.returncode != 0:
        raise RuntimeError(
            f"command failed ({proc.returncode}): {' '.join(cmd)}\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    return proc.returncode, proc.stdout, proc.stderr, dt_s


def hash_list(items: list[str] | None) -> str:
    return hashlib.sha256(json.dumps(items or [], separators=(",", ":"),
                                     ensure_ascii=False).encode("utf-8")).hexdigest()


class ReplayLedger:
    """Reconcile input identity and receipt watermarks independently of output coverage."""

    def __init__(self, watermark: int, initial: list[dict] | None = None):
        self.watermark = watermark
        self.accepted = self.retries = 0
        self.seen = {m["idempotency_key"]: (m, i)
                     for i, m in enumerate(initial or [], 1)}

    def observe(self, mutation: dict, event: dict) -> None:
        key = mutation["idempotency_key"]
        previous = self.seen.get(key)
        current = self.watermark + (previous is None)
        receipt = previous[1] if previous else current
        if previous and previous[0] != mutation:
            raise ValueError(f"conflicting replay input: {key}")
        if (event["watermark"] != current or event["receipt_watermark"] != receipt
                or event["deduplicated"] is not (previous is not None)
                or any(event[k] != mutation[k] for k in ("document_id", "version", "entity_id"))):
            raise ValueError(f"replay receipt mismatch for {key} at watermark {current}")
        self.watermark = current
        if previous:
            self.retries += 1
        else:
            self.accepted += 1
            self.seen[key] = (mutation, receipt)


def unique_by_id(rows: list[dict]) -> dict[str, dict]:
    result = {}
    for row in rows:
        qid = row["query_id"]
        if qid in result:
            raise ValueError(f"duplicate query in replay: {qid}")
        result[qid] = row
    return result


def check_oracle_event(conn, queries: dict, event: dict, check_all: bool) -> dict:
    """Compare independently computed semantic digests; inspect full answers when emitted."""
    summaries = unique_by_id(event["query_summaries"])
    full = unique_by_id(event["query_answers"])
    required = set(queries) if check_all else set(queries) & {"eligible-suppliers"}
    unexpected = (set(summaries) | set(full)) - set(queries)
    if unexpected:
        raise ValueError(f"unexpected query ids: {sorted(unexpected)}")
    missing = set(queries) - set(summaries)
    mismatches = [{"query_id": qid, "diffs": ["missing summary"]} for qid in sorted(missing)]
    checked = direct = 0
    truths = {}
    for qid in sorted(required & set(summaries)):
        query = queries[qid]
        expected = evaluate_query_sql_oracle(conn, query, event["watermark"])
        truths[qid] = expected
        expected["confirmed_hash"] = hash_list(expected["all_confirmed_entities"])
        expected["unresolved_hash"] = hash_list(expected["all_unresolved_entities"])
        fields = ("projection", "confirmed_count", "unresolved_count", "result_hash",
                  "provenance_hash", "confirmed_hash", "unresolved_hash")
        diffs = [f"{field}: engine={summaries[qid].get(field)!r} oracle={expected[field]!r}"
                 for field in fields if summaries[qid].get(field) != expected[field]]
        checked += 1
        if qid in full:
            direct += 1
            ans = full[qid]
            diffs.extend(compare_engine_and_oracle(ans, expected))
            if ans.get("requested_watermark") != event["watermark"]:
                diffs.append("requested_watermark mismatch")
            if ans.get("projection") != expected["projection"]:
                diffs.append("projection mismatch")
        if diffs:
            mismatches.append({"query_id": qid, "diffs": diffs})
    return {"expected": len(required), "actual": checked, "direct": direct,
            "mismatches": mismatches, "truths": truths}


def jsonl(path: Path):
    with path.open(encoding="utf-8") as handle:
        for line in handle:
            if line.strip():
                yield json.loads(line)


def main() -> None:
    parser = argparse.ArgumentParser(description="Run Inferra evaluation and oracle comparison")
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--binary", type=Path, required=True, help="Path to compiled inferra binary")
    parser.add_argument("--run-id", type=str, required=True)
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--entities", type=int, default=100)
    parser.add_argument("--queries", type=int, default=10)
    parser.add_argument("--revisions", type=int, default=100)
    parser.add_argument(
        "--registry-mode",
        type=str,
        choices=["conservative", "selective"],
        default="selective",
    )
    parser.add_argument(
        "--oracle-every",
        type=int,
        default=1,
        help="Verify all queries via independent SQL oracle every N watermarks (plus final W and eligible-suppliers every W)",
    )
    parser.add_argument("--full-answer-every", type=int, default=100,
                        help="Persist complete evidence-bearing answers every N events; every checked event uses semantic digests.")
    parser.add_argument("--evidence-root", type=Path, help="Output root; outside checkout recommended for release evidence")
    parser.add_argument("--require-clean", action="store_true", help="Reject dirty or unknown source identity")
    parser.add_argument("--measure-baselines", action="store_true",
                        help="Run independent timed full, periodic and citation refresh policies")
    args = parser.parse_args()
    if min(args.oracle_every, args.full_answer_every, args.entities, args.queries, args.revisions) < 1:
        parser.error("intervals and workload sizes must be positive")
    args.binary = args.binary.resolve()

    repo_root = args.repo_root.resolve()
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", args.run_id):
        parser.error("invalid run-id")
    git_commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo_root, text=True).strip()
    git_dirty = bool(subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=all"],
                                            cwd=repo_root, text=True).strip())
    if args.require_clean and git_dirty:
        parser.error("release evidence requires a clean source tree")
    source_files = subprocess.check_output(["git", "ls-files", "-z"], cwd=repo_root).split(b"\0")
    source_digests = {p: sha256_file(repo_root / p) for p in
                      (x.decode("utf-8") for x in source_files if x)
                      if not p.startswith("evidence/") and (repo_root / p).is_file()}
    evidence_root = args.evidence_root.resolve() if args.evidence_root else repo_root / "evidence"
    evidence_dir = evidence_root / args.run_id
    evidence_dir.mkdir(parents=True, exist_ok=False)
    work_dir = evidence_dir / "workload"
    tmp_db_dir = tempfile.TemporaryDirectory(prefix=f"inferra_eval_{args.run_id}_")
    db_path = Path(tmp_db_dir.name) / "eval.db"

    # 1. Generate deterministic workload
    wl_meta = generate_workload(
        seed=args.seed,
        total_entities=args.entities,
        num_queries=args.queries,
        stream_revisions=args.revisions,
        out_dir=work_dir,
    )
    queries = json.loads((work_dir / "queries.json").read_text(encoding="utf-8"))
    queries_by_id = {q["query_id"]: q for q in queries}

    max_q = max(256, args.queries + 16)
    init_cmd = [
        str(args.binary),
        "replay",
        "--db",
        str(db_path),
        "--workload",
        str(work_dir / "init.jsonl"),
        "--max-queries",
        str(max_q),
        "--registry-mode",
        args.registry_mode,
    ]
    _, _, _, init_wall_s = run_cmd(init_cmd, repo_root)

    stream_events_raw = Path(tmp_db_dir.name) / "raw_replay_events.jsonl"
    stream_cmd = [
        str(args.binary),
        "replay",
        "--db",
        str(db_path),
        "--workload",
        str(work_dir / "stream.jsonl"),
        "--queries",
        str(work_dir / "queries.json"),
        "--max-queries",
        str(max_q),
        "--registry-mode",
        args.registry_mode,
        "--snapshot-every",
        str(args.full_answer_every),
        "--out",
        str(stream_events_raw),
    ]
    _, _, _, stream_wall_s = run_cmd(stream_cmd, repo_root)

    # 2. Load SQLite DB into in-memory connection for fast independent SQL oracle checks
    disk_conn = sqlite3.connect(str(db_path))
    mem_conn = sqlite3.connect(":memory:")
    disk_conn.backup(mem_conn)
    disk_conn.close()

    # Read initial watermark W0 right after init.jsonl
    w0 = wl_meta["init_mutations"]
    live_entity_count_row = mem_conn.execute(
        """
        WITH r AS (
            SELECT document_id, entity_id, tombstone,
                   ROW_NUMBER() OVER (PARTITION BY document_id ORDER BY accepted_watermark DESC) AS rn
            FROM revisions WHERE accepted_watermark <= ?
        )
        SELECT COUNT(*) FROM r WHERE rn = 1 AND tombstone = 0 AND entity_id IS NOT NULL
        """,
        (w0,),
    ).fetchone()
    assert live_entity_count_row is not None

    _hash_list = hash_list

    # Initialize baselines at W0
    oracle_init: dict[str, dict[str, Any]] = {}
    citation_cache: dict[str, dict[str, Any]] = {}
    cited_docs: dict[str, set[str]] = {}
    for q in queries:
        qid = q["query_id"]
        o_ans = evaluate_query_sql_oracle(mem_conn, q, w0)
        o_ans["confirmed_hash"] = _hash_list(o_ans["confirmed_entities"])
        o_ans["unresolved_hash"] = _hash_list(o_ans["unresolved_entities"])
        oracle_init[qid] = o_ans
        citation_cache[qid] = o_ans
        cited_docs[qid] = {ev["document_id"] for ev in o_ans["evidence"]}

    prev_truth_hashes: dict[str, tuple[str, str, str, str]] = {
        qid: (
            ans["result_hash"],
            ans["confirmed_hash"],
            ans["unresolved_hash"],
            ans["provenance_hash"],
        )
        for qid, ans in oracle_init.items()
    }

    measured_baselines = BaselineRunner(mem_conn, queries_by_id, w0) if args.measure_baselines else None

    # 3. Iterate stream replay events, check oracle, evaluate baselines, write timing.csv + events.jsonl + mismatches.jsonl
    apply_ms_list: list[float] = []
    query_read_ms_list: list[float] = []

    inferra_oracle_checks = 0
    oracle_checks_expected = 0
    oracle_full_answer_checks = 0
    accepted_checks = retry_checks = 0
    accepted_expected = retry_expected = 0
    inferra_exact_mismatches = 0
    total_candidate_queries = 0
    total_pruned_by_predicate = 0
    total_skipped_noop_queries = 0
    total_reevaluated_queries = 0
    total_entity_evals = 0
    total_fallbacks = 0

    # Full refresh baseline accounting
    full_refresh_query_evals = 0
    full_refresh_entity_evals = 0

    # Citation-only baseline accounting (deliberately incomplete)
    citation_only_query_evals = 0
    citation_only_total_checks = 0
    changed_membership_opportunities = 0
    changed_unresolved_opportunities = 0
    changed_provenance_opportunities = 0
    citation_only_membership_misses = 0
    citation_only_unresolved_misses = 0
    citation_only_provenance_misses = 0
    citation_only_unseen_insertion_misses = 0

    events_out = (evidence_dir / "events.jsonl").open("w", encoding="utf-8")
    mismatches_out = (evidence_dir / "mismatches.jsonl").open("w", encoding="utf-8")
    timing_csv = (evidence_dir / "timing.csv").open("w", newline="", encoding="utf-8")
    timing_writer = csv.writer(timing_csv)
    timing_writer.writerow(
        [
            "step_idx",
            "watermark",
            "document_id",
            "entity_id",
            "deduplicated",
            "fallback_all_queries",
            "candidate_queries",
            "reevaluated_queries",
            "entity_evaluations",
            "apply_ms",
            "query_read_ms",
            "oracle_checked_queries",
            "inferra_mismatches",
        ]
    )

    init_events = list(jsonl(work_dir / "init.jsonl"))
    if len(init_events) != w0 or len({m["idempotency_key"] for m in init_events}) != w0:
        raise ValueError("initial workload must have unique accepted events")
    ledger = ReplayLedger(w0, init_events)
    total_steps = wl_meta["stream_mutations"]
    for step_idx, (mutation, ev) in enumerate(zip(jsonl(work_dir / "stream.jsonl"),
                                                 jsonl(stream_events_raw), strict=True)):
        ledger.observe(mutation, ev)
        wm = ev["watermark"]
        doc_id = ev["document_id"]
        dedup = ev["deduplicated"]
        apply_ms = ev["apply_ns"] / 1_000_000.0
        q_read_ms = ev["single_query_read_ns"] / 1_000_000.0
        apply_ms_list.append(apply_ms)
        query_read_ms_list.append(q_read_ms)

        if not dedup and measured_baselines is not None:
            measured_baselines.observe(wm, doc_id)

        if not dedup:
            total_candidate_queries += ev["candidate_queries"]
            total_pruned_by_predicate += ev.get("pruned_by_predicate", 0)
            total_skipped_noop_queries += ev.get("skipped_noop_queries", 0)
            total_reevaluated_queries += ev["reevaluated_queries"]
            total_entity_evals += ev["entity_evaluations"]
            if ev["fallback_all_queries"]:
                total_fallbacks += 1

        # Live entities at wm for full-refresh work accounting
        live_cnt = mem_conn.execute(
            """
            WITH r AS (
                SELECT document_id, entity_id, tombstone,
                       ROW_NUMBER() OVER (PARTITION BY document_id ORDER BY accepted_watermark DESC) AS rn
                FROM revisions WHERE accepted_watermark <= ?
            )
            SELECT COUNT(*) FROM r WHERE rn = 1 AND tombstone = 0 AND entity_id IS NOT NULL
            """,
            (wm,),
        ).fetchone()[0]
        if not dedup:
            full_refresh_query_evals += len(queries)
            full_refresh_entity_evals += len(queries) * live_cnt

        check_all = (step_idx % args.oracle_every == 0) or (step_idx == total_steps - 1)
        step_oracle_checked = 0
        step_mismatches = 0

        full_ans_by_id = unique_by_id(ev["query_answers"])
        full_snapshot = step_idx % args.full_answer_every == 0 or step_idx == total_steps - 1
        expected_full = set(queries_by_id) if full_snapshot else set(queries_by_id) & {"eligible-suppliers"}
        if set(full_ans_by_id) != expected_full:
            raise ValueError(f"missing/unexpected full snapshot queries at step {step_idx}")
        check = check_oracle_event(mem_conn, queries_by_id, ev, check_all)
        oracle_checks_expected += check["expected"]
        inferra_oracle_checks += check["actual"]
        oracle_full_answer_checks += check["direct"]
        step_oracle_checked = check["actual"]
        step_mismatches = len(check["mismatches"])
        inferra_exact_mismatches += step_mismatches
        if dedup:
            retry_checks += step_oracle_checked
            retry_expected += check["expected"]
        else:
            accepted_checks += step_oracle_checked
            accepted_expected += check["expected"]
        for mismatch in check["mismatches"]:
            mismatches_out.write(json.dumps({"system": "inferra", "watermark": wm,
                                             "step_idx": step_idx, **mismatch}) + "\n")

        for qs in ev["query_summaries"]:
            qid = qs["query_id"]
            prev_rh, prev_ch, prev_uh, prev_ph = prev_truth_hashes[qid]
            if not dedup:
                truth = check["truths"].get(qid)
                if truth is None:
                    truth = evaluate_query_sql_oracle(mem_conn, queries_by_id[qid], wm)
                qs = {**truth, "confirmed_hash": hash_list(truth["confirmed_entities"]),
                      "unresolved_hash": hash_list(truth["unresolved_entities"])}
                citation_only_total_checks += 1
                if doc_id in cited_docs[qid]:
                    citation_only_query_evals += 1
                    refreshed = dict(truth)
                    refreshed["confirmed_hash"] = _hash_list(refreshed.get("confirmed_entities"))
                    refreshed["unresolved_hash"] = _hash_list(refreshed.get("unresolved_entities"))
                    citation_cache[qid] = refreshed
                    cited_docs[qid] = {e["document_id"] for e in refreshed["evidence"]}

                c_ans = citation_cache[qid]
                if qs["result_hash"] != prev_rh:
                    changed_membership_opportunities += 1
                if qs["unresolved_hash"] != prev_uh:
                    changed_unresolved_opportunities += 1
                if qs["provenance_hash"] != prev_ph:
                    changed_provenance_opportunities += 1

                if qs["projection"] == "entities":
                    m_miss = qs["confirmed_hash"] != c_ans["confirmed_hash"]
                    u_miss = qs["unresolved_hash"] != c_ans["unresolved_hash"]
                else:
                    m_miss = qs["confirmed_count"] != c_ans["confirmed_count"]
                    u_miss = qs["unresolved_count"] != c_ans["unresolved_count"]
                p_miss = qs["provenance_hash"] != c_ans["provenance_hash"]

                if m_miss:
                    citation_only_membership_misses += 1
                    if ev["entity_id"] is not None and ev["version"] == 1:
                        citation_only_unseen_insertion_misses += 1
                if u_miss:
                    citation_only_unresolved_misses += 1
                if p_miss:
                    citation_only_provenance_misses += 1

                if m_miss or u_miss or p_miss:
                    mismatches_out.write(
                        json.dumps(
                            {
                                "system": "citation_only_baseline_deliberately_incomplete",
                                "step_idx": step_idx,
                                "watermark": wm,
                                "document_id": doc_id,
                                "entity_id": ev["entity_id"],
                                "version": ev["version"],
                                "query_id": qid,
                                "membership_miss": m_miss,
                                "unresolved_miss": u_miss,
                                "provenance_miss": p_miss,
                            }
                        )
                        + "\n"
                    )

            if not dedup:
                prev_truth_hashes[qid] = (
                    qs["result_hash"],
                    qs["confirmed_hash"],
                    qs["unresolved_hash"],
                    qs["provenance_hash"],
                )

        timing_writer.writerow(
            [
                step_idx,
                wm,
                doc_id,
                ev["entity_id"] or "",
                dedup,
                ev["fallback_all_queries"],
                ev["candidate_queries"],
                ev["reevaluated_queries"],
                ev["entity_evaluations"],
                f"{apply_ms:.4f}",
                f"{q_read_ms:.4f}",
                step_oracle_checked,
                step_mismatches,
            ]
        )
        events_out.write(
            json.dumps(
                {
                    "step_idx": step_idx,
                    "watermark": wm,
                    "document_id": doc_id,
                    "entity_id": ev["entity_id"],
                    "version": ev["version"],
                    "deduplicated": dedup,
                    "fallback_all_queries": ev["fallback_all_queries"],
                    "candidate_queries": ev["candidate_queries"],
                    "reevaluated_queries": ev["reevaluated_queries"],
                    "entity_evaluations": ev["entity_evaluations"],
                    "apply_ms": round(apply_ms, 4),
                    "query_read_ms": round(q_read_ms, 4),
                    "oracle_checked_queries": step_oracle_checked,
                    "inferra_mismatches": step_mismatches,
                }
            )
            + "\n"
        )

    if ledger.accepted + ledger.retries != total_steps:
        raise ValueError("workload event count mismatch")
    db_final = mem_conn.execute("SELECT MAX(accepted_watermark) FROM revisions").fetchone()[0]
    if db_final != ledger.watermark:
        raise ValueError("replay ledger does not match final database watermark")
    events_out.close()
    mismatches_out.close()
    timing_csv.close()
    mem_conn.close()

    # Remove huge raw_replay_events.jsonl? Actually keep a small summary or remove raw_replay_events.jsonl if huge?
    # Keep raw workload inputs and clean evidence files; remove redundant raw_replay_events.jsonl to keep repo clean!
    if stream_events_raw.exists():
        stream_events_raw.unlink()

    db_size_bytes = db_path.stat().st_size if db_path.exists() else 0
    tmp_db_dir.cleanup()
    apply_sorted = sorted(apply_ms_list)
    qread_sorted = sorted(query_read_ms_list)

    rustc_ver = subprocess.check_output(["rustc", "--version"], text=True).strip()
    summary = {
        "run_id": args.run_id,
        "generated_at_utc": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "workload": wl_meta,
        "oracle_verification": {
            "inferra_exact_mismatches": inferra_exact_mismatches,
            "inferra_oracle_checks_denominator": inferra_oracle_checks,
            "oracle_checks_expected": oracle_checks_expected,
            "oracle_checks_actual": inferra_oracle_checks,
            "direct_full_answer_checks": oracle_full_answer_checks,
            "accepted_event_checks": accepted_checks,
            "accepted_event_checks_expected": accepted_expected,
            "retry_checks": retry_checks,
            "retry_checks_expected": retry_expected,
            "accepted_events": ledger.accepted,
            "retry_events": ledger.retries,
            "initialization_mutations_excluded": w0,
            "final_watermark": ledger.watermark,
            "coverage_mode": "all_events_all_queries" if args.oracle_every == 1 else "sampled",
            "full_answer_every": args.full_answer_every,
            "mismatch_rate": (
                inferra_exact_mismatches / inferra_oracle_checks if inferra_oracle_checks else 0.0
            ),
            "note": "Zero observed mismatches across tested checkpoints is evidence under this workload, not universal proof.",
        },
        "inferra_registry": {
            "registry_mode": args.registry_mode,
            "wall_time_init_s": round(init_wall_s, 4),
            "wall_time_stream_s": round(stream_wall_s, 4),
            "total_candidate_queries": total_candidate_queries,
            "total_pruned_by_predicate": total_pruned_by_predicate,
            "total_skipped_noop_queries": total_skipped_noop_queries,
            "total_reevaluated_queries": total_reevaluated_queries,
            "total_entity_evaluations": total_entity_evals,
            "universe_change_fallbacks": total_fallbacks,
            "apply_latency_p50_ms": round(percentile(apply_sorted, 50.0), 4),
            "apply_latency_p95_ms": round(percentile(apply_sorted, 95.0), 4),
            "single_query_read_p50_ms": round(percentile(qread_sorted, 50.0), 4),
            "single_query_read_p95_ms": round(percentile(qread_sorted, 95.0), 4),
            "db_size_bytes": db_size_bytes,
        },
        "exhaustive_full_refresh_baseline": {
            "total_query_evaluations": full_refresh_query_evals,
            "total_entity_evaluations": full_refresh_entity_evals,
            "measurement": "analytical_operation_count; see measured_refresh_policies for timed independent SQL",
        },
        "citation_only_baseline_deliberately_incomplete": {
            "total_query_evaluations": citation_only_query_evals,
            "total_checks_denominator": citation_only_total_checks,
            "changed_result_opportunities": changed_membership_opportunities,
            "changed_provenance_opportunities": changed_provenance_opportunities,
            "membership_misses": citation_only_membership_misses,
            "unresolved_misses": citation_only_unresolved_misses,
            "provenance_misses": citation_only_provenance_misses,
            "unseen_insertion_membership_misses": citation_only_unseen_insertion_misses,
            "membership_miss_rate_over_all_checks": (
                round(citation_only_membership_misses / citation_only_total_checks, 6)
                if citation_only_total_checks
                else 0.0
            ),
        },
    }
    if measured_baselines is not None:
        summary["measured_refresh_policies"] = measured_baselines.summary()
    (evidence_dir / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")

    manifest = {
        "run_id": args.run_id,
        "manifest_version": 2,
        "git_commit": git_commit,
        "git_dirty": git_dirty,
        "evidence_class": "development" if git_dirty else "release_candidate",
        "source_digests_sha256": source_digests,
        "binary_sha256": sha256_file(args.binary),
        "invocation": [sys.executable, *sys.argv],
        "platform": platform.platform(),
        "python_version": platform.python_version(),
        "sqlite_version": sqlite3.sqlite_version,
        "rustc_version": rustc_ver,
        "seed": args.seed,
        "configuration": {
            "entities": args.entities,
            "queries": args.queries,
            "revisions": args.revisions,
            "registry_mode": args.registry_mode,
            "oracle_every": args.oracle_every,
            "full_answer_every": args.full_answer_every,
            "measure_baselines": args.measure_baselines,
        },
        "commands": [init_cmd, stream_cmd],
        "input_digests_sha256": {
            "queries.json": sha256_file(work_dir / "queries.json"),
            "init.jsonl": sha256_file(work_dir / "init.jsonl"),
            "stream.jsonl": sha256_file(work_dir / "stream.jsonl"),
            "workload_meta.json": sha256_file(work_dir / "workload_meta.json"),
        },
    }


    readme_txt = f"""# Evidence Run: {args.run_id}

- **Seed**: `{args.seed}` (`entities={args.entities}`, `queries={args.queries}`, `revisions={args.revisions}`, `registry_mode={args.registry_mode}`)
- **Inferra vs Independent SQL Oracle**: `{inferra_exact_mismatches} / {inferra_oracle_checks}` exact-track mismatches
- **Inferra Registry Work**: `candidate={total_candidate_queries}`, `pruned_by_predicate={total_pruned_by_predicate}`, `skipped_noop={total_skipped_noop_queries}`, `reevaluated_queries={total_reevaluated_queries}`, `entity_evaluations={total_entity_evals}`, `fallbacks={total_fallbacks}`
- **Exhaustive Full-Refresh Work**: `query_evaluations={full_refresh_query_evals}`, `entity_evaluations={full_refresh_entity_evals}`
- **Citation-Only Baseline (deliberately incomplete)**: `membership_misses={citation_only_membership_misses}/{citation_only_total_checks}`, `unresolved_misses={citation_only_unresolved_misses}/{citation_only_total_checks}`, `provenance_misses={citation_only_provenance_misses}/{citation_only_total_checks}`, `unseen_insertion_membership_misses={citation_only_unseen_insertion_misses}`
- **Update Latency (`apply_mutation`)**: `p50={summary['inferra_registry']['apply_latency_p50_ms']} ms`, `p95={summary['inferra_registry']['apply_latency_p95_ms']} ms`
- **Single-Query Read Latency**: `p50={summary['inferra_registry']['single_query_read_p50_ms']} ms`, `p95={summary['inferra_registry']['single_query_read_p95_ms']} ms`
- **DB Size**: `{db_size_bytes}` bytes
"""
    (evidence_dir / "README.md").write_text(readme_txt, encoding="utf-8")

    manifest["output_digests_sha256"] = {name: sha256_file(evidence_dir / name) for name in sorted(ARTIFACTS)}
    (evidence_dir / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")

    # Include every workload input and output in the checksum inventory.
    checksum_lines: list[str] = []
    for fname in sorted(
        ARTIFACTS | {"manifest.json"}
    ):
        digest = sha256_file(evidence_dir / fname)
        checksum_lines.append(f"{digest}  {fname}")
    (evidence_dir / "SHA256SUMS").write_text("\n".join(checksum_lines) + "\n", encoding="utf-8")

    print(json.dumps(summary, indent=2))
    if inferra_exact_mismatches > 0 or oracle_checks_expected != inferra_oracle_checks:
        sys.stderr.write(
            f"FAILURE: {inferra_exact_mismatches} exact-track mismatches against SQL oracle\n"
        )
        sys.exit(1)


if __name__ == "__main__":
    main()
