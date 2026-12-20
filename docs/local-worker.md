# Automatic local watch refresh

The separate polling worker from v0.6 uses the same local configuration as the
dashboard. Run it in a second private terminal:

```bash
PYTHONPATH=tools python3 -m service.worker \
  --config local-workspace/tenant/config.json --interval 5 --max-jobs 32
```

Add `--once` to run one bounded polling pass. Each pass visits each explicitly
configured tenant and enqueues a refresh for each registered watch at current
source/annotation clocks. The registry's unique job key ensures repeated
polls at unchanged clocks do not create duplicate work. The worker runs at most
the specified job budget per tenant; pending jobs persist across restarts, and
lease fencing prevents out-of-date workers from publishing stale snapshots.
The dashboard displays stale/unqualified answers until refresh completes and
reports needs_review when the current reviewed annotations are incomplete.
The worker logs aggregate counts without source text or tokens.

This is a conservative polling reference, not event-driven incremental
invalidation, a production outbox, a learned risk policy or a distributed
scheduler. A slow tenant can delay the next polling pass. Dead jobs need
operator investigation; unchanged clocks do not create a replacement for the
same dead job automatically. Neither service should be exposed publicly.
