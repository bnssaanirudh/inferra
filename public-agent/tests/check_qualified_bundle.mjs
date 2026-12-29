/** Check the actual built bundle, including its runtime's default evidence pin. */
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import { pathToFileURL } from "node:url";

assert.ok(process.argv[2], "Usage: node check_qualified_bundle.mjs <bundle-dir>");
const root = path.resolve(process.argv[2]);
const record = JSON.parse(await readFile(new URL("../reviewed-evidence.json", import.meta.url)));
const manifest = JSON.parse(await readFile(path.join(root, "RELEASE_MANIFEST.json")));
assert.equal(manifest.artifact_included, true);
assert.equal(manifest.trusted_digest_pinned, true);
assert.equal(manifest.trusted_artifact_sha256, record.extracted_sha256);
assert.equal(manifest.artifact_sha256, record.extracted_sha256);
const files = (await readdir(root, { recursive: true, withFileTypes: true }))
  .filter(entry => entry.isFile())
  .map(entry => path.relative(root, path.join(entry.parentPath ?? entry.path, entry.name)).split(path.sep).join("/"))
  .sort();
assert.deepEqual(files, [...Object.keys(manifest.files), "RELEASE_MANIFEST.json"].sort());
for (const [rel, digest] of Object.entries(manifest.files)) {
  const bytes = await readFile(path.join(root, rel));
  assert.equal(createHash("sha256").update(bytes).digest("hex"), digest, rel);
}
const runtime = await import(pathToFileURL(path.join(root, "runtime/evidence.js")).href);
assert.equal(runtime.TRUSTED_ARTIFACT_SHA256, record.extracted_sha256);
const bytes = await readFile(path.join(root, "data/verified-replay.json"));
const result = await runtime.verifyReplayArtifact(new Uint8Array(bytes));
assert.equal(result.status, "digest_verified");
assert.equal(result.origin_verified, true);
assert.equal(result.artifact.unseen_insertion.added[0], "C");
const tampered = new Uint8Array(bytes);
tampered[0] ^= 1;
const rejected = await runtime.verifyReplayArtifact(tampered);
assert.equal(rejected.status, "invalid");
assert.equal(rejected.origin_verified, false);
console.log("QUALIFIED_BUNDLE_PASSED: all file digests, runtime pin, real replay, and tamper rejection");
