import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
// Exercise the exact locked Tauri Windows drag injection, not a second approximation.
const lock=fs.readFileSync(path.resolve(root,'../../Cargo.lock'),'utf8');
const tauriVersion=lock.match(/\[\[package\]\]\s+name = "tauri"\s+version = "([^"]+)"/)?.[1];
assert(tauriVersion,'Locked Tauri version required');
const registry=path.join(process.env.CARGO_HOME||path.join(os.homedir(),'.cargo'),'registry','src');
const dragCandidates=fs.existsSync(registry)?fs.readdirSync(registry).map(x=>path.join(registry,x,'tauri-'+tauriVersion,'src','window','scripts','drag.js')).filter(x=>fs.existsSync(x)):[];
const dragPath=process.env.TAURI_DRAG_SCRIPT||dragCandidates[0];
assert(dragPath && fs.existsSync(dragPath),'Locked Tauri source drag.js required (cargo fetch or TAURI_DRAG_SCRIPT)');
const nativeDrag=fs.readFileSync(dragPath,'utf8').replace('__TEMPLATE_os_name__',JSON.stringify('windows'));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock.js'),'utf8')+`
;(()=>{const original=window.__TAURI_INTERNALS__.invoke;window.__mock.transientScanFails=0;
 let acknowledged=false,cancelled=false;const fixture={id:9001,state:'error',source:'apple_usb',transport:'apple_usb',rel_path:'imported/SYNTH_ERROR.JPG',expected_size:100,bytes_done:0,attempts:1,last_error:'Synthetic unavailable'};
 window.__TAURI_INTERNALS__.invoke=async(cmd,args)=>{if(cmd==='get_manual_queue_summary')cmd='get_queue_summary';if(cmd==='get_manual_jobs_page')cmd='get_jobs_page';if(cmd==='archive_completed_manual_jobs')cmd='archive_completed_jobs';if(cmd.startsWith('plugin:window|')){window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;return cmd.endsWith('is_maximized')?false:null}if(cmd==='usb_scan_poll'&&window.__mock.transientScanFails<2){window.__mock.transientScanFails++;throw Error('Synthetic transient USB startup')}
 if(cmd==='resume_queue'){window.__mock.resumeCommands=(window.__mock.resumeCommands??0)+1;window.__mock.resumeWaiting=true;await new Promise(r=>setTimeout(r,900));window.__mock.resumeWaiting=false;return original(cmd,args)}
 if(cmd==='cancel_queue'){window.__mock.calls.cancel_queue=(window.__mock.calls.cancel_queue??0)+1;await new Promise(r=>setTimeout(r,150));cancelled=true;return {cancelled:5190,archived_done:0,archived_errors:1}}
 if(cmd==='get_import_status'&&cancelled){return {total:0,done:0,imported:0,duplicates:0,failed:0,paused:false,running:false,errors:[]}}
 if(cmd==='get_queue_summary'&&cancelled){return {total:0,discovered:0,queued:0,copying:0,verifying:0,done:0,paused:0,error:0,source_unavailable:0,verified_bytes:0,known_total_bytes:0,unknown_sizes:0,archived_done:161,archived_errors:1,archived_cancelled:5190}}
 if(cmd==='get_jobs'&&cancelled){return []}
 if(cmd==='get_jobs_page'&&cancelled){return args.filter==='history'?{jobs:[{...fixture,id:2,state:'cancelled',rel_path:'imported/SYNTH_CANCELLED.JPG',last_error:null}],next:null}:{jobs:[],next:null}}
 if(cmd==='archive_completed_jobs'){window.__mock.calls.archive_completed_jobs=(window.__mock.calls.archive_completed_jobs??0)+1;acknowledged=true;return 161}
 if(cmd==='get_jobs_page'){window.__mock.calls.get_jobs_page=(window.__mock.calls.get_jobs_page??0)+1;window.__mock.lastQueueSource=args.source;return args.filter==='history'?(acknowledged?{jobs:[{...fixture,id:1,state:'done',rel_path:'imported/SYNTH_1.JPG',last_error:null,bytes_done:100}],next:null}:{jobs:[],next:null}):{jobs:[fixture],next:null}}
 if(cmd==='get_queue_summary'&&args?.source==='icloud'){return {total:3,done:2,discovered:0,queued:0,copying:0,verifying:0,paused:0,error:0,source_unavailable:1,verified_bytes:200,known_total_bytes:300,unknown_sizes:0,known_media_objects:2,known_media_done:1,known_media_files:3}}
 if(cmd==='get_queue_summary'&&acknowledged){const q=await original(cmd,args);return {...q,total:q.total-q.done,done:0,archived_done:161,error:1,paused:q.paused-1,verified_bytes:0,known_total_bytes:q.known_total_bytes-q.verified_bytes}}
 return original(cmd,args)};})();
`+nativeDrag;
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke');fs.mkdirSync(profiles,{recursive:true});const profile=fs.mkdtempSync(path.join(profiles,'queue-toggle-'));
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
 const wait=async(expr,max=100)=>{for(let i=0;i<max;i++){if(await ev(expr))return;await sleep(100)}{console.log('QUEUE_DIAGNOSTIC',JSON.stringify(await ev('({mock:window.__mock,mini:document.querySelector(".queue-mini")?.innerText,dialog:document.querySelector(".cancel-queue-dialog:not(.library-delete-dialog)")?.open})')));throw Error('timeout '+expr)}};
 await call('Runtime.enable');await call('Page.enable');
 await call('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/'});
 await wait("window.__mock.calls.usb_devices>0 && document.querySelector('[aria-label=\"iPhone по USB\"]')");
 assert.equal(await ev("window.__mock.calls.usb_scan_start ?? 0"),0);
 await ev("document.querySelector('[aria-label=\"iPhone по USB\"]').click()");
 await wait("window.__mock?.transientScanFails===1");
 assert(await ev("!document.querySelector('.persistent-usb').innerText.includes('Synthetic transient USB startup')"));
 await wait("document.querySelector('.usb-gallery') && document.querySelector('.photo-tile')",150);
 assert.equal(await ev("window.__mock.transientScanFails"),2);
 assert.equal(await ev("window.__mock.calls.usb_scan_start"),1);
 assert(await ev("!document.querySelector('.persistent-usb').innerText.includes('Synthetic transient USB startup')"));
 console.log('PASS transient USB scan polls recover without a new scan or warning');
 await wait("document.querySelector('.gallery-footer')?.innerText.includes('Список загружен') && document.querySelector('.gallery-footer')?.innerText.replace(/\\s/g,'').includes('5352объектов')",200);
 // Real Tauri injected handler receives mousedown on exact rendered targets.
 const mouse=async(selector,detail=1,button=0)=>ev(`document.querySelector(${JSON.stringify(selector)}).dispatchEvent(new MouseEvent('mousedown',{bubbles:true,composed:true,cancelable:true,button:${button},detail:${detail}}))`);
 const dragCount=()=>ev("window.__mock.calls['plugin:window|start_dragging']??0");
 const countBefore=await dragCount();
 for(const sel of ['.window-titlebar','.window-drag','.title-queue','.queue-mini','.mini-progress','.mini-state span','.mini-count','.mini-progress progress','.frame-brand'])await mouse(sel);
 assert.equal(await dragCount(),countBefore+9,'all noninteractive top-bar targets drag');
 await mouse('.mini-state span',2);assert.equal(await ev("window.__mock.calls['plugin:window|internal_toggle_maximize']??0"),1,'double click maximizes');
 await mouse('.mini-state span',1,2);
 for(const sel of ['.mini-title svg','.window-controls button svg','.brand-name-toggle img'])await mouse(sel);
 assert.equal(await dragCount(),countBefore+9,'interactive descendants and right click never drag');
 await ev("document.querySelector('.window-controls button').click()");assert.equal(await ev("window.__mock.calls['plugin:window|minimize']??0"),1);
 await ev("document.querySelector('.window-controls button:nth-child(2)').click()");assert.equal(await ev("window.__mock.calls['plugin:window|toggle_maximize']??0"),1);
 await ev("document.querySelector('.mini-title').click()");
 await wait("document.querySelector('.queue-panel') && document.querySelector('.big')?.innerText.replace(/\\s/g,'').includes('161из5352')");
 assert(await ev("document.querySelector('.object-count-note')?.innerText.includes('Объекты в очереди: неизвестно')"));
 assert(await ev("document.querySelector('.mini-count')?.innerText.includes('файлов')"));
 const tabs=await ev("Array.from(document.querySelectorAll('.source-tabs button'),b=>b.innerText)");
 assert.deepEqual(tabs,['Все','USB','Wi-Fi','iCloud']);
 for(const [label,source] of [['USB','usb'],['Wi-Fi','wifi'],['iCloud','icloud']]){
   await ev("[...document.querySelectorAll('.source-tabs button')].find(x=>x.innerText==="+JSON.stringify(label)+").click()");
   await wait("window.__mock.lastQueueSource==="+JSON.stringify(source));
   assert(await ev("!document.querySelector('.queue-lane[aria-label=\"Ручной импорт\"]')"));
   if(source==='icloud'){
     await wait("document.querySelector('.total-count .caption')?.innerText.includes('Объекты с готовыми заданиями')");
     assert(await ev("document.querySelector('.big')?.innerText.replace(/\\s/g,'').includes('1из2')"));
     assert(await ev("document.querySelector('.object-count-note')?.innerText.includes('Файлов готово: 2 из 3')"));
   }
 }
 await ev("document.querySelector('.source-tabs button').click()");
 await wait("window.__mock.lastQueueSource==='all'");
 console.log('PASS queue source selection travels through the IPC page and isolates the manual controls');
 const paused=await ev("({text:document.querySelector('.queue-panel').innerText,button:document.querySelector('.queue-toggle')?.getAttribute('aria-label'),count:document.querySelectorAll('.queue-toggle').length})");
 assert(paused.text.includes('На паузе'));assert(paused.text.replace(/\s/g,'').includes('5191'));assert.equal(paused.button,'Продолжить очередь');assert.equal(paused.count,1);
 assert(await ev("!document.querySelector('.queue-panel .rate')"));
 assert.equal(await ev("window.__mock.calls.resume_queue??0"),0,"restart never auto-resumes");
 console.log('REOPEN paused 161/5352, 5191 paused, no fake speed');
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.innerText.includes('iPhone')).click()");
 await wait("!document.querySelector('.persistent-usb').hidden");
 await ev("document.querySelector('.photo-check').click()");
 await ev("[...document.querySelectorAll('.selection-bar button')].find(x=>x.innerText==='Выбрать все').click()");
 await wait("document.querySelector('.selection-bar')?.innerText.replace(/\\s/g,'').includes('5352выбрано')");
 await ev("document.querySelector('.import-action').click()");
 await wait("document.querySelector('.enqueue-progress progress')?.value>0");
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.innerText.includes('Избранное')).click()");
 await wait("document.querySelector('.persistent-usb').hidden && document.querySelector('.queue-mini')?.innerText.includes('Подготовка очереди')");
 const prepare=await ev("({data:document.querySelector('.queue-mini').innerText,committed:window.__mock.committed??0})");assert.equal(prepare.committed,0);
 await wait("window.__mock.committed===5352");
 await sleep(300);
 assert(await ev("document.querySelector('.archive-gallery h1')?.innerText==='Избранное'"));
 assert.deepEqual(await ev("window.__mock.queued"),[5352]);
 console.log('NAVIGATION during prepare preserved active view and one 5352 request',JSON.stringify(prepare));
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.innerText.includes('Очередь')).click()");
 await wait("document.querySelector('.queue-panel')");
 // Capture a stale paused status read, then send one explicit resume despite rapid clicks.
 await ev("window.__mock.statusDelay=700;window.__mock.queueDelay=300");
 await wait("window.__mock.statusPending>0");
 await ev("(()=>{const b=document.querySelector('.queue-toggle');b.click();b.click();b.click()})()");
 await wait("window.__mock.resumeWaiting===true");
 assert(await ev("document.querySelector('.queue-toggle').disabled"));
 assert.equal(await ev("window.__mock.resumeCommands"),1);
 assert(await ev("document.body.innerText.includes('Продолжим после текущего файла')"));
 await wait("window.__mock.calls.resume_queue===1&&document.querySelector('.queue-toggle')?.getAttribute('aria-label')==='Приостановить очередь'&&!document.querySelector('.queue-toggle').disabled");
 assert.equal(await ev("window.__mock.calls.resume_queue"),1);
 assert(await ev("document.querySelector('.big')?.innerText.replace(/\\s/g,'').includes('161из5352')"));
 assert.equal(await ev("document.querySelectorAll('.queue-toggle').length"),1);
 // Details on demand: no raw path/attempts by default, expand exact row.
 assert(await ev("!document.querySelector('.job-detail')"));
 await ev("document.querySelector('.job-details-btn').click()");
 await wait("document.querySelector('.job-detail')?.innerText.includes('Попыток')");
 await ev("document.querySelector('.job-details-btn').click()");
 await wait("!document.querySelector('.job-detail')");
 // The compact header opens the journal. Source controls are kept in the queue.
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.innerText.includes('Избранное')).click()");
 await wait("document.querySelector('.archive-gallery')&&document.querySelector('.queue-mini')&&!document.querySelector('.queue-toggle')");
 await ev("document.querySelector('.mini-title').click()");
 await wait("document.querySelector('.queue-toggle')?.getAttribute('aria-label')==='Приостановить очередь'");
 await ev("(()=>{const b=document.querySelector('.queue-toggle');b.click();b.click();b.click()})()");
 await wait("window.__mock.calls.pause_queue===1&&document.querySelector('.queue-toggle')?.getAttribute('aria-label')==='Продолжить очередь'&&!document.querySelector('.queue-toggle').disabled");
 assert.equal(await ev("window.__mock.calls.pause_queue"),1);
 // A failed resume leaves paused authoritative state and offers no automatic retry.
 await ev("window.__mock.failResume=true;document.querySelector('.queue-toggle').click()");
 await wait("window.__mock.calls.resume_queue===2&&document.querySelector('.queue-lane [role=alert]')&&!document.querySelector('.queue-toggle').disabled");
 assert(await ev("document.querySelector('.queue-toggle').getAttribute('aria-label')==='Продолжить очередь'"));
 await sleep(1000);assert.equal(await ev("window.__mock.calls.resume_queue"),2);
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.innerText.includes('Очередь')).click()");
 await wait("document.querySelector('.queue-panel')");
 console.log('PASS global single queue toggle, stale poll ignored, double-click guarded, failed resume leaves pause');
 await ev("[...document.querySelectorAll('.finish-actions button')].find(x=>x.innerText.startsWith('В историю')).click()");
 await wait("document.querySelector('.finish-actions').innerText.includes('Оригиналы')");assert.equal(await ev("window.__mock.calls.archive_completed_jobs??0"),0);
 await ev("[...document.querySelectorAll('.finish-actions button')].find(x=>x.innerText==='Подтвердить').click()");
 await wait("window.__mock.calls.archive_completed_jobs===1&&document.querySelector('.queue-panel').innerText.includes('Записи файлов в истории: 161')");
 await ev("[...document.querySelectorAll('.filters button')].find(x=>x.innerText==='Проблемы').click()");await wait("document.querySelector('.job-name')?.innerText==='SYNTH_ERROR.JPG'");
 await ev("[...document.querySelectorAll('.filters button')].find(x=>x.innerText==='История').click()");await wait("document.querySelector('.job-name')?.innerText==='SYNTH_1.JPG'");
 assert.equal(await ev("window.__mock.calls.resume_queue"),2);console.log('PASS done acknowledged separately, errors and history reachable, no auto resume');
 // The manual lane owns its confirmation and there is no header cancel.
 assert.equal(await ev("document.querySelectorAll('.queue-lane .queue-cancel').length"),1);
 assert(await ev("!document.querySelector('.window-titlebar .queue-cancel')"));
 await ev("document.querySelector('.queue-lane .queue-cancel').click()");
 await wait("document.querySelector('.cancel-queue-dialog:not(.library-delete-dialog)').open");
 assert.equal(await ev("window.__mock.calls.cancel_queue??0"),0);
 assert(await ev("document.querySelector('.cancel-queue-dialog:not(.library-delete-dialog)').innerText.includes('оригиналы не удаляются')"));
 await ev("[...document.querySelectorAll('.cancel-queue-dialog:not(.library-delete-dialog) button')].find(x=>x.innerText==='Продолжить работу').click()");
 await wait("!document.querySelector('.cancel-queue-dialog:not(.library-delete-dialog)').open");
 assert.equal(await ev("window.__mock.calls.cancel_queue??0"),0);
 await ev("document.querySelector('.queue-lane .queue-cancel').click()");
 await wait("document.querySelector('.cancel-queue-dialog:not(.library-delete-dialog)').open");
 await ev("(()=>{const b=document.querySelector('.cancel-queue-dialog:not(.library-delete-dialog) .cancel-confirm');b.click();b.click()})()");
 await wait("window.__mock.calls.cancel_queue===1&&!document.querySelector('.queue-mini')");
 assert.equal(await ev("document.querySelectorAll('.queue-cancel').length"),0);
 await ev("[...document.querySelectorAll('.filters button')].find(x=>x.innerText==='История').click()");
 await wait("document.querySelector('.job-name')?.innerText==='SYNTH_CANCELLED.JPG'");
 assert(await ev("document.querySelector('.job-pill').innerText==='Отменено'"));
 assert.equal(await ev("window.__mock.calls.cancel_queue"),1);
 console.log('PASS scoped queue cancellation, dismiss no IPC, explicit confirm one call, cancelled history and hidden idle titlebar');
 const idleDrag=await dragCount();await mouse('.title-queue');await mouse('.window-drag');assert.equal(await dragCount(),idleDrag+2,'empty queue strip remains draggable');
 await mouse('.title-queue',2);assert.equal(await ev("window.__mock.calls['plugin:window|internal_toggle_maximize']??0"),2,'empty queue strip double click maximizes');
 await mouse('.window-close svg');assert.equal(await dragCount(),idleDrag+2);await ev("document.querySelector('.window-close').click()");assert.equal(await ev("window.__mock.calls['plugin:window|close']??0"),1);
 console.log('PASS locked native Tauri drag handler: active/empty titlebar, double click, interactive exclusions and controls');
 const screenshot=await call('Page.captureScreenshot',{format:'png'});fs.writeFileSync(path.join(profile,'synthetic-queue.png'),Buffer.from(screenshot.data,'base64'));
 console.log('Preview '+path.join(profile,'synthetic-queue.png'));
 console.log('PASS Russian persistent queue, navigation while preparing, resume exact count, JS exceptions '+errors.length);assert.equal(errors.length,0)
}finally{if(ws)ws.close();chrome.kill();server.close()}