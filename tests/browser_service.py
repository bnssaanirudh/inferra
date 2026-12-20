import hashlib,json,sqlite3,tempfile,threading,os,sys
from pathlib import Path
from playwright.sync_api import sync_playwright
from service.server import Config,create_server
with tempfile.TemporaryDirectory() as tmp:
 root=Path(tmp); source=root/'source.db'
 with sqlite3.connect(source) as c:
  c.executescript(Path('migrations/0001_init.sql').read_text())
  c.execute("INSERT INTO revisions(document_id,version,accepted_watermark,source_timestamp,content,content_hash,tombstone,extractor_version,request_fingerprint) VALUES ('doc-1',1,1,'2026-01-01T00:00:00Z','123.45',?,0,'fixture','fixture')",(hashlib.sha256(b'123.45').hexdigest(),))
 token='local-test-'+'a'*40
 cfg=Config([dict(tenant_id='demo',token_sha256=hashlib.sha256(token.encode()).hexdigest(),source=str(source),catalog=str(root/'catalog.db'),vectors=str(root/'vectors.db'),watches=str(root/'watches.db'))])
 server=create_server(cfg,0); thread=threading.Thread(target=server.serve_forever,daemon=True); thread.start()
 try:
  with sync_playwright() as p:
   browser=p.chromium.launch(headless=True)
   page=browser.new_page(viewport={'width':1440,'height':900}); errors=[]
   page.on('pageerror',lambda e: errors.append(str(e)))
   page.goto(f'http://127.0.0.1:{server.server_port}'); page.locator('#token').fill(token); page.locator('#loginForm button').click(); page.wait_for_function("document.querySelector('#connectionStatus').textContent === 'Connected'",timeout=5000)
   page.locator('[data-view="admin"]').click(); page.locator('#executeAdmin').click(); page.wait_for_function("document.querySelector('#message').textContent === 'Operation completed.'",timeout=5000)
   page.locator('#adminAction').select_option('/api/annotate'); page.locator('#adminInput').fill(json.dumps(dict(schema_id='filing',schema_version=1,document_id='doc-1',document_version=1,facts=[dict(field='revenue',status='known',value='123.45',unit='USD',span=[0,6])]))); page.locator('#executeAdmin').click(); page.wait_for_function("document.querySelector('#annotationWatermark').textContent === '1'",timeout=5000)
   page.locator('[data-view="query"]').click(); page.locator('#queryExample').click(); page.locator('#executeQuery').click(); page.wait_for_function("document.querySelector('#queryResult').textContent.includes('123.45')",timeout=5000)
   page.locator('[data-view="overview"]').click(); page.screenshot(path=str(root/'dashboard.png')); page.set_viewport_size({'width':390,'height':844}); page.screenshot(path=str(root/'mobile.png')); assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'); assert not errors,errors
   browser.close(); print('Browser: token, schema, annotation, evidence query, desktop/mobile layouts passed')
 finally:
  server.shutdown(); server.server_close(); thread.join(3)
