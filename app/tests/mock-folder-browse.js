window.__mock={calls:{},thumbs:[],oldPending:false,releaseOld:null,active:'F:/synthetic-before',session:1,revision:1};
const m=window.__mock;
const old={asset_id:11,asset_uuid:'old-fixture',kind:'photo',favorite:false,hidden:false,taken_at_utc:'2026-01-01T00:00:00Z',date_source:'file_modified',tz_offset_minutes:null,imported_at:'2026-01-01 00:00:00',resource_kind:'original',rel_path:'imported/OLD.JPG',abs_path:'',size:250,sha256:'a'.repeat(64),verified_import:true,available:true,browse_session:null};
function fresh(id,rel,kind='photo'){return {...old,asset_id:id,asset_uuid:'fresh-'+id,kind,resource_kind:'original',rel_path:rel,size:255,sha256:'',imported_at:'',verified_import:false,browse_session:2}}
const newer=[{...fresh(-1,'imported/NEW.JPG'),taken_at_utc:'2026-12-23T11:00:00Z'},{...fresh(-2,'imported/LATER.MOV','video'),taken_at_utc:'2026-12-23T09:00:00Z'},{...fresh(-3,'imported/ZZZ_NEWEST.JPG'),taken_at_utc:'2026-12-23T20:00:00Z'}];
const config=()=>({archive:m.active,metadata_path:'F:/synthetic-meta',install_path:'F:/synthetic-install',free_bytes:1e9,room:1e9,paused:false});
const thumb='data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="#4c90b4"/><path d="M0 100L32 50 70 95 100 60 128 100V128H0Z" fill="#a9dbc7"/></svg>');
let callback=0;const callbacks=new Map(),eventHandlers=new Map();m.emit=(event,payload)=>callbacks.get(eventHandlers.get(event))?.({event,payload,id:1});
const invoke=async(cmd,args={})=>{m.calls[cmd]=(m.calls[cmd]||0)+1;switch(cmd){
  case 'get_config':return config();
  case 'get_jobs':return [];
  case 'get_manual_queue_summary':
 case 'get_queue_summary':return {total:0,archived_done:0,discovered:0,queued:0,copying:0,verifying:0,done:0,paused:0,error:0,source_unavailable:0,verified_bytes:0,known_total_bytes:0,unknown_sizes:0};
  case 'get_import_status':return {total:0,done:0,imported:0,duplicates:0,failed:0,paused:false,running:false,errors:[]};
  case 'usb_devices':return [];
  case 'plugin:window|is_maximized':return false;
  case 'plugin:event|listen':eventHandlers.set(args.event,args.handler);return ++callback;
  case 'plugin:event|unlisten':return;
  case 'pick_folder':return 'F:/synthetic-after/Imported';
  case 'set_archive':m.picked=args.path;if(args.path!=='F:/synthetic-after/Imported')throw Error('Wrong selected alias');m.active='F:/synthetic-after';m.session=2;m.revision=1;return config();
  case 'get_browse_status':{const rev=m.revision;const current=m.session;return{archive_path:m.active,session:current,status:{found:m.foundOverride??(current===1?1:rev),examined:rev,skipped:(m.unavailable||0)+(m.excluded||0),unavailable:m.unavailable||0,excluded:m.excluded||0,done:m.scanning!==true&&(current===1||rev>=2),limited:!!m.limitReason,limit_reason:m.limitReason||null,revision:rev}}}
  case 'list_library':case 'search':{
    if(args.archivePath!==m.active)throw Error('Wrong archive');
    if(cmd==='search'&&m.session===1&&args.query==='slow'){m.oldPending=true;return new Promise(resolve=>{m.releaseOld=()=>resolve([old])})}
    return m.session===1?[old]:newer.slice(0,m.revision);
  }
  case 'archive_thumbnails':m.thumbs.push({archive:args.archivePath,entries:args.entries,size:args.size});
     for(const e of args.entries)if(e.asset_id<0&&(e.browse_session!==2||args.archivePath!=='F:/synthetic-after'))throw Error('Missing current browse grant');
          if(args.size===1600&&m.failFull){m.failFull--;throw Error('thumbnail service busy')}
     return args.entries.map(()=>thumb);
  case 'refresh_folder_browse':return;
  case 'native_video_available':return false;
  case 'archive_video_open':m.lastVideo=args;if(args.assetId!==-2||args.browseSession!==2||args.archivePath!==m.active||args.relPath!=='imported/LATER.MOV')throw Error('Wrong browse video grant');return {kind:'video',path:'/codec-test/h264.mp4',quality:'compatible',data:null,message:null,companion:null};
  case 'archive_video_close':return;
  default:throw Error('Mock missing '+cmd);
}};
window.__TAURI_INTERNALS__={invoke,convertFileSrc:p=>p,transformCallback:fn=>{const id=++callback;callbacks.set(id,fn);return id},unregisterCallback:id=>{},metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}}};
window.__TAURI_EVENT_PLUGIN_INTERNALS__={unregisterListener:()=>{}};
