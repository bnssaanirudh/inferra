/**
 * Privacy boundaries, deny-by-default sly_data filtering, secret redaction,
 * strict router URL validation, and session-only in-memory credential storage
 * (MVP Profile 0.2 §2.1, §4, §5).
 */

import { isLoopbackHostname, isPlainObject } from "./schema.js";

const SECRET_PATTERNS = [
  /\bBearer\s+[A-Za-z0-9._~+/-]{8,}/gi,
  /\bsk-[A-Za-z0-9_-]{12,}/g,
  /\botk_[A-Za-z0-9_-]{12,}/g,
  /\bAIza[A-Za-z0-9_-]{20,}/g,
  /\bgsk_[A-Za-z0-9_-]{12,}/g,
  /\bhf_[A-Za-z0-9_-]{12,}/g,
];

/**
 * Parse and strictly validate an LLM router base URL.
 * Rejects:
 * - non-http(s) schemes
 * - plain http: outside loopback hosts (localhost, 127.0.0.1, [::1])
 * - embedded userinfo (username or password)
 * - ANY query string (even an empty trailing '?')
 * - ANY fragment (even an empty trailing '#')
 * - whitespace or ASCII control characters
 *
 * Returns a normalized `{ origin, pathname, baseUrl }` constructed strictly from parsed components.
 */
export function parseAndValidateRouterUrl(routerUrl) {
  const rawUrl = typeof routerUrl === "string" ? routerUrl.trim() : "";
  if (!rawUrl) {
    throw new Error("Router URL is required.");
  }
  if (/[\s\x00-\x1f\x7f]/.test(rawUrl)) {
    throw new Error("Router URL must not contain whitespace or control characters.");
  }
  if (rawUrl.includes("?")) {
    throw new Error("Router URL must not include a query string ('?').");
  }
  if (rawUrl.includes("#")) {
    throw new Error("Router URL must not include a fragment ('#').");
  }

  let parsed;
  try {
    parsed = new URL(rawUrl);
  } catch {
    throw new Error("Router URL is not a valid absolute URL.");
  }

  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new Error("Router URL must use https: (or http: on loopback for local development).");
  }
  if (parsed.protocol === "http:" && !isLoopbackHostname(parsed.hostname)) {
    throw new Error("Router URL must use https: outside loopback development hosts.");
  }
  if (parsed.username !== "" || parsed.password !== "") {
    throw new Error("Router URL must not contain embedded userinfo credentials.");
  }
  if (parsed.search !== "") {
    throw new Error("Router URL must not include a query string ('?').");
  }
  if (parsed.hash !== "") {
    throw new Error("Router URL must not include a fragment ('#').");
  }

  const normalizedPath = parsed.pathname.replace(/\/+$/, "");
  const baseUrl = `${parsed.origin}${normalizedPath}`;
  return {
    origin: parsed.origin,
    pathname: normalizedPath,
    baseUrl,
  };
}

/**
 * Filter private context (sly_data) strictly deny-by-default.
 * - false / null / undefined / true / "*" / unknown form => returns {}
 * - string[] => keeps only explicitly named keys (ignoring "*")
 * - { [field]: true | false | newName } => keeps or renames explicitly named keys (ignoring "*")
 */
export function filterSlyData(slyData, rule) {
  if (!isPlainObject(slyData)) return {};
  if (rule === undefined || rule === null || rule === false || rule === true) {
    return {};
  }

  const out = {};
  if (Array.isArray(rule)) {
    for (const item of rule) {
      if (typeof item !== "string") continue;
      const key = item.trim();
      if (!key || key === "*") continue;
      if (Object.prototype.hasOwnProperty.call(slyData, key) && slyData[key] !== undefined) {
        out[key] = structuredClone(slyData[key]);
      }
    }
    return out;
  }

  if (isPlainObject(rule)) {
    for (const [rawKey, target] of Object.entries(rule)) {
      const key = rawKey.trim();
      if (!key || key === "*") continue;
      if (!Object.prototype.hasOwnProperty.call(slyData, key) || slyData[key] === undefined) {
        continue;
      }
      if (target === true) {
        out[key] = structuredClone(slyData[key]);
      } else if (typeof target === "string" && target.trim() && target.trim() !== "*") {
        out[target.trim()] = structuredClone(slyData[key]);
      }
    }
    return out;
  }

  return {};
}

/**
 * Redact explicit active credentials and recognizable API-key patterns from strings
 * or nested JSON-compatible structures before logging, tracing, or displaying.
 */
export function redactSecrets(value, activeSecrets = []) {
  const secrets = activeSecrets.filter((s) => typeof s === "string" && s.length >= 6);

  function scrubString(text) {
    let out = text;
    for (const secret of secrets) {
      if (out.includes(secret)) {
        out = out.split(secret).join("[REDACTED]");
      }
    }
    for (const re of SECRET_PATTERNS) {
      out = out.replace(re, (match) => (match.startsWith("Bearer ") ? "Bearer [REDACTED]" : "[REDACTED]"));
    }
    return out;
  }

  const seen = new WeakSet();
  function walk(node) {
    if (typeof node === "string") return scrubString(node);
    if (node === null || typeof node !== "object") return node;
    if (seen.has(node)) return "[Circular]";
    seen.add(node);
    if (Array.isArray(node)) return node.map(walk);
    const copy = {};
    for (const [k, v] of Object.entries(node)) {
      if (/^(api[_-]?key|authorization|secret|token|credential)$/i.test(k) && typeof v === "string") {
        copy[k] = "[REDACTED]";
      } else {
        copy[k] = walk(v);
      }
    }
    return copy;
  }

  return walk(value);
}

/**
 * Session-only, strictly in-memory credential holder.
 * Never persists to localStorage, sessionStorage, IndexedDB, cookies, or URLs.
 * Discloses the credential ONLY to the exact configured router origin.
 */
export class CredentialStore {
  #routerUrl = "";
  #routerOrigin = "";
  #model = "";
  #apiKey = "";

  configure({ routerUrl, model, apiKey }) {
    const validated = parseAndValidateRouterUrl(routerUrl);
    const trimmedModel = typeof model === "string" ? model.trim() : "";
    if (!trimmedModel) {
      throw new Error("Model name is required.");
    }
    const trimmedKey = typeof apiKey === "string" ? apiKey.trim() : "";
    if (/[\s\x00-\x1f\x7f]/.test(trimmedKey)) {
      throw new Error("API key must not contain whitespace or control characters.");
    }

    this.#routerUrl = validated.baseUrl;
    this.#routerOrigin = validated.origin;
    this.#model = trimmedModel;
    this.#apiKey = trimmedKey;
  }

  clear() {
    this.#routerUrl = "";
    this.#routerOrigin = "";
    this.#model = "";
    this.#apiKey = "";
  }

  hasRouter() {
    return Boolean(this.#routerUrl && this.#model);
  }

  hasKey() {
    return Boolean(this.#apiKey);
  }

  getRouterConfig() {
    if (!this.hasRouter()) return null;
    return {
      routerUrl: this.#routerUrl,
      routerOrigin: this.#routerOrigin,
      model: this.#model,
      hasKey: this.hasKey(),
    };
  }

  /**
   * Returns Authorization header ONLY when targetOrigin strictly matches
   * the configured router origin. Never returns credentials to peers or other origins.
   */
  getAuthHeadersForOrigin(targetOrigin) {
    if (!this.#apiKey || !this.#routerOrigin) return {};
    if (targetOrigin !== this.#routerOrigin) return {};
    return { Authorization: `Bearer ${this.#apiKey}` };
  }

  getActiveSecrets() {
    return this.#apiKey ? [this.#apiKey] : [];
  }

  getPublicSummary() {
    if (!this.hasRouter()) {
      return { configured: false, mode: "unconfigured", storage: "memory_only" };
    }
    const suffix = this.#apiKey.length >= 4 ? `...${this.#apiKey.slice(-4)}` : this.#apiKey ? "[set]" : "none";
    return {
      configured: true,
      routerOrigin: this.#routerOrigin,
      model: this.#model,
      keySuffix: suffix,
      storage: "memory_only",
    };
  }

  toJSON() {
    return this.getPublicSummary();
  }
}
