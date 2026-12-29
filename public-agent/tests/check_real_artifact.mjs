#!/usr/bin/env node
/**
 * Verifies a CI-generated verified-replay.json file against public-agent/runtime/evidence.js,
 * all 6 read-only site actions, and the no-key deterministic fixture walkthrough.
 *
 * Usage:
 *   node public-agent/tests/check_real_artifact.mjs <path-to-verified-replay.json> [--trusted-sha256 <64-hex>]
 *
 * Intended for CI and local operator verification. Never fabricates data.
 */

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";

import { createSiteActions } from "../site-actions.js";
import { sha256HexBytes, verifyReplayArtifact } from "../runtime/evidence.js";
import { runFixtureWalkthrough } from "../runtime/walkthrough.js";

function parseArgs(argv) {
  const args = { file: null, trustedSha256: null };
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "--trusted-sha256") {
      args.trustedSha256 = argv[i + 1] || "";
      i += 1;
    } else if (!args.file) {
      args.file = argv[i];
    } else {
      throw new Error(`Unexpected argument: ${argv[i]}`);
    }
  }
  return args;
}

async function main() {
  const { file, trustedSha256 } = parseArgs(process.argv.slice(2));
  if (!file) {
    console.error("Usage: node public-agent/tests/check_real_artifact.mjs <verified-replay.json> [--trusted-sha256 <64-hex>]");
    process.exit(2);
  }
  const resolved = path.resolve(file);
  if (!fs.existsSync(resolved) || !fs.statSync(resolved).isFile()) {
    console.error(`Artifact not found: ${resolved}`);
    process.exit(1);
  }

  const rawBytes = new Uint8Array(fs.readFileSync(resolved));
  const actualSha256 = await sha256HexBytes(rawBytes);
  const state = await verifyReplayArtifact(rawBytes, {
    trustedArtifactSha256: trustedSha256 || null,
  });

  console.log(`artifact_path=${resolved}`);
  console.log(`artifact_bytes=${rawBytes.byteLength}`);
  console.log(`artifact_sha256=${actualSha256}`);
  console.log(`status=${state.status}`);
  console.log(`origin_verified=${state.origin_verified}`);

  if (state.errors.length > 0) {
    for (const err of state.errors) console.error(`ERROR: ${err}`);
    process.exit(1);
  }

  if (trustedSha256) {
    assert.equal(state.status, "digest_verified");
    assert.equal(state.origin_verified, true);
  } else {
    assert.equal(state.status, "structural_only_origin_unverified");
    assert.equal(state.origin_verified, false);
  }

  // Exercise all 6 read-only actions + walkthrough against the real artifact
  const actions = createSiteActions(() => state);

  const st = await actions.invoke("website_get_evidence_status", {});
  assert.equal(st.ok, true);
  assert.equal(st.result.usable, true);

  const list = await actions.invoke("website_list_snapshots", {});
  assert.equal(list.ok, true);
  assert.equal(list.result.snapshots.length, 7);

  const s5 = await actions.invoke("website_get_snapshot", { watermark: 5 });
  assert.equal(s5.ok, true);
  assert.deepEqual(s5.result.answer.confirmed_entities, ["A", "B", "C"]);

  const cmp45 = await actions.invoke("website_compare_watermarks", { from_watermark: 4, to_watermark: 5 });
  assert.equal(cmp45.ok, true);
  assert.deepEqual(cmp45.result.added_confirmed, ["C"]);
  assert.equal(cmp45.result.prior_evidence_unchanged, true);

  const cmp67 = await actions.invoke("website_compare_watermarks", { from_watermark: 6, to_watermark: 7 });
  assert.equal(cmp67.ok, true);
  assert.equal(cmp67.result.result_hash_changed, false);
  assert.equal(cmp67.result.provenance_hash_changed, true);

  const entC = await actions.invoke("website_get_entity_evidence", { watermark: 5, entity_id: "C" });
  assert.equal(entC.ok, true);
  assert.equal(entC.result.classification, "confirmed");

  const entU = await actions.invoke("website_get_entity_evidence", { watermark: 5, entity_id: "U" });
  assert.equal(entU.ok, true);
  assert.equal(entU.result.classification, "unresolved");

  const unseen = await actions.invoke("website_get_unseen_insertion", {});
  assert.equal(unseen.ok, true);
  assert.deepEqual(unseen.result.added, ["C"]);
  assert.equal(unseen.result.prior_evidence_unchanged, true);

  const wt = await runFixtureWalkthrough(actions);
  assert.equal(wt.ok, true);
  assert.equal(wt.is_llm_run, false);
  assert.equal(wt.is_conformance_claim, false);

  // Confirm negative checks still fail closed on the real artifact
  const badWm = await actions.invoke("website_get_snapshot", { watermark: 99 });
  assert.equal(badWm.ok, false);
  assert.equal(badWm.error, "INVALID_ARGUMENTS");

  console.log("ALL_REAL_ARTIFACT_CHECKS_PASSED");
}

main().catch((err) => {
  console.error(`CHECK_FAILED: ${err.message}`);
  process.exit(1);
});
