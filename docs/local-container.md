# Local container release candidate

Linux Docker Engine with Compose v2 is required. The dashboard intentionally
uses host networking to maintain its existing loopback-only binding. Do not
publish it through a proxy or expose the Rust service over the network.
Docker Desktop users without compatible host networking should use the
[native quick start](local-service.md).

From the repository root:

```bash
docker compose -f compose.local.yaml build dashboard
docker compose -f compose.local.yaml run --rm init
docker compose -f compose.local.yaml up -d dashboard worker
```

The init command seeds only the curated fixture in a new local volume and
prints an operator bearer token once. Store it securely; do not include it in
logs, scripts, a URL or Git. Open http://127.0.0.1:8081/ and enter the token.
Set INFERRA_PORT to an unused port if 8081 is occupied. The worker polls
registered watches every five seconds. Use the service guide to explore the
schema, annotated query and saved-watch lifecycle.

The image builds the locked Rust executable and includes the local Python
service, using a nonroot account, read-only container root, dropped Linux
capabilities and persistent named volume. Init and worker have no network.
The demo supports exact sidecar retrieval; optional ANN dependencies and model
downloads are not embedded in this image. This is not an Internet deployment,
nor does it supply OIDC, TLS, production authorization or autonomous ingestion.

```bash
docker compose -f compose.local.yaml stop dashboard worker
docker compose -f compose.local.yaml run --rm worker service.backup backup \
  --config /workspace/demo/tenant/config.json --tenant local --output /workspace/backup
docker compose -f compose.local.yaml run --rm worker service.backup restore \
  --snapshot /workspace/backup --output /workspace/restored
```

The restored workspace uses a fresh token, and its path must be explicitly
selected when starting the service and worker. Recovery copies stay in the
private volume; export them to independently secured storage before relying on
them for host-loss recovery. A stopped container does not delete the volume.
Never run `down --volumes` on a real workspace unless intending to delete all
data. Init refuses to overwrite an existing demo, including a failed partial
initialization. Investigate such a directory and use a new Compose project
rather than removing a workspace blindly.

Smoke workflow: `.github/workflows/local-release.yml` creates a disposable
CI-only volume, verifies the HTTP response, authenticated overview, worker run
and non-overwrite property, then removes the disposable CI volume. This
qualifies the packaged demo, not production security.
