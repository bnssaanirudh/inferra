"""Measured independent SQL refresh policies; never use the engine's predicted answer."""
from __future__ import annotations

import time

from oracle import evaluate_query_sql_oracle


class BaselineRunner:
    """Compare refresh strategies on accepted events at identical snapshot watermarks.

    Latencies cover SQL refresh only, not Rust ingestion, IO, service/network, or
    end-to-end query latency. All policies start with independent SQL at W0.
    """

    def __init__(self, conn, queries: dict, initial_watermark: int):
        self.conn = conn
        self.queries = queries
        self.watermark = initial_watermark
        self.events = 0
        self.policies = ("full_refresh", "periodic_1", "periodic_10", "periodic_100", "citation_only")
        self.cache = {name: {} for name in self.policies}
        self.stats = {name: {key: 0 for key in (
            "refreshes", "checks", "result_misses", "provenance_misses",
            "stale_views", "unchanged_stale_views", "refresh_ns", "startup_ns")}
            for name in self.policies}
        for policy in self.policies:
            start = time.perf_counter_ns()
            self.cache[policy] = {qid: evaluate_query_sql_oracle(conn, q, initial_watermark)
                                  for qid, q in queries.items()}
            self.stats[policy]["startup_ns"] = time.perf_counter_ns() - start

    def observe(self, watermark: int, changed_doc: str) -> None:
        if watermark != self.watermark + 1:
            raise ValueError("baseline requires consecutive accepted watermarks; exclude retries")
        self.watermark = watermark
        self.events += 1
        for qid, query in self.queries.items():
            truth = None
            for policy in self.policies:
                cache = self.cache[policy]
                stats = self.stats[policy]
                cached = cache[qid]
                refresh = (policy == "full_refresh"
                           or (policy.startswith("periodic_") and self.events % int(policy.split("_")[1]) == 0)
                           or (policy == "citation_only" and any(
                               e["document_id"] == changed_doc for e in cached["evidence"])))
                if refresh:
                    start = time.perf_counter_ns()
                    cached = evaluate_query_sql_oracle(self.conn, query, watermark)
                    stats["refresh_ns"] += time.perf_counter_ns() - start
                    stats["refreshes"] += 1
                    cache[qid] = cached
                if policy == "full_refresh":
                    truth = cached
                stats["checks"] += 1
                stale = cached["watermark"] != watermark
                wrong_result = cached["result_hash"] != truth["result_hash"]
                wrong_provenance = cached["provenance_hash"] != truth["provenance_hash"]
                stats["stale_views"] += stale
                stats["result_misses"] += wrong_result
                stats["provenance_misses"] += wrong_provenance
                stats["unchanged_stale_views"] += stale and not wrong_result and not wrong_provenance

    def summary(self) -> dict:
        return {name: {**stat, "timing_scope": "independent_sql_refresh_only",
                       "accepted_events": self.events}
                for name, stat in self.stats.items()}
