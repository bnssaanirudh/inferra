#!/usr/bin/env node
/**
 * Measures real local performance of:
 * 1. Evidence verification latency (verifyReplayArtifact with SHA-256 recomputation)
 * 2. Deterministic read-only site action latency (all 6 actions)
 * 3. Manifest & network validation latency
 * 4. Process RSS / heap memory footprint
 *
 * Clearly reports environment conditions and test-only artifact caveat.
 * Does NOT fabricate live LLM or production hosting numbers.
 */

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";

import { createSiteActions } from "../site-actions.js";
import {
  computeProvenanceHash,
  computeResultHash,
  PINNED_FIXTURE_SHA256,
  verifyReplayArtifact,
} from "../runtime/evidence.js";
import { validateManifest, validateNetwork } from "../runtime/schema.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PKG_DIR = path.resolve(__dirname, "..");
const REPO_ROOT = path.resolve(PKG_DIR, "..");

function percentile(sorted, p) {
  const idx = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
  return Number(sorted[idx].toFixed(3));
}

async function bench(label, iterations, fn) {
  const times = [];
  for (let i = 0; i < 5; i += 1) await fn(); // warmup
  for (let i = 0; i < iterations; i += 1) {
    const t0 = performance.now();
    await fn();
    times.push(performance.now() - t0);
  }
  times.sort((a, b) => a - b);
  return {
    label,
    iterations,
    p50_ms: percentile(times, 50),
    p95_ms: percentile(times, 95),
    max_ms: Number(times[times.length - 1].toFixed(3)),
  };
}

async function buildBenchArtifact() {
  const mutations = fs
    .readFileSync(path.join(REPO_ROOT, "fixtures", "manual_mutations.jsonl"), "utf8")
    .trim()
    .split(/\r?\n/)
    .map((l) => JSON.parse(l));
  const queries = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "fixtures", "manual_queries.json"), "utf8"));
  const expected = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "fixtures", "manual_expected.json"), "utf8"));
  const query = queries.find((q) => q.query_id === "eligible-suppliers");
  const snapshots = [];
  for (const snap of expected.snapshots) {
    const wm = snap.watermark;
    const latest = new Map();
    for (let i = 0; i < wm; i += 1) latest.set(mutations[i].document_id, mutations[i]);
    const confirmed = [...snap.queries["eligible-suppliers"].confirmed].sort();
    const unresolved = [...snap.queries["eligible-suppliers"].unresolved].sort();
    const evidence = [];
    for (const ent of confirmed) {
      const doc = Array.from(latest.values()).find((d) => d.entity_id === ent && !d.tombstone);
      for (const field of ["certification_active", "contract_expiry"]) {
        const fact = doc.facts.find((f) => f.attribute === field);
        evidence.push({ entity_id: ent, field, document_id: doc.document_id, version: doc.version, span: { ...fact.span } });
      }
    }
    const answer = {
      query_id: "eligible-suppliers",
      plan_hash: "a".repeat(64),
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
      unresolved_reasons: [{ entity_id: "U", field: "contract_expiry", reason: "explicit_unknown" }],
    };
    answer.result_hash = await computeResultHash(answer);
    answer.provenance_hash = await computeProvenanceHash(answer);
    snapshots.push({ watermark: wm, note: snap.note, answer });
  }
  return JSON.stringify({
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
    documents: mutations.map((r) => ({
      document_id: r.document_id,
      entity_id: r.entity_id,
      version: r.version,
      content: r.content,
      tombstone: r.tombstone,
    })),
  });
}

async function main() {
  const manifest = JSON.parse(fs.readFileSync(path.join(PKG_DIR, "agent-manifest.json"), "utf8"));
  const network = JSON.parse(fs.readFileSync(path.join(PKG_DIR, "inferra_freshness.network.json"), "utf8"));
  const raw = await buildBenchArtifact();
  const state = await verifyReplayArtifact(raw);
  const actions = createSiteActions(() => state);

  const results = [
    await bench("validateManifest + validateNetwork", 200, () => {
      validateManifest(manifest);
      validateNetwork(network, manifest.networks[0], manifest, {});
    }),
    await bench("verifyReplayArtifact (full SHA-256 + 7 snapshots)", 100, () =>
      verifyReplayArtifact(raw),
    ),
    await bench("website_get_evidence_status", 200, () => actions.invoke("website_get_evidence_status", {})),
    await bench("website_list_snapshots", 200, () => actions.invoke("website_list_snapshots", {})),
    await bench("website_get_snapshot(W5)", 200, () => actions.invoke("website_get_snapshot", { watermark: 5 })),
    await bench("website_compare_watermarks(W4->W5)", 200, () =>
      actions.invoke("website_compare_watermarks", { from_watermark: 4, to_watermark: 5 }),
    ),
    await bench("website_get_entity_evidence(W5, C)", 200, () =>
      actions.invoke("website_get_entity_evidence", { watermark: 5, entity_id: "C" }),
    ),
    await bench("website_get_unseen_insertion", 200, () => actions.invoke("website_get_unseen_insertion", {})),
  ];

  const mem = process.memoryUsage();
  const report = {
    environment: {
      node: process.version,
      platform: `${os.platform()}-${os.arch()}`,
      cpus: os.cpus().length,
      artifact_bytes: Buffer.byteLength(raw, "utf8"),
      note: "Local Node.js microbenchmark over test-only structurally valid synthetic fixture; excludes network and live LLM latency.",
    },
    memory_mb: {
      rss: Number((mem.rss / 1048576).toFixed(2)),
      heap_used: Number((mem.heapUsed / 1048576).toFixed(2)),
    },
    measurements: results,
  };
  console.log(JSON.stringify(report, null, 2));
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
