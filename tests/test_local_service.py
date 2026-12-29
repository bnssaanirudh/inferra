import hashlib
import json
import sqlite3
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/"tools"))
from service.server import Config, create_server


class ServiceTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        self.tokens={"alpha":"a"*48,"beta":"b"*48}
        self.tenants=[]
        for name in self.tokens:
            path=self.root/name
            path.mkdir()
            with sqlite3.connect(path/"source.db") as conn:
                conn.executescript((ROOT/"migrations/0001_init.sql").read_text())
                conn.execute("""INSERT INTO revisions(document_id,version,accepted_watermark,source_timestamp,
                  content,content_hash,tombstone,extractor_version,request_fingerprint)
                  VALUES (?,1,1,'2026-01-01T00:00:00Z','123',?,0,'test','test')""",
                  (name+"-doc",hashlib.sha256(b"123").hexdigest()))
            self.tenants.append({"tenant_id":name,"token_sha256":hashlib.sha256(self.tokens[name].encode()).hexdigest(),
               "source":str(path/"source.db"),"catalog":str(path/"catalog.db"),
               "vectors":str(path/"vectors.db"),"watches":str(path/"watches.db")})
        self.server=create_server(Config(self.tenants),port=0)
        thread=threading.Thread(target=self.server.serve_forever,daemon=True)
        thread.start()
        self.addCleanup(thread.join,3)
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.url=f"http://127.0.0.1:{self.server.server_port}"
        self.client=urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def req(self,path,token=None,payload=None,headers=None):
        h={} if headers is None else dict(headers)
        if token is not None:
            h["Authorization"]="Bearer "+token
        data=None
        if payload is not None:
            data=json.dumps(payload).encode()
            h["Content-Type"]="application/json"
        try:
            r=self.client.open(urllib.request.Request(self.url+path,data=data,headers=h),timeout=5)
        except urllib.error.HTTPError as exc:
            r=exc
        with r:
            body=r.read()
            return r.status,body,r.headers

    def body(self,path,token=None,payload=None):
        status,body,_=self.req(path,token,payload)
        return status,json.loads(body)

    def test_authentication_and_tenant_scope(self):
        self.assertEqual(self.body("/api/overview")[0],401)
        self.assertEqual(self.body("/api/overview","wrong")[0],401)
        for tenant,token in self.tokens.items():
            self.assertEqual(self.body("/api/schema",token,{"schema_id":"s","version":1,"fields":{"v":{"type":"integer"}}})[0],200)
            self.assertEqual(self.body("/api/annotate",token,{"schema_id":"s","schema_version":1,
                "document_id":tenant+"-doc","document_version":1,
                "facts":[{"field":"v","status":"known","value":123,"span":[0,3]}]})[0],200)
        query={"schema_id":"s","schema_version":1,"watermark":1,"annotation_watermark":1,
               "as_of":"2026-01-01","predicates":[{"field":"v","op":"eq","value":123}]}
        self.assertEqual(self.body("/api/query",self.tokens["alpha"],query)[1]["confirmed"],["alpha-doc"])
        self.assertEqual(self.body("/api/query",self.tokens["beta"],query)[1]["confirmed"],["beta-doc"])
        query["document_ids"]=["beta-doc"]
        self.assertEqual(self.body("/api/query",self.tokens["alpha"],query)[1]["confirmed"],[])
        status,_=self.body("/api/annotate",self.tokens["alpha"],{"schema_id":"s","schema_version":1,
            "document_id":"beta-doc","document_version":1,"facts":[]})
        self.assertEqual(status,422)

    def test_static_security_and_config_isolation(self):
        status,body,headers=self.req("/")
        self.assertEqual(status,200)
        self.assertIn(b"Inferra",body)
        self.assertIn("default-src 'self'",headers["Content-Security-Policy"])
        self.assertEqual(self.req("/api/overview",self.tokens["alpha"],headers={"Host":"attacker.invalid"})[0],400)
        shared=[self.tenants[0],{**self.tenants[1],"source":self.tenants[0]["source"]}]
        with self.assertRaises(ValueError):
            Config(shared)

    def test_watch_workflow_via_http(self):
        token=self.tokens["alpha"]
        self.body("/api/schema",token,{"schema_id":"s","version":1,"fields":{"v":{"type":"integer"}}})
        plan={"schema_id":"s","schema_version":1,"as_of":"2026-01-01",
               "predicates":[{"field":"v","op":"eq","value":123}]}
        self.assertEqual(self.body("/api/watch/register",token,{"watch_id":"w","plan":plan})[0],200)
        self.assertEqual(self.body("/api/watch/enqueue",token,{"watch_id":"w"})[0],200)
        self.assertEqual(self.body("/api/watch/run",token,{})[0],200)
        self.assertEqual(self.body("/api/watch/status",token,{"watch_id":"w"})[1]["qualification"],"needs_review")
        self.assertEqual(self.body("/api/watch/status",self.tokens["beta"],{"watch_id":"w"})[0],422)

    def test_provisioning_is_non_destructive(self):
        from service.provision import provision
        out=self.root/'provisioned'
        token=provision(self.tenants[0]['source'],out,'operator')
        config=json.loads((out/'config.json').read_text())
        self.assertNotIn(token,(out/'config.json').read_text())
        self.assertEqual(Config(config['tenants']).authenticate('Bearer '+token)['tenant_id'],'operator')
        self.assertEqual(out.stat().st_mode & 0o777,0o700)
        self.assertEqual((out/'config.json').stat().st_mode & 0o777,0o600)
        with self.assertRaises(FileExistsError):
            provision(self.tenants[0]['source'],out,'operator')
