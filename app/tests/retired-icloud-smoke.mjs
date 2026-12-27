import fs from 'node:fs';import path from 'node:path';import {fileURLToPath} from 'node:url';import http from 'node:http';import {spawn} from 'node:child_process';import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url)),dist=path.join(root,'../dist');
const mock=fs.readFileSync(path.join(root,'mock.js'),'utf8')+`
;(()=>{const orig=window.__TAURI_INTERNALS__.invoke;window.__retiredCalls=[];
 const row={id:9001,state:'source_unavailable',source:'folder',transport:'icloud_local',rel_path:'imported/SYNTH_OLD.JPG',expected_size:100,bytes_done:0,attempts:1,last_error:'Старый локальный импорт снят с поддержки'};
 const summary={total:1,discovered:0,queued:0,copying:0,verifying:0,done:0,paused:0,error:0,source_unavailable:1,verified_bytes:0,known_total_bytes:100,unknown_sizes:0};
 window.__TAURI_INTERNALS__.invoke=async(cmd,args)=>{
 if(cmd.startsWith('icloud_')){window.__retiredCalls.push(cmd);throw Error('retired command')}
 if(cmd==='get_manual_queue_summary'||cmd==='get_queue_summary')return summary;
 if(cmd==='get_manual_jobs_page'||cmd==='get_jobs_page')return {jobs:[row],next:null};if(cmd==='get_jobs')return [row];
 return orig(cmd,args)}})();
`;
const server=http.createServer((req,res)=>{let n=req.url==='/'?'index.html':req.url.slice(1);if(n.includes('..'))return res.writeHead(404).end();const p=path.join(dist,n);if(!fs.existsSync(p))return res.writeHead(404).end();if(n==='index.html'){res.setHeader('Content-Type','text/html');return res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'))}res.setHeader('Content-Type',n.endsWith('.js')?'text/javascript':n.endsWith('.css')?'text/css':'application/octet-stream');res.end(fs.readFileSync(p))});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke');fs.mkdirSync(profiles,{recursive:true});const profile=fs.mkdtempSync(path.join(profiles,'retired-icloud-'));
const chrome=spawn('C:/Program Files/Google/Chrome/Application/chrome.exe',['--headless=new','--disable-gpu','--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-component-update','--remote-debugging-port=0','--user-data-dir='+profile,'--window-size=1100,800','about:blank'],{windowsHide:true,stdio:'ignore'});
let ws;const sleep=ms=>new Promise(r=>setTimeout(r,ms));
try{
 const pf=path.join(profile,'DevToolsActivePort');for(let i=0;i<100&&!fs.existsSync(pf);i++)await sleep(100);
 const port=Number(fs.readFileSync(pf,'utf8').split(/\r?\n/)[0]);const targets=await(await fetch('http://127.0.0.1:'+port+'/json')).json();ws=new WebSocket(targets.find(t=>t.type==='page').webSocketDebuggerUrl);
 await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j;setTimeout(()=>j(Error('CDP connect timeout')),7000).unref()});
 let seq=0;const pending=new Map(),errors=[];ws.onmessage=e=>{const m=JSON.parse(e.data);if(m.id){const p=pending.get(m.id);pending.delete(m.id);m.error?p.reject(m.error):p.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails.text)};
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++seq;pending.set(id,{resolve,reject});setTimeout(()=>{if(pending.delete(id))reject(Error('CDP timeout '+method))},10000).unref();ws.send(JSON.stringify({id,method,params}))});
 const ev=async expression=>(await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true})).result.value;
 const wait=async(expr,max=100)=>{for(let i=0;i<max;i++){if(await ev(expr))return;await sleep(100)}throw Error('timeout '+expr)};
 await call('Runtime.enable');await call('Page.enable');await call('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/'});
 await wait("window.__retiredCalls && document.querySelector('button[aria-label=Очередь]')");
 assert(await ev("!document.querySelector('button[aria-label=iCloud]')&&!document.querySelector('.icloud-panel')"));
 await ev("document.querySelector('button[aria-label=Очередь]').click()");
 await wait("document.querySelector('.queue-panel')&&document.querySelector('.job-source')?.innerText.includes('iCloud (старый импорт)')");
 await ev("document.querySelector('.job-details-btn').click()");
 await wait("document.querySelector('.queue-panel').innerText.includes('Старый локальный импорт снят с поддержки')");
 assert(await ev("!document.querySelector('.job-detail .retry-button')"));
 assert.deepEqual(await ev('window.__retiredCalls'),[]);assert.deepEqual(errors,[]);
 console.log('PASS old iCloud UI and IPC absent, legacy source visible without retry, zero JS errors');
}finally{try{ws?.close()}catch{};chrome.kill();server.close()}
