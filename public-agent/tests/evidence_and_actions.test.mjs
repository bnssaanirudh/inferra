import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { createSiteActions } from "../site-actions.js";
import {
  computeProvenanceHash,
  computeResultHash,
  loadSameOriginReplayArtifact,
  PINNED_FIXTURE_SHA256,
  sha256Hex,
  verifyReplayArtifact,
} from "../runtime/evidence.js";
import { runFixtureWalkthrough } from "../runtime/walkthrough.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..", "..");

/**
 * TEST-ONLY helper that constructs a structurally valid replay payload from the
 * repository's actual fixtures so verifier and action logic can be tested without
 * checking fabricated evidence into public-agent/.
 */
async function buildTestOnlyReplayArtifact() {
  const mutations = fs
    .readFileSync(path.join(REPO_ROOT, "fixtures", "manual_mutations.jsonl"), "utf8")
    .trim()
    .split(/\r?\n/)
    .map((line) => JSON.parse(line));
  const queries = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "fixtures", "manual_queries.json"), "utf8"));
  const expected = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "fixtures", "manual_expected.json"), "utf8"));
  const query = queries.find((q) => q.query_id === "eligible-suppliers");
  const planHash = "a".repeat(64);

  const snapshots = [];
  for (const snap of expected.snapshots) {
    const wm = snap.watermark;
    const latest = new Map();
    for (let i = 0; i < wm; i += 1) {
      latest.set(mutations[i].document_id, mutations[i]);
    }
    const qExp = snap.queries["eligible-suppliers"];
    const confirmed = [...qExp.confirmed].sort();
    const unresolved = [...qExp.unresolved].sort();
    const evidence = [];
    for (const ent of confirmed) {
      const doc = Array.from(latest.values()).find((d) => d.entity_id === ent && !d.tombstone);
      for (const field of ["certification_active", "contract_expiry"]) {
        const fact = doc.facts.find((f) => f.attribute === field);
        evidence.push({
          entity_id: ent,
          field,
          document_id: doc.document_id,
          version: doc.version,
          span: { start: fact.span.start, end: fact.span.end },
        });
      }
    }
    evidence.sort((a, b) =>
      `${a.entity_id}|${a.field}|${a.document_id}|${a.version}|${a.span.start}|${a.span.end}`.localeCompare(
        `${b.entity_id}|${b.field}|${b.document_id}|${b.span.start}|${b.span.end}`,
      ),
    );
    const unresolved_reasons = [{ entity_id: "U", field: "contract_expiry", reason: "explicit_unknown" }];
    const answer = {
      query_id: "eligible-suppliers",
      plan_hash: planHash,
      as_of: query.as_of,
      projection: "entities",
      scope: "live_exact",
      processing_watermark: wm,
      requested_watermark: wm,
      last_evaluated_watermark: wm,
      freshness: "fresh",
      confirmed_entities: confirmed,
      unresolved_entities: unresolved,
      confirmed_count: confirmed.length,
      unresolved_count: unresolved.length,
      evidence,
      unresolved_reasons,
    };
    answer.result_hash = await computeResultHash(answer);
    answer.provenance_hash = await computeProvenanceHash(answer);
    snapshots.push({ watermark: wm, note: snap.note, answer });
  }

  return {
    schema_version: 1,
    data_scope: "synthetic_fixture_only",
    generation: "native_cli_replay_and_independent_sql_oracle",
    fixture_sha256: { ...PINNED_FIXTURE_SHA256 },
    oracle_comparisons: 30,
    query,
    snapshots,
    unseen_insertion: {
      before_watermark: 4,
      after_watermark: 5,
      previous_citation_documents: ["doc-A", "doc-B"],
      citation_only_baseline: ["A", "B"],
      native_confirmed: ["A", "B", "C"],
      added: ["C"],
      unresolved: ["U"],
      prior_evidence_unchanged: true,
    },
    documents: mutations.map((row) => ({
      document_id: row.document_id,
      entity_id: row.entity_id,
      version: row.version,
      content: row.content,
      tombstone: row.tombstone,
    })),
  };
}

test("absent and 404 evidence artifacts fail closed", async () => {
  const absent = await verifyReplayArtifact(null);
  assert.equal(absent.status, "absent");
  assert.equal(absent.origin_verified, false);
  assert.equal(absent.artifact, null);

  const fetched404 = await loadSameOriginReplayArtifact(async () => ({
    ok: false,
    status: 404,
  }));
  assert.equal(fetched404.status, "absent");
  assert.equal(fetched404.origin_verified, false);

  const actions = createSiteActions(() => absent);
  const statusRes = await actions.invoke("website_get_evidence_status", {});
  assert.equal(statusRes.ok, true);
  assert.equal(statusRes.result.usable, false);
  assert.equal(statusRes.result.origin_verified, false);

  const snapRes = await actions.invoke("website_get_snapshot", { watermark: 5 });
  assert.equal(snapRes.ok, false);
  assert.equal(snapRes.error, "EVIDENCE_UNAVAILABLE");

  const wt = await runFixtureWalkthrough(actions);
  assert.equal(wt.ok, false);
  assert.equal(wt.is_llm_run, false);
  assert.equal(wt.is_conformance_claim, false);
  assert.equal(wt.origin_verified, false);
});

test("fails closed when Web Crypto (crypto.subtle) is unavailable", async () => {
  const valid = await buildTestOnlyReplayArtifact();
  const raw = JSON.stringify(valid);
  const originalDesc = Object.getOwnPropertyDescriptor(globalThis, "crypto");
  Object.defineProperty(globalThis, "crypto", {
    value: {},
    configurable: true,
    writable: true,
  });
  try {
    const res = await verifyReplayArtifact(raw);
    assert.equal(res.status, "invalid");
    assert.equal(res.verification_level, "crypto_unavailable");
    assert.equal(res.origin_verified, false);
    assert.equal(res.artifact, null);
    assert.match(res.errors[0], /Web Crypto/i);
  } finally {
    if (originalDesc) {
      Object.defineProperty(globalThis, "crypto", originalDesc);
    }
  }
});

test("malformed, unpinned, tampered, or span-invalid artifacts are rejected", async () => {
  assert.equal((await verifyReplayArtifact("{not json")).status, "invalid");
  assert.equal((await verifyReplayArtifact("x".repeat(2 * 1024 * 1024 + 10))).status, "invalid");

  const valid = await buildTestOnlyReplayArtifact();
  const rawValid = JSON.stringify(valid);
  const resNoPin = await verifyReplayArtifact(rawValid);
  assert.equal(resNoPin.status, "structural_only_origin_unverified");
  assert.equal(resNoPin.origin_verified, false);
  assert.ok(resNoPin.warnings.length > 0);

  // Truncated/invalid trusted digest fails closed
  const truncatedRes = await verifyReplayArtifact(rawValid, { trustedArtifactSha256: "B14D0" });
  assert.equal(truncatedRes.status, "invalid");
  assert.equal(truncatedRes.verification_level, "invalid_trusted_digest");

  // Parsed object cannot be accepted against a trusted raw digest
  const objRes = await verifyReplayArtifact(valid, { trustedArtifactSha256: await sha256Hex(rawValid) });
  assert.equal(objRes.status, "invalid");

  // Wrong data_scope
  const wrongScope = structuredClone(valid);
  wrongScope.data_scope = "live_production";
  assert.equal((await verifyReplayArtifact(wrongScope)).status, "invalid");

  // Wrong self-asserted fixture hash
  const badFixture = structuredClone(valid);
  badFixture.fixture_sha256["manual_mutations.jsonl"] = "0".repeat(64);
  assert.equal((await verifyReplayArtifact(badFixture)).status, "invalid");

  // Tampered result_hash (without recompute)
  const badHash = structuredClone(valid);
  badHash.snapshots[0].answer.result_hash = "f".repeat(64);
  assert.equal((await verifyReplayArtifact(badHash)).status, "invalid");

  // Tampered provenance_hash (without recompute)
  const badProv = structuredClone(valid);
  badProv.snapshots[1].answer.provenance_hash = "e".repeat(64);
  assert.equal((await verifyReplayArtifact(badProv)).status, "invalid");

  // Out-of-bounds span
  const badSpan = structuredClone(valid);
  badSpan.snapshots[0].answer.evidence[0].span.end = 9999;
  assert.equal((await verifyReplayArtifact(badSpan)).status, "invalid");

  // Changed prior citation evidence between W4 and W5 (even with recomputed provenance_hash)
  const changedPrior = structuredClone(valid);
  changedPrior.snapshots[1].answer.evidence[0].version = 2;
  changedPrior.snapshots[1].answer.provenance_hash = await computeProvenanceHash(changedPrior.snapshots[1].answer);
  assert.equal((await verifyReplayArtifact(changedPrior)).status, "invalid");
});

test("adversarial tamper + recompute bypasses internal hashes unless bound to a trusted raw digest", async () => {
  const valid = await buildTestOnlyReplayArtifact();
  const rawValid = JSON.stringify(valid);
  const trustedDigest = await sha256Hex(rawValid);

  // Untampered raw JSON matches trusted digest -> digest_verified & origin_verified: true
  const verified = await verifyReplayArtifact(rawValid, { trustedArtifactSha256: trustedDigest });
  assert.equal(verified.status, "digest_verified");
  assert.equal(verified.origin_verified, true);
  assert.equal(verified.warnings.length, 0);

  // Adversarial mutation: alter W8 snapshot membership & note, then RECOMPUTE internal
  // result_hash and provenance_hash while keeping self-asserted fixture_sha256 & oracle_comparisons.
  const tampered = structuredClone(valid);
  const w8 = tampered.snapshots.find((s) => s.watermark === 8);
  w8.note = "FORGED NOTE: claiming A was disqualified instead of B";
  w8.answer.confirmed_entities = ["A"];
  w8.answer.confirmed_count = 1;
  w8.answer.evidence = w8.answer.evidence.filter((e) => e.entity_id === "A");
  w8.answer.result_hash = await computeResultHash(w8.answer);
  w8.answer.provenance_hash = await computeProvenanceHash(w8.answer);
  const rawTampered = JSON.stringify(tampered);

  // Without trusted digest: structural checks PASS, so it MUST be labeled origin unverified!
  const unpinnedTampered = await verifyReplayArtifact(rawTampered);
  assert.equal(unpinnedTampered.status, "structural_only_origin_unverified");
  assert.equal(unpinnedTampered.origin_verified, false);
  assert.ok(unpinnedTampered.warnings.length > 0);

  // With trusted digest: MUST be REJECTED immediately due to raw SHA-256 mismatch!
  const pinnedTampered = await verifyReplayArtifact(rawTampered, { trustedArtifactSha256: trustedDigest });
  assert.equal(pinnedTampered.status, "invalid");
  assert.equal(pinnedTampered.verification_level, "digest_mismatch");
  assert.equal(pinnedTampered.origin_verified, false);
  assert.equal(pinnedTampered.artifact, null);
});

test("read-only actions validate strict schemas, propagate trust level, and reject unsafe inputs", async () => {
  const artifact = await buildTestOnlyReplayArtifact();
  const raw = JSON.stringify(artifact);
  const state = await verifyReplayArtifact(raw);
  const actions = createSiteActions(() => state);

  // Trust metadata propagated honestly on unverified-origin artifact
  const statusRes = await actions.invoke("website_get_evidence_status", {});
  assert.equal(statusRes.ok, true);
  assert.equal(statusRes.result.usable, true);
  assert.equal(statusRes.result.origin_verified, false);
  assert.equal(statusRes.result.verification_level, "structural_only_origin_unverified");
  assert.ok(statusRes.result.trust_warning);

  // Valid calls propagate origin_verified: false
  const listRes = await actions.invoke("website_list_snapshots", {});
  assert.equal(listRes.ok, true);
  assert.equal(listRes.origin_verified, false);
  assert.equal(listRes.result.snapshots.length, 7);

  const cmp = await actions.invoke("website_compare_watermarks", { from_watermark: 4, to_watermark: 5 });
  assert.equal(cmp.ok, true);
  assert.equal(cmp.origin_verified, false);
  assert.deepEqual(cmp.result.added_confirmed, ["C"]);
  assert.equal(cmp.result.prior_evidence_unchanged, true);

  const entC = await actions.invoke("website_get_entity_evidence", { watermark: 5, entity_id: "C" });
  assert.equal(entC.ok, true);
  assert.equal(entC.result.classification, "confirmed");
  assert.ok(entC.result.evidence.length > 0);
  assert.ok(entC.result.evidence[0].matched_text.length > 0);

  const entU = await actions.invoke("website_get_entity_evidence", { watermark: 5, entity_id: "U" });
  assert.equal(entU.ok, true);
  assert.equal(entU.result.classification, "unresolved");
  assert.equal(entU.result.unresolved_reasons[0].reason, "explicit_unknown");

  // Unknown watermarks / wrong types / extra properties / forbidden actions
  for (const badWm of [1, 3, 11, 99, "5", 5.5, null]) {
    const res = await actions.invoke("website_get_snapshot", { watermark: badWm });
    assert.equal(res.ok, false);
    assert.equal(res.error, "INVALID_ARGUMENTS");
  }

  assert.equal(
    (await actions.invoke("website_get_snapshot", { watermark: 5, sql: "SELECT * FROM revisions" })).ok,
    false,
  );
  assert.equal(
    (await actions.invoke("website_get_entity_evidence", { watermark: 5, entity_id: "../etc/passwd" })).ok,
    false,
  );
  assert.equal(
    (await actions.invoke("website_get_unseen_insertion", { url: "https://attacker.example/" })).ok,
    false,
  );
  assert.equal((await actions.invoke("shell_exec", { cmd: "id" })).error, "UNKNOWN_ACTION");

  // No-key deterministic walkthrough clearly marked non-LLM and origin unverified
  const wt = await runFixtureWalkthrough(actions);
  assert.equal(wt.ok, true);
  assert.equal(wt.is_llm_run, false);
  assert.equal(wt.is_conformance_claim, false);
  assert.equal(wt.origin_verified, false);
  assert.equal(wt.verification_level, "structural_only_origin_unverified");
  assert.ok(wt.trust_warning);
  assert.deepEqual(wt.unseen_insertion.added, ["C"]);
});
