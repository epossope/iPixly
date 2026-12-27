import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-sidebar.js'),'utf8');
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'theme-'));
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
 await call('Page.addScriptToEvaluateOnNewDocument',{source:"if(!sessionStorage.getItem('brand-test-seeded')){localStorage.setItem('ifoto-theme-preference','dark');sessionStorage.setItem('brand-test-seeded','1')}"});
 await call('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/'});
 await wait("document.querySelector('.archive-gallery')");
 async function screenshot(name){const p=path.join(profile,name+'.png');fs.writeFileSync(p,Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));return p}
 const color=async(selector,prop='backgroundColor')=>ev('getComputedStyle(document.querySelector('+JSON.stringify(selector)+'))['+JSON.stringify(prop)+']');
 const theme=()=>ev('document.documentElement.dataset.theme');
 await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:'dark'}]});
 await wait("document.documentElement.dataset.theme==='dark'");
 assert.equal(await ev("localStorage.getItem('ipixly-theme-preference')"),'dark');
 assert.equal(await ev("localStorage.getItem('ifoto-theme-preference')"),null);
 await ev("document.querySelector('[aria-label=Настройки]').click()");
 await wait("document.querySelector('.storage-settings')");
 assert(await ev("document.querySelector('.sidebar-theme').nextElementSibling.matches('.sidebar-bottom')&&!document.querySelector('.appearance-card')&&document.querySelectorAll('.settings-grid .storage-card').length===4"));
 const snapshots={};
 for(const [mode,label] of [['light','Светлая'],['dark','Тёмная']]){
   await ev("document.querySelector('.sidebar-theme').click()");
   await wait("document.documentElement.dataset.theme==="+JSON.stringify(mode));
   assert.equal(await theme(),mode);
   assert.equal(await ev("localStorage.getItem('ipixly-theme-preference')"),mode);
   assert(await ev("getComputedStyle(document.querySelector('.wordmark-"+mode+"')).display==='block'&&document.querySelector('.wordmark-"+mode+"').naturalWidth>0"));
   assert.equal(await color('.storage-card'),'rgba(0, 0, 0, 0)');
   const expected=mode==='light'?'rgb(255, 255, 255)':'rgb(28, 28, 30)';
   assert.equal(await color('.content'),'rgba(0, 0, 0, 0)');
   assert.equal(await color('body'),expected);
   snapshots[mode+'-settings']=await screenshot(mode+'-settings');
   await ev("document.querySelector('[aria-label=Медиатека]').click()");
   await wait("document.querySelector('.archive-gallery')");
   snapshots[mode+'-library']=await screenshot(mode+'-library');
   const tile=await ev("document.querySelector('.photo-tile')!==null");
   if(tile){assert.equal(await color('.photo-tile','backdropFilter'),'none')}
   assert(await ev("document.querySelectorAll('.window-titlebar').length===1&&!document.querySelector('.queue-mini')"));
   await ev("document.querySelector('[aria-label=Коллекции]').click()");
   await wait("document.querySelector('.collections')");
   snapshots[mode+'-collections']=await screenshot(mode+'-collections');
   await ev("document.querySelector('[aria-label=Настройки]').click()");
   await wait("document.querySelector('.storage-settings')");
 }
 await call('Page.reload');
 await wait("document.querySelector('.archive-gallery')&&document.documentElement.dataset.theme==='dark'");
 await ev("document.querySelector('[aria-label=Настройки]').click()");
 await wait("document.querySelector('.storage-settings')");
 assert(await ev("document.querySelector('.sidebar-theme').getAttribute('aria-label')==='Включить светлую тему'"));
 await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:'light'}]});
 await sleep(250);assert.equal(await theme(),'dark');
 await ev("document.querySelector('.sidebar-theme').click()");
 await wait("document.documentElement.dataset.theme==='light'");
 await call('Page.reload');
 await wait("document.querySelector('.archive-gallery')&&document.documentElement.dataset.theme==='light'");
 await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:'dark'}]});
 await sleep(250);assert.equal(await theme(),'light');
 await ev("document.querySelector('[aria-label=\"Свернуть панель\"]').click()");
 await wait("document.querySelector('.sidebar.rail')");
 assert(await ev("document.querySelector('.brand-rail-toggle .sidebar-logo img')&&!document.querySelector('.brand-wordmark')&&document.querySelector('.sidebar-theme').nextElementSibling.matches('.sidebar-bottom')"));
 await ev("document.querySelector('.sidebar-theme').click()");
 await wait("document.documentElement.dataset.theme==='dark'");
 assert.equal(errors.length,0);
 console.log('SCREENSHOTS',JSON.stringify(snapshots));
 console.log('PASS explicit light/dark, theme persistence after reload, system changes ignored, approved matching logo, semantic card colors, no grid blur, idle titlebar queue hidden, collapsed brand rail, zero JS exceptions');
} finally {if(ws)ws.close();chrome.kill();server.close()}