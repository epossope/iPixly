import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
import {dragPair} from './drag-select-helper.mjs';
const root=path.dirname(fileURLToPath(import.meta.url));const live=process.argv.includes('--live');
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock.js'),'utf8');
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+(live?'window.__testLiveFixture=true;':'')+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke');fs.mkdirSync(profiles,{recursive:true});const profile=fs.mkdtempSync(path.join(profiles,'usb-compact-'));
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
 const wait=async(expr,max=100)=>{for(let i=0;i<max;i++){if(await ev(expr))return;await sleep(100)}throw Error('timeout '+expr)};
 await call('Runtime.enable');await call('Page.enable');
 await call('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/'});
 await wait("document.querySelector('.persistent-usb')?.hidden");
 await ev("document.querySelector('[aria-label=\"iPhone по USB\"]').click()");
 await wait("document.querySelector('.usb-gallery') && document.querySelector('.photo-tile')",150);
 await wait("document.querySelector('.gallery-footer')?.innerText.includes('Список загружен')",200);
 const compact=await ev("(()=>{const h=document.querySelector('.gallery-head'),c=h.getBoundingClientRect();return c.height<=45&&!!h.querySelector('.segments')&&!!h.querySelector('.rescan-button')&&!!h.querySelector('.gallery-density input')&&!!h.querySelector('.select-action')&&!document.querySelector('.gallery-controls')&&!document.body.innerText.includes('Данные Apple · скрытые и удалённые исключены')})()");
 assert(compact,'USB controls share one compact header');
 await call('Emulation.setDeviceMetricsOverride',{width:1050,height:740,deviceScaleFactor:1,mobile:false});
 await sleep(100);
 assert(await ev("document.querySelector('.gallery-head').getBoundingClientRect().height<=45"),'USB header at 1050px');
 fs.writeFileSync(path.join(profile,'synthetic-grid-1050.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 await call('Emulation.setDeviceMetricsOverride',{width:1360,height:880,deviceScaleFactor:1,mobile:false});
 if(live){
   await wait("document.querySelector('.gallery-footer').innerText.replace(/\\s/g,'').includes('5351объектов')");
   const clickFilter=label=>ev("[...document.querySelectorAll('.segments button')].find(x=>x.innerText==="+JSON.stringify(label)+").click()");
   await wait("window.__mock.liveThumbAttempts>=2 && document.querySelector('.photo-open[title=\"SYNTH_00001.JPG\"] img')?.naturalWidth>0");
   assert.equal(await ev("document.querySelectorAll('.photo-open[title=\"SYNTH_00000.MOV\"]').length"),0);
   await clickFilter('Видео');await wait("document.querySelector('.photo-open[title=\"SYNTH_00011.MOV\"]')");
   assert.equal(await ev("document.querySelectorAll('.photo-open[title=\"SYNTH_00000.MOV\"]').length"),0);
   await clickFilter('Live');await wait("document.querySelector('.photo-open[title=\"SYNTH_00001.JPG\"]')");
   assert.equal(await ev("document.querySelectorAll('.photo-open[title=\"SYNTH_00000.MOV\"]').length"),0);
   await clickFilter('Файлы');await wait("document.querySelector('.photo-open[title=\"SYNTH_00000.MOV\"]')");
   await clickFilter('Все');await wait("document.querySelector('.photo-open[title=\"SYNTH_00001.JPG\"]')");
   assert(await ev("document.querySelector('.gallery-footer').innerText.includes('объектов')"));
 console.log('LIVE logical primary count 5351, candidate MOV only in Files, indexed MOV remains visible, retry recovered actual image');
 }
 let first=await ev("({tiles:document.querySelectorAll('.photo-tile').length,total:document.body.innerText.includes('5\u00a0352')||document.body.innerText.includes('5 352'),height:document.querySelector('.photo-scroll').scrollHeight,viewport:document.querySelector('.photo-scroll').clientHeight,calls:window.__mock.calls})");
 console.log('INITIAL',JSON.stringify(first));assert(first.tiles>0&&first.tiles<200);assert(first.height>50000);assert(first.calls.usb_scan_poll===11);
 await sleep(350);
 let screenshot=await call('Page.captureScreenshot',{format:'png'});fs.writeFileSync(path.join(profile,'synthetic-grid.png'),Buffer.from(screenshot.data,'base64'));
 await ev("document.querySelector('.photo-open').click()");await wait("document.querySelector('.photo-viewer') && document.querySelector('.viewer-stage img')");
 const viewer=await ev("({preview:window.__mock.calls.usb_preview_open,dialog:!!document.querySelector('.photo-viewer')})");assert(viewer.preview===1&&viewer.dialog);
 screenshot=await call('Page.captureScreenshot',{format:'png'});fs.writeFileSync(path.join(profile,'synthetic-viewer.png'),Buffer.from(screenshot.data,'base64'));
 await ev("document.querySelector('.viewer-back').click()");await wait("!document.querySelector('.photo-viewer')");
 assert(await ev("window.__mock.previewClosed.length===1"));
 await ev("document.querySelector('.photo-scroll').scrollTop=document.querySelector('.photo-scroll').scrollHeight-500");
 await sleep(450);const end=await ev("({tiles:document.querySelectorAll('.photo-tile').length,top:document.querySelector('.photo-scroll').scrollTop,last:[...document.querySelectorAll('.photo-open')].at(-1)?.title})");console.log('END',JSON.stringify(end));assert(end.tiles>0&&end.tiles<200&&end.top>50000);
 await ev("document.querySelector('.select-action').click()");
 await dragPair(call,ev,'.usb-gallery .photo-tile[data-drag-select]','.usb-gallery .photo-tile.chosen');
 await ev("[...document.querySelectorAll('.selection-bar button')].find(x=>x.innerText==='Снять выбор').click()");
 // Individual then select all complete and commit one transaction.
 await ev("document.querySelector('.photo-check').click()");await wait("document.querySelector('.selection-bar')?.innerText.includes('1 выбрано')");
 await ev("[...document.querySelectorAll('.selection-bar button')].find(x=>x.innerText==='Выбрать все').click()");
 await wait("document.querySelector('.selection-bar')?.innerText.replace(/\\s/g,'').includes('"+(live?'5351':'5352')+"выбрано')");
 await ev("document.querySelector('.import-action').click()");
 await wait("document.querySelector('.enqueue-progress')?.innerText.includes('Подготовлено') && document.querySelector('.enqueue-progress progress').value>0");
 const preparing=await ev("({prepared:document.querySelector('.enqueue-progress progress').value,total:document.querySelector('.enqueue-progress progress').max,committed:window.__mock.committed??0,queued:window.__mock.queued})");
 console.log('PREPARE',JSON.stringify(preparing));
 assert(preparing.prepared>0&&preparing.prepared<5352);assert.equal(preparing.total,5352);assert.equal(preparing.committed,0);assert.deepEqual(preparing.queued,[5352]);
 await wait("window.__mock.committed===5352");
 assert.deepEqual(await ev("window.__mock.queued"),[5352]);
 console.log('SCREENSHOTS',profile);console.log('PASS 5352 items, 11 polling chunks, virtual DOM, viewer, selection, one transaction, actual prepared progress; exception count '+errors.length);assert.equal(errors.length,0)
}finally{if(ws)ws.close();chrome.kill();server.close()}