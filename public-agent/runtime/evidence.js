/**
 * Verifies INFERRA's generated synthetic replay artifact (verified-replay.json)
 * produced by tools/hackathon_export.py after native CLI replay and SQL oracle checks.
 *
 * TRUST BOUNDARY (important):
 * - Fixture SHA-256 values, `oracle_comparisons`, and `generation` stored inside the
 *   JSON artifact are self-asserted.
 * - Canonical `result_hash` and `provenance_hash` detect accidental corruption or
 *   naive single-field edits, NOT an attacker who modifies data and recomputes the
 *   internal hashes.
 * - Only matching the raw artifact bytes against an independently trusted, full
 *   64-hex SHA-256 digest (`trustedArtifactSha256`) establishes artifact integrity
 *   and CI origin binding (`status: "digest_verified"`, `origin_verified: true`).
 * - Without a matching independently trusted digest, a structurally valid artifact
 *   is classified strictly as `"structural_only_origin_unverified"`
 *   (`origin_verified: false`).
 * - If Web Crypto (`globalThis.crypto.subtle`) is unavailable, verification FAILS
 *   CLOSED (`status: "invalid"`, `artifact: null`).
 */

import { isPlainObject } from "./schema.js";

export const EXPECTED_SCHEMA_VERSION = 1;
export const EXPECTED_DATA_SCOPE = "synthetic_fixture_only";
export const EXPECTED_GENERATION = "native_cli_replay_and_independent_sql_oracle";
export const EXPECTED_QUERY_ID = "eligible-suppliers";
export const EXPECTED_ORACLE_COMPARISONS = 30;
export const EXPECTED_WATERMARKS = [4, 5, 6, 7, 8, 9, 10];
export const MAX_ARTIFACT_BYTES = 2 * 1024 * 1024; // 2 MiB

/**
 * Independently trusted SHA-256 digest of the extracted `verified-replay.json` bytes
 * from CI run 52522620080 (commit 366cc3a). Leave `null` until the full 64-hex
 * lowercase digest is pinned by the operator; never guess or truncate a digest.
 */
export const TRUSTED_ARTIFACT_SHA256 = null;

/**
 * Reference archive metadata from GitHub Actions run 52522620080 (informational only;
 * this is the ZIP archive digest, NOT the extracted verified-replay.json digest).
 */
export const CI_ARCHIVE_REFERENCE = Object.freeze({
  commit: "366cc3a8072410e9edf7fe8f2fd1c8b0c6daccb3",
  run_id: 52522620080,
  artifact_name: "verified-synthetic-replay",
  archive_sha256: "b7c807f469e2787f43b28e8792608575f98573105c76be36568ec7666dda01ef",
  extracted_file_sha256_status: "full_64_hex_digest_pending",
});

/**
 * Reference LF SHA-256 hashes of the repository's fixture files at HEAD (366cc3a).
 * Comparing these against `artifact.fixture_sha256` checks self-consistency only;
 * it does NOT prove the artifact was generated from those files by CI.
 */
export const PINNED_FIXTURE_SHA256 = Object.freeze({
  "manual_mutations.jsonl": "290f7a687b1bc1e3c3c11860617be5a929ba4a253ec8f4e32ec4f24d6439f6b5",
  "manual_queries.json": "a0cbd7dc5976db440cfe7ccdd651e73ad2aa23665a11cf19b7e07609a4ed48bc",
  "manual_expected.json": "f47ee1c5f50d4c78391d89637989133de0d901f2ccc13bf2b2e66aeeac2c2600",
});

export const REQUIRED_ANSWER_FIELDS = Object.freeze([
  "query_id",
  "plan_hash",
  "as_of",
  "projection",
  "scope",
  "processing_watermark",
  "requested_watermark",
  "last_evaluated_watermark",
  "freshness",
  "confirmed_entities",
  "unresolved_entities",
  "confirmed_count",
  "unresolved_count",
  "evidence",
  "unresolved_reasons",
  "result_hash",
  "provenance_hash",
]);

export const TRUST_WARNING_UNVERIFIED_ORIGIN =
  "Structural consistency only; CI origin is NOT verified. Internal fixture_sha256, oracle_comparisons, result_hash, and provenance_hash can be recomputed after tampering. Pin the full 64-hex SHA-256 digest of the extracted verified-replay.json to verify origin.";

const SHA256_RE = /^[0-9a-f]{64}$/;
const ISO_DATE_RE = /^\d{4}-\d{2}-\d{2}$/;
const utf8Encoder = new TextEncoder();

function requireWebCrypto() {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle || typeof subtle.digest !== "function") {
    throw new Error("Web Crypto (crypto.subtle.digest) is unavailable; failing closed because SHA-256 verification cannot run.");
  }
  return subtle;
}

export async function sha256HexBytes(bytes) {
  const subtle = requireWebCrypto();
  const digest = await subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

export async function sha256Hex(text) {
  return sha256HexBytes(utf8Encoder.encode(text));
}

export function isUsableEvidenceState(state) {
  return Boolean(
    state &&
      state.artifact &&
      (state.status === "digest_verified" || state.status === "structural_only_origin_unverified"),
  );
}

/**
 * Compute canonical result_hash identically to crates/core/src/query.rs and tools/oracle.py.
 */
export async function computeResultHash(answer) {
  if (answer.projection === "entities") {
    const confirmed = [...answer.confirmed_entities].sort();
    const unresolved = [...answer.unresolved_entities].sort();
    return sha256Hex(
      JSON.stringify({
        projection: "entities",
        confirmed_entities: confirmed,
        unresolved_entities: unresolved,
      }),
    );
  }
  return sha256Hex(
    JSON.stringify({
      projection: "count",
      confirmed_count: answer.confirmed_count,
      unresolved_count: answer.unresolved_count,
    }),
  );
}

/**
 * Compute canonical provenance_hash identically to crates/core/src/query.rs and tools/oracle.py.
 */
export async function computeProvenanceHash(answer) {
  const evMap = new Map();
  for (const e of answer.evidence) {
    const key = `${e.entity_id}\0${e.field}\0${e.document_id}\0${e.version}\0${e.span.start}\0${e.span.end}`;
    evMap.set(key, {
      entity_id: e.entity_id,
      field: e.field,
      document_id: e.document_id,
      version: e.version,
      span: { start: e.span.start, end: e.span.end },
    });
  }
  const evidence = Array.from(evMap.keys())
    .sort()
    .map((k) => evMap.get(k));

  const urMap = new Map();
  for (const u of answer.unresolved_reasons) {
    const key = `${u.entity_id}\0${u.field}\0${u.reason}`;
    urMap.set(key, {
      entity_id: u.entity_id,
      field: u.field,
      reason: u.reason,
    });
  }
  const unresolved_reasons = Array.from(urMap.keys())
    .sort()
    .map((k) => urMap.get(k));

  return sha256Hex(JSON.stringify({ evidence, unresolved_reasons }));
}

function sameStringArray(a, b) {
  return Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((v, i) => v === b[i]);
}

function sameJson(a, b) {
  return JSON.stringify(a) === JSON.stringify(b);
}

/**
 * Validate a raw JSON string, Uint8Array, ArrayBuffer, or parsed object against the
 * replay schema, self-asserted fixture hashes, canonical internal hashes, span bounds,
 * W4/W5 invariants, and (when provided) an independently trusted raw artifact SHA-256 digest.
 *
 * Returns:
 * - { status: "absent", verification_level: "absent", origin_verified: false, artifact: null, errors }
 * - { status: "invalid", verification_level: "rejected", origin_verified: false, artifact: null, errors }
 * - { status: "digest_verified", verification_level: "digest_verified", origin_verified: true, artifact, summary, errors: [] }
 * - { status: "structural_only_origin_unverified", verification_level: "structural_only_origin_unverified", origin_verified: false, artifact, summary, errors: [], warnings: [...] }
 */
export async function verifyReplayArtifact(
  input,
  {
    expectedFixtureHashes = PINNED_FIXTURE_SHA256,
    trustedArtifactSha256 = TRUSTED_ARTIFACT_SHA256,
  } = {},
) {
  if (input === null || input === undefined) {
    return {
      status: "absent",
      verification_level: "absent",
      origin_verified: false,
      artifact: null,
      errors: [
        "Evidence artifact is absent. Place the CI-generated verified-replay.json at ./data/verified-replay.json or load it locally.",
      ],
    };
  }

  // Fail closed if Web Crypto is unavailable — never skip hash checks and accept.
  try {
    requireWebCrypto();
  } catch (err) {
    return {
      status: "invalid",
      verification_level: "crypto_unavailable",
      origin_verified: false,
      artifact: null,
      errors: [err.message],
    };
  }

  const normalizedTrusted =
    trustedArtifactSha256 === null || trustedArtifactSha256 === undefined
      ? null
      : String(trustedArtifactSha256).trim().toLowerCase();
  if (normalizedTrusted !== null && !SHA256_RE.test(normalizedTrusted)) {
    return {
      status: "invalid",
      verification_level: "invalid_trusted_digest",
      origin_verified: false,
      artifact: null,
      errors: ["Configured trustedArtifactSha256 is not a valid full 64-hex SHA-256 digest."],
    };
  }

  let rawBytes = null;
  let data = input;
  if (typeof input === "string") {
    rawBytes = utf8Encoder.encode(input);
    if (rawBytes.byteLength > MAX_ARTIFACT_BYTES) {
      return {
        status: "invalid",
        verification_level: "rejected",
        origin_verified: false,
        artifact: null,
        errors: [`Artifact exceeds maximum allowed size (${MAX_ARTIFACT_BYTES} bytes).`],
      };
    }
    try {
      data = JSON.parse(input);
    } catch (err) {
      return {
        status: "invalid",
        verification_level: "rejected",
        origin_verified: false,
        artifact: null,
        errors: [`Artifact is not valid JSON: ${err.message}`],
      };
    }
  } else if (input instanceof Uint8Array || input instanceof ArrayBuffer) {
    rawBytes = input instanceof Uint8Array ? input : new Uint8Array(input);
    if (rawBytes.byteLength > MAX_ARTIFACT_BYTES) {
      return {
        status: "invalid",
        verification_level: "rejected",
        origin_verified: false,
        artifact: null,
        errors: [`Artifact exceeds maximum allowed size (${MAX_ARTIFACT_BYTES} bytes).`],
      };
    }
    try {
      data = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(rawBytes));
    } catch (err) {
      return {
        status: "invalid",
        verification_level: "rejected",
        origin_verified: false,
        artifact: null,
        errors: [`Artifact bytes are not valid UTF-8 JSON: ${err.message}`],
      };
    }
  } else if (normalizedTrusted !== null) {
    return {
      status: "invalid",
      verification_level: "rejected",
      origin_verified: false,
      artifact: null,
      errors: ["Raw artifact text or bytes are required to verify against trustedArtifactSha256."],
    };
  }

  let artifactSha256 = null;
  let originVerified = false;
  if (rawBytes !== null) {
    artifactSha256 = await sha256HexBytes(rawBytes);
    if (normalizedTrusted !== null) {
      if (artifactSha256 !== normalizedTrusted) {
        return {
          status: "invalid",
          verification_level: "digest_mismatch",
          origin_verified: false,
          artifact: null,
          artifact_sha256: artifactSha256,
          errors: [
            `Raw artifact SHA-256 mismatch: expected trusted ${normalizedTrusted}, got ${artifactSha256}.`,
          ],
        };
      }
      originVerified = true;
    }
  }

  const errors = [];
  if (!isPlainObject(data)) {
    return {
      status: "invalid",
      verification_level: "rejected",
      origin_verified: false,
      artifact: null,
      errors: ["Artifact root must be a JSON object."],
    };
  }

  if (data.schema_version !== EXPECTED_SCHEMA_VERSION) {
    errors.push(`schema_version must be ${EXPECTED_SCHEMA_VERSION} (got ${JSON.stringify(data.schema_version)}).`);
  }
  if (data.data_scope !== EXPECTED_DATA_SCOPE) {
    errors.push(`data_scope must be '${EXPECTED_DATA_SCOPE}' (got ${JSON.stringify(data.data_scope)}).`);
  }
  if (data.generation !== EXPECTED_GENERATION) {
    errors.push(`generation must be '${EXPECTED_GENERATION}' (got ${JSON.stringify(data.generation)}).`);
  }
  if (data.oracle_comparisons !== EXPECTED_ORACLE_COMPARISONS) {
    errors.push(`oracle_comparisons must be ${EXPECTED_ORACLE_COMPARISONS} (got ${JSON.stringify(data.oracle_comparisons)}).`);
  }

  // Self-asserted fixture SHA-256 consistency check (NOT proof of CI origin)
  if (!isPlainObject(data.fixture_sha256)) {
    errors.push("fixture_sha256 must be an object mapping fixture filenames to SHA-256 hex digests.");
  } else {
    for (const [name, expectedHash] of Object.entries(expectedFixtureHashes)) {
      const actual = data.fixture_sha256[name];
      if (typeof actual !== "string" || !SHA256_RE.test(actual)) {
        errors.push(`fixture_sha256['${name}'] is missing or not a lowercase SHA-256 hex digest.`);
      } else if (actual !== expectedHash) {
        errors.push(`fixture_sha256['${name}'] mismatch against reference LF hash: expected ${expectedHash}, got ${actual}.`);
      }
    }
  }

  if (!isPlainObject(data.query) || data.query.query_id !== EXPECTED_QUERY_ID) {
    errors.push(`query.query_id must be '${EXPECTED_QUERY_ID}'.`);
  } else if (!ISO_DATE_RE.test(String(data.query.as_of || ""))) {
    errors.push("query.as_of must be an ISO YYYY-MM-DD date.");
  }

  const docIndex = new Map();
  if (!Array.isArray(data.documents) || data.documents.length !== 10) {
    errors.push("documents must contain the 10 fixture mutation records.");
  } else {
    for (let i = 0; i < data.documents.length; i += 1) {
      const doc = data.documents[i];
      if (
        !isPlainObject(doc) ||
        typeof doc.document_id !== "string" ||
        !Number.isInteger(doc.version) ||
        typeof doc.content !== "string" ||
        typeof doc.tombstone !== "boolean"
      ) {
        errors.push(`documents[${i}] is malformed.`);
        continue;
      }
      docIndex.set(`${doc.document_id}@${doc.version}`, doc);
    }
  }

  const byWatermark = new Map();
  if (!Array.isArray(data.snapshots)) {
    errors.push("snapshots must be an array.");
  } else {
    const seenWms = data.snapshots.map((s) => (isPlainObject(s) ? s.watermark : null));
    if (!sameJson(seenWms, EXPECTED_WATERMARKS)) {
      errors.push(`snapshots watermarks must be ${JSON.stringify(EXPECTED_WATERMARKS)} (got ${JSON.stringify(seenWms)}).`);
    }

    for (const snap of data.snapshots) {
      if (!isPlainObject(snap) || !Number.isInteger(snap.watermark) || typeof snap.note !== "string" || !isPlainObject(snap.answer)) {
        errors.push("Each snapshot must have integer watermark, string note, and object answer.");
        continue;
      }
      const wm = snap.watermark;
      const ans = snap.answer;
      for (const field of REQUIRED_ANSWER_FIELDS) {
        if (!Object.prototype.hasOwnProperty.call(ans, field)) {
          errors.push(`Snapshot W${wm} answer missing required field '${field}'.`);
        }
      }
      if (ans.query_id !== EXPECTED_QUERY_ID) {
        errors.push(`Snapshot W${wm} answer.query_id must be '${EXPECTED_QUERY_ID}'.`);
      }
      if (ans.projection !== "entities") {
        errors.push(`Snapshot W${wm} answer.projection must be 'entities'.`);
      }
      if (!SHA256_RE.test(String(ans.plan_hash || ""))) {
        errors.push(`Snapshot W${wm} answer.plan_hash is invalid.`);
      }
      if (!SHA256_RE.test(String(ans.result_hash || ""))) {
        errors.push(`Snapshot W${wm} answer.result_hash is invalid.`);
      }
      if (!SHA256_RE.test(String(ans.provenance_hash || ""))) {
        errors.push(`Snapshot W${wm} answer.provenance_hash is invalid.`);
      }
      if (!Array.isArray(ans.confirmed_entities) || !Array.isArray(ans.unresolved_entities)) {
        errors.push(`Snapshot W${wm} confirmed/unresolved entities must be arrays.`);
        continue;
      }
      if (ans.confirmed_count !== ans.confirmed_entities.length) {
        errors.push(`Snapshot W${wm} confirmed_count does not match confirmed_entities length.`);
      }
      if (ans.unresolved_count !== ans.unresolved_entities.length) {
        errors.push(`Snapshot W${wm} unresolved_count does not match unresolved_entities length.`);
      }
      if (!Array.isArray(ans.evidence) || !Array.isArray(ans.unresolved_reasons)) {
        errors.push(`Snapshot W${wm} evidence and unresolved_reasons must be arrays.`);
        continue;
      }

      let evidenceOk = true;
      for (const ev of ans.evidence) {
        if (
          !isPlainObject(ev) ||
          typeof ev.entity_id !== "string" ||
          typeof ev.field !== "string" ||
          typeof ev.document_id !== "string" ||
          !Number.isInteger(ev.version) ||
          !isPlainObject(ev.span) ||
          !Number.isInteger(ev.span.start) ||
          !Number.isInteger(ev.span.end)
        ) {
          errors.push(`Snapshot W${wm} contains malformed evidence entry.`);
          evidenceOk = false;
          continue;
        }
        const doc = docIndex.get(`${ev.document_id}@${ev.version}`);
        if (!doc) {
          errors.push(`Snapshot W${wm} references unknown document ${ev.document_id}@v${ev.version}.`);
          evidenceOk = false;
          continue;
        }
        const byteLen = utf8Encoder.encode(doc.content).byteLength;
        if (ev.span.start < 0 || ev.span.end < ev.span.start || ev.span.end > byteLen) {
          errors.push(`Snapshot W${wm} span [${ev.span.start}, ${ev.span.end}] out of bounds for ${ev.document_id}@v${ev.version}.`);
          evidenceOk = false;
        }
      }

      for (const ur of ans.unresolved_reasons) {
        if (
          !isPlainObject(ur) ||
          typeof ur.entity_id !== "string" ||
          typeof ur.field !== "string" ||
          !["missing_fact", "explicit_unknown", "out_of_validity"].includes(ur.reason)
        ) {
          errors.push(`Snapshot W${wm} contains malformed unresolved_reason entry.`);
          evidenceOk = false;
        }
      }

      if (evidenceOk) {
        const expectedResultHash = await computeResultHash(ans);
        if (ans.result_hash !== expectedResultHash) {
          errors.push(`Snapshot W${wm} internal result_hash mismatch: expected ${expectedResultHash}, got ${ans.result_hash}.`);
        }
        const expectedProvHash = await computeProvenanceHash(ans);
        if (ans.provenance_hash !== expectedProvHash) {
          errors.push(`Snapshot W${wm} internal provenance_hash mismatch: expected ${expectedProvHash}, got ${ans.provenance_hash}.`);
        }
      }

      byWatermark.set(wm, snap);
    }
  }

  const w4 = byWatermark.get(4)?.answer;
  const w5 = byWatermark.get(5)?.answer;
  if (w4 && w5) {
    const beforeDocs = Array.from(new Set(w4.evidence.map((e) => e.document_id))).sort();
    const afterDocs = Array.from(new Set(w5.evidence.map((e) => e.document_id))).sort();
    const priorInAfter = w5.evidence.filter((e) => beforeDocs.includes(e.document_id));

    if (!sameStringArray(beforeDocs, ["doc-A", "doc-B"])) {
      errors.push(`W4 prior citation documents must be ['doc-A', 'doc-B'] (got ${JSON.stringify(beforeDocs)}).`);
    }
    if (!sameStringArray(w4.confirmed_entities, ["A", "B"])) {
      errors.push("W4 confirmed_entities must be ['A', 'B'].");
    }
    if (!sameStringArray(w5.confirmed_entities, ["A", "B", "C"])) {
      errors.push("W5 confirmed_entities must be ['A', 'B', 'C'].");
    }
    if (!sameStringArray(afterDocs, ["doc-A", "doc-B", "doc-C"])) {
      errors.push("W5 evidence documents must be ['doc-A', 'doc-B', 'doc-C'].");
    }
    if (!sameJson(w4.evidence, priorInAfter)) {
      errors.push("Prior citation evidence changed between W4 and W5.");
    }
  }

  if (!isPlainObject(data.unseen_insertion)) {
    errors.push("unseen_insertion object is missing.");
  } else {
    const ui = data.unseen_insertion;
    if (ui.before_watermark !== 4 || ui.after_watermark !== 5) {
      errors.push("unseen_insertion must compare before_watermark=4 and after_watermark=5.");
    }
    if (ui.prior_evidence_unchanged !== true) {
      errors.push("unseen_insertion.prior_evidence_unchanged must be true.");
    }
    if (!sameStringArray(ui.added, ["C"])) {
      errors.push("unseen_insertion.added must be ['C'].");
    }
  }

  if (errors.length > 0) {
    return {
      status: "invalid",
      verification_level: "rejected",
      origin_verified: false,
      artifact: null,
      artifact_sha256: artifactSha256,
      errors,
    };
  }

  const status = originVerified ? "digest_verified" : "structural_only_origin_unverified";
  const warnings = originVerified ? [] : [TRUST_WARNING_UNVERIFIED_ORIGIN];

  return {
    status,
    verification_level: status,
    origin_verified: originVerified,
    artifact: data,
    artifact_sha256: artifactSha256,
    trusted_artifact_sha256: normalizedTrusted,
    errors: [],
    warnings,
    checkedAt: new Date().toISOString(),
    summary: {
      schema_version: data.schema_version,
      data_scope: data.data_scope,
      generation: data.generation,
      self_asserted_oracle_comparisons: data.oracle_comparisons,
      watermarks: EXPECTED_WATERMARKS,
      self_asserted_fixture_sha256: { ...data.fixture_sha256 },
      artifact_sha256: artifactSha256,
      trusted_artifact_sha256: normalizedTrusted,
      origin_verified: originVerified,
      verification_level: status,
    },
  };
}

/**
 * Fetch and check the same-origin static replay artifact ONLY (no arbitrary URLs).
 */
export async function loadSameOriginReplayArtifact(
  fetchImpl = globalThis.fetch,
  options = {},
) {
  const fetchFn =
    fetchImpl === globalThis.fetch
      ? (...args) => globalThis.fetch(...args)
      : fetchImpl;
  try {
    const response = await fetchFn("./data/verified-replay.json", {
      method: "GET",
      credentials: "omit",
      cache: "no-store",
      redirect: "error",
    });
    if (response.status === 404) {
      return verifyReplayArtifact(null, options);
    }
    if (!response.ok) {
      return {
        status: "invalid",
        verification_level: "rejected",
        origin_verified: false,
        artifact: null,
        errors: [`Failed to fetch ./data/verified-replay.json (HTTP ${response.status}).`],
      };
    }
    const bytes = new Uint8Array(await response.arrayBuffer());
    return verifyReplayArtifact(bytes, options);
  } catch (err) {
    return {
      status: "absent",
      verification_level: "absent",
      origin_verified: false,
      artifact: null,
      errors: [`./data/verified-replay.json could not be loaded: ${err.message}`],
    };
  }
}

/**
 * Slice a UTF-8 byte span out of a fixture document content string safely.
 */
export function sliceUtf8Span(content, span) {
  if (typeof content !== "string" || !isPlainObject(span)) return "";
  const bytes = utf8Encoder.encode(content);
  if (span.start < 0 || span.end < span.start || span.end > bytes.byteLength) return "";
  return new TextDecoder("utf-8", { fatal: false }).decode(bytes.subarray(span.start, span.end));
}
