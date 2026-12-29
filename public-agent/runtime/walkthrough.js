/**
 * Clearly labeled NO-KEY deterministic fixture walkthrough.
 *
 * IMPORTANT: This is NOT an LLM run and NOT multi-agent runtime conformance.
 * It executes strictly read-only site actions against the loaded replay artifact
 * and preserves the artifact's origin verification status honestly.
 */

export async function runFixtureWalkthrough(siteActions) {
  const trace = [];
  const record = async (name, args = {}) => {
    trace.push({
      type: "walkthrough.action_called",
      timestamp: new Date().toISOString(),
      mode: "no_key_fixture_walkthrough",
      tool: name,
      args,
    });
    const res = await siteActions.invoke(name, args);
    trace.push({
      type: res.ok ? "walkthrough.action_completed" : "walkthrough.action_failed",
      timestamp: new Date().toISOString(),
      mode: "no_key_fixture_walkthrough",
      tool: name,
      ok: res.ok,
      origin_verified: res.origin_verified === true,
      error: res.ok ? undefined : res.error,
    });
    return res;
  };

  const statusRes = await record("website_get_evidence_status");
  if (!statusRes.ok || !statusRes.result?.usable) {
    return {
      ok: false,
      execution_mode: "no_key_fixture_walkthrough",
      is_llm_run: false,
      is_conformance_claim: false,
      origin_verified: false,
      error: statusRes.result?.errors?.join(" ") || statusRes.message || "Replay artifact unavailable.",
      trace,
    };
  }

  const listRes = await record("website_list_snapshots");
  const unseenRes = await record("website_get_unseen_insertion");
  const compare45 = await record("website_compare_watermarks", { from_watermark: 4, to_watermark: 5 });
  const compare78 = await record("website_compare_watermarks", { from_watermark: 7, to_watermark: 8 });
  const entityC = await record("website_get_entity_evidence", { watermark: 5, entity_id: "C" });
  const entityU = await record("website_get_entity_evidence", { watermark: 5, entity_id: "U" });

  return {
    ok: true,
    execution_mode: "no_key_fixture_walkthrough",
    is_llm_run: false,
    is_conformance_claim: false,
    data_scope: "synthetic_fixture_only",
    verification_level: statusRes.result.verification_level,
    origin_verified: statusRes.result.origin_verified === true,
    trust_warning: statusRes.result.trust_warning || null,
    status: statusRes.result,
    snapshots: listRes.ok ? listRes.result.snapshots : [],
    unseen_insertion: unseenRes.ok ? unseenRes.result : null,
    comparisons: {
      w4_w5: compare45.ok ? compare45.result : null,
      w7_w8: compare78.ok ? compare78.result : null,
    },
    entity_spotlights: {
      C_at_W5: entityC.ok ? entityC.result : null,
      U_at_W5: entityU.ok ? entityU.result : null,
    },
    trace,
  };
}
