#!/usr/bin/env node
/**
 * Zero-dependency headless Chrome E2E test suite for public-agent/ using CDP.
 * Uses only Node.js 22 built-ins and a locally installed Chrome/Chromium binary.
 *
 * NOTE: Chat orchestration E2E uses a local TEST-ONLY loopback mock router
 * (NOT a live LLM model run and NOT runtime conformance evidence).
 */

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  computeProvenanceHash,
  computeResultHash,
  PINNED_FIXTURE_SHA256,
} from "../runtime/evidence.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PKG_DIR = path.resolve(__dirname, "..");
const REPO_ROOT = path.resolve(PKG_DIR, "..");

function findChrome() {
  const candidates = [
    process.env.CHROME,
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
    "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
  ].filter(Boolean);
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  return null;
}

async function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function waitForHttp(url, timeoutMs = 8000) {
  const end = Date.now() + timeoutMs;
  while (Date.now() < end) {
    try {
      const res = await fetch(url);
      if (res.status < 500) return true;
    } catch {
      // retry
    }
    await sleep(150);
  }
  throw new Error(`Timed out waiting for ${url}`);
}

class CdpClient {
  #ws;
  #nextId = 1;
  #pending = new Map();
  consoleErrors = [];
  pageErrors = [];

  constructor(wsUrl) {
    this.#ws = new WebSocket(wsUrl);
  }

  async connect() {
    await new Promise((resolve, reject) => {
      this.#ws.addEventListener("open", resolve, { once: true });
      this.#ws.addEventListener("error", reject, { once: true });
    });
    this.#ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(String(ev.data));
      if (msg.id && this.#pending.has(msg.id)) {
        const { resolve, reject } = this.#pending.get(msg.id);
        this.#pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
        else resolve(msg.result);
      } else if (msg.method === "Runtime.exceptionThrown") {
        this.pageErrors.push(msg.params?.exceptionDetails?.text || "exception");
      } else if (msg.method === "Console.messageAdded" && msg.params?.message?.level === "error") {
        this.consoleErrors.push(msg.params.message.text || "console.error");
      }
    });
  }

  send(method, params = {}) {
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async eval(expression) {
    const res = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      throw new Error(`Page eval error: ${res.exceptionDetails.text}`);
    }
    return res.result?.value;
  }

  close() {
    this.#ws.close();
  }
}

async function buildTempReplayJson() {
  const mutations = fs
    .readFileSync(path.join(REPO_ROOT, "fixtures", "manual_mutations.jsonl"), "utf8")
    .trim()
    .split(/\r?\n/)
    .map((line) => JSON.parse(line));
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
    documents: mutations.map((r) => ({
      document_id: r.document_id,
      entity_id: r.entity_id,
      version: r.version,
      content: r.content,
      tombstone: r.tombstone,
    })),
  };
}

function startMockLoopbackRouter() {
  const seenAuth = [];
  const server = http.createServer(async (req, res) => {
    res.setHeader("Access-Control-Allow-Origin", "*");
    res.setHeader("Access-Control-Allow-Headers", "Content-Type, Authorization");
    res.setHeader("Access-Control-Allow-Methods", "POST, OPTIONS");
    if (req.method === "OPTIONS") {
      res.writeHead(204);
      res.end();
      return;
    }
    if (req.method !== "POST" || req.url !== "/v1/chat/completions") {
      res.writeHead(404);
      res.end("not found");
      return;
    }
    seenAuth.push(req.headers.authorization || "");
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const body = JSON.parse(raw);
    const sys = body.messages?.[0]?.content || "";
    const toolMsgs = (body.messages || []).filter((m) => m.role === "tool");

    let message;
    if (sys.includes("inferra_guide")) {
      message = toolMsgs.length === 0
        ? {
            role: "assistant",
            content: "",
            tool_calls: [
              { id: "c1", type: "function", function: { name: "freshness_agent", arguments: JSON.stringify({ request: "W4 to W5 diff" }) } },
              { id: "c2", type: "function", function: { name: "evidence_agent", arguments: JSON.stringify({ request: "Entity C spans at W5" }) } },
            ],
          }
        : {
            role: "assistant",
            content: "[TEST_MOCK_NOT_LIVE_MODEL] synthetic_fixture_only: W5 adds entity C while doc-A and doc-B remain unchanged. origin_verified=false.",
          };
    } else if (sys.includes("freshness_agent")) {
      message = toolMsgs.length === 0
        ? {
            role: "assistant",
            content: "",
            tool_calls: [{ id: "f1", type: "function", function: { name: "website_get_unseen_insertion", arguments: "{}" } }],
          }
        : { role: "assistant", content: "Added C; prior_evidence_unchanged=true." };
    } else if (sys.includes("evidence_agent")) {
      message = toolMsgs.length === 0
        ? {
            role: "assistant",
            content: "",
            tool_calls: [{ id: "e1", type: "function", function: { name: "website_get_entity_evidence", arguments: JSON.stringify({ watermark: 5, entity_id: "C" }) } }],
          }
        : { role: "assistant", content: "Entity C confirmed via doc-C@v1." };
    } else {
      message = { role: "assistant", content: "unexpected agent" };
    }

    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ model: "test-mock-loopback", choices: [{ message }] }));
  });

  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({ server, port: addr.port, seenAuth });
    });
  });
}

function findPython() {
  const candidates = [
    process.env.PYTHON,
    ...(process.platform === "win32" ? ["C:\\Python313\\python.exe"] : []),
    "python3",
    "python",
  ].filter(Boolean);
  for (const p of candidates) {
    try {
      if (path.isAbsolute(p) && (!fs.existsSync(p) || !fs.statSync(p).isFile())) continue;
      const probe = spawnSync(p, ["--version"], { stdio: "ignore", timeout: 5000 });
      if (probe.status === 0) return p;
    } catch {
      // try next candidate
    }
  }
  throw new Error("Could not locate a working Python 3 executable.");
}

function startDevServer(port, replayPath = null) {
  const args = [path.join(PKG_DIR, "dev_server.py"), "--port", String(port)];
  if (replayPath) args.push("--replay-json", replayPath);
  return spawn(findPython(), args, { stdio: "ignore" });
}

async function run() {
  const chromePath = findChrome();
  if (!chromePath) {
    console.log("SKIPPED: Chrome/Chromium not found.");
    process.exit(0);
  }

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "inferra-e2e-"));
  const chromeProfile = path.join(tmpDir, "chrome-profile");
  const validPath = path.join(tmpDir, "valid-test-only.json");
  const badPath = path.join(tmpDir, "tampered.json");
  const validData = await buildTempReplayJson();
  fs.writeFileSync(validPath, JSON.stringify(validData));
  const tampered = structuredClone(validData);
  tampered.snapshots[0].answer.result_hash = "0".repeat(64);
  fs.writeFileSync(badPath, JSON.stringify(tampered));

  const procs = [];
  let cdp = null;
  let mockRouter = null;

  try {
    const sAbsent = startDevServer(18801, null);
    const sBad = startDevServer(18802, badPath);
    const sValid = startDevServer(18803, validPath);
    procs.push(sAbsent, sBad, sValid);
    await Promise.all([
      waitForHttp("http://127.0.0.1:18801/"),
      waitForHttp("http://127.0.0.1:18802/"),
      waitForHttp("http://127.0.0.1:18803/"),
    ]);

    mockRouter = await startMockLoopbackRouter();

    const chrome = spawn(
      chromePath,
      [
        "--headless=new",
        "--disable-gpu",
        "--no-first-run",
        "--no-default-browser-check",
        "--remote-debugging-port=19222",
        `--user-data-dir=${chromeProfile}`,
        "about:blank",
      ],
      { stdio: "ignore" },
    );
    procs.push(chrome);
    await waitForHttp("http://127.0.0.1:19222/json/version");

    const targets = await (await fetch("http://127.0.0.1:19222/json/list")).json();
    const pageTarget = targets.find((t) => t.type === "page") || targets[0];
    cdp = new CdpClient(pageTarget.webSocketDebuggerUrl);
    await cdp.connect();
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    await cdp.send("Console.enable");

    const waitForCondition = async (expr, label, timeoutMs = 8000) => {
      const end = Date.now() + timeoutMs;
      while (Date.now() < end) {
        try {
          if (await cdp.eval(expr)) return;
        } catch {
          // page still navigating
        }
        await sleep(100);
      }
      throw new Error(`Timed out waiting for ${label}; pageErrors=${JSON.stringify(cdp.pageErrors)}; consoleErrors=${JSON.stringify(cdp.consoleErrors)}`);
    };

    const navigate = async (url) => {
      await cdp.send("Page.navigate", { url });
      await waitForCondition(
        `(() => { const b = document.getElementById("evidence-badge"); return b && !b.textContent.includes("checking"); })()`,
        `evidence badge ready on ${url}`,
      );
    };

    // 1. Absent evidence state (Desktop 1280x800)
    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await navigate("http://127.0.0.1:18801/");
    const absentBadge = await cdp.eval(`document.getElementById("evidence-badge").textContent`);
    assert.equal(absentBadge, "Evidence: ABSENT");
    await cdp.eval(`document.getElementById("run-walkthrough-btn").click()`);
    await sleep(200);
    const absentWalk = await cdp.eval(`document.getElementById("walkthrough-output").textContent`);
    assert.match(absentWalk, /refused/i);
    const desktopOverflow = await cdp.eval(`document.documentElement.scrollWidth <= window.innerWidth`);
    assert.equal(desktopOverflow, true, "Desktop layout should not overflow horizontally");

    // 2. Tampered evidence state
    await navigate("http://127.0.0.1:18802/");
    const badBadge = await cdp.eval(`document.getElementById("evidence-badge").textContent`);
    assert.equal(badBadge, "Evidence: INVALID (REJECTED)");

    // 3. Structurally valid (origin unverified) test-only artifact on Desktop + Mobile
    await navigate("http://127.0.0.1:18803/");
    const validBadge = await cdp.eval(`document.getElementById("evidence-badge").textContent`);
    assert.equal(validBadge, "Evidence: STRUCTURAL ONLY (ORIGIN UNVERIFIED)");

    // Check W4/W5 unseen insertion card & entity C span highlight
    const snapshotText = await cdp.eval(`document.getElementById("snapshot-detail").textContent`);
    assert.match(snapshotText, /Citation-only baseline: \[A, B\]/);
    assert.match(snapshotText, /Exact native engine: \[A, B, C\]/);
    const spanMarks = await cdp.eval(`document.querySelectorAll("#entity-detail mark.span-mark").length`);
    assert.ok(spanMarks >= 1, "Expected highlighted UTF-8 byte spans for entity C");

    // Navigate slider to W7 (provenance-only change)
    await cdp.eval(`(() => { const s = document.getElementById("wm-slider"); s.value = "7"; s.dispatchEvent(new Event("input")); })()`);
    await sleep(250);
    const w7Text = await cdp.eval(`document.getElementById("snapshot-detail").textContent`);
    assert.match(w7Text, /result_hash_changed=false/);
    assert.match(w7Text, /provenance_hash_changed=true/);

    // Switch entity spotlight to U (unresolved)
    await cdp.eval(`Array.from(document.querySelectorAll("#entity-controls button")).find(b => b.textContent === "U").click()`);
    await sleep(200);
    const uText = await cdp.eval(`document.getElementById("entity-detail").textContent`);
    assert.match(uText, /unresolved/i);
    assert.match(uText, /explicit_unknown/);

    // Verify all 6 differentiation rows render and clicking W10 moves slider
    const diffRows = await cdp.eval(`document.querySelectorAll("#comparison-tbody tr").length`);
    assert.equal(diffRows, 6, "Expected 6 differentiation comparison rows (W5..W10)");
    await cdp.eval(`document.querySelectorAll("#comparison-tbody tr")[5].click()`);
    await sleep(200);
    const w10Label = await cdp.eval(`document.getElementById("wm-current-label").textContent`);
    assert.equal(w10Label, "W10");

    // Reset to W5 for clean screenshots after checking links and orchestration
    await cdp.eval(`document.querySelectorAll("#comparison-tbody tr")[0].click()`);
    await sleep(200);

    // Check zero broken internal links in header navigation
    const linkResults = await cdp.eval(`
      (async () => {
        const hrefs = Array.from(document.querySelectorAll("a[href]"))
          .map(a => a.getAttribute("href"))
          .filter(h => h && !h.startsWith("#") && !h.startsWith("http"));
        const checks = [];
        for (const h of hrefs) {
          const r = await fetch(h);
          checks.push({ href: h, status: r.status });
        }
        return checks;
      })()
    `);
    assert.ok(linkResults.length >= 4);
    for (const lc of linkResults) {
      assert.equal(lc.status, 200, `Broken internal link ${lc.href}: HTTP ${lc.status}`);
    }

    // Invalid watermark rejected directly via ES module import in real Chrome
    const invalidWmResult = await cdp.eval(`
      (async () => {
        const { createSiteActions } = await import("./site-actions.js");
        const { loadSameOriginReplayArtifact } = await import("./runtime/evidence.js");
        const st = await loadSameOriginReplayArtifact();
        const actions = createSiteActions(() => st);
        return actions.invoke("website_get_snapshot", { watermark: 99 });
      })()
    `);
    assert.equal(invalidWmResult.ok, false);
    assert.equal(invalidWmResult.error, "INVALID_ARGUMENTS");

    // 4. Mobile layout check (390x844)
    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await sleep(250);
    const mobileOverflow = await cdp.eval(`document.documentElement.scrollWidth <= window.innerWidth`);
    assert.equal(mobileOverflow, true, "Mobile layout should not overflow horizontally");

    // 5. Model delegation, execution trace & credential isolation (TEST MOCK LOOPBACK)
    const testKey = "sk-e2e-test-only-0123456789abcdef";
    await cdp.eval(`
      (() => {
        document.getElementById("router-url").value = "http://127.0.0.1:${mockRouter.port}/v1";
        document.getElementById("router-model").value = "test-mock-loopback";
        document.getElementById("router-key").value = "${testKey}";
        document.getElementById("router-save-btn").click();
      })()
    `);
    await sleep(150);
    const keyInputCleared = await cdp.eval(`document.getElementById("router-key").value === ""`);
    assert.equal(keyInputCleared, true);
    const storageCheck = await cdp.eval(`({ ls: localStorage.length, ss: sessionStorage.length, ck: document.cookie })`);
    assert.deepEqual(storageCheck, { ls: 0, ss: 0, ck: "" });

    await cdp.eval(`
      (() => {
        document.getElementById("chat-input").value = "Explain W4 to W5 drift and entity C evidence.";
        document.getElementById("chat-send").click();
      })()
    `);
    await sleep(800);
    const chatText = await cdp.eval(`document.getElementById("chat-messages").textContent`);
    const traceText = await cdp.eval(`document.getElementById("trace-log").textContent`);
    assert.match(chatText, /TEST_MOCK_NOT_LIVE_MODEL/);
    assert.match(traceText, /inferra_guide -> freshness_agent/);
    assert.match(traceText, /inferra_guide -> evidence_agent/);
    assert.match(traceText, /run\.completed/);
    assert.equal(chatText.includes(testKey), false, "Key must never appear in chat");
    assert.equal(traceText.includes(testKey), false, "Key must never appear in trace");
    assert.ok(mockRouter.seenAuth.every((h) => h === `Bearer ${testKey}`));

    // Verify interactive agent-graph nodes updated from idle -> completed
    const nodeStates = await cdp.eval(`({
      guide: document.querySelector('[data-state-label="inferra_guide"]').textContent,
      fresh: document.querySelector('[data-state-label="freshness_agent"]').textContent,
      evid: document.querySelector('[data-state-label="evidence_agent"]').textContent,
    })`);
    assert.match(nodeStates.guide, /completed/);
    assert.match(nodeStates.fresh, /completed/);
    assert.match(nodeStates.evid, /completed/);

    // Capture high-resolution dashboard screenshots if CAPTURE_SCREENSHOTS=1
    if (process.env.CAPTURE_SCREENSHOTS === "1") {
      const shotDir = path.join(REPO_ROOT, "docs", "screenshots");
      fs.mkdirSync(shotDir, { recursive: true });
      await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 2, mobile: false });
      await sleep(200);
      const desktopShot = await cdp.send("Page.captureScreenshot", { format: "png", captureBeyondViewport: true });
      fs.writeFileSync(path.join(shotDir, "dashboard-desktop.png"), Buffer.from(desktopShot.data, "base64"));

      await cdp.send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
      await sleep(200);
      const mobileShot = await cdp.send("Page.captureScreenshot", { format: "png", captureBeyondViewport: true });
      fs.writeFileSync(path.join(shotDir, "dashboard-mobile.png"), Buffer.from(mobileShot.data, "base64"));
      console.log(`SCREENSHOTS_CAPTURED -> ${shotDir}`);
    }

    // 6. Closed peer policy blocks external peer load
    await cdp.eval(`
      (() => {
        document.querySelector(".peer-details").open = true;
        document.getElementById("peer-url-input").value = "https://peer.example/agents/transit";
        document.getElementById("peer-load-btn").click();
      })()
    `);
    await sleep(200);
    const peerStatus = await cdp.eval(`document.getElementById("peer-status").textContent`);
    assert.match(peerStatus, /blocked/i);

    assert.deepEqual(cdp.pageErrors, [], `Page errors: ${cdp.pageErrors.join("; ")}`);
    const unexpectedConsoleErrors = cdp.consoleErrors.filter((m) => !m.includes("404 (File not found)"));
    assert.deepEqual(unexpectedConsoleErrors, [], `Console errors: ${unexpectedConsoleErrors.join("; ")}`);
    console.log("BROWSER_E2E_ALL_PASSED (mock loopback router used; NOT a live LLM run)");
  } finally {
    if (cdp) cdp.close();
    if (mockRouter?.server) mockRouter.server.close();
    for (const p of procs) {
      try {
        p.kill();
      } catch {
        // ignore
      }
    }
    await sleep(400);
    try {
      fs.rmSync(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
    } catch (cleanupErr) {
      console.warn(`WARN: temp cleanup deferred (${cleanupErr.code || cleanupErr.message}): ${tmpDir}`);
    }
  }
}

run().catch((err) => {
  console.error(`BROWSER_E2E_FAILED: ${err.message}`);
  process.exit(1);
});
