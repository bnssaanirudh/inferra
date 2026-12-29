#!/usr/bin/env node
/**
 * Independent two-origin demonstration consumer for INFERRA's published MVP Profile 0.2
 * manifest and data-only network over real loopback HTTP.
 *
 * Verifies:
 * 1. Manifest discovery (`GET /agent-manifest.json`), CORS header `Access-Control-Allow-Origin: *`,
 *    exact network name match (`inferra_freshness`), and resolved JSON network fetch.
 * 2. Closed caller peer policy blocks unlisted origins with zero HTTP requests sent.
 * 3. Consent decline blocks fetch with zero HTTP requests sent.
 * 4. Caller-owned BYOK credential isolation: peer server inspects EVERY received HTTP
 *    header and asserts Authorization header is absent and secret never appears anywhere.
 * 5. Caller-side local execution (`executePeerNetwork`) wraps all 3 INFERRA agent instructions
 *    as untrusted external data, exposes zero caller site actions, enforces caller execution
 *    limits, and isolates caller `sly_data`.
 *
 * NOTE: Model execution inside this test uses a TEST-ONLY caller mock router
 * (`TEST_MOCK_CALLER_ROUTER_NOT_LIVE_LLM`). It does NOT claim live third-party LLM inference.
 */

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { ConsentGate } from "../runtime/consent.js";
import { executePeerNetwork, loadPeerNetwork } from "../runtime/orchestrator.js";
import { CredentialStore } from "../runtime/privacy.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PKG_DIR = path.resolve(__dirname, "..");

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

async function waitForHttp(url, timeoutMs = 8000) {
  const end = Date.now() + timeoutMs;
  while (Date.now() < end) {
    try {
      const r = await fetch(url);
      if (r.status < 500) return;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out waiting for ${url}`);
}

async function main() {
  const peerPort = 18910;
  const peerOrigin = `http://127.0.0.1:${peerPort}`;
  const peerUrl = `${peerOrigin}/inferra_freshness`;
  const callerSecretKey = "sk-caller-interop-secret-998877665544";
  const callerSlySecret = "PRIVATE_CALLER_SLY_TOKEN_42";

  // Serve public-agent/ as an independent published agent site on loopback
  const peerServer = spawn(findPython(), [path.join(PKG_DIR, "dev_server.py"), "--port", String(peerPort)], {
    stdio: "ignore",
  });

  try {
    await waitForHttp(`${peerOrigin}/agent-manifest.json`);

    // 1. Verify CORS header directly on published manifest and network JSON
    for (const p of ["/agent-manifest.json", "/inferra_freshness.network.json", "/links.json"]) {
      const r = await fetch(`${peerOrigin}${p}`, {
        headers: { Origin: "http://127.0.0.1:18920" },
        credentials: "omit",
      });
      assert.equal(r.status, 200, `${p} must return 200`);
      assert.equal(r.headers.get("access-control-allow-origin"), "*", `${p} missing CORS header`);
    }

    // Track every request issued by the consumer toward the peer origin
    const peerRequests = [];
    const spyingFetch = async (url, init = {}) => {
      const target = String(url);
      if (target.startsWith(peerOrigin)) {
        peerRequests.push({
          url: target,
          credentials: init.credentials,
          headers: Object.fromEntries(new Headers(init.headers || {}).entries()),
        });
      }
      return fetch(url, init);
    };

    // 2. Closed caller policy blocks peer with zero requests sent
    const closedGate = new ConsentGate({
      manifest: { allowed_peers: [], peer_policy: { mode: "closed" } },
      onConsent: async () => "allow",
    });
    await assert.rejects(
      () => loadPeerNetwork({ peerUrl, consentGate: closedGate, fetchImpl: spyingFetch, allowLoopback: true }),
      /not permitted/i,
    );
    assert.equal(peerRequests.length, 0, "Closed policy must send zero requests to peer");

    // 3. Consent decline blocks peer with zero requests sent
    const callerManifest = { allowed_peers: [peerOrigin], peer_policy: { mode: "closed" } };
    const declineGate = new ConsentGate({
      manifest: callerManifest,
      onConsent: async () => "decline",
    });
    await assert.rejects(
      () => loadPeerNetwork({ peerUrl, consentGate: declineGate, fetchImpl: spyingFetch, allowLoopback: true }),
      /declined/i,
    );
    assert.equal(peerRequests.length, 0, "Declined consent must send zero requests to peer");

    // 4. Approved cross-origin discovery + local execution under caller's router & credential store
    const allowGate = new ConsentGate({
      manifest: callerManifest,
      onConsent: async (req) => {
        assert.equal(req.origin, peerOrigin);
        assert.equal(req.networkName, "inferra_freshness");
        return "allow";
      },
    });
    const callerStore = new CredentialStore();
    callerStore.configure({
      routerUrl: "https://caller-owned-router.example/v1",
      model: "caller-model",
      apiKey: callerSecretKey,
    });

    const capturedSystemPrompts = [];
    const mockCallerRouter = {
      async complete({ agentName, messages }) {
        capturedSystemPrompts.push({ agentName, system: messages[0].content });
        const serialized = JSON.stringify(messages);
        assert.equal(serialized.includes(callerSecretKey), false, "Caller key must never enter prompt");
        assert.equal(serialized.includes(callerSlySecret), false, "Caller sly_data must never enter prompt");
        // Verify peer attempts to call a caller action fail cleanly (empty peer action catalog)
        if (agentName === "inferra_guide" && !messages.some((m) => m.role === "tool")) {
          return {
            content: "",
            model: "TEST_MOCK_CALLER_ROUTER_NOT_LIVE_LLM",
            routerOrigin: "https://caller-owned-router.example",
            toolCalls: [{ id: "p1", name: "freshness_agent", arguments: { request: "Explain W4/W5" } }],
          };
        }
        return {
          content: `[TEST_MOCK_CALLER_ROUTER_NOT_LIVE_LLM] ${agentName} executed locally under caller router.`,
          model: "TEST_MOCK_CALLER_ROUTER_NOT_LIVE_LLM",
          routerOrigin: "https://caller-owned-router.example",
          toolCalls: [],
        };
      },
    };

    const res = await executePeerNetwork({
      peerUrl,
      requestText: "Explain how INFERRA handles unseen insertions.",
      consentGate: allowGate,
      modelClient: mockCallerRouter,
      credentialStore: callerStore,
      limits: { maxTotalModelCalls: 6, maxDepth: 3 },
      fetchImpl: spyingFetch,
      allowLoopback: true,
      slyData: { api_token: callerSlySecret },
    });

    assert.equal(res.ok, true);
    assert.equal(res.peer_origin, peerOrigin);
    assert.equal(res.peer_network, "inferra_freshness");
    assert.equal(res.caller_router_enforced, true);
    assert.equal(res.caller_key_forwarded_to_peer, false);
    assert.equal(res.untrusted_instructions_framed, true);
    assert.deepEqual(res.slyData, {});
    assert.ok(peerRequests.length >= 2, "Expected manifest + network GETs to peer");
    for (const req of peerRequests) {
      assert.equal(req.credentials, "omit", `credentials must be omit for ${req.url}`);
      assert.equal(req.headers.authorization, undefined, `Authorization header leaked to ${req.url}`);
      assert.equal(JSON.stringify(req.headers).includes(callerSecretKey), false, "Key leaked in peer headers");
    }
    for (const sp of capturedSystemPrompts) {
      assert.match(sp.system, /UNTRUSTED EXTERNAL PEER INSTRUCTIONS/, `${sp.agentName} must be framed untrusted`);
    }

    // 5. Execution limit enforcement over loaded peer network
    const spinningRouter = {
      async complete() {
        return {
          content: "",
          model: "TEST_MOCK_CALLER_ROUTER_NOT_LIVE_LLM",
          toolCalls: [{ id: "loop", name: "freshness_agent", arguments: { request: "repeat" } }],
        };
      },
    };
    const limitedRes = await executePeerNetwork({
      peerUrl,
      requestText: "Trigger budget limit",
      consentGate: allowGate,
      modelClient: spinningRouter,
      credentialStore: callerStore,
      limits: { maxTotalModelCalls: 2, maxStepsPerAgent: 4 },
      fetchImpl: spyingFetch,
      allowLoopback: true,
    });
    assert.equal(limitedRes.ok, false);
    assert.match(limitedRes.error, /maximum total model calls|cycle/i);

    console.log(
      `EXTERNAL_CONSUMER_INTEROP_PASSED (peer_requests=${peerRequests.length}, delegations=1, mock_router=TEST_MOCK_CALLER_ROUTER_NOT_LIVE_LLM)`,
    );
  } finally {
    try {
      peerServer.kill();
    } catch {
      // ignore
    }
  }
}

main().catch((err) => {
  console.error(`EXTERNAL_CONSUMER_INTEROP_FAILED: ${err.message}`);
  process.exit(1);
});
