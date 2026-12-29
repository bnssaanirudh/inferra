#!/usr/bin/env python3
"""Zero-dependency local static dev server for public-agent/ (loopback only).

Serves ONLY files strictly inside public-agent/ with CORS headers for public
agent artifacts and strict security headers. Optional --replay-json serves a
single verified artifact file strictly at /data/verified-replay.json.
"""
from __future__ import annotations

import argparse
import functools
import http.server
import json
import mimetypes
from pathlib import Path

ROOT = Path(__file__).resolve().parent
CSP = (
    "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; "
    "connect-src 'self' https: http://127.0.0.1:* http://localhost:*; "
    "object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
)
PUBLIC_CORS_PATHS = {"/agent-manifest.json", "/inferra_freshness.network.json", "/links.json"}

mimetypes.add_type("text/javascript; charset=utf-8", ".js")
mimetypes.add_type("application/json; charset=utf-8", ".json")


class PublicAgentHandler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, replay_path: Path | None = None, bundle_dir: Path = ROOT, **kwargs):
        self._replay_path = replay_path
        super().__init__(*args, directory=str(bundle_dir), **kwargs)

    def end_headers(self) -> None:
        clean_path = self.path.split("?", 1)[0].split("#", 1)[0]
        if clean_path in PUBLIC_CORS_PATHS or clean_path.endswith(".network.json"):
            self.send_header("Access-Control-Allow-Origin", "*")
            self.send_header("Access-Control-Allow-Methods", "GET, OPTIONS")
            self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Content-Security-Policy", CSP)
        super().end_headers()

    def do_OPTIONS(self) -> None:
        self.send_response(204)
        self.end_headers()

    def do_GET(self) -> None:
        clean_path = self.path.split("?", 1)[0].split("#", 1)[0]
        if clean_path == "/data/verified-replay.json" and self._replay_path is not None:
            if not self._replay_path.is_file():
                self.send_error(404, "Replay artifact not found")
                return
            data = self._replay_path.read_bytes()
            self.send_response(200)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        if clean_path.startswith("/tests/") or clean_path == "/dev_server.py":
            self.send_error(403, "Forbidden")
            return
        super().do_GET()

    def do_POST(self) -> None:
        self.send_error(405, "Static read-only server")

    def do_PUT(self) -> None:
        self.send_error(405, "Static read-only server")

    def do_DELETE(self) -> None:
        self.send_error(405, "Static read-only server")

    def log_message(self, format: str, *args) -> None:  # noqa: A002
        print(f"[public-agent] {format % args}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8080)
    parser.add_argument("--replay-json", type=Path, default=None, help="Optional CI-generated verified-replay.json path")
    parser.add_argument("--bundle-dir", type=Path, default=None,
                        help="Serve a qualified static release instead of source")
    args = parser.parse_args()
    bundle = ROOT
    if args.bundle_dir is not None:
        if args.replay_json is not None:
            parser.error("--bundle-dir cannot be combined with --replay-json")
        bundle = args.bundle_dir.resolve()
        manifest = json.loads((bundle / "RELEASE_MANIFEST.json").read_text("utf-8"))
        if manifest.get("artifact_included") is not True or manifest.get("trusted_digest_pinned") is not True:
            parser.error("--bundle-dir must be a qualified evidence-bound release")
        if not (bundle / "data/verified-replay.json").is_file():
            parser.error("Qualified bundle is missing its evidence")
    replay = args.replay_json.resolve() if args.replay_json else None
    handler = functools.partial(PublicAgentHandler, replay_path=replay, bundle_dir=bundle)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", args.port), handler)
    print(f"Serving public-agent/ at http://127.0.0.1:{args.port}/ (loopback only, read-only)")
    if replay:
        print(f"Mounting /data/verified-replay.json from {replay}")
    elif args.bundle_dir is None:
        print("No --replay-json mounted; place CI artifact at public-agent/data/verified-replay.json or use 'Verify local JSON'.")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print("\nStopped.")
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
