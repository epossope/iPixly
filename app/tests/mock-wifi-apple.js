window.__mock={calls:{},video:[],thumbnailAttempts:{},thumbnailVideoFail:1,thumbnailVideoNull:1};
const now=new Date().toISOString();
const row=(id,name,attrs={})=>({asset_id:id,asset_uuid:'synthetic-'+id,kind:'photo',favorite:false,hidden:false,taken_at_utc:'2026-12-23T00:30:00Z',date_source:'apple_capture',tz_offset_minutes:-120,imported_at:now,resource_kind:'original',rel_path:'imported/'+name,abs_path:'/synthetic/'+name,size:1234,sha256:'0'.repeat(64),...attrs});
const rows=[row(1,'SYNTH_VIDEO.MOV',{kind:'video'}),row(2,'SYNTH_RAW.DNG',{favorite:true}),row(3,'SYNTH_OLD.JPG',{imported_at:'2000-01-01 00:00:00'}),row(4,'SYNTH_HIDDEN.JPG',{hidden:true}),row(5,'SYNTH_LIVE.JPG',{live_companion_asset_id:6,live_companion_rel_path:'imported/SYNTH_MOTION.MOV'}),row(6,'SYNTH_MOTION.MOV',{kind:'video',live_is_motion:true})];
let callback=0; const callbacks=new Map(),listeners=new Map();
const emit=(event,payload)=>{for(const [id,l] of listeners)if(l.event===event)callbacks.get(l.handler)?.({event,id,payload});};
const delay=ms=>new Promise(r=>setTimeout(r,ms));
const thumb='data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="#567"/></svg>');
const invoke=async(cmd,args={})=>{window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;switch(cmd){
case 'get_config':return {archive:'F:/synthetic-archive',metadata_path:'F:/synthetic-meta',free_bytes:1e9,room:1e9,paused:false};
case 'list_library':case 'search':return rows;
case 'list_local_collection_items':return rows;
case 'list_local_albums':return [{id:1,uuid:'synthetic-album',name:'Тестовый альбом',visible_members:1}];
case 'list_local_album_items':return [rows[1]];
case 'usb_devices':return [];
case 'get_jobs':return [];
case 'get_queue_summary':return {total:0,discovered:0,queued:0,copying:0,verifying:0,done:0,paused:0,error:0,source_unavailable:0,verified_bytes:0,known_total_bytes:0,unknown_sizes:0};
case 'get_import_status':return {total:0,done:0,imported:0,duplicates:0,failed:0,paused:false,running:false,errors:[]};
case 'localsend_status':return window.__mock.receiver?{active:true,starting:false,accepting_offers:true,transferring:(window.__mock.accepted??0)>(window.__mock.received??0),address:'192.168.50.10:53317',pin:'123456',expires_seconds:600,accepted_files:window.__mock.accepted??0,received_files:window.__mock.received??0,received_bytes:(window.__mock.received??0)*1024*1024,failed_files:0,discovery:'announced'}:{active:false,starting:false,offer:null};
case 'localsend_interfaces':return [{ip:'192.168.50.10',label:'synthetic network',kind:'Ethernet'}];
case 'localsend_start':window.__mock.startArgs=args;window.__mock.receiver=true;return;
case 'localsend_stop':window.__mock.receiver=false;return;
case 'wifi_apple_discover':return {usb_count:1,network_count:1,both_count:1,ambiguous_count:0};
case 'wifi_apple_arm':if(window.__mock.slowArm)await new Promise(r=>setTimeout(r,400));return window.__mock.refuse?{armed:false,expires_in_seconds:0}:{armed:true,expires_in_seconds:300};
case 'wifi_apple_probe_selected':if(window.__mock.stageProbe){emit('wifi-apple:stage','waiting_usb');await delay(220);emit('wifi-apple:stage','waiting_network');await delay(220);emit('wifi-apple:stage','verifying');await delay(220);emit('wifi-apple:stage','checking_afc');await delay(220);}if(window.__mock.rejectProbe)throw 'Проводное подключение не отключено';if(window.__mock.slowProbe)await new Promise(r=>setTimeout(r,400));return {paired_tls:true,encrypted_afc:!window.__mock.failProof,dcim_directory:!window.__mock.failProof};
case 'wifi_apple_cancel':return;
case 'archive_thumbnails':{
 for(const row of args.entries)window.__mock.thumbnailAttempts[row.rel_path]=(window.__mock.thumbnailAttempts[row.rel_path]??0)+1;
 if(args.entries.some(x=>x.rel_path.endsWith('SYNTH_VIDEO.MOV'))&&window.__mock.thumbnailVideoFail>0){window.__mock.thumbnailVideoFail--;throw Error('Миниатюры заняты, повторите')}
 if(args.entries.some(x=>x.rel_path.endsWith('SYNTH_VIDEO.MOV'))&&window.__mock.thumbnailVideoNull>0){window.__mock.thumbnailVideoNull--;return args.entries.map(x=>x.rel_path.endsWith('SYNTH_VIDEO.MOV')?null:thumb)}
 return args.entries.map(()=>thumb);
}
case 'archive_video_open':{const force=!!args.forceTranscode;window.__mock.video.push(force);return {kind:'video',path:force?'/codec-test/h264.mp4':'/synthetic-invalid.mov',quality:force?'compatible':'original',data:null,message:null,companion:null}}
case 'archive_video_close':return;
case 'plugin:event|listen':{const id=++callback;listeners.set(id,{event:args.event,handler:args.handler});return id;}
case 'plugin:event|unlisten':listeners.delete(args.eventId);return;
default:throw Error('Mock missing '+cmd);
}};
window.__TAURI_INTERNALS__={invoke,convertFileSrc:p=>p,transformCallback:fn=>{const id=++callback;callbacks.set(id,fn);return id},unregisterCallback:id=>callbacks.delete(id),metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}}};
window.__TAURI_EVENT_PLUGIN_INTERNALS__={unregisterListener:()=>{}};