"use strict";
const $ = id => document.getElementById(id);
let token = "", overview = null, selected = "overview", generation = 0;
const titles = {overview:"Overview",query:"Query & evidence",watches:"Saved watches",admin:"Catalog & vectors"};
function notice(message,error=false){
  const box=$("message");box.textContent=message;box.className=message?(error?"error":"success"):"";
}
function element(tag,text,cls=""){
  const el=document.createElement(tag);if(text!==undefined)el.textContent=String(text);if(cls)el.className=cls;return el;
}
async function api(path,payload){
  const current=generation;
  const response=await fetch(path,{method:payload===undefined?"GET":"POST",
    headers:{"Authorization":"Bearer "+token,...(payload===undefined?{}:{"Content-Type":"application/json"})},
    ...(payload===undefined?{}:{body:JSON.stringify(payload)}),cache:"no-store"});
  if(current!==generation)throw new Error("Session changed.");
  let result=await response.json();
  if(!response.ok)throw new Error(response.status===401?"Workspace token not accepted.":(result.error||"Request failed."));
  return result;
}
function show(view){
  selected=view;
  for(const name of Object.keys(titles))$(name+"View").hidden=name!==view;
  document.querySelectorAll(".nav").forEach(b=>b.classList.toggle("active",b.dataset.view===view));
  $("pageTitle").textContent=titles[view];
}
document.querySelectorAll(".nav").forEach(b=>b.addEventListener("click",()=>show(b.dataset.view)));
function disconnected(){
  generation++;token="";overview=null;$("loginPanel").hidden=false;$("workspace").hidden=true;
  $("sessionLabel").textContent="Not connected";$("connectionStatus").textContent="Disconnected";
  $("connectionStatus").classList.remove("online");$("disconnect").disabled=true;
  $("token").value="";["schemaRows","watchRows","jobRows","queryResult","adminResult","jobCounts"].forEach(id=>$(id).replaceChildren());
  ["queryInput","adminInput","watchInput"].forEach(id=>$(id).value="");notice("");
}
$("disconnect").addEventListener("click",disconnected);
$("loginForm").addEventListener("submit",async e=>{
  e.preventDefault();token=$("token").value.trim();generation++;$("token").value="";
  try{await refreshOverview();$("loginPanel").hidden=true;$("workspace").hidden=false;
    $("connectionStatus").textContent="Connected";$("connectionStatus").classList.add("online");
    $("disconnect").disabled=false;show("overview");loadExamples();notice("Connected to "+overview.tenant+".");
  }catch(error){disconnected();notice(error.message,true);}
});
function schema(){const s=overview?.schemas[0];return s?{schema_id:s.schema_id,schema_version:s.version}:{schema_id:"filing",schema_version:1};}
function planExample(){return {...schema(),as_of:"2026-01-01",predicates:[{field:"revenue",op:"gte",value:"100",unit:"USD"}]};}
const jsonText=value=>JSON.stringify(value,null,2);
function queryExample(){
  const action=$("queryAction").value;
  let value={...planExample(),watermark:overview?.source_watermark??0,annotation_watermark:overview?.annotation_watermark??0};
  if(action==="/api/plan")value={...schema(),text:"Find documents where revenue >= 100 USD as of 2026-01-01"};
  if(action==="/api/search/dense")value={model:"REPLACE_WITH_MODEL_FINGERPRINT",query_vector:[1,0],watermark:overview?.source_watermark??0,top_k:10};
  $("queryInput").value=jsonText(value);
}
function adminExample(){
  const action=$("adminAction").value;
  const values={
    "/api/schema":{schema_id:"filing",version:1,fields:{revenue:{type:"decimal",unit:"USD"},filing_date:{type:"date"}}},
    "/api/annotate":{...schema(),document_id:"REPLACE_WITH_DOCUMENT_ID",document_version:1,facts:[{field:"revenue",status:"known",value:"123.45",unit:"USD",span:[0,6]}]},
    "/api/vector/model":{repository:"REPLACE_WITH_MODEL_REPOSITORY",revision:"REPLACE_WITH_40_HEX_REVISION",dimension:2,pooling:"manual",normalization:"l2"},
    "/api/vector/put":{model:"REPLACE_WITH_MODEL_FINGERPRINT",document_id:"REPLACE_WITH_DOCUMENT_ID",version:1,vector:[1,0]}};
  $("adminInput").value=jsonText(values[action]);
}
function loadExamples(){queryExample();adminExample();$("watchInput").value=jsonText({watch_id:"reviewed-revenue",plan:planExample()});}
$("queryExample").addEventListener("click",queryExample);$("queryAction").addEventListener("change",queryExample);
$("adminExample").addEventListener("click",adminExample);$("adminAction").addEventListener("change",adminExample);
function renderRaw(target,result){
  const panel=$(target);panel.replaceChildren();
  if(result&&typeof result==="object"&&!Array.isArray(result)){
    const keys=["confirmed_count","unresolved_count","rejected_count","watermark","annotation_watermark","coverage","status","qualification","freshness","indexed_documents","live_documents"].filter(k=>result[k]!==undefined);
    if(keys.length){const dl=element("dl");for(const k of keys){dl.append(element("dt",k.replaceAll("_"," ")),element("dd",result[k]));}panel.append(dl);}
    if(result.evidence?.length){panel.append(element("h3","Source evidence"));
      for(const row of result.evidence.slice(0,20)){const p=element("article",undefined,"job");
        p.append(element("strong",row.document_id+" · v"+row.document_version),element("p",row.field+" = "+String(row.value)+(row.unit?" "+row.unit:"")),element("blockquote",row.quote));panel.append(p);}
    }
    if(result.hits?.length){panel.append(element("h3","Ranked results"));for(const h of result.hits){panel.append(element("p",h.document_id+" · version "+h.version+" · score "+Number(h.score).toFixed(4)));}}
  }
  const details=element("details");details.open=true;details.append(element("summary","Response JSON"),element("pre",jsonText(result)));panel.append(details);
}
async function refreshOverview(){
  const result=await api("/api/overview");overview=result;
  $("sessionLabel").textContent="Tenant: "+result.tenant;
  $("sourceWatermark").textContent=result.source_watermark;$("annotationWatermark").textContent=result.annotation_watermark;
  $("pendingJobs").textContent=result.job_counts.pending+result.job_counts.leased;$("schemaCount").textContent=result.schemas.length;
  const rows=$("schemaRows");rows.replaceChildren();$("emptySchemas").hidden=result.schemas.length>0;
  for(const schema of result.schemas){const tr=element("tr");tr.append(element("td",schema.schema_id),element("td",schema.version),element("td",schema.schema_hash.slice(0,20)+"…","mono"));rows.append(tr);}
  const jobs=$("jobCounts");jobs.replaceChildren();for(const [key,value] of Object.entries(result.job_counts)){const box=element("div",undefined,"job");box.append(element("span",key[0].toUpperCase()+key.slice(1)),element("strong",value));jobs.append(box);}
  renderWatches(result.watches);
}
function renderWatches(watches){
  const target=$("watchRows");target.replaceChildren();
  if(!watches.length){target.append(element("p","No watches registered."));return;}
  for(const watch of watches){
    const card=element("article",undefined,"watch");card.append(element("h3",watch.watch_id),element("span",watch.freshness,"chip"+(watch.freshness==="current"?"":" warning")),element("span",watch.qualification.replaceAll("_"," "),"chip"+(watch.qualification==="needs_review"?" warning":"")));
    card.append(element("p",watch.answer?watch.answer.confirmed_count+" confirmed · "+watch.answer.unresolved_count+" unresolved":"Not evaluated"));
    const button=element("button","Enqueue refresh","secondary");button.addEventListener("click",()=>perform(button,async()=>{await api("/api/watch/enqueue",{watch_id:watch.watch_id});await refreshOverview();notice("Refresh queued.");}));card.append(button);target.append(card);
  }
}
async function perform(button,task){
  button.disabled=true;notice("");
  try{await task();}catch(error){notice(error.message,true);}finally{button.disabled=false;}
}
$("reload").addEventListener("click",()=>perform($("reload"),async()=>{await refreshOverview();notice("Overview refreshed.");}));
$("executeQuery").addEventListener("click",()=>perform($("executeQuery"),async()=>{renderRaw("queryResult",await api($("queryAction").value,JSON.parse($("queryInput").value)));notice("Query completed.");}));
$("executeAdmin").addEventListener("click",()=>perform($("executeAdmin"),async()=>{renderRaw("adminResult",await api($("adminAction").value,JSON.parse($("adminInput").value)));await refreshOverview();notice("Operation completed.");}));
$("registerWatch").addEventListener("click",()=>perform($("registerWatch"),async()=>{await api("/api/watch/register",JSON.parse($("watchInput").value));await refreshOverview();notice("Watch registered.");}));
$("enqueueAll").addEventListener("click",()=>perform($("enqueueAll"),async()=>{await api("/api/watch/enqueue-all",{});await refreshOverview();notice("Refresh jobs queued.");}));
$("runWorker").addEventListener("click",()=>perform($("runWorker"),async()=>{const result=await api("/api/watch/run",{});await refreshOverview();renderRaw("jobRows",await api("/api/jobs"));notice(result?"Refresh job processed.":"No ready refresh jobs.");}));
$("refreshJobs").addEventListener("click",()=>perform($("refreshJobs"),async()=>renderRaw("jobRows",await api("/api/jobs"))));
