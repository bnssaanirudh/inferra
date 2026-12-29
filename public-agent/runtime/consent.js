/**
 * Per-origin consent gate and peer-policy enforcement (MVP Profile 0.2 §3.2, §5).
 * Default: deny-by-default. Any response other than exact "allow" or "always"
 * (including cancel, timeout, null, or thrown error) fails closed as "decline".
 */

import { isLoopbackHostname } from "./schema.js";

export class ConsentGate {
  #sessionAllowedOrigins = new Set();
  #onConsent;
  #manifest;
  #onTrace;

  constructor({ manifest, onConsent = null, onTrace = null }) {
    this.#manifest = manifest || {};
    this.#onConsent = typeof onConsent === "function" ? onConsent : null;
    this.#onTrace = typeof onTrace === "function" ? onTrace : null;
  }

  /**
   * Check whether the manifest's peer policy permits contacting targetOrigin.
   */
  isOriginAllowedByPolicy(targetUrl, { allowLoopback = false } = {}) {
    let parsed;
    try {
      parsed = new URL(targetUrl);
    } catch {
      return { allowed: false, reason: "Invalid URL." };
    }
    if (parsed.protocol !== "https:" && !(allowLoopback && parsed.protocol === "http:" && isLoopbackHostname(parsed.hostname))) {
      return { allowed: false, reason: `Protocol '${parsed.protocol}' is blocked; HTTPS is required.` };
    }

    const policy = this.#manifest.peer_policy || {};
    const deny = Array.isArray(policy.deny_origins) ? policy.deny_origins : [];
    if (deny.includes(parsed.origin)) {
      return { allowed: false, reason: `Origin ${parsed.origin} is explicitly denied by peer_policy.` };
    }

    const allowedPeers = Array.isArray(this.#manifest.allowed_peers) ? this.#manifest.allowed_peers : [];
    if (policy.mode === "open") {
      return { allowed: true, origin: parsed.origin };
    }
    if (allowedPeers.includes(parsed.origin)) {
      return { allowed: true, origin: parsed.origin };
    }
    return {
      allowed: false,
      reason: `Origin ${parsed.origin} is not permitted by closed peer_policy / allowed_peers.`,
    };
  }

  /**
   * Request explicit user consent before contacting an external origin.
   * Returns { allowed: boolean, decision: "allow"|"always"|"decline"|"denied_by_policy", origin, reason? }.
   */
  async requestConsent({ url, purpose, action = "fetch_peer", networkName = "", allowLoopback = false, signal = null, timeoutMs = 60000 }) {
    const policyCheck = this.isOriginAllowedByPolicy(url, { allowLoopback });
    if (!policyCheck.allowed) {
      this.#emit("consent.decision", { url, purpose, decision: "denied_by_policy", reason: policyCheck.reason });
      return { allowed: false, decision: "denied_by_policy", origin: null, reason: policyCheck.reason };
    }

    const origin = policyCheck.origin;
    if (this.#sessionAllowedOrigins.has(origin)) {
      this.#emit("consent.decision", { origin, purpose, decision: "session_remembered" });
      return { allowed: true, decision: "always", origin };
    }

    if (!this.#onConsent) {
      this.#emit("consent.decision", { origin, purpose, decision: "decline", reason: "No interactive consent handler configured." });
      return { allowed: false, decision: "decline", origin, reason: "Consent handler unavailable; denied by default." };
    }

    let timeoutHandle = null;
    let decision = "decline";
    try {
      const result = await Promise.race([
        Promise.resolve(this.#onConsent({ origin, url, purpose, action, networkName, signal })),
        new Promise((resolve) => {
          timeoutHandle = setTimeout(() => resolve("timeout"), timeoutMs);
        }),
      ]);
      if (result === "allow" || result === "always") {
        decision = result;
      } else {
        decision = "decline";
      }
    } catch {
      decision = "decline";
    } finally {
      if (timeoutHandle !== null) clearTimeout(timeoutHandle);
    }

    if (decision === "always") {
      this.#sessionAllowedOrigins.add(origin);
    }

    this.#emit("consent.decision", { origin, purpose, action, networkName, decision });
    return {
      allowed: decision === "allow" || decision === "always",
      decision,
      origin,
      reason: decision === "decline" ? `User declined or timed out consent for ${origin}.` : undefined,
    };
  }

  clearSessionApprovals() {
    this.#sessionAllowedOrigins.clear();
  }

  getSessionApprovedOrigins() {
    return Array.from(this.#sessionAllowedOrigins).sort();
  }

  #emit(type, payload) {
    if (this.#onTrace) {
      this.#onTrace({ type, timestamp: new Date().toISOString(), ...payload });
    }
  }
}
