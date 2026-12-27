import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=process.env.IPIXLY_TEST_DIST||path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-wifi-apple.js'),'utf8')+String.raw`
;(()=>{
 const original=window.__TAURI_INTERNALS__.invoke,m=window.__mock;
 const mode=location.search.slice(1),scope={binding_token:'a'.repeat(64),epoch:1},archive='F:/synthetic-archive';
 m.scope=scope;m.archive=archive;m.statusFlight=0;m.maxStatusFlight=0;m.statusCalls=0;m.actions=[];
 m.envelope={feature_enabled:true,target:{scope,archive,device_label:'iPhone Test'},status:{scope,phase:'disconnected',session:'none',enabled:false,paused:false,active:false,pause_pending:false,progress:null}};
 m.delayStatus=0;m.delayAction=0;m.background=[];
 window.__TAURI_INTERNALS__.invoke=async(cmd,args={})=>{
  if(cmd==='cloud_sync_status'){
   if(Object.keys(args).length)throw Error('status must have no args');
   m.statusCalls++;m.maxStatusFlight=Math.max(++m.statusFlight,m.maxStatusFlight);
   const frame=structuredClone(m.envelope),reject=m.rejectStatus,lag=m.delayStatus;
   try{
    if(lag)await new Promise(r=>setTimeout(r,lag));
    if(mode==='unsupported')throw 'Command cloud_sync_status not found';
    if(mode==='legacy')return {feature_enabled:false,target:null,status:null};
    if(mode==='provider-missing')return {feature_enabled:true,target:null,status:null,availability_reason:'provider_missing'};
    if(reject)throw Error('synthetic transient status error');
    return frame;
   }finally{m.statusFlight--}
  }
  if(cmd==='cloud_sync_queue')return structuredClone(m.background);
  if(cmd==='cloud_sync_connect'||cmd==='cloud_sync_action'){
   m.actions.push({cmd,args:structuredClone(args)});
   if(m.delayAction)await new Promise(r=>setTimeout(r,m.delayAction));
   if(m.rejectAction)throw Error('SYNTHETIC SECRET MUST NOT RENDER');
   return null;
  }
  if(cmd==='get_config')return {archive:m.archive,metadata_path:'F:/synthetic-meta',free_bytes:1e9,room:1e9,paused:false};
  if(cmd==='pick_folder')return 'J:/synthetic-other';
  if(cmd==='set_archive'){
   m.archive=args.path;
   const next={binding_token:'c'.repeat(64),epoch:2};
   m.envelope={feature_enabled:true,target:{scope:next,archive:m.archive,device_label:'iPhone Test B'},status:{scope:next,phase:'disconnected',session:'none',enabled:false,paused:false,active:false,pause_pending:false,progress:null}};
   return {archive:m.archive,metadata_path:'J:/synthetic-meta',free_bytes:1e9,room:1e9,paused:false};
  }
  return original(cmd,args)
 };
})();
`;
const server=http.createServer((req,res)=>{
 let pathname=new URL(req.url,'http://localhost').pathname;let name=pathname==='/'?'index.html':pathname.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'cloud-sync-host-'));
const chrome=spawn('C:/Program Files/Google/Chrome/Application/chrome.exe',['--headless=new','--disable-gpu','--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-component-update','--remote-debugging-port=0','--user-data-dir='+profile,'--window-size=1360,880','about:blank'],{windowsHide:true,stdio:'ignore'});
let ws;const sleep=ms=>new Promise(r=>setTimeout(r,ms));
try{
 const portFile=path.join(profile,'DevToolsActivePort');
 for(let i=0;i<100&&!fs.existsSync(portFile);i++)await sleep(100);
 const port=Number(fs.readFileSync(portFile,'utf8').split(/\r?\n/)[0]);
 const targets=await(await fetch('http://127.0.0.1:'+port+'/json',{signal:AbortSignal.timeout(5000)})).json();
 const target=targets.find(t=>t.type==='page');ws=new WebSocket(target.webSocketDebuggerUrl);
 await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j;setTimeout(()=>j(Error("CDP websocket timeout")),7000).unref()});
 let seq=0;const pending=new Map(),errors=[];
 ws.onmessage=e=>{const m=JSON.parse(e.data);if(m.id){const p=pending.get(m.id);pending.delete(m.id);m.error?p.reject(m.error):p.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails.text)};
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++seq;pending.set(id,{resolve,reject});setTimeout(()=>{if(pending.delete(id))reject(Error("CDP request timeout "+method))},10000).unref();ws.send(JSON.stringify({id,method,params}))});
 const ev=async expression=>(await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true})).result.value;
 const wait=async(expr,max=100)=>{for(let i=0;i<max;i++){if(await ev(expr))return;await sleep(100)}{console.log('TIMEOUT_DIAGNOSTIC',JSON.stringify(await ev('window.__mock')),errors);throw Error('timeout '+expr)}};

 await call('Runtime.enable');await call('Page.enable');
 const base='http://127.0.0.1:'+server.address().port+'/';
 const openWifi=async()=>{await wait("document.querySelector('[aria-label=\"Приём по Wi-Fi\"]')");await ev("document.querySelector('[aria-label=\"Приём по Wi-Fi\"]').click()");await wait("document.querySelector('.wifi-panel')")};
 const capture=async name=>fs.writeFileSync(path.join(profile,name+'.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 const counts=()=>ev("window.__mock.actions");
 for(const mode of ['legacy','unsupported','provider-missing']){
  await call('Page.navigate',{url:base+'?'+mode});await openWifi();
  await wait("document.querySelector('.cloud-check')?.innerText.includes('Подключение iCloud пока недоступно')&&!document.querySelector('.icloud-connect,.cloud-start,.cloud-sync-card')");
  const offCalls=await ev("window.__mock.statusCalls");
  assert(offCalls>=1);
  assert.equal((await counts()).length,0);
  await ev("document.querySelector('[aria-label=\"Медиатека\"]').click()");
  await openWifi();
  await wait("window.__mock.statusCalls>"+offCalls);
  assert(!await ev("document.querySelector('.icloud-connect,.cloud-start,.connection-dialog[open]')||window.__mock.calls.cloud_owner_begin||window.__mock.calls.cloud_owner_status"));
 }
 await call('Page.navigate',{url:base+'?native'});await openWifi();
 await wait("document.querySelector('.cloud-sync-card .primary:not(:disabled)')&&!document.querySelector('.icloud-connect')");
 assert(!await ev("window.__mock.calls.cloud_owner_begin||window.__mock.calls.cloud_owner_status"));
 const scope=await ev('window.__mock.scope');
 await capture('native-disconnected');
 const initial=await ev('window.__mock.statusCalls');
 await ev("window.__mock.delayAction=4500;document.querySelector('.cloud-sync-card .primary').click();document.querySelector('.cloud-sync-card .primary').click()");
 await wait("window.__mock.actions.length===1&&document.querySelector('.cloud-sync-card .primary').disabled");
 assert.deepEqual((await counts())[0],{cmd:'cloud_sync_connect',args:{scope,dark:true}});
 assert(!await ev("document.querySelector('.connection-dialog[open],.cloud-start,.cloud-owner')"));
 await ev("window.__mock.envelope.status.phase='authenticating';window.__mock.envelope.status.active=true");
 await sleep(2600);
 assert(await ev("window.__mock.statusCalls>"+(initial+1)),'Active native action receives status polls while awaiting command');
 await ev("Object.assign(window.__mock.envelope.status,{phase:'checking',session:'none',active:true})");
 await wait("document.querySelector('.cloud-status').innerText.includes('Сохраняем подключение')");
 await ev("Object.assign(window.__mock.envelope.status,{phase:'waiting',session:'authenticated',active:false,enabled:true})");
 await wait("document.querySelector('[aria-label=\"Проверить iCloud сейчас\"]:not(:disabled)')");
 assert.equal(await ev("window.__mock.maxStatusFlight"),1);
 await ev("window.__mock.delayAction=0;document.querySelector('[aria-label=\"Проверить iCloud сейчас\"]').click()");
 await wait("window.__mock.actions.length===2");
 assert.deepEqual((await counts())[1],{cmd:'cloud_sync_action',args:{action:{kind:'sync',scope}}});
 await ev("Object.assign(window.__mock.envelope.status,{phase:'syncing',active:true,progress_current:true,scan_kind:'full',progress:{library_count:5665,scanned_assets:4160,scanned_this_batch:64,resumed_from:4096,next_rank:4144,restarted:false,reached_provider_end:false,planned_resources:80,skipped_saved:20,deferred:2,deferred_unsupported:0,deferred_scope:1,deferred_unavailable:1,staged:12,committed:12,published_originals:4,content_aliases:5,recovered_receipts:3,failed:0,staged_bytes:1200000,committed_bytes:1200000,closed:false,enumeration_complete:false,failure:null}})");
 await wait("document.querySelector('.cloud-coverage')&&document.querySelector('.logical-count').innerText.replace(/\\s/g,' ').includes('4 144 из 5 665')");
 assert(await ev("document.querySelector('.resource-counts').innerText.includes('Новых: 4')&&document.querySelector('.resource-counts').innerText.includes('Без новой копии: 8')"));
 await capture('native-active');
 assert(await ev("!document.querySelector('.cloud-sync-card details')"));
 await ev("window.__mock.rejectStatus=true");
 await wait("document.querySelector('.cloud-status').textContent.includes('Статус пока недоступен')&&!document.querySelector('.icloud-connect')",150);
 assert(await ev("[...document.querySelectorAll('.cloud-actions button')].every(b=>b.disabled)"));
 await ev("window.__mock.rejectStatus=false");
 await wait("document.querySelector('.cloud-status').textContent.includes('Переносим')",150);
 await ev("window.__mock.savedEnvelope=structuredClone(window.__mock.envelope);window.__mock.envelope={feature_enabled:false,target:null,status:null}");
 await wait("document.querySelector('.cloud-status').textContent.includes('Статус пока недоступен')&&!document.querySelector('.icloud-connect')",150);
 await ev("window.__mock.envelope=window.__mock.savedEnvelope");
 await wait("document.querySelector('.cloud-status').textContent.includes('Переносим')",150);
 await ev("window.__mock.envelope={feature_enabled:true,target:null,status:null,target_reason:'binding_unavailable'}");
 await wait("document.querySelector('.cloud-status').innerText.includes('Подключение iCloud пока недоступно')",150);
 assert(await ev("document.querySelector('.cloud-archive').innerText.includes('F:/synthetic-archive')&&!document.querySelector('.cloud-sync-card').innerText.includes('не привязан')&&!document.querySelector('.icloud-connect')"));
 await ev("window.__mock.envelope=window.__mock.savedEnvelope");
 // Idle missing target refresh is 10s. Re-enter page to refresh immediately.
 await ev("document.querySelector('[aria-label=\"Медиатека\"]').click()");
 await openWifi();
 await wait("document.querySelector('.cloud-status').textContent.includes('Переносим')",150);
 // Native status request captures old archive; switch via normal Settings.
 await ev("window.__mock.delayStatus=1600");
 await wait("window.__mock.statusFlight===1",150);
 await ev("document.querySelector('[aria-label=\"Настройки\"]').click()");
 await wait("document.querySelector('.setting-path-row button')");
 await ev("document.querySelector('.setting-path-row button').click()");
 await wait("window.__mock.archive==='J:/synthetic-other'");
 await openWifi();
 assert(!await ev("document.querySelector('.cloud-archive')?.innerText.includes('F:/synthetic-archive')"));
 await wait("document.querySelector('.cloud-archive')?.innerText.includes('J:/synthetic-other')&&document.querySelector('.cloud-sync-card .primary:not(:disabled)')",200);
 assert.equal(await ev("window.__mock.maxStatusFlight"),1);
 assert(!await ev("document.querySelector('.icloud-connect')"));
 const next=await ev('window.__mock.envelope.target.scope');
 await ev("window.__mock.delayStatus=0;document.querySelector('.cloud-sync-card .primary').click()");
 await wait("window.__mock.actions.length===3");
 assert.deepEqual((await counts())[2],{cmd:'cloud_sync_connect',args:{scope:next,dark:true}});
 await ev("Object.assign(window.__mock.envelope.status,{phase:'reauthenticate',session:'expired',active:false})");
 await wait("document.querySelector('.cloud-sync-card .primary:not(:disabled)')?.innerText==='Войти снова'");
 await ev("document.querySelector('.cloud-sync-card .primary').click()");
 await wait("window.__mock.actions.length===4");
 assert.deepEqual((await counts())[3],{cmd:'cloud_sync_connect',args:{scope:next,dark:true}});
 await ev("Object.assign(window.__mock.envelope.status,{phase:'checking',session:'none',active:true})");
 await wait("document.querySelector('.cloud-status').innerText.includes('Сохраняем подключение')");
 await ev("Object.assign(window.__mock.envelope.status,{phase:'waiting',session:'authenticated',active:false,enabled:true})");
 await wait("document.querySelector('[aria-label=\"Отключить iCloud\"]:not(:disabled)')");
 await ev("document.querySelector('[aria-label=\"Отключить iCloud\"]').click()");
 await wait("document.querySelector('.disconnect-dialog[open]')");
 assert.equal((await counts()).length,4);
 await ev("document.querySelector('.disconnect-dialog .danger').click()");
 await wait("window.__mock.actions.length===5");
 assert.deepEqual((await counts())[4],{cmd:'cloud_sync_action',args:{action:{kind:'disconnect',scope:next}}});
 assert(!await ev("window.__mock.calls.cloud_owner_begin||window.__mock.calls.cloud_owner_status||window.__mock.calls.cloud_owner_cancel"));
 assert.equal(await ev("window.__mock.maxStatusFlight"),1);
 const another={binding_token:'d'.repeat(64),epoch:1};
 await ev("window.__mock.background="+JSON.stringify([[{scope:another,archive:'K:/iCloud fixture',device_label:'iCloud'},{scope:another,phase:'syncing',session:'authenticated',enabled:true,paused:false,active:true,pause_pending:false,progress:null}]]));
 await ev("document.querySelector('[aria-label=\"Очередь\"]').click()");
 await wait("document.querySelector('.background-cloud .queue-toggle:not(:disabled)')");
 assert(await ev("document.querySelector('.background-cloud').innerText.includes('K:/iCloud fixture')"));
 await ev("window.__mock.manualProgress={total:100,done:1,running:true};window.__mock.autoStatus={available:true,can_enroll:false,reason:null,devices:[{id:'wifi-b',label:'iPhone B',archive:'G:/trusted-wifi',enabled:true,active:true,pass_active:true,phase:'syncing',queue_control:'running',last_sync:null,detail:null,queued:6}]};window.__mock.emit('cloud:transfer',{archive:'K:/iCloud fixture',active:true})");
 await wait("document.querySelector('.mini-state')?.title.includes('USB / ПК · Wi-Fi · iCloud')");
 await wait("document.querySelector('[aria-label=\"Очередь iPhone по Wi-Fi\"]')?.textContent.includes('G:/trusted-wifi')");
 await capture('background-archive-queue');
 await ev("document.querySelector('.background-cloud .queue-toggle').click()");
 await wait("window.__mock.actions.length===6");
 assert.deepEqual((await counts())[5],{cmd:'cloud_sync_action',args:{action:{kind:'pause',scope:another}}});
 assert.equal(await ev("window.__mock.archive"),'J:/synthetic-other');
 assert.equal(errors.length,0);
 console.log('PASS actual Wi-Fi host: feature false/unsupported/provider missing fail closed, V4 only after explicit gate, no fallback on errors/feature flip, exact scoped native connect/reauth/action, serial active status, stale archive request discarded, disconnect confirmation; SCREENSHOTS '+profile);
}finally{ws?.close();chrome.kill();server.close()}
