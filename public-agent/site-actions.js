/**
 * Manifest-declared site action module entry point (./site-actions.js).
 * Registers strictly read-only actions over INFERRA's verified synthetic replay artifact.
 */

export { createSiteActions } from "./runtime/actions.js";

export const ACTION_CATALOG_METADATA = Object.freeze({
  version: 1,
  data_scope: "synthetic_fixture_only",
  read_only: true,
  actions: [
    "website_get_evidence_status",
    "website_list_snapshots",
    "website_get_snapshot",
    "website_compare_watermarks",
    "website_get_entity_evidence",
    "website_get_unseen_insertion",
  ],
});
