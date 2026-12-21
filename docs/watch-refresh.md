# Reviewed-answer watch refresh v0.5 candidate

The local watch registry stores immutable structured plans and durable refresh jobs keyed by watch ID plus source and annotation watermarks. Poll/enqueue after an update or a review, then run a worker. The conservative reference fully re-evaluates each registered plan: it catches unseen inserts and annotation corrections rather than trusting old citations.

```bash
PYTHONPATH=tools python3 -m watch.cli --source inferra.db --catalog annotations.db --watch-db watches.db register suppliers --input watch-plan.json
PYTHONPATH=tools python3 -m watch.cli --source inferra.db --catalog annotations.db --watch-db watches.db enqueue suppliers
PYTHONPATH=tools python3 -m watch.cli --source inferra.db --catalog annotations.db --watch-db watches.db run-one
PYTHONPATH=tools python3 -m watch.cli --source inferra.db --catalog annotations.db --watch-db watches.db status suppliers
```

Watch plan includes schema_id, schema_version, as_of, predicates, optional document_ids; clocks are frozen at enqueue. A status is current only if both clocks match. Unknowns produce needs_review; stale answers are unqualified, not exact-current. Complete/rejected classifications only mean agreement with reviewed annotations. A worker claims a token-fenced lease, retries with bounded delay, and records dead jobs. A delayed or superseded job cannot overwrite a newer answer. Applications can poll enqueue-all; automatic Rust outbox integration and dead-job redrive are not included.

The bounded query adapter accepts a grammar such as `Find documents where revenue >= 100 USD AND market = "US" as of 2026-01-01`. Missing/ambiguous dates, units, operators, unsupported prose or unknown fields return clarification_required. It is not general natural language or generative extraction, and it never runs model-generated SQL.

A local trusted worker drives these operations; lease tokens and publication functions are internal, not public service endpoints. No learned refresh policy or matched-risk accuracy improvement is asserted. Pending: real-data change labels, uncertainty calibration, refresh cost/risk comparison, production outbox/worker telemetry and independent audit.

## Exploratory change-risk experiment (v0.9)

`watch.risk_benchmark` evaluates actual parent-linked Wikipedia revision
pairs with automatic exact single-word membership changes. It separates
page identities into disjoint train/development/test groups, selects the
shared vocabulary from training data only, supplements with fixed terms
and terms available in each initial anchor, and freezes a smoothed
empirical risk model and threshold on development. Unseen feature bins
conservatively refresh; no positive development labels means full refresh.
Held-out comparison covers full, citation-only, periodic and learned policy
and an oracle lower bound. Reports changed-query denominators, recall,
missed changes, refresh counts, Brier score and the 20% omitted-refresh
target at zero held-out misses. A failed target is a negative result,
not a reason to tune on test. These are lexical labels, not independent
human-adjudicated semantic claims, and refresh counts are not measured
wall-time costs. The learned policy does not publish or certify exact
answers; the conservative worker remains the default.
