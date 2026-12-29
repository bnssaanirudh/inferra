#!/usr/bin/env python3
"""Create a read-only Worker ES module from a qualified INFERRA bundle.

Use when a static host ignores the _headers file. No remote calls, dynamic
database, credentials, user uploads, or request forwarding are introduced.
"""
import argparse
import base64
import hashlib
import json
import mimetypes
from pathlib import Path

PUBLIC_CORS = ("/agent-manifest.json", "/inferra_freshness.network.json", "/links.json")
CSP = ("default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; "
       "connect-src 'self' https:; object-src 'none'; base-uri 'none'; "
       "form-action 'none'; frame-ancestors 'none'")
PKG = Path(__file__).resolve().parent


def build(bundle: Path, output: Path) -> None:
    record = json.loads((PKG / "reviewed-evidence.json").read_text())
    manifest_path = bundle / "RELEASE_MANIFEST.json"
    manifest = json.loads(manifest_path.read_text())
    expected = record["extracted_sha256"]
    if (manifest.get("trusted_digest_pinned") is not True
        or manifest.get("artifact_included") is not True
        or manifest.get("trusted_artifact_sha256") != expected
        or manifest.get("artifact_sha256") != expected):
        raise ValueError("Bundle must be qualified against the reviewed artifact")
    assets = {}
    for rel, digest in sorted(manifest["files"].items()):
        p = bundle / rel
        if not p.resolve().is_relative_to(bundle.resolve()):
            raise ValueError("Invalid bundle path")
        raw = p.read_bytes()
        if hashlib.sha256(raw).hexdigest() != digest:
            raise ValueError(f"Asset hash mismatch: {rel}")
        mime = mimetypes.guess_type(rel)[0] or "text/plain"
        if rel.endswith(".js"):
            mime = "text/javascript"
        assets["/" + rel] = [mime, base64.b64encode(raw).decode("ascii")]
    if manifest["files"].get("data/verified-replay.json") != expected:
        raise ValueError("Evidence content is not pinned to reviewed digest")
    assets["/RELEASE_MANIFEST.json"] = ["application/json", base64.b64encode(manifest_path.read_bytes()).decode("ascii")]
    header = (
        "const assets = " + json.dumps(assets, sort_keys=True, separators=(",", ":")) + ";\n"
        "const corsPaths = new Set(" + json.dumps(PUBLIC_CORS) + ");\n"
        "const csp = " + json.dumps(CSP) + ";\n"
    )
    body = """
export default {
  fetch(request) {
    const path = new URL(request.url).pathname;
    const headers = new Headers({
      "X-Content-Type-Options": "nosniff",
      "Referrer-Policy": "no-referrer",
      "Permissions-Policy": "camera=(), microphone=(), geolocation=(), payment=()",
      "Content-Security-Policy": csp,
      "Cache-Control": "no-store"
    });
    if (corsPaths.has(path)) {
      headers.set("Access-Control-Allow-Origin", "*");
      headers.set("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS");
      headers.set("Access-Control-Allow-Headers", "Content-Type");
    }
    if (request.method === "OPTIONS" && corsPaths.has(path))
      return new Response(null, { status: 204, headers });
    if (request.method !== "GET" && request.method !== "HEAD")
      return new Response("Method not allowed", { status: 405, headers });
    const key = path === "/" ? "/index.html" : path;
    if (!Object.hasOwn(assets, key))
      return new Response("Not found", { status: 404, headers });
    const [mime, encoded] = assets[key];
    headers.set("Content-Type", mime + (mime.startsWith("text/") || mime === "application/json" ? "; charset=utf-8" : ""));
    return new Response(request.method === "HEAD" ? null : Uint8Array.from(atob(encoded), c => c.charCodeAt(0)), { headers });
  }
};
"""
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(header + body, encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    build(args.bundle.resolve(), args.output.resolve())
