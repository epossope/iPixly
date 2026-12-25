import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-wifi-apple.js'),'utf8');
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'wifi-apple-'));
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
 await wait("document.querySelector('.archive-gallery')");
 assert(await ev("!Object.keys(window.__mock.calls).some(k=>k.startsWith('wifi_apple_'))"));
 await ev("[...document.querySelectorAll('.sidebar-item')].find(x=>x.innerText.includes('Приём по Wi')).click()");
 await wait("document.querySelector('.apple-diagnostic')"); const capture=async(name)=>{const shot=await call('Page.captureScreenshot',{format:'png'});fs.writeFileSync(path.join(profile,name+'.png'),Buffer.from(shot.data,'base64'));};
 await capture('wifi-wide');
 await call('Emulation.setDeviceMetricsOverride',{width:720,height:760,deviceScaleFactor:1,mobile:false});
 await ev("document.querySelector('.sidebar-theme').click()");await sleep(250);
 assert(await ev("document.querySelector('.wifi-panel').getBoundingClientRect().right<=innerWidth && document.querySelector('.wifi-panel').scrollWidth<=document.querySelector('.wifi-panel').clientWidth+1"));
 await capture('wifi-narrow-other-theme');
 await call('Emulation.clearDeviceMetricsOverride');await ev("document.querySelector('.sidebar-theme').click()");
 console.log('SCREENSHOTS '+profile);
 // The actual receive route is one click, no unnecessary option checkboxes.
 assert(await ev("!window.__mock.calls.localsend_interfaces&&!window.__mock.calls.localsend_start"));
 assert(await ev("!document.querySelector('.wifi-panel input[type=checkbox]')"));
 await ev("[...document.querySelectorAll('.wifi-panel button')].find(x=>x.innerText==='Подключиться').click()");
 await wait("document.querySelector('.wifi-panel .pin-box')");
 await capture('wifi-active-wide');
 assert(await ev("!document.querySelector('.advanced').open"));
 await ev("document.querySelector('.advanced summary').click()");
 await wait("document.querySelector('.wifi-panel').innerText.includes('192.168.50.10:53317')");
 assert(await ev("document.querySelector('.wifi-panel').innerText.includes('HTTPS')&&[...document.querySelectorAll('.wifi-panel code')].some(x=>x.innerText==='192.168.50.10')"));
 assert(await ev("!document.querySelector('.wifi-panel > [role=alert]')"));
 assert.equal(await ev("window.__mock.calls.localsend_start"),1);
 assert.deepEqual(await ev("window.__mock.startArgs"),{ip:'192.168.50.10',announce:true});
 await ev("window.__mock.accepted=3;window.__mock.received=1");
 await wait("document.querySelector('.receive-progress')?.innerText.includes('1 из 3 файлов')");
 assert(await ev("!document.querySelector('.wifi-panel input[type=checkbox]')&&!document.querySelector('.offer')&&!window.__mock.calls.localsend_decide"));
 await ev("window.__mock.received=3");
 await wait("document.querySelector('.receive-progress')?.innerText.includes('Файлы сохранены')");
 assert.equal(await ev("window.__mock.calls.localsend_start"),1);
 assert.equal(await ev("window.__mock.calls.resume_queue??0"),0);
 await ev("[...document.querySelectorAll('.wifi-panel button')].find(x=>x.innerText==='Отключиться').click()");
 await wait("[...document.querySelectorAll('.wifi-panel button')].some(x=>x.innerText==='Подключиться')");

 assert(await ev("!document.querySelector('.apple-diagnostic').open"));
 await ev("document.querySelector('.apple-diagnostic summary').click()");
 await wait("document.querySelector('.apple-diagnostic').open");
 await call('Emulation.setDeviceMetricsOverride',{width:720,height:760,deviceScaleFactor:1,mobile:false});await ev("document.querySelector('.sidebar-theme').click()");await sleep(250);await capture('wifi-apple-narrow');await call('Emulation.clearDeviceMetricsOverride');await ev("document.querySelector('.sidebar-theme').click()");
 assert(await ev("!Object.keys(window.__mock.calls).some(k=>k.startsWith('wifi_apple_'))"));
 assert(await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').disabled"));
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Найти iPhone').click()");
 await wait("document.querySelector('.apple-counts')?.innerText.includes('Wi-Fi: 1')");
 assert.equal(await ev("window.__mock.calls.wifi_apple_discover"),1);
 assert(await ev("!window.__mock.calls.wifi_apple_arm&&!window.__mock.calls.wifi_apple_probe_selected"));
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Подготовить').click()");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Отсоедините USB')&&document.querySelector('.apple-result').innerText.includes('30 секунд')");
 assert(await ev("document.querySelector('.apple-diagnostic').innerText.includes('5:00')||document.querySelector('.apple-diagnostic').innerText.includes('4:59')"));
 assert(await ev("!window.__mock.calls.wifi_apple_probe_selected"));
 await ev("window.__mock.stageProbe=true;[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').click()");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Ждём отключения USB')");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Ищем iPhone по Wi-Fi')");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Проверяем защищённое соединение')");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Проверяем доступ к фотографиям')");
 await ev("window.__mock.stageProbe=false");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Связь подтверждена')");
 assert(await ev("document.querySelector('.apple-result').innerText.includes('Передача пока недоступна')"));
 assert.equal(await ev("window.__mock.calls.wifi_apple_probe_selected"),1);
 assert(await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').disabled"));
 // New explicit consent, then cancel (no probe).
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Подготовить').click()");
 await wait("[...document.querySelectorAll('.apple-actions button')].some(x=>x.innerText==='Отмена')");
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Отмена').click()");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Проверка отменена')");
 assert.equal(await ev("window.__mock.calls.wifi_apple_cancel"),1);
 assert.equal(await ev("window.__mock.calls.wifi_apple_probe_selected"),1);
 // Native consent refused, no grant.
 await ev("window.__mock.refuse=true;[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Подготовить').click()");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Подготовка отменена')");
 assert(await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').disabled"));
 // Partial proof must never show a successful gallery/transport.
 await ev("window.__mock.refuse=false;window.__mock.failProof=true;[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Подготовить').click()");
 await wait("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить'&&!x.disabled)");
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').click()");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Связь не подтверждена')");
 assert(await ev("!document.querySelector('.apple-result').innerText.includes('Связь подтверждена')"));
 // In-flight cancellation invalidates late successful response.
 await ev("window.__mock.failProof=false;window.__mock.slowProbe=true;[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Подготовить').click()");
 await wait("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить'&&!x.disabled)");
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').click()");
 await wait("document.querySelector('.apple-actions').innerText.includes('Проверяем')");
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Отмена').click()");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Проверка отменена')");
 await sleep(550);assert(await ev("document.querySelector('.apple-result').innerText==='Проверка отменена.'"));
 // Backend failure keeps the one-shot authorization consumed.
 await ev("window.__mock.slowProbe=false;window.__mock.rejectProbe=true;[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Подготовить').click()");
 await wait("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить'&&!x.disabled)");
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').click()");
 await wait("document.querySelector('.apple-diagnostic [role=alert]')?.innerText.includes('Отсоедините USB')");
 assert(await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').disabled"));
 // Cancellation during native consent cannot resurrect a late grant.
 await ev("window.__mock.slowArm=true;[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Подготовить').click()");
 await wait("document.querySelector('.apple-actions').innerText.includes('Подготовка')");
 await ev("[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Отмена').click()");
 await wait("document.querySelector('.apple-result')?.innerText.includes('Проверка отменена')");
 await sleep(550);
 assert(await ev("document.querySelector('.apple-result').innerText==='Проверка отменена.'&&[...document.querySelectorAll('.apple-actions button')].find(x=>x.innerText==='Проверить').disabled"));
 assert.equal(errors.length,0);
 console.log('PASS Apple Wi-Fi diagnostic: zero implicit calls; explicit discovery, native grant, one-shot success, cancel, refused consent, partial proof, in-flight revoke, zero JS errors');
}finally{if(ws)ws.close();chrome.kill();server.close()}