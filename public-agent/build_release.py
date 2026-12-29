#!/usr/bin/env python3
"""Reproducible static release bundler for public-agent/.

Produces a clean static deployment directory suitable for free HTTPS hosts
(GitHub Pages, Cloudflare Pages, Netlify) with deterministic RELEASE_MANIFEST.json
and strict SHA-256 verification of any bundled verified-replay.json artifact.

Usage:
  python public-agent/build_release.py --out dist/public-agent
  python public-agent/build_release.py --out dist/public-agent \
    --replay-json path/to/verified-replay.json \
    --expected-sha256 <64-hex> \
    --pin-digest
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

PKG_ROOT = Path(__file__).resolve().parent
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")

STATIC_FILES = (
    "index.html",
    "styles.css",
    "app.js",
    "site-actions.js",
    "agent-manifest.json",
    "inferra_freshness.network.json",
    "links.json",
    "_headers",
    "NOTICE.md",
    "README.md",
    "runtime/actions.js",
    "runtime/consent.js",
    "runtime/evidence.js",
    "runtime/llm.js",
    "runtime/orchestrator.js",
    "runtime/privacy.js",
    "runtime/schema.js",
    "runtime/walkthrough.js",
)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def build_release(
    out_dir: Path,
    replay_json: Path | None = None,
    expected_sha256: str | None = None,
    pin_digest: bool = False,
    verify_with_node: bool = True,
) -> dict:
    expected_norm: str | None = None
    if expected_sha256 is not None:
        expected_norm = expected_sha256.strip().lower()
        if not SHA256_RE.match(expected_norm):
            raise ValueError(f"--expected-sha256 must be a full 64-hex SHA-256 digest (got {expected_sha256!r})")

    if pin_digest and not replay_json:
        raise ValueError("--pin-digest requires --replay-json")
    if pin_digest and not expected_norm:
        raise ValueError("--pin-digest requires --expected-sha256")

    replay_bytes: bytes | None = None
    replay_digest: str | None = None
    if replay_json is not None:
        if not replay_json.is_file():
            raise FileNotFoundError(f"Replay artifact not found: {replay_json}")
        replay_bytes = replay_json.read_bytes()
        replay_digest = sha256_bytes(replay_bytes)
        if expected_norm is not None and replay_digest != expected_norm:
            raise ValueError(
                f"Replay artifact SHA-256 mismatch: expected {expected_norm}, computed {replay_digest}"
            )
        if verify_with_node:
            cmd = [
                "node",
                str(PKG_ROOT / "tests" / "check_real_artifact.mjs"),
                str(replay_json.resolve()),
            ]
            if expected_norm is not None:
                cmd.extend(["--trusted-sha256", expected_norm])
            proc = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
            if proc.returncode != 0:
                raise ValueError(
                    f"Replay artifact failed Node verification:\n{proc.stdout}\n{proc.stderr}".strip()
                )

    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    file_hashes: dict[str, str] = {}
    for rel in STATIC_FILES:
        src = PKG_ROOT / rel
        if not src.is_file():
            raise FileNotFoundError(f"Required static asset missing: {src}")
        data = src.read_bytes()
        if rel == "runtime/evidence.js" and pin_digest and expected_norm is not None:
            text = data.decode("utf-8")
            marker = "export const TRUSTED_ARTIFACT_SHA256 = null;"
            if marker not in text:
                raise ValueError("Could not locate TRUSTED_ARTIFACT_SHA256 placeholder in runtime/evidence.js")
            data = text.replace(
                marker,
                f'export const TRUSTED_ARTIFACT_SHA256 = "{expected_norm}";',
                1,
            ).encode("utf-8")
        dst = out_dir / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(data)
        file_hashes[rel] = sha256_bytes(data)

    if replay_bytes is not None and replay_digest is not None:
        dst = out_dir / "data" / "verified-replay.json"
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(replay_bytes)
        file_hashes["data/verified-replay.json"] = replay_digest

    # Deterministic manifest (sorted keys, no timestamps)
    manifest = {
        "schema_version": 1,
        "package": "inferra-public-agent",
        "data_scope": "synthetic_fixture_only",
        "artifact_included": replay_bytes is not None,
        "artifact_sha256": replay_digest,
        "trusted_digest_pinned": bool(pin_digest and expected_norm is not None),
        "trusted_artifact_sha256": expected_norm if pin_digest else None,
        "files": {k: file_hashes[k] for k in sorted(file_hashes)},
    }
    manifest_bytes = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode("utf-8")
    (out_dir / "RELEASE_MANIFEST.json").write_bytes(manifest_bytes)
    return manifest



def build_qualified_release(out_dir: Path, replay_json: Path) -> dict:
    """Require the independently reviewed CI digest, never a caller-selected pin."""
    record = json.loads((PKG_ROOT / "reviewed-evidence.json").read_text("utf-8"))
    if record.get("schema_version") != 1 or record.get("data_scope") != "synthetic_fixture_only":
        raise ValueError("Invalid reviewed evidence record")
    expected = record["extracted_sha256"]
    if not SHA256_RE.fullmatch(expected):
        raise ValueError("Reviewed evidence digest is invalid")
    if replay_json.stat().st_size != record["extracted_bytes"]:
        raise ValueError("Reviewed evidence byte length mismatch")
    return build_release(
        out_dir=out_dir, replay_json=replay_json,
        expected_sha256=expected, pin_digest=True, verify_with_node=True,
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="Output directory for static bundle")
    parser.add_argument("--replay-json", type=Path, default=None, help="Extracted verified-replay.json path")
    parser.add_argument("--expected-sha256", type=str, default=None, help="Expected full 64-hex SHA-256 of replay JSON")
    parser.add_argument("--pin-digest", action="store_true", help="Pin --expected-sha256 in the built runtime/evidence.js")
    parser.add_argument("--qualified", action="store_true", help="Require the reviewed CI evidence digest and bundle verified data")
    parser.add_argument("--skip-node-check", action="store_true", help="Skip check_real_artifact.mjs (unit tests only)")
    args = parser.parse_args()

    try:
        if args.qualified:
            if not args.replay_json or args.expected_sha256 or args.pin_digest or args.skip_node_check:
                raise ValueError("--qualified requires --replay-json and disallows digest overrides or skipped checks")
            manifest = build_qualified_release(args.out.resolve(), args.replay_json.resolve())
        else:
            manifest = build_release(
                out_dir=args.out.resolve(),
                replay_json=args.replay_json.resolve() if args.replay_json else None,
                expected_sha256=args.expected_sha256,
                pin_digest=args.pin_digest,
                verify_with_node=not args.skip_node_check,
            )
    except Exception as exc:
        print(f"BUILD_FAILED: {exc}", file=sys.stderr)
        sys.exit(1)

    print(
        f"Built {len(manifest['files'])} files -> {args.out} "
        f"(artifact_included={manifest['artifact_included']}, pinned={manifest['trusted_digest_pinned']})"
    )


if __name__ == "__main__":
    main()
