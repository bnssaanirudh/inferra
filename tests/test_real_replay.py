import sys
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from data.manifest import Manifest
from data.replay_real import plan_replay


class ReplayTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.manifest = Manifest(Path(self.tmp.name))

    def add(self, revision, parent, stamp="2026-01-01T00:00:00Z", content="text", **kwargs):
        record = dict(source_family="wikimedia", stable_document_id="wiki:7",
                      external_revision_id=revision, previous_revision_id=parent,
                      source_timestamp_utc=stamp, retrieved_at_utc="2026-12-20T00:00:00Z",
                      source_url="https://en.wikipedia.org/?oldid=" + revision,
                      license_status="attribution_required", **kwargs)
        self.manifest.add(record, content)

    def test_idempotent_output_preserves_source_clock_and_versions(self):
        self.add("1", None, "2026-01-02T00:00:00Z")
        self.add("2", "1", "2026-01-01T00:00:00Z", "edited")
        self.add("2", "1", "2026-01-01T00:00:00Z", "edited")
        first = plan_replay(self.manifest)
        second = plan_replay(self.manifest)
        self.assertEqual(first, second)
        self.assertEqual([m["version"] for m in first["mutations"]], [1, 2])
        self.assertEqual(first["mutations"][1]["source_timestamp"], "2026-01-01T00:00:00Z")
        self.assertEqual(first["mutations"][0]["document_id"], first["mutations"][1]["document_id"])
        self.assertTrue(all(m["entity_id"] is None and not m["facts"] for m in first["mutations"]))

    def test_missing_parent_is_not_deletion(self):
        self.add("1", None)
        self.add("3", "2")
        result = plan_replay(self.manifest)
        self.assertEqual(len(result["mutations"]), 1)
        self.assertEqual(len(result["skipped"]), 1)
        self.assertFalse(result["mutations"][0]["tombstone"])

    def test_first_revision_anchor_requires_explicit_opt_in(self):
        self.add("9", "8")
        self.assertEqual(plan_replay(self.manifest)["mutations"], [])
        result = plan_replay(self.manifest, allow_anchors=True)
        self.assertEqual(len(result["mutations"]), 1)
        self.assertTrue(result["mapping"][0]["truncated_history_anchor"])

    def test_content_digest_error_fails_closed(self):
        self.add("1", None)
        record = self.manifest.records()[0]
        (self.manifest.root / record["content_path"]).write_text("corrupt")
        with self.assertRaises(ValueError):
            plan_replay(self.manifest)

    @unittest.skipUnless(os.environ.get("INFERRA_BIN"), "compiled Inferra binary required")
    def test_actual_binary_replay_is_idempotent(self):
        self.add("1", None)
        self.add("2", "1", content="edited version")
        repo = Path(__file__).resolve().parents[1]
        result = self.manifest.root / "replay"
        env = dict(os.environ, PYTHONPATH=str(repo / "tools"))
        subprocess.run([
            sys.executable, "-m", "data.replay_real",
            "--manifest-root", str(self.manifest.root),
            "--out", str(result),
            "--binary", os.environ["INFERRA_BIN"],
            "--db", str(self.manifest.root / "replayed.db"),
        ], check=True, cwd=repo, env=env)
        report = json.loads((result / "report.json").read_text())
        self.assertEqual(report["first_watermark"], 2)
        self.assertEqual(report["retry_watermark"], 2)
        self.assertTrue(report["actual_replay"])
