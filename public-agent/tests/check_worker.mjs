import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import path from "node:path";

const worker = (await import(pathToFileURL(path.resolve(process.argv[2])).href)).default;
const base = "https://example.test";
const record = JSON.parse(await readFile(new URL("../reviewed-evidence.json", import.meta.url)));
const manifest = await (await worker.fetch(new Request(base + "/RELEASE_MANIFEST.json"))).json();
for (const [rel, digest] of Object.entries(manifest.files)) {
  const res = await worker.fetch(new Request(base + "/" + rel));
  assert.equal(res.status, 200, rel);
  assert.equal(createHash("sha256").update(Buffer.from(await res.arrayBuffer())).digest("hex"), digest, rel);
}
for (const route of ["/agent-manifest.json", "/inferra_freshness.network.json", "/links.json"]) {
  const res = await worker.fetch(new Request(base + route, { headers: { Origin: "https://peer.example" } }));
  assert.equal(res.headers.get("Access-Control-Allow-Origin"), "*");
  assert.equal(res.headers.get("Content-Type"), "application/json; charset=utf-8");
  const preflight = await worker.fetch(new Request(base + route, { method: "OPTIONS" }));
  assert.equal(preflight.status, 204);
  assert.equal(preflight.headers.get("Access-Control-Allow-Origin"), "*");
}
const home = await worker.fetch(new Request(base + "/"));
assert.equal(home.status, 200);
assert.match(await home.text(), /INFERRA/);
assert.equal((await worker.fetch(new Request(base + "/data/verified-replay.json"))).headers.get("Access-Control-Allow-Origin"), null);
assert.equal(manifest.trusted_artifact_sha256, record.extracted_sha256);
assert.equal((await worker.fetch(new Request(base + "/admin"))).status, 404);
assert.equal((await worker.fetch(new Request(base + "/agent-manifest.json", {method: "POST"}))).status, 405);
console.log("QUALIFIED_WORKER_PASSED: unchanged asset bytes, explicit public CORS, read-only routes");
