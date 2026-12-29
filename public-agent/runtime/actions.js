/**
 * Strictly read-only, schema-validated site actions over checked synthetic replay evidence.
 * No arbitrary file, URL, SQL, shell, mutation, or admin access is exposed.
 *
 * Every successful response carries explicit trust metadata (`verification_level`,
 * `origin_verified`, and `trust_warning` when unverified) so internal structural
 * consistency is never misrepresented as verified CI origin.
 */

import {
  EXPECTED_DATA_SCOPE,
  EXPECTED_WATERMARKS,
  isUsableEvidenceState,
  sliceUtf8Span,
  TRUST_WARNING_UNVERIFIED_ORIGIN,
} from "./evidence.js";
import { validateJsonSchema } from "./schema.js";

const VALID_ENTITIES = ["A", "B", "C", "D", "U"];
const WATERMARK_SCHEMA = {
  type: "integer",
  minimum: 4,
  maximum: 10,
  description: "Snapshot watermark to inspect (one of 4, 5, 6, 7, 8, 9, 10).",
};

function visibleDocumentsAtWatermark(artifact, watermark) {
  const docs = artifact.documents || [];
  const latest = new Map();
  for (let i = 0; i < Math.min(watermark, docs.length); i += 1) {
    const row = docs[i];
    latest.set(row.document_id, { ...row, accepted_watermark: i + 1 });
  }
  return Array.from(latest.values()).sort((a, b) => a.document_id.localeCompare(b.document_id));
}

function getSnapshotEntry(artifact, watermark) {
  return (artifact.snapshots || []).find((s) => s.watermark === watermark) || null;
}

function docVersionLookup(artifact) {
  const map = new Map();
  for (const row of artifact.documents || []) {
    map.set(`${row.document_id}@${row.version}`, row);
  }
  return map;
}

function evidenceKey(e) {
  return `${e.entity_id}|${e.field}|${e.document_id}|${e.version}|${e.span.start}:${e.span.end}`;
}

function trustEnvelope(state) {
  const originVerified = state.origin_verified === true && state.status === "digest_verified";
  return {
    verification_level: state.verification_level || state.status,
    origin_verified: originVerified,
    artifact_sha256: state.artifact_sha256 || null,
    ...(originVerified ? {} : { trust_warning: TRUST_WARNING_UNVERIFIED_ORIGIN }),
  };
}

/**
 * Build the registry of read-only site actions bound to an evidence state getter.
 * `getEvidenceState()` must return the output of `verifyReplayArtifact`.
 */
export function createSiteActions(getEvidenceState) {
  function requireUsableArtifact() {
    const state = getEvidenceState();
    if (!isUsableEvidenceState(state)) {
      return {
        ok: false,
        error: "EVIDENCE_UNAVAILABLE",
        status: state?.status || "absent",
        verification_level: state?.verification_level || state?.status || "absent",
        origin_verified: false,
        message: "Replay artifact is absent or failed validation. Refusing to fabricate results.",
        details: state?.errors || ["Evidence artifact not loaded."],
      };
    }
    return { ok: true, artifact: state.artifact, state };
  }

  const definitions = [
    {
      name: "website_get_evidence_status",
      actionName: "get_evidence_status",
      effect: "read",
      purpose: "Inspect whether the synthetic replay artifact is absent, invalid, structural_only_origin_unverified, or digest_verified against an independently trusted digest.",
      parameters: {
        type: "object",
        properties: {},
        additionalProperties: false,
      },
      async handler() {
        const state = getEvidenceState();
        if (!isUsableEvidenceState(state)) {
          return {
            ok: true,
            data_scope: EXPECTED_DATA_SCOPE,
            result: {
              usable: false,
              origin_verified: false,
              status: state?.status || "absent",
              verification_level: state?.verification_level || state?.status || "absent",
              errors: state?.errors || ["Evidence artifact not loaded."],
              available_watermarks: [],
            },
          };
        }
        const trust = trustEnvelope(state);
        return {
          ok: true,
          data_scope: EXPECTED_DATA_SCOPE,
          ...trust,
          result: {
            usable: true,
            status: state.status,
            ...trust,
            data_scope: state.artifact.data_scope,
            generation: state.artifact.generation,
            schema_version: state.artifact.schema_version,
            self_asserted_oracle_comparisons: state.artifact.oracle_comparisons,
            self_asserted_fixture_sha256: { ...state.artifact.fixture_sha256 },
            trusted_artifact_sha256: state.trusted_artifact_sha256 || null,
            query_id: state.artifact.query.query_id,
            as_of: state.artifact.query.as_of,
            available_watermarks: [...EXPECTED_WATERMARKS],
          },
        };
      },
    },
    {
      name: "website_list_snapshots",
      actionName: "list_snapshots",
      effect: "read",
      purpose: "List all synthetic replay snapshots (W4 through W10) with confirmed/unresolved counts, internal hashes, and origin verification status.",
      parameters: {
        type: "object",
        properties: {},
        additionalProperties: false,
      },
      async handler() {
        const checked = requireUsableArtifact();
        if (!checked.ok) return checked;
        const snapshots = checked.artifact.snapshots.map((snap) => ({
          watermark: snap.watermark,
          note: snap.note,
          confirmed_entities: [...snap.answer.confirmed_entities],
          unresolved_entities: [...snap.answer.unresolved_entities],
          confirmed_count: snap.answer.confirmed_count,
          unresolved_count: snap.answer.unresolved_count,
          freshness: snap.answer.freshness,
          result_hash: snap.answer.result_hash,
          provenance_hash: snap.answer.provenance_hash,
        }));
        return {
          ok: true,
          data_scope: EXPECTED_DATA_SCOPE,
          ...trustEnvelope(checked.state),
          result: {
            query_id: checked.artifact.query.query_id,
            as_of: checked.artifact.query.as_of,
            snapshots,
          },
        };
      },
    },
    {
      name: "website_get_snapshot",
      actionName: "get_snapshot",
      effect: "read",
      purpose: "Retrieve the answer, evidence references, unresolved reasons, and visible fixture documents at a specific watermark (4..10), along with origin verification status.",
      parameters: {
        type: "object",
        required: ["watermark"],
        properties: {
          watermark: WATERMARK_SCHEMA,
        },
        additionalProperties: false,
      },
      async handler(args) {
        const checked = requireUsableArtifact();
        if (!checked.ok) return checked;
        const snap = getSnapshotEntry(checked.artifact, args.watermark);
        if (!snap) {
          return {
            ok: false,
            error: "INVALID_WATERMARK",
            message: `Unknown watermark W${args.watermark}. Valid snapshots are ${EXPECTED_WATERMARKS.join(", ")}.`,
          };
        }
        const docs = docVersionLookup(checked.artifact);
        const enrichedEvidence = snap.answer.evidence.map((ev) => {
          const doc = docs.get(`${ev.document_id}@${ev.version}`);
          return {
            ...structuredClone(ev),
            matched_text: doc ? sliceUtf8Span(doc.content, ev.span) : "",
          };
        });
        return {
          ok: true,
          data_scope: EXPECTED_DATA_SCOPE,
          ...trustEnvelope(checked.state),
          result: {
            watermark: snap.watermark,
            note: snap.note,
            answer: {
              ...structuredClone(snap.answer),
              evidence: enrichedEvidence,
            },
            visible_documents: visibleDocumentsAtWatermark(checked.artifact, snap.watermark),
          },
        };
      },
    },
    {
      name: "website_compare_watermarks",
      actionName: "compare_watermarks",
      effect: "read",
      purpose: "Compare two snapshot watermarks (4..10) to inspect membership drift, prior citation changes, internal hash changes, and origin verification status.",
      parameters: {
        type: "object",
        required: ["from_watermark", "to_watermark"],
        properties: {
          from_watermark: WATERMARK_SCHEMA,
          to_watermark: WATERMARK_SCHEMA,
        },
        additionalProperties: false,
      },
      async handler(args) {
        const checked = requireUsableArtifact();
        if (!checked.ok) return checked;
        const fromSnap = getSnapshotEntry(checked.artifact, args.from_watermark);
        const toSnap = getSnapshotEntry(checked.artifact, args.to_watermark);
        if (!fromSnap || !toSnap) {
          return {
            ok: false,
            error: "INVALID_WATERMARK",
            message: `Both watermarks must be in [${EXPECTED_WATERMARKS.join(", ")}].`,
          };
        }
        const fromConfirmed = new Set(fromSnap.answer.confirmed_entities);
        const toConfirmed = new Set(toSnap.answer.confirmed_entities);
        const fromDocs = new Set(fromSnap.answer.evidence.map((e) => e.document_id));
        const priorEvidenceInTo = toSnap.answer.evidence.filter((e) => fromDocs.has(e.document_id));
        const priorUnchanged =
          JSON.stringify(fromSnap.answer.evidence) === JSON.stringify(priorEvidenceInTo);

        const fromEvMap = new Map(fromSnap.answer.evidence.map((e) => [evidenceKey(e), e]));
        const toEvMap = new Map(toSnap.answer.evidence.map((e) => [evidenceKey(e), e]));

        const addedEvidence = [];
        const removedEvidence = [];
        for (const [k, v] of toEvMap.entries()) {
          if (!fromEvMap.has(k)) addedEvidence.push(structuredClone(v));
        }
        for (const [k, v] of fromEvMap.entries()) {
          if (!toEvMap.has(k)) removedEvidence.push(structuredClone(v));
        }

        return {
          ok: true,
          data_scope: EXPECTED_DATA_SCOPE,
          ...trustEnvelope(checked.state),
          result: {
            from_watermark: args.from_watermark,
            to_watermark: args.to_watermark,
            from_note: fromSnap.note,
            to_note: toSnap.note,
            confirmed_before: [...fromSnap.answer.confirmed_entities],
            confirmed_after: [...toSnap.answer.confirmed_entities],
            added_confirmed: [...toConfirmed].filter((e) => !fromConfirmed.has(e)).sort(),
            removed_confirmed: [...fromConfirmed].filter((e) => !toConfirmed.has(e)).sort(),
            unresolved_before: [...fromSnap.answer.unresolved_entities],
            unresolved_after: [...toSnap.answer.unresolved_entities],
            previous_citation_documents: Array.from(fromDocs).sort(),
            prior_evidence_unchanged: priorUnchanged,
            result_hash_changed: fromSnap.answer.result_hash !== toSnap.answer.result_hash,
            provenance_hash_changed: fromSnap.answer.provenance_hash !== toSnap.answer.provenance_hash,
            added_evidence_count: addedEvidence.length,
            removed_evidence_count: removedEvidence.length,
            added_evidence: addedEvidence,
            removed_evidence: removedEvidence,
          },
        };
      },
    },
    {
      name: "website_get_entity_evidence",
      actionName: "get_entity_evidence",
      effect: "read",
      purpose: "Inspect document versions, UTF-8 byte spans, matched text slices, and unresolved reasons for one fixture entity (A, B, C, D, or U) at a watermark (4..10).",
      parameters: {
        type: "object",
        required: ["watermark", "entity_id"],
        properties: {
          watermark: WATERMARK_SCHEMA,
          entity_id: {
            type: "string",
            enum: VALID_ENTITIES,
            description: "Synthetic fixture entity ID (A, B, C, D, or U).",
          },
        },
        additionalProperties: false,
      },
      async handler(args) {
        const checked = requireUsableArtifact();
        if (!checked.ok) return checked;
        const snap = getSnapshotEntry(checked.artifact, args.watermark);
        if (!snap) {
          return {
            ok: false,
            error: "INVALID_WATERMARK",
            message: `Unknown watermark W${args.watermark}. Valid snapshots are ${EXPECTED_WATERMARKS.join(", ")}.`,
          };
        }
        const docs = docVersionLookup(checked.artifact);
        const visible = visibleDocumentsAtWatermark(checked.artifact, args.watermark).find(
          (d) => d.entity_id === args.entity_id,
        );
        const evidence = snap.answer.evidence
          .filter((e) => e.entity_id === args.entity_id)
          .map((ev) => {
            const doc = docs.get(`${ev.document_id}@${ev.version}`);
            return {
              ...structuredClone(ev),
              matched_text: doc ? sliceUtf8Span(doc.content, ev.span) : "",
            };
          });
        const unresolvedReasons = snap.answer.unresolved_reasons.filter(
          (u) => u.entity_id === args.entity_id,
        );

        let classification = "non_match_or_absent";
        if (snap.answer.confirmed_entities.includes(args.entity_id)) {
          classification = "confirmed";
        } else if (snap.answer.unresolved_entities.includes(args.entity_id)) {
          classification = "unresolved";
        } else if (visible?.tombstone) {
          classification = "tombstoned";
        }

        return {
          ok: true,
          data_scope: EXPECTED_DATA_SCOPE,
          ...trustEnvelope(checked.state),
          result: {
            watermark: args.watermark,
            entity_id: args.entity_id,
            classification,
            visible_document: visible ? structuredClone(visible) : null,
            evidence,
            unresolved_reasons: structuredClone(unresolvedReasons),
          },
        };
      },
    },
    {
      name: "website_get_unseen_insertion",
      actionName: "get_unseen_insertion",
      effect: "read",
      purpose: "Return the W4-to-W5 unseen-insertion demonstration comparing citation-only monitoring against the exact native engine, with origin verification status.",
      parameters: {
        type: "object",
        properties: {},
        additionalProperties: false,
      },
      async handler() {
        const checked = requireUsableArtifact();
        if (!checked.ok) return checked;
        return {
          ok: true,
          data_scope: EXPECTED_DATA_SCOPE,
          ...trustEnvelope(checked.state),
          result: {
            ...structuredClone(checked.artifact.unseen_insertion),
            self_asserted_oracle_comparisons: checked.artifact.oracle_comparisons,
            w4_note: getSnapshotEntry(checked.artifact, 4)?.note || "",
            w5_note: getSnapshotEntry(checked.artifact, 5)?.note || "",
          },
        };
      },
    },
  ];

  const byName = new Map(definitions.map((d) => [d.name, d]));

  return {
    definitions,
    listNames() {
      return definitions.map((d) => d.name);
    },
    get(name) {
      return byName.get(name) || null;
    },
    async invoke(name, args) {
      const action = byName.get(name);
      if (!action) {
        return {
          ok: false,
          error: "UNKNOWN_ACTION",
          message: `Action '${name}' is not registered in the read-only site action catalog.`,
        };
      }
      const parsedArgs = args === undefined || args === null ? {} : args;
      const validation = validateJsonSchema(action.parameters, parsedArgs, "$");
      if (!validation.valid) {
        return {
          ok: false,
          error: "INVALID_ARGUMENTS",
          message: `Arguments rejected by JSON Schema for '${name}'.`,
          details: validation.errors,
        };
      }
      return action.handler(parsedArgs);
    },
  };
}
