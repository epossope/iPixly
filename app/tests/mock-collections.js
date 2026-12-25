window.__mock={calls:{},video:[],thumbnailAttempts:{},thumbnailVideoFail:1,thumbnailVideoNull:1};
const now=new Date().toISOString();
const row=(id,name,attrs={})=>({asset_id:id,asset_uuid:'synthetic-'+id,kind:'photo',favorite:false,hidden:false,taken_at_utc:'2026-12-23T00:30:00Z',date_source:'apple_capture',tz_offset_minutes:-120,imported_at:now,resource_kind:'original',rel_path:'imported/'+name,abs_path:'/synthetic/'+name,size:1234,sha256:'0'.repeat(64),...attrs});
const rows=[row(1,'SYNTH_VIDEO.MOV',{kind:'video'}),row(2,'SYNTH_RAW.DNG',{favorite:true}),row(3,'SYNTH_OLD.JPG',{imported_at:'2000-01-01 00:00:00'}),row(4,'SYNTH_HIDDEN.JPG',{hidden:true}),row(5,'SYNTH_LIVE.JPG',{live_companion_asset_id:6,live_companion_rel_path:'imported/SYNTH_MOTION.MOV'}),row(6,'SYNTH_MOTION.MOV',{kind:'video',live_is_motion:true})];
let callback=0;
const thumb='data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="#567"/></svg>');
const invoke=async(cmd,args={})=>{window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;switch(cmd){
case 'get_config':return {archive:'F:/synthetic-archive',metadata_path:'F:/synthetic-meta',install_path:'F:/synthetic-install',free_bytes:1e9,room:1e9,paused:false};
case 'list_library':case 'search':return rows;
case 'mock_add_ephemeral':rows.push(row(-77,'SYNTH_FOLDER.JPG',{browse_session:123,available:true}));return;
case 'library_delete_prepare':{window.__mock.deleteEntries=args.entries;const live=args.entries.some(x=>x.asset_id===5);return {token:41,count:args.entries.length,file_count:args.entries.length+(live?1:0),bytes:1234*args.entries.length,live_count:live?1:0}}
case 'library_delete_commit':{window.__mock.deleteCommit=args;const selected=window.__mock.deleteEntries;for(const e of selected){for(let i=rows.length-1;i>=0;i--)if(rows[i].asset_id===e.asset_id||e.asset_id===5&&rows[i].asset_id===6)rows.splice(i,1)}return {removed:selected,failed:[],quarantine_path:'F:/synthetic-archive/.ifoto-trash'}}
case 'favorite':{const item=rows.find(x=>x.asset_id===args.assetId);if(item)item.favorite=args.favorite;return;}
case 'list_local_collection_items':return window.__mock.hideRaw?rows.filter(r=>r.asset_id!==2):rows;
case 'list_local_albums':return [{id:1,uuid:'synthetic-album',name:'Тестовый альбом',visible_members:1},{id:2,uuid:'apple-collection:person:'+('a'.repeat(64))+':11111111-1111-1111-1111-111111111111',name:'Синтетический человек',visible_members:1,unverified_person:false},{id:8,uuid:'apple-collection:person:'+('a'.repeat(64))+':88888888-8888-8888-8888-888888888888',name:'Группа без имени',visible_members:1,unverified_person:true},{id:3,uuid:'apple-collection:memory:'+('a'.repeat(64))+':22222222-2222-2222-2222-222222222222',name:'Пустая подборка',visible_members:0},{id:4,uuid:'apple-usb:'+('b'.repeat(64))+':33333333-3333-3333-3333-333333333333',name:'Поездка',visible_members:1}];
case 'list_apple_album_hierarchy':return [{album_id:4,source_scope:'b'.repeat(64),folders:[{uuid:'44444444-4444-4444-4444-444444444444',title:'Travel'},{uuid:'55555555-5555-5555-5555-555555555555',title:'Italy'}]}];
case 'list_apple_media_subtypes':return [{asset_id:3,kind:'screenshot'},{asset_id:4,kind:'panorama'},{asset_id:-7,kind:'front_camera'},{asset_id:2,kind:'invented'}];
case 'list_apple_locations':return [{asset_id:2,latitude:42.0,longitude:17.0},{asset_id:2,latitude:43.0,longitude:18.0},{asset_id:4,latitude:1.0,longitude:2.0},{asset_id:-9,latitude:5.0,longitude:6.0}];
case 'list_local_album_items':return rows.filter(r=>r.asset_id===(args.albumId===2||args.albumId===4?3:2));
case 'usb_devices':return [];
case 'get_jobs':return [];
case 'get_queue_summary':return {total:0,discovered:0,queued:0,copying:0,verifying:0,done:0,paused:0,error:0,source_unavailable:0,verified_bytes:0,known_total_bytes:0,unknown_sizes:0};
case 'get_import_status':return {total:0,done:0,imported:0,duplicates:0,failed:0,paused:false,running:!!window.__mock.forceImport,errors:[]};
case 'archive_thumbnails':{
 if(args.size===1600&&window.__mock.orientationImage)return args.entries.map(()=>window.__mock.orientationImage);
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