/**
 * OpenAI-compatible browser LLM client for pluggable BYOK inference (MVP Profile 0.2 §4).
 *
 * Security guarantees:
 * - Router URL rejects userinfo, query strings, fragments, and non-loopback http:.
 * - Completions URL is built strictly from parsed origin + normalized pathname.
 * - Credentials come exclusively from CredentialStore for the exact matching router origin.
 * - Uses credentials: "omit" and redirect: "error" so keys cannot leak across origins.
 * - Redacts keys from HTTP error bodies and thrown errors.
 */

import { parseAndValidateRouterUrl, redactSecrets } from "./privacy.js";
import { isLoopbackHostname } from "./schema.js";

export function buildChatCompletionsUrl(routerBaseUrl) {
  const { origin, pathname } = parseAndValidateRouterUrl(routerBaseUrl);
  const completionsPath = pathname.endsWith("/chat/completions")
    ? pathname
    : `${pathname}/chat/completions`;
  const finalUrl = new URL(completionsPath, origin);
  if (
    finalUrl.origin !== origin ||
    finalUrl.username !== "" ||
    finalUrl.password !== "" ||
    finalUrl.search !== "" ||
    finalUrl.hash !== ""
  ) {
    throw new Error("Constructed chat completions URL failed origin/component safety check.");
  }
  return finalUrl.toString();
}

export class OpenAICompatibleClient {
  #credentialStore;
  #fetchImpl;
  #requireKey;

  constructor({ credentialStore, fetchImpl = globalThis.fetch, requireKey = true }) {
    this.#credentialStore = credentialStore;
    this.#fetchImpl =
      fetchImpl === globalThis.fetch
        ? (...args) => globalThis.fetch(...args)
        : fetchImpl;
    this.#requireKey = requireKey;
  }

  async complete({ messages, tools = [], signal = null, temperature = 0 }) {
    const config = this.#credentialStore.getRouterConfig();
    if (!config) {
      throw new Error("No LLM router configured. Configure a CORS-enabled OpenAI-compatible router and model in Settings, or use the separate No-Key Fixture Walkthrough.");
    }

    const endpoint = buildChatCompletionsUrl(config.routerUrl);
    const endpointUrl = new URL(endpoint);
    const endpointOrigin = endpointUrl.origin;
    const isLoopback = isLoopbackHostname(endpointUrl.hostname);

    if (this.#requireKey && !isLoopback && !config.hasKey) {
      throw new Error("API key is required for the selected external router. Enter a session-only key in Settings (kept in memory only).");
    }

    const authHeaders = this.#credentialStore.getAuthHeadersForOrigin(endpointOrigin);
    const body = {
      model: config.model,
      messages,
      temperature,
    };
    if (Array.isArray(tools) && tools.length > 0) {
      body.tools = tools;
      body.tool_choice = "auto";
    }

    let response;
    try {
      response = await this.#fetchImpl(endpoint, {
        method: "POST",
        credentials: "omit",
        redirect: "error",
        headers: {
          "Content-Type": "application/json",
          ...authHeaders,
        },
        body: JSON.stringify(body),
        signal,
      });
    } catch (err) {
      const safeMsg = redactSecrets(err?.message || "Network error", this.#credentialStore.getActiveSecrets());
      throw new Error(`LLM request to ${endpointOrigin} failed: ${safeMsg}`);
    }

    if (!response.ok) {
      let detail = "";
      try {
        const rawText = await response.text();
        detail = redactSecrets(rawText.slice(0, 400), this.#credentialStore.getActiveSecrets());
      } catch {
        detail = "";
      }
      throw new Error(`LLM router ${endpointOrigin} returned HTTP ${response.status}${detail ? `: ${detail}` : ""}`);
    }

    const json = await response.json();
    const choice = json?.choices?.[0];
    const message = choice?.message;
    if (!message) {
      throw new Error(`LLM router ${endpointOrigin} returned an unexpected payload without choices[0].message.`);
    }

    const rawCalls = Array.isArray(message.tool_calls) ? message.tool_calls : [];
    const toolCalls = rawCalls.map((tc, idx) => {
      let parsedArgs = {};
      const argStr = tc?.function?.arguments;
      if (typeof argStr === "string" && argStr.trim()) {
        try {
          parsedArgs = JSON.parse(argStr);
        } catch {
          parsedArgs = { __parse_error: true, raw: argStr.slice(0, 200) };
        }
      }
      return {
        id: String(tc?.id || `call_${idx + 1}`),
        name: String(tc?.function?.name || ""),
        arguments: parsedArgs,
        rawArguments: typeof argStr === "string" && argStr.trim() ? argStr : "{}",
      };
    });

    return {
      content: typeof message.content === "string" ? message.content : "",
      toolCalls,
      model: String(json?.model || config.model),
      routerOrigin: endpointOrigin,
    };
  }
}
