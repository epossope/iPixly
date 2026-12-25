import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-native-video.js'),'utf8')+"\nfor(let i=0;i<1600;i++)rows.push(row(100+i,'DEMO_'+i+'.JPG',{taken_at_utc:new Date(Date.UTC(2026,11,25-Math.floor(i/3))).toISOString(),favorite:i%13===0,available:true}));\nconst colors=['#cdbda1','#63747d','#a9bda2','#c59286','#8193a6','#bba9ba'];const originalInvoke=window.__TAURI_INTERNALS__.invoke;window.__TAURI_INTERNALS__.invoke=async(cmd,args={})=>cmd==='archive_thumbnails'?args.entries.map(e=>'data:image/svg+xml,'+encodeURIComponent('<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"100\"><rect width=\"100\" height=\"100\" fill=\"'+colors[Math.abs(e.asset_id)%colors.length]+'\"/><path d=\"M0 95L40 35 65 75 100 25V100H0Z\" fill=\"#fff\" opacity=\".25\"/></svg>')):originalInvoke(cmd,args);\n";
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'sidebar-'));
const chrome=spawn(process.env.CHROME_PATH||(process.platform==='win32'?'C:/Program Files/Google/Chrome/Application/chrome.exe':'chromium'),[...(process.platform==='win32'?[]:['--no-sandbox']),'--headless=new','--disable-gpu','--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-component-update','--remote-debugging-port=0','--user-data-dir='+profile,'--window-size=1360,880','about:blank'],{windowsHide:true,stdio:'inherit'});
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
 await wait("document.querySelector('.archive-gallery')");
 async function screenshot(name){const p=path.join(profile,name+'.png');fs.writeFileSync(p,Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));return p}
 const expanded=await ev("document.querySelector('.frame-brand .sidebar-logo').getBoundingClientRect().width");
 const name=await ev("document.querySelector('.brand-wordmark').getBoundingClientRect().width");
 assert.equal(expanded,25);assert(name<55);
 await ev("document.querySelector('[aria-label=\"Свернуть панель\"]').click()");
 await wait("document.querySelector('.sidebar.rail')");
 assert.equal(await ev("document.querySelector('.frame-brand .sidebar-logo').getBoundingClientRect().width"),expanded);
 await ev("document.querySelector('[aria-label=\"Развернуть панель\"]').click()");
 await wait("!document.querySelector('.sidebar.rail')");
 const density=async v=>{await ev(`(()=>{const r=document.querySelector('.archive-gallery input[type=range]');r.value=${v};r.dispatchEvent(new Event('input',{bubbles:true}));})()`);};
 await density(44);
 await wait("document.querySelector('.photo-scroll.overview')&&document.querySelector('.photo-day span').textContent.trim()==='2026'");
 await wait("document.querySelectorAll('.photo-tile img').length>=250");
 const dense=await ev("document.querySelectorAll('.photo-tile').length");assert(dense>180&&dense<640);
 const shot=await screenshot('year-overview');
 await ev("document.querySelector('.photo-scroll').scrollTop=1e9");
 await wait("document.querySelector('.photo-day span')?.textContent.trim()==='2025'||[...document.querySelectorAll('.photo-day span')].some(x=>x.textContent.trim()==='2025')||document.querySelectorAll('.photo-tile').length>0&&document.querySelector('.photo-scroll').scrollTop>1000");
 await ev("document.querySelector('.photo-scroll').scrollTop=0");
 await wait("document.querySelector('.photo-day span')?.textContent.trim()==='2026'");
 await density(92);await wait("document.querySelector('.photo-day span').textContent.includes('2026')&&document.querySelector('.photo-day span').textContent.trim()!=='2026'");
 await density(152);await wait("!document.querySelector('.photo-scroll.overview')");
 assert(await ev("document.querySelectorAll('.photo-tile').length<"+dense));
 await ev("document.querySelector('.photo-open').click()");
 await wait("document.querySelector('.viewer')||document.querySelector('.photo-viewer')");
 assert.equal(errors.length,0);console.log('PASS compact brand, same icon size, dense archive, grouping and photo opens',shot);
}finally{if(ws)ws.close();chrome.kill();server.close()}
