import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),baseMock=fs.readFileSync(path.join(root,'mock-tab.js'),'utf8');
const mock=baseMock.replace("case 'usb_devices':return m.archives.length>1?['synthetic-device','other-synthetic-device']:['synthetic-device'];","case 'usb_devices':if(!m.serviceReady)throw 'Apple Mobile Device Service недоступен';return [];case 'usb_setup_apple_devices':throw new Error('synthetic signed installer unavailable');case 'usb_open_apple_devices':m.serviceReady=true;return;");
assert.notEqual(mock,baseMock);
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profile=fs.mkdtempSync(path.join(os.tmpdir(),'ipixly-tab-ui-'));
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
 await wait("document.querySelector('.usb-gallery')",150);
 await ev("[...document.querySelectorAll('.sidebar-item')].find(b=>b.textContent.includes('iPhone')).click()");
 await wait("[...document.querySelectorAll('.gallery-empty button')].some(b=>b.textContent.includes('Microsoft Store'))",360);
 assert.equal(await ev("window.__mock.calls.usb_open_apple_devices??0"),0);
 assert.equal(await ev("window.__mock.calls.usb_setup_apple_devices??0"),0);
 await ev("[...document.querySelectorAll('.gallery-empty button')].find(b=>b.textContent.includes('Установить Apple Devices')).click()");
 await wait("window.__mock.calls.usb_setup_apple_devices===1&&document.querySelector('.gallery-empty').innerText.includes('Откройте Microsoft Store, чтобы установить Apple Devices.')");
 assert.equal(await ev("window.__mock.calls.usb_open_apple_devices??0"),0);
 assert.equal(await ev("window.__mock.calls.usb_scan_start??0"),0);
 await ev("[...document.querySelectorAll('.gallery-empty button')].find(b=>b.textContent.includes('Microsoft Store')).click()");
 await wait("window.__mock.calls.usb_open_apple_devices===1");
 await ev("[...document.querySelectorAll('.gallery-empty button')].find(b=>b.textContent.includes('Проверить подключение')).click()");
 await wait("![...document.querySelectorAll('.gallery-empty button')].some(b=>b.textContent.includes('Microsoft Store'))");
 assert.equal(await ev("window.__mock.calls.usb_scan_start??0"),0);
 assert.equal(errors.length,0);
 console.log('PASS explicit mock Store action, no automatic install/scan, recheck removes unavailable state');
}finally{clearTimeout(deadline);if(ws)ws.close();chrome.kill();server.close()}
