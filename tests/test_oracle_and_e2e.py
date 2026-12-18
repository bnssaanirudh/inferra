#!/usr/bin/env python3
"""End-to-end verification of manual fixtures, independent SQL oracle, T14 baseline, and HTTP restart."""

from __future__ import annotations

import json
import os
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT / "tools"))

from oracle import compare_engine_and_oracle, evaluate_query_sql_oracle  # noqa: E402


def find_inferra_binary() -> Path:
    env_bin = os.environ.get("INFERRA_BIN")
    if env_bin and Path(env_bin).exists():
        return Path(env_bin)
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", REPO_ROOT / "target"))
    for profile in ("release", "debug"):
        cand = target_dir / profile / "inferra"
        if cand.exists():
            return cand
    raise FileNotFoundError("compiled `inferra` binary not found; build with cargo build --bin inferra")


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def http_json(method: str, url: str, payload: dict | None = None) -> tuple[int, dict]:
    data = None if payload is None else json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(url, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req, timeout=5) as resp:
        return resp.status, json.loads(resp.read().decode("utf-8"))


class InferraEndToEndTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.binary = find_inferra_binary()

    def test_manual_fixtures_match_expected_and_sql_oracle_and_show_t14_miss(self) -> None:
        queries = json.loads((REPO_ROOT / "fixtures" / "manual_queries.json").read_text("utf-8"))
        expected = json.loads((REPO_ROOT / "fixtures" / "manual_expected.json").read_text("utf-8"))
        queries_by_id = {q["query_id"]: q for q in queries}

        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            db_path = tmp_dir / "manual.db"
            events_path = tmp_dir / "events.jsonl"

            subprocess.run(
                [
                    str(self.binary),
                    "replay",
                    "--db",
                    str(db_path),
                    "--workload",
                    str(REPO_ROOT / "fixtures" / "manual_mutations.jsonl"),
                    "--queries",
                    str(REPO_ROOT / "fixtures" / "manual_queries.json"),
                    "--out",
                    str(events_path),
                ],
                check=True,
                capture_output=True,
                text=True,
            )

            conn = sqlite3.connect(str(db_path))
            events = [json.loads(line) for line in events_path.read_text("utf-8").splitlines() if line.strip()]
            events_by_wm = {ev["watermark"]: ev for ev in events}

            # Verify EVERY watermark & query against independent SQL oracle
            for ev in events:
                wm = ev["watermark"]
                for ans in ev["query_answers"]:
                    o_ans = evaluate_query_sql_oracle(conn, queries_by_id[ans["query_id"]], wm)
                    diffs = compare_engine_and_oracle(ans, o_ans)
                    self.assertEqual(diffs, [], f"Oracle mismatch at W={wm} q={ans['query_id']}: {diffs}")

            # Verify hand-checked manual_expected.json
            for snap in expected["snapshots"]:
                wm = snap["watermark"]
                ev = events_by_wm[wm]
                ans_map = {a["query_id"]: a for a in ev["query_answers"]}
                for qid, exp_fields in snap["queries"].items():
                    ans = ans_map[qid]
                    if "confirmed" in exp_fields:
                        self.assertEqual(ans["confirmed_entities"], exp_fields["confirmed"])
                        self.assertEqual(ans["unresolved_entities"], exp_fields["unresolved"])
                    else:
                        self.assertEqual(ans["confirmed_count"], exp_fields["confirmed_count"])
                        self.assertEqual(ans["unresolved_count"], exp_fields["unresolved_count"])

            # Verify T14: Citation-only misses W=5 insertion of doc-C because doc-A/doc-B didn't change
            w4_ans = next(a for a in events_by_wm[4]["query_answers"] if a["query_id"] == "eligible-suppliers")
            cited_at_w4 = {e["document_id"] for e in w4_ans["evidence"]}
            self.assertEqual(cited_at_w4, {"doc-A", "doc-B"})
            self.assertNotIn("doc-C", cited_at_w4)
            # doc-C enters at W=5 -> Inferra finds ["A", "B", "C"], citation-only would keep ["A", "B"]
            w5_ans = next(a for a in events_by_wm[5]["query_answers"] if a["query_id"] == "eligible-suppliers")
            self.assertEqual(w5_ans["confirmed_entities"], ["A", "B", "C"])
            conn.close()

    def test_demo_cli_runs_cleanly(self) -> None:
        proc = subprocess.run(
            [str(self.binary), "demo", "--json"],
            check=True,
            capture_output=True,
            text=True,
        )
        out = json.loads(proc.stdout)
        self.assertEqual(out["watermarks"]["doc_c_v1"], 3)
        self.assertTrue(out["watermarks"]["doc_c_retry_dedup"])
        self.assertEqual(out["watermarks"]["memo_candidate_queries"], 0)
        self.assertEqual(out["after_restart"]["confirmed_entities"], ["A", "B"])

    def test_http_serve_and_restart_persists_against_oracle(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            db_path = Path(tmp) / "serve.db"
            port = free_port()
            proc = subprocess.Popen(
                [str(self.binary), "serve", "--db", str(db_path), "--listen", f"127.0.0.1:{port}"],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            try:
                base = f"http://127.0.0.1:{port}"
                for _ in range(30):
                    try:
                        st, h = http_json("GET", f"{base}/health")
                        if st == 200:
                            break
                    except Exception:
                        time.sleep(0.1)
                else:
                    self.fail("server did not start in time")

                self.assertEqual(h["current_watermark"], 0)

                for doc_id, eid, key in [("doc-A", "A", "s-a1"), ("doc-B", "B", "s-b1")]:
                    st, _ = http_json(
                        "POST",
                        f"{base}/documents",
                        {
                            "document_id": doc_id,
                            "entity_id": eid,
                            "version": 1,
                            "source_timestamp": "2026-12-18T09:00:00Z",
                            "content": f"Supplier {eid} active=true expiry=2027-01-01",
                            "tombstone": False,
                            "facts": [
                                {"attribute": "certification_active", "status": "known", "value": True, "span": {"start": 11, "end": 22}},
                                {"attribute": "contract_expiry", "status": "known", "value": "2027-01-01", "span": {"start": 23, "end": 40}},
                            ],
                            "extractor_version": "manual-fixture-v1",
                            "idempotency_key": key,
                        },
                    )
                    self.assertEqual(st, 201)

                q_def = {
                    "query_id": "eligible-suppliers",
                    "as_of": "2026-12-18",
                    "predicates": [
                        {"field": "certification_active", "op": "eq", "value": True},
                        {"field": "contract_expiry", "op": "gte", "value": "2026-12-18"},
                    ],
                    "projection": "entities",
                }
                st, q1 = http_json("POST", f"{base}/queries", q_def)
                self.assertEqual(st, 201)
                self.assertEqual(q1["confirmed_entities"], ["A", "B"])

                # Unseen C enters
                st, _ = http_json(
                    "POST",
                    f"{base}/documents",
                    {
                        "document_id": "doc-C",
                        "entity_id": "C",
                        "version": 1,
                        "source_timestamp": "2026-12-18T09:05:00Z",
                        "content": "Supplier C active=true expiry=2027-06-01",
                        "tombstone": False,
                        "facts": [
                            {"attribute": "certification_active", "status": "known", "value": True, "span": {"start": 11, "end": 22}},
                            {"attribute": "contract_expiry", "status": "known", "value": "2027-06-01", "span": {"start": 23, "end": 40}},
                        ],
                        "extractor_version": "manual-fixture-v1",
                        "idempotency_key": "s-c1",
                    },
                )
                self.assertEqual(st, 201)
            finally:
                proc.terminate()
                proc.wait(timeout=5)
                if proc.stdout:
                    proc.stdout.close()
                if proc.stderr:
                    proc.stderr.close()

            # Restart server on same DB and check /queries/eligible-suppliers and oracle
            port2 = free_port()
            proc2 = subprocess.Popen(
                [str(self.binary), "serve", "--db", str(db_path), "--listen", f"127.0.0.1:{port2}"],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            try:
                base2 = f"http://127.0.0.1:{port2}"
                for _ in range(30):
                    try:
                        st, _ = http_json("GET", f"{base2}/health")
                        if st == 200:
                            break
                    except Exception:
                        time.sleep(0.1)
                st, ans_after = http_json("GET", f"{base2}/queries/eligible-suppliers")
                self.assertEqual(st, 200)
                self.assertEqual(ans_after["confirmed_entities"], ["A", "B", "C"])
                self.assertEqual(ans_after["processing_watermark"], 3)

                conn = sqlite3.connect(str(db_path))
                o_ans = evaluate_query_sql_oracle(conn, q_def, 3)
                conn.close()
                self.assertEqual(compare_engine_and_oracle(ans_after, o_ans), [])
            finally:
                proc2.terminate()
                proc2.wait(timeout=5)
                if proc2.stdout:
                    proc2.stdout.close()
                if proc2.stderr:
                    proc2.stderr.close()


if __name__ == "__main__":
    unittest.main()
