"""Local generic catalog CLI. Reviewer claims are local operator assertions, not authentication."""
from __future__ import annotations
import argparse
import json
from pathlib import Path
from .catalog import GenericCatalog


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source", type=Path, required=True, help="Existing Inferra SQLite database (read-only)")
    p.add_argument("--catalog", type=Path, required=True, help="Separate generic annotation SQLite database")
    sub = p.add_subparsers(dest="command", required=True)
    for command in ("register-schema", "annotate", "query"):
        s = sub.add_parser(command)
        s.add_argument("--input", type=Path, required=True)
    sub.add_parser("status")
    args = p.parse_args()
    catalog = GenericCatalog(args.source, args.catalog)
    try:
        payload = json.loads(args.input.read_text()) if args.command != "status" else None
        if args.command == "register-schema":
            result = {"schema_hash": catalog.register_schema(**payload)}
        elif args.command == "annotate":
            result = {"annotation_watermark": catalog.annotate(**payload)}
        elif args.command == "query":
            result = catalog.query(**payload)
        else:
            result = {"annotation_watermark": catalog.annotation_watermark()}
        print(json.dumps(result, ensure_ascii=False, sort_keys=True, indent=2))
    finally:
        catalog.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
