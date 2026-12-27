import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-stable-refresh.js'),'utf8');
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'stable-refresh-'));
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
 const wait=async(expr,max=100)=>{for(let i=0;i<max;i++){if(await ev(expr))return;await sleep(100)}{console.log('TIMEOUT_DIAGNOSTIC',JSON.stringify(await ev("({done:__mock.done,calls:__mock.calls,top:document.querySelector('.photo-scroll')?.scrollTop,count:document.querySelector('.archive-count')?.innerText,same:document.querySelector('.photo-scroll')===window.__viewport})")),errors);throw Error('timeout '+expr)}};
 await call('Runtime.enable');await call('Page.enable');
 await call('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/'});
 await wait("document.querySelector('.archive-count')?.innerText==='400'&&document.querySelector('.photo-open img')?.naturalWidth>0");
 await ev("document.querySelector('.photo-scroll').scrollTop=3000");await sleep(350);
 await wait("document.querySelector('.photo-open img')?.naturalWidth>0");
 await ev("document.querySelector('[aria-label=\"Выбрать фото и видео\"]').click();");
 await wait("document.querySelector('.photo-tile.selecting .photo-check')");await ev("document.querySelector('.photo-tile.selecting .photo-check').click()");
 await wait("document.querySelector('.archive-count').innerText.includes('1 выбрано')");
 const before=await ev("(()=>{const v=document.querySelector('.photo-scroll');window.__viewport=v;const t=[...v.querySelectorAll('.photo-tile')].find(x=>x.classList.contains('chosen'));const title=t.querySelector('.photo-open').title;window.__chosen=title;window.__chosenImg=t.querySelector('img');return {top:v.scrollTop,title,tries:__mock.thumbnailAttempts['imported/'+title]||0,calls:__mock.calls.list_library}})()");assert(before.top>2500);
 await ev("window.__mock.add(1)");
 await wait("window.__mock.calls.list_library>"+before.calls);
 await ev("window.__mock.add(12)");await sleep(200);await ev("window.__mock.add(8)");
 await wait("document.querySelector('.photo-scroll')===window.__viewport&&document.querySelector('.archive-count').innerText.includes('1 выбрано')&&window.__mock.calls.list_library>"+(before.calls+1));
 await sleep(450);
 console.log('AFTER_BURST',await ev("({same:document.querySelector('.photo-scroll')===window.__viewport,count:document.querySelector('.archive-count').innerText,top:document.querySelector('.photo-scroll').scrollTop})"));
 assert(await ev("(()=>{const v=document.querySelector('.photo-scroll'),t=[...v.querySelectorAll('.photo-tile')].find(x=>x.querySelector('.photo-open').title===window.__chosen);return v===window.__viewport&&v.scrollTop>2500&&t?.classList.contains('chosen')&&t.querySelector('img')?.naturalWidth>0&&!document.querySelector('.browse-status')&&__mock.refreshes===0})()"));
 assert.equal(await ev("__mock.thumbnailAttempts['imported/'+window.__chosen]||0"),before.tries);
 await ev("document.querySelector('[aria-label=\"Снять выбор\"]').click();document.querySelector('.photo-scroll').scrollTop=0");await wait("document.querySelector('.archive-count').innerText==='421'&&document.querySelector('.photo-open').title.startsWith('P04')");
 // An ongoing Wi-Fi object cannot close the current viewer.
 await ev("document.querySelector('.photo-open').click()");await wait("document.querySelector('.photo-viewer .viewer-stage img')?.naturalWidth>0");
 await ev("window.__viewer=document.querySelector('.photo-viewer');window.__mock.add(1)");await sleep(3500);
 assert(await ev("document.querySelector('.photo-viewer')===window.__viewer&&__mock.refreshes===0"));await ev("document.querySelector('.viewer-back').click()");
 await wait("!document.querySelector('.photo-viewer')");await ev("document.querySelector('[aria-label=Избранное]').click()");await wait("document.querySelector('.archive-count')?.innerText==='422'");
 await ev("window.__favViewport=document.querySelector('.photo-scroll');window.__mock.add(1)");await wait("document.querySelector('.archive-count')?.innerText==='423'");assert(await ev("document.querySelector('.photo-scroll')===window.__favViewport"));
 await ev("document.querySelector('[aria-label=Коллекции]').click()");await wait("document.querySelector('.album-card[aria-label^=\"Синтетический альбом\"]')");await ev("document.querySelector('.album-card[aria-label^=\"Синтетический альбом\"]').click()");await wait("document.querySelector('.collection-feed .photo-open img')?.naturalWidth>0");
 await ev("window.__collectionViewport=document.querySelector('.collection-feed .photo-scroll');window.__mock.add(1)");await wait("[...document.querySelectorAll('.collection-feed .photo-day small')].some(x=>x.innerText==='24')");assert(await ev("document.querySelector('.collection-feed .photo-scroll')===window.__collectionViewport&&!document.body.innerText.includes('Загрузка коллекций')&&__mock.refreshes===0"));
 await ev("document.querySelector('[aria-label=Настройки]').click()");await wait("document.querySelector('.storage-settings')");await ev("document.querySelector('.setting-path-row button').click()");await wait("document.querySelector('.photo-open[title=\"P9999.JPG\"]')");assert(await ev("document.querySelector('.archive-count').innerText==='1'&&document.querySelector('.photo-scroll')!==window.__viewport"));
 assert.equal(errors.length,0);console.log('PASS Wi-Fi single/burst stable viewport, scroll, selected tile and thumbnail cache; viewer stays open, favorites and collections update, genuine archive switch resets; zero JS errors');
}finally{if(ws)ws.close();chrome.kill();server.close()}
