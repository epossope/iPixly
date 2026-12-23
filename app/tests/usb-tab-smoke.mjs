import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-tab.js'),'utf8');
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profile=fs.mkdtempSync(path.join(os.tmpdir(),'ifoto-tab-ui-'));
const chrome=spawn('C:/Program Files/Google/Chrome/Application/chrome.exe',['--headless=new','--disable-gpu','--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-component-update','--remote-debugging-port=0','--user-data-dir='+profile,'--window-size=1360,880','about:blank'],{windowsHide:true,stdio:'ignore'});
console.log('START',JSON.stringify({pid:process.pid,chrome:chrome.pid,profile})); let ws;const deadline=setTimeout(()=>{console.error('UI smoke timed out');chrome.kill();process.exit(2)},50000); const sleep=ms=>new Promise(r=>setTimeout(r,ms));
try{
 const portFile=path.join(profile,'DevToolsActivePort');
 for(let i=0;i<100&&!fs.existsSync(portFile);i++)await sleep(100);
 const port=Number(fs.readFileSync(portFile,'utf8').split(/\r?\n/)[0]);
 console.log('CDP port',port); const targets=await(await fetch('http://127.0.0.1:'+port+'/json',{signal:AbortSignal.timeout(5000)})).json();
 const target=targets.find(t=>t.type==='page');ws=new WebSocket(target.webSocketDebuggerUrl);
 await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j;setTimeout(()=>j(Error('websocket timeout')),5000)});console.log('CDP connected');
 let seq=0;const pending=new Map(),errors=[];let received=0;
 ws.onmessage=e=>{const m=JSON.parse(e.data);if(received++<5)console.log('CDP RX',m.id??m.method);if(m.id){const p=pending.get(m.id);pending.delete(m.id);m.error?p.reject(m.error):p.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails.text)};
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++seq;const timer=setTimeout(()=>reject(Error('CDP command timed out: '+method)),7000);pending.set(id,{resolve:v=>{clearTimeout(timer);resolve(v)},reject:e=>{clearTimeout(timer);reject(e)}});if(id<6)console.log('CDP TX',id,method);ws.send(JSON.stringify({id,method,params}))});
 const ev=async expression=>(await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true})).result.value;
 const wait=async(expr,max=100)=>{for(let i=0;i<max;i++){if(await ev(expr))return;await sleep(100)}throw Error('timeout '+expr)};
 await call('Runtime.enable');await call('Page.enable');
 await call('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/'});
 await wait("document.querySelector('.usb-gallery') && document.querySelector('.photo-tile')",150);
 await ev("window.usbBefore=document.querySelector('.usb-gallery');window.wifiBefore=document.querySelector('.persistent-wifi');[...document.querySelectorAll('.sidebar-item')].find(b=>b.textContent.includes('Избранное')).click()");
 await wait("document.querySelector('.persistent-usb').hidden");
 await wait("document.querySelector('.usb-gallery').textContent.includes('Медиатека прочитана')",200);
 assert.equal(await ev("window.__mock.calls.usb_scan_start"),1);
 assert.equal(await ev("window.__mock.calls.usb_scan_poll"),20);
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.textContent.includes('iPhone')).click()");
 await wait("!document.querySelector('.persistent-usb').hidden && document.querySelector('.photo-tile')");
 let first=await ev("({sameUsb:window.usbBefore===document.querySelector('.usb-gallery'),sameWifi:window.wifiBefore===document.querySelector('.persistent-wifi'),tiles:document.querySelectorAll('.persistent-usb .photo-tile').length,height:document.querySelector('.persistent-usb .photo-scroll').scrollHeight,viewport:document.querySelector('.persistent-usb .photo-scroll').clientHeight,calls:window.__mock.calls,headerFilters:!!document.querySelector('.gallery-head .segments'),deviceButton:[...document.querySelectorAll('.head-controls button')].some(b=>b.textContent.includes('Устройства'))})");
 console.log('SCAN preserved hidden',JSON.stringify(first));assert(first.sameUsb&&first.sameWifi&&first.headerFilters&&!first.deviceButton);assert(first.tiles>0&&first.tiles<200);assert(first.height>50000);
 await ev("document.querySelector('.persistent-usb .photo-scroll').scrollTop=75000");await sleep(450);
 await ev("document.querySelector('.persistent-usb .photo-check').click()");
 const before=await ev("({top:document.querySelector('.persistent-usb .photo-scroll').scrollTop,selected:document.querySelector('.selection-bar strong').textContent,thumbs:window.__mock.calls.usb_thumbnails})");
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.textContent.includes('Wi')).click()");
 await wait("document.querySelector('.persistent-usb').hidden && !document.querySelector('.persistent-wifi').hidden");
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.textContent.includes('iPhone')).click()");
 await sleep(500);const after=await ev("({top:document.querySelector('.persistent-usb .photo-scroll').scrollTop,selected:document.querySelector('.selection-bar strong').textContent,calls:window.__mock.calls,tiles:document.querySelectorAll('.persistent-usb .photo-tile').length})");
 console.log('TAB roundtrip',JSON.stringify({before,after}));assert(Math.abs(before.top-after.top)<20);assert.equal(before.selected,after.selected);assert.equal(after.calls.usb_scan_start,1);assert.equal(after.calls.usb_scan_poll,20);
 await ev("document.querySelector('.delete-action').click()");await wait("document.querySelector('.capability-dialog')?.textContent.includes('Проверка синтетического устройства')");
 assert.equal(await ev("window.__mock.calls.usb_delete_capability"),1);assert.equal(await ev("window.__mock.queued.length"),0);
 await ev("document.querySelector('.dialog-actions button').click()");await wait("!document.querySelector('.capability-dialog')");
 let screenshot=await call('Page.captureScreenshot',{format:'png'});fs.writeFileSync(path.join(profile,'synthetic-tab-grid.png'),Buffer.from(screenshot.data,'base64'));
 await ev("[...document.querySelectorAll('.selection-bar button')].find(b=>b.textContent.trim()==='Снять выбор').click()");
 await ev("document.querySelector('.persistent-usb .photo-open').click()");await wait("document.querySelector('.photo-viewer') && document.querySelector('.viewer-stage img')");
 await ev("document.querySelector('.viewer-back').click()");await wait("!document.querySelector('.photo-viewer')");
 assert(await ev("window.__mock.previewClosed.length===1"));
 console.log('PASS persistent scan across tab switch while loading and after 10k; same DOM, scroll/selection retained, Wi-Fi panel preserved, delete probe read-only, viewer close; exceptions '+errors.length);assert.equal(errors.length,0)
}finally{clearTimeout(deadline);if(ws)ws.close();chrome.kill();server.close()}