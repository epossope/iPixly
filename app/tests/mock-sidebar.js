window.__mock={calls:{},video:[],thumbnailAttempts:{},thumbnailVideoFail:1,thumbnailVideoNull:1};
const now=new Date().toISOString();
const row=(id,name,attrs={})=>({asset_id:id,asset_uuid:'synthetic-'+id,kind:'photo',favorite:false,hidden:false,taken_at_utc:'2026-12-23T00:30:00Z',date_source:'apple_capture',tz_offset_minutes:-120,imported_at:now,resource_kind:'original',rel_path:'imported/'+name,abs_path:'/synthetic/'+name,size:1234,sha256:'0'.repeat(64),...attrs});
const rows=[row(1,'SYNTH_VIDEO.MOV',{kind:'video'}),row(2,'SYNTH_RAW.DNG',{favorite:true}),row(3,'SYNTH_OLD.JPG',{imported_at:'2000-01-01 00:00:00'}),row(4,'SYNTH_HIDDEN.JPG',{hidden:true}),row(5,'SYNTH_LIVE.JPG',{live_companion_asset_id:6,live_companion_rel_path:'imported/SYNTH_MOTION.MOV'}),row(6,'SYNTH_MOTION.MOV',{kind:'video',live_is_motion:true})];
let callback=0;
const thumb='data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="#567"/></svg>');
const invoke=async(cmd,args={})=>{window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;switch(cmd){
case 'get_config':return {archive:'F:/synthetic-archive',metadata_path:'F:/synthetic-meta',install_path:String.fromCharCode(92,92,63,92)+'F:'+String.fromCharCode(92)+'synthetic-install',free_bytes:1e9,room:1e9,paused:false};
case 'list_library':case 'search':return rows;
case 'list_local_collection_items':return rows;
case 'list_local_albums':return [{id:1,uuid:'synthetic-album',name:'Тестовый альбом',visible_members:1}];
case 'list_local_album_items':return [rows[1]];
case 'usb_devices':if(window.__mock.usbDiscoveryError)throw window.__mock.usbDiscoveryError;return window.__mock.usbConnected?['synthetic-device']:[];
case 'plugin:window|is_maximized':return !!window.__mock.maximized;
case 'plugin:window|toggle_maximize':window.__mock.maximized=!window.__mock.maximized;return;
case 'plugin:window|minimize':case 'plugin:window|close':return;
case 'cleanup_start':return {token:123};
case 'cleanup_poll':return {progress:{total:2,examined:2,hashed:2,hashed_bytes:2468,decoded:0,decode_skipped:2,skipped:0,result_count:1,limited:false,done:true,cancelled:false},candidates:args.offset?[]:[{asset_id:3,rel_path:'imported/SYNTH_OLD.JPG',browse_session:null,size:1234,reason:'small_file',group:null,score:null}],next:1};
case 'cleanup_cancel':return;
case 'get_jobs':return [];
case 'usb_scan_start':return {token:'synthetic-token'};
case 'usb_scan_cancel':return;
case 'usb_scan_poll':return {phase:'done',metadata_available:true,files:[],media:{},next_offset:0,loaded:0,error:null,counts:{loaded_resources:0,loaded_photos:0,loaded_videos:0,loaded_live_candidates:0,loaded_items:0,scanned_candidates:0,excluded_or_unknown:1,visible_db_rows:1,visible_db_missing:1,excluded_db_rows:0,non_dcim_visible_rows:0}};
case 'pick_folder':return 'F:/synthetic-archive-new';
case 'set_archive':return {archive:args.path,metadata_path:'F:/synthetic-meta',install_path:String.fromCharCode(92,92,63,92)+'F:'+String.fromCharCode(92)+'synthetic-install',free_bytes:1e9,room:1e9,paused:false};
case 'get_queue_summary':return {total:0,discovered:0,queued:0,copying:0,verifying:0,done:0,paused:0,error:0,source_unavailable:0,verified_bytes:0,known_total_bytes:0,unknown_sizes:0};
case 'get_import_status':return {total:0,done:0,imported:0,duplicates:0,failed:0,paused:false,running:false,errors:[]};
case 'localsend_status':return {active:false,starting:false,offer:null};
case 'archive_thumbnails':{
 for(const row of args.entries)window.__mock.thumbnailAttempts[row.rel_path]=(window.__mock.thumbnailAttempts[row.rel_path]??0)+1;
 if(args.entries.some(x=>x.rel_path.endsWith('SYNTH_VIDEO.MOV'))&&window.__mock.thumbnailVideoFail>0){window.__mock.thumbnailVideoFail--;throw Error('Миниатюры заняты, повторите')}
 if(args.entries.some(x=>x.rel_path.endsWith('SYNTH_VIDEO.MOV'))&&window.__mock.thumbnailVideoNull>0){window.__mock.thumbnailVideoNull--;return args.entries.map(x=>x.rel_path.endsWith('SYNTH_VIDEO.MOV')?null:thumb)}
 return args.entries.map(()=>thumb);
}
case 'archive_video_open':{const force=!!args.forceTranscode;window.__mock.video.push(force);return {kind:'video',path:force?'/codec-test/h264.mp4':'/synthetic-invalid.mov',quality:force?'compatible':'original',data:null,message:null,companion:null}}
case 'archive_video_close':return;
case 'plugin:event|listen':return ++callback;
case 'plugin:event|unlisten':return;
default:throw Error('Mock missing '+cmd);
}};
window.__TAURI_INTERNALS__={invoke,convertFileSrc:p=>p,transformCallback:fn=>++callback,unregisterCallback:id=>{},metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}}};
window.__TAURI_EVENT_PLUGIN_INTERNALS__={unregisterListener:()=>{}};