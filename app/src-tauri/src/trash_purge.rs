use super::*;
use std::time::{Instant,Duration};
use std::sync::atomic::AtomicU64;
const MARKER:&str="purge.json";
const MAX_FILE:u64=16*1024*1024*1024;
static NEXT:AtomicU64=AtomicU64::new(1);

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Payload{pub name:String,pub rel:String,pub size:u64,pub sha:String,pub identity:(u32,u64)}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct Manifest{version:u32,id:String,parts:Vec<Payload>}
#[derive(Clone,PartialEq,Eq)]
struct Selection{manifest:Manifest,remaining:Vec<usize>}
pub(crate) struct Plan{token:u64,root:PathBuf,session:u64,at:Instant,selection:Vec<Selection>}
fn manifest(op:&Path,id:&str)->Result<Manifest,String>{
    let parts=if manual::group_id(id){manual::purge_parts(op,id)?}else{
        let i=read_intent(op,id)?;
        vec![Payload{name:i.payload,rel:i.rel_path,size:i.size,sha:i.sha256,identity:(i.volume,i.file_index)}]
    };
    Ok(Manifest{version:1,id:id.into(),parts})
}
fn encoded(m:&Manifest)->Result<Vec<u8>,String>{serde_json::to_vec(m).map_err(|_|"Не удалось подготовить журнал окончательного удаления.".into())}
fn valid_marker(op:&Path,m:&Manifest)->Result<bool,String>{
    let path=op.join(MARKER);
    if is_absent(&path){return Ok(false)}
    let mut f=checked_handle(&path,false).map_err(io_error)?;
    let expect=encoded(m)?;
    let mut bytes=Vec::new();(&mut f).take(MAX_JOURNAL as u64+1).read_to_end(&mut bytes).map_err(io_error)?;
    if bytes!=expect{return Err("Повреждён журнал окончательного удаления. Удаление запрещено.".into())}
    Ok(true)
}
pub(super) fn marked(op:&Path)->bool{!is_absent(&op.join(MARKER))}
/// Read-only exact per-resource evidence. A durable marker must match the
/// complete journal, not merely exist. Extant payloads require original
/// NTFS identity and size; absent payloads require the exact purge marker.
pub(super) fn removal_evidence(op:&Path,id:&str)->Option<Vec<(Payload,crate::cleanup_delete::IntentionalRemoval)>>{
    use crate::cleanup_delete::IntentionalRemoval::{InTrash,Purged};
    let manifest=manifest(op,id).ok()?;let started=valid_marker(op,&manifest).ok()?;
    let mut out=Vec::new();
    for part in manifest.parts{
        let path=op.join(&part.name);
        if is_absent(&path){if started{out.push((part,Purged))}continue}
        let Ok(file)=checked_handle(&path,false)else{continue};let Ok(meta)=file.metadata()else{continue};
        if cleanup_file_identity(&file)==Some(part.identity)&&meta.len()==part.size&&meta.file_attributes()&(0x2|0x4|0x400)==0{out.push((part,InTrash))}
    }
    Some(out)
}
fn remaining(op:&Path,m:&Manifest)->Result<Vec<usize>,String>{
    let started=valid_marker(op,m)?;
    let mut out=Vec::new();
    for (n,p) in m.parts.iter().enumerate(){
        let path=op.join(&p.name);
        if is_absent(&path){if !started{return Err("В корзине не все файлы объекта. Сначала восстановите его.".into())}continue}
        let f=crate::cleanup_trash::open_rename_source(&path).map_err(io_error)?;
        if cleanup_file_identity(&f)!=Some(p.identity)||f.metadata().map_err(io_error)?.len()!=p.size{return Err("Файл корзины изменился. Обновите список.".into())}
        out.push(n);
    }
    Ok(out)
}
fn select(root:&Path,ids:&[String])->Result<Vec<Selection>,String>{
    let (trash,_root,_trash)=hold_trash(root,false)?.ok_or("Корзина пуста.")?;
    ids.iter().map(|id|{
        if !valid_id(id)&&!manual::group_id(id){return Err("Недопустимая запись корзины.".into())}
        let op=trash.join(id);let _hold=ordinary_dir(&op)?;
        let m=manifest(&op,id)?;let r=remaining(&op,&m)?;
        if r.is_empty(){return Err("Объект уже удалён из корзины.".into())}
        Ok(Selection{manifest:m,remaining:r})
    }).collect()
}
fn write_marker(op:&Path,m:&Manifest)->Result<(),String>{
    if valid_marker(op,m)?{return Ok(())}
    // Sync before any destructive call; publish by handle rename, no replacement.
    let temp=tempfile::Builder::new().prefix("purge-").tempfile_in(op).map_err(io_error)?;
    let (mut f,path)=temp.keep().map_err(|e|io_error(e.error))?;
    f.write_all(&encoded(m)?).map_err(io_error)?;f.sync_all().map_err(io_error)?;drop(f);
    let src=open_rename_source(&path).map_err(io_error)?;
    let dest=ordinary_dir(op)?;
    rename_no_replace(&src,&dest,MARKER).map_err(io_error)?;
    drop(src);
    if !valid_marker(op,m)?{return Err("Не удалось сохранить журнал окончательного удаления.".into())}
    Ok(())
}
fn purge_one(trash:&Path,s:&Selection,limit:usize)->Result<(u64,bool),String>{
    let op=trash.join(&s.manifest.id);let _dir=ordinary_dir(&op)?;
    let _intent=checked_handle(&op.join("intent.json"),false).map_err(io_error)?;
    if manifest(&op,&s.manifest.id)?!=s.manifest||remaining(&op,&s.manifest)?!=s.remaining{return Err("Выбранные записи корзины изменились. Подтвердите удаление заново.".into())}
    // All remaining group handles and content verified before first delete.
    let mut files=Vec::new();
    for n in &s.remaining{
        let p=&s.manifest.parts[*n];let path=op.join(&p.name);
        let mut f=open_rename_source(&path).map_err(io_error)?;
        if cleanup_file_identity(&f)!=Some(p.identity)||crate::cleanup_trash::hash_bounded_large(&mut f,MAX_FILE).map_err(io_error)?!=(p.size,p.sha.clone()){
            return Err("Содержимое объекта в корзине изменилось. Файлы этого объекта не удалены.".into())
        }
        files.push((p,path,f));
    }
    write_marker(&op,&s.manifest)?;
    let _marker=checked_handle(&op.join(MARKER),false).map_err(io_error)?;
    let mut bytes=0;
    for (n,(p,path,f)) in files.into_iter().enumerate(){
        if n>=limit{break}
        if crate::cleanup_trash::purge_handle(&f,&path).is_err(){break}
        drop(f);
        if !is_absent(&path){break}
        bytes+=p.size;
    }
    let complete=s.manifest.parts.iter().all(|p|is_absent(&op.join(&p.name)));
    Ok((bytes,complete))
}
pub(crate) fn prepare(app:&AppHandle,path:&str,ids:&[String])->Result<PurgePreview,String>{
    let s=app.state::<Mutex<AppState>>();let g=s.lock().map_err(|_|"Архив недоступен.")?;
    let ps=app.state::<TrashPurgeState>();let mut plan=ps.plan.lock().map_err(|_|"Выбор недоступен.")?;*plan=None;
    let worker=g.importer.as_ref().ok_or("Импортёр недоступен.")?;let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь завершения импорта.")?;
    let a=g.archive.as_ref().filter(|a|a.root.to_string_lossy()==path).ok_or("Выбран другой архив. Обновите список корзины.")?;
    queue_idle(a,worker)?;
    if !cleanup_idle(&app.state::<CleanupState>(),a)||!a.browse.status().done{return Err("Дождитесь завершения сканирования.".into())}
    let selection=select(&a.root,ids)?;
    let token=NEXT.fetch_add(1,Ordering::Relaxed);
    let files=selection.iter().map(|s|s.remaining.len()).sum();
    let bytes=selection.iter().flat_map(|s|s.remaining.iter().map(|n|s.manifest.parts[*n].size)).sum();
    *plan=Some(Plan{token,root:a.root.clone(),session:a.browse.session,at:Instant::now(),selection});
    Ok(PurgePreview{token,count:ids.len(),files,bytes})
}
pub(crate) fn commit(app:&AppHandle,path:&str,token:u64)->Result<Purged,String>{
    let s=app.state::<Mutex<AppState>>();let g=s.lock().map_err(|_|"Архив недоступен.")?;
    let ps=app.state::<TrashPurgeState>();let p=ps.plan.lock().map_err(|_|"Выбор недоступен.")?.take().ok_or("Срок подтверждения истёк или архив изменился. Подтвердите удаление заново.")?;
    let worker=g.importer.as_ref().ok_or("Импортёр недоступен.")?;let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь завершения импорта.")?;
    let a=g.archive.as_ref().filter(|a|a.root.to_string_lossy()==path&&a.root==p.root&&a.browse.session==p.session&&p.token==token&&p.at.elapsed()<=Duration::from_secs(300)).ok_or("Срок подтверждения истёк или архив изменился. Подтвердите удаление заново.")?;
    queue_idle(a,worker)?;
    if !cleanup_idle(&app.state::<CleanupState>(),a)||!a.browse.status().done{return Err("Дождитесь завершения сканирования.".into())}
    let (trash,_root,_trash)=hold_trash(&a.root,false)?.ok_or("Корзина пуста.")?;
    let mut result=Purged{purged:vec![],failed:vec![],bytes:0};
    for item in &p.selection{
        let id=item.manifest.id.clone();
        match purge_one(&trash,item,usize::MAX){
            Ok((bytes,complete))=>{result.bytes+=bytes;if complete{result.purged.push(id)}else{result.failed.push(RestoreFailure{operation_id:id,error:"Объект удалён не полностью. Повторите операцию с новым подтверждением.".into()})}}
            Err(error)=>result.failed.push(RestoreFailure{operation_id:id,error}),
        }
    }
    Ok(result)
}
#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->(tempfile::TempDir,PathBuf,String){
        let dir=tempfile::tempdir().unwrap();
        let root=dir.path().canonicalize().unwrap();
        let (trash,_r,_t)=hold_trash(&root,true).unwrap().unwrap();
        let id="op-synthetic-test-001".to_string();
        let op=trash.join(&id);fs::create_dir(&op).unwrap();
        let p=op.join("a.jpg");fs::write(&p,b"synthetic purge media").unwrap();
        let mut f=open_rename_source(&p).unwrap();let (size,sha)=hash(&mut f).unwrap();let (volume,file_index)=cleanup_file_identity(&f).unwrap();drop(f);
        write_intent(&op,&Intent{version:1,operation_id:id.clone(),asset_id:None,rel_path:"a.jpg".into(),payload:"a.jpg".into(),size,sha256:sha,volume,file_index}).unwrap();
        (dir,root,id)
    }
    #[test]
    fn exact_purge_keeps_live_file_and_journal(){
        let (_d,root,id)=fixture();let trash=root.join(TRASH);
        fs::write(root.join("a.jpg"),b"new original").unwrap();
        let plan=select(&root,&[id.clone()]).unwrap();let bytes=plan[0].manifest.parts[0].size;
        assert_eq!(removal_evidence(&trash.join(&id),&id).unwrap()[0].1,crate::cleanup_delete::IntentionalRemoval::InTrash);
        assert_eq!(purge_one(&trash,&plan[0],usize::MAX).unwrap(),(bytes,true));
        assert_eq!(removal_evidence(&trash.join(&id),&id).unwrap()[0].1,crate::cleanup_delete::IntentionalRemoval::Purged);
        fs::write(trash.join(&id).join(MARKER),b"invalid marker").unwrap();assert!(removal_evidence(&trash.join(&id),&id).is_none());
        assert_eq!(fs::read(root.join("a.jpg")).unwrap(),b"new original");
        assert!(trash.join(&id).join(MARKER).is_file());assert!(select(&root,&[id]).is_err());
    }
    #[test]
    fn stale_hardlink_and_changed_bytes_refused(){
        let (_d,root,id)=fixture();let trash=root.join(TRASH);let file=trash.join(&id).join("a.jpg");
        let p=select(&root,&[id.clone()]).unwrap();
        let link=root.join("other.jpg");fs::hard_link(&file,&link).unwrap();
        assert!(purge_one(&trash,&p[0],usize::MAX).is_err());assert!(link.exists());
        fs::remove_file(&link).unwrap();fs::write(&file,b"changed purge content").unwrap();
        assert!(purge_one(&trash,&p[0],usize::MAX).is_err());assert!(file.exists());assert!(!marked(&trash.join(id)));
    }
    #[test]
    fn group_interruption_resume_never_touches_originals(){
        let (_d,root,_)=fixture();let trash=root.join(TRASH);let id="grp-synthetic-test-001";let op=trash.join(id);fs::create_dir(&op).unwrap();
        let mut parts=Vec::new();
        for (n,ext) in ["jpg","mov"].iter().enumerate(){
            let name=format!("part-{n:02}.{ext}");let rel=format!("a.{ext}");let p=op.join(&name);
            fs::write(&p,b"synthetic group").unwrap();let mut f=open_rename_source(&p).unwrap();let (size,sha)=hash(&mut f).unwrap();let (volume,file_index)=cleanup_file_identity(&f).unwrap();drop(f);
            parts.push(serde_json::json!({"asset_id":n+1,"rel_path":rel,"payload":name,"size":size,"sha256":sha,"volume":volume,"file_index":file_index}));
        }
        fs::write(op.join("intent.json"),serde_json::to_vec(&serde_json::json!({"version":2,"operation_id":id,"is_live":true,"parts":parts})).unwrap()).unwrap();
        let p=select(&root,&[id.into()]).unwrap();let size=p[0].manifest.parts[0].size;
        assert_eq!(purge_one(&trash,&p[0],1).unwrap(),(size,false));
        assert!(manual::restore_group(&root,&trash,id).is_err());
        let next=select(&root,&[id.into()]).unwrap();assert_eq!(next[0].remaining,vec![1]);
        assert_eq!(purge_one(&trash,&next[0],usize::MAX).unwrap(),(size,true));
        assert!(select(&root,&[id.into()]).is_err());
        assert!(!root.join("a.jpg").exists());assert!(!root.join("a.mov").exists());
    }
}
