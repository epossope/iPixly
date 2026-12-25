import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
import http from 'node:http';
import {spawn} from 'node:child_process';
import assert from 'node:assert/strict';
const root=path.dirname(fileURLToPath(import.meta.url));
const dist=path.join(root,'../dist'),mock=fs.readFileSync(path.join(root,'mock-native-video.js'),'utf8')+"\nfor(let i=0;i<34;i++)rows.push(row(100+i,'DEMO_'+String(i+1).padStart(3,'0')+'.JPG',{taken_at_utc:new Date(Date.now()-Math.floor(i/14)*86400000).toISOString(),favorite:i%5===0,available:true}));\nconst scenes=[['#b6d2e0','#7197a0','#3d6364','#d8be8d'],['#e3b697','#8e7c99','#464d71','#f7dbad'],['#acc6ac','#608075','#314f43','#dfcd9a'],['#afbdcf','#75849f','#4e5872','#e1b58d'],['#e1c4ab','#b78e79','#635966','#f8dec6'],['#819da6','#a2c2bf','#476f76','#ece1be']];\nfunction demoArt(i){let [a,b,c,d]=scenes[Math.abs(i)%scenes.length];return 'data:image/svg+xml,'+encodeURIComponent('<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"300\" height=\"300\"><rect width=\"300\" height=\"300\" fill=\"'+a+'\"/><circle cx=\"'+(55+Math.abs(i*47)%180)+'\" cy=\"68\" r=\"32\" fill=\"'+d+'\"/><path d=\"M0 192 82 90 140 166 215 72 300 181V300H0\" fill=\"'+b+'\"/><path d=\"M0 235 96 151 170 215 250 140 300 193V300H0\" fill=\"'+c+'\"/><path d=\"M0 248 Q90 210 180 260T300 240V300H0\" fill=\"'+b+'\" opacity=\".65\"/></svg>')}\nconst orig=window.__TAURI_INTERNALS__.invoke;\nwindow.__TAURI_INTERNALS__.invoke=async(cmd,args={})=>{\n if(cmd==='archive_thumbnails')return args.entries.map(x=>demoArt(x.asset_id));\n if(cmd==='usb_thumbnails')return args.paths.map((x,i)=>demoArt(i+1));\n if(cmd==='get_config')return {...await orig(cmd,args),install_path:'F:/iPixly',archive:'G:/Photo Archive'};\n if(cmd==='cleanup_start')return {token:123};\n if(cmd==='cleanup_poll')return {progress:{total:39,examined:39,hashed:39,hashed_bytes:52000,decoded:27,decode_skipped:12,skipped:0,result_count:3,limited:false,done:true,cancelled:false},candidates:args.offset?[]:[101,104,108].map(asset_id=>({asset_id,rel_path:rows.find(r=>r.asset_id===asset_id).rel_path,browse_session:null,size:1234,reason:'small_file',group:null,score:null})),next:3};\n if(cmd==='cleanup_list_trash'||cmd==='cleanup_trash_list')return [{operation_id:'synthetic-trash-1',rel_path:'imported/DEMO_011.JPG',size:102400},{operation_id:'synthetic-trash-2',rel_path:'imported/DEMO_015.MOV',size:1050000}];\n if(cmd==='library_delete_prepare')return {token:41,count:args.entries.length,file_count:args.entries.length,bytes:102400,live_count:0};\n if(cmd==='get_browse_status')return {archive_path:'G:/Photo Archive',session:1,status:{found:39,examined:39,skipped:0,done:true,limited:false,revision:1}};\n if(cmd==='list_local_albums')return [{id:1,uuid:'synthetic-album',name:'Путешествия',visible_members:8},{id:2,uuid:'synthetic-album2',name:'Летние дни',visible_members:9}];\n if(cmd==='list_local_album_items')return rows.filter(r=>r.asset_id>=100).slice(args.albumId*5,args.albumId*5+8);\n if(cmd==='usb_scan_poll'){let names=Array.from({length:30},(_,i)=>'IMG_'+(1000+i)+(i%7===0?'.MOV':'.JPG'));let files=names.map((name,i)=>({path:'/DCIM/100APPLE/'+name,name,size:12345,modified:Date.parse(now)*1e6,rel:'imported/'+name,iso:new Date(Date.now()-Math.floor(i/15)*86400000).toISOString()}));let media=Object.fromEntries(files.map(f=>[f.path,{favorite:false,live_photo:false,companion:null,captured:Date.parse(f.iso)/1000,timezone:0,local_iso:f.iso}]));return {phase:'done',metadata_available:true,files,media,next_offset:files.length,loaded:files.length,error:null}}\n return orig(cmd,args)\n};\n";
const server=http.createServer((req,res)=>{
 let name=req.url==='/'?'index.html':req.url.replace(/^\//,'');
 if(name.includes('..'))return res.writeHead(404).end();
 let p=path.join(dist,name);
 if(!fs.existsSync(p))return res.writeHead(404).end();
 if(name==='index.html'){res.setHeader('Content-Type','text/html');res.end(fs.readFileSync(p,'utf8').replace('<head>','<head><script>'+mock+'</script>'));return}
 res.setHeader('Content-Type',name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':name.endsWith('.mp4')?'video/mp4':name.endsWith('.svg')?'image/svg+xml':'application/octet-stream');res.end(fs.readFileSync(p))
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const profiles=path.resolve(root,'../../target/ui-smoke'); fs.mkdirSync(profiles,{recursive:true}); const profile=fs.mkdtempSync(path.join(profiles,'design-review-'));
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
 await wait("document.querySelector('.archive-gallery') && document.querySelector('.photo-open')");

 const screenshots=[];
 const snap=async(name)=>{await sleep(250);const p=path.join(profile,name+'.png');fs.writeFileSync(p,Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));screenshots.push(p);};
 const nav=async(label)=>{await ev("document.querySelector('.sidebar-item[aria-label='+JSON.stringify("+JSON.stringify(label)+")+']')?.click()");};
 const findButton=async(text)=>ev("[...document.querySelectorAll('button')].find(x=>x.textContent.trim()==="+JSON.stringify(text)+")?.click()");
 const verify=async(name)=>{const a=await ev("(()=>{let p=document.querySelector('.content');let r=p.getBoundingClientRect();return {width:p.clientWidth,scroll:p.scrollWidth,out:[...p.querySelectorAll('button,input,select')].filter(e=>{let b=e.getBoundingClientRect();return b.width>0&&b.height>0&&b.right>r.right+2&&b.top<innerHeight&&b.bottom>0}).map(e=>e.getAttribute('aria-label')||e.title||e.textContent).slice(0,20)}})()");assert(a.scroll<=a.width+2&&a.out.length===0,name+' '+JSON.stringify(a));};
 await wait("document.querySelector('.archive-gallery .photo-open img')");
 for(const [theme,width,height] of [['light',1280,860],['dark',1280,860],['light',800,600],['dark',1000,700]]){
 await call('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});
 await ev("if(document.documentElement.dataset.theme!=="+JSON.stringify(theme)+")document.querySelector('.sidebar-theme').click()");await wait("document.documentElement.dataset.theme==="+JSON.stringify(theme));
 await nav('Медиатека');await wait("document.querySelector('.archive-gallery .photo-open img')");await verify('library '+width);await snap(theme+'-'+width+'-library');
 await ev("document.querySelector('.archive-gallery .photo-open').click()");await wait("document.querySelector('.photo-viewer .viewer-stage img')");await snap(theme+'-'+width+'-viewer');await ev("document.querySelector('.viewer-delete').click()");await wait("document.querySelector('.library-delete-dialog').open&&!document.querySelector('.library-delete-dialog .cancel-confirm').disabled");await snap(theme+'-'+width+'-confirm');await ev("document.querySelector('.library-delete-dialog .cancel-queue-actions button').click()");
 await nav('Избранное');await wait("document.querySelector('.archive-title h1')?.innerText==='Избранное'");await verify('favorites '+width);await snap(theme+'-'+width+'-favorites');
 await nav('Коллекции');await wait("document.querySelector('.collection-card .pin-art img')");await verify('collections '+width);await snap(theme+'-'+width+'-collections');
 await ev("document.querySelector('.collection-card').click()");await wait("document.querySelector('.collection-feed .photo-open')");await verify('detail '+width);await snap(theme+'-'+width+'-collection-detail');
 await ev("document.querySelector('.sidebar-settings').click()");await wait("document.querySelector('.storage-settings')");await verify('settings '+width);await snap(theme+'-'+width+'-settings');
 await nav('Медиатека');await wait("document.querySelector('.cleanup-action')");await ev("document.querySelector('.cleanup-action').click()");await wait("document.querySelector('.cleanup-panel')");await verify('cleanup '+width);await snap(theme+'-'+width+'-cleanup');
 await ev("document.querySelector('.cleanup-panel .primary')?.click()");await wait("document.querySelector('.cleanup-grid .card')");await verify('cleanup results '+width);await snap(theme+'-'+width+'-cleanup-results');await findButton('Корзина iPixly');await wait("document.querySelector('.trash-list label')");await verify('trash '+width);await snap(theme+'-'+width+'-trash');
 await ev("document.querySelector('[aria-label=\"Импорт\"][aria-expanded=false]')?.click()");await ev("window.__mock.usbEnabled=true;[...document.querySelectorAll('.sidebar-item')].find(x=>x.innerText.includes('iPhone по USB')).click()");await wait("document.querySelector('.usb-gallery .photo-open')");await verify('USB '+width);await snap(theme+'-'+width+'-usb');
 await ev("[...document.querySelectorAll('.sidebar-item')].find(x=>x.getAttribute('aria-label')==='Приём по Wi-Fi').click()");await wait("document.querySelector('.persistent-wifi:not([hidden]) .wifi-panel')");await verify('Wi-Fi '+width);await snap(theme+'-'+width+'-wifi');
 await ev("[...document.querySelectorAll('.sidebar-item')].find(x=>x.innerText.trim()==='Очередь').click()");await wait("document.querySelector('.queue-panel')");await verify('queue '+width);await snap(theme+'-'+width+'-queue');
 }
 assert.equal(errors.length,0);console.log('PASS real Vite entry point, responsive pages, synthetic mock, no overflow/JS errors');console.log('SCREENSHOTS',JSON.stringify(screenshots));
}finally{if(ws)ws.close();chrome.kill();server.close()}
