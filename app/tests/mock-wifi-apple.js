window.__mock={calls:{},video:[],thumbnailAttempts:{},thumbnailVideoFail:1,thumbnailVideoNull:1};
const now=new Date().toISOString();
const row=(id,name,attrs={})=>({asset_id:id,asset_uuid:'synthetic-'+id,kind:'photo',favorite:false,hidden:false,taken_at_utc:'2026-12-23T00:30:00Z',date_source:'apple_capture',tz_offset_minutes:-120,imported_at:now,resource_kind:'original',rel_path:'imported/'+name,abs_path:'/synthetic/'+name,size:1234,sha256:'0'.repeat(64),...attrs});
const rows=[row(1,'SYNTH_VIDEO.MOV',{kind:'video'}),row(2,'SYNTH_RAW.DNG',{favorite:true}),row(3,'SYNTH_OLD.JPG',{imported_at:'2000-01-01 00:00:00'}),row(4,'SYNTH_HIDDEN.JPG',{hidden:true}),row(5,'SYNTH_LIVE.JPG',{live_companion_asset_id:6,live_companion_rel_path:'imported/SYNTH_MOTION.MOV'}),row(6,'SYNTH_MOTION.MOV',{kind:'video',live_is_motion:true})];
let callback=0; const callbacks=new Map(),listeners=new Map();
const emit=(event,payload)=>{for(const [id,l] of listeners)if(l.event===event)callbacks.get(l.handler)?.({event,id,payload});};
window.__mock.emit=emit;
const delay=ms=>new Promise(r=>setTimeout(r,ms));
const thumb='data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="#567"/></svg>');
const emptyQueue=()=>({total:0,discovered:0,queued:0,copying:0,verifying:0,done:0,paused:0,error:0,source_unavailable:0,verified_bytes:0,known_total_bytes:0,unknown_sizes:0});
const invoke=async(cmd,args={})=>{window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;switch(cmd){
case 'get_config':return {archive:'F:/synthetic-archive',metadata_path:'F:/synthetic-meta',free_bytes:1e9,room:1e9,paused:false};
case 'list_library':case 'search':return rows;
case 'list_local_collection_items':return rows;
case 'list_local_albums':return [{id:1,uuid:'synthetic-album',name:'Тестовый альбом',visible_members:1}];
case 'list_local_album_items':return [rows[1]];
case 'usb_devices':return window.__mock.cableAttached?['synthetic-cable-device']:[];
case 'get_jobs':return [];
case 'get_jobs_page':{
    const rows=[
        {id:103,source:'apple_usb',transport:'apple_wifi',state:'copying',rel_path:'imported/2026/IMG_0023.HEIC',attempts:1,expected_size:4389451},
        {id:102,source:'apple_usb',transport:'apple_wifi',state:'done',rel_path:'imported/2026/IMG_0022.MOV',attempts:1,expected_size:27203852,bytes_done:27203852},
        {id:101,source:'apple_usb',transport:'apple_wifi',state:'source_unavailable',rel_path:'imported/2026/IMG_0021.HEIC',attempts:2,expected_size:3728341}
    ];
    return {jobs:args.source==='wifi'&&args.filter==='all'?rows:[],next:null};
}
case 'get_manual_queue_summary':return {...emptyQueue(),...(window.__mock.manualSummary??{})};
case 'get_queue_summary':
    if(args.source==='wifi')return {...emptyQueue(),total:3,done:1,copying:1,source_unavailable:1,
        verified_bytes:27203852,known_total_bytes:35321644};
    return {...emptyQueue(),...(window.__mock.allSummary??window.__mock.manualSummary??{})};
case 'get_import_status':return {total:0,done:0,imported:0,duplicates:0,failed:0,paused:false,running:false,errors:[],...(window.__mock.manualProgress??{})};
case 'pause_queue':{window.__mock.manualProgress={total:3,done:0,paused:true,running:false};window.__mock.manualSummary={total:3,paused:3};return {archive:'F:/synthetic-archive',free_bytes:1e9,room:1e9,paused:true}}
case 'apple_auto_pause':{window.__mock.wifiPauseArgs=args;const d=window.__mock.autoStatus.devices.find(x=>x.id===args.id);d.queue_control='paused';d.pause_pending=true;d.active=true;return structuredClone(window.__mock.autoStatus)}
case 'apple_auto_resume':{window.__mock.wifiResumeArgs=args;const d=window.__mock.autoStatus.devices.find(x=>x.id===args.id);d.queue_control='running';d.pause_pending=false;d.pass_active=true;d.active=true;d.phase='syncing';return structuredClone(window.__mock.autoStatus)}
case 'apple_auto_cancel_pass':{window.__mock.wifiCancelArgs=args;const d=window.__mock.autoStatus.devices.find(x=>x.id===args.id);d.queue_control='cancelled';d.pause_pending=true;d.active=true;return structuredClone(window.__mock.autoStatus)}
case 'apple_auto_interfaces':return [{ip:'192.168.50.10',label:'synthetic network',kind:'Ethernet'},...(window.__mock.multiNetwork?[{ip:'192.168.50.20',label:'synthetic Wi-Fi',kind:'Wi-Fi'}]:[])];

case 'apple_auto_status':return structuredClone(window.__mock.autoStatus??{devices:[],can_enroll:false,available:false,reason:'Установите Apple Devices.'});
case 'apple_auto_set_enabled':{window.__mock.autoArgs=args;await delay(500);if(window.__mock.autoReject)throw 'Устройство недоступно.';const s=window.__mock.autoStatus;const d=s.devices.find(x=>x.id===args.id);d.enabled=args.enabled;d.phase=args.enabled?'waiting':'paused';return structuredClone(s)}
case 'apple_auto_sync_now':{window.__mock.autoSyncArgs=args;const s=window.__mock.autoStatus;const d=s.devices.find(x=>x.id===args.id);if(args.previewCheck){d.preview_check_available=false;d.preview_check={phase:'pending',candidates:0,checked:0,available:0}}else{d.phase='waiting';d.queued=3;d.last_sync='2026-12-23T10:00:00Z';}return structuredClone(s)}
case 'apple_auto_enroll':{window.__mock.autoEnrollArgs=args;const s=window.__mock.autoStatus;await delay(400);if(window.__mock.autoRefuse)throw 'Подключение отменено';if(window.__mock.autoRepair){const d=s.devices.find(x=>x.id==='opaque-3');if(!d)throw Error('missing existing phone');d.detail=null}else s.devices.push({id:'opaque-3',label:'iPhone 15',archive:'F:/synthetic-archive',enabled:false,phase:'paused',detail:null,last_sync:null,queued:0});s.can_enroll=false;return structuredClone(s)}
case 'apple_auto_open_setup':if(window.__mock.setupWebsiteRefuse)throw 'Недоступно';return;
case 'cloud_sync_status':return {feature_enabled:false,target:null,status:null};
case 'cloud_owner_status':{
 const m=window.__mock;if(args.bindingToken!=='a'.repeat(64)||Object.keys(args).length!==1)throw Error('bad owner status');
 return {state:m.cloudReady?(m.cloudState??'ready'):'unavailable',operation_id:m.cloudState?'b'.repeat(64):null,library_count:m.cloudState==='checked'?(m.cloudCount??1682):null,staged_bytes:m.cloudState==='checked'?(m.cloudStagedBytes??null):null};
}
case 'cloud_owner_begin':{
 const m=window.__mock;m.cloudBeginArgs=args;if(!m.cloudReady||args.bindingToken!=='a'.repeat(64)||(Object.keys(args).length!==2||typeof args.dark!=='boolean'))throw Error('bad owner begin');
 m.cloudState=m.cloudBeginState??'preparing_provider';return {state:m.cloudState,operation_id:'b'.repeat(64),library_count:null,staged_bytes:null};
}
case 'cloud_owner_cancel':{
 const m=window.__mock;m.cloudCancelArgs=args;if(args.bindingToken!=='a'.repeat(64)||args.operationId!=='b'.repeat(64)||Object.keys(args).length!==2)throw Error('bad owner cancel');
 m.cloudState='cancelling';return {state:m.cloudState,operation_id:'b'.repeat(64),library_count:null,staged_bytes:null};
}
case 'icloud_open_website':throw Error('retired website route invoked');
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