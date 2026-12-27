use crate::{commands,state::AppState};
use ipixly_core::apple_archive_bindings::{ArchiveGuard,Registry};
use serde::Serialize;
use std::{io::{Seek,SeekFrom,Write},sync::{Mutex,atomic::Ordering}};
use tauri::{AppHandle,Manager,WebviewWindow};

#[derive(Serialize)]
pub(crate) struct Tile{id:i64,token:String,tier:&'static str,size:u64,favorite:bool,original_pending:bool}
#[derive(Serialize)]
pub(crate) struct Page{session:u64,tiles:Vec<Tile>,next:Option<i64>}
#[derive(Serialize)]
pub(crate) struct Preview{data:String,thumbnail:bool,original_pending:bool}
fn deny()->String{"Копии iCloud недоступны для выбранного архива".into()}
#[tauri::command]
pub(crate) async fn list_rendition_gallery(window:WebviewWindow,app:AppHandle,archive_path:String,before:Option<i64>,session:Option<u64>)->Result<Page,String>{
    if !crate::cloud_owner_commands::local_owner(&window){return Err(deny())}
    tauri::async_runtime::spawn_blocking(move||{
        let state=app.state::<Mutex<AppState>>();let s=state.lock().map_err(|_|deny())?;
        let a=s.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path&&session.is_none_or(|v|v==a.browse.session)).ok_or_else(deny)?;
        let root=ArchiveGuard::open(&a.root).map_err(|_|deny())?;
        let install=commands::installation_data(&app)?;
        let registry=Registry::open_owner_readonly(&install.join("apple-archive-bindings.db")).map_err(|_|deny())?;
        let page=a.catalog.cloud_rendition_page(&registry,&root,&install,before,24)?;
        Ok(Page{session:a.browse.session,next:page.next,tiles:page.tiles.into_iter().map(|x|Tile{id:x.id,token:x.token,tier:x.tier,size:x.size,favorite:x.favorite,original_pending:x.original_pending}).collect()})
    }).await.map_err(|_|deny())?
}
#[tauri::command]
pub(crate) async fn rendition_gallery_preview(window:WebviewWindow,app:AppHandle,archive_path:String,session:u64,id:i64,token:String,full:bool)->Result<Preview,String>{
    if !crate::cloud_owner_commands::local_owner(&window)||id<=0||id==i64::MAX{return Err(deny())}
    tauri::async_runtime::spawn_blocking(move||{
        let state=app.state::<Mutex<AppState>>();let s=state.lock().map_err(|_|deny())?;
        let a=s.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path&&session==a.browse.session).ok_or_else(deny)?;
        let root=ArchiveGuard::open(&a.root).map_err(|_|deny())?;
        let install=commands::installation_data(&app)?;
        let registry=Registry::open_owner_readonly(&install.join("apple-archive-bindings.db")).map_err(|_|deny())?;
        let cancelled=a.browse.cancel_flag();
        let bytes=a.catalog.cloud_rendition_preview(&registry,&root,&install,id,&token,||!cancelled.load(Ordering::Acquire))?;
        let mut f=tempfile::tempfile().map_err(|_|deny())?;
        f.write_all(&bytes).map_err(|_|deny())?;f.seek(SeekFrom::Start(0)).map_err(|_|deny())?;
        // Full source rendition is not an original. First require a successful
        // bounded native PNG decode; never expose original media file paths.
        let thumb=crate::archive_preview::held_png_thumbnail(f.try_clone().map_err(|_|deny())?,"rendition.png").ok_or_else(deny)?;
        let source=if full{crate::archive_preview::browser_photo(f,"rendition.png")}else{None};
        let latest=a.catalog.cloud_rendition_page(&registry,&root,&install,Some(id+1),1)?;
        if cancelled.load(Ordering::Acquire)||!latest.tiles.first().is_some_and(|r|r.id==id&&r.token==token){return Err(deny())}
        Ok(Preview{thumbnail:source.is_none(),data:source.unwrap_or(thumb),original_pending:true})
    }).await.map_err(|_|deny())?
}
