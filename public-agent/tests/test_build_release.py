"""Tests for public-agent/build_release.py reproducible bundler and fail-closed checks."""
from __future__ import annotations

import hashlib
import json
import sys
import subprocess
import tempfile
import unittest
from pathlib import Path

PKG_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(PKG_ROOT))
from build_release import build_release, build_qualified_release  # noqa: E402


class BuildReleaseTest(unittest.TestCase):
    def test_reproducible_build_without_artifact(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out_a = Path(tmp) / "a"
            out_b = Path(tmp) / "b"
            m_a = build_release(out_a)
            m_b = build_release(out_b)
            self.assertEqual(m_a, m_b)
            self.assertFalse(m_a["artifact_included"])
            self.assertFalse(m_a["trusted_digest_pinned"])
            self.assertIsNone(m_a["trusted_artifact_sha256"])
            self.assertFalse((out_a / "dev_server.py").exists())
            self.assertFalse((out_a / "tests").exists())
            self.assertFalse((out_a / "build_release.py").exists())
            self.assertFalse((out_a / "package.json").exists())
            self.assertTrue((out_a / "agent-manifest.json").is_file())
            self.assertTrue((out_a / "RELEASE_MANIFEST.json").is_file())
            self.assertEqual(
                (out_a / "RELEASE_MANIFEST.json").read_bytes(),
                (out_b / "RELEASE_MANIFEST.json").read_bytes(),
            )

    def test_rejects_missing_artifact(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            missing = Path(tmp) / "does-not-exist.json"
            with self.assertRaises(FileNotFoundError):
                build_release(Path(tmp) / "out", replay_json=missing)

    def test_rejects_mismatched_and_truncated_digest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / "verified-replay.json"
            sample.write_text('{"synthetic":true}\n', encoding="utf-8")
            with self.assertRaises(ValueError):
                build_release(
                    Path(tmp) / "out",
                    replay_json=sample,
                    expected_sha256="B14D0",
                    verify_with_node=False,
                )
            with self.assertRaises(ValueError):
                build_release(
                    Path(tmp) / "out",
                    replay_json=sample,
                    expected_sha256="0" * 64,
                    verify_with_node=False,
                )

    def test_pins_matching_digest_only_in_release_copy(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / "verified-replay.json"
            raw = b'{"synthetic":true}\n'
            sample.write_bytes(raw)
            digest = hashlib.sha256(raw).hexdigest()
            out = Path(tmp) / "out"
            manifest = build_release(
                out,
                replay_json=sample,
                expected_sha256=digest,
                pin_digest=True,
                verify_with_node=False,
            )
            self.assertTrue(manifest["artifact_included"])
            self.assertTrue(manifest["trusted_digest_pinned"])
            self.assertEqual(manifest["trusted_artifact_sha256"], digest)
            built_ev = (out / "runtime" / "evidence.js").read_text("utf-8")
            self.assertIn(f'export const TRUSTED_ARTIFACT_SHA256 = "{digest}";', built_ev)
            src_ev = (PKG_ROOT / "runtime" / "evidence.js").read_text("utf-8")
            self.assertIn("export const TRUSTED_ARTIFACT_SHA256 = null;", src_ev)
            rel_manifest = json.loads((out / "RELEASE_MANIFEST.json").read_text("utf-8"))
            self.assertEqual(rel_manifest["files"]["data/verified-replay.json"], digest)


    def test_qualified_mode_rejects_same_size_tampering(self) -> None:
        record = json.loads((PKG_ROOT / "reviewed-evidence.json").read_text("utf-8"))
        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / "verified-replay.json"
            sample.write_bytes(b"x" * record["extracted_bytes"])
            out = Path(tmp) / "out"
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                build_qualified_release(out, sample)
            self.assertFalse(out.exists())

    def test_qualified_mode_cannot_bypass_verification(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "out"
            for extra in ([], ["--replay-json", "missing.json", "--skip-node-check"],
                          ["--replay-json", "missing.json", "--expected-sha256", "0"*64]):
                run = subprocess.run(
                    [sys.executable, str(PKG_ROOT / "build_release.py"), "--qualified",
                     "--out", str(out), *extra], capture_output=True, text=True,
                )
                self.assertNotEqual(run.returncode, 0)
                self.assertIn("--qualified requires", run.stderr)
                self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main()
