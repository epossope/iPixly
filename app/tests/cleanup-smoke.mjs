import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
import {dragPair} from './drag-select-helper.mjs';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-collections.js'),'utf8')+`
;(function(){
 const base=window.__TAURI_INTERNALS__.invoke;let token=0,stopped=false,thumbCalls=0,restored=false;
 const c=[{asset_id:2,rel_path:'imported/SYNTH_RAW.DNG',browse_session:null,size:1234,reason:'duplicate',group:'synthetic-group',score:null},{asset_id:2,rel_path:'imported/SYNTH_RAW.DNG',browse_session:null,size:1234,reason:'small_file',group:null,score:null},{asset_id:3,rel_path:'imported/SYNTH_OLD.JPG',browse_session:null,size:1234,reason:'blur_hint',group:null,score:.1}];
 window.__TAURI_INTERNALS__.invoke=async(cmd,args={})=>{
   if(cmd==='get_queue_summary'&&window.__mock.cleanupImport){const x=await base(cmd,args);return {...x,total:1,queued:1}}
   if(cmd==='cleanup_start'){window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;stopped=false;return {token:++token}}
   if(cmd==='cleanup_poll')return {progress:{total:token===1?5:2,examined:2,hashed:2,hashed_bytes:2468,decoded:1,decode_skipped:1,skipped:0,result_count:3,limited:token===1,done:token!==1||stopped,cancelled:token===1&&stopped},candidates:args.offset?[]:c,next:3};
   if(cmd==='cleanup_cancel'){stopped=true;return}
   if(cmd==='cleanup_remove'){window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;window.__mock.removePayload=args;const partial=window.__mock.calls[cmd]===2;return {removed:partial?args.entries.slice(0,1):[],failed:args.entries.slice(partial?1:0).map(x=>({...x,error:'synthetic stale selection'})),quarantine_path:partial?'F:/synthetic-archive/.ifoto-trash':''}}
   if(cmd==='archive_thumbnails'&&token>0&&++thumbCalls===1){window.__mock.cleanupThumbRetry=true;return args.entries.map(()=>null)}
   if(cmd==='cleanup_trash_list')return restored?[]:[{operation_id:'synthetic-op',rel_path:'imported/SYNTH_RAW.DNG',size:1234},{operation_id:'synthetic-op-2',rel_path:'imported/SYNTH_OLD.JPG',size:567}];
   if(cmd==='cleanup_purge_prepare'){window.__mock.purgePrepare=args;return {token:731,count:1,files:1,bytes:1234}}
   if(cmd==='cleanup_purge_commit'){window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;window.__mock.purgeCommit=args;return {purged:[],failed:[{operation_id:'synthetic-op',error:'synthetic refusal'}],bytes:0}}
   if(cmd==='cleanup_restore'){window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;window.__mock.restorePayload=args;restored=true;return {restored:args.operationIds,failed:[]}}
   return base(cmd,args)
 }
})()
`;
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'cleanup-'));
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
 await call('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/'});
 await wait("document.querySelector('.archive-gallery')&&document.querySelector('.cleanup-action')");
 await ev("document.querySelector('.cleanup-action').click()");
 await wait("document.querySelector('.cleanup-panel')&&document.querySelector('.cleanup-head')");
 assert(await ev("document.querySelector('.cleanup-head').getBoundingClientRect().height<=48"));
 await ev("document.querySelector('.cleanup-head .primary').click()");
 await wait("document.querySelectorAll('.cleanup-grid .card').length===2");
 await ev("[...document.querySelectorAll('.cleanup-head button')].find(x=>x.innerText==='Остановить').click()");
 await wait("document.querySelector('.progress-row').innerText.includes('Остановлено')&&!document.querySelector('.cleanup-grid .check').disabled");
 await wait("document.querySelectorAll('.cleanup-grid .photo img').length===2");
 assert(await ev("window.__mock.cleanupThumbRetry===true"));
 async function shot(name){const file=path.join(profile,name+'.png');fs.writeFileSync(file,Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));return file}
 const shots=[await shot('cleanup-wide')];
 await ev("document.querySelector('.sidebar-theme').click()");await sleep(150);
 await call('Emulation.setDeviceMetricsOverride',{width:940,height:720,deviceScaleFactor:1,mobile:false});await sleep(150);
 assert(await ev("document.querySelector('.cleanup-scroll').getBoundingClientRect().width>500"));
 shots.push(await shot('cleanup-narrow-alt-theme'));
 await call('Emulation.setDeviceMetricsOverride',{width:1360,height:880,deviceScaleFactor:1,mobile:false});await ev("document.querySelector('.sidebar-theme').click()");
 console.log('CLEANUP_SCREENSHOTS',...shots);
 assert.equal(await ev("document.querySelectorAll('.cleanup-grid .card.selected').length"),0);
 assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),0);
 await ev("window.__mock.cleanupImport=true");
 await wait("document.querySelector('.status-hint')?.innerText.includes('Завершите импорт или приём по Wi-Fi')");
 assert(await ev("!document.querySelector('.cleanup-grid .check').disabled"));
 await ev("document.querySelector('.cleanup-grid .check').click()");
 await wait("document.querySelector('.cleanup-head .danger-action')?.disabled===true");
 await ev("window.__mock.cleanupImport=false");
 await wait("document.querySelector('.cleanup-head .danger-action')?.disabled===false");
 await wait("document.querySelectorAll('.cleanup-grid .card.selected').length===1");
 await ev("[...document.querySelectorAll('.cleanup-filters button')].find(x=>x.innerText.includes('Копии')).click()");
 await wait("document.querySelectorAll('.cleanup-grid .card').length===1&&document.querySelector('.cleanup-grid .card.selected')");
 const enabled=await ev("!document.querySelector('.cleanup-head .danger-action').disabled");
 if(enabled){
   await ev("document.querySelector('.cleanup-head .danger-action').click()");
   await wait("document.querySelector('.confirm')");
   await ev("document.querySelector('.confirm .subtle').click()");
   assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),0);
   await ev("document.querySelector('.cleanup-head .danger-action').click()");
   await ev("document.querySelector('.confirm .danger-action').click()");
   await wait("window.__mock.calls.cleanup_remove===1 && window.__mock.calls.cleanup_start===2");
   assert(await ev("window.__mock.removePayload.confirm===true&&window.__mock.removePayload.entries.length===1"));
   await wait("document.querySelectorAll('.cleanup-grid .card').length===2");
   assert.equal(await ev("document.querySelectorAll('.cleanup-grid .card.selected').length"),0);
   assert(await ev("document.querySelector('.cleanup-panel').innerText.includes('Не перемещено: 1')"));
   await dragPair(call,ev,'.cleanup-grid .card[data-drag-select]','.cleanup-grid .card.selected');
   await ev("document.querySelector('.cleanup-head .danger-action').click()");
   await ev("document.querySelector('.confirm .danger-action').click()");
   await wait("window.__mock.calls.cleanup_remove===2&&window.__mock.calls.cleanup_start===3");
   assert(await ev("window.__mock.removePayload.entries.length===2"));
   await wait("document.querySelectorAll('.cleanup-grid .card').length===2");
   assert(await ev("document.querySelector('.cleanup-panel').innerText.includes('Перемещено: 1')&&document.querySelector('.cleanup-panel').innerText.includes('Не перемещено: 1')"));
   assert.equal(await ev("document.querySelectorAll('.cleanup-grid .card.selected').length"),0);
   await ev("document.querySelector('.cleanup-head button[title=\"Корзина iPixly\"]').click()");
   await wait("document.querySelector('.trash-list input')");
   assert(await ev("!document.querySelector('.cleanup-grid')&&!document.querySelector('.cleanup-filters')"));
   await dragPair(call,ev,'.trash-list label[data-drag-select]','.trash-list label:has(input:checked)');
   await ev("document.querySelectorAll('.trash-list input')[1].click()");

   await ev("document.querySelector('.trash-head .danger-action').click()");
   await wait("document.querySelector('.trash-panel .confirm')");
   await ev("document.querySelector('.trash-panel .confirm button').click()");
   assert.equal(await ev("window.__mock.calls.cleanup_purge_commit||0"),0);
   await ev("document.querySelector('.trash-head .danger-action').click()");
   await wait("document.querySelector('.trash-panel .confirm .danger-action')");
   await ev("document.querySelector('.trash-panel .confirm .danger-action').click()");
   await wait("window.__mock.calls.cleanup_purge_commit===1 && document.querySelector('.trash-list input')&&!document.querySelector('.trash-list input').disabled");
   assert(await ev("window.__mock.purgeCommit.confirm===true && window.__mock.purgeCommit.token===731 && window.__mock.purgePrepare.operationIds[0]==='synthetic-op'"));
   await ev("document.querySelector('.trash-list input').click()");

   await ev("[...document.querySelectorAll('.cleanup-head button')].find(x=>x.innerText.startsWith('Восстановить')).click()");
   await wait("document.querySelector('.trash-panel .confirm')");
   await ev("document.querySelector('.trash-panel .confirm .subtle').click()");
   assert.equal(await ev("window.__mock.calls.cleanup_restore||0"),0);
   await ev("[...document.querySelectorAll('.cleanup-head button')].find(x=>x.innerText.startsWith('Восстановить')).click()");
   await ev("document.querySelector('.trash-panel .confirm .primary').click()");
   await wait("window.__mock.calls.cleanup_restore===1&&document.querySelector('.trash-empty')");
   assert(await ev("window.__mock.restorePayload.confirm===true&&window.__mock.restorePayload.operationIds[0]==='synthetic-op'"));
   assert(await ev("!document.querySelector('.cleanup-grid')&&document.querySelector('.cleanup-panel').innerText.includes('Восстановлено: 1')"));
   await ev("document.querySelector('.cleanup-head .icon-action').click()");
   await wait("document.querySelector('.cleanup-filters')&&!document.querySelector('.trash-panel')");
 }else{
   assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),0);
   await ev("document.querySelector('.cleanup-head .primary').click()");
   await wait("document.querySelectorAll('.cleanup-grid .card').length===2");
   assert.equal(await ev("document.querySelectorAll('.cleanup-grid .card.selected').length"),0);
 }
 await ev("document.querySelector('.cleanup-head .icon-action').click()");
 await wait("document.querySelector('.archive-gallery')");
 assert.equal(errors.length,0);
 console.log('PASS cleanup compact header, unique cards, scoped previews, explicit selection, no auto-removal, stale selection cleared, partial result, restore confirmation and back; deletion enabled='+enabled);
}finally{if(ws)ws.close();chrome.kill();server.close()}