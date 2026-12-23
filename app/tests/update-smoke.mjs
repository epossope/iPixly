import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist');
const current=JSON.parse(fs.readFileSync(path.join(root,'../package.json'),'utf8')).version;
const v=current.split('.').map(Number),newer=v.slice(0,2).join('.')+'.'+(v[2]+1);
const mock=fs.readFileSync(path.join(root,'mock-sidebar.js'),'utf8')+String.raw`
;(()=>{const original=window.__TAURI_INTERNALS__.invoke;const m=window.__mock;
 const realNow=Date.now.bind(Date);Date.now=()=>realNow()+(m.clockOffset||0);m.checkArgs=[];
 m.releaseVersion=localStorage.getItem('synthetic-update-version')||'0.2.1-pre';
 const dto=()=>({version:m.releaseVersion,tag:'v'+m.releaseVersion,asset_name:'iPixly_'+m.releaseVersion+'_x64-setup.exe',size:1024,sha256:'a'.repeat(64)});
 window.__TAURI_INTERNALS__.invoke=async(cmd,args)=>{
  if(['check_update','download_update','install_update'].includes(cmd)){m.calls[cmd]=(m.calls[cmd]||0)+1;
   if(cmd==='check_update'){m.checkArgs.push(args?.force===true);if(m.checkFail)throw Error('Synthetic check failed');return dto()}
   if(cmd==='download_update'){await new Promise(r=>setTimeout(r,160));if(m.downloadFail)throw Error('Synthetic download failed');return dto()}
   if(cmd==='install_update'){await new Promise(r=>setTimeout(r,160));if(m.installFail)throw Error('Synthetic install refused: queue active');return true}
  }
  if(cmd==='update_install_readiness'){m.calls[cmd]=(m.calls[cmd]||0)+1;if(m.readinessFail)throw Error('Readiness temporarily unavailable');return {ready:!m.readinessReason,reason:m.readinessReason||null}}
  if(cmd==='get_import_status'&&m.importActive)return {total:10,done:2,imported:2,duplicates:0,failed:0,paused:false,running:true,errors:[]};
  if(cmd==='get_import_status'&&m.importParked)return {total:10,done:2,imported:2,duplicates:0,failed:0,paused:true,running:false,errors:[]};
  if(cmd==='get_queue_summary'&&m.importParked)return {total:10,discovered:0,queued:0,copying:0,verifying:m.importVerifying?1:0,done:2,paused:m.importVerifying?7:8,error:0,source_unavailable:0,verified_bytes:200,known_total_bytes:1000,unknown_sizes:0};
  return original(cmd,args)
 };
})();
`;
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'update-'));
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
 async function screenshot(name){const p=path.join(profile,name+'.png');fs.writeFileSync(p,Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));return p}
 await wait("window.__mock.calls.check_update===1");
  assert(await ev("!document.querySelector('.sidebar-update')"));
 assert.deepEqual(await ev("window.__mock.checkArgs"),[false]);
 await ev("window.dispatchEvent(new Event('focus'));window.dispatchEvent(new Event('focus'))");
 await sleep(200);assert.equal(await ev("window.__mock.calls.check_update"),1);
 assert(await ev("Number(localStorage.getItem('ifoto-update-next-84h-v1'))-Date.now()>83*60*60*1000"));
 await ev("window.__mock.clockOffset=83*60*60*1000;window.dispatchEvent(new Event('focus'))");
 await sleep(200);assert.equal(await ev("window.__mock.calls.check_update"),1);
 await ev("window.__mock.clockOffset=85*60*60*1000;window.dispatchEvent(new Event('focus'))");
 await wait("window.__mock.calls.check_update===2");
 await ev("window.__mock.clockOffset=0");
 assert.deepEqual(await ev("window.__mock.checkArgs"),[false,false]);
 assert.equal(await ev("window.__mock.calls.download_update??0"),0);
 assert.equal(await ev("window.__mock.calls.install_update??0"),0);
 await ev("document.querySelector('[aria-label=Настройки]').click()");
 await wait("document.querySelector('.update-check-button')");
 await ev("window.__mock.checkFail=true;document.querySelector('.update-check-button').click()");
 await wait("document.querySelector('.update-dialog[open] .update-error')?.innerText.includes('Synthetic check failed')");
 assert.equal(await ev("window.__mock.checkArgs.at(-1)"),true);
 await ev("document.querySelector('.update-dialog .update-close').click()");
 await ev("window.__mock.checkFail=false;window.__mock.releaseVersion="+JSON.stringify(newer)+";document.querySelector('.update-check-button').click()");
 await wait("document.querySelector('.sidebar-update')&&document.querySelector('.update-dialog[open]')");
 assert(await ev("document.querySelector('.update-dialog').innerText.includes("+JSON.stringify(current)+")&&document.querySelector('.update-dialog').innerText.includes("+JSON.stringify(newer)+")"));
 assert.equal(await ev("window.__mock.calls.download_update??0"),0);
 await ev("document.querySelector('.update-dialog .update-close').click();localStorage.setItem('synthetic-update-version',"+JSON.stringify(newer)+")");
 await call('Page.reload');
 await wait("document.querySelector('.sidebar-update')");
 assert.equal(await ev("window.__mock.calls.check_update??0"),0,'A restart before the saved 84-hour deadline must not fetch; badge is advisory');
 await ev("window.dispatchEvent(new Event('focus'))");
 await sleep(200);assert.equal(await ev("window.__mock.calls.check_update??0"),0);
 await ev("document.querySelector('[aria-label=\"Свернуть панель\"]').click()");
 await wait("document.querySelector('.sidebar.rail .sidebar-update')");
 const badge=await screenshot('update-badge-rail');
 await ev("document.querySelector('.sidebar-update').click()");
 await wait("document.querySelector('.update-dialog[open]')");
 assert.equal(await ev("window.__mock.calls.download_update??0"),0);
 assert(await ev("![...document.querySelectorAll('.update-actions button')].some(x=>x.innerText==='Установить'||x.innerText==='Скачать обновление')"));
 assert.equal(await ev("window.__mock.calls.check_update??0"),0);
 await ev("document.querySelector('.update-actions button.primary').click()");
 await wait("document.querySelector('.update-actions button.primary')?.innerText==='Скачать обновление'");
 assert.deepEqual(await ev("window.__mock.checkArgs"),[true]);
 await ev("window.__mock.downloadFail=true;(()=>{const b=[...document.querySelectorAll('.update-actions button')].find(x=>x.innerText==='Скачать обновление');b.click();b.click()})()");
 await wait("document.querySelector('.update-error')?.innerText.includes('Synthetic download failed')");
 assert.equal(await ev("window.__mock.calls.download_update"),1);
 assert.equal(await ev("window.__mock.calls.install_update??0"),0);
 await ev("window.__mock.downloadFail=false;[...document.querySelectorAll('.update-actions button')].find(x=>x.innerText==='Скачать обновление').click()");
 await wait("[...document.querySelectorAll('.update-actions button')].some(x=>x.innerText==='Установить')");
 assert.equal(await ev("window.__mock.calls.install_update??0"),0);
 const ready=await screenshot('update-verified-install');
 await ev("document.querySelector('.update-dialog .update-close').click()");
 const beforeReadiness=await ev("window.__mock.calls.update_install_readiness??0");
 await sleep(2200);
 assert.equal(await ev("window.__mock.calls.update_install_readiness??0"),beforeReadiness,'No readiness polling while modal closed');
 await ev("document.querySelector('.sidebar-update').click()");
 await wait("window.__mock.calls.update_install_readiness>"+beforeReadiness);
 await ev("window.__mock.importActive=true;window.__mock.readinessReason='Synthetic receiver still active'");
 await wait("document.querySelector('.update-dialog .update-warning')&&[...document.querySelectorAll('.update-actions button')].find(x=>x.innerText==='Установить').disabled");
 assert.equal(await ev("window.__mock.calls.install_update??0"),0);
 await ev("window.__mock.importActive=false;window.__mock.importParked=true;window.__mock.importVerifying=true;window.__mock.readinessReason='Synthetic verification still active'");
 await wait("document.querySelector('.update-dialog .update-warning')?.innerText.includes('Synthetic verification')");
 await sleep(1800);
 assert(await ev("document.querySelector('.update-actions button.primary').disabled"),'A paused worker still verifying one file must block installation');
 await ev("window.__mock.importVerifying=false;window.__mock.readinessReason=null;window.__mock.importActive=true");
 await wait("!document.querySelector('.update-actions button.primary').disabled");
 assert(await ev("!document.querySelector('.update-dialog .update-warning')"),'Backend-ready parked queue does not block update even when stale UI says running');
 await ev("window.__mock.importActive=false;window.__mock.importParked=false;window.__mock.readinessReason='Synthetic temporarily stale'");
 await wait("document.querySelector('.update-dialog .update-warning')?.innerText.includes('Synthetic temporarily stale')");
 await ev("window.__mock.readinessFail=true");
 await wait("!document.querySelector('.update-actions button.primary').disabled");
 await ev("window.__mock.readinessFail=false;window.__mock.readinessReason=null");
 await wait("![...document.querySelectorAll('.update-actions button')].find(x=>x.innerText==='Установить').disabled");
 await ev("window.__mock.installFail=true;[...document.querySelectorAll('.update-actions button')].find(x=>x.innerText==='Установить').click()");
 await wait("document.querySelector('.update-error')?.innerText.includes('Synthetic install refused')");
 await ev("window.__mock.installFail=false;(()=>{const b=[...document.querySelectorAll('.update-actions button')].find(x=>x.innerText==='Установить');b.click();b.click()})()");
 await wait("[...document.querySelectorAll('.update-actions button')].some(x=>x.innerText==='Запущен'&&x.disabled)");
 assert.equal(await ev("window.__mock.calls.install_update"),2);
 assert.equal(errors.length,0);
 console.log('SCREENSHOTS',badge,ready);
 console.log('PASS startup old/prerelease no badge, manual error/recheck, newer badge on cold start and rail, verified download/manual installation, 84-hour due check, no restart/focus request, cached advisory manual recheck and manual force, authoritative receiver/verification block, stale-UI parked queue and idle allowed, readiness errors and closed-dialog polling, IPC failure/retry and duplicate guard, zero JS errors');
}finally{if(ws)ws.close();chrome.kill();server.close()}