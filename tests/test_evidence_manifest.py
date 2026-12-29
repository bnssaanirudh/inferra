import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import verify_evidence


class EvidenceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.run = Path(self.tmp.name)
        (self.run / "workload").mkdir()
        self.cfg = {"oracle_every": 1}
        self.verification = {
            "inferra_exact_mismatches": 0, "oracle_checks_expected": 6, "oracle_checks_actual": 6,
            "inferra_oracle_checks_denominator": 6, "accepted_events": 3, "retry_events": 0,
            "initialization_mutations_excluded": 2, "accepted_event_checks": 6,
            "accepted_event_checks_expected": 6, "retry_checks": 0, "retry_checks_expected": 0,
            "final_watermark": 5, "coverage_mode": "all_events_all_queries",
        }
        self.summary = {"oracle_verification": self.verification,
                        "workload": {"num_queries": 2, "stream_mutations": 3, "init_mutations": 2}}
        self.save()

    def save(self, dirty=False):
        self.write("summary.json", json.dumps(self.summary))
        for name in ("events.jsonl", "mismatches.jsonl", "timing.csv", "README.md",
                     "workload/init.jsonl", "workload/stream.jsonl", "workload/queries.json",
                     "workload/workload_meta.json"):
            self.write(name, name)
        digests = {p.relative_to(self.run).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest()
                   for p in self.run.rglob("*") if p.is_file() and p.name not in ("manifest.json", "SHA256SUMS")}
        manifest = {"manifest_version": 2, "git_commit": "a" * 40, "git_dirty": dirty,
                    "evidence_class": "development" if dirty else "release_candidate",
                    "configuration": self.cfg, "output_digests_sha256": digests,
                    "input_digests_sha256": {x.removeprefix("workload/"): v for x,v in digests.items()
                                             if x.startswith("workload/")}}
        self.write("manifest.json", json.dumps(manifest))
        files = {**digests, "manifest.json": hashlib.sha256((self.run / "manifest.json").read_bytes()).hexdigest()}
        self.write("SHA256SUMS", "".join(f"{v}  {k}\n" for k,v in sorted(files.items())))

    def write(self, name, content):
        (self.run / name).write_text(content)

    def test_valid_bundle(self):
        self.assertEqual(verify_evidence.verify(self.run)["oracle_checks_actual"], 6)

    def test_dirty_release_rejected(self):
        self.save(dirty=True)
        with self.assertRaises(ValueError):
            verify_evidence.verify(self.run)
        self.assertEqual(verify_evidence.verify(self.run, allow_development=True)["oracle_checks_actual"], 6)

    def test_tampered_input_rejected_by_cli(self):
        self.write("workload/init.jsonl", "tampered")
        result = subprocess.run([sys.executable, str(ROOT / "tools/verify_evidence.py"), str(self.run)],
                                capture_output=True)
        self.assertNotEqual(result.returncode, 0)

    def test_missing_summary_rejected(self):
        (self.run / "summary.json").unlink()
        with self.assertRaises(ValueError):
            verify_evidence.verify(self.run)

    def test_denominator_mismatch_rejected_even_with_recomputed_checksums(self):
        self.verification["oracle_checks_actual"] = 5
        self.save()
        with self.assertRaises(ValueError):
            verify_evidence.verify(self.run)

    def test_self_consistent_but_incomplete_denominator_rejected(self):
        self.verification.update(oracle_checks_actual=4, oracle_checks_expected=4,
                                 inferra_oracle_checks_denominator=4, accepted_event_checks=4,
                                 accepted_event_checks_expected=4)
        self.save()
        with self.assertRaises(ValueError):
            verify_evidence.verify(self.run)
