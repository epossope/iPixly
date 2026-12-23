import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-folder-browse.js'),'utf8');
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'folder-browse-'));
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
 await wait("document.querySelector('.photo-open[title=\"OLD.JPG\"]')");
 // A deliberately slow older request resolves after a folder switch.
 await ev("(()=>{const el=document.querySelector('.archive-search');el.value='slow';el.dispatchEvent(new Event('input',{bubbles:true}));})()");
 await wait("window.__mock.oldPending");
 await ev("document.querySelector('[aria-label=Настройки]').click()");
 await wait("document.querySelector('.storage-settings')");
 await ev("document.querySelector('.setting-path-row button').click()");
 await wait("document.querySelector('.photo-open[title=\"NEW.JPG\"]')");
 assert(await ev("!document.querySelector('.photo-open[title=\"OLD.JPG\"]')"));
 await ev("window.__mock.releaseOld();window.__mock.revision=2");
 await wait("document.querySelector('.photo-open[title=\"LATER.MOV\"]')");
 assert.equal(await ev("document.querySelector('.photo-open').title"),'NEW.JPG');
 await ev("window.__mock.revision=3");
 await wait("document.querySelector('.photo-open')?.title==='ZZZ_NEWEST.JPG'");
 assert.deepEqual(await ev("[...document.querySelectorAll('.photo-open')].map(x=>x.title)"),['ZZZ_NEWEST.JPG','NEW.JPG','LATER.MOV']);
 await wait("window.__mock.thumbs.some(t=>t.entries.some(e=>e.asset_id===-3))");
 await wait("document.querySelector('.photo-open[title=\"NEW.JPG\"] img')?.naturalWidth>0");
 assert(await ev("!document.querySelector('.photo-open[title=\"OLD.JPG\"]')&&!document.querySelector('.photo-open[title=\"NEW.JPG\"]').parentElement.querySelector('.photo-check')"));
 await ev("document.querySelector('.photo-open[title=\"NEW.JPG\"]').click()");
 await wait("document.querySelector('.photo-viewer .viewer-stage img')?.naturalWidth>0");
 assert(await ev("!document.querySelector('.photo-viewer [aria-label=Избранное]')&&!document.querySelector('.photo-viewer [aria-label=Скрыть]')"));
 assert(await ev("window.__mock.thumbs.some(t=>t.size===1600&&t.archive==='F:/synthetic-after'&&t.entries[0].asset_id===-1&&t.entries[0].browse_session===2)"));
 assert(await ev("!window.__mock.calls.recover_archive&&!window.__mock.calls.reindex_live_page&&!window.__mock.calls.import_folder"));
 assert.equal(await ev("window.__mock.calls.set_archive"),1);
 assert.equal(errors.length,0);
 console.log('PASS progressive folders, no restart/recovery/hash, late old response discarded, read-only thumbnail/viewer exact browse session; zero JS exceptions');
}finally{if(ws)ws.close();chrome.kill();server.close()}
