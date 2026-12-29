"""Localhost-only authenticated Inferra application reference.

Tenant identity derives solely from a high-entropy bearer token. Each tenant
uses a separate provisioned source DB and separate writable sidecar DBs.
"""
from __future__ import annotations
import argparse
import hashlib
import hmac
import json
import re
import sqlite3
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

from generic.catalog import GenericCatalog, nonempty
from retrieval.vector import ModelSpec, VectorCatalog
from watch.registry import WatchRegistry
from watch.planner import parse_request

STATIC=Path(__file__).resolve().parent/"static"
MAX_BODY=256*1024


class Config:
    def __init__(self,tenants):
        if not isinstance(tenants,list) or not 1<=len(tenants)<=100:
            raise ValueError("1..100 explicit tenants required")
        self.tenants=[]
        ids,tokens,paths,inodes=set(),set(),set(),set()
        for t in tenants:
            if not isinstance(t,dict) or set(t)!={"tenant_id","token_sha256","source","catalog","vectors","watches"}:
                raise ValueError("invalid tenant config")
            tenant=nonempty(t["tenant_id"],"tenant id")
            token=t["token_sha256"]
            if tenant in ids or not isinstance(token,str) or not re.fullmatch(r"[0-9a-f]{64}",token) or token in tokens:
                raise ValueError("tenant IDs and token digests must be distinct")
            ids.add(tenant)
            tokens.add(token)
            current={"tenant_id":tenant,"token_sha256":token}
            for key in ("source","catalog","vectors","watches"):
                p=Path(t[key]).resolve()
                if p in paths or (key=="source" and not p.is_file()) or not p.parent.is_dir():
                    raise ValueError("database paths must be distinct, provisioned and local")
                paths.add(p)
                if p.exists():
                    if not p.is_file():
                        raise ValueError("database path is not a regular file")
                    st=p.stat()
                    inode=(st.st_dev,st.st_ino)
                    if inode in inodes:
                        raise ValueError("shared database inode is forbidden")
                    inodes.add(inode)
                current[key]=p
            self.tenants.append(current)

    def authenticate(self,header):
        if not isinstance(header,str) or not header.startswith("Bearer "):
            return None
        token=header[7:]
        if not 32<=len(token)<=256 or not token.isascii():
            return None
        hashed=hashlib.sha256(token.encode()).hexdigest()
        result=None
        for tenant in self.tenants:
            if hmac.compare_digest(hashed,tenant["token_sha256"]):
                result=tenant
        return result


def dispatch(tenant,path,payload):
    with ExitStack() as stack:
        catalog=GenericCatalog(tenant["source"],tenant["catalog"])
        stack.callback(catalog.close)
        if path=="/api/schema":
            return {"schema_hash":catalog.register_schema(**payload)}
        if path=="/api/annotate":
            if "reviewer" in payload:
                raise ValueError("review actor is assigned by authenticated tenant")
            return {"annotation_watermark":catalog.annotate(**payload,reviewer=tenant["tenant_id"]+":operator")}
        if path=="/api/query":
            return catalog.query(**payload)
        if path=="/api/plan":
            if set(payload)!={"text","schema_id","schema_version"}:
                raise ValueError("plan input requires text, schema id and version")
            fields,_=catalog._schema(payload["schema_id"],payload["schema_version"])
            return parse_request(payload["text"],payload["schema_id"],payload["schema_version"],fields)
        if path in ("/api/vector/model","/api/vector/put","/api/search/dense"):
            vectors=VectorCatalog(tenant["source"],tenant["vectors"])
            stack.callback(vectors.close)
            if path=="/api/vector/model":
                return {"model_fingerprint":vectors.register_model(ModelSpec(**payload))}
            if path=="/api/vector/put":
                return {"inserted":vectors.put(**payload)}
            return vectors.search(**payload)
        watch=WatchRegistry(catalog,tenant["watches"])
        stack.callback(watch.close)
        if path=="/api/overview":
            w,a=watch.clocks()
            ids=[r[0] for r in watch.db.execute("SELECT watch_id FROM watches ORDER BY watch_id")]
            schemas=[dict(r) for r in catalog.db.execute("SELECT schema_id,version,schema_hash FROM schemas ORDER BY schema_id,version")]
            jobs=watch.jobs()
            return {"tenant":tenant["tenant_id"],"source_watermark":w,"annotation_watermark":a,
                    "schemas":schemas,"watches":[watch.status(i) for i in ids],
                    "job_counts":{s:sum(j["state"]==s for j in jobs) for s in ("pending","leased","done","dead")}}
        if path=="/api/jobs":
            return watch.jobs()
        if path=="/api/watch/register":
            return {"created":watch.register(payload["watch_id"],payload["plan"])}
        if path=="/api/watch/enqueue":
            return {"job_id":watch.enqueue(payload["watch_id"])}
        if path=="/api/watch/enqueue-all":
            return {"job_ids":watch.enqueue_all()}
        if path=="/api/watch/status":
            return watch.status(payload["watch_id"])
        if path=="/api/watch/run":
            return watch.run_one()
        raise ValueError("unknown endpoint")


GET_API={"/api/overview","/api/jobs"}
POST_API={"/api/schema","/api/annotate","/api/query","/api/plan","/api/vector/model","/api/vector/put",
          "/api/search/dense","/api/watch/register","/api/watch/enqueue","/api/watch/enqueue-all",
          "/api/watch/status","/api/watch/run"}


class Handler(BaseHTTPRequestHandler):
    server_version="InferraLocal"
    sys_version=""
    def setup(self):
        super().setup()
        self.connection.settimeout(10)

    def log_message(self,*args):
        # Do not write request URLs, payloads or authentication headers.
        pass

    def respond(self,status,body,mime="application/json; charset=utf-8"):
        self.send_response(status)
        self.send_header("Content-Type",mime)
        self.send_header("Content-Length",str(len(body)))
        self.send_header("Cache-Control","no-store")
        self.send_header("X-Content-Type-Options","nosniff")
        self.send_header("Referrer-Policy","no-referrer")
        self.send_header("Content-Security-Policy","default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass  # Browser disconnected before reading the response.

    def json(self,status,value):
        self.respond(status,json.dumps(value,ensure_ascii=False,allow_nan=False).encode())

    def host_ok(self):
        p=self.server.server_port
        if self.headers.get("Host") not in (f"127.0.0.1:{p}",f"localhost:{p}"):
            self.json(400,{"error":"invalid_host"})
            return False
        return True

    def do_GET(self):
        if not self.host_ok():
            return
        path=urlsplit(self.path).path
        files={"/":("index.html","text/html; charset=utf-8"),"/app.js":("app.js","text/javascript; charset=utf-8"),
               "/style.css":("style.css","text/css; charset=utf-8")}
        if path in files:
            name,mime=files[path]
            self.respond(200,(STATIC/name).read_bytes(),mime)
        elif path=="/health":
            self.json(200,{"status":"ok","scope":"local_reference_service"})
        elif path in GET_API:
            self.api(path,{})
        else:
            self.json(404,{"error":"not_found"})

    def do_POST(self):
        if not self.host_ok():
            return
        path=urlsplit(self.path).path
        if path not in POST_API:
            self.json(404,{"error":"not_found"})
            return
        tenant=self.server.config.authenticate(self.headers.get("Authorization"))
        if tenant is None:
            self.json(401,{"error":"unauthorized"})
            return
        try:
            if self.headers.get("Transfer-Encoding") or self.headers.get_content_type()!="application/json":
                raise ValueError("JSON content length required")
            length=int(self.headers.get("Content-Length","-1"))
            if not 0<=length<=MAX_BODY:
                self.json(413,{"error":"body_limit"})
                return
            data=json.loads(self.rfile.read(length))
            if not isinstance(data,dict):
                raise ValueError("JSON object required")
        except (ValueError,TypeError,UnicodeError):
            self.json(400,{"error":"invalid_request"})
            return
        self.api(path,data,tenant)

    def api(self,path,payload,tenant=None):
        tenant=tenant or self.server.config.authenticate(self.headers.get("Authorization"))
        if tenant is None:
            self.json(401,{"error":"unauthorized"})
            return
        try:
            result=dispatch(tenant,path,payload)
            self.json(200,result)
        except (ValueError,TypeError,KeyError):
            self.json(422,{"error":"invalid_operation_or_scope"})
        except sqlite3.Error:
            self.json(503,{"error":"database_unavailable"})


def create_server(config,port=8081):
    server=ThreadingHTTPServer(("127.0.0.1",port),Handler)
    server.config=config
    return server


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--config",type=Path,required=True)
    p.add_argument("--port",type=int,default=8081)
    args=p.parse_args()
    config=Config(json.loads(args.config.read_text())["tenants"])
    with create_server(config,args.port) as server:
        print(f"Inferra available on http://127.0.0.1:{server.server_port}",flush=True)
        server.serve_forever()


if __name__=="__main__":
    main()
