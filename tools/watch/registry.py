"""Durable conservative refresh queue for exact reviewed-document watches.

A trusted local worker refreshes the whole registered plan at frozen document and
annotation clocks. Incomplete knowledge remains explicitly unresolved.
"""
from __future__ import annotations

import json
import sqlite3
import time
import uuid
from pathlib import Path

from generic.catalog import canonical, integer, nonempty, transaction


class WatchRegistry:
    def __init__(self,catalog,path:Path,*,clock=time.time,max_attempts=5):
        self.catalog=catalog
        self.clock=clock
        self.max_attempts=integer(max_attempts,"max attempts",1)
        if self.max_attempts>20:
            raise ValueError("max attempts exceeds limit")
        path=Path(path).resolve()
        source_path=Path(catalog.source.execute("PRAGMA database_list").fetchone()["file"]).resolve()
        catalog_path=Path(catalog.db.execute("PRAGMA database_list").fetchone()["file"]).resolve()
        if path in (source_path,catalog_path):
            raise ValueError("watch requires distinct database")
        self.db=sqlite3.connect(path,isolation_level=None)
        self.db.row_factory=sqlite3.Row
        self.db.execute("PRAGMA foreign_keys=ON")
        self.db.executescript("""
            CREATE TABLE IF NOT EXISTS watch_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS watches(watch_id TEXT PRIMARY KEY,plan_json TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS jobs(
               job_id INTEGER PRIMARY KEY AUTOINCREMENT,watch_id TEXT NOT NULL REFERENCES watches(watch_id),
               w INTEGER NOT NULL,a INTEGER NOT NULL,state TEXT NOT NULL,attempts INTEGER NOT NULL DEFAULT 0,
               available_at REAL NOT NULL,lease_until REAL,lease_token TEXT,last_error TEXT,
               UNIQUE(watch_id,w,a));
            CREATE INDEX IF NOT EXISTS jobs_ready ON jobs(state,available_at,job_id);
            CREATE TABLE IF NOT EXISTS published(
               watch_id TEXT PRIMARY KEY REFERENCES watches(watch_id),w INTEGER NOT NULL,a INTEGER NOT NULL,
               answer_json TEXT NOT NULL);
        """)
        with transaction(self.db,True):
            binding=canonical([str(source_path),str(catalog_path)])
            row=self.db.execute("SELECT value FROM watch_meta WHERE key='binding'").fetchone()
            if row and row["value"]!=binding:
                raise ValueError("watch database cannot be rebound")
            self.db.execute("INSERT OR IGNORE INTO watch_meta VALUES('binding',?)",(binding,))

    def close(self):
        self.db.close()

    def clocks(self):
        # Both append-only clocks are frozen explicitly for each enqueue.
        return self.catalog._source_watermark(),self.catalog.annotation_watermark()

    def _plan(self,watch):
        row=self.db.execute("SELECT plan_json FROM watches WHERE watch_id=?",(watch,)).fetchone()
        if not row:
            raise ValueError("unknown watch")
        return json.loads(row["plan_json"])

    def register(self,watch,plan):
        nonempty(watch,"watch id")
        if not isinstance(plan,dict) or set(plan)-{"schema_id","schema_version","as_of","predicates","document_ids"}:
            raise ValueError("invalid immutable watch plan")
        w,a=self.clocks()
        self.catalog.query(**plan,watermark=w,annotation_watermark=a)  # fail closed before registration
        payload=canonical(plan)
        with transaction(self.db,True):
            row=self.db.execute("SELECT plan_json FROM watches WHERE watch_id=?",(watch,)).fetchone()
            if row:
                if row["plan_json"]!=payload:
                    raise ValueError("watch plans are immutable; register a new id")
                return False
            self.db.execute("INSERT INTO watches VALUES(?,?)",(watch,payload))
            return True

    def enqueue(self,watch):
        self._plan(watch)
        w,a=self.clocks()
        with transaction(self.db,True):
            row=self.db.execute("SELECT job_id FROM jobs WHERE watch_id=? AND w=? AND a=?",(watch,w,a)).fetchone()
            if row:
                return row[0]
            outstanding=self.db.execute("SELECT COUNT(*) FROM jobs WHERE state IN ('pending','leased')").fetchone()[0]
            if outstanding>=10000:
                raise ValueError("queue capacity exceeded")
            return self.db.execute("""INSERT INTO jobs(watch_id,w,a,state,available_at)
                VALUES(?,?,?,'pending',?)""",(watch,w,a,self.clock())).lastrowid

    def enqueue_all(self):
        return [self.enqueue(row[0]) for row in self.db.execute("SELECT watch_id FROM watches ORDER BY watch_id").fetchall()]

    def claim(self,lease_seconds=60):
        integer(lease_seconds,"lease seconds",1)
        if lease_seconds>3600:
            raise ValueError("lease exceeds one hour")
        now=self.clock()
        with transaction(self.db,True):
            self.db.execute("""UPDATE jobs SET state='dead',last_error='lease expired after final attempt',lease_token=NULL
                WHERE state='leased' AND lease_until<=? AND attempts>=?""",(now,self.max_attempts))
            row=self.db.execute("""SELECT job_id FROM jobs WHERE attempts<? AND
                ((state='pending' AND available_at<=?) OR (state='leased' AND lease_until<=?))
                ORDER BY job_id LIMIT 1""",(self.max_attempts,now,now)).fetchone()
            if row is None:
                return None
            token=uuid.uuid4().hex
            self.db.execute("""UPDATE jobs SET state='leased',attempts=attempts+1,lease_until=?,lease_token=?
                WHERE job_id=?""",(now+lease_seconds,token,row["job_id"]))
            return dict(self.db.execute("SELECT * FROM jobs WHERE job_id=?",(row["job_id"],)).fetchone())

    def _leased(self,job):
        row=self.db.execute("SELECT * FROM jobs WHERE job_id=?",(job["job_id"],)).fetchone()
        if not row or row["state"]!="leased" or row["lease_token"]!=job["lease_token"] or row["lease_until"]<=self.clock():
            raise ValueError("expired or invalid lease token")
        return row

    def complete(self,job,answer):
        """Internal trusted worker publication; external clients cannot submit answers."""
        with transaction(self.db,True):
            row=self._leased(job)
            if (answer["watermark"],answer["annotation_watermark"])!=(row["w"],row["a"]):
                raise ValueError("answer target clocks do not match job")
            plan=self._plan(row["watch_id"])
            if answer["schema_id"]!=plan["schema_id"] or answer["schema_version"]!=plan["schema_version"] or answer["as_of"]!=plan["as_of"]:
                raise ValueError("answer scope does not match plan")
            old=self.db.execute("SELECT w,a FROM published WHERE watch_id=?",(row["watch_id"],)).fetchone()
            if old is None or (row["w"]>=old["w"] and row["a"]>=old["a"]):
                self.db.execute("""INSERT INTO published VALUES(?,?,?,?) ON CONFLICT(watch_id)
                    DO UPDATE SET w=excluded.w,a=excluded.a,answer_json=excluded.answer_json""",
                    (row["watch_id"],row["w"],row["a"],canonical(answer)))
            self.db.execute("UPDATE jobs SET state='done',lease_token=NULL,lease_until=NULL,last_error=NULL WHERE job_id=?",(row["job_id"],))

    def fail(self,job,reason):
        # Persist a bounded code, not raw source content or stack trace.
        nonempty(reason,"failure reason")
        with transaction(self.db,True):
            row=self._leased(job)
            state="dead" if row["attempts"]>=self.max_attempts else "pending"
            self.db.execute("""UPDATE jobs SET state=?,lease_token=NULL,lease_until=NULL,last_error=?,available_at=?
                WHERE job_id=?""",(state,reason,self.clock()+min(60,2**row["attempts"]),row["job_id"]))

    def run_one(self,lease_seconds=300):
        job=self.claim(lease_seconds)
        if job is None:
            return None
        try:
            plan=self._plan(job["watch_id"])
            answer=self.catalog.query(**plan,watermark=job["w"],annotation_watermark=job["a"])
        except Exception as exc:
            self.fail(job,type(exc).__name__)
            return {"job_id":job["job_id"],"outcome":"failed"}
        self.complete(job,answer)
        return {"job_id":job["job_id"],"outcome":"published_or_superseded"}

    def status(self,watch):
        self._plan(watch)
        w,a=self.clocks()
        row=self.db.execute("SELECT * FROM published WHERE watch_id=?",(watch,)).fetchone()
        if row is None:
            return {"watch_id":watch,"freshness":"not_evaluated","qualification":"unqualified",
                    "current_watermark":w,"current_annotation_watermark":a,"answer":None}
        answer=json.loads(row["answer_json"])
        current=(row["w"],row["a"])==(w,a)
        return {"watch_id":watch,"freshness":"current" if current else "stale",
                "qualification":("needs_review" if answer["unresolved_count"] else
                                 "resolved_against_reviewed_annotations") if current else "unqualified",
                "current_watermark":w,"current_annotation_watermark":a,"answer":answer}

    def jobs(self):
        return [dict(row) for row in self.db.execute("""SELECT job_id,watch_id,w,a,state,attempts,last_error
                                                        FROM jobs ORDER BY job_id""")]
