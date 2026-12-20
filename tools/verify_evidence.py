#!/usr/bin/env python3
"""Fail-closed verification of a v2 evidence bundle; checksums are not signatures."""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

ARTIFACTS = {
    "summary.json", "events.jsonl", "mismatches.jsonl", "timing.csv", "README.md",
    "workload/init.jsonl", "workload/stream.jsonl", "workload/queries.json",
    "workload/workload_meta.json",
}


def digest(path: Path) -> str:
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def verify(run: Path, allow_development: bool = False) -> dict:
    try:
        manifest = json.loads((run / "manifest.json").read_text())
        summary = json.loads((run / "summary.json").read_text())
        if manifest["manifest_version"] != 2:
            raise ValueError("unsupported manifest schema; legacy evidence is not release evidence")
        if not re.fullmatch(r"[0-9a-f]{40}", manifest["git_commit"]):
            raise ValueError("invalid source commit")
        if not isinstance(manifest["git_dirty"], bool):
            raise ValueError("invalid dirty status")
        expected_class = "development" if manifest["git_dirty"] else "release_candidate"
        if manifest["evidence_class"] != expected_class:
            raise ValueError("inconsistent source classification")
        if manifest["git_dirty"] and not allow_development:
            raise ValueError("dirty source is not release evidence")
        hashes = manifest["output_digests_sha256"]
        if set(hashes) != ARTIFACTS:
            raise ValueError("missing or unexpected evidence artifacts")
        for name, value in hashes.items():
            path = run / name
            if path.is_symlink() or not path.resolve().is_relative_to(run.resolve()):
                raise ValueError(f"unsafe artifact path: {name}")
            if digest(path) != value:
                raise ValueError(f"digest mismatch: {name}")
        inputs = {name.removeprefix("workload/"): value for name, value in hashes.items()
                  if name.startswith("workload/")}
        if manifest["input_digests_sha256"] != inputs:
            raise ValueError("input digest mismatch")
        checksums = {}
        for line in (run / "SHA256SUMS").read_text().splitlines():
            value, name = line.split("  ", 1)
            if name in checksums:
                raise ValueError(f"duplicate checksum: {name}")
            checksums[name] = value
        if checksums != {**hashes, "manifest.json": digest(run / "manifest.json")}:
            raise ValueError("checksum manifest mismatch")
        v = summary["oracle_verification"]
        w = summary["workload"]
        if manifest["configuration"]["oracle_every"] != 1 or v["coverage_mode"] != "all_events_all_queries":
            if not allow_development:
                raise ValueError("sampled checks are not complete release evidence")
        fields = ["oracle_checks_expected", "oracle_checks_actual", "inferra_oracle_checks_denominator",
                  "inferra_exact_mismatches", "accepted_events", "retry_events", "initialization_mutations_excluded",
                  "final_watermark", "accepted_event_checks", "retry_checks",
                  "accepted_event_checks_expected", "retry_checks_expected"]
        if any(type(v[i]) is not int or v[i] < 0 for i in fields):
            raise ValueError("invalid oracle counters")
        if (v["oracle_checks_actual"] != v["oracle_checks_expected"]
                or v["oracle_checks_actual"] != v["inferra_oracle_checks_denominator"]
                or v["accepted_event_checks"] + v["retry_checks"] != v["oracle_checks_actual"]
                or v["accepted_event_checks"] != v["accepted_event_checks_expected"]
                or v["retry_checks"] != v["retry_checks_expected"]
                or v["inferra_exact_mismatches"] != 0):
            raise ValueError("oracle coverage or correctness gate failed")
        if (v["accepted_events"] + v["retry_events"] != w["stream_mutations"]
                or v["initialization_mutations_excluded"] != w["init_mutations"]
                or v["final_watermark"] != w["init_mutations"] + v["accepted_events"]):
            raise ValueError("event accounting mismatch")
        if v["coverage_mode"] == "all_events_all_queries":
            if w["num_queries"] < 1 or w["stream_mutations"] < 1:
                raise ValueError("empty workload cannot be release evidence")
            if (v["accepted_event_checks"] != w["num_queries"] * v["accepted_events"]
                    or v["retry_checks"] != w["num_queries"] * v["retry_events"]):
                raise ValueError("incomplete full oracle denominator")
        return v
    except (OSError, KeyError, TypeError, AttributeError) as exc:
        raise ValueError(f"invalid evidence bundle: {exc}") from exc


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--allow-development", action="store_true")
    args = parser.parse_args()
    try:
        result = verify(args.run, args.allow_development)
    except ValueError as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    print(f"PASS: verified {result['oracle_checks_actual']} oracle checks")
    return 0


if __name__ == "__main__":
    sys.exit(main())
