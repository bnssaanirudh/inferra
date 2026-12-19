#!/usr/bin/env python3
"""10,000-document lexical segment & compaction benchmark (with direct-scan equivalence check)."""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import platform
import sqlite3
import subprocess
import tempfile
import time
from pathlib import Path

from generate_workload import generate_workload


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--run-id", type=str, default="v02-stress-10k-lexical")
    parser.add_argument("--entities", type=int, default=10000)
    parser.add_argument("--queries", type=int, default=20)
    parser.add_argument("--revisions", type=int, default=200)
    parser.add_argument("--seed", type=int, default=2026)
    parser.add_argument("--iterations", type=int, default=25)
    parser.add_argument("--search-query", type=str, default="supplier certification contract")
    args = parser.parse_args()

    repo_root = args.repo_root.resolve()
    ev_dir = repo_root / "evidence" / args.run_id
    ev_dir.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="inferra_10k_") as tmp:
        tmp_dir = Path(tmp)
        wl_dir = tmp_dir / "wl"
        db_path = tmp_dir / "stress10k.db"

        wl_meta = generate_workload(
            seed=args.seed,
            total_entities=args.entities,
            num_queries=args.queries,
            stream_revisions=args.revisions,
            out_dir=wl_dir,
        )

        # Ingest all init docs (5,000) + stream docs (up to ~10k) using real `inferra replay`
        # Note: generate_workload creates total_entities//2 in init, then stream creates more.
        # To hit 10,000 live docs cleanly, we generate init_entities via a quick extra batch.
        extra_init = wl_dir / "init_extra.jsonl"
        with extra_init.open("w", encoding="utf-8") as f:
            for idx in range(wl_meta["total_entities_created"], args.entities):
                content = f"Supplier E{idx:05d} certification_active={'true' if idx % 2 == 0 else 'false'} contract_expiry=2027-06-30 country={'IN' if idx % 3 == 0 else 'US'} risk_score={idx % 101}"
                doc = {
                    "document_id": f"doc-extra-{idx:05d}",
                    "entity_id": f"EX{idx:05d}",
                    "version": 1,
                    "source_timestamp": "2026-12-18T12:00:00Z",
                    "content": content,
                    "tombstone": False,
                    "facts": [],
                    "extractor_version": "stress-gen-v1",
                    "idempotency_key": f"extra-{idx}",
                }
                f.write(json.dumps(doc) + "\n")

        t0 = time.perf_counter()
        subprocess.run(
            [str(args.binary), "replay", "--db", str(db_path), "--workload", str(wl_dir / "init.jsonl"), "--registry-mode", "selective"],
            check=True,
            capture_output=True,
        )
        subprocess.run(
            [str(args.binary), "replay", "--db", str(db_path), "--workload", str(extra_init), "--registry-mode", "selective"],
            check=True,
            capture_output=True,
        )
        subprocess.run(
            [
                str(args.binary),
                "replay",
                "--db",
                str(db_path),
                "--workload",
                str(wl_dir / "stream.jsonl"),
                "--queries",
                str(wl_dir / "queries.json"),
                "--registry-mode",
                "selective",
            ],
            check=True,
            capture_output=True,
        )
        ingest_wall_s = time.perf_counter() - t0

        before_raw = subprocess.check_output(
            [
                str(args.binary),
                "bench-lexical",
                "--db",
                str(db_path),
                "--query",
                args.search_query,
                "--iterations",
                str(args.iterations),
            ],
            text=True,
        )
        before_bench = json.loads(before_raw)

        after_raw = subprocess.check_output(
            [
                str(args.binary),
                "bench-lexical",
                "--db",
                str(db_path),
                "--query",
                args.search_query,
                "--iterations",
                str(args.iterations),
                "--compact-first",
            ],
            text=True,
        )
        after_bench = json.loads(after_raw)
        db_size_bytes = db_path.stat().st_size

    rustc_ver = subprocess.check_output(["rustc", "--version"], text=True).strip()
    git_commit = "uncommitted"
    try:
        git_commit = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=repo_root, text=True, stderr=subprocess.DEVNULL
        ).strip()
    except Exception:
        pass

    summary = {
        "run_id": args.run_id,
        "generated_at_utc": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "git_commit": git_commit,
        "platform": platform.platform(),
        "python_version": platform.python_version(),
        "sqlite_version": sqlite3.sqlite_version,
        "rustc_version": rustc_ver,
        "target_entities": args.entities,
        "queries": args.queries,
        "stream_revisions": args.revisions,
        "ingest_wall_s": round(ingest_wall_s, 4),
        "db_size_bytes": db_size_bytes,
        "before_compaction": before_bench,
        "after_compaction": after_bench,
    }
    (ev_dir / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")

    readme = f"""# 10k Lexical Segment Stress Run: {args.run_id}

- **Live Documents**: `{after_bench['live_documents']}` (ingest wall time `{round(ingest_wall_s, 2)} s`, DB size `{db_size_bytes}` bytes)
- **Direct-Scan Equivalence**: `{before_bench['direct_scan_equivalence']}` (before compaction) / `{after_bench['direct_scan_equivalence']}` (after compaction)
- **Segments**: `{before_bench['segment_stats']['segment_count']}` -> `{after_bench['segment_stats']['segment_count']}` after compaction
- **Persistent Segments BM25 (before compaction)**: `p50={before_bench['persistent_segments_p50_ms']:.3f} ms`, `p95={before_bench['persistent_segments_p95_ms']:.3f} ms`
- **Persistent Segments BM25 (after compaction)**: `p50={after_bench['persistent_segments_p50_ms']:.3f} ms`, `p95={after_bench['persistent_segments_p95_ms']:.3f} ms`
- **Cold Snapshot Rebuild BM25**: `p50={after_bench['cold_snapshot_rebuild_p50_ms']:.3f} ms`, `p95={after_bench['cold_snapshot_rebuild_p95_ms']:.3f} ms`
"""
    (ev_dir / "README.md").write_text(readme, encoding="utf-8")

    lines = []
    for fname in ("README.md", "summary.json"):
        lines.append(f"{sha256_file(ev_dir / fname)}  {fname}")
    (ev_dir / "SHA256SUMS").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
