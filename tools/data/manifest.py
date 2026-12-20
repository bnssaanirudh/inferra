"""Single-writer, content-addressed acquisition manifest; raw data remains local."""
from __future__ import annotations

import datetime as dt
import hashlib
import json
from pathlib import Path

VERSION = "inferra-acquisition-v1"


def utc(value: str) -> str:
    parsed = dt.datetime.fromisoformat(value.replace("Z", "+00:00"))
    if parsed.tzinfo is None:
        raise ValueError("source timestamp must include timezone")
    return parsed.astimezone(dt.timezone.utc).isoformat().replace("+00:00", "Z")


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class Manifest:
    def __init__(self, root: Path):
        self.root = root.resolve()
        self.root.mkdir(parents=True, exist_ok=True)
        (self.root / "content").mkdir(exist_ok=True)

    def _read(self, filename: str) -> list[dict]:
        path = self.root / filename
        if not path.exists():
            return []
        return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]

    def _append(self, filename: str, record: dict) -> None:
        with (self.root / filename).open("a", encoding="utf-8") as out:
            out.write(json.dumps(record, ensure_ascii=False, sort_keys=True) + "\n")

    def records(self) -> list[dict]:
        return self._read("manifest.jsonl")

    def errors(self) -> list[dict]:
        return self._read("errors.jsonl")

    def error(self, source_family: str, identity: str, reason: str) -> None:
        self._append("errors.jsonl", {"source_family": source_family, "identity": identity, "reason": reason})

    def add(self, metadata: dict, content: str) -> bool:
        record = dict(metadata)
        for field in ("source_family", "stable_document_id", "external_revision_id",
                      "source_timestamp_utc", "retrieved_at_utc", "source_url", "license_status"):
            if not isinstance(record.get(field), str) or not record[field]:
                raise ValueError(f"missing manifest field: {field}")
        if "previous_revision_id" not in record:
            raise ValueError("previous revision relation must be explicit")
        for field in ("source_timestamp_utc", "retrieved_at_utc"):
            record[field] = utc(record[field])
        data = content.encode("utf-8")
        digest = sha256(data)
        record.update(content_sha256=digest, content_path=f"content/{digest}.txt",
                      acquisition_version=VERSION)
        identity = ("source_family", "stable_document_id", "external_revision_id")
        for previous in self.records():
            if all(previous[k] == record[k] for k in identity):
                if any(previous.get(k) != v for k, v in record.items() if k != "retrieved_at_utc"):
                    raise ValueError("conflicting content or metadata for external revision identity")
                self.content(previous)
                return False
        path = self.root / record["content_path"]
        if path.exists():
            if sha256(path.read_bytes()) != digest:
                raise ValueError("existing content digest mismatch")
        else:
            path.write_bytes(data)
        self._append("manifest.jsonl", record)
        return True

    def content(self, record: dict) -> str:
        digest = record["content_sha256"]
        expected_path = f"content/{digest}.txt"
        if (len(digest) != 64 or any(c not in "0123456789abcdef" for c in digest)
                or record["content_path"] != expected_path):
            raise ValueError("invalid content identity/path")
        path = self.root / expected_path
        if path.is_symlink() or not path.resolve().is_relative_to(self.root):
            raise ValueError("unsafe content path")
        data = path.read_bytes()
        if sha256(data) != digest:
            raise ValueError("content digest mismatch")
        return data.decode("utf-8")
