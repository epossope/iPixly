window.__mock={calls:{},queued:[],previewClosed:[],scrollErrors:[]};
const TOTAL=5352;const liveFixture=!!window.__testLiveFixture;
let callbackId=0;const callbacks=new Map(),eventListeners=new Map();
function emitMock(event,payload){for(const [id,l] of eventListeners){if(l.event===event)callbacks.get(l.handler)?.({event,id,payload})}}
const palette=[['#657da9','#d2a78c'],['#314f67','#98b6bb'],['#7f694c','#d8b69b'],['#385e53','#b4b98e'],['#71597f','#c6a5d8'],['#546a88','#e3bb89']];
function thumb(i){const [a,b]=palette[i%palette.length];return 'data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="260" height="260"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop stop-color="'+a+'"/><stop offset="1" stop-color="'+b+'"/></linearGradient></defs><rect width="260" height="260" fill="url(#g)"/><circle cx="'+(65+i%100)+'" cy="75" r="26" fill="#fff" opacity=".45"/><path d="M0 240 90 90 165 188 210 140 260 220V260H0Z" fill="#182635" opacity=".68"/><text x="15" y="249" fill="#fff" font-size="14">SYNTH '+i+'</text></svg>')}
function f(i){const date=new Date(Date.UTC(2026,11,23-Math.floor(i/48))).toISOString();const path='/DCIM/100APPLE/SYNTH_'+String(i).padStart(5,'0')+(i%11===0?'.MOV':'.JPG');return {path,name:path.split('/').pop(),size:2048576+i,modified:Date.parse(date)*1e6,rel:'imported/'+path.split('/').pop(),iso:date}}
let resumed=false;
function summary(){return {total:5352,discovered:0,queued:resumed?5191:0,copying:0,verifying:0,done:161,paused:resumed?0:5191,error:0,source_unavailable:0,verified_bytes:161000000,known_total_bytes:5352000000,unknown_sizes:0}};
let n=0;const invoke=async(cmd,args={})=>{const m=window.__mock;m.calls[cmd]=(m.calls[cmd]||0)+1;
 switch(cmd){
 case 'get_config':return {archive:'F:/synthetic-archive',free_bytes:1e11,room:9e10,paused:false};
 case 'list_library':case 'search':return [];
 case 'get_manual_queue_summary':
 case 'get_queue_summary':return summary();
 case 'get_jobs':return [{id:1,state:'done',source:'apple_usb',transport:'apple_usb',rel_path:'imported/SYNTH_1.JPG',expected_size:1000000,bytes_done:1000000,attempts:1,last_error:null},{id:162,state:resumed?'queued':'paused',source:'apple_usb',transport:null,rel_path:'imported/SYNTH_162.JPG',expected_size:1000000,bytes_done:0,attempts:0,last_error:null}];
 case 'resume_queue':if(m.queueDelay)await new Promise(r=>setTimeout(r,m.queueDelay));if(m.failResume)throw Error('Synthetic source not available');resumed=true;return {config:{archive:'F:/synthetic-archive',free_bytes:1e11,room:9e10,paused:false},matched:5191,unavailable:0,pending:5191};
 case 'pause_queue':if(m.queueDelay)await new Promise(r=>setTimeout(r,m.queueDelay));resumed=false;return {archive:'F:/synthetic-archive',free_bytes:1e11,room:9e10,paused:true};
 case 'get_import_status':{const snap={total:5191,done:0,imported:0,duplicates:0,failed:0,paused:!resumed,running:resumed,errors:[]};if(m.statusDelay){m.statusPending=(m.statusPending??0)+1;try{await new Promise(r=>setTimeout(r,m.statusDelay))}finally{m.statusPending--}}return snap;}
 case 'plugin:event|listen':{const id=++callbackId;eventListeners.set(id,{event:args.event,handler:args.handler});return id;}
 case 'plugin:event|unlisten':eventListeners.delete(args.eventId);return;
 case 'usb_devices':return ['synthetic-device'];
 case 'usb_scan_start':n=0;return {token:'synthetic-token'};
 case 'usb_scan_poll':{n++;const start=args.offset,end=Math.min(TOTAL,start+args.limit),files=[],media={};for(let i=start;i<end;i++){const row=f(i);files.push(row);media[row.path]={primary:true,favorite:i%9===0,live_photo:i%13===0,companion:null,captured:Date.parse(row.iso)/1000,timezone:0,local_iso:row.iso};if(liveFixture&&i<=1)Object.assign(media[row.path],{primary:i===1,live_photo:true,favorite:true,companion:f(1-i).path});if(liveFixture&&i===2)Object.assign(media[row.path],{live_photo:true,companion:f(11).path});}return {phase:end===TOTAL?'done':'scanning',metadata_available:true,files,media,next_offset:end,loaded:TOTAL,error:null};}
 case 'usb_thumbnails':if(args.token!=='synthetic-token')throw Error('wrong scan token');return args.paths.map(p=>{const i=Number(p.match(/SYNTH_(\d+)/)[1]);if(liveFixture&&i===1){m.liveThumbAttempts=(m.liveThumbAttempts??0)+1;if(m.liveThumbAttempts===1)return null;}return thumb(i)});
 case 'usb_preview_open':return {kind:'image',path:null,data:thumb(10),quality:'thumbnail',message:null,companion:null};
 case 'usb_preview_close':m.previewClosed.push(args.request);return;
 case 'usb_scan_cancel':return;
 case 'usb_enqueue':{
    m.queued.push(args.paths.length);
    const total=args.paths.length;
    // Ignore a stale request's prepare event; then show correlated progress.
    emitMock('import:enqueue-progress',{request:'different-request',prepared:total,total,committed:false});
    for(let n=250;n<=total;n+=250){
        await new Promise(r=>setTimeout(r,35));
        emitMock('import:enqueue-progress',{request:args.request,prepared:n,total,committed:false});
    }
    await new Promise(r=>setTimeout(r,350));
    emitMock('import:enqueue-progress',{request:args.request,prepared:total,total,committed:false});
    await new Promise(r=>setTimeout(r,250));
    emitMock('import:enqueue-progress',{request:args.request,prepared:total,total,committed:true});
    m.committed=total;return {queued:total};
}
 case 'archive_thumbnails':return args.entries.map(()=>thumb(1));
 default:throw Error('Mock missing '+cmd)
 }};
window.__TAURI_INTERNALS__={invoke,convertFileSrc:p=>p,transformCallback:fn=>{const id=++callbackId;callbacks.set(id,fn);return id},unregisterCallback:id=>callbacks.delete(id),metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}}};
window.__TAURI_EVENT_PLUGIN_INTERNALS__={unregisterListener:(event,id)=>eventListeners.delete(id)};
