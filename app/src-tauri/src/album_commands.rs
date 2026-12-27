//! Tauri album commands. All mutation targets use the already-open archive;
//! the frontend includes the archive identity to reject stale requests after
//! a switch (especially overlapping IPC from album screen).
use std::{path::Component, sync::Mutex};
use serde::Serialize;
use tauri::State;
use crate::{commands::ItemDto,state::{AppState,Archive}};

#[derive(Serialize)]
pub struct AlbumDto { id:i64, uuid:String, name:String, visible_members:u64, unverified_person:bool, apple_key_photo_asset_id:Option<i64>, apple_key_photo_known:Option<bool>, apple_face_crop_revision:Option<String> }

fn with_archive<T>(state:State<'_,Mutex<AppState>>,archive_path:&str,f:impl FnOnce(&Archive)->Result<T,String>)->Result<T,String>{
    let guard=state.lock().map_err(|_|"Ошибка состояния архива".to_string())?;
    let archive=guard.archive.as_ref().ok_or("Выберите архив")?;
    if archive.root.to_string_lossy()!=archive_path {return Err("Архив изменился. Откройте альбомы заново.".into());}
    f(archive)
}

fn writable_album(a:&Archive,id:i64)->Result<(),String>{
    let albums=a.catalog.albums().map_err(|e|e.to_string())?;
    let album=albums.into_iter().find(|album|album.id==id).ok_or("Альбом не найден")?;
    if album.apple_collection_kind().is_some(){return Err("Коллекция iPhone доступна только для просмотра".into())}Ok(())
}
#[derive(Serialize)]
pub struct AppleFolderDto {uuid:String,title:String}
#[derive(Serialize)]
pub struct AppleAlbumHierarchyDto {album_id:i64,source_scope:String,folders:Vec<AppleFolderDto>}
#[tauri::command]
pub fn list_apple_album_hierarchy(state:State<'_,Mutex<AppState>>,archive_path:String)->Result<Vec<AppleAlbumHierarchyDto>,String>{
    with_archive(state,&archive_path,|a|Ok(a.catalog.list_apple_album_hierarchy().map_err(|e|e.to_string())?.into_iter().map(|p|AppleAlbumHierarchyDto{album_id:p.album_id,source_scope:p.source_scope,folders:p.folders.into_iter().map(|f|AppleFolderDto{uuid:f.uuid,title:f.title}).collect()}).collect()))
}
#[derive(Serialize)]
pub struct AppleMediaSubtypeDto {asset_id:i64,kind:String}
#[tauri::command]
pub fn list_apple_media_subtypes(state:State<'_,Mutex<AppState>>,archive_path:String)->Result<Vec<AppleMediaSubtypeDto>,String>{
    with_archive(state,&archive_path,|a|Ok(a.catalog.list_apple_media_subtypes().map_err(|e|e.to_string())?.into_iter().map(|p|AppleMediaSubtypeDto{asset_id:p.asset_id,kind:p.kind}).collect()))
}
#[derive(Serialize)]
pub struct AppleLocationDto {asset_id:i64,latitude:f64,longitude:f64}
#[tauri::command]
pub fn list_apple_locations(state:State<'_,Mutex<AppState>>,archive_path:String)->Result<Vec<AppleLocationDto>,String>{
    with_archive(state,&archive_path,|a|Ok(a.catalog.list_apple_locations().map_err(|e|e.to_string())?.into_iter().map(|p|AppleLocationDto{asset_id:p.asset_id,latitude:p.latitude,longitude:p.longitude}).collect()))
}
fn visible_crop_refs(a:&Archive,excluded:&std::collections::HashSet<i64>)->Result<std::collections::HashMap<i64,String>,String>{
    let mut result=std::collections::HashMap::new();
    for (album,sha,local_key) in a.catalog.apple_face_crop_refs().map_err(|e|e.to_string())?{
        if let Some(id)=local_key{
            if excluded.contains(&id){continue}
            let resources=a.catalog.resources_of_asset(id).map_err(|e|e.to_string())?;
            if !resources.iter().any(|r|r.kind=="original"&&crate::archive_preview::safe_media_path(&a.root,&r.rel_path).is_some()){continue}
        }
        result.insert(album,sha);
    }Ok(result)
}
#[derive(serde::Deserialize)]
pub struct FaceCropRequest{album_id:i64,revision:String}
#[derive(Serialize)]
pub struct FaceCropDto{album_id:i64,revision:String,data:String}
/// Small Apple-provided derivative only, never the whole key photo or a path.
/// Read-only current archive and exact current visible crop revision.
#[tauri::command]
pub fn list_apple_face_crops(window:tauri::WebviewWindow,state:State<'_,Mutex<AppState>>,archive_path:String,entries:Vec<FaceCropRequest>)->Result<Vec<FaceCropDto>,String>{
    use base64::{Engine,engine::general_purpose::STANDARD};
    if window.label()!="main"||entries.is_empty()||entries.len()>8{return Err("Недоступный запрос обложек людей".into())}
    with_archive(state,&archive_path,|a|{
        let excluded=crate::cleanup_delete::missing_quarantined_assets(a);
        let refs=visible_crop_refs(a,&excluded)?;
        let albums=a.catalog.albums_excluding(&excluded).map_err(|e|e.to_string())?;
        let mut out=Vec::new();
        for entry in entries{
            if entry.album_id<=0||refs.get(&entry.album_id)!=Some(&entry.revision)||!albums.iter().any(|v|v.id==entry.album_id&&v.visible_members>0&&!v.unverified_apple_person()&&v.apple_collection_kind()==Some(ipixly_core::catalog::AppleCollectionKind::Person)){continue}
            if let Some(crop)=a.catalog.apple_face_crop(entry.album_id,&entry.revision).map_err(|e|e.to_string())?{
                out.push(FaceCropDto{album_id:entry.album_id,revision:entry.revision,data:format!("data:image/jpeg;base64,{}",STANDARD.encode(crop.jpeg()))});
            }
        }
        Ok(out)
    })
}
#[tauri::command]
pub fn list_local_albums(state:State<'_,Mutex<AppState>>,archive_path:String)->Result<Vec<AlbumDto>,String>{
    with_archive(state,&archive_path,|a|{
        let excluded=crate::cleanup_delete::missing_quarantined_assets(a);
        let key_photos=a.catalog.apple_person_key_photo_ids().map_err(|e|e.to_string())?;
        let observed_keys=a.catalog.apple_person_observed_keys().map_err(|e|e.to_string())?;
        let crop_refs=visible_crop_refs(a,&excluded)?;
        Ok(a.catalog.albums_excluding(&excluded).map_err(|e|e.to_string())?.into_iter().map(|v|{
            let apple_key_photo_asset_id=if v.apple_collection_kind()==Some(ipixly_core::catalog::AppleCollectionKind::Person){
                key_photos.get(&v.id).copied().filter(|id|!excluded.contains(id))
            }else{None};
            let unverified_person=v.unverified_apple_person();
            let apple_key_photo_known=(!unverified_person&&v.apple_collection_kind()==Some(ipixly_core::catalog::AppleCollectionKind::Person))
                .then(||observed_keys.contains(&v.id));
            let apple_face_crop_revision=if !unverified_person&&v.visible_members>0&&v.apple_collection_kind()==Some(ipixly_core::catalog::AppleCollectionKind::Person){crop_refs.get(&v.id).cloned()}else{None};
            let name=v.apple_graph_unnamed_display_name().map(str::to_owned).unwrap_or(v.name);
            AlbumDto{unverified_person,id:v.id,uuid:v.uuid,name,visible_members:v.visible_members,apple_key_photo_asset_id,apple_key_photo_known,apple_face_crop_revision}
        }).collect())
    })
}
#[tauri::command]
pub fn create_local_album(state:State<'_,Mutex<AppState>>,archive_path:String,name:String)->Result<i64,String>{
    with_archive(state,&archive_path,|a|a.catalog.create_album(&name).map_err(|e|e.to_string()))
}
#[tauri::command]
pub fn rename_local_album(state:State<'_,Mutex<AppState>>,archive_path:String,album_id:i64,name:String)->Result<(),String>{
    with_archive(state,&archive_path,|a|{writable_album(a,album_id)?;a.catalog.rename_album(album_id,&name).map_err(|e|e.to_string())})
}
#[tauri::command]
pub fn delete_local_album(state:State<'_,Mutex<AppState>>,archive_path:String,album_id:i64)->Result<(),String>{
    with_archive(state,&archive_path,|a|{writable_album(a,album_id)?;a.catalog.delete_album(album_id).map_err(|e|e.to_string())})
}
#[tauri::command]
pub fn add_local_album_assets(state:State<'_,Mutex<AppState>>,archive_path:String,album_id:i64,asset_ids:Vec<i64>)->Result<usize,String>{
    with_archive(state,&archive_path,|a|{writable_album(a,album_id)?;a.catalog.add_album_assets(album_id,&asset_ids).map_err(|e|e.to_string())})
}
#[tauri::command]
pub fn remove_local_album_assets(state:State<'_,Mutex<AppState>>,archive_path:String,album_id:i64,asset_ids:Vec<i64>)->Result<usize,String>{
    with_archive(state,&archive_path,|a|{writable_album(a,album_id)?;a.catalog.remove_album_assets(album_id,&asset_ids).map_err(|e|e.to_string())})
}
fn safe_items(a:&Archive,items:Vec<ipixly_core::catalog::LibraryItem>)->Vec<ItemDto>{
    let links:std::collections::HashMap<_,_>=a.catalog.live_links().unwrap_or_default().into_iter().map(|l|(l.sha256.clone(),l)).collect();
    let removed=crate::cleanup_delete::missing_quarantined_assets(a);
    items.into_iter().filter_map(|i|{
        // The DB is portable and not an authority to read arbitrary paths.
        // Scope still limits the asset protocol to the chosen archive.
        let rel=std::path::Path::new(&i.rel_path);
        if !crate::folder_browse::within_archive_scope(&a.root,&i.rel_path.replace('\\',"/")) || i.hidden || removed.contains(&i.asset_id) || rel.components().any(|part|!matches!(part,Component::Normal(v) if !v.to_string_lossy().contains(':'))) ||
           rel.components().next().is_none_or(|part|matches!(part,Component::Normal(v) if ipixly_core::service_paths::reserved(&v.to_string_lossy()))){
            return None;
        }
        let expected=a.root.join(rel);
        let abs_path=expected.canonicalize().ok()
            .filter(|p|p==&expected && p.starts_with(&a.root) && p.is_file())
            .map(|p|p.to_string_lossy().into_owned()).unwrap_or_default();
        let link=links.get(&i.sha256);
        Some(ItemDto{asset_id:i.asset_id,asset_uuid:i.asset_uuid,kind:i.kind,favorite:i.favorite,hidden:i.hidden,taken_at_utc:i.taken_at_utc,date_source:i.date_source,tz_offset_minutes:i.tz_offset_minutes,embedded_original_local:i.embedded_original_local,embedded_original_offset_minutes:i.embedded_original_offset_minutes,embedded_original_source:i.embedded_original_source,imported_at:i.imported_at,resource_kind:i.resource_kind,abs_path:String::new(),rel_path:i.rel_path,size:i.size,sha256:i.sha256,live_companion_asset_id:link.map(|l|l.companion_asset_id),live_companion_rel_path:link.map(|l|l.companion_rel_path.clone()),live_is_motion:link.is_some_and(|l|l.is_motion),verified_import:true,available:!abs_path.is_empty(),browse_session:None})
    }).collect()
}
#[tauri::command]
pub fn list_local_collection_items(state:State<'_,Mutex<AppState>>,archive_path:String)->Result<Vec<ItemDto>,String>{
    with_archive(state,&archive_path,|a|Ok(crate::commands::merge_browse(a,crate::commands::to_dto(a,a.catalog.library().map_err(|e|e.to_string())?),None).into_iter().filter(|i|!i.hidden).collect()))
}
#[tauri::command]
pub fn list_local_album_items(state:State<'_,Mutex<AppState>>,archive_path:String,album_id:i64)->Result<Vec<ItemDto>,String>{
    with_archive(state,&archive_path,|a|Ok(safe_items(a,a.catalog.album_items(album_id).map_err(|e|e.to_string())?)))
}

#[cfg(test)]
mod tests{
    use super::*;
    use tauri::Manager;
    use ipixly_core::catalog::ResourceKind;
    #[test]
    fn album_ipc_reads_and_changes_only_active_archive() {
        let dir=tempfile::tempdir().unwrap();
        let archive=Archive::open(dir.path().to_path_buf()).unwrap();
        let path=archive.root.to_string_lossy().into_owned();
        let device=archive.catalog.device("local","synthetic",None).unwrap();
        let photo=archive.catalog.upsert_asset(device,"x","photo",None,None,false,false,false).unwrap();
        archive.catalog.record_resource(photo,ResourceKind::Original,"x.jpg",1,"synthetic").unwrap();
        std::fs::write(archive.root.join("x.jpg"),b"x").unwrap();
        let mut archive=archive;
        archive.browse=crate::folder_browse::FolderBrowse::start(archive.root.clone());
        for _ in 0..100 {if archive.browse.status().done{break} std::thread::sleep(std::time::Duration::from_millis(10));}
        assert!(archive.browse.status().done);
        let app=tauri::test::mock_app();
        let mut state=AppState::default();state.archive=Some(archive);
        app.manage(Mutex::new(state));
        assert!(create_local_album(app.state(),"stale".into(),"bad".into()).is_err());
        let alb=create_local_album(app.state(),path.clone(),"good".into()).unwrap();
        assert_eq!(add_local_album_assets(app.state(),path.clone(),alb,vec![photo]).unwrap(),1);
        assert_eq!(list_local_album_items(app.state(),path.clone(),alb).unwrap()[0].asset_id,photo);
        assert_eq!(list_local_collection_items(app.state(),path.clone()).unwrap().len(),1);
        assert!(delete_local_album(app.state(),"wrong".into(),alb).is_err());
        assert_eq!(list_local_albums(app.state(),path.clone()).unwrap().len(),1);
        delete_local_album(app.state(),path.clone(),alb).unwrap();
        assert!(list_local_albums(app.state(),path.clone()).unwrap().is_empty());
        assert_eq!(list_local_collection_items(app.state(),path).unwrap().len(),1);
        assert_eq!(std::fs::read(dir.path().join("x.jpg")).unwrap(),b"x");
    }

    #[test]
    fn album_cannot_expose_registered_sibling_or_nested_archive(){
        let dir=tempfile::tempdir().unwrap();let archive=Archive::open(dir.path().to_path_buf()).unwrap();
        let device=archive.catalog.device("local","synthetic",None).unwrap();
        for (uuid,rel) in [("own","imported/own.jpg"),("nested","imported/imported/nested.jpg"),("second","Data iPhone/imported/second.jpg"),("game","game.jpg")]{
            let p=archive.root.join(rel);std::fs::create_dir_all(p.parent().unwrap()).unwrap();std::fs::write(p,b"x").unwrap();
            let id=archive.catalog.upsert_asset(device,uuid,"photo",None,None,false,false,false).unwrap();
            archive.catalog.record_resource(id,ResourceKind::Original,rel,1,uuid).unwrap();
        }
        let rows=safe_items(&archive,archive.catalog.library().unwrap());
        assert_eq!(rows.len(),1);assert_eq!(rows[0].rel_path,"imported/own.jpg");
    }
    #[test]
    fn album_dto_cannot_expose_unsafe_paths_or_missing_files() {
        let dir=tempfile::tempdir().unwrap();
        let archive=Archive::open(dir.path().to_path_buf()).unwrap();
        let device=archive.catalog.device("local","synthetic",None).unwrap();
        for (uuid,rel) in [("traverse","../not-read.jpg"),("meta",".IFOTO/catalog.db"),
            ("ads","image.jpg:stream"),("missing","missing.jpg")] {
            let id=archive.catalog.upsert_asset(device,uuid,"photo",None,None,false,false,false).unwrap();
            archive.catalog.record_resource(id,ResourceKind::Original,rel,1,uuid).unwrap();
        }
        let rows=safe_items(&archive,archive.catalog.library().unwrap());
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0].asset_uuid,"missing");
        assert!(rows[0].abs_path.is_empty());
    }

}
