import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { validateManifest, validateNetwork } from "../runtime/schema.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PKG_DIR = path.resolve(__dirname, "..");

const manifest = JSON.parse(fs.readFileSync(path.join(PKG_DIR, "agent-manifest.json"), "utf8"));
const network = JSON.parse(fs.readFileSync(path.join(PKG_DIR, "inferra_freshness.network.json"), "utf8"));
const links = JSON.parse(fs.readFileSync(path.join(PKG_DIR, "links.json"), "utf8"));

test("checked-in public manifest, network, and links validate cleanly", () => {
  const mRes = validateManifest(manifest);
  assert.equal(mRes.valid, true, `manifest errors: ${mRes.errors.join("; ")}`);

  const entry = manifest.networks[0];
  assert.equal(entry.name, "inferra_freshness");
  assert.equal(entry.front_man, "inferra_guide");
  assert.equal(links.version, 1);

  const nRes = validateNetwork(network, entry, manifest, links.networks.inferra_freshness);
  assert.equal(nRes.valid, true, `network errors: ${nRes.errors.join("; ")}`);
  assert.deepEqual(Array.from(nRes.agents.keys()), ["inferra_guide", "freshness_agent", "evidence_agent"]);
  assert.equal(manifest.peer_policy.mode, "closed");
  assert.deepEqual(manifest.allowed_peers, []);
  assert.equal(manifest.llm_router.mock, false);
  assert.equal(manifest.deployment.credential_storage, "memory_only");
});

test("public files contain no embedded API keys or secret patterns", () => {
  const rawFiles = [
    "agent-manifest.json",
    "inferra_freshness.network.json",
    "links.json",
    "index.html",
    "app.js",
    "site-actions.js",
  ];
  const secretRe = /\b(sk-[A-Za-z0-9_-]{16,}|otk_[A-Za-z0-9_-]{16,}|AIza[A-Za-z0-9_-]{24,}|gsk_[A-Za-z0-9_-]{16,}|hf_[A-Za-z0-9_-]{16,})\b/;
  for (const rel of rawFiles) {
    const content = fs.readFileSync(path.join(PKG_DIR, rel), "utf8");
    assert.equal(secretRe.test(content), false, `Potential secret detected in ${rel}`);
  }
});

test("validateManifest rejects invalid manifests", () => {
  assert.equal(validateManifest({}).valid, false);
  assert.equal(validateManifest({ networks: [] }).valid, false);
  assert.equal(
    validateManifest({
      networks: [
        { name: "dup", front_man: "a", hocon: "./a.json" },
        { name: "dup", front_man: "a", hocon: "./b.json" },
      ],
    }).valid,
    false,
  );
  assert.equal(
    validateManifest({
      networks: [{ name: "n", front_man: "a", hocon: "./a.json" }],
      allowed_peers: ["https://*.example.com"],
    }).valid,
    false,
  );
  assert.equal(
    validateManifest({
      networks: [{ name: "n", front_man: "a", hocon: "./a.json" }],
      llm_router: { byok_router: "http://insecure.example/v1" },
    }).valid,
    false,
  );
});

test("validateNetwork rejects malformed graphs, substitutions, local paths, and wildcard sly_data", () => {
  const entry = { name: "x", front_man: "front", hocon: "./x.network.json" };
  const base = {
    tools: [
      {
        name: "front",
        function: { description: "Front agent" },
        instructions: "Help the user.",
        tools: [],
      },
    ],
  };
  assert.equal(validateNetwork(base, entry).valid, true);

  // Unresolved substitution
  const withSub = structuredClone(base);
  withSub.metadata = { host: "${SECRET_HOST}" };
  assert.equal(validateNetwork(withSub, entry).valid, false);

  // Local path
  const withLocal = structuredClone(base);
  withLocal.metadata = { file: "/Users/alice/private.txt" };
  assert.equal(validateNetwork(withLocal, entry).valid, false);

  // Duplicate agent
  const withDup = structuredClone(base);
  withDup.tools.push(structuredClone(base.tools[0]));
  assert.equal(validateNetwork(withDup, entry).valid, false);

  // front_man is a toolbox tool
  const frontTool = {
    tools: [
      { name: "front", toolbox: "website_foo" },
      { name: "real", function: { description: "d" }, instructions: "i", tools: [] },
    ],
  };
  assert.equal(validateNetwork(frontTool, entry).valid, false);

  // sly_data: true or "*" forbidden
  const slyTrue = structuredClone(base);
  slyTrue.tools[0].allow = { to_downstream: { sly_data: true } };
  assert.equal(validateNetwork(slyTrue, entry).valid, false);

  const slyWildcard = structuredClone(base);
  slyWildcard.tools[0].allow = { to_downstream: { sly_data: ["*"] } };
  assert.equal(validateNetwork(slyWildcard, entry).valid, false);

  // Missing tool reference
  const missingRef = structuredClone(base);
  missingRef.tools[0].tools = ["nonexistent_agent"];
  assert.equal(validateNetwork(missingRef, entry).valid, false);

  // Coded tool class rejected in portable data-only runtime
  const codedTool = structuredClone(base);
  codedTool.tools.push({ name: "c1", class: "pkg.CustomTool", function: { description: "d" } });
  assert.equal(validateNetwork(codedTool, entry).valid, false);
});


test("default BYOK model is immediately usable with a user-supplied free router key", () => {
  const html = fs.readFileSync(path.join(PKG_DIR, "index.html"), "utf8");
  assert.match(html, /id="router-model" value="openrouter\/free"/);
  assert.match(html, /id="router-key" data-agent-check="key"/);
  assert.match(html, /id="router-save-btn" data-agent-check="key-save"/);
});
