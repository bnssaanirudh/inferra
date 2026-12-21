# Local backup and recovery

Stop the Rust ingest process, operator dashboard and refresh worker before
taking a backup. Initialize the source, generic catalog, vector catalog
and watch registry first. This is a quiesced local tenant backup, not a
cross-service online snapshot. The backup takes ordinary SQLite write locks
while copying each committed database using SQLite's backup API.

```bash
PYTHONPATH=tools python3 -m service.backup backup \
  --config local-workspace/tenant/config.json --tenant local \
  --output local-workspace/backup
PYTHONPATH=tools python3 -m service.backup restore \
  --snapshot local-workspace/backup --output local-workspace/restored
PYTHONPATH=tools python3 -m service.server --config local-workspace/restored/config.json
```

Restoration prints a fresh token once rather than retaining the previous
credential. It restores only to a new directory, verifies file SHA-256
and sizes, SQLite integrity and foreign-key checks, committed revision
and annotation clocks, cross-database revision references, and source/catalog
bindings. It explicitly relocates bindings and invalidates restored in-flight
worker leases; attempts are preserved and final-attempt leases become dead.
The original workspace is not modified. A backup is complete only after
its manifest is written. Keep backup directories private: they contain
source documents, evidence, annotations and vectors. Hashes detect accidental
corruption, not malicious modification of both manifest and data. No
encryption, remote backup service, online snapshot, or production recovery
time objective is asserted.
