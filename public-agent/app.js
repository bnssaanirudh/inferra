import { createSiteActions } from "./site-actions.js";
import { ConsentGate } from "./runtime/consent.js";
import { isUsableEvidenceState, loadSameOriginReplayArtifact, verifyReplayArtifact } from "./runtime/evidence.js";
import { OpenAICompatibleClient } from "./runtime/llm.js";
import { AgentOrchestrator, loadPeerNetwork } from "./runtime/orchestrator.js";
import { CredentialStore, redactSecrets } from "./runtime/privacy.js";
import { isLoopbackHostname } from "./runtime/schema.js";
import { runFixtureWalkthrough } from "./runtime/walkthrough.js";

const credentialStore = new CredentialStore();
const modelClient = new OpenAICompatibleClient({ credentialStore });

let manifest = null;
let network = null;
let links = {};
let orchestrator = null;
let consentGate = null;
let evidenceState = {
  status: "absent",
  artifact: null,
  errors: ["Loading ./data/verified-replay.json…"],
};
let selectedWatermark = 5;
let selectedEntity = "C";
let selectedGraphNode = "inferra_guide";
let guidedStep = 0;
let isChatRunning = false;
let activeChatAbort = null;
const GUIDED_STEPS = [
  {
    title: "1. Initial Answer",
    watermark: 4,
    entity: "U",
    caption: "Step 1/6 (W4): Eligible suppliers are [A, B]; D does not match; U is explicitly unresolved (contract_expiry=pending).",
  },
  {
    title: "2. Unseen Insertion",
    watermark: 5,
    entity: "C",
    caption: "Step 2/6 (W5): doc-C@v1 enters the corpus and qualifies. Neither doc-A nor doc-B was modified.",
  },
  {
    title: "3. Citation Blind Spot",
    watermark: 5,
    entity: "A",
    caption: "Step 3/6 (W4→W5): Citation-only monitoring checks only doc-A and doc-B, sees zero changes, and stays stuck on [A, B].",
  },
  {
    title: "4. Stale Detection",
    watermark: 5,
    entity: "C",
    caption: "Step 4/6 (W4→W5): INFERRA's query-aware engine evaluates the typed predicates, detects C, and reports prior_evidence_unchanged=true.",
  },
  {
    title: "5. Span Evidence",
    watermark: 5,
    entity: "C",
    caption: "Step 5/6 (doc-C@v1): Inspect exact UTF-8 byte spans highlighted below, plus canonical result_hash and provenance_hash.",
  },
  {
    title: "6. Interop Boundary",
    watermark: 7,
    entity: "A",
    caption: "Step 6/6 (W7 + MVP 0.2): Provenance-only doc-A@v2 updates provenance_hash without changing membership. Live model execution requires a user-selected BYOK router.",
  },
];
const agentStates = {
  inferra_guide: { state: "idle", calls: 0, tools: ["freshness_agent", "evidence_agent", "website_get_evidence_status", "website_list_snapshots"] },
  freshness_agent: { state: "idle", calls: 0, tools: ["website_get_unseen_insertion", "website_compare_watermarks", "website_get_snapshot"] },
  evidence_agent: { state: "idle", calls: 0, tools: ["website_get_evidence_status", "website_get_snapshot", "website_get_entity_evidence"] },
};
const DIFFERENTIATION_SCENARIOS = [
  {
    to: 5,
    transition: "W4 → W5",
    scenario: "Unseen qualifying insertion (C)",
    citationOnly: "MISSES C — stays [A, B] (doc-A, doc-B unchanged)",
    impact: "Prevents silent omission when new eligible records enter a corpus without touching prior citations.",
    missed: true,
  },
  {
    to: 6,
    transition: "W5 → W6",
    scenario: "Irrelevant memo update (memo-01)",
    citationOnly: "No change",
    impact: "Prevents false alarms and unnecessary agent re-planning on unrelated documents.",
    missed: false,
  },
  {
    to: 7,
    transition: "W6 → W7",
    scenario: "Provenance-only change (doc-A@v2)",
    citationOnly: "Flags doc-A changed (cannot tell if answer shifted)",
    impact: "Separates answer stability (result_hash unchanged) from citation lineage updates (provenance_hash changed).",
    missed: false,
  },
  {
    to: 8,
    transition: "W7 → W8",
    scenario: "Entity disqualification (doc-C@v2)",
    citationOnly: "Detects doc-C changed; removes C",
    impact: "Prevents acting on suppliers that no longer satisfy query predicates.",
    missed: false,
  },
  {
    to: 9,
    transition: "W8 → W9",
    scenario: "Entity deletion / tombstone (doc-C@v3)",
    citationOnly: "Detects doc-C removed",
    impact: "Ensures retracted records leave active eligibility answers cleanly with full history preserved.",
    missed: false,
  },
  {
    to: 10,
    transition: "W9 → W10",
    scenario: "Entity restoration (doc-C@v4)",
    citationOnly: "MISSES restore — doc-C left prior citation set at W8/W9",
    impact: "Re-admits restored entities once they re-qualify, preventing permanent blind spots after temporary outages.",
    missed: true,
  },
];
const FIXTURE_ENTITIES = ["A", "B", "C", "D", "U"];
const TRANSITION_TAGS = {
  4: { label: "Initial state · U unresolved", kind: "" },
  5: { label: "Unseen insertion · C added (prior unchanged)", kind: "is-warn" },
  6: { label: "Irrelevant memo · no typed answer change", kind: "" },
  7: { label: "Provenance-only · Doc A v2, same membership", kind: "" },
  8: { label: "Disqualified · C fails certification_active", kind: "is-err" },
  9: { label: "Tombstoned · Doc C v3 deleted", kind: "is-err" },
  10: { label: "Restored · Doc C v4 re-qualifies", kind: "is-ok" },
};
const utf8Encoder = new TextEncoder();
const utf8Decoder = new TextDecoder("utf-8", { fatal: false });

const siteActions = createSiteActions(() => evidenceState);

const els = {
  evidenceBadge: document.getElementById("evidence-badge"),
  evidenceStatus: document.getElementById("evidence-status"),
  reloadBtn: document.getElementById("reload-evidence-btn"),
  fileInput: document.getElementById("artifact-file-input"),
  routerForm: document.getElementById("router-form"),
  routerUrl: document.getElementById("router-url"),
  routerModel: document.getElementById("router-model"),
  routerKey: document.getElementById("router-key"),
  routerBadge: document.getElementById("router-badge"),
  routerStatus: document.getElementById("router-status"),
  routerClearBtn: document.getElementById("router-clear-btn"),
  walkthroughBtn: document.getElementById("run-walkthrough-btn"),
  walkthroughOutput: document.getElementById("walkthrough-output"),
  timelineControls: document.getElementById("timeline-controls"),
  entityControls: document.getElementById("entity-controls"),
  wmSlider: document.getElementById("wm-slider"),
  wmPrevBtn: document.getElementById("wm-prev-btn"),
  wmNextBtn: document.getElementById("wm-next-btn"),
  wmCurrentLabel: document.getElementById("wm-current-label"),
  entitySummaryRow: document.getElementById("entity-summary-row"),
  comparisonTbody: document.getElementById("comparison-tbody"),
  snapshotDetail: document.getElementById("snapshot-detail"),
  entityDetail: document.getElementById("entity-detail"),
  graphNodeInspector: document.getElementById("graph-node-inspector"),
  chatMessages: document.getElementById("chat-messages"),
  chatForm: document.getElementById("chat-form"),
  chatInput: document.getElementById("chat-input"),
  chatSend: document.getElementById("chat-send"),
  chatCancel: document.getElementById("chat-cancel"),
  guidedSteps: document.getElementById("guided-steps"),
  guidedCaption: document.getElementById("guided-caption"),
  guidedPrevBtn: document.getElementById("guided-prev-btn"),
  guidedNextBtn: document.getElementById("guided-next-btn"),
  traceLog: document.getElementById("trace-log"),
  clearTraceBtn: document.getElementById("clear-trace-btn"),
  consentDialog: document.getElementById("consent-dialog"),
  consentBody: document.getElementById("consent-body"),
  consentAllow: document.getElementById("consent-allow"),
  consentAlways: document.getElementById("consent-always"),
  consentDecline: document.getElementById("consent-decline"),
  peerForm: document.getElementById("peer-form"),
  peerUrlInput: document.getElementById("peer-url-input"),
  peerStatus: document.getElementById("peer-status"),
};

function clearNode(node) {
  while (node.firstChild) node.removeChild(node.firstChild);
}

function el(tag, className = "", text = "") {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

function resetAgentStates() {
  for (const key of Object.keys(agentStates)) {
    agentStates[key].state = "idle";
    agentStates[key].calls = 0;
  }
  renderAgentGraph();
}

function renderAgentGraph() {
  for (const [name, info] of Object.entries(agentStates)) {
    const node = document.querySelector(`[data-node="${name}"]`);
    const pill = document.querySelector(`[data-state-label="${name}"]`);
    if (node) {
      node.classList.remove("state-idle", "state-running", "state-completed", "state-error");
      node.classList.add(`state-${info.state}`);
      node.setAttribute("aria-pressed", String(name === selectedGraphNode));
    }
    if (pill) pill.textContent = info.calls > 0 ? `${info.state} (${info.calls})` : info.state;
  }
  const active = agentStates[selectedGraphNode];
  if (els.graphNodeInspector && active) {
    els.graphNodeInspector.textContent =
      `Selected: ${selectedGraphNode} · state=${active.state} · calls=${active.calls} · sly_data=false (deny-by-default) · tools=[${active.tools.join(", ")}]`;
  }
}

function updateGraphFromTrace(safe) {
  if (safe.type === "agent.started" && agentStates[safe.agent]) {
    agentStates[safe.agent].state = "running";
    agentStates[safe.agent].calls += 1;
    renderAgentGraph();
  } else if (safe.type === "agent.completed" && agentStates[safe.agent]) {
    agentStates[safe.agent].state = "completed";
    renderAgentGraph();
  } else if ((safe.type === "tool.failed" || safe.type === "budget.exceeded") && agentStates[safe.agent]) {
    agentStates[safe.agent].state = "error";
    renderAgentGraph();
  } else if (safe.type === "walkthrough.action_completed") {
    const owner =
      safe.tool === "website_get_unseen_insertion" || safe.tool === "website_compare_watermarks"
        ? "freshness_agent"
        : safe.tool === "website_get_entity_evidence"
          ? "evidence_agent"
          : "inferra_guide";
    agentStates[owner].state = "completed";
    agentStates[owner].calls += 1;
    renderAgentGraph();
  }
}

function appendTrace(event) {
  const safe = redactSecrets(event, credentialStore.getActiveSecrets());
  updateGraphFromTrace(safe);
  const li = el("li", "trace-item");
  const summaryParts = [safe.type];
  if (safe.agent) summaryParts.push(`agent=${safe.agent}`);
  if (safe.from && safe.to) summaryParts.push(`${safe.from} -> ${safe.to}`);
  if (safe.tool) summaryParts.push(`tool=${safe.tool}`);
  if (safe.execution_mode) summaryParts.push(`mode=${safe.execution_mode}`);
  if (safe.model) summaryParts.push(`model=${safe.model}`);
  if (safe.decision) summaryParts.push(`decision=${safe.decision}`);
  if (safe.error) summaryParts.push(`error=${safe.error}`);
  if (safe.ok !== undefined) summaryParts.push(`ok=${safe.ok}`);
  li.textContent = summaryParts.join(" · ");
  els.traceLog.appendChild(li);
  els.traceLog.scrollTop = els.traceLog.scrollHeight;
}

function appendMessage(kind, text) {
  const safeText = redactSecrets(String(text || ""), credentialStore.getActiveSecrets());
  const div = el("div", `msg msg-${kind}`, safeText);
  els.chatMessages.appendChild(div);
  els.chatMessages.scrollTop = els.chatMessages.scrollHeight;
}

function showConsentDialog({ origin, purpose, networkName }) {
  return new Promise((resolve) => {
    const dialog = els.consentDialog;
    clearNode(els.consentBody);
    els.consentBody.textContent =
      `This page requests permission to contact ${origin}` +
      `${networkName ? ` (network: ${networkName})` : ""}. Purpose: ${purpose}`;

    const finish = (decision) => {
      cleanup();
      if (dialog.open) dialog.close();
      resolve(decision);
    };
    const onAllow = () => finish("allow");
    const onAlways = () => finish("always");
    const onDecline = () => finish("decline");
    const onCancel = (ev) => {
      ev.preventDefault();
      finish("decline");
    };

    const cleanup = () => {
      els.consentAllow.removeEventListener("click", onAllow);
      els.consentAlways.removeEventListener("click", onAlways);
      els.consentDecline.removeEventListener("click", onDecline);
      dialog.removeEventListener("cancel", onCancel);
    };

    els.consentAllow.addEventListener("click", onAllow);
    els.consentAlways.addEventListener("click", onAlways);
    els.consentDecline.addEventListener("click", onDecline);
    dialog.addEventListener("cancel", onCancel);
    dialog.showModal();
    els.consentDecline.focus();
  });
}

function renderEvidenceStatus() {
  clearNode(els.evidenceStatus);
  els.evidenceStatus.className = "status-panel";
  if (evidenceState.status === "digest_verified" && evidenceState.artifact) {
    els.evidenceBadge.className = "badge badge-ok";
    els.evidenceBadge.textContent = "Evidence: DIGEST-VERIFIED";
    els.evidenceStatus.classList.add("is-ok");
    const s = evidenceState.summary;
    els.evidenceStatus.appendChild(
      el(
        "p",
        "",
        `Digest-verified synthetic replay artifact (${s.data_scope}) · raw artifact SHA-256 matched independently trusted digest · self-asserted oracle_comparisons=${s.self_asserted_oracle_comparisons} · watermarks ${s.watermarks.join(", ")}.`,
      ),
    );
    els.evidenceStatus.appendChild(el("p", "mono", `artifact_sha256=${s.artifact_sha256}`));
  } else if (evidenceState.status === "structural_only_origin_unverified" && evidenceState.artifact) {
    els.evidenceBadge.className = "badge badge-warn";
    els.evidenceBadge.textContent = "Evidence: STRUCTURAL ONLY (ORIGIN UNVERIFIED)";
    els.evidenceStatus.classList.add("is-warn");
    const s = evidenceState.summary;
    els.evidenceStatus.appendChild(
      el(
        "p",
        "",
        `Structural consistency only — CI origin is NOT verified. Internal fixture_sha256, oracle_comparisons (${s.self_asserted_oracle_comparisons}), result_hash, and provenance_hash are self-asserted or recomputable after tampering.`,
      ),
    );
    els.evidenceStatus.appendChild(
      el(
        "p",
        "",
        "Pin the full 64-hex SHA-256 digest of the extracted verified-replay.json to enable origin verification.",
      ),
    );
    if (s.artifact_sha256) {
      els.evidenceStatus.appendChild(el("p", "mono", `observed_artifact_sha256=${s.artifact_sha256}`));
    }
  } else if (evidenceState.status === "invalid") {
    els.evidenceBadge.className = "badge badge-err";
    els.evidenceBadge.textContent = "Evidence: INVALID (REJECTED)";
    els.evidenceStatus.classList.add("is-err");
    els.evidenceStatus.appendChild(el("p", "", "Artifact rejected (fail-closed):"));
    const ul = el("ul");
    for (const err of evidenceState.errors) {
      ul.appendChild(el("li", "", err));
    }
    els.evidenceStatus.appendChild(ul);
  } else {
    els.evidenceBadge.className = "badge badge-warn";
    els.evidenceBadge.textContent = "Evidence: ABSENT";
    els.evidenceStatus.classList.add("is-warn");
    els.evidenceStatus.appendChild(
      el(
        "p",
        "",
        "No replay artifact is currently loaded. No synthetic answers are fabricated. Place the CI-generated verified-replay.json at ./data/verified-replay.json or choose it with 'Verify local JSON'.",
      ),
    );
  }
}

/**
 * Safely render UTF-8 byte spans highlighted inside document text using DOM text nodes
 * and <mark> elements only (never innerHTML).
 */
function renderHighlightedDocument(content, evidenceList) {
  const box = el("div", "doc-line");
  if (!content) {
    box.textContent = "(empty tombstone content)";
    return box;
  }
  const bytes = utf8Encoder.encode(content);
  const ranges = (evidenceList || [])
    .map((ev) => ({ start: ev.span?.start, end: ev.span?.end, field: ev.field }))
    .filter((r) => Number.isInteger(r.start) && Number.isInteger(r.end) && r.start >= 0 && r.end > r.start && r.end <= bytes.byteLength)
    .sort((a, b) => a.start - b.start || a.end - b.end);

  let cursor = 0;
  for (const r of ranges) {
    if (r.start < cursor) continue;
    if (r.start > cursor) {
      box.appendChild(document.createTextNode(utf8Decoder.decode(bytes.subarray(cursor, r.start))));
    }
    const mark = el("mark", "span-mark", utf8Decoder.decode(bytes.subarray(r.start, r.end)));
    mark.title = `${r.field} [${r.start}:${r.end}]`;
    box.appendChild(mark);
    cursor = r.end;
  }
  if (cursor < bytes.byteLength) {
    box.appendChild(document.createTextNode(utf8Decoder.decode(bytes.subarray(cursor))));
  }
  return box;
}

function syncWatermarkControls() {
  els.wmSlider.value = String(selectedWatermark);
  els.wmSlider.setAttribute("aria-valuenow", String(selectedWatermark));
  const tag = TRANSITION_TAGS[selectedWatermark];
  els.wmSlider.setAttribute("aria-valuetext", tag ? `W${selectedWatermark}: ${tag.label}` : `W${selectedWatermark}`);
  els.wmCurrentLabel.textContent = `W${selectedWatermark}`;
  els.wmPrevBtn.disabled = selectedWatermark <= 4;
  els.wmNextBtn.disabled = selectedWatermark >= 10;
}

async function renderEntitySpotlight() {
  clearNode(els.entityControls);
  clearNode(els.entityDetail);
  if (!isUsableEvidenceState(evidenceState)) return;

  for (const ent of FIXTURE_ENTITIES) {
    const btn = el("button", `chip ${ent === selectedEntity ? "is-active" : ""}`, ent);
    btn.type = "button";
    btn.setAttribute("aria-pressed", String(ent === selectedEntity));
    btn.addEventListener("click", () => {
      selectedEntity = ent;
      renderEntitySpotlight();
    });
    els.entityControls.appendChild(btn);
  }

  const entRes = await siteActions.invoke("website_get_entity_evidence", {
    watermark: selectedWatermark,
    entity_id: selectedEntity,
  });
  if (!entRes.ok) return;

  const d = entRes.result;
  const card = el("div", "sub-card");
  card.appendChild(
    el("h3", "", `Entity ${d.entity_id} at W${d.watermark} — ${d.classification}`),
  );
  if (d.visible_document) {
    card.appendChild(
      el(
        "p",
        "mono",
        `${d.visible_document.document_id}@v${d.visible_document.version} (accepted W${d.visible_document.accepted_watermark}, tombstone=${d.visible_document.tombstone})`,
      ),
    );
    card.appendChild(renderHighlightedDocument(d.visible_document.content, d.evidence));
  } else {
    card.appendChild(el("p", "hint", `No document visible for entity ${d.entity_id} at W${d.watermark}.`));
  }
  for (const ur of d.unresolved_reasons) {
    card.appendChild(el("p", "mono", `UNRESOLVED ${ur.field}: ${ur.reason}`));
  }
  els.entityDetail.appendChild(card);
}

async function renderComparisonTable() {
  clearNode(els.comparisonTbody);
  for (const row of DIFFERENTIATION_SCENARIOS) {
    const tr = el("tr", `${row.to === selectedWatermark ? "is-selected" : ""} ${row.missed ? "is-missed" : ""}`.trim());
    tr.tabIndex = 0;
    tr.setAttribute("role", "button");
    tr.setAttribute("aria-label", `Inspect ${row.transition}: ${row.scenario}`);
    const activate = () => {
      selectedWatermark = row.to;
      renderTimeline();
    };
    tr.addEventListener("click", activate);
    tr.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        activate();
      }
    });

    let nativeCell = "Load replay artifact";
    if (isUsableEvidenceState(evidenceState)) {
      const diffRes = await siteActions.invoke("website_compare_watermarks", {
        from_watermark: row.to - 1,
        to_watermark: row.to,
      });
      if (diffRes.ok) {
        const df = diffRes.result;
        nativeCell = `after=[${df.confirmed_after.join(", ")}] · +[${df.added_confirmed.join(",") || "—"}] -[${df.removed_confirmed.join(",") || "—"}] · resultChanged=${df.result_hash_changed} · provChanged=${df.provenance_hash_changed}`;
      }
    }

    tr.appendChild(el("td", "mono", row.transition));
    tr.appendChild(el("td", "", row.scenario));
    tr.appendChild(el("td", "", row.citationOnly));
    tr.appendChild(el("td", "", nativeCell));
    tr.appendChild(el("td", "", row.impact));
    els.comparisonTbody.appendChild(tr);
  }
}

async function renderTimeline() {
  clearNode(els.timelineControls);
  clearNode(els.entitySummaryRow);
  clearNode(els.snapshotDetail);
  clearNode(els.entityControls);
  clearNode(els.entityDetail);
  syncWatermarkControls();

  if (!isUsableEvidenceState(evidenceState)) {
    els.snapshotDetail.appendChild(
      el("div", "sub-card", "Timeline unavailable until a structurally valid replay artifact is loaded."),
    );
    await renderComparisonTable();
    return;
  }

  const listRes = await siteActions.invoke("website_list_snapshots", {});
  const unseenRes = await siteActions.invoke("website_get_unseen_insertion", {});
  if (!listRes.ok) return;

  for (const snap of listRes.result.snapshots) {
    const btn = el(
      "button",
      `chip ${snap.watermark === selectedWatermark ? "is-active" : ""}`,
      `W${snap.watermark}`,
    );
    btn.type = "button";
    btn.setAttribute("aria-pressed", String(snap.watermark === selectedWatermark));
    btn.addEventListener("click", () => {
      selectedWatermark = snap.watermark;
      renderTimeline();
    });
    els.timelineControls.appendChild(btn);
  }

  if (unseenRes.ok) {
    const u = unseenRes.result;
    const card = el("div", "sub-card");
    card.appendChild(el("span", "pill-tag is-warn", "Core Demo · W4 → W5"));
    card.appendChild(el("h3", "", "Unseen Insertion Missed by Citation Monitoring"));
    card.appendChild(
      el("p", "", `Citation-only baseline: [${u.citation_only_baseline.join(", ")}]`),
    );
    card.appendChild(
      el("p", "", `Exact native engine: [${u.native_confirmed.join(", ")}] (added: ${u.added.join(", ")})`),
    );
    card.appendChild(
      el("p", "", `Prior citations unchanged: ${String(u.prior_evidence_unchanged)}`),
    );
    els.snapshotDetail.appendChild(card);
  }

  if (selectedWatermark > 4) {
    const diffRes = await siteActions.invoke("website_compare_watermarks", {
      from_watermark: selectedWatermark - 1,
      to_watermark: selectedWatermark,
    });
    if (diffRes.ok) {
      const df = diffRes.result;
      const diffCard = el("div", "sub-card");
      const meta = TRANSITION_TAGS[selectedWatermark];
      if (meta) diffCard.appendChild(el("span", `pill-tag ${meta.kind}`, meta.label));
      diffCard.appendChild(el("h3", "", `Transition W${df.from_watermark} → W${df.to_watermark}`));
      const addP = el("p", "", `Added: [${df.added_confirmed.join(", ") || "none"}]`);
      if (df.added_confirmed.length > 0) addP.className = "diff-added";
      diffCard.appendChild(addP);
      const remP = el("p", "", `Removed: [${df.removed_confirmed.join(", ") || "none"}]`);
      if (df.removed_confirmed.length > 0) remP.className = "diff-removed";
      diffCard.appendChild(remP);
      diffCard.appendChild(
        el("p", "", `Prior citation evidence unchanged: ${df.prior_evidence_unchanged}`),
      );
      diffCard.appendChild(
        el("p", "mono", `result_hash_changed=${df.result_hash_changed} · provenance_hash_changed=${df.provenance_hash_changed}`),
      );
      els.snapshotDetail.appendChild(diffCard);
    }
  }

  const snapRes = await siteActions.invoke("website_get_snapshot", { watermark: selectedWatermark });
  if (snapRes.ok) {
    const d = snapRes.result;
    const ans = d.answer;
    els.entitySummaryRow.appendChild(el("span", "badge badge-ok", `Confirmed: ${ans.confirmed_entities.join(", ") || "none"}`));
    els.entitySummaryRow.appendChild(el("span", "badge badge-warn", `Unresolved: ${ans.unresolved_entities.join(", ") || "none"}`));
    if (selectedWatermark > 4) {
      const prevCmp = await siteActions.invoke("website_compare_watermarks", {
        from_watermark: selectedWatermark - 1,
        to_watermark: selectedWatermark,
      });
      if (prevCmp.ok && prevCmp.result.added_confirmed.length > 0) {
        els.entitySummaryRow.appendChild(
          el("span", "badge badge-synth", `Newly discovered: ${prevCmp.result.added_confirmed.join(", ")}`),
        );
      }
      if (prevCmp.ok && prevCmp.result.removed_confirmed.length > 0) {
        els.entitySummaryRow.appendChild(
          el("span", "badge badge-err", `Removed: ${prevCmp.result.removed_confirmed.join(", ")}`),
        );
      }
    }
    const card = el("div", "sub-card");
    card.appendChild(el("h3", "", `W${d.watermark}: ${d.note}`));
    card.appendChild(el("p", "", `Confirmed (${ans.confirmed_count}): [${ans.confirmed_entities.join(", ")}]`));
    card.appendChild(el("p", "", `Unresolved (${ans.unresolved_count}): [${ans.unresolved_entities.join(", ")}]`));
    card.appendChild(el("p", "mono", `result_hash=${ans.result_hash}`));
    card.appendChild(el("p", "mono", `provenance_hash=${ans.provenance_hash}`));
    els.snapshotDetail.appendChild(card);

    const evCard = el("div", "sub-card");
    evCard.appendChild(el("h3", "", `W${d.watermark} Evidence & Unresolved Reasons`));
    for (const ev of ans.evidence) {
      evCard.appendChild(
        el(
          "p",
          "mono",
          `${ev.entity_id}.${ev.field} ← ${ev.document_id}@v${ev.version}[${ev.span.start}:${ev.span.end}] "${ev.matched_text}"`,
        ),
      );
    }
    for (const ur of ans.unresolved_reasons) {
      evCard.appendChild(el("p", "mono", `UNRESOLVED ${ur.entity_id}.${ur.field}: ${ur.reason}`));
    }
    els.snapshotDetail.appendChild(evCard);
  }

  await renderEntitySpotlight();
  await renderComparisonTable();
}

function renderGuidedDemo() {
  if (!els.guidedSteps || !els.guidedCaption) return;
  clearNode(els.guidedSteps);
  GUIDED_STEPS.forEach((step, idx) => {
    const btn = el(
      "button",
      `guided-step-btn ${idx === guidedStep ? "is-active" : ""}`,
      step.title,
    );
    btn.type = "button";
    btn.setAttribute("aria-pressed", String(idx === guidedStep));
    btn.addEventListener("click", () => {
      guidedStep = idx;
      selectedWatermark = step.watermark;
      selectedEntity = step.entity;
      renderGuidedDemo();
      renderTimeline();
    });
    els.guidedSteps.appendChild(btn);
  });
  els.guidedCaption.textContent = GUIDED_STEPS[guidedStep].caption;
  els.guidedPrevBtn.disabled = guidedStep <= 0;
  els.guidedNextBtn.disabled = guidedStep >= GUIDED_STEPS.length - 1;
}

function updateRouterBadge() {
  const pub = credentialStore.getPublicSummary();
  if (!pub.configured) {
    els.routerBadge.className = "badge badge-muted";
    els.routerBadge.textContent = "Unconfigured";
    els.routerStatus.textContent = "No BYOK router configured (memory only).";
    return;
  }
  els.routerBadge.className = "badge badge-ok";
  els.routerBadge.textContent = "Configured (memory only)";
  els.routerStatus.textContent = `Origin: ${pub.routerOrigin} · Model: ${pub.model} · Key: ${pub.keySuffix} · Storage: memory_only`;
}

async function reloadArtifact() {
  evidenceState = await loadSameOriginReplayArtifact();
  renderEvidenceStatus();
  await renderTimeline();
}

async function bootstrap() {
  try {
    const [mRes, nRes, lRes] = await Promise.all([
      fetch("./agent-manifest.json", { credentials: "omit", cache: "no-store" }),
      fetch("./inferra_freshness.network.json", { credentials: "omit", cache: "no-store" }),
      fetch("./links.json", { credentials: "omit", cache: "no-store" }),
    ]);
    manifest = await mRes.json();
    network = await nRes.json();
    links = lRes.ok ? (await lRes.json())?.networks?.inferra_freshness || {} : {};
    consentGate = new ConsentGate({
      manifest,
      onConsent: showConsentDialog,
      onTrace: appendTrace,
    });
    orchestrator = new AgentOrchestrator({
      manifest,
      network,
      networkName: "inferra_freshness",
      siteActions,
      modelClient,
      credentialStore,
      links,
      executionMode: "live_byok_model",
    });
    appendTrace({ type: "runtime.ready", network: orchestrator.getNetworkName(), front_agent: orchestrator.getFrontAgentName() });
  } catch (err) {
    appendMessage("error", `Runtime initialization failed (fail-closed): ${err.message}`);
  }

  updateRouterBadge();
  await reloadArtifact();
}

els.wmSlider.addEventListener("input", () => {
  const next = Number.parseInt(els.wmSlider.value, 10);
  if (Number.isInteger(next) && next >= 4 && next <= 10 && next !== selectedWatermark) {
    selectedWatermark = next;
    renderTimeline();
  }
});

els.wmPrevBtn.addEventListener("click", () => {
  if (selectedWatermark > 4) {
    selectedWatermark -= 1;
    renderTimeline();
  }
});

els.wmNextBtn.addEventListener("click", () => {
  if (selectedWatermark < 10) {
    selectedWatermark += 1;
    renderTimeline();
  }
});

els.reloadBtn.addEventListener("click", () => {
  reloadArtifact();
});

els.fileInput.addEventListener("change", async (ev) => {
  const file = ev.target.files?.[0];
  if (!file) return;
  try {
    const text = await file.text();
    evidenceState = await verifyReplayArtifact(text);
    renderEvidenceStatus();
    await renderTimeline();
    appendTrace({ type: "evidence.local_file_checked", status: evidenceState.status });
  } catch (err) {
    evidenceState = { status: "invalid", artifact: null, errors: [err.message] };
    renderEvidenceStatus();
    await renderTimeline();
  } finally {
    ev.target.value = "";
  }
});

els.routerForm.addEventListener("submit", (ev) => {
  ev.preventDefault();
  try {
    credentialStore.configure({
      routerUrl: els.routerUrl.value,
      model: els.routerModel.value,
      apiKey: els.routerKey.value,
    });
    els.routerKey.value = "";
    updateRouterBadge();
    appendTrace({ type: "router.configured", ...credentialStore.getPublicSummary() });
  } catch (err) {
    els.routerStatus.textContent = `Configuration error: ${err.message}`;
  }
});

els.routerClearBtn.addEventListener("click", () => {
  credentialStore.clear();
  els.routerKey.value = "";
  updateRouterBadge();
  appendTrace({ type: "router.cleared", storage: "memory_only" });
});

els.walkthroughBtn.addEventListener("click", async () => {
  const res = await runFixtureWalkthrough(siteActions);
  for (const event of res.trace) appendTrace(event);
  if (!res.ok) {
    els.walkthroughOutput.textContent = `Walkthrough refused (no fabricated data): ${res.error}`;
    return;
  }
  const u = res.unseen_insertion;
  const c78 = res.comparisons.w7_w8;
  const lines = [
    "[NO-KEY DETERMINISTIC FIXTURE WALKTHROUGH — NOT AN LLM RUN]",
    `Verification level: ${res.verification_level} (origin_verified=${res.origin_verified})`,
    `Data scope: ${res.data_scope} (self-asserted oracle_comparisons=${res.status.self_asserted_oracle_comparisons})`,
    ...(res.trust_warning ? [`WARNING: ${res.trust_warning}`] : []),
    `W4 -> W5 unseen insertion: citation-only [${u.citation_only_baseline.join(", ")}] vs native [${u.native_confirmed.join(", ")}] (added: ${u.added.join(", ")}, prior unchanged: ${u.prior_evidence_unchanged})`,
    `W7 -> W8 disqualification: removed [${c78.removed_confirmed.join(", ")}], confirmed after [${c78.confirmed_after.join(", ")}]`,
    `Entity C at W5: ${res.entity_spotlights.C_at_W5?.classification} (${res.entity_spotlights.C_at_W5?.evidence?.length || 0} evidence spans)`,
    `Entity U at W5: ${res.entity_spotlights.U_at_W5?.classification} (${(res.entity_spotlights.U_at_W5?.unresolved_reasons || []).map((r) => `${r.field}:${r.reason}`).join(", ")})`,
  ];
  els.walkthroughOutput.textContent = lines.join("\n");
});

document.querySelectorAll(".preset-row .chip").forEach((btn) => {
  btn.addEventListener("click", () => {
    els.chatInput.value = btn.getAttribute("data-prompt") || "";
    els.chatInput.focus();
  });
});

els.guidedPrevBtn.addEventListener("click", () => {
  if (guidedStep > 0) {
    guidedStep -= 1;
    selectedWatermark = GUIDED_STEPS[guidedStep].watermark;
    selectedEntity = GUIDED_STEPS[guidedStep].entity;
    renderGuidedDemo();
    renderTimeline();
  }
});

els.guidedNextBtn.addEventListener("click", () => {
  if (guidedStep < GUIDED_STEPS.length - 1) {
    guidedStep += 1;
    selectedWatermark = GUIDED_STEPS[guidedStep].watermark;
    selectedEntity = GUIDED_STEPS[guidedStep].entity;
    renderGuidedDemo();
    renderTimeline();
  }
});

els.chatCancel.addEventListener("click", () => {
  if (activeChatAbort) {
    activeChatAbort.abort(new Error("Cancelled by user."));
  }
});

els.chatForm.addEventListener("submit", async (ev) => {
  ev.preventDefault();
  if (isChatRunning) return;
  const prompt = els.chatInput.value.trim();
  if (!prompt) return;
  if (!orchestrator) {
    appendMessage("error", "Orchestrator is not initialized.");
    return;
  }
  const routerCfg = credentialStore.getRouterConfig();
  if (!routerCfg) {
    appendMessage("error", "Configure a BYOK router, model, and session-only key in Section 2a first, or use the separate No-Key Fixture Walkthrough in Section 2b.");
    return;
  }
  const modeLabel = isLoopbackHostname(new URL(routerCfg.routerOrigin).hostname)
    ? "loopback_router"
    : "external_byok_model";
  const runOrchestrator = new AgentOrchestrator({
    manifest,
    network,
    networkName: "inferra_freshness",
    siteActions,
    modelClient,
    credentialStore,
    links,
    executionMode: modeLabel,
  });

  isChatRunning = true;
  activeChatAbort = new AbortController();
  appendMessage("user", prompt);
  els.chatInput.value = "";
  els.chatSend.disabled = true;
  els.chatCancel.hidden = false;
  try {
    const result = await runOrchestrator.run(prompt, {
      onTrace: appendTrace,
      signal: activeChatAbort.signal,
    });
    if (result.ok) {
      appendMessage("agent", result.answer || "(Model returned empty text.)");
    } else {
      appendMessage("error", `Run failed: ${result.error}`);
    }
  } finally {
    isChatRunning = false;
    activeChatAbort = null;
    els.chatSend.disabled = false;
    els.chatCancel.hidden = true;
  }
});

els.clearTraceBtn.addEventListener("click", () => {
  clearNode(els.traceLog);
  resetAgentStates();
});

document.querySelectorAll("[data-node]").forEach((btn) => {
  btn.addEventListener("click", () => {
    selectedGraphNode = btn.getAttribute("data-node") || "inferra_guide";
    renderAgentGraph();
  });
});

renderGuidedDemo();
renderAgentGraph();

els.peerForm.addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const peerUrl = els.peerUrlInput.value.trim();
  if (!peerUrl || !consentGate) return;
  try {
    await loadPeerNetwork({ peerUrl, consentGate });
    els.peerStatus.textContent = `Peer network loaded and validated (no credentials sent): ${peerUrl}`;
  } catch (err) {
    els.peerStatus.textContent = `Peer load blocked (fail-closed): ${redactSecrets(err.message, credentialStore.getActiveSecrets())}`;
  }
});

bootstrap();
