const firstArchive='F:/synthetic-archive', secondArchive='G:/other-synthetic-archive';
window.__mock={calls:{},queued:[],previewClosed:[],scrollErrors:[],archive:firstArchive,archives:[firstArchive],startup:false,queues:[],actions:[]};
const TOTAL=10000;
const palette=[['#657da9','#d2a78c'],['#314f67','#98b6bb'],['#7f694c','#d8b69b'],['#385e53','#b4b98e'],['#71597f','#c6a5d8'],['#546a88','#e3bb89']];
function thumb(i){const [a,b]=palette[i%palette.length];return 'data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="260" height="260"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop stop-color="'+a+'"/><stop offset="1" stop-color="'+b+'"/></linearGradient></defs><rect width="260" height="260" fill="url(#g)"/><circle cx="'+(65+i%100)+'" cy="75" r="26" fill="#fff" opacity=".45"/><path d="M0 240 90 90 165 188 210 140 260 220V260H0Z" fill="#182635" opacity=".68"/><text x="15" y="249" fill="#fff" font-size="14">SYNTH '+i+'</text></svg>')}
function f(i){const date=new Date(Date.UTC(2026,11,23-Math.floor(i/48))).toISOString();const path='/DCIM/100APPLE/SYNTH_'+String(i).padStart(5,'0')+(i%11===0?'.MOV':'.JPG');return {path,name:path.split('/').pop(),size:2048576+i,modified:Date.parse(date)*1e6,rel:'imported/'+path.split('/').pop(),iso:date}}
let n=0;const invoke=async(cmd,args={})=>{const m=window.__mock;m.calls[cmd]=(m.calls[cmd]||0)+1;
 switch(cmd){
 case 'get_config':return {archive:m.archive,manual_archives:m.archives,free_bytes:1e11,room:9e10,paused:false};
 case 'mini_startup':return {enabled:m.startup,available:true};
 case 'mini_set_startup':m.startup=args.enabled;return {enabled:m.startup,available:true};
 case 'pick_folder':return m.archive===firstArchive?secondArchive:firstArchive;
 case 'set_archive':m.archive=args.path;m.archives=[firstArchive,secondArchive];return {archive:m.archive,manual_archives:m.archives,free_bytes:1e11,room:9e10,paused:false};
 case 'background_manual_queues':return m.queues;
 case 'background_manual_action':m.actions.push(structuredClone(args));return;
 case 'list_library':case 'search':case 'get_jobs':return [];
 case 'get_import_status':return {total:0,done:0,imported:0,duplicates:0,failed:0,paused:false,running:false,errors:[]};
 case 'plugin:event|listen':return 1;
 case 'plugin:event|unlisten':return;
 case 'usb_devices':return m.archives.length>1?['synthetic-device','other-synthetic-device']:['synthetic-device'];
 case 'usb_scan_start':if(args.archive!==m.archive)throw Error('wrong archive');n=0;return {token:args.device==='synthetic-device'?'synthetic-token':'other-synthetic-token'};
 case 'usb_scan_poll':{n++;const start=args.offset,end=Math.min(TOTAL,start+args.limit),files=[],media={};for(let i=start;i<end;i++){const row=f(i);files.push(row);media[row.path]={favorite:i%9===0,live_photo:i%13===0,companion:null,captured:Date.parse(row.iso)/1000,timezone:0,local_iso:row.iso};}return {phase:end===TOTAL?'done':'scanning',metadata_available:true,files,media,next_offset:end,loaded:TOTAL,error:null};}
 case 'usb_thumbnails':if(!['synthetic-token','other-synthetic-token'].includes(args.token))throw Error('wrong scan token');return args.paths.map(p=>thumb(Number(p.match(/SYNTH_(\d+)/)[1])));
 case 'usb_preview_open':return {kind:'image',path:null,data:thumb(10),quality:'thumbnail',message:null,companion:null};
 case 'usb_delete_capability':return {state:'synthetic',driver_delete:null,message:'Проверка синтетического устройства; ничего не удалено.'};
 case 'usb_preview_close':m.previewClosed.push(args.request);return;
 case 'usb_scan_cancel':return;
 case 'usb_enqueue':m.queued.push(args.paths.length);return {queued:args.paths.length};
 case 'archive_thumbnails':return args.entries.map(()=>thumb(1));
 default:throw Error('Mock missing '+cmd)
 }};
window.__TAURI_INTERNALS__={invoke,convertFileSrc:p=>p,transformCallback:()=>1,unregisterCallback:()=>{},metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}}};