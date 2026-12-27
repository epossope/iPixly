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
 const c=[{asset_id:2,rel_path:'imported/SYNTH_RAW.DNG',browse_session:null,size:1234,reason:'screenshot_metadata',group:null,score:null},{asset_id:2,rel_path:'imported/SYNTH_RAW.DNG',browse_session:null,size:1234,reason:'small_file',group:null,score:null},{asset_id:3,rel_path:'imported/SYNTH_OLD.JPG',browse_session:null,size:1234,reason:'blur_hint',group:null,score:.1}];
 const wifiStatus=()=>{const mode=window.__mock.cleanupWifi;const card=(id,archive,state)=>({id,label:'Synthetic iPhone',archive,enabled:true,phase:state==='parked'?'paused':'saving',detail:null,last_sync:null,queued:4,queue_control:state==='active'?'running':'paused',pause_pending:state==='draining',pass_active:state!=='parked',active:state!=='parked'});return {available:true,can_enroll:false,reason:null,devices:mode?[card('cleanup-device','F:/synthetic-archive',mode),card('other-device','F:/other-archive','active')]:[]}};
 window.__TAURI_INTERNALS__.invoke=async(cmd,args={})=>{
   if(cmd==='apple_auto_status')return wifiStatus()
   if(cmd==='apple_auto_pause'){window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;window.__mock.pauseId=args.id;window.__mock.cleanupWifi='draining';return wifiStatus()}
   if(cmd==='get_manual_queue_summary'||cmd==='get_queue_summary'){const x=await base('get_queue_summary',args);return window.__mock.cleanupImport?{...x,total:1,queued:1}:x}
   if(cmd==='cleanup_start'){window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;stopped=false;return {token:++token}}
   if(cmd==='cleanup_poll'&&window.__mock.cleanupDuplicateGroups){const rows=[{asset_id:2,rel_path:'imported/SYNTH_RAW.DNG',browse_session:null,size:1234,reason:'duplicate',group:'exact-sha',score:null},{asset_id:3,rel_path:'imported/SYNTH_OLD.JPG',browse_session:null,size:1234,reason:'duplicate',group:'exact-sha',score:null},{asset_id:2,rel_path:'imported/SYNTH_RAW.DNG',browse_session:null,size:1234,reason:'small_file',group:null,score:null},{asset_id:3,rel_path:'imported/SYNTH_OLD.JPG',browse_session:null,size:1234,reason:'small_file',group:null,score:null}];return {progress:{total:2,examined:2,hashed:2,hashed_bytes:2468,decoded:2,decode_skipped:0,skipped:0,result_count:4,limited:false,done:true,cancelled:false},candidates:args.offset?[]:rows,next:4}}
   if(cmd==='cleanup_poll'&&window.__mock.cleanupSimilar){const rows=[{asset_id:2,rel_path:'imported/SYNTH_RAW.DNG',browse_session:null,size:1234,reason:'similar_hint',group:'similar-1',score:null},{asset_id:3,rel_path:'imported/SYNTH_OLD.JPG',browse_session:null,size:1234,reason:'similar_hint',group:'similar-1',score:3}];return {progress:{total:2,examined:2,hashed:0,hashed_bytes:0,decoded:2,decode_skipped:0,skipped:0,similar_checked:2,result_count:2,limited:false,done:true,cancelled:false},candidates:args.offset?[]:rows,next:2}}
   if(cmd==='cleanup_poll'&&window.__mock.cleanupLarge){const rows=Array.from({length:17},(_,i)=>({asset_id:100+i,rel_path:'imported/SYNTH_BATCH_'+i+'.JPG',browse_session:null,size:1234,reason:'screenshot_metadata',group:null,score:null}));return {progress:{total:17,examined:17,hashed:0,hashed_bytes:0,decoded:0,decode_skipped:0,skipped:0,result_count:17,limited:false,done:true,cancelled:false},candidates:args.offset?[]:rows,next:17}}
   if(cmd==='cleanup_poll')return {progress:{total:token===1?5:2,examined:2,hashed:2,hashed_bytes:2468,decoded:1,decode_skipped:1,skipped:0,result_count:3,limited:token===1,done:token!==1||stopped,cancelled:token===1&&stopped},candidates:args.offset?[]:c,next:3};
   if(cmd==='cleanup_cancel'){stopped=true;return}
   if(cmd==='cleanup_remove'){window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;window.__mock.removePayload=args;const partial=window.__mock.calls[cmd]===2;return {removed:partial?args.entries.slice(0,1):[],failed:args.entries.slice(partial?1:0).map(x=>({...x,error:'synthetic stale selection'})),quarantine_path:partial?'F:/synthetic-archive/.ifoto-trash':'',remaining_results:partial?1:3}}
   if(cmd==='archive_thumbnails'&&window.__mock.cleanupLarge){window.__mock.largeThumbSizes.push(args.entries.length);if(args.entries.length>8)throw Error('Backend limit exceeded');}
   if(cmd==='archive_thumbnails'&&token>0&&++thumbCalls===1){window.__mock.cleanupThumbRetry=true;return args.entries.map(()=>null)}
   if(cmd==='cleanup_trash_thumbnails'){window.__mock.trashPreviewIds=args.operationIds;return args.operationIds.map(()=> 'data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="#567"/></svg>'))}
   if(cmd==='cleanup_trash_list')return restored?[{operation_id:'synthetic-op-2',rel_path:'imported/SYNTH_OLD.JPG',size:567}]:[{operation_id:'synthetic-op',rel_path:'imported/SYNTH_RAW.DNG',size:1234},{operation_id:'synthetic-op-2',rel_path:'imported/SYNTH_OLD.JPG',size:567}];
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
 await wait("document.querySelector('.status-hint')?.innerText.includes('Завершите ручную очередь')");
 assert(await ev("!document.querySelector('.cleanup-grid .check').disabled"));
 assert(await ev("(()=>{const c=document.querySelector('.cleanup-grid .check'),t=c.closest('.card').getBoundingClientRect(),b=c.getBoundingClientRect();return Math.abs(b.width-24)<1&&Math.abs(b.height-24)<1&&Math.abs(b.top-t.top-6)<1&&Math.abs(t.right-b.right-6)<1&&getComputedStyle(c).borderRadius==='50%'})()"));
 await ev("document.querySelector('.cleanup-grid .check').click()");
 await wait("document.querySelector('.cleanup-head .danger-action')?.disabled===false");
 await ev("document.querySelector('.cleanup-head .danger-action').click()");
 await wait("document.querySelector('.notice[role=status]')?.innerText.includes('Завершите ручную очередь')");
 assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),0);
 assert(await ev("!document.querySelector('.confirm')&&document.querySelector('.queue-link')"));
 await ev("window.__mock.cleanupImport=false");
 await wait("!document.querySelector('.status-hint')?.innerText.includes('Завершите ручную очередь')&&!document.querySelector('.notice[role=status]')");
 await wait("document.querySelectorAll('.cleanup-grid .card.selected').length===1");
 // An independently active Wi-Fi pass can be parked without dropping the selection.
 await ev("window.__mock.cleanupWifi='active'");
 await wait("document.querySelector('.cleanup-panel .wifi-pause-action')");
 await ev("document.querySelector('.cleanup-panel .wifi-pause-action').click()");
 await wait("window.__mock.calls.apple_auto_pause===1&&document.querySelector('.status-hint')?.innerText.includes('Дождитесь сохранения текущего файла')");
 assert.equal(await ev("window.__mock.pauseId"),'cleanup-device','must pause only the binding for the chosen archive');
 await ev("document.querySelector('.cleanup-head .danger-action').click()");
 assert(await ev("!document.querySelector('.confirm')&&document.querySelectorAll('.cleanup-grid .card.selected').length===1"));
 assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),0);
 await ev("window.__mock.cleanupWifi='parked'");
 await wait("!document.querySelector('.cleanup-panel .wifi-pause-action')&&!document.querySelector('.status-hint')?.innerText.includes('Дождитесь сохранения текущего файла')&&!document.querySelector('.notice[role=status]')");
 assert(await ev("document.querySelectorAll('.cleanup-grid .card.selected').length===1"));
 assert.equal(await ev("window.__mock.calls.apple_auto_resume||0"),0,'pause stays explicitly parked');
 console.log('PASS scoped Wi-Fi pause, draining blocks deletion, parked retains selection');
 await ev("[...document.querySelectorAll('.cleanup-filters button')].find(x=>x.innerText.includes('Скриншоты')).click()");
 await wait("document.querySelectorAll('.cleanup-grid .card').length===1&&document.querySelector('.cleanup-grid .card.selected')");
 const enabled=await ev("!document.querySelector('.cleanup-head .danger-action').disabled");
 assert.equal(enabled,true,"completed analysis, idle queue must allow reversible move");
 if(enabled){
   await ev("document.querySelector('.cleanup-head .danger-action').click()");
   await wait("document.querySelector('.cleanup-dialog[open] .confirm')");
   assert(await ev("(()=>{const b=document.querySelector('.cleanup-dialog').getBoundingClientRect();return Math.abs(b.x+b.width/2-innerWidth/2)<3&&Math.abs(b.y+b.height/2-innerHeight/2)<3&&b.width<=360})()"),'compact centered modal');
   await ev("document.querySelector('.confirm .subtle').click()");
   assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),0);
   await ev("document.querySelector('.cleanup-head .danger-action').click()");
   await ev("document.querySelector('.confirm .danger-action').click()");
   await wait("window.__mock.calls.cleanup_remove===1 && !document.querySelector('.cleanup-dialog').open");
   assert(await ev("window.__mock.removePayload.confirm===true&&window.__mock.removePayload.entries.length===1"));
   await wait("document.querySelectorAll('.cleanup-grid .card').length===1&&document.querySelectorAll('.cleanup-grid .card.selected').length===1");
   assert.equal(await ev("window.__mock.calls.cleanup_start"),1);
   assert(await ev("document.querySelector('.cleanup-panel').innerText.includes('Не перемещено: 1')"));
   await ev("[...document.querySelectorAll('.cleanup-filters button')].find(x=>x.innerText.startsWith('Все')).click()");
   await wait("document.querySelectorAll('.cleanup-grid .card').length===2");
   await ev("document.querySelector('.cleanup-head .subtle').click()");
   await dragPair(call,ev,'.cleanup-grid .card[data-drag-select]','.cleanup-grid .card.selected');
   await ev("document.querySelector('.cleanup-head .danger-action').click()");
   await ev("document.querySelector('.confirm .danger-action').click()");
   await wait("window.__mock.calls.cleanup_remove===2&&!document.querySelector('.cleanup-dialog').open");
   assert(await ev("window.__mock.removePayload.entries.length===2"));
   await wait("document.querySelectorAll('.cleanup-grid .card').length===1&&document.querySelectorAll('.cleanup-grid .card.selected').length===1");
   assert.equal(await ev("window.__mock.calls.cleanup_start"),1);
   assert(await ev("document.querySelector('.cleanup-panel').innerText.includes('Перемещено: 1')&&document.querySelector('.cleanup-panel').innerText.includes('Не перемещено: 1')"));
   console.log('PASS partial removal preserves analysis, filter and failed selection');
   await ev("document.querySelector('.cleanup-head button[title=\"Корзина iPixly\"]').click()");
   await wait("document.querySelectorAll('.trash-grid img').length===2");
   assert(await ev("window.__mock.trashPreviewIds.length===2&&window.__mock.trashPreviewIds.every(id=>id.startsWith('synthetic-op'))"));
   assert(await ev("(()=>{const c=document.querySelector('.trash-grid .check'),b=c.getBoundingClientRect(),t=c.closest('.card').getBoundingClientRect();return Math.abs(b.width-24)<1&&Math.abs(b.height-24)<1&&Math.abs(t.right-b.right-6)<1&&getComputedStyle(c).borderRadius==='50%'})()"));
   assert(await ev("!document.querySelector('.cleanup-scroll')&&!document.querySelector('.cleanup-filters')"));
   await dragPair(call,ev,'.trash-grid .card[data-drag-select]','.trash-grid .card.selected');
   await ev("document.querySelectorAll('.trash-grid .check')[1].click()");

   await ev("document.querySelector('.trash-head .danger-action').click()");
   await wait("document.querySelector('.cleanup-dialog[open] .confirm')");
   await ev("document.querySelector('.cleanup-dialog[open] .confirm button').click()");
   assert.equal(await ev("window.__mock.calls.cleanup_purge_commit||0"),0);
   await ev("document.querySelector('.trash-head .danger-action').click()");
   await wait("document.querySelector('.cleanup-dialog[open] .confirm .danger-action')");
   await ev("document.querySelector('.cleanup-dialog[open] .confirm .danger-action').click()");
   await wait("window.__mock.calls.cleanup_purge_commit===1 && document.querySelector('.trash-grid .check')&&!document.querySelector('.trash-grid .check').disabled");
   assert(await ev("window.__mock.purgeCommit.confirm===true && window.__mock.purgeCommit.token===731 && window.__mock.purgePrepare.operationIds[0]==='synthetic-op'"));
   assert(await ev("document.querySelector('.trash-grid .card.selected')"));

   await ev("[...document.querySelectorAll('.cleanup-head button')].find(x=>x.innerText.startsWith('Восстановить')).click()");
   await wait("document.querySelector('.cleanup-dialog[open] .confirm')");
   await ev("document.querySelector('.cleanup-dialog[open] .confirm .subtle').click()");
   assert.equal(await ev("window.__mock.calls.cleanup_restore||0"),0);
   await ev("[...document.querySelectorAll('.cleanup-head button')].find(x=>x.innerText.startsWith('Восстановить')).click()");
   await ev("document.querySelector('.cleanup-dialog[open] .confirm .primary').click()");
   await wait("window.__mock.calls.cleanup_restore===1&&document.querySelectorAll('.trash-grid .card').length===1&&!document.querySelector('.trash-grid .card.selected')");
   assert(await ev("window.__mock.restorePayload.confirm===true&&window.__mock.restorePayload.operationIds[0]==='synthetic-op'"));
   assert(await ev("!document.querySelector('.cleanup-scroll')&&document.querySelector('.cleanup-panel').innerText.includes('Восстановлено: 1')"));
   await ev("document.querySelector('.cleanup-head .icon-action').click()");
   await wait("document.querySelector('.cleanup-filters')&&!document.querySelector('.trash-panel')");
 }else{
   assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),0);
   await ev("document.querySelector('.cleanup-head .primary').click()");
   await wait("document.querySelectorAll('.cleanup-grid .card').length===2");
   assert.equal(await ev("document.querySelectorAll('.cleanup-grid .card.selected').length"),0);
 }
 await ev("window.__mock.cleanupSimilar=true;document.querySelector('.cleanup-head .primary').click()");
 await wait("document.querySelectorAll('.cleanup-grid .card').length===2");
 await ev("[...document.querySelectorAll('.cleanup-filters button')].find(x=>x.innerText.includes('Похожие фото')).click()");
 await wait("document.querySelectorAll('.cleanup-grid .card').length===2&&!document.querySelector('.cleanup-grid .check')");
 assert(await ev("!document.querySelector('.cleanup-head .danger-action')&&!document.querySelector('.cleanup-grid [data-drag-select]')&&document.querySelector('.cleanup-scroll').innerText.includes('Группа 2')"));
 await wait("document.querySelectorAll('.cleanup-grid .photo img').length===2");
 await ev("document.querySelector('.cleanup-grid .photo').click()");
 await wait("document.querySelector('.photo-viewer')");
 await ev("document.querySelector('.viewer-back').click()");
 await wait("!document.querySelector('.photo-viewer')");
 await ev("window.__mock.cleanupSimilar=false");
 console.log('PASS similar grouped preview only, no cleanup selection');
 const beforeCopies=await ev("window.__mock.calls.cleanup_remove||0");
 await ev("window.__mock.cleanupDuplicateGroups=true;document.querySelector('.cleanup-head .primary').click()");
 await wait("document.querySelectorAll('.cleanup-grid .card').length===2&&!document.querySelector('.cleanup-grid .check').disabled");
 await ev("[...document.querySelectorAll('.cleanup-filters button')].find(x=>x.innerText.includes('Копии')).click()");
 await wait("document.querySelectorAll('.duplicate-group-title').length===1&&document.querySelectorAll('.keep-copy').length===2");
 assert(await ev("document.querySelector('.duplicate-group-title').innerText.includes('2')&&document.querySelectorAll('.duplicate-path').length===2"));
 await ev("document.querySelectorAll('.keep-copy')[0].click()");
 await wait("document.querySelectorAll('.cleanup-grid .card.selected').length===1&&document.querySelectorAll('.cleanup-grid .card')[1].classList.contains('selected')");
 // Across any filter the last exact copy is never selectable.
 await ev("[...document.querySelectorAll('.cleanup-filters button')].find(x=>x.innerText.includes('Качество')).click()");
 await wait("!document.querySelector('.keep-copy')&&document.querySelectorAll('.cleanup-grid .card').length===2");
 await ev("document.querySelectorAll('.cleanup-grid .check')[0].click()");
 await wait("document.querySelectorAll('.cleanup-grid .card.selected').length===1");
 assert(await ev("document.querySelector('.cleanup-panel').innerText.includes('Оставьте хотя бы одну копию')"));
 assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),beforeCopies);
 await ev("[...document.querySelectorAll('.cleanup-filters button')].find(x=>x.innerText.includes('Копии')).click()");
 await wait("document.querySelectorAll('.keep-copy').length===2");
 await ev("document.querySelectorAll('.keep-copy')[1].click()");
 await wait("document.querySelectorAll('.cleanup-grid .card')[0].classList.contains('selected')&&!document.querySelectorAll('.cleanup-grid .card')[1].classList.contains('selected')");
 if(enabled){await ev("document.querySelector('.cleanup-head .danger-action').click()");await wait("document.querySelector('.confirm')");await ev("document.querySelector('.confirm .subtle').click()");}
 assert.equal(await ev("window.__mock.calls.cleanup_remove||0"),beforeCopies);
 await ev("window.__mock.cleanupDuplicateGroups=false");
 console.log('PASS exact group review, explicit keeper changes selection only and last copy protected across filters');
 await ev("window.__mock.cleanupLarge=true;window.__mock.largeThumbSizes=[];document.querySelector('.cleanup-head .primary').click()");
 await wait("document.querySelectorAll('.cleanup-grid .card').length===17");
 await wait("document.querySelectorAll('.cleanup-grid .photo img').length===17");
 const sizes=await ev("window.__mock.largeThumbSizes");
 assert(sizes.every(n=>n>=1&&n<=8)&&sizes.length>=3,'cleanup preview batches must honor real backend limit');
 console.log('PASS cleanup preview 17 results in bounded batches: '+sizes.join(','));
 await ev("document.querySelector('.cleanup-head .icon-action').click()");
 await wait("document.querySelector('.archive-gallery')");
 assert.equal(errors.length,0);
 console.log('PASS cleanup compact header, unique cards, scoped previews, explicit selection, no auto-removal, stale selection cleared, partial result, restore confirmation and back; deletion enabled='+enabled);
}finally{if(ws)ws.close();chrome.kill();server.close()}