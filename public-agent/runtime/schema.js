/**
 * Strict JSON Schema subset validator plus MVP Profile 0.2 manifest and network validators.
 * Pure ES module with zero external dependencies. Fails closed on malformed inputs.
 */

const SUBSTITUTION_RE = /^\$\{\??[^}]+\}$/;
const LOCAL_PATH_RE = /^(file:\/\/|\/Users\/|\/home\/|[A-Za-z]:\\)/;
const ACTION_PREFIXES = ["website_", "action:", "site_action:", "site_action_"];
const SLY_DIRECTIONS = ["to_downstream", "to_upstream", "from_downstream"];
const MAX_WALK_DEPTH = 64;
const ALLOWED_SCHEMA_KEYWORDS = new Set([
  "type",
  "description",
  "required",
  "properties",
  "additionalProperties",
  "enum",
  "minimum",
  "maximum",
  "minLength",
  "maxLength",
  "pattern",
  "items",
]);

export function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function isNonEmptyString(value) {
  return typeof value === "string" && value.trim().length > 0;
}

export function isSafeOrigin(value) {
  if (typeof value !== "string") return false;
  try {
    const url = new URL(value);
    if (url.protocol !== "https:" && url.protocol !== "http:") return false;
    if (url.hostname.includes("*")) return false;
    return url.origin === value.replace(/\/$/, "");
  } catch {
    return false;
  }
}

export function isLoopbackHostname(hostname) {
  const host = String(hostname || "").toLowerCase();
  return host === "localhost" || host === "127.0.0.1" || host === "[::1]" || host === "::1";
}

export function hasActionPrefix(name) {
  return typeof name === "string" && ACTION_PREFIXES.some((p) => name.startsWith(p) && name.length > p.length);
}

/**
 * Validate a value against a strict JSON Schema subset.
 * Returns { valid: true } or { valid: false, errors: string[] }.
 */
export function validateJsonSchema(schema, value, path = "$") {
  const errors = [];
  if (!isPlainObject(schema)) {
    return { valid: false, errors: [`${path}: schema must be a plain object`] };
  }
  for (const key of Object.keys(schema)) {
    if (!ALLOWED_SCHEMA_KEYWORDS.has(key)) {
      errors.push(`${path}: unsupported schema keyword '${key}'`);
    }
  }

  if (schema.type !== undefined) {
    const ok =
      (schema.type === "object" && isPlainObject(value)) ||
      (schema.type === "array" && Array.isArray(value)) ||
      (schema.type === "string" && typeof value === "string") ||
      (schema.type === "boolean" && typeof value === "boolean") ||
      (schema.type === "null" && value === null) ||
      (schema.type === "number" && typeof value === "number" && Number.isFinite(value)) ||
      (schema.type === "integer" && typeof value === "number" && Number.isInteger(value));
    if (!ok) {
      errors.push(`${path}: expected ${schema.type}`);
      return { valid: false, errors };
    }
  }

  if (schema.enum !== undefined) {
    if (!Array.isArray(schema.enum) || !schema.enum.includes(value)) {
      errors.push(`${path}: value must be one of ${JSON.stringify(schema.enum)}`);
    }
  }

  if (typeof value === "string") {
    if (typeof schema.minLength === "number" && value.length < schema.minLength) {
      errors.push(`${path}: length must be >= ${schema.minLength}`);
    }
    if (typeof schema.maxLength === "number" && value.length > schema.maxLength) {
      errors.push(`${path}: length must be <= ${schema.maxLength}`);
    }
    if (typeof schema.pattern === "string") {
      try {
        if (!new RegExp(schema.pattern).test(value)) {
          errors.push(`${path}: does not match required pattern`);
        }
      } catch {
        errors.push(`${path}: invalid schema pattern`);
      }
    }
  }

  if (typeof value === "number") {
    if (typeof schema.minimum === "number" && value < schema.minimum) {
      errors.push(`${path}: must be >= ${schema.minimum}`);
    }
    if (typeof schema.maximum === "number" && value > schema.maximum) {
      errors.push(`${path}: must be <= ${schema.maximum}`);
    }
  }

  if (Array.isArray(value) && schema.items !== undefined) {
    for (let i = 0; i < value.length; i += 1) {
      const res = validateJsonSchema(schema.items, value[i], `${path}[${i}]`);
      if (!res.valid) errors.push(...res.errors);
    }
  }

  if (isPlainObject(value)) {
    const props = isPlainObject(schema.properties) ? schema.properties : {};
    if (Array.isArray(schema.required)) {
      for (const reqKey of schema.required) {
        if (!Object.prototype.hasOwnProperty.call(value, reqKey) || value[reqKey] === undefined) {
          errors.push(`${path}.${reqKey}: required field is missing`);
        }
      }
    }
    for (const key of Object.keys(value)) {
      if (Object.prototype.hasOwnProperty.call(props, key)) {
        const res = validateJsonSchema(props[key], value[key], `${path}.${key}`);
        if (!res.valid) errors.push(...res.errors);
      } else if (schema.additionalProperties === false) {
        errors.push(`${path}.${key}: unexpected additional property`);
      }
    }
  }

  return errors.length === 0 ? { valid: true, errors: [] } : { valid: false, errors };
}

function scanDataOnly(root) {
  const errors = [];
  const stack = [{ value: root, path: "$", depth: 1 }];
  while (stack.length > 0) {
    const { value, path, depth } = stack.pop();
    if (typeof value === "string") {
      if (SUBSTITUTION_RE.test(value.trim())) {
        errors.push(`${path}: unresolved substitution '${value}'`);
      } else if (LOCAL_PATH_RE.test(value)) {
        errors.push(`${path}: publisher-local file path '${value}' is not portable`);
      }
      continue;
    }
    if (!value || typeof value !== "object") continue;
    if (depth >= MAX_WALK_DEPTH) {
      errors.push(`${path}: nesting depth exceeds ${MAX_WALK_DEPTH}`);
      continue;
    }
    if (Array.isArray(value)) {
      for (let i = value.length - 1; i >= 0; i -= 1) {
        stack.push({ value: value[i], path: `${path}[${i}]`, depth: depth + 1 });
      }
    } else {
      const keys = Object.keys(value);
      for (let i = keys.length - 1; i >= 0; i -= 1) {
        const key = keys[i];
        stack.push({ value: value[key], path: `${path}.${key}`, depth: depth + 1 });
      }
    }
  }
  return errors;
}

/**
 * Validate a single sly_data allow rule per MVP Profile 0.2 (§2.1, §3.2, §5).
 * Rejects true, "*", strings, numbers, and malformed entries.
 */
export function validateSlyDataRule(rule, path) {
  const errors = [];
  if (rule === undefined || rule === null || rule === false) return errors;
  if (rule === true) {
    errors.push(`${path}: sly_data rule 'true' is forbidden; explicitly name allowed fields or use false`);
    return errors;
  }
  if (Array.isArray(rule)) {
    for (let i = 0; i < rule.length; i += 1) {
      const item = rule[i];
      if (item === null) continue;
      if (typeof item !== "string" || !item.trim()) {
        errors.push(`${path}[${i}]: field name must be a non-empty string`);
      } else if (item.trim() === "*") {
        errors.push(`${path}[${i}]: wildcard '*' is forbidden; explicitly name fields`);
      }
    }
    return errors;
  }
  if (isPlainObject(rule)) {
    for (const [k, v] of Object.entries(rule)) {
      if (!k.trim() || k.trim() === "*") {
        errors.push(`${path}.${k}: wildcard '*' or empty field key is forbidden`);
      }
      if (typeof v !== "boolean" && !(typeof v === "string" && v.trim() && v.trim() !== "*")) {
        errors.push(`${path}.${k}: mapped value must be boolean or non-empty field name`);
      }
    }
    return errors;
  }
  errors.push(`${path}: sly_data rule must be false, string[], or {field: boolean|string}`);
  return errors;
}

/**
 * Validate an agent-manifest.json object per MVP Profile 0.2 §3.3.
 */
export function validateManifest(manifest) {
  const errors = [];
  if (!isPlainObject(manifest)) {
    return { valid: false, errors: ["manifest must be a JSON object"] };
  }
  if (!Array.isArray(manifest.networks) || manifest.networks.length === 0) {
    errors.push("manifest.networks must be a non-empty array");
  } else if (manifest.networks.length > 20) {
    errors.push("manifest.networks exceeds maximum of 20 entries");
  } else {
    const names = new Set();
    for (let i = 0; i < manifest.networks.length; i += 1) {
      const entry = manifest.networks[i];
      if (!isPlainObject(entry)) {
        errors.push(`manifest.networks[${i}] must be an object`);
        continue;
      }
      for (const field of ["name", "front_man", "hocon"]) {
        if (!isNonEmptyString(entry[field])) {
          errors.push(`manifest.networks[${i}].${field} must be a non-empty string`);
        }
      }
      if (isNonEmptyString(entry.name)) {
        if (names.has(entry.name)) {
          errors.push(`manifest.networks[${i}].name '${entry.name}' is duplicated`);
        }
        names.add(entry.name);
      }
    }
  }

  if (manifest.allowed_peers !== undefined) {
    if (!Array.isArray(manifest.allowed_peers)) {
      errors.push("manifest.allowed_peers must be an array");
    } else {
      for (let i = 0; i < manifest.allowed_peers.length; i += 1) {
        if (!isSafeOrigin(manifest.allowed_peers[i])) {
          errors.push(`manifest.allowed_peers[${i}] must be a concrete http(s) origin without wildcards`);
        }
      }
    }
  }

  if (manifest.peer_policy !== undefined && !isPlainObject(manifest.peer_policy)) {
    errors.push("manifest.peer_policy must be an object");
  }

  if (manifest.llm_router !== undefined) {
    if (!isPlainObject(manifest.llm_router)) {
      errors.push("manifest.llm_router must be an object");
    } else if (manifest.llm_router.byok_router !== undefined) {
      const byok = String(manifest.llm_router.byok_router);
      const isRel = /^(\/(?!\/)|\.\.?\/)/.test(byok);
      if (!isRel) {
        try {
          const parsed = new URL(byok);
          if (parsed.protocol !== "https:" || isLoopbackHostname(parsed.hostname)) {
            errors.push("manifest.llm_router.byok_router must be a non-loopback https URL or relative path");
          }
        } catch {
          errors.push("manifest.llm_router.byok_router is not a valid URL");
        }
      }
    }
  }

  return errors.length === 0 ? { valid: true, errors: [] } : { valid: false, errors };
}

export function isToolSpec(entry) {
  return isPlainObject(entry) && (Boolean(entry.class) || Boolean(entry.toolbox));
}

function isValidMcpDescriptor(ref) {
  if (!isPlainObject(ref) || !isNonEmptyString(ref.url)) return false;
  const u = ref.url.trim();
  if (u.includes("${")) return false;
  if (/^(\/(?!\/)|\.\.?\/)/.test(u)) return true;
  try {
    const parsed = new URL(u);
    return parsed.protocol === "https:" || parsed.protocol === "http:";
  } catch {
    return false;
  }
}

function isValidPeerUrl(ref) {
  if (typeof ref !== "string") return false;
  const u = ref.trim();
  if (u.includes("${")) return false;
  if (/^\/[^/]+$/.test(u) && !/\.(json|hocon)$/i.test(u)) return true;
  try {
    const parsed = new URL(u);
    if (parsed.protocol !== "https:" && parsed.protocol !== "http:") return false;
    return !/\.(json|hocon)$/i.test(parsed.pathname) && !parsed.pathname.endsWith("/");
  } catch {
    return false;
  }
}

/**
 * Validate a resolved data-only agent network JSON object against MVP Profile 0.2.
 */
export function validateNetwork(network, manifestEntry, manifest = null, links = {}) {
  const errors = [];
  if (!isPlainObject(network)) {
    return { valid: false, errors: ["network must be a JSON object"], agents: new Map(), tools: new Map() };
  }

  errors.push(...scanDataOnly(network));

  if (!Array.isArray(network.tools) || network.tools.length === 0) {
    errors.push("network.tools must be a non-empty array");
    return { valid: false, errors, agents: new Map(), tools: new Map() };
  }

  const knownManifestActions = new Set();
  const agentToolsList = manifest?.actions?.agentTools;
  if (Array.isArray(agentToolsList)) {
    for (const item of agentToolsList) {
      if (isNonEmptyString(item)) {
        knownManifestActions.add(item);
        knownManifestActions.add(`website_${item}`);
      } else if (isPlainObject(item) && isNonEmptyString(item.name)) {
        knownManifestActions.add(item.name);
      }
    }
  }

  const entries = new Map();
  const agents = new Map();
  const toolboxes = new Map();

  for (let i = 0; i < network.tools.length; i += 1) {
    const entry = network.tools[i];
    if (!isPlainObject(entry) || !isNonEmptyString(entry.name)) {
      errors.push(`network.tools[${i}] must be an object with a non-empty name`);
      continue;
    }
    if (entries.has(entry.name)) {
      errors.push(`duplicate agent/tool name '${entry.name}'`);
      continue;
    }
    if (entry.tools !== undefined && !Array.isArray(entry.tools)) {
      errors.push(`${entry.name}.tools must be an array`);
    }
    if (entry.class) {
      errors.push(`${entry.name}: coded tool 'class' is unsupported in portable data-only runtime`);
    }
    entries.set(entry.name, entry);
    if (isToolSpec(entry)) {
      toolboxes.set(entry.name, entry);
    } else {
      agents.set(entry.name, entry);
      if (!isNonEmptyString(entry?.function?.description) && !isNonEmptyString(entry?.description)) {
        errors.push(`agent '${entry.name}' is missing function.description`);
      }
    }
  }

  if (agents.size === 0) {
    errors.push("network must define at least one LLM agent (not only tools)");
  }

  const frontMan = manifestEntry?.front_man;
  if (!isNonEmptyString(frontMan)) {
    errors.push("manifest entry front_man is missing");
  } else if (!agents.has(frontMan)) {
    errors.push(`front_man '${frontMan}' is not an agent in the network`);
  }

  let anyInstructions = false;
  for (const agent of agents.values()) {
    if (isNonEmptyString(agent.instructions)) anyInstructions = true;

    const allow = agent.allow;
    if (allow !== undefined) {
      if (!isPlainObject(allow)) {
        errors.push(`agent '${agent.name}'.allow must be an object`);
      } else {
        if (allow.sly_data !== undefined) {
          errors.push(...validateSlyDataRule(allow.sly_data, `${agent.name}.allow.sly_data`));
        }
        for (const dir of SLY_DIRECTIONS) {
          if (allow[dir] !== undefined) {
            if (!isPlainObject(allow[dir])) {
              errors.push(`${agent.name}.allow.${dir} must be an object`);
            } else if (allow[dir].sly_data !== undefined) {
              errors.push(...validateSlyDataRule(allow[dir].sly_data, `${agent.name}.allow.${dir}.sly_data`));
            }
          }
        }
      }
    }

    for (const ref of agent.tools || []) {
      if (typeof ref === "string") {
        if (ref.includes("${")) {
          errors.push(`agent '${agent.name}' tool '${ref}' holds an unresolved substitution`);
          continue;
        }
        const resolved =
          agents.has(ref) ||
          toolboxes.has(ref) ||
          hasActionPrefix(ref) ||
          knownManifestActions.has(ref) ||
          Object.prototype.hasOwnProperty.call(links || {}, ref) ||
          Object.prototype.hasOwnProperty.call(network.links || {}, ref) ||
          Object.prototype.hasOwnProperty.call(network.link_slots || {}, ref) ||
          isValidPeerUrl(ref);
        if (!resolved) {
          errors.push(`agent '${agent.name}' references missing tool '${ref}'`);
        }
      } else if (isPlainObject(ref)) {
        if (!isValidMcpDescriptor(ref)) {
          errors.push(`agent '${agent.name}' has invalid MCP descriptor without valid url`);
        }
      } else {
        errors.push(`agent '${agent.name}' contains invalid tool reference`);
      }
    }
  }

  if (!anyInstructions) {
    errors.push("at least one agent must define non-empty instructions");
  }

  return {
    valid: errors.length === 0,
    errors,
    agents,
    tools: toolboxes,
  };
}
