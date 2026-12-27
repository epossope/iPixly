import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-wifi-apple.js'),'utf8')+String.raw`
;(()=>{const original=window.__TAURI_INTERNALS__.invoke,m=window.__mock;
m.autoStatus={available:true,can_enroll:true,devices:[{id:'p1',label:'iPhone A',archive:'F:/synthetic-archive',enabled:true,phase:'ready'},{id:'p2',label:'iPhone B',archive:'F:/synthetic-other',enabled:true,phase:'ready'}]};
window.__TAURI_INTERNALS__.invoke=async(cmd,args)=>{
if(cmd==='get_config'&&location.search==='?welcome')return {archive:null,paused:false};
if(cmd==='apple_auto_sync_now'){m.calls[cmd]=(m.calls[cmd]||0)+1;m.autoStatus.devices.find(d=>d.id===args.id).phase='waiting';setTimeout(()=>{m.autoStatus.devices.find(d=>d.id===args.id).phase='metadata_read'},700);return structuredClone(m.autoStatus)}
if(cmd==='apple_auto_enroll'&&m.enrollmentDelay)await new Promise(r=>setTimeout(r,m.enrollmentDelay));
if(cmd==='check_update'){m.calls[cmd]=(m.calls[cmd]||0)+1;if(m.checkDelay)await new Promise(r=>setTimeout(r,m.checkDelay));return null}
return original(cmd,args)
};})();
`;

const server=http.createServer((req,res)=>{
 let url=new URL(req.url,'http://localhost'); let name=url.pathname==='/'?'index.html':url.pathname.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.webm')?'video/webm':name.endsWith('.png')?'image/png':name.endsWith('.mp4')?'video/mp4':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'approved-media-'));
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
 const base='http://127.0.0.1:'+server.address().port+'/';
 const capture=async name=>fs.writeFileSync(path.join(profile,name+'.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 const playing=sel=>`(()=>{const v=document.querySelector(${JSON.stringify(sel)});return v&&!v.paused&&!v.ended&&v.currentTime>0&&v.readyState>=2&&v.muted})()`;
 await call('Page.navigate',{url:base+'?welcome'});
 await wait("document.querySelector('.notice video')");
 await wait(playing('.notice video'));
 assert(await ev("!document.querySelector('.notice button').disabled"));
 await capture('welcome-bounce');
 await wait("document.querySelector('.notice video').paused&&document.querySelector('.notice img').style.opacity==='1'");
 assert(await ev("localStorage.getItem('ipixly.welcome.seen.1')==='1'"));
 await capture('welcome-rest');
 await call('Page.reload');
 await wait("document.querySelector('.notice button')");
 await sleep(200);assert(await ev("!document.querySelector('.notice video')"));
 await call('Page.navigate',{url:base});
 await wait("document.querySelector('.archive-gallery')");
 assert(await ev("!document.querySelector('.sidebar-logo video').hasAttribute('src')"));
 await ev("window.__mock.manualProgress={running:true,paused:false,total:10,done:2,imported:2}");
 await wait(playing('.sidebar-logo video'));
 await capture('header-pulse');
 await ev("window.__mock.autoStatus.devices[0].active=true;window.__mock.autoStatus.devices[0].phase='metadata_read';window.__mock.manualProgress={running:false,paused:false,total:0,done:0}");
 await wait("!document.querySelector('.sidebar-logo video').hasAttribute('src')");
 await sleep(2300);assert(await ev("!document.querySelector('.sidebar-logo video').hasAttribute('src')"));
 await ev("Object.assign(window.__mock.autoStatus.devices[0],{active:true,phase:'syncing',current_transfer:{written_bytes:100,total_bytes:1000}})");
 await wait(playing('.sidebar-logo video'));
 await capture('wifi-transfer-header');
 await ev("Object.assign(window.__mock.autoStatus.devices[0],{phase:'saving',current_transfer:null})");
 await sleep(2300);assert(await ev("document.querySelector('.sidebar-logo video').hasAttribute('src')"));
 await ev("Object.assign(window.__mock.autoStatus.devices[0],{active:false,phase:'ready',current_transfer:null})");
 await wait("!document.querySelector('.sidebar-logo video').hasAttribute('src')");

 await ev("window.__mock.manualProgress={running:false,paused:true,total:10,done:2,imported:2}");
 await wait("!document.querySelector('.sidebar-logo video').hasAttribute('src')");
 await ev("document.querySelector('[aria-label=\"Свернуть панель\"]').click()");
 await wait("document.querySelector('[aria-label=\"Развернуть панель\"]')");assert(await ev("document.querySelector('.sidebar-logo').clientWidth===25"));
 await ev("document.querySelector('[aria-label=\"Развернуть панель\"]').click()");
 await ev("document.querySelector('[aria-label=\"Приём по Wi-Fi\"]').click()");
 await wait("document.querySelectorAll('.phone-row').length===2");
 assert(await ev("!document.querySelector('.phone-row video')"));
 await ev("document.querySelector('[aria-label=\"Проверить сейчас: iPhone A\"]').click()");
 await wait(playing('.phone-row[aria-label="iPhone A"] video'));
 assert(await ev("!document.querySelector('.phone-row[aria-label=\"iPhone B\"] video')&&!document.querySelector('.sidebar-logo video').hasAttribute('src')"));
 await capture('phone-manual');
 await ev("window.__mock.manualProgress={running:false,paused:false,total:0,done:0};Object.assign(window.__mock.autoStatus.devices[0],{active:false,phase:'ready'});window.__mock.autoRefuse=true;window.__mock.enrollmentDelay=1600");
 await wait("!document.querySelector('.phone-row video')");
 await ev("document.querySelector('.auto-add').click()");
 await wait("document.querySelector('.connection-dialog[open] .usb-continue')");
 assert(await ev("!document.querySelector('.usb-continue video')"));
 await ev("document.querySelector('.usb-continue').click()");
 await wait(playing('.usb-continue video'));
 assert(await ev("!document.querySelector('.sidebar-logo video').hasAttribute('src')"));
 await capture('phone-enrollment');
 await wait("document.querySelector('.dialog-error')&&!document.querySelector('.usb-continue video')");
 await ev("document.querySelector('.connection-dialog .dialog-close').click()");
 await ev("document.querySelector('[aria-label=\"Медиатека\"]').click()");
 await wait("!document.querySelector('.phone-row video')");
 await ev("window.__mock.manualProgress={running:false,paused:false,total:0,done:0};window.__mock.autoStatus.devices[0].phase='ready'");
 await ev("document.querySelector('[aria-label=\"Настройки\"]').click()");
 await wait("document.querySelector('.update-check-button')");
 assert(await ev("document.querySelector('.update-check-button').innerText==='Обновление'&&!document.querySelector('.update-pixi video')"));
 // Regression: a real running Wi-Fi pass and slow check must not suppress
 // the explicitly opened about sequence.
 await ev("Object.assign(window.__mock.autoStatus.devices[0],{active:true,pass_active:true,phase:'syncing',current_transfer:{written_bytes:100,total_bytes:1000}});window.__mock.checkDelay=2500");
 await wait(playing('.sidebar-logo video'));
 await ev("document.querySelector('.update-check-button').click()");
 await wait(playing('.update-pixi video'));
 assert(await ev("!document.querySelector('.update-pixi button')&&document.querySelector('.update-progress')&&!document.querySelector('.sidebar-logo video').hasAttribute('src')"));
 assert(await ev("document.querySelector('.update-dialog[open] .update-versions strong')&&document.querySelectorAll('dialog[open]').length===1"));
 await ev("window.aboutIntroCount=1;window.aboutMedia=new MutationObserver(()=>{const e=document.querySelector('.update-pixi video');if(e?.getAttribute('src')?.includes('/about-'))window.aboutIntroCount++});window.aboutMedia.observe(document.querySelector('.update-pixi video'),{attributes:true,attributeFilter:['src']})");
 await wait("document.querySelector('.update-pixi video').currentTime>6.4");
 await capture('update-about-dark');
 const stage=name=>`(()=>{const v=document.querySelector('.update-pixi video');return !v.paused&&v.currentTime>0&&v.src.includes('/${name}-')})()`;
 await wait(stage('idle'));
 assert(await ev("document.querySelector('.update-pixi video').loop"));
 await capture('update-idle');
 const firstIdle=Date.now();
 await wait(stage('bounce'),150);
 assert(Date.now()-firstIdle>=6000&&Date.now()-firstIdle<=10000);
 const firstBounce=Date.now();
 await capture('update-bounce');
 await wait(stage('idle'));
 await wait(stage('bounce'),150);
 assert(Date.now()-firstBounce>=8000&&Date.now()-firstBounce<=11000);
 assert.equal(await ev("window.aboutIntroCount"),1,'Only reopening the update dialog may repeat intro');
 await ev("window.aboutMedia.disconnect()");
 await wait(stage('idle'));
 await call('Emulation.setDeviceMetricsOverride',{width:480,height:600,deviceScaleFactor:1,mobile:false});
 await ev("document.documentElement.dataset.theme='light'");
 await capture('update-about-light-narrow');
 assert(await ev("document.querySelector('.update-dialog').getBoundingClientRect().width<innerWidth"));
 await ev("Object.defineProperty(document,'hidden',{configurable:true,value:true});document.dispatchEvent(new Event('visibilitychange'))");
 await wait("!document.querySelector('.update-pixi video').hasAttribute('src')");
 await ev("delete document.hidden;document.dispatchEvent(new Event('visibilitychange'))");
 await wait(stage('idle'));
 await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'reduce'}]});
 await wait("!document.querySelector('.update-pixi video').hasAttribute('src')");
 assert(await ev("document.querySelector('.update-pixi img').style.opacity==='1'"));
 await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'no-preference'}]});
 await wait(stage('idle'));
 assert(await ev("!document.querySelector('.update-pixi button')&&document.querySelector('.update-dialog .update-actions .primary').innerText.includes('Проверить')"));
 await ev("document.querySelector('.update-close').click()");
 await wait("!document.querySelector('.update-pixi video')");
 await wait(playing('.sidebar-logo video'));
 await ev("document.querySelector('.update-check-button').click()");
 await wait(stage('about'));
 assert(await ev("!document.querySelector('.update-pixi button')"));
 await ev("document.querySelector('.update-close').click()");
 await wait("!document.querySelector('.update-pixi video')");
 await wait(playing('.sidebar-logo video'));
 assert(await ev("window.__mock.autoStatus.devices[0].pass_active&&window.__mock.autoStatus.devices[0].active"));
 assert.equal(errors.length,0);
 console.log('PASS actual local WebM decode, first visit once, header active+pause+collapse, single manual phone check+USB enrollment+navigation, compact button-free mascot in existing update, reopen while active Wi-Fi, recurring approved idle/two-jump clips, visibility, reduced motion, muted; SCREENSHOTS '+profile);
}finally{ws?.close();chrome.kill();server.close()}
