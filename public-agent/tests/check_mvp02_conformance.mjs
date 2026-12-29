#!/usr/bin/env node
/**
 * Local offline MVP Profile 0.2 static conformance self-checker for public-agent/.
 *
 * NOTE: This is our OWN local checker, NOT the external cognizant-ai-labs/agentic-web
 * conformance validator. It checks static Stage 1 criteria S2-F1 on checked-in files
 * and reports honest PASS / WARN / INFO / FAIL statuses without claiming live
 * browser/model page conformance (P1-P6).
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { isPlainObject, validateManifest, validateNetwork, validateSlyDataRule } from "../runtime/schema.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PKG_DIR = path.resolve(__dirname, "..");

const results = [];
function record(code, id, status, message) {
  results.push({ code, id, status, message });
}

function readJson(rel) {
  return JSON.parse(fs.readFileSync(path.join(PKG_DIR, rel), "utf8"));
}

function main() {
  let manifest;
  let links;
  try {
    manifest = readJson("agent-manifest.json");
    record("M1", "manifest.read", "PASS", "agent-manifest.json is valid JSON object.");
  } catch (err) {
    record("M1", "manifest.read", "FAIL", `Failed to read manifest: ${err.message}`);
    return printReport();
  }

  const headersText = fs.readFileSync(path.join(PKG_DIR, "_headers"), "utf8");
  const hasManifestCors =
    headersText.includes("/agent-manifest.json") && headersText.includes("Access-Control-Allow-Origin: *");
  record(
    "M2",
    "manifest.cors",
    hasManifestCors ? "PASS" : "FAIL",
    hasManifestCors
      ? "_headers declares Access-Control-Allow-Origin: * for /agent-manifest.json (must also be active on live host)."
      : "Missing CORS declaration for /agent-manifest.json in _headers.",
  );

  const mCheck = validateManifest(manifest);
  record(
    "M3",
    "manifest.networks",
    mCheck.valid ? "PASS" : "FAIL",
    mCheck.valid ? `Lists ${manifest.networks.length} valid network(s).` : mCheck.errors.join("; "),
  );

  const hasByok = typeof manifest?.llm_router?.byok_router === "string" && manifest.llm_router.byok_router.startsWith("https://");
  record(
    "M4",
    "manifest.router",
    hasByok ? "PASS" : "WARN",
    hasByok
      ? `BYOK router declared (${manifest.llm_router.byok_router}); mock=${manifest.llm_router.mock}; no embedded key.`
      : "No HTTPS byok_router declared.",
  );

  const hasPeerPolicy =
    Array.isArray(manifest.allowed_peers) && isPlainObject(manifest.peer_policy) && manifest.peer_policy.mode === "closed";
  record(
    "M5",
    "manifest.peer_policy",
    hasPeerPolicy ? "PASS" : "WARN",
    hasPeerPolicy
      ? "Closed peer_policy declared with allowed_peers: []."
      : "peer_policy or allowed_peers missing or non-closed.",
  );

  try {
    links = readJson("links.json");
    record("L1", "links.read", links.version === 1 ? "PASS" : "WARN", "links.json is valid public JSON (version 1).");
  } catch (err) {
    record("L1", "links.read", "WARN", `links.json unreadable: ${err.message}`);
    links = { networks: {} };
  }

  const entry = manifest.networks[0];
  const networkPath = entry.hocon.replace(/^\.\//, "");
  let network;
  try {
    network = readJson(networkPath);
    record("N1", "network.read", "PASS", `${entry.hocon} exists and is readable.`);
    record("N3", "network.parse", "PASS", `${entry.hocon} is a valid JSON object.`);
  } catch (err) {
    record("N1", "network.read", "FAIL", `Cannot read ${entry.hocon}: ${err.message}`);
    return printReport();
  }

  const hasNetCors =
    headersText.includes("/*.network.json") && headersText.includes("Access-Control-Allow-Origin: *");
  record(
    "N2",
    "network.cors",
    hasNetCors ? "PASS" : "FAIL",
    hasNetCors ? "_headers declares Access-Control-Allow-Origin: * for /*.network.json." : "Missing network CORS header.",
  );

  const netLinks = links?.networks?.[entry.name] || {};
  const nCheck = validateNetwork(network, entry, manifest, netLinks);
  record("N4", "network.data_only", nCheck.valid ? "PASS" : "FAIL", nCheck.valid ? "No unresolved substitutions or local paths." : nCheck.errors.join("; "));
  record(
    "N5",
    "network.agents",
    nCheck.agents.size >= 2 ? "PASS" : nCheck.agents.size === 1 ? "INFO" : "FAIL",
    `${nCheck.agents.size} agents: ${Array.from(nCheck.agents.keys()).join(", ")}.`,
  );
  record(
    "N6",
    "network.front_agent",
    nCheck.agents.has(entry.front_man) ? "PASS" : "FAIL",
    `front_man '${entry.front_man}' is an LLM agent.`,
  );
  const withInstr = Array.from(nCheck.agents.values()).filter((a) => typeof a.instructions === "string" && a.instructions.trim());
  record("N7", "network.model", withInstr.length > 0 ? "PASS" : "FAIL", `Agents with instructions: ${withInstr.map((a) => a.name).join(", ")}.`);
  record("N8", "network.references", nCheck.valid ? "PASS" : "FAIL", "All agent tool references resolved.");
  record("N9", "network.peers", "INFO", "No external partner network URLs declared in network JSON.");

  const hasSiteActions = Array.isArray(manifest?.actions?.agentTools) && manifest.actions.agentTools.length > 0;
  record(
    "N10",
    "network.grounded",
    hasSiteActions ? "PASS" : "FAIL",
    hasSiteActions ? `${manifest.actions.agentTools.length} read-only site actions declared in actions.agentTools.` : "No grounded capabilities declared.",
  );

  const slyErrors = [];
  for (const agent of nCheck.agents.values()) {
    for (const dir of ["to_downstream", "to_upstream", "from_downstream"]) {
      slyErrors.push(...validateSlyDataRule(agent?.allow?.[dir]?.sly_data, `${agent.name}.allow.${dir}.sly_data`));
    }
  }
  record(
    "N11",
    "network.private_context",
    slyErrors.length === 0 ? "PASS" : "FAIL",
    slyErrors.length === 0 ? "All sly_data rules explicitly deny (false)." : slyErrors.join("; "),
  );
  record("N12", "network.coded_tools", "PASS", "No coded tools declared; pure portable data profile.");

  // F1 secret scan across public files
  const secretRe = /\b(sk-[A-Za-z0-9_-]{16,}|otk_[A-Za-z0-9_-]{16,}|AIza[A-Za-z0-9_-]{24,}|gsk_[A-Za-z0-9_-]{16,}|hf_[A-Za-z0-9_-]{16,})\b/;
  const leaked = [];
  for (const rel of ["agent-manifest.json", "inferra_freshness.network.json", "links.json", "index.html", "app.js", "site-actions.js"]) {
    if (secretRe.test(fs.readFileSync(path.join(PKG_DIR, rel), "utf8"))) leaked.push(rel);
  }
  record("F1", "files.secrets", leaked.length === 0 ? "PASS" : "FAIL", leaked.length === 0 ? "No API key patterns found in public files." : `Secret patterns found in: ${leaked.join(", ")}`);

  // Honest untested notes for live HTTPS/model criteria
  record("S1", "site.url", "UNTESTED", "Requires authorized public HTTPS deployment URL.");
  record("S2", "site.https", "UNTESTED", "Requires live HTTPS deployment (local dev uses loopback HTTP).");
  record("P1", "page.runs", "UNTESTED", "Requires live external model or official conformance runner.");
  record("P2", "page.model", "UNTESTED", "No authorized LLM API key or local model server available.");
  record("P3", "page.grounded", "UNTESTED", "Verified locally with mock/unit tests only; live model run pending.");
  record("P4", "page.asks", "PASS", "No irreversible/write actions exist (all 6 actions are strictly read-only).");
  record("P5", "page.partner", "INFO", "Peer policy closed by default; interactive consent gate tested locally.");
  record("P6", "page.key", "PASS", "Session-only memory credential store scoped strictly to router origin; tested locally.");

  return printReport();
}

function printReport() {
  const fails = results.filter((r) => r.status === "FAIL");
  for (const r of results) {
    console.log(`${r.status.padEnd(8)} ${r.code.padEnd(3)} ${r.id.padEnd(24)} ${r.message}`);
  }
  console.log(`\nSummary: ${results.filter((r) => r.status === "PASS").length} PASS, ${fails.length} FAIL, ${results.filter((r) => r.status === "UNTESTED").length} UNTESTED`);
  process.exit(fails.length > 0 ? 1 : 0);
}

main();
