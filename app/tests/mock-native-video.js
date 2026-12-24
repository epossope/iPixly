window.__mock={calls:{},video:[],native:{opens:[],resizes:[],actions:[],stops:[]}};
let activeNative='',nativeStatus={ready:true,paused:true,ended:false,position:0,duration:60,volume:70,error:null};
const now=new Date().toISOString();
const row=(id,name,attrs={})=>({asset_id:id,asset_uuid:'synthetic-'+id,kind:'photo',favorite:false,hidden:false,taken_at_utc:'2026-12-23T00:30:00Z',date_source:'apple_capture',tz_offset_minutes:-120,imported_at:now,resource_kind:'original',rel_path:'imported/'+name,abs_path:name.endsWith('.JPG')?'data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="#567"/></svg>'):'/synthetic/'+name,size:1234,sha256:'0'.repeat(64),...attrs});
const rows=[row(1,'SYNTH_VIDEO.MOV',{kind:'video'}),row(2,'SYNTH_RAW.DNG',{favorite:true}),row(3,'SYNTH_OLD.JPG',{imported_at:'2000-01-01 00:00:00'}),row(4,'SYNTH_HIDDEN.JPG',{hidden:true}),row(5,'SYNTH_LIVE.JPG',{live_companion_asset_id:6,live_companion_rel_path:'imported/SYNTH_MOTION.MOV'}),row(6,'SYNTH_MOTION.MOV',{kind:'video',live_is_motion:true})];
let callback=0;
const thumb='data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="#567"/></svg>');
const invoke=async(cmd,args={})=>{window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;switch(cmd){
case 'get_config':return {archive:'F:/synthetic-archive',metadata_path:'F:/synthetic-meta',free_bytes:1e9,room:1e9,paused:false};
case 'list_library':case 'search':return rows;
case 'list_local_collection_items':return rows;
case 'list_local_albums':return [{id:1,uuid:'synthetic-album',name:'Тестовый альбом',visible_members:1}];
case 'list_local_album_items':return [rows[1]];
case 'usb_devices':return window.__mock.usbEnabled?['synthetic-iphone']:[];
case 'usb_scan_start':return {token:'synthetic-usb'};
case 'usb_scan_cancel':return;
case 'usb_scan_poll':{
 const names=['USB_VIDEO.MOV','USB_LIVE.JPG','USB_MOTION.MOV'];
 const files=names.map(name=>({path:'/DCIM/100APPLE/'+name,name,size:12345,modified:Date.parse(now)*1e6,rel:'imported/'+name,iso:now}));
 const media=Object.fromEntries(files.map(f=>[f.path,{favorite:false,live_photo:f.name==='USB_LIVE.JPG',companion:f.name==='USB_LIVE.JPG'?files[2].path:null,captured:Date.parse(now)/1000,timezone:0,local_iso:now}]));
 return {phase:'done',metadata_available:true,files,media,next_offset:files.length,loaded:files.length,error:null};
}
case 'usb_thumbnails':return args.paths.map(()=>thumb);
case 'usb_preview_open':{window.__mock.usbPreview=args.request;const isVideo=args.path.endsWith('.MOV');return {kind:isVideo?'video':'image',path:isVideo?'/codec-test/h264.mp4':null,data:thumb,quality:'original',message:null,companion:args.path.endsWith('USB_LIVE.JPG')?'/DCIM/100APPLE/USB_MOTION.MOV':null}}
case 'usb_live_preview_open':window.__mock.usbLive=args.request;return {kind:'video',path:'/codec-test/h264.mp4',data:thumb,quality:'original',message:null,companion:null};
case 'usb_preview_close':return;
case 'native_usb_video_open':window.__mock.native.usbOpens=(window.__mock.native.usbOpens??[]);window.__mock.native.usbOpens.push(args);activeNative=args.request;nativeStatus={ready:true,paused:true,ended:false,position:0,duration:60,volume:70,error:null};return {...nativeStatus};
case 'get_jobs':return [];
case 'get_queue_summary':return {total:0,discovered:0,queued:0,copying:0,verifying:0,done:0,paused:0,error:0,source_unavailable:0,verified_bytes:0,known_total_bytes:0,unknown_sizes:0};
case 'get_import_status':return {total:0,done:0,imported:0,duplicates:0,failed:0,paused:false,running:false,errors:[]};
case 'localsend_status':return window.__mock.wifiDrain?{active:true,starting:false,accepting_offers:false,transferring:true,pin:'123456',expires_seconds:0,offer:null,discovery:'announced'}:{active:false,starting:false,offer:null};
case 'archive_thumbnails':return args.entries.map(()=>window.__mock.missingLivePoster&&args.size===1600?null:thumb);
case 'archive_video_open':{const force=!!args.forceTranscode;window.__mock.video.push(force);return {kind:force?'video':'unavailable',path:force?'/codec-test/h264.mp4':null,quality:force?'compatible':'unavailable',data:null,message:null,companion:null}}
case 'archive_video_close':return;
case 'native_video_available':return !window.__mock.decoderAbsent;
case 'provision_official_decoder':await new Promise(r=>setTimeout(r,250));if(window.__mock.decoderDownloadFail)throw Error('Synthetic download failed');window.__mock.decoderAbsent=false;return true;
case 'provision_decoder_zip':if(window.__mock.decoderZipCancelled)return false;window.__mock.decoderAbsent=false;return true;
case 'native_video_open':window.__mock.native.opens.push(args);if(window.__mock.delayNative)await new Promise(r=>setTimeout(r,window.__mock.delayNative));if(window.__mock.native.stops.includes(args.request))throw Error('synthetic cancelled generation');if(window.__mock.rejectNative)throw Error('synthetic decoder failure');activeNative=args.request;nativeStatus={ready:false,paused:true,ended:false,position:0,duration:60,volume:70,error:null};return {...nativeStatus};
case 'native_video_status':if(window.__mock.delayStatus)await new Promise(r=>setTimeout(r,window.__mock.delayStatus));if(args.request!==activeNative)throw Error('stale request');nativeStatus.ready=true;return {...nativeStatus};
case 'native_video_resize':if(args.request!==activeNative)throw Error('stale request');window.__mock.native.resizes.push(args);return;
case 'native_video_action':if(args.request!==activeNative)throw Error('stale request');window.__mock.native.actions.push(args);if(args.action==='pause')nativeStatus.paused=true;if(args.action==='play')nativeStatus.paused=false;if(args.action==='seek')nativeStatus.position=args.number;if(args.action==='volume')nativeStatus.volume=args.number;return;
case 'native_video_stop':window.__mock.native.stops.push(args.request);if(args.request===activeNative)activeNative='';return;
case 'plugin:event|listen':return ++callback;
case 'plugin:event|unlisten':return;
default:throw Error('Mock missing '+cmd);
}};
window.__TAURI_INTERNALS__={invoke,convertFileSrc:p=>p,transformCallback:fn=>++callback,unregisterCallback:id=>{},metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}}};
window.__TAURI_EVENT_PLUGIN_INTERNALS__={unregisterListener:()=>{}};