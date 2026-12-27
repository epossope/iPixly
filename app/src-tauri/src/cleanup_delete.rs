//! Reversible cleanup of explicitly selected, completed-analysis candidates.
//! No permanent delete, no copy/unlink fallback, no change to album identities,
//! catalog hashes or historical jobs. The original relative path remains in
//! the catalog; its absence removes it from online browsing. Re-import may
//! restore that path, and restoring from quarantine will never overwrite it.
//! The intent is flushed before a same-volume handle rename. After a crash,
//! the exact payload's presence is authoritative: source-only intents are not
//! exposed as deleted, destination-only intents are restorable, and collisions
//! are retained rather than resolved destructively.

use crate::{cleanup::{CleanupProof,CleanupRef,CleanupState},state::{AppState,Archive}};
use serde::{Deserialize,Serialize};
use std::{collections::HashSet,sync::Mutex};
use tauri::{AppHandle,Manager,WebviewWindow};

const MAX_SELECTION:usize=128;
/// Evidence of an intentional quarantine move or a confirmed permanent purge,
/// not evidence of a currently saved original. Only exact journal resources
/// are represented. Cache lives within a single archive writer lease.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum IntentionalRemoval { InTrash, Purged }
#[derive(Default)]
pub(crate) struct RemovalEvidence {
    entries:Option<std::collections::HashMap<(String,u64,String),IntentionalRemoval>>,
}
impl RemovalEvidence {
    pub(crate) fn classify(&mut self,root:&std::path::Path,rel:&str,size:u64,sha:&str)->Option<IntentionalRemoval>{
        // Do not treat a present/corrupt/replaced file as deliberate removal.
        #[cfg(windows)]{
            if !windows_impl::missing_original(root,rel){return None}
            let entries=self.entries.get_or_insert_with(||windows_impl::verified_removal_evidence(root));
            entries.get(&(rel.to_owned(),size,sha.to_ascii_lowercase())).copied()
        }
        #[cfg(not(windows))]{let _=(root,rel,size,sha);None}
    }
}

/// Exact positive removal evidence for cloud dedup under the already-held
/// importer gate. Missing/unreadable evidence never proves a user wanted a
/// deleted original restored. Never read arbitrary media, only managed journal.
#[cfg(all(windows,feature="experimental-cloud-sync-app"))]
pub(crate) fn known_removed_content(root:&std::path::Path,size:u64,sha:&str)->Result<bool,String>{
    windows_impl::known_removed_content(root,size,sha)
}
#[derive(Serialize)]
pub struct Failure { #[serde(flatten)] entry:CleanupRef, error:String }
#[derive(Serialize)]
pub struct Removed { removed:Vec<CleanupRef>, failed:Vec<Failure>, quarantine_path:String, remaining_results:Option<usize> }
#[derive(Serialize)]
pub struct TrashEntry { operation_id:String, rel_path:String, size:u64, file_count:usize, is_live:bool, purge_started:bool }
#[derive(Serialize)]
pub struct RestoreFailure { operation_id:String,error:String }
#[derive(Serialize)]
pub struct Restored { restored:Vec<String>,failed:Vec<RestoreFailure> }

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq,Hash)]
pub struct LibraryDeleteRef { asset_id:i64,browse_session:Option<u64> }
#[derive(Serialize)]
pub struct LibraryDeletePreview { token:u64,count:usize,file_count:usize,bytes:u64,live_count:usize }
#[derive(Serialize)]
pub struct LibraryDeleteFailure { #[serde(flatten)] entry:LibraryDeleteRef,error:String }
#[derive(Serialize)]
pub struct LibraryRemoved { removed:Vec<LibraryDeleteRef>,failed:Vec<LibraryDeleteFailure>,quarantine_path:String }
#[derive(Default)]
pub struct LibraryDeleteState {
    #[cfg(windows)] plan:Mutex<Option<windows_impl::manual::Plan>>,
}
#[derive(Default)]
pub struct TrashPurgeState { #[cfg(windows)] plan:Mutex<Option<windows_impl::purge::Plan>> }
#[derive(Serialize)]
pub struct PurgePreview {token:u64,count:usize,files:usize,bytes:u64}
#[derive(Serialize)]
pub struct Purged {purged:Vec<String>,failed:Vec<RestoreFailure>,bytes:u64}
#[tauri::command]
pub async fn cleanup_purge_prepare(window:WebviewWindow,app:AppHandle,archive_path:String,operation_ids:Vec<String>)->Result<PurgePreview,String>{
 if window.label()!="main"||operation_ids.is_empty()||operation_ids.len()>MAX_SELECTION||operation_ids.iter().collect::<HashSet<_>>().len()!=operation_ids.len(){return Err("Выберите от 1 до 128 разных объектов корзины.".into())}
 #[cfg(windows)]{tauri::async_runtime::spawn_blocking(move||windows_impl::purge::prepare(&app,&archive_path,&operation_ids)).await.map_err(|_|"Подготовка удаления прервана.")?}
 #[cfg(not(windows))]{let _=(app,archive_path,operation_ids);Err("Окончательное удаление поддерживается на локальном диске NTFS в Windows.".into())}
}
#[tauri::command]
pub async fn cleanup_purge_commit(window:WebviewWindow,app:AppHandle,archive_path:String,token:u64,confirm:bool)->Result<Purged,String>{
 if window.label()!="main"||!confirm{return Err("Подтвердите окончательное удаление файлов.".into())}
 #[cfg(windows)]{tauri::async_runtime::spawn_blocking(move||windows_impl::purge::commit(&app,&archive_path,token)).await.map_err(|_|"Удаление прервано. Откройте корзину и проверьте оставшиеся файлы.")?}
 #[cfg(not(windows))]{let _=(app,archive_path,token);Err("Окончательное удаление поддерживается на локальном диске NTFS в Windows.".into())}
}
#[tauri::command]
pub async fn library_delete_prepare(window:WebviewWindow,app:AppHandle,archive_path:String,entries:Vec<LibraryDeleteRef>)->Result<LibraryDeletePreview,String>{
    if window.label()!="main"||entries.is_empty()||entries.len()>MAX_SELECTION{return Err("Выберите от 1 до 128 объектов локальной медиатеки".into())}
    #[cfg(windows)]
    {tauri::async_runtime::spawn_blocking(move||windows_impl::manual::prepare(&app,&archive_path,&entries)).await.map_err(|_|"Не удалось подтвердить выбранные файлы")?}
    #[cfg(not(windows))]
    {let _=(app,archive_path,entries);Err("Безопасное перемещение доступно на Windows.".into())}
}
#[tauri::command]
pub async fn library_delete_commit(window:WebviewWindow,app:AppHandle,archive_path:String,token:u64,confirm:bool)->Result<LibraryRemoved,String>{
    if window.label()!="main"||!confirm{return Err("Подтвердите перемещение в корзину iPixly.".into())}
    #[cfg(windows)]
    {tauri::async_runtime::spawn_blocking(move||windows_impl::manual::commit(&app,&archive_path,token)).await.map_err(|_|"Перемещение прервано. Проверьте корзину iPixly.")?}
    #[cfg(not(windows))]
    {let _=(app,archive_path,token);Err("Безопасное перемещение доступно на Windows.".into())}
}

/// V2 journal paths suppressed together during an interrupted logical move.
/// No data mutation on library read; the restore command reconciles payloads.
pub(crate) fn quarantined_group_paths(a:&Archive)->HashSet<String>{
    #[cfg(windows)] {windows_impl::manual::missing_paths(a).unwrap_or_default()}
    #[cfg(not(windows))] {let _=a;HashSet::new()}
}
#[tauri::command]
pub async fn cleanup_remove(window:WebviewWindow,app:AppHandle,archive_path:String,token:u64,entries:Vec<CleanupRef>,confirm:bool)->Result<Removed,String>{
    if window.label()!="main"{return Err("Очистка доступна только в главном окне".into())}
    if !confirm||entries.is_empty()||entries.len()>MAX_SELECTION{return Err("Подтвердите выбор: не более 128 файлов за один раз.".into())}
    #[cfg(windows)]
    { tauri::async_runtime::spawn_blocking(move||windows_impl::remove(&app,&archive_path,token,&entries)).await.map_err(|_|"Операция прервана. Проверьте корзину iPixly.".to_owned())? }
    #[cfg(not(windows))]
    { let _=(app,archive_path,token,entries);Err("Безопасное перемещение доступно на Windows.".into()) }
}
#[tauri::command]
pub async fn cleanup_trash_list(window:WebviewWindow,app:AppHandle,archive_path:String)->Result<Vec<TrashEntry>,String>{
    if window.label()!="main"{return Err("Очистка доступна только в главном окне".into())}
    #[cfg(windows)]
    { tauri::async_runtime::spawn_blocking(move||{
        let state=app.state::<Mutex<AppState>>();let g=state.lock().map_err(|_|"Архив недоступен")?;
        let a=g.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Архив изменился")?;
        windows_impl::list(a)
    }).await.map_err(|_|"Не удалось прочитать корзину".to_owned())? }
    #[cfg(not(windows))]
    { let _=(app,archive_path);Ok(vec![]) }
}
/// Exact operation IDs only; no archive media paths or quarantine URLs leave this command.
#[tauri::command]
pub async fn cleanup_trash_thumbnails(window:WebviewWindow,app:AppHandle,archive_path:String,operation_ids:Vec<String>)->Result<Vec<Option<String>>,String>{
    if window.label()!="main"||operation_ids.is_empty()||operation_ids.len()>8||operation_ids.iter().collect::<HashSet<_>>().len()!=operation_ids.len(){return Err("Недопустимый пакет миниатюр корзины".into())}
    #[cfg(windows)]{
        let (root,session,stop)={
            let state=app.state::<Mutex<AppState>>();let g=state.lock().map_err(|_|"Архив недоступен")?;
            let a=g.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Архив изменился")?;
            (a.root.clone(),a.browse.session,a.browse.cancel_flag())
        };
        let worker_app=app.clone();
        let task=tauri::async_runtime::spawn_blocking(move||windows_impl::trash_thumbnails(&worker_app,&root,&operation_ids,stop));
        let result=tokio::time::timeout(std::time::Duration::from_secs(30),task).await.map_err(|_|"Миниатюры корзины заняты")?.map_err(|_|"Миниатюры корзины недоступны")?;
        let state=app.state::<Mutex<AppState>>();let g=state.lock().map_err(|_|"Архив недоступен")?;
        if g.archive.as_ref().is_none_or(|a|a.root.to_string_lossy()!=archive_path||a.browse.session!=session){return Err("Архив изменился".into())}
        Ok(result)
    }
    #[cfg(not(windows))]{let _=(app,archive_path);Ok(vec![None;operation_ids.len()])}
}
#[tauri::command]
pub async fn cleanup_restore(window:WebviewWindow,app:AppHandle,archive_path:String,operation_ids:Vec<String>,confirm:bool)->Result<Restored,String>{
    if window.label()!="main"{return Err("Очистка доступна только в главном окне".into())}
    if !confirm||operation_ids.is_empty()||operation_ids.len()>MAX_SELECTION||operation_ids.iter().collect::<HashSet<_>>().len()!=operation_ids.len(){return Err("Подтвердите выбор: не более 128 файлов за один раз.".into())}
    #[cfg(windows)]
    { tauri::async_runtime::spawn_blocking(move||windows_impl::restore(&app,&archive_path,&operation_ids)).await.map_err(|_|"Восстановление прервано. Проверьте корзину iPixly.".to_owned())? }
    #[cfg(not(windows))]
    { let _=(app,archive_path,operation_ids);Err("Восстановление доступно на Windows.".into()) }
}

/// Explicitly moved managed resources, not externally missing files. Album
/// counts and views can suppress these without deleting catalog membership or
/// changing the user's hidden/favorite flags. An explicit reimport of a
/// missing known original still follows ordinary dedup verification and
/// becomes visible again. No archive-start mutations are required.
pub(crate) fn missing_quarantined_assets(a:&Archive)->HashSet<i64>{
    #[cfg(windows)]
    { let mut out=windows_impl::missing_assets(a).unwrap_or_default();out.extend(windows_impl::manual::missing_assets(a).unwrap_or_default());out }
    #[cfg(not(windows))]
    { let _=a;HashSet::new() }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use crate::cleanup::{cleanup_file_identity,cleanup_idle,deletion_candidates};
    use crate::cleanup_trash::{basename,hash,ntfs,open_rename_source,rename_no_replace,MAX_BYTES};
    pub(super) mod manual { include!("library_delete.rs"); }
 pub(super) mod purge { include!("trash_purge.rs"); }
    use crate::recovery_commands::checked_handle;
    use ipixly_core::catalog::LibraryItem;
    use serde::{Deserialize,Serialize};
    use std::{fs::{self,File,OpenOptions},io::{Read,Write},path::{Path,PathBuf},os::windows::fs::{MetadataExt,OpenOptionsExt},sync::atomic::Ordering,collections::{HashMap,HashSet}};

    const TRASH:&str=ipixly_core::service_paths::TRASH;
    fn trash_path(root:&Path)->Result<PathBuf,String>{ipixly_core::service_paths::trash(root).map_err(|e|e.to_string())}
    const MAX_INTENTS:usize=20_000;
    const MAX_JOURNAL:usize=64*1024;
    const MAX_BATCH_BYTES:u64=512*1024*1024;
    #[derive(Serialize,Deserialize,Debug)]
    #[serde(deny_unknown_fields)]
    struct Intent {
        version:u32,operation_id:String,asset_id:Option<i64>,rel_path:String,payload:String,size:u64,sha256:String,volume:u32,file_index:u64,
    }

    fn io_error(_:std::io::Error)->String{"Файл или папка изменились либо недоступны. Исходник не перезаписан.".into()}
    fn still(path:&Path)->bool{
        matches!(path.extension().and_then(|e|e.to_str()).map(str::to_ascii_lowercase).as_deref(),
            Some("jpg"|"jpeg"|"png"|"webp"|"heic"|"heif"|"gif"|"bmp"|"avif"|"tiff"|"tif"))
    }
    fn valid_id(id:&str)->bool{id.starts_with("op-")&&(15..=80).contains(&id.len())&&id.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-')}
    fn valid_sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())}
    fn path_parts_media(rel:&str)->Result<Vec<&str>,String>{
        let parts:Vec<_>=rel.split('/').collect();
        if rel.len()>4096||parts.is_empty()||parts.len()>33||
            parts.iter().enumerate().any(|(i,p)|!basename(p)||p.starts_with('$')||
                !crate::folder_browse::allowed_name(p,i+1<parts.len())){
            return Err("Небезопасный путь".into())
        }
        if !crate::state::is_media(Path::new(rel)){return Err("Формат файла не поддерживается медиатекой.".into())}Ok(parts)
    }
    fn path_parts(rel:&str)->Result<Vec<&str>,String>{
        let parts=path_parts_media(rel)?;if !still(Path::new(rel)){return Err("Можно перемещать только отдельные фотографии.".into())}Ok(parts)
    }
    fn parent_handles(root:&Path,rel:&str)->Result<(PathBuf,Vec<File>,String),String>{
        let parts=path_parts_media(rel)?;let mut p=root.to_owned();let mut holds=vec![checked_handle(root,true).map_err(io_error)?];
        for name in &parts[..parts.len()-1]{
            p.push(name);
            let m=fs::symlink_metadata(&p).map_err(io_error)?;
            if m.file_attributes()&(0x2|0x4|0x400)!=0{return Err("Защищённая папка".into())}
            holds.push(checked_handle(&p,true).map_err(io_error)?);
        }
        Ok((p,holds,parts[parts.len()-1].into()))
    }
    fn is_absent(path:&Path)->bool{matches!(fs::symlink_metadata(path),Err(e) if e.kind()==std::io::ErrorKind::NotFound)}
    fn ordinary_dir(path:&Path)->Result<File,String>{
        let m=fs::symlink_metadata(path).map_err(io_error)?;
        if !m.is_dir()||m.file_attributes()&(0x4|0x400)!=0{return Err("Небезопасная папка корзины".into())}
        checked_handle(path,true).map_err(io_error)
    }
    fn hold_trash(root:&Path,create:bool)->Result<Option<(PathBuf,File,File)>,String>{
        let root_hold=checked_handle(root,true).map_err(io_error)?;
        if !ntfs(&root_hold){return Err("Корзина iPixly поддерживает только локальный диск NTFS.".into())}
        let dir=trash_path(root)?;
        if is_absent(&dir) {
            if !create{return Ok(None)}
            fs::create_dir(&dir).map_err(io_error)?;
        }
        let trash=ordinary_dir(&dir)?;if !ntfs(&trash){return Err("Корзина должна находиться на том же локальном диске NTFS.".into())}
        Ok(Some((dir,root_hold,trash)))
    }
    fn write_intent(dir:&Path,i:&Intent)->Result<(),String>{
        let bytes=serde_json::to_vec(i).map_err(|_|"Не удалось подготовить запись восстановления")?;
        if bytes.len()>MAX_JOURNAL{return Err("Слишком длинный путь".into())}
        let mut f=OpenOptions::new().write(true).create_new(true).share_mode(0).custom_flags(0x0020_0000).open(dir.join("intent.json")).map_err(io_error)?;
        f.write_all(&bytes).map_err(io_error)?;f.sync_all().map_err(io_error)
    }
    fn read_intent(dir:&Path,id:&str)->Result<Intent,String>{
        if !valid_id(id){return Err("Запись не найдена".into())}
        let path=dir.join("intent.json");let mut f=checked_handle(&path,false).map_err(io_error)?;
        let len=f.metadata().map_err(io_error)?.len();if len==0||len>MAX_JOURNAL as u64{return Err("Запись корзины повреждена".into())}
        let mut data=Vec::with_capacity(len as usize);
        (&mut f).take(MAX_JOURNAL as u64+1).read_to_end(&mut data).map_err(io_error)?;
        if data.len()!=len as usize{return Err("Запись корзины повреждена".into())}
        let i:Intent=serde_json::from_slice(&data).map_err(|_|"Запись корзины повреждена")?;
        let parts=path_parts(&i.rel_path)?;
        if i.version!=1||i.operation_id!=id||i.asset_id.is_some_and(|v|v<=0)||!valid_sha(&i.sha256)||
            i.size==0||i.size>MAX_BYTES||i.payload!=parts.last().copied().unwrap_or_default(){
            return Err("Запись корзины повреждена".into())
        }
        Ok(i)
    }
    fn payload_matches(f:&File,i:&Intent)->bool{
        cleanup_file_identity(f)==Some((i.volume,i.file_index))&&f.metadata().ok().is_some_and(|m|m.len()==i.size)
    }
    fn journal_payload(dir:&Path,id:&str)->Result<Option<Intent>,String>{
        let _hold=ordinary_dir(dir)?;let i=read_intent(dir,id)?;let p=dir.join(&i.payload);
        if is_absent(&p){return Ok(if purge::marked(dir){Some(i)}else{None})}
        let f=checked_handle(&p,false).map_err(io_error)?;
        if !payload_matches(&f,&i){return Err("Файл корзины изменён".into())}
        Ok(Some(i))
    }
    fn intents(root:&Path)->Result<Vec<Intent>,String>{
        // No creation during read. Old intents without a payload are expected
        // after successful restoration or interruption before rename.
        if is_absent(&trash_path(root)?){return Ok(vec![])}
        let Some((dir,_root,_trash))=hold_trash(root,false)? else{return Ok(vec![])};
        let mut out=Vec::new();
        for (index,e) in fs::read_dir(&dir).map_err(io_error)?.enumerate(){
            if index>=MAX_INTENTS{return Err("Слишком много записей корзины; проверьте папку корзины iPixly.".into())}
            let Ok(e)=e else{continue};let Some(id)=e.file_name().to_str().map(str::to_owned) else{continue};
            if !valid_id(&id){continue}
            // Damaged or unsafe individual records are never moved; their
            // files are retained for manual recovery in their operation folder.
            let Ok(Some(i))=journal_payload(&e.path(),&id) else{continue};
            out.push(i)
        }
        out.sort_unstable_by(|a,b|a.rel_path.cmp(&b.rel_path).then_with(||a.operation_id.cmp(&b.operation_id)));
        Ok(out)
    }
    pub(super) fn list(a:&Archive)->Result<Vec<TrashEntry>,String>{
        let trash=trash_path(&a.root)?;
        let mut out=intents(&a.root)?.into_iter().filter(|i|!is_absent(&trash.join(&i.operation_id).join(&i.payload))).map(|i|TrashEntry{purge_started:purge::marked(&trash.join(&i.operation_id)),operation_id:i.operation_id,rel_path:i.rel_path,size:i.size,file_count:1,is_live:false}).collect::<Vec<_>>();
        out.extend(manual::trash_entries(&a.root)?);Ok(out)
    }
    /// Resolve only a valid operation journal to a checked exact payload.
    /// No path is accepted from the renderer. Reparse and hardlink checks,
    /// share protections, identity and size hold for the lifetime of decode.
    fn trash_preview_payload(op:&Path,id:&str)->Option<(PathBuf,File,String)>{
        if purge::marked(op){return None}
        let mut parts=if manual::group_id(id){manual::purge_parts(op,id).ok()?}else{
            let i=read_intent(op,id).ok()?;
            vec![purge::Payload{name:i.payload,rel:i.rel_path,size:i.size,sha:i.sha256,identity:(i.volume,i.file_index)}]
        };
        parts.sort_by_key(|p|crate::state::is_video(Path::new(&p.rel)));
        for p in parts{
            let path=op.join(&p.name);
            let Ok(f)=checked_handle(&path,false)else{continue};
            let Ok(m)=f.metadata()else{continue};
            if m.file_attributes()&(0x2|0x4|0x400)!=0||m.len()!=p.size||cleanup_file_identity(&f)!=Some(p.identity){continue}
            return Some((path,f,p.rel))
        }
        None
    }
    pub(super) fn trash_thumbnails(app:&AppHandle,root:&Path,ids:&[String],stop:std::sync::Arc<std::sync::atomic::AtomicBool>)->Vec<Option<String>>{
        let Ok(Some((trash,_root,_trash)))=hold_trash(root,false)else{return vec![None;ids.len()]};
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(25);
        ids.iter().map(|id|{
            if stop.load(Ordering::Acquire)||std::time::Instant::now()>=deadline||!(valid_id(id)||manual::group_id(id)){return None}
            let op=trash.join(id);let _op=ordinary_dir(&op).ok()?;
            let (path,file,rel)=trash_preview_payload(&op,id)?;
            crate::archive_preview::trash_grid_preview(app,&path,&file,&rel,stop.clone(),deadline)
        }).collect()
    }
    pub(super) fn missing_original(root:&Path,rel:&str)->bool{
        if !crate::folder_browse::within_archive_scope(root,rel){return false}
        // Hold exact ordinary parents; a wrong-size replacement or an
        // inaccessible/reparse path is not proof of intentional deletion.
        parent_handles(root,rel).is_ok_and(|(dir,_holds,name)|is_absent(&dir.join(name)))
    }
    #[cfg(feature="experimental-cloud-sync-app")]
    pub(super) fn known_removed_content(root:&Path,size:u64,sha:&str)->Result<bool,String>{
        if size==0||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_hexdigit()){return Err("Invalid media receipt".into())}
        if is_absent(&trash_path(root)?){return Ok(false)}
        let Some((trash,_root,_trash))=hold_trash(root,false)? else{return Ok(false)};
        let entries=fs::read_dir(&trash).map_err(io_error)?;
        for (index,entry) in entries.enumerate(){
            if index>=MAX_INTENTS{return Err("Trash receipt limit".into())}
            let entry=entry.map_err(io_error)?;
            let id=entry.file_name().to_str().map(str::to_owned).ok_or("Invalid trash receipt")?;
            if !valid_id(&id)&&!manual::group_id(&id){continue}
            let op=trash.join(&id);let _op=ordinary_dir(&op)?;
            let parts=purge::removal_evidence(&op,&id).ok_or("Invalid trash receipt")?;
            if parts.iter().any(|(part,_)|part.size==size&&part.sha.eq_ignore_ascii_case(sha)){return Ok(true)}
        }
        Ok(false)
    }
    pub(super) fn verified_removal_evidence(root:&Path)->HashMap<(String,u64,String),IntentionalRemoval>{
        let mut out=HashMap::new();
        let Ok(Some((trash,_root,_trash)))=hold_trash(root,false)else{return out};
        let Ok(entries)=fs::read_dir(&trash)else{return out};
        for (index,entry) in entries.enumerate(){
            if index>=MAX_INTENTS{return HashMap::new()}
            let Ok(entry)=entry else{continue};let Some(id)=entry.file_name().to_str().map(str::to_owned)else{continue};
            if !valid_id(&id)&&!manual::group_id(&id){continue}
            let op=trash.join(&id);let Ok(_op)=ordinary_dir(&op)else{continue};
            let Some(parts)=purge::removal_evidence(&op,&id)else{continue};
            for (part,kind) in parts{
                let key=(part.rel,part.size,part.sha.to_ascii_lowercase());
                // Prefer actual extant payload over an earlier purge of an
                // identical restored and later removed resource.
                out.entry(key).and_modify(|old|{if kind==IntentionalRemoval::InTrash{*old=kind}}).or_insert(kind);
            }
        }
        out
    }
    pub(super) fn missing_assets(a:&Archive)->Result<HashSet<i64>,String>{
        let intents=intents(&a.root)?;
        if intents.is_empty(){return Ok(HashSet::new())}
        let resources=a.catalog.all_resources().map_err(|e|e.to_string())?;
        let by_id:HashMap<_,_>=resources.iter().map(|r|(r.asset_id,r)).collect();
        Ok(intents.into_iter().filter_map(|i|{
            let id=i.asset_id?;let r=by_id.get(&id)?;
            (r.rel_path==i.rel_path&&r.sha256==i.sha256&&r.size==i.size&&is_absent(&a.root.join(&i.rel_path))).then_some(id)
        }).collect())
    }
    fn queue_idle(a:&Archive,worker:&crate::importer::ImporterHandle)->Result<(),String>{
        let s=a.jobs.queue_summary().map_err(|_|"Очередь недоступна")?;
        if worker.stop.load(Ordering::Acquire)||worker.resetting.load(Ordering::Acquire)||
            a.jobs.cancellation_requested().map_err(|_|"Очередь недоступна")?||
            s.discovered+s.queued+s.copying+s.verifying+s.paused>0||worker.progress().running{
            return Err("Дождитесь завершения импорта или полностью завершите очередь.".into())
        }
        Ok(())
    }
    fn catalog_guard(p:&CleanupProof,rows:&[LibraryItem],live_shas:&HashSet<String>,live_ids:&HashSet<i64>)->Result<Option<i64>,String>{
        if p.asset_id<0 {
            if rows.iter().any(|r|r.rel_path.eq_ignore_ascii_case(&p.rel_path)){return Err("Файл зарегистрирован в каталоге; проведите анализ снова.".into())}
            return Ok(None)
        }
        let mut matched=rows.iter().filter(|r|r.asset_id==p.asset_id);
        let item=matched.next().ok_or("Файл не найден в каталоге")?;
        if matched.next().is_some()||item.rel_path!=p.rel_path||item.size!=p.size||p.expected_sha.as_ref()!=Some(&item.sha256)||
            item.resource_kind!="original"||item.kind!="photo"||item.hidden||item.favorite||live_shas.contains(&item.sha256)||live_ids.contains(&item.asset_id){
            return Err("Защищённое фото, Live Photo или изменённая запись каталогa.".into())
        }
        // Multiple assets pointing at one physical path are ambiguous even
        // when SHA uniqueness normally prevents this; never move for one.
        if rows.iter().any(|r|r.asset_id!=p.asset_id&&r.rel_path.eq_ignore_ascii_case(&p.rel_path)){
            return Err("Неоднозначная запись каталога".into())
        }
        Ok(Some(p.asset_id))
    }
    fn has_sidecar(parent:&Path,source:&Path)->Result<bool,String>{
        let stem=source.file_stem().and_then(|s|s.to_str()).ok_or("Неверное имя фото")?;
        for (n,e) in fs::read_dir(parent).map_err(io_error)?.enumerate(){
            if n>=100_000{return Err("Слишком много файлов для проверки связанного фото.".into())}
            let p=e.map_err(io_error)?.path();if p==source{continue}
            if p.file_stem().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case(stem))&&
                matches!(p.extension().and_then(|e|e.to_str()).map(str::to_ascii_lowercase).as_deref(),Some("mov"|"mp4"|"m4v"|"aae"|"xmp"|"dng")){
                return Ok(true)
            }
        }
        Ok(false)
    }
    fn move_one(a:&Archive,p:&CleanupProof,rows:&[LibraryItem],live_shas:&HashSet<String>,live_ids:&HashSet<i64>,trash:&Path)->Result<(),String>{
        let asset_id=catalog_guard(p,rows,live_shas,live_ids)?;
        let (parent,_ancestors,name)=parent_handles(&a.root,&p.rel_path)?;
        let source=parent.join(&name);
        if p.size==0||p.size>MAX_BYTES{return Err("Фото слишком большое для безопасной проверки.".into())}
        let mut f=open_rename_source(&source).map_err(io_error)?;
        let m=f.metadata().map_err(io_error)?;
        if m.len()!=p.size||m.modified().map_err(io_error)?!=p.modified||p.file_identity.is_none()||cleanup_file_identity(&f)!=p.file_identity{
            return Err("Файл изменился после анализа. Повторите анализ.".into())
        }
        if has_sidecar(&parent,&source)?||crate::live_identity::identify(&source,&source).is_some(){
            return Err("Связанный ресурс Live Photo или редактирования: отдельное перемещение запрещено.".into())
        }
        let (size,sha)=hash(&mut f).map_err(io_error)?;
        if size!=p.size||p.expected_sha.as_ref().is_some_and(|s|!s.eq_ignore_ascii_case(&sha)){
            return Err("Содержимое файла изменилось после анализа.".into())
        }
        let (volume,file_index)=p.file_identity.unwrap();
        // Keep operation folders even on error, so a move can never be
        // undone implicitly by a TempDir destructor after a crash/retry.
        let op=tempfile::Builder::new().prefix("op-").rand_bytes(24).tempdir_in(trash).map_err(io_error)?.keep();
        let op_id=op.file_name().and_then(|s|s.to_str()).filter(|s|valid_id(s)).ok_or("Не удалось создать корзину")?.to_owned();
        let dest=ordinary_dir(&op)?;
        let i=Intent{version:1,operation_id:op_id,asset_id,rel_path:p.rel_path.clone(),payload:name.clone(),size,sha256:sha,volume,file_index};
        write_intent(&op,&i)?;
        rename_no_replace(&f,&dest,&name).map_err(io_error)?;
        // A successful handle rename is authoritative even if the process
        // loses power before replying. The payload and intent remain.
        // No fallible post-rename step can misreport a completed move.
        Ok(())
    }
    // Hold every retained original through all moves; its identity and
    // complete content are reverified, not inferred from an old scan or cache.
    fn verify_retained(a:&Archive,p:&CleanupProof)->Result<Vec<File>,String>{
        let invalid=||"Оставляемая копия недоступна или изменилась. Повторите анализ.".to_owned();
        let grant=crate::archive_preview::authorize_media(a,p.asset_id,&p.rel_path,p.browse_session).ok_or_else(invalid)?;
        let (_,mut holds)=grant.open(&a.root).ok_or_else(invalid)?;
        let file=holds.last_mut().ok_or_else(invalid)?;let meta=file.metadata().map_err(|_|invalid())?;
        if p.file_identity.is_none()||cleanup_file_identity(file)!=p.file_identity||meta.len()!=p.size||meta.modified().ok()!=Some(p.modified)||p.size==0||p.size>MAX_BYTES{return Err(invalid())}
        let (size,sha)=hash(file).map_err(|_|invalid())?;
        if size!=p.size||p.expected_sha.as_ref()!=Some(&sha)||file.metadata().ok().and_then(|m|m.modified().ok())!=Some(p.modified){return Err(invalid())}
        Ok(holds)
    }
    fn proof_ref(p:&CleanupProof)->CleanupRef{CleanupRef{asset_id:p.asset_id,rel_path:p.rel_path.clone(),browse_session:p.browse_session}}
    pub(super) fn remove(app:&AppHandle,archive_path:&str,token:u64,entries:&[CleanupRef])->Result<Removed,String>{
        let state=app.state::<Mutex<AppState>>();let mut guard=state.lock().map_err(|_|"Архив недоступен")?;
        let worker=guard.importer.clone().ok_or("Импортёр недоступен")?;
        let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь окончания записи файла.")?;
        let a=guard.archive.as_mut().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Активный архив изменён.")?;
        queue_idle(a,&worker)?;
        if !a.browse.status().done{return Err("Дождитесь окончания сканирования папки.".into())}
        let cleanup=app.state::<CleanupState>();
        let plan=deletion_candidates(&cleanup,a,token,entries)?;
        let proofs=plan.selected;
        if proofs.iter().try_fold(0u64,|n,p|n.checked_add(p.size)).is_none_or(|s|s>MAX_BATCH_BYTES){
            return Err("Выберите меньшую группу фотографий (до 512 МБ).".into())
        }
        let _retained=plan.retained.iter().map(|p|verify_retained(a,p)).collect::<Result<Vec<_>,_>>()?;
        let rows=a.catalog.library().map_err(|e|e.to_string())?;
        let live_shas=a.catalog.live_links().map_err(|e|e.to_string())?.into_iter().map(|l|l.sha256).collect();
        let live_ids=a.catalog.live_protected_assets().map_err(|e|e.to_string())?;
        let (trash,_root,_trash)=hold_trash(&a.root,true)?.ok_or("Корзина недоступна")?;
        let mut result=Removed{removed:vec![],failed:vec![],quarantine_path:trash.to_string_lossy().into_owned(),remaining_results:None};
        for p in &proofs{
            match move_one(a,p,&rows,&live_shas,&live_ids,&trash){
                Ok(())=>result.removed.push(proof_ref(p)),
                Err(error)=>result.failed.push(Failure{entry:proof_ref(p),error}),
            }
        }
        let paths=result.removed.iter().map(|r|r.rel_path.clone()).collect::<HashSet<_>>();
        if paths.is_empty()||a.browse.forget_moved_paths(&paths){
            result.remaining_results=crate::cleanup::forget_moved_candidates(&cleanup,a,token,&result.removed);
        }else{
            // Rare poisoned/obsolete browse state: fail closed rather than
            // continue with unrevoked grants. A new explicit analysis required.
            a.browse=crate::folder_browse::FolderBrowse::start_prioritized(a.root.clone(),a.catalog.latest_browse_paths(256).unwrap_or_default());
        }
        Ok(result)
    }
    fn restore_one(root:&Path,trash:&Path,id:&str)->Result<(),String>{
        if manual::group_id(id){return manual::restore_group(root,trash,id)}
        if !valid_id(id){return Err("Неверная запись".into())}
        let operation=trash.join(id);let _op=ordinary_dir(&operation)?;if purge::marked(&operation){return Err("Окончательное удаление уже начато. Восстановление недоступно.".into())}let intent=read_intent(&operation,id)?;
        let mut f=open_rename_source(&operation.join(&intent.payload)).map_err(io_error)?;
        if !payload_matches(&f,&intent){return Err("Файл корзины изменён.".into())}
        let (size,sha)=hash(&mut f).map_err(io_error)?;
        if size!=intent.size||sha!=intent.sha256{return Err("Содержимое файла корзины изменено.".into())}
        let (parent,ancestors,name)=parent_handles(root,&intent.rel_path)?;
        let dest=ancestors.last().ok_or("Исходная папка недоступна")?;
        if !is_absent(&parent.join(&name)){return Err("Исходное место уже занято. Файл остаётся в корзине.".into())}
        rename_no_replace(&f,dest,&name).map_err(io_error)?;
        Ok(())
    }
    pub(super) fn restore(app:&AppHandle,archive_path:&str,ids:&[String])->Result<Restored,String>{
        let state=app.state::<Mutex<AppState>>();let mut guard=state.lock().map_err(|_|"Архив недоступен")?;
        let worker=guard.importer.clone().ok_or("Импортёр недоступен")?;
        let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь окончания записи файла.")?;
        let a=guard.archive.as_mut().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Активный архив изменён.")?;
        queue_idle(a,&worker)?;
        if !cleanup_idle(&app.state::<CleanupState>(),a)||!a.browse.status().done{return Err("Дождитесь завершения сканирования и анализа.".into())}
        let (trash,_root,_trash)=hold_trash(&a.root,false)?.ok_or("Корзина пуста")?;
        let mut result=Restored{restored:vec![],failed:vec![]};
        for id in ids{
            match restore_one(&a.root,&trash,id){
                Ok(())=>result.restored.push(id.clone()),
                Err(error)=>result.failed.push(RestoreFailure{operation_id:id.clone(),error}),
            }
        }
        if !result.restored.is_empty()||ids.iter().any(|id|manual::group_id(id)){a.browse=crate::folder_browse::FolderBrowse::start_prioritized(a.root.clone(),a.catalog.latest_browse_paths(256).unwrap_or_default())}
        Ok(result)
    }
    #[cfg(test)]
    mod tests{
        use super::*;
        use sha2::{Digest,Sha256};
        fn fixture()->(tempfile::TempDir,Archive,CleanupProof){
            let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
            fs::create_dir_all(root.join("imported/2026-12")).unwrap();
            let rel="imported/2026-12/synthetic.jpg";let p=root.join(rel);let bytes=b"synthetic test photo bytes";fs::write(&p,bytes).unwrap();
            let a=Archive::open(root.clone()).unwrap();let d=a.catalog.device("local","synthetic",None).unwrap();
            let id=a.catalog.upsert_asset(d,"synthetic","photo",None,None,false,false,false).unwrap();
            let sha:String=Sha256::digest(bytes).iter().map(|b|format!("{b:02x}")).collect();
            a.catalog.record_resource(id,ipixly_core::catalog::ResourceKind::Original,rel,bytes.len() as u64,&sha).unwrap();
            let f=checked_handle(&p,false).unwrap();
            let proof=CleanupProof{asset_id:id,rel_path:rel.into(),browse_session:None,size:bytes.len() as u64,modified:f.metadata().unwrap().modified().unwrap(),expected_sha:Some(sha),file_identity:cleanup_file_identity(&f)};
            drop(f);(dir,a,proof)
        }
        #[test]
        fn keeper_is_held_and_fresh_hash_detects_rewrite_even_same_size_and_mtime(){
            use std::io::{Seek,SeekFrom};
            let (_d,a,p)=fixture();let original=a.root.join(&p.rel_path);
            for _ in 0..100 {if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(20));}
            let held=verify_retained(&a,&p).unwrap();
            assert!(OpenOptions::new().write(true).open(&original).is_err());
            assert!(fs::remove_file(&original).is_err());drop(held);
            let mut f=OpenOptions::new().write(true).open(&original).unwrap();f.seek(SeekFrom::Start(0)).unwrap();
            f.write_all(&vec![b'x';p.size as usize]).unwrap();f.set_times(std::fs::FileTimes::new().set_modified(p.modified)).unwrap();f.sync_all().unwrap();drop(f);
            assert_eq!(fs::metadata(&original).unwrap().modified().unwrap(),p.modified);
            assert!(verify_retained(&a,&p).is_err());
            assert_eq!(fs::read(&original).unwrap(),vec![b'x';p.size as usize]);assert!(!a.root.join(TRASH).exists());
        }
        #[test]
        fn legacy_trash_restores_exact_original_and_dual_directory_refuses(){
            let (_d,a,p)=fixture();let original=a.root.join(&p.rel_path);let bytes=fs::read(&original).unwrap();
            for _ in 0..100 {if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(20));}
            let legacy=a.root.join(".ifoto-trash");fs::create_dir(&legacy).unwrap();
            let (trash,_root,_trash)=hold_trash(&a.root,true).unwrap().unwrap();assert_eq!(trash,legacy);
            move_one(&a,&p,&a.catalog.library().unwrap(),&HashSet::new(),&HashSet::new(),&trash).unwrap();
            let items=list(&a).unwrap();assert_eq!(items.len(),1);let id=&items[0].operation_id;
            let new=a.root.join(TRASH);fs::create_dir(&new).unwrap();
            assert!(list(&a).is_err());assert!(hold_trash(&a.root,true).is_err());
            assert_eq!(fs::read(trash.join(id).join("synthetic.jpg")).unwrap(),bytes);
            fs::remove_dir(new).unwrap();
            assert_eq!(list(&a).unwrap().len(),1);restore_one(&a.root,&trash,id).unwrap();
            assert_eq!(fs::read(original).unwrap(),bytes);assert!(list(&a).unwrap().is_empty());
        }
        #[test]
        fn managed_still_quarantine_preserves_metadata_and_exact_bytes_then_restores(){
            let (_d,a,p)=fixture();let original=a.root.join(&p.rel_path);let bytes=fs::read(&original).unwrap();
            let album=a.catalog.create_album("Synthetic").unwrap();a.catalog.add_album_assets(album,&[p.asset_id]).unwrap();
            // Wait for read-only initial browse to release file handles.
            for _ in 0..100 {if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(20));}
            let (trash,_root,_trash)=hold_trash(&a.root,true).unwrap().unwrap();
            let rows=a.catalog.library().unwrap();
            move_one(&a,&p,&rows,&HashSet::new(),&HashSet::new(),&trash).unwrap();
            assert!(!original.exists());assert_eq!(a.catalog.library().unwrap(),rows);
            assert_eq!(a.catalog.album_items(album).unwrap().len(),1);
            let items=list(&a).unwrap();assert_eq!(items.len(),1);assert!(missing_assets(&a).unwrap().contains(&p.asset_id));assert_eq!(a.catalog.albums_excluding(&missing_assets(&a).unwrap()).unwrap()[0].visible_members,0);
            let id=&items[0].operation_id;let backup=trash.join(id).join("synthetic.jpg");
            let mut evidence=RemovalEvidence::default();
            assert_eq!(evidence.classify(&a.root,&p.rel_path,p.size,p.expected_sha.as_deref().unwrap()),Some(IntentionalRemoval::InTrash));
            assert_eq!(evidence.classify(&a.root,&p.rel_path,p.size+1,p.expected_sha.as_deref().unwrap()),None);
            assert_eq!(evidence.classify(&a.root,&p.rel_path,p.size,&"0".repeat(64)),None);
            assert_eq!(fs::read(&backup).unwrap(),bytes);
            let op=trash.join(id);
            let (preview_path,held,preview_rel)=trash_preview_payload(&op,id).unwrap();
            assert_eq!(preview_path,backup);assert_eq!(preview_rel,p.rel_path);
            assert!(OpenOptions::new().write(true).open(&backup).is_err());drop(held);
            let alias=op.join("synthetic-hardlink.jpg");fs::hard_link(&backup,&alias).unwrap();
            assert!(trash_preview_payload(&op,id).is_none());fs::remove_file(alias).unwrap();
            assert!(trash_preview_payload(&op,"op-unrelated-123456789").is_none());
            fs::write(&original,b"new collision").unwrap();
            assert_eq!(evidence.classify(&a.root,&p.rel_path,p.size,p.expected_sha.as_deref().unwrap()),None);
            assert!(restore_one(&a.root,&trash,id).is_err());
            assert_eq!(fs::read(&original).unwrap(),b"new collision");assert_eq!(fs::read(&backup).unwrap(),bytes);
            fs::remove_file(&original).unwrap(); // only freshly created collision fixture
            restore_one(&a.root,&trash,id).unwrap();assert_eq!(fs::read(&original).unwrap(),bytes);
            assert!(list(&a).unwrap().is_empty());assert!(missing_assets(&a).unwrap().is_empty());assert_eq!(a.catalog.albums_excluding(&missing_assets(&a).unwrap()).unwrap()[0].visible_members,1);
            assert_eq!(a.catalog.library().unwrap(),rows);
        }
        #[test]
        fn rejects_unfinished_queue_and_protects_multi_resource(){
            let (_d,a,p)=fixture();let original=a.root.join(&p.rel_path);
            for _ in 0..100 {if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(20));}
            let worker=crate::importer::spawn_parked_importer_at(|_|{},a.root.clone(),a.meta.clone(),vec![]).unwrap();
            assert!(queue_idle(&a,&worker).is_ok());
            a.jobs.enqueue_usb("synthetic","DCIM/waiting.jpg","imported/waiting.jpg",3).unwrap();
            assert!(queue_idle(&a,&worker).is_err());
            let gate=worker.gate.lock().unwrap();worker.retire_locked(&gate);drop(gate);
            let (trash,_root,_trash)=hold_trash(&a.root,true).unwrap().unwrap();
            a.catalog.record_live_identity(p.expected_sha.as_deref().unwrap(),Some(("still",&"c".repeat(64)))).unwrap();
            assert!(a.catalog.live_protected_assets().unwrap().contains(&p.asset_id));
            a.catalog.record_resource(p.asset_id,ipixly_core::catalog::ResourceKind::LiveVideo,"imported/motion.mov",2,&"a".repeat(64)).unwrap();
            assert!(move_one(&a,&p,&a.catalog.library().unwrap(),&HashSet::new(),&HashSet::new(),&trash).is_err());
            assert!(original.is_file());assert!(list(&a).unwrap().is_empty());
        }
        #[test]
        fn rejects_favorite_live_sidecar_stale_hardlink_and_traversal(){
            let (_d,a,p)=fixture();let original=a.root.join(&p.rel_path);
            for _ in 0..100 {if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(20));}
            let (trash,_root,_trash)=hold_trash(&a.root,true).unwrap().unwrap();let empty=HashSet::new();
            a.catalog.set_favorite(p.asset_id,true).unwrap();
            assert!(move_one(&a,&p,&a.catalog.library().unwrap(),&empty,&HashSet::new(),&trash).is_err());
            a.catalog.set_favorite(p.asset_id,false).unwrap();let rows=a.catalog.library().unwrap();
            assert!(move_one(&a,&p,&rows,&empty,&HashSet::from([p.asset_id]),&trash).is_err());
            let video=original.with_extension("MOV");fs::write(&video,b"paired fixture").unwrap();
            assert!(move_one(&a,&p,&rows,&empty,&HashSet::new(),&trash).is_err());
            fs::remove_file(video).unwrap();
            let reparse=original.with_file_name("alias.jpg");
            if std::os::windows::fs::symlink_file(&original,&reparse).is_ok(){
                assert!(open_rename_source(&reparse).is_err());fs::remove_file(&reparse).unwrap();
            }else{eprintln!("OS disallows symlink fixture; reparse runtime regression unavailable");}
            let link=original.with_file_name("hardlink.jpg");fs::hard_link(&original,&link).unwrap();
            assert!(move_one(&a,&p,&rows,&empty,&HashSet::new(),&trash).is_err());fs::remove_file(link).unwrap();
            let mut stale=p.clone();stale.file_identity=Some((0,0));assert!(move_one(&a,&stale,&rows,&empty,&HashSet::new(),&trash).is_err());
            // Even a stale proof updated to the current identity and mtime cannot
            // move changed bytes for a managed entry: the stored SHA must match.
            let changed=vec![b'x';p.size as usize];fs::write(&original,&changed).unwrap();
            let mut wrong=p.clone();let held=checked_handle(&original,false).unwrap();
            wrong.modified=held.metadata().unwrap().modified().unwrap();wrong.file_identity=cleanup_file_identity(&held);drop(held);
            assert!(move_one(&a,&wrong,&rows,&empty,&HashSet::new(),&trash).is_err());
            assert_eq!(fs::read(&original).unwrap(),changed);
            assert!(path_parts("imported/../outside.jpg").is_err());assert!(path_parts("imported/.ifoto/file.jpg").is_err());assert!(path_parts("Users/file.jpg").is_err());
            assert!(original.is_file());assert!(list(&a).unwrap().is_empty());
        }
    }
}
