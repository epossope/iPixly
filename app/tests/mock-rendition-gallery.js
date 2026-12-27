
const previousInvoke=window.__TAURI_INTERNALS__.invoke;
window.__TAURI_INTERNALS__.invoke=async(cmd,args={})=>{
 if(cmd==='list_rendition_gallery'){
  window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;
  return {session:7,tiles:window.__mock.renditionSettled?[]:[{id:1,token:'a'.repeat(64),tier:'medium',size:75,favorite:false,original_pending:true}],next:null};
 }
 if(cmd==='rendition_gallery_preview'){
  window.__mock.calls[cmd]=(window.__mock.calls[cmd]||0)+1;
  if(args.archivePath!=='F:/synthetic-archive'||args.session!==7||args.id!==1||args.token!=='a'.repeat(64))throw Error('invalid synthetic grant');
  return {data:'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jhV8AAAAASUVORK5CYII=',thumbnail:!args.full,original_pending:true};
 }
 return previousInvoke(cmd,args);
};
