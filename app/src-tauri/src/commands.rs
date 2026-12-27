//! Tauri command handlers (ТЗ §6): thin wrappers over ipixly-core.
//! Every command works on the real archive the user opened; no stubs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use sha2::{Digest,Sha256};
use tauri_plugin_dialog::DialogExt;

use crate::state::{AppState, Archive};

#[derive(Serialize)]
pub struct ItemDto {
    pub asset_id: i64,
    pub asset_uuid: String,
    pub kind: String,
    pub favorite: bool,
    pub hidden: bool,
    pub taken_at_utc: Option<String>,
    pub date_source: Option<String>,
    pub tz_offset_minutes: Option<i64>,
    pub embedded_original_local: Option<String>,
    pub embedded_original_offset_minutes: Option<i64>,
    pub embedded_original_source: Option<String>,
    pub imported_at: String,
    pub resource_kind: String,
    pub rel_path: String,
    pub abs_path: String,
    pub size: u64,
    pub sha256: String,
    pub live_companion_asset_id:Option<i64>,
    pub live_companion_rel_path:Option<String>,
    pub live_is_motion:bool,
    pub verified_import:bool,
    pub available:bool,
    pub browse_session:Option<u64>,
}

#[derive(Serialize)]
pub struct ConfigDto {
    pub archive: Option<String>,
    pub metadata_path:Option<String>,
    pub install_path:Option<String>,
    pub startup_error:Option<String>,
    pub manual_archives:Vec<String>,
    pub free_bytes: u64,
    pub room: u64,
    pub paused: bool,
}

#[derive(Serialize)]
pub struct JobDto {
    pub id: i64,
    pub state: String,
    pub source: String,
    pub expected_size: Option<u64>,
    pub bytes_done: u64,
    pub rel_path: String,
    pub attempts: i64,
    pub transport: Option<String>,
    pub last_error: Option<String>,
    pub updated_at: String,
}

fn install_directory() -> Option<String> {
    std::env::current_exe().ok()?.canonicalize().ok()?.parent().map(|p|p.to_string_lossy().into_owned())
}
fn config_of(archive: Option<&Archive>) -> ConfigDto {
    match archive {
        Some(a) => ConfigDto {
            archive: Some(a.root.to_string_lossy().into_owned()),
            metadata_path:Some(a.meta.to_string_lossy().into_owned()), install_path:install_directory(), startup_error:None, manual_archives:vec![],
            free_bytes: a.free_bytes(),
            room: a.store.room(),
            paused: a.jobs.is_paused(),
        },
        None => ConfigDto { archive: None, metadata_path:None, install_path:install_directory(), startup_error:None, manual_archives:vec![], free_bytes: 0, room: 0, paused: false },
    }
}

pub(crate) fn to_dto(a:&Archive,items:Vec<ipixly_core::catalog::LibraryItem>)->Vec<ItemDto>{
    let links:std::collections::HashMap<_,_>=a.catalog.live_links().unwrap_or_default().into_iter().map(|l|(l.sha256.clone(),l)).collect();
    items.into_iter().map(|i|{
        let link=links.get(&i.sha256);
        ItemDto{asset_id:i.asset_id,asset_uuid:i.asset_uuid,kind:i.kind,favorite:i.favorite,hidden:i.hidden,taken_at_utc:i.taken_at_utc,date_source:i.date_source,tz_offset_minutes:i.tz_offset_minutes,embedded_original_local:i.embedded_original_local,embedded_original_offset_minutes:i.embedded_original_offset_minutes,embedded_original_source:i.embedded_original_source,imported_at:i.imported_at,
            resource_kind:i.resource_kind,rel_path:i.rel_path.clone(),abs_path:String::new(),size:i.size,sha256:i.sha256,
            live_companion_asset_id:link.map(|l|l.companion_asset_id),live_companion_rel_path:link.map(|l|l.companion_rel_path.clone()),live_is_motion:link.is_some_and(|l|l.is_motion),verified_import:true,available:true,browse_session:None}
    }).collect()
}
#[tauri::command]
pub fn get_config(state: State<'_, Mutex<AppState>>) -> ConfigDto {
    let guard = state.lock().ok();
    match guard {
        Some(g) => archive_config(&g),
        None => ConfigDto { archive: None, metadata_path:None, install_path:install_directory(), startup_error:None, manual_archives:vec![], free_bytes: 0, room: 0, paused: false },
    }
}

// Original media never enters the WebView asset protocol scope. Only
// validated viewer temporaries may receive exact-file grants.
#[tauri::command]
pub async fn set_archive(app:AppHandle,path:String)->Result<ConfigDto,String>{
    tauri::async_runtime::spawn_blocking(move||set_archive_blocking(app,path)).await.map_err(|_|"Не удалось сменить архив")?
}
fn archive_config(state: &AppState) -> ConfigDto {
    let mut dto = config_of(state.archive.as_ref());
    dto.startup_error = state.startup_error.clone();
    dto.manual_archives = state.manual_archives().iter().map(|a| a.root.to_string_lossy().into_owned()).collect();
    if let Some(worker) = &state.importer { dto.paused = worker.progress().paused; }
    dto
}

fn set_archive_blocking(app:AppHandle,path:String)->Result<ConfigDto,String>{
    let state = app.state::<Mutex<AppState>>();
    let selected = {
        let mut current = state.lock().map_err(|_| "Архив недоступен")?;
        normalize_install_archive(&app, &current.consume_selected_folder(Path::new(&path))?)?
    };
    let auto = app.state::<crate::apple_auto::AutoState>();
    let _yield = auto.yield_for_writer(&selected)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while auto.active_for_switch(None, &selected) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if auto.active_for_switch(None, &selected) {
        return Err("Завершаем текущую запись в выбранный архив. Повторите чуть позже.".into());
    }
    let mut current = state.lock().map_err(|_| "Архив недоступен")?;
    if let Some(archive) = current.archive.as_mut().filter(|a| a.root == selected) {
        archive.browse = crate::folder_browse::FolderBrowse::start_prioritized(
            selected, archive.catalog.latest_browse_paths(256).unwrap_or_default(),
        );
        return Ok(archive_config(&current));
    }
    let old_slot = current.background.iter().position(|a| a.root == selected);
    if old_slot.is_none() { current.free_manual_slot()?; }
    let config = prepare_config_layout(&app)?;
    let archive = open_resolved_install_archive(&app, selected, true)?;
    config.commit()?;
    let worker = if let Some(index) = old_slot {
        let resident = &current.background[index];
        if resident.meta != archive.meta || resident.identity != archive.manual_identity {
            return Err("Архив изменился".into());
        }
        resident.worker.clone()
    } else {
        spawn_archive_worker(&app, &archive, true)?
    };
    if let Err(error) = save_manual_archives(&app, &archive, &current) {
        if old_slot.is_none() {
            if let Ok(gate) = worker.gate.lock() { worker.retire_locked(&gate); }
        }
        return Err(error);
    }
    current.select_manual_archive(archive, worker);
    current.startup_error = None;
    Ok(archive_config(&current))
}

pub(crate) fn spawn_archive_worker(
    app: &AppHandle, archive: &Archive, park: bool,
) -> Result<Arc<crate::importer::ImporterHandle>, String> {
    let destination = archive.root.clone();
    let window = app.clone();
    let emit = move |progress| {
        let state = window.state::<Mutex<AppState>>();
        let selected = state.try_lock().is_ok_and(|g| g.archive.as_ref().is_some_and(|a| a.root == destination));
        if selected { let _ = window.emit("import:progress", progress); }
    };
    let grants = load_source_grants(app, &archive.root);
    if park {
        crate::importer::spawn_parked_importer_at(emit, archive.root.clone(), archive.meta.clone(), grants)
    } else {
        crate::importer::spawn_importer_at(emit, archive.root.clone(), archive.meta.clone(), grants)
    }
}

#[tauri::command]
pub fn pick_folder(app: AppHandle, state: State<'_, Mutex<AppState>>) -> Result<Option<String>, String> {
    state.lock().map_err(|_| "state poisoned".to_string())?.clear_folder_selection();
    let Some(picked) = app.dialog().file().blocking_pick_folder() else { return Ok(None); };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    let selected = state.lock().map_err(|_| "state poisoned".to_string())?.select_folder(path)?;
    Ok(Some(selected.to_string_lossy().into_owned()))
}

fn need_archive<'a>(
    state: &'a State<'_, Mutex<AppState>>,
) -> Result<std::sync::MutexGuard<'a, AppState>, String> {
    let guard = state.lock().map_err(|_| "state poisoned".to_string())?;
    if guard.archive.is_none() {
        return Err("архив не открыт: выберите папку архива".to_string());
    }
    Ok(guard)
}

#[derive(Serialize)]
pub struct EnqueueDto {
    pub queued: u32,
}

/// P1 (ТЗ §5.1): enqueue the folder's media into the persistent queue and
/// wake the import worker. Returns immediately — the worker thread does the
/// hashing/copying/verification and reports progress over `import:progress`.
#[tauri::command]
pub async fn import_folder(
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
    path: String,
) -> Result<EnqueueDto, String> {
    let (selected, root, meta, worker, epoch) = {
        let mut guard=need_archive(&state)?;
        let selected=guard.consume_selected_folder(Path::new(&path))?;

        let root=guard.archive.as_ref().unwrap().root.clone();
        if selected.starts_with(&root) || root.starts_with(&selected) {return Err("Выберите отдельную исходную папку, не содержащую архив".into());}
        let worker=guard.importer.clone().ok_or("Импортёр недоступен")?;
        if worker.resetting.load(std::sync::atomic::Ordering::Acquire){return Err("Очередь завершается, повторите выбор после окончания".into())}
        save_source_grant(&app,&root,&selected)?;
        worker.approve(selected.clone())?;
        (selected,root,guard.archive.as_ref().unwrap().meta.clone(),worker.clone(),worker.queue_epoch.load(std::sync::atomic::Ordering::Acquire))
    };
    let wifi_yield=app.state::<crate::apple_auto::AutoState>().yield_for_writer(&root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _wifi_yield=wifi_yield;
        let _gate=worker.gate.lock().map_err(|_|"Очередь недоступна".to_string())?;
        if worker.stop.load(std::sync::atomic::Ordering::Acquire) {return Err("Архив закрыт".into());}
        if worker.resetting.load(std::sync::atomic::Ordering::Acquire)||worker.queue_epoch.load(std::sync::atomic::Ordering::Acquire)!=epoch{return Err("Выбор отменён при завершении очереди; выберите файлы снова".into())}
        let jobs=ipixly_core::jobs::JobManager::open(&meta.join("queue.db")).map_err(|e|e.to_string())?;
        if worker.paused.load(std::sync::atomic::Ordering::Acquire) {jobs.pause();}
        let queued=crate::importer::enqueue_folder(&jobs,&selected)?;
        worker.begin_batch(jobs.folder_pending().map_err(|e|e.to_string())?);
        worker.wake();
        Ok(EnqueueDto{queued})
    }).await.map_err(|e|e.to_string())?
}

#[tauri::command]
pub fn retry_job(state: State<'_,Mutex<AppState>>,sessions:State<'_,crate::usb_session::UsbSessionState>, id:i64)->Result<(),String>{
    let guard=need_archive(&state)?;
    let worker=guard.importer.as_ref().ok_or("Импортёр недоступен")?;
    let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь завершения текущего файла".to_string())?;
    let jobs=&guard.archive.as_ref().unwrap().jobs;
    if worker.stop.load(std::sync::atomic::Ordering::Acquire){return Err("Архив закрыт".into())}
    if worker.resetting.load(std::sync::atomic::Ordering::Acquire){return Err("Очередь завершается".into())}
    let paused=worker.paused.load(std::sync::atomic::Ordering::Acquire);
    jobs.synchronize_pause(paused);
    let job=jobs.retry_candidate(id).map_err(|e|e.to_string())?.ok_or("Задача не ожидает повтора")?;
    if job.is_retired_icloud(){return Err("Старый локальный импорт iCloud больше не поддерживается. Запись сохранена.".into())}
    if job.transport.as_deref()==Some("apple_wifi"){return Err("Для повтора Wi-Fi откройте синхронизацию iPhone.".into())}
    match job.source.as_str(){
        "apple_usb"=>sessions.with_completed_scan(worker,|device|{
            if device!=Some(job.source_device_id.as_str()){return Err("Подключите исходный iPhone и дождитесь полного сканирования USB".into())}
            let files=worker.usb_preview_files(&job.source_device_id,&[job.asset_uuid.clone()])?;
            let file=files.first().ok_or("Файл отсутствует в текущем скане")?;
            if job.resource_kind!="original"||file.rel!=job.rel_path||Some(file.size)!=job.expected_size||file.size==0{return Err("Файл изменился; запись сохранена. Выберите новый файл отдельно.".into())}
            worker.enqueue_usb(jobs,&job.source_device_id,&[job.asset_uuid.clone()])?;Ok(())
        })?,
        "folder"=>{if !jobs.retry_folder(id).map_err(|e|e.to_string())?{return Err("Задача не ожидает повтора".into())}},
        "localsend"=>return Err("Старый способ приёма больше недоступен. Импортируйте оригинал заново с iPhone.".into()),
        _=>return Err("Повторите выбор исходного файла".into()),
    }
    worker.begin_or_extend_batch(jobs.folder_pending().map_err(|e|e.to_string())?);
    if !paused{worker.wake();}
    Ok(())
}

/// USB-only discovery, deliberately initiated from a separate pane. No
/// device is paired automatically and no Wi-Fi interfaces are used.
#[tauri::command]
pub async fn usb_devices()->Result<Vec<String>,String>{
    tauri::async_runtime::spawn_blocking(|| crate::usb::runtime()?.block_on(crate::usb::devices()))
        .await.map_err(|e|e.to_string())?
}

#[tauri::command]
pub async fn usb_setup_apple_devices(window:tauri::WebviewWindow)->Result<bool,String>{
    if window.label()!="main"{return Err("Недоступно".into())}
    let outcome=tauri::async_runtime::spawn_blocking(||crate::apple_components::run(true))
        .await.map_err(|_|"Не удалось проверить компоненты Apple".to_owned())?;
    match outcome {
        0 => Ok(true),
        21 => Ok(false),
        _ => Err("Откройте Microsoft Store, чтобы установить Apple Devices".into()),
    }
}

/// Explicit fixed official Store page, never downloads or installs drivers.
#[tauri::command]
pub async fn usb_open_apple_devices(window:tauri::WebviewWindow)->Result<(),String>{
    if window.label()!="main"{return Err("Недоступно".into())}
    tauri::async_runtime::spawn_blocking(|| {
        use windows::{core::{PCWSTR,w},Win32::{System::Com::{CoInitializeEx,CoUninitialize,COINIT_APARTMENTTHREADED,COINIT_DISABLE_OLE1DDE},UI::{Shell::ShellExecuteW,WindowsAndMessaging::SW_SHOWNORMAL}}};
        unsafe{
            CoInitializeEx(None,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE).ok().map_err(|_|"Не удалось открыть Microsoft Store".to_string())?;
            let result=ShellExecuteW(None,w!("open"),w!("https://apps.microsoft.com/detail/9NP83LWLPZ9K"),PCWSTR::null(),PCWSTR::null(),SW_SHOWNORMAL);
            CoUninitialize();
            if result.0 as isize<=32{return Err("Не удалось открыть Microsoft Store".into())}
        }
        Ok(())
    }).await.map_err(|_|"Не удалось открыть Microsoft Store".to_string())?
}

#[tauri::command]
pub async fn usb_folders(device:String)->Result<Vec<String>,String>{
    tauri::async_runtime::spawn_blocking(move || crate::usb::runtime()?.block_on(crate::usb::folders(&device)))
        .await.map_err(|e|e.to_string())?
}

#[tauri::command]
pub async fn usb_scan(state:State<'_,Mutex<AppState>>,device:String,folder:String)->Result<crate::usb::UsbScan,String>{
    let worker=need_archive(&state)?.importer.clone().ok_or("Импортёр недоступен")?;
    tauri::async_runtime::spawn_blocking(move ||{
        let scan=crate::usb::runtime()?.block_on(crate::usb::scan(&device,&folder))?;
        worker.remember_usb_scan(device,&scan)?;
        Ok(scan)
    }).await.map_err(|e|e.to_string())?
}

#[tauri::command]
pub async fn usb_gallery(state:State<'_,Mutex<AppState>>,device:String,cursor:Option<crate::usb::UsbCursor>,raw:Option<bool>)->Result<crate::usb::UsbGallery,String>{
    let worker=need_archive(&state)?.importer.clone().ok_or("Archive unavailable")?;
    tauri::async_runtime::spawn_blocking(move ||{
        let append=cursor.is_some();let raw=raw.unwrap_or(false);let rt=crate::usb::runtime()?;
        let index=if !append&&!raw {
            let acquired=rt.block_on(async{let afc=crate::usb::connect(&device).await.ok()?;crate::apple_photo_acquisition::read_apple_photo_index(afc).await.ok()}).map(std::sync::Arc::new);
            *worker.usb_metadata.lock().map_err(|_|"USB metadata unavailable")?=Some((device.clone(),acquired.clone()));acquired
        }else{
            let cache=worker.usb_metadata.lock().map_err(|_|"USB metadata unavailable")?;
            let (id,index)=cache.as_ref().ok_or("Start a new gallery scan")?;
            if id!=&device{return Err("Wrong USB device".into())}index.clone()
        };
        let scan=rt.block_on(crate::usb::gallery(&device,cursor,index.as_deref(),raw))?;
        worker.remember_usb_gallery(device,&scan.files,append)?;
        Ok(scan)
    }).await.map_err(|e|e.to_string())?
}

#[tauri::command]
pub async fn usb_thumbnails(state:State<'_,Mutex<AppState>>,sessions:State<'_,crate::usb_session::UsbSessionState>,device:String,token:String,paths:Vec<String>)->Result<Vec<Option<String>>,String>{
    let worker=need_archive(&state)?.importer.clone().ok_or("Archive unavailable")?;
    let (files,cancel)=sessions.thumbnail_grant(&worker,&token,&device,&paths)?;
    let worker_run=worker.clone();let cancel_run=cancel.clone();let device_run=device.clone();
    let session = sessions.inner().clone();
    let result=tauri::async_runtime::spawn_blocking(move ||{
        session.with_device_io(&device_run, || {
            crate::usb::runtime()?.block_on(crate::usb::thumbnails_checked(&device_run,&files,||{
                !cancel_run.load(std::sync::atomic::Ordering::Acquire)&&!worker_run.stop.load(std::sync::atomic::Ordering::Acquire)
            }))
        })
    }).await.map_err(|e|e.to_string())?;
    if !sessions.thumbnail_grant_current(&worker,&token,&device,&cancel){return Err("USB gallery replaced".into())}
    result
}

#[derive(Serialize,Clone)]
struct UsbEnqueueProgress {
    request: String,
    prepared: u32,
    total: u32,
    committed: bool,
}

#[tauri::command]
pub async fn usb_enqueue(app:AppHandle,state:State<'_,Mutex<AppState>>,archive:String,token:String,device:String,paths:Vec<String>,request:Option<String>)->Result<EnqueueDto,String>{
    if request.as_ref().is_some_and(|r|r.is_empty()||r.len()>80||!r.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-')){
        return Err("Неверный идентификатор запроса".into())
    }
    let (root,meta,worker,epoch)={
        let guard=need_archive(&state)?;let worker=guard.importer.clone().ok_or("Импорт недоступен")?;
        if worker.resetting.load(std::sync::atomic::Ordering::Acquire){return Err("Очередь завершается".into())}
        let archive=guard.archive.as_ref().filter(|selected| selected.root==Path::new(&archive)).ok_or("Архив изменился")?;
        (archive.root.clone(),archive.meta.clone(),worker.clone(),worker.queue_epoch.load(std::sync::atomic::Ordering::Acquire))
    };
    let wifi_yield=app.state::<crate::apple_auto::AutoState>().yield_for_writer(&root)?;
    tauri::async_runtime::spawn_blocking(move ||{
        let _wifi_yield=wifi_yield;
        let _gate=worker.gate.lock().map_err(|_|"Очередь недоступна")?;
        if worker.stop.load(std::sync::atomic::Ordering::Acquire){return Err("Архив закрыт".into())}
        if worker.resetting.load(std::sync::atomic::Ordering::Acquire)||worker.queue_epoch.load(std::sync::atomic::Ordering::Acquire)!=epoch{return Err("Выбор отменён при завершении очереди; выберите файлы снова".into())}
        let jobs=ipixly_core::jobs::JobManager::open(&meta.join("queue.db")).map_err(|e|e.to_string())?;
        if worker.paused.load(std::sync::atomic::Ordering::Acquire){jobs.pause()}
        let total=paths.len().min(u32::MAX as usize) as u32;
        if !app.state::<crate::usb_session::UsbSessionState>().enqueue_scope_current(&worker,&token,&device) {
            return Err("Галерея изменилась. Выберите файлы снова".into())
        }
        let commit=worker.enqueue_usb_progress(&jobs,&device,&paths,|prepared|{
            if let Some(id)=&request {
                let _=app.emit("import:enqueue-progress",UsbEnqueueProgress{request:id.clone(),prepared,total,committed:false});
            }
        })?;
        // Both accepted and pending counts are from the same successful
        // transaction. No failed post-commit query can misreport rollback.
        worker.begin_or_extend_batch(commit.pending);
        if let Some(id)=request {
            let _=app.emit("import:enqueue-progress",UsbEnqueueProgress{request:id,prepared:commit.accepted,total,committed:true});
        }
        worker.wake();
        Ok(EnqueueDto{queued:commit.accepted})
    }).await.map_err(|e|e.to_string())?
}
/// Live progress snapshot of the import worker batch.
#[tauri::command]
pub fn get_import_status(state: State<'_, Mutex<AppState>>) -> Result<crate::importer::ProgressDto, String> {
    let guard = state.lock().map_err(|_| "state poisoned".to_string())?;
    match &guard.importer {
        Some(worker) => Ok(worker.progress()),
        None => Ok(crate::importer::ProgressDto {
            total: 0,
            done: 0,
            imported: 0,
            duplicates: 0,
            failed: 0,
            paused: false,
            running: false,
            errors: Vec::new(),
        }),
    }
}

#[derive(Serialize)]
pub struct LiveReindexPage{next_id:Option<i64>,examined:usize,matched:usize,unavailable:usize}
/// Explicit, bounded local archive metadata repair. Each original is opened
/// read-only with safe handles, and SHA checked against the catalog before
/// adding an identity record. A stale or unreadable original is not paired.
#[tauri::command]
pub async fn reindex_live_page(state:State<'_,Mutex<AppState>>,archive_path:String,after_id:i64,limit:u32)->Result<LiveReindexPage,String>{
    if after_id<0||limit==0||limit>32{return Err("Недопустимый диапазон индексации".into())}
    let (root,meta,worker)={
        let g=need_archive(&state)?;
        let a=g.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Архив изменён")?;
        (a.root.clone(),a.meta.clone(),g.importer.clone().ok_or("Архив недоступен")?)
    };
    tauri::async_runtime::spawn_blocking(move||{
        use std::sync::atomic::Ordering;
        let catalog=ipixly_core::catalog::Catalog::open(&meta.join("catalog.db")).map_err(|e|e.to_string())?;
        let batch=catalog.unindexed_live_resources(after_id,limit).map_err(|e|e.to_string())?;
        let n=batch.len();let mut examined=0;let mut matched=0;let mut unavailable=0;let mut cursor=after_id;let mut bytes=0u64;
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
        for r in batch{
            if worker.stop.load(Ordering::Acquire){return Err("Архив закрыт".into())}
            if examined>0&&(std::time::Instant::now()>=deadline||bytes.saturating_add(r.size)>512*1024*1024){break}
            cursor=r.id;examined+=1;bytes=bytes.saturating_add(r.size);
            match crate::archive_preview::index_live_resource(&root,&catalog,&r,&worker.stop){
                Ok(true)=>matched+=1,Ok(false)=>{},Err(_)=>unavailable+=1
            }
        }
        let next_id=if examined<n||n==limit as usize{Some(cursor)}else{None};
        Ok(LiveReindexPage{next_id,examined,matched,unavailable})
    }).await.map_err(|_|"Индексация недоступна".to_string())?
}
pub(crate) fn merge_browse(a:&Archive,items:Vec<ItemDto>,query:Option<&str>)->Vec<ItemDto>{
    // When the first import creates Imported, drop old plain-folder grants
    // from this response immediately; status polling starts the new scope once.
    let rows=if a.browse.scope_narrowed(){Vec::new()}else{a.browse.rows()};
    let suppressed=crate::cleanup_delete::quarantined_group_paths(a);
    // Exact relative spelling prevents a case-colliding or same-size unrelated
    // browse row from being given another item's mutable catalog identity.
    let index:std::collections::HashMap<_,_>=rows.iter().map(|r|(r.rel.as_str(),r.size)).collect();
    let mut known=std::collections::HashSet::new();
    let mut result=Vec::new();
    let mut fresh_checks=0usize;
    // A just-published catalog resource may not yet be in the browse snapshot.
    // Verify only exact ordinary paths and sizes, bounded per response.
    // Catalog resources are ordered by insertion ID. Favor newest publications
    // when a burst outruns this bounded verification budget. Final chronological
    // ordering below remains independent of iteration order.
    for item in items.into_iter().rev(){
        let key=item.rel_path.replace('\\',"/");
        if suppressed.contains(&key){known.insert(key);continue}
        let indexed=index.get(key.as_str()).is_some_and(|size|*size==item.size);
        let missing=!index.contains_key(key.as_str());
        let fresh=if missing&&fresh_checks<128{
            fresh_checks+=1;
            crate::folder_browse::checked_browse_path(&a.root,&key).is_some_and(|(path,holds)|{
                let Some(file)=holds.last() else{return false};let Ok(meta)=file.metadata() else{return false};
                if meta.len()!=item.size{return false}
                // The exact ordinary handle and ancestors are held until the
                // row is recorded. Preserve session and reuse this proof on the
                // next catalog snapshot instead of rescanning every imported file.
                a.browse.remember_catalog_row(&key,&path,&meta,crate::cleanup::cleanup_file_identity(file));true
            })
        }else{false};
        if item.hidden||indexed||fresh{known.insert(key);}
        if indexed||fresh{result.push(item)}
    }
    let search=query.map(|q|q.to_lowercase());
    for row in rows{
        if suppressed.contains(&row.rel)||known.contains(&row.rel)||search.as_ref().is_some_and(|q|!row.rel.to_lowercase().contains(q)){continue}
        let taken_at_utc=row.modified.map(|t|crate::state::date_of(t).1);
        let date_source=taken_at_utc.as_ref().map(|_|"file_modified".to_owned());
        result.push(ItemDto{
            asset_id:row.id,asset_uuid:format!("browse-{}-{}",a.browse.session,row.id),
            kind:if row.is_video{"video".into()}else{"photo".into()},favorite:false,hidden:false,
            taken_at_utc,date_source,tz_offset_minutes:None,embedded_original_local:None,embedded_original_offset_minutes:None,embedded_original_source:None,imported_at:String::new(),resource_kind:"original".into(),
            rel_path:row.rel,abs_path:String::new(),size:row.size,sha256:String::new(),
            live_companion_asset_id:None,live_companion_rel_path:None,live_is_motion:false,
            verified_import:false,available:true,browse_session:Some(a.browse.session),
        });
    }
    // Stable newest-first response regardless of filesystem discovery order.
    result.sort_unstable_by(|a,b|b.embedded_original_local.as_ref().or(b.taken_at_utc.as_ref()).cmp(&a.embedded_original_local.as_ref().or(a.taken_at_utc.as_ref())).then_with(||a.rel_path.cmp(&b.rel_path)));
    result
}

#[cfg(test)]
mod recent_browse_tests{
    use super::*;
    #[test]
    fn first_import_narrows_plain_scope_and_revokes_old_grants_once(){
        let d=tempfile::tempdir().unwrap();let root=d.path().canonicalize().unwrap();std::fs::write(root.join("outside.jpg"),b"old").unwrap();
        let mut a=Archive::open(root.clone()).unwrap();for _ in 0..100{if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(10));}assert!(a.browse.status().done);
        assert!(!a.browse.scope_narrowed());let original=a.browse.session;let cancel=a.browse.cancel_flag();assert!(a.browse.rows().iter().any(|r|r.rel=="outside.jpg"));
        std::fs::create_dir_all(root.join("imported")).unwrap();std::fs::write(root.join("imported/inside.jpg"),b"new").unwrap();
        assert!(a.browse.scope_narrowed());assert!(merge_browse(&a,Vec::new(),None).is_empty());
        refresh_if_scope_narrowed(&mut a);let managed=a.browse.session;assert_ne!(managed,original);assert!(cancel.load(std::sync::atomic::Ordering::Acquire));
        refresh_if_scope_narrowed(&mut a);assert_eq!(a.browse.session,managed);assert!(!a.browse.scope_narrowed());
        for _ in 0..100{if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(10));}assert!(a.browse.status().done);
        let rows=merge_browse(&a,Vec::new(),None);assert_eq!(rows.len(),1);assert_eq!(rows[0].rel_path,"imported/inside.jpg");
    }
    #[test]
    fn catalog_burst_keeps_browse_session_and_publishes_all_verified_rows(){
        let d=tempfile::tempdir().unwrap();let root=d.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("imported")).unwrap();std::fs::write(root.join("imported/existing.jpg"),b"old").unwrap();
        let a=Archive::open(root.clone()).unwrap();
        for _ in 0..100{if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(10));}assert!(a.browse.status().done);
        let session=a.browse.session;let old=a.browse.rows()[0].clone();let dev=a.catalog.device("apple_usb","synthetic",None).unwrap();
        for n in 0..137{
            let rel=format!("imported/new-{n}.jpg");let bytes=n.to_string().into_bytes();let sha=Sha256::digest(&bytes).iter().map(|b|format!("{b:02x}")).collect::<String>();
            std::fs::write(root.join(&rel),&bytes).unwrap();let id=a.catalog.upsert_asset(dev,&format!("new-{n}"),"photo",None,None,false,false,false).unwrap();
            a.catalog.record_resource(id,ipixly_core::catalog::ResourceKind::Original,&rel,bytes.len() as u64,&sha).unwrap();
        }
        let first=merge_browse(&a,to_dto(&a,a.catalog.library().unwrap()),None);assert_eq!(first.len(),129);assert_eq!(a.browse.status().found,129);
        let second=merge_browse(&a,to_dto(&a,a.catalog.library().unwrap()),None);assert_eq!(second.len(),138);assert_eq!(a.browse.status().found,138);
        assert_eq!(a.browse.session,session);assert_eq!(a.browse.lookup(old.id,&old.rel).unwrap().size,old.size);assert!(second.iter().any(|x|x.rel_path==old.rel&&x.asset_id==old.id&&x.browse_session==Some(session)));
        let revision=a.browse.status().revision;let third=merge_browse(&a,to_dto(&a,a.catalog.library().unwrap()),None);assert_eq!(third.len(),138);assert_eq!(a.browse.status().revision,revision);assert_eq!(a.browse.rows().iter().map(|r|r.id).collect::<std::collections::HashSet<_>>().len(),138);
    }
    #[test]
    fn catalog_identity_visible_even_before_import_is_in_scan(){
        let d=tempfile::tempdir().unwrap();let root=d.path().canonicalize().unwrap();
        let mut a=Archive::open(root.clone()).unwrap();
        for _ in 0..100 {if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(10));}assert!(a.browse.status().done);
        let bytes=b"\xff\xd8\xffsynthetic";let sha=Sha256::digest(bytes).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let rel=format!("imported/localsend/{sha}.jpg");std::fs::create_dir_all(root.join("imported/localsend")).unwrap();std::fs::write(root.join(&rel),bytes).unwrap();
        let device=a.catalog.device("localsend","synthetic",None).unwrap();let id=a.catalog.upsert_asset(device,&sha,"photo",None,None,true,false,false).unwrap();
        a.catalog.record_resource(id,ipixly_core::catalog::ResourceKind::Original,&rel,bytes.len() as u64,&sha).unwrap();
        let rows=merge_browse(&a,to_dto(&a,a.catalog.library().unwrap()),None);assert_eq!(rows.len(),1);assert_eq!(rows[0].asset_id,id);assert!(rows[0].favorite&&rows[0].verified_import&&rows[0].available);
        let orphan=format!("imported/localsend/{}.jpg","a".repeat(64));std::fs::write(root.join(&orphan),bytes).unwrap();std::fs::write(root.join("ordinary.jpg"),bytes).unwrap();
        a.browse=crate::folder_browse::FolderBrowse::start(root);
        for _ in 0..100 {if a.browse.status().done{break}std::thread::sleep(std::time::Duration::from_millis(10));}assert!(a.browse.status().done);
        let rows=merge_browse(&a,to_dto(&a,a.catalog.library().unwrap()),None);assert_eq!(rows.len(),2);
        assert!(rows.iter().any(|r|r.rel_path==rel&&r.asset_id==id));
        assert!(rows.iter().any(|r|r.rel_path==orphan&&r.asset_id<0&&!r.verified_import));
        assert!(!rows.iter().any(|r|r.rel_path=="ordinary.jpg"));
    }
}
#[derive(Serialize)]
pub struct BrowseStatusDto{pub archive_path:String,pub session:u64,pub status:crate::folder_browse::BrowseStatus}
fn refresh_if_scope_narrowed(a:&mut Archive){
    if a.browse.scope_narrowed(){a.browse=crate::folder_browse::FolderBrowse::start_prioritized(a.root.clone(),a.catalog.latest_browse_paths(256).unwrap_or_default());}
}
#[tauri::command]
pub fn get_browse_status(state:State<'_,Mutex<AppState>>)->Result<BrowseStatusDto,String>{
    let mut guard=need_archive(&state)?;let a=guard.archive.as_mut().unwrap();refresh_if_scope_narrowed(a);
    Ok(BrowseStatusDto{archive_path:a.root.to_string_lossy().into_owned(),session:a.browse.session,status:a.browse.status()})
}

#[tauri::command]
pub fn refresh_folder_browse(state:State<'_,Mutex<AppState>>,archive_path:String)->Result<(),String>{
    let mut guard=need_archive(&state)?;
    let a=guard.archive.as_mut().unwrap();
    if a.root.to_string_lossy()!=archive_path.as_str(){return Err("Активный архив изменён".into())}
    a.browse=crate::folder_browse::FolderBrowse::start_prioritized(a.root.clone(),a.catalog.latest_browse_paths(256).unwrap_or_default());
    Ok(())
}
#[tauri::command]
pub fn list_library(state: State<'_, Mutex<AppState>>, archive_path:Option<String>) -> Result<Vec<ItemDto>, String> {
    let guard = need_archive(&state)?;
    let archive = guard.archive.as_ref().unwrap();
    if archive_path.as_ref().is_some_and(|p|archive.root.to_string_lossy()!=p.as_str()){return Err("Активный архив изменён".into())}
    let items = archive.catalog.library().map_err(|e| e.to_string())?;
    Ok(merge_browse(archive,to_dto(archive, items),None))
}

#[tauri::command]
pub fn search(
    state: State<'_, Mutex<AppState>>,
    query: String,
    archive_path:Option<String>,
) -> Result<Vec<ItemDto>, String> {
    let guard = need_archive(&state)?;
    let archive = guard.archive.as_ref().unwrap();
    if archive_path.as_ref().is_some_and(|p|archive.root.to_string_lossy()!=p.as_str()){return Err("Активный архив изменён".into())}
    let all=archive.catalog.library().map_err(|e|e.to_string())?;
    let joined=merge_browse(archive,to_dto(archive,all),None);
    let terms=crate::library_search::Terms::new(&query);
    let ids:std::collections::HashSet<_>=joined.iter().filter(|i|terms.matches(&crate::library_search::Fields{
        path:&i.rel_path,uuid:&i.asset_uuid,kind:&i.kind,date:i.taken_at_utc.as_deref(),imported:&i.imported_at,
        live:i.live_companion_asset_id.is_some()||i.resource_kind=="live_video",favorite:i.favorite,hidden:i.hidden,
    })).map(|i|i.asset_id).collect();
    // Keep original and companion resources for a matching logical Live object.
    let partners:std::collections::HashSet<_>=joined.iter().filter(|i|ids.contains(&i.asset_id)).filter_map(|i|i.live_companion_asset_id).collect();
    Ok(joined.into_iter().filter(|i|ids.contains(&i.asset_id)||partners.contains(&i.asset_id)).collect())
}

#[tauri::command]
pub fn favorite(
    state: State<'_, Mutex<AppState>>,
    asset_id: i64,
    favorite: bool,
) -> Result<(), String> {
    let guard = need_archive(&state)?;
    let archive = guard.archive.as_ref().unwrap();
    archive
        .catalog
        .set_favorite(asset_id, favorite)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn hide(
    state: State<'_, Mutex<AppState>>,
    asset_id: i64,
    hidden: bool,
) -> Result<(), String> {
    let guard = need_archive(&state)?;
    let archive = guard.archive.as_ref().unwrap();
    archive.catalog.set_hidden(asset_id, hidden).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_jobs(state: State<'_, Mutex<AppState>>) -> Result<Vec<JobDto>, String> {
    let guard = need_archive(&state)?;
    let archive = guard.archive.as_ref().unwrap();
    let journal = archive.jobs.recent_for_queue(50).map_err(|e| e.to_string())?;
    Ok(journal
        .into_iter()
        .map(|j| JobDto {
            id: j.id,
            state: j.state,
            source: j.source,
            expected_size: j.expected_size,
            bytes_done: j.bytes_done,
            rel_path: j.rel_path,
            attempts: j.attempts,
            transport: j.transport,
            last_error: j.last_error,
            updated_at: j.updated_at,
        })
        .collect())
}

#[derive(Serialize)]
pub struct JobPageDto{jobs:Vec<JobDto>,next:Option<i64>}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueViewSource {
    All,
    Usb,
    Wifi,
    Icloud,
}

impl From<QueueViewSource> for ipixly_core::jobs::QueueSource {
    fn from(source: QueueViewSource) -> Self {
        match source {
            QueueViewSource::All => Self::All,
            QueueViewSource::Usb => Self::Usb,
            QueueViewSource::Wifi => Self::Wifi,
            QueueViewSource::Icloud => Self::ICloud,
        }
    }
}

#[tauri::command]
pub fn get_jobs_page(state:State<'_,Mutex<AppState>>,filter:String,before:Option<i64>,source:Option<QueueViewSource>)->Result<JobPageDto,String>{
    let guard=need_archive(&state)?;let jobs=&guard.archive.as_ref().unwrap().jobs;
    let mut rows=jobs.source_journal_page(source.unwrap_or(QueueViewSource::All).into(),&filter,before,51).map_err(|e|e.to_string())?;
    let more=rows.len()>50;rows.truncate(50);let next=if more{rows.last().map(|j|j.id)}else{None};
    Ok(JobPageDto{jobs:rows.into_iter().map(|j|JobDto{id:j.id,state:j.state,source:j.source,expected_size:j.expected_size,bytes_done:j.bytes_done,rel_path:j.rel_path,attempts:j.attempts,transport:j.transport,last_error:j.last_error,updated_at:j.updated_at}).collect(),next})
}
#[tauri::command]
pub fn get_manual_jobs_page(state:State<'_,Mutex<AppState>>,filter:String,before:Option<i64>)->Result<JobPageDto,String>{
    let guard=need_archive(&state)?;let jobs=&guard.archive.as_ref().unwrap().jobs;
    let mut rows=jobs.manual_journal_page(&filter,before,51).map_err(|e|e.to_string())?;
    let more=rows.len()>50;rows.truncate(50);let next=if more{rows.last().map(|j|j.id)}else{None};
    Ok(JobPageDto{jobs:rows.into_iter().map(|j|JobDto{id:j.id,state:j.state,source:j.source,expected_size:j.expected_size,bytes_done:j.bytes_done,rel_path:j.rel_path,attempts:j.attempts,transport:j.transport,last_error:j.last_error,updated_at:j.updated_at}).collect(),next})
}
#[tauri::command]
pub fn archive_completed_jobs(state:State<'_,Mutex<AppState>>)->Result<usize,String>{
    let guard=need_archive(&state)?;let worker=guard.importer.as_ref().ok_or("Импорт недоступен")?;
    let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь окончания текущего файла")?;
    if worker.stop.load(std::sync::atomic::Ordering::Acquire){return Err("Архив закрыт".into())}
    let jobs=&guard.archive.as_ref().unwrap().jobs;let summary=jobs.queue_summary().map_err(|e|e.to_string())?;
    if summary.copying+summary.verifying>0||(!worker.paused.load(std::sync::atomic::Ordering::Acquire)&&summary.discovered+summary.queued>0){return Err("Приостановите импорт или дождитесь окончания".into())}
    jobs.acknowledge_done().map_err(|e|e.to_string())
}
#[tauri::command]
pub fn archive_completed_manual_jobs(state:State<'_,Mutex<AppState>>)->Result<usize,String>{
    let guard=need_archive(&state)?;let worker=guard.importer.as_ref().ok_or("Импорт недоступен")?;
    let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь окончания текущего файла")?;
    if worker.stop.load(std::sync::atomic::Ordering::Acquire){return Err("Архив закрыт".into())}
    let jobs=&guard.archive.as_ref().unwrap().jobs;let summary=jobs.manual_queue_summary().map_err(|e|e.to_string())?;
    if summary.copying+summary.verifying>0||(!worker.paused.load(std::sync::atomic::Ordering::Acquire)&&summary.discovered+summary.queued>0){return Err("Приостановите импорт или дождитесь окончания".into())}
    jobs.acknowledge_manual_done().map_err(|e|e.to_string())
}
#[derive(Serialize)]
pub struct CancelQueueDto{cancelled:u64,archived_done:u64,archived_errors:u64}
struct QueueResetGuard(std::sync::Arc<crate::importer::ImporterHandle>);
impl Drop for QueueResetGuard{fn drop(&mut self){self.0.resetting.store(false,std::sync::atomic::Ordering::Release);self.0.wake();}}
/// Explicitly confirmed queue reset: stop new claims now, let the one current
/// original settle, then make a durable journal transition without file deletion.
#[tauri::command]
pub async fn cancel_queue(app:AppHandle,state:State<'_,Mutex<AppState>>)->Result<CancelQueueDto,String>{
    use std::sync::atomic::Ordering;
    let (meta,worker,reset)={
        let guard=need_archive(&state)?;
        let worker=guard.importer.clone().ok_or("Импорт недоступен")?;
        if worker.stop.load(Ordering::Acquire){return Err("Архив закрыт".into())}
        if worker.resetting.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){return Err("Очередь уже завершается".into())}
        worker.pause();worker.queue_epoch.fetch_add(1,Ordering::AcqRel);
        (guard.archive.as_ref().unwrap().meta.clone(),worker.clone(),QueueResetGuard(worker))
    };
    let owner=worker.clone();let result=tauri::async_runtime::spawn_blocking(move||{
        let _reset=reset;let jobs=ipixly_core::jobs::JobManager::open(&meta.join("queue.db")).map_err(|e|e.to_string())?;
        jobs.request_cancel().map_err(|e|e.to_string())?;
        let _gate=owner.gate.lock().map_err(|_|"Очередь недоступна")?;
        // Current lease was synchronous under writer gate.
        // Retired transport records remain historical.
        jobs.recover_stuck().map_err(|e|e.to_string())?;
        let r=jobs.settle_cancel().map_err(|e|e.to_string())?;
        owner.clear_queue_after_reset();
        Ok::<_,String>(CancelQueueDto{cancelled:r.cancelled,archived_done:r.archived_done,archived_errors:r.archived_errors})
    }).await.map_err(|e|e.to_string())?;
    if result.is_ok(){if let Ok(g)=state.lock(){if g.importer.as_ref().is_some_and(|w|std::sync::Arc::ptr_eq(w,&worker)){if let Some(a)=g.archive.as_ref(){a.jobs.synchronize_pause(worker.paused.load(Ordering::Acquire))}}}}
    result
}
#[derive(Serialize)]
pub(crate) struct ManualQueueArchive {
    archive: String,
    progress: crate::importer::ProgressDto,
    pending: u64,
    done: u64,
    failed: u64,
    objects: Option<(u64, u64)>,
    resetting: bool,
}

#[tauri::command]
pub(crate) async fn background_manual_queues(app: AppHandle, window: tauri::WebviewWindow) -> Result<Vec<ManualQueueArchive>, String> {
    if window.label() != "main" { return Err("Откройте очередь iPixly".into()) }
    let archives = app.state::<Mutex<AppState>>().lock().map_err(|_| "Архив недоступен")?.background.clone();
    tauri::async_runtime::spawn_blocking(move || {
        archives.iter().filter_map(|archive| {
            let jobs = archive.jobs(true).ok()?;
            let summary = jobs.manual_queue_summary().ok()?;
            Some(ManualQueueArchive {
                archive: archive.root.to_string_lossy().into_owned(),
                progress: archive.worker.progress(),
                pending: summary.discovered + summary.queued + summary.copying + summary.verifying + summary.paused,
                done: summary.done,
                failed: summary.error + summary.source_unavailable,
                objects: (summary.total > 0 && summary.known_media_files == summary.total)
                    .then_some((summary.known_media_done, summary.known_media_objects)),
                resetting: archive.worker.resetting.load(std::sync::atomic::Ordering::Acquire),
            })
        }).collect()
    }).await.map_err(|_| "Очереди недоступны".into())
}

#[derive(serde::Deserialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum ManualQueueAction { Pause, Resume, Cancel }

#[tauri::command]
pub(crate) async fn background_manual_action(app: AppHandle, window: tauri::WebviewWindow, archive: String, action: ManualQueueAction) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    if window.label() != "main" { return Err("Откройте очередь iPixly".into()) }
    let owner = {
        let state = app.state::<Mutex<AppState>>();
        let state = state.lock().map_err(|_| "Архив недоступен")?;
        state.manual_archives().into_iter().find(|a| a.root.to_str() == Some(archive.as_str()))
            .ok_or("Эта очередь больше не открыта")?
    };
    tauri::async_runtime::spawn_blocking(move || {
        let jobs = owner.jobs(false)?;
        let worker = &owner.worker;
        if worker.stop.load(Ordering::Acquire) || worker.resetting.load(Ordering::Acquire) {
            return Err("Очередь пока недоступна".into());
        }
        match action {
            ManualQueueAction::Pause => {
                worker.pause();
                jobs.park_folder().map_err(|_| "Не удалось приостановить очередь")?;
            }
            ManualQueueAction::Resume => {
                let request = ResumeRequest { root: owner.root.clone(), worker: worker.clone(), epoch: worker.queue_epoch.load(Ordering::Acquire) };
                let auto = app.state::<crate::apple_auto::AutoState>();
                wait_resume_gate(&auto, &request, || {
                    let sessions = app.state::<crate::usb_session::UsbSessionState>();
                    let resumed = sessions.with_completed_scan(worker, |id| worker.resume_validated_usb(&jobs, id))?;
                    worker.begin_or_extend_batch(resumed.pending);
                    worker.resume();
                    Ok(())
                })?;
            }
            ManualQueueAction::Cancel => {
                if worker.resetting.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err() {
                    return Err("Очередь уже останавливается".into());
                }
                let _reset = QueueResetGuard(worker.clone());
                worker.pause();
                worker.queue_epoch.fetch_add(1, Ordering::AcqRel);
                jobs.request_cancel().map_err(|_| "Не удалось остановить очередь")?;
                let _gate = worker.gate.lock().map_err(|_| "Очередь недоступна")?;
                jobs.recover_stuck().map_err(|_| "Очередь недоступна")?;
                jobs.settle_cancel().map_err(|_| "Не удалось остановить очередь")?;
                worker.clear_queue_after_reset();
            }
        }
        Ok(())
    }).await.map_err(|_| "Действие не выполнено".to_string())?
}

#[derive(Serialize)]
pub struct QueueSummaryDto {
    total:u64,archived_done:u64,archived_errors:u64,archived_cancelled:u64,discovered:u64,queued:u64,copying:u64,verifying:u64,done:u64,paused:u64,error:u64,source_unavailable:u64,
    verified_bytes:u64,known_total_bytes:u64,unknown_sizes:u64,
    known_media_objects:u64,known_media_done:u64,known_media_files:u64,
}
#[tauri::command]
pub fn get_queue_summary(state:State<'_,Mutex<AppState>>,source:Option<QueueViewSource>)->Result<QueueSummaryDto,String>{
    let guard=need_archive(&state)?;
    let s=guard.archive.as_ref().unwrap().jobs.source_summary(source.unwrap_or(QueueViewSource::All).into()).map_err(|e|e.to_string())?;
    Ok(QueueSummaryDto{total:s.total,archived_done:s.archived_done,archived_errors:s.archived_errors,archived_cancelled:s.archived_cancelled,discovered:s.discovered,queued:s.queued,copying:s.copying,verifying:s.verifying,
        done:s.done,paused:s.paused,error:s.error,source_unavailable:s.source_unavailable,
        verified_bytes:s.verified_bytes,known_total_bytes:s.known_total_bytes,unknown_sizes:s.unknown_sizes,
        known_media_objects:s.known_media_objects,known_media_done:s.known_media_done,known_media_files:s.known_media_files})
}
#[tauri::command]
pub fn get_manual_queue_summary(state:State<'_,Mutex<AppState>>)->Result<QueueSummaryDto,String>{
    let guard=need_archive(&state)?;
    let s=guard.archive.as_ref().unwrap().jobs.manual_queue_summary().map_err(|e|e.to_string())?;
    Ok(QueueSummaryDto{total:s.total,archived_done:s.archived_done,archived_errors:s.archived_errors,archived_cancelled:s.archived_cancelled,discovered:s.discovered,queued:s.queued,copying:s.copying,verifying:s.verifying,
        done:s.done,paused:s.paused,error:s.error,source_unavailable:s.source_unavailable,
        verified_bytes:s.verified_bytes,known_total_bytes:s.known_total_bytes,unknown_sizes:s.unknown_sizes,
        known_media_objects:s.known_media_objects,known_media_done:s.known_media_done,known_media_files:s.known_media_files})
}
#[tauri::command]
pub fn pause_queue(state: State<'_, Mutex<AppState>>) -> Result<ConfigDto, String> {
    let guard = need_archive(&state)?;
    let archive = guard.archive.as_ref().unwrap();
    if let Some(worker) = &guard.importer {worker.pause();}
    archive.jobs.park_folder().map_err(|e|e.to_string())?;
    Ok(config_of(guard.archive.as_ref()))
}

#[derive(Serialize)]
pub struct ResumeDto {config:ConfigDto,matched:u32,unavailable:u32,pending:u32}
struct ResumeRequest{
    root:PathBuf,
    worker:Arc<crate::importer::ImporterHandle>,
    epoch:u64,
}
fn resume_request(app:&AppHandle)->Result<ResumeRequest,String>{
    use std::sync::atomic::Ordering;
    let state=app.state::<Mutex<AppState>>();
    let guard=need_archive(&state)?;
    let archive=guard.archive.as_ref().unwrap();
    let worker=guard.importer.clone().ok_or("Импорт недоступен")?;
    if worker.stop.load(Ordering::Acquire){return Err("Архив закрыт".into())}
    if worker.resetting.load(Ordering::Acquire)||archive.jobs.cancellation_requested().map_err(|e|e.to_string())?{
        return Err("Очередь завершается; последняя отмена ещё выполняется".into())
    }
    let epoch=worker.queue_epoch.load(Ordering::Acquire);
    Ok(ResumeRequest{root:archive.root.clone(),worker,epoch})
}
fn wait_resume_gate<T>(auto:&crate::apple_auto::AutoState,request:&ResumeRequest,apply:impl FnOnce()->Result<T,String>)->Result<T,String>{
    use std::sync::atomic::Ordering;
    // Request cooperative yield first; this prevents the continuous Wi-Fi
    // session grabbing another file while the manual resume waits.
    let _yield=auto.yield_for_writer(&request.root)?;
    // No AppState or USB registry lock is held while waiting for this gate.
    let _gate=request.worker.gate.lock().map_err(|_|"Очередь недоступна")?;
    if request.worker.stop.load(Ordering::Acquire)||request.worker.resetting.load(Ordering::Acquire)||
        request.worker.queue_epoch.load(Ordering::Acquire)!=request.epoch{return Err("Архив или очередь изменились; продолжение отменено".into())}
    apply()
}
fn finish_resume(app:&AppHandle,request:ResumeRequest)->Result<ResumeDto,String>{
    use std::sync::atomic::Ordering;
    let auto=app.state::<crate::apple_auto::AutoState>();
    wait_resume_gate(&auto,&request,||{
    let state=app.state::<Mutex<AppState>>();
    let guard=need_archive(&state)?;
    let archive=guard.archive.as_ref().unwrap();
    let worker=guard.importer.as_ref().ok_or("Импорт недоступен")?;
    if !Arc::ptr_eq(worker,&request.worker)||worker.stop.load(Ordering::Acquire)||
        worker.queue_epoch.load(Ordering::Acquire)!=request.epoch{return Err("Архив или очередь изменились; продолжение отменено".into())}
    if worker.resetting.load(Ordering::Acquire)||archive.jobs.cancellation_requested().map_err(|e|e.to_string())?{
        return Err("Очередь завершается; последняя отмена ещё выполняется".into())
    }
    let sessions=app.state::<crate::usb_session::UsbSessionState>();
    let c=sessions.with_completed_scan(worker,|device|worker.resume_validated_usb(&archive.jobs,device))?;
    worker.begin_or_extend_batch(c.pending);worker.resume();
    Ok(ResumeDto{config:config_of(guard.archive.as_ref()),matched:c.matched,unavailable:c.unavailable,pending:c.pending})
    })
}
pub(crate) fn resume_queue_blocking(app:&AppHandle)->Result<ResumeDto,String>{
    let request=resume_request(app)?;finish_resume(app,request)
}
#[tauri::command]
pub async fn resume_queue(app:AppHandle)->Result<ResumeDto,String>{
    // Snapshot the exact worker and epoch before spawning; a late action
    // must not resume a newly selected archive.
    let request=resume_request(&app)?;
    tauri::async_runtime::spawn_blocking(move||finish_resume(&app,request)).await.map_err(|_|"Не удалось продолжить очередь".to_owned())?
}
/// Drop unfinished staging leftovers; originals are never touched.
fn ordinary_entry(meta:&std::fs::Metadata)->bool{
    if meta.file_type().is_symlink(){return false}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;if meta.file_attributes()&0x400!=0{return false}}
    true
}
fn known_partial_name(name:&str)->bool{
    let Some(stem)=name.strip_suffix(".part") else{return false};
    if let Some(v)=stem.strip_prefix("staged-"){
        return v.split_once('-').is_some_and(|(pid,n)|!pid.is_empty()&&!n.is_empty()&&pid.bytes().all(|b|b.is_ascii_digit())&&n.bytes().all(|b|b.is_ascii_digit()))
    }
    stem.strip_prefix("usb-").is_some_and(|v|(6..=16).contains(&v.len())&&v.bytes().all(|b|b.is_ascii_alphanumeric()))
}
fn cleanup_partial_root(root:&Path)->Result<u32,String>{
    let staging=ipixly_core::service_paths::staging(root).map_err(|e|e.to_string())?;
    let meta=match std::fs::symlink_metadata(&staging){Ok(m)=>m,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(0),Err(e)=>return Err(e.to_string())};
    if !meta.is_dir()||!ordinary_entry(&meta)||staging.canonicalize().ok().as_ref()!=Some(&staging){return Err("Недопустимая папка временных файлов".into())}
    let _dir=crate::recovery_commands::checked_handle(&staging,true).map_err(|_|"Недоступная папка временных файлов")?;
    let mut removed=0;
    for entry in std::fs::read_dir(&staging).map_err(|e|e.to_string())?{
        let entry=entry.map_err(|e|e.to_string())?;
        if !entry.file_name().to_str().is_some_and(known_partial_name){continue}
        let path=entry.path();
        let Ok(meta)=std::fs::symlink_metadata(&path) else{continue};
        if !meta.is_file()||!ordinary_entry(&meta)||path.parent()!=Some(staging.as_path())||path.canonicalize().ok().as_ref()!=Some(&path){continue}
        // On Windows this also refuses a file held by an active writer.
        let Ok(file)=crate::recovery_commands::checked_handle(&path,false) else{continue};
        drop(file);
        match std::fs::remove_file(&path){Ok(())=>removed+=1,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.to_string())}
    }
    Ok(removed)
}
#[tauri::command]
pub fn cleanup_failed(state:State<'_,Mutex<AppState>>)->Result<u32,String>{
    let guard=need_archive(&state)?;let archive=guard.archive.as_ref().unwrap();
    let _gate=match &guard.importer{Some(w)=>Some(w.gate.try_lock().map_err(|_|"Не очищайте временные файлы во время импорта")?),None=>None};
    cleanup_partial_root(&archive.root)
}
/// Installation-owned service data. No fallback to profile or OS temporary directories.
pub struct InstallationData{pub root:PathBuf,_instance_lock:std::fs::File}
fn ordinary_layout(p:&Path,dir:bool)->Result<bool,String>{
    match std::fs::symlink_metadata(p){
        Ok(m)=>{
            if !ordinary_entry(&m)||(dir&&!m.is_dir())||(!dir&&!m.is_file())||
                p.canonicalize().map_err(|_|"Не удаётся проверить каталог данных iPixly")?!=p{
                return Err("Небезопасный файл или ссылка в каталоге данных iPixly".into())
            }
            Ok(true)
        }
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),
        Err(e)=>Err(e.to_string()),
    }
}
fn mkdir_layout(p:&Path)->Result<(),String>{
    if !ordinary_layout(p,true)?{
        std::fs::create_dir(p).map_err(|_|"Каталог установки iPixly недоступен для записи. Установите программу в папку с разрешённой записью, например F:\\программы\\iPixly (не Program Files).")?;
        if !ordinary_layout(p,true)?{return Err("Каталог установки недоступен".into())}
    }
    Ok(())
}
pub fn initialize_install_data(app:&AppHandle)->Result<(),String>{
    let exe=std::env::current_exe().map_err(|_|"Не удалось определить расположение iPixly")?
        .canonicalize().map_err(|_|"Не удалось проверить расположение iPixly")?;
    let parent=exe.parent().ok_or("Нет каталога установки iPixly")?;
    let root=parent.join("data");
    mkdir_layout(&root)?;
    // Explicit writability proof, not silent fallback. Temporary probe is removed by RAII.
    tempfile::NamedTempFile::new_in(&root).map_err(|_|"Нет доступа на запись в папку установки. Выберите доступную пользователю папку (не Program Files).")?;
    let lock_path=root.join("installation.lock");
    ordinary_layout(&lock_path,false)?;
    let lock=std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path)
        .map_err(|_|"Нет доступа на запись в папку установки")?;
    if !ordinary_layout(&lock_path,false)?{return Err("Каталог установки недоступен".into())}
    lock.try_lock().map_err(|_|"Закройте другую запущенную копию iPixly из этой папки")?;
    if !app.manage(InstallationData{root,_instance_lock:lock}){return Err("Данные установки уже открыты".into())}
    Ok(())
}
pub(crate) fn installation_data(app:&AppHandle)->Result<PathBuf,String>{
    app.try_state::<InstallationData>().map(|d|d.root.clone()).ok_or("Данные iPixly недоступны: выберите доступную для записи папку установки".into())
}
fn normalize_install_archive(app:&AppHandle,root:&Path)->Result<PathBuf,String>{
    let data=installation_data(app)?;
    let previous=app.path().app_local_data_dir().map_err(|_|"Не удалось определить прежний каталог данных")?;
    ipixly_core::metadata::normalize_archive_selection(root,&data,&previous)
}
pub fn open_install_archive(app:&AppHandle,root:PathBuf)->Result<Archive,String>{
    let canonical=normalize_install_archive(app,&root)?;
    open_resolved_install_archive(app,canonical,false)
}
fn open_resolved_install_archive(app:&AppHandle,canonical:PathBuf,browse:bool)->Result<Archive,String>{
    let data=installation_data(app)?;
    let install=data.parent().ok_or("Нет папки установки")?;
    if canonical.starts_with(install)||install.starts_with(&canonical){
        return Err("Выберите отдельную папку оригиналов вне папки установки iPixly".into())
    }
    let old=app.path().app_local_data_dir().map_err(|_|"Не удалось определить прежний каталог данных")?;
    Archive::open_installed(canonical,&data,&old,browse)
}
const CONFIG_MARKER:&str="layout-v1";
const MAX_CONFIG:u64=1024*1024;
fn grants_name(name:&str)->bool{
    name.strip_prefix("import-sources-").and_then(|s|s.strip_suffix(".json"))
        .is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')))
}
fn config_read(p:&Path)->Result<Option<Vec<u8>>,String>{
    use std::io::Read;
    if !ordinary_layout(p,false)?{return Ok(None)}
    let file=crate::recovery_commands::checked_handle(p,false).map_err(|_|"Небезопасный файл настроек")?;
    if file.metadata().map_err(|_|"Настройки недоступны")?.len()>MAX_CONFIG{return Err("Файл настроек слишком большой".into())}
    let mut bytes=Vec::new();
    file.take(MAX_CONFIG+1).read_to_end(&mut bytes).map_err(|_|"Настройки недоступны")?;
    if bytes.len() as u64>MAX_CONFIG{return Err("Файл настроек слишком большой".into())}
    Ok(Some(bytes))
}
fn parse_archive(bytes:&[u8])->Result<Option<String>,String>{
    let json:serde_json::Value=serde_json::from_slice(bytes).map_err(|_|"Повреждены настройки архива; прежние данные оставлены без изменений")?;
    match json.get("archive"){Some(v)=>v.as_str().filter(|s|!s.is_empty()&&Path::new(s).is_absolute())
        .map(|s|Some(s.to_owned())).ok_or("Некорректный путь архива в настройках".into()),None=>Err("Некорректный файл настроек архива".into())}
}
fn validate_grants(bytes:&[u8])->Result<Vec<PathBuf>,String>{
    let grants:Vec<PathBuf>=serde_json::from_slice(bytes).map_err(|_|"Повреждены сохранённые папки импорта")?;
    if grants.iter().any(|p|!p.is_absolute()){return Err("Некорректная сохранённая папка импорта".into())}
    Ok(grants)
}
fn sync_new(path:&Path,bytes:&[u8])->Result<(),String>{
    use std::io::Write;
    let mut f=std::fs::OpenOptions::new().create_new(true).write(true).open(path).map_err(|e|e.to_string())?;
    f.write_all(bytes).and_then(|_|f.sync_all()).map_err(|e|e.to_string())
}
pub struct ConfigLayout{path:PathBuf,stage:Option<tempfile::TempDir>,dest:PathBuf}
impl ConfigLayout{
    pub fn last_archive(&self)->Result<Option<String>,String>{
        config_read(&self.path.join("settings.json"))?.map(|bytes|parse_archive(&bytes)).transpose().map(|v|v.flatten())
    }
    pub(crate) fn manual_archives(&self) -> Vec<RememberedManualArchive> {
        let parsed = config_read(&self.path.join("settings.json")).ok().flatten()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|mut value| value.get_mut("manual_archives").map(serde_json::Value::take))
            .and_then(|value| serde_json::from_value::<Vec<RememberedManualArchive>>(value).ok());
        parsed.filter(|roots| roots.len() <= crate::state::MAX_MANUAL_ARCHIVES).unwrap_or_default()
    }

    pub fn commit(self)->Result<(),String>{
        if let Some(stage)=self.stage{
            // Atomic same-volume directory publish; preserve the old profile on every outcome.
            std::fs::rename(stage.path(),self.dest).map_err(|_|"Не удалось перенести настройки iPixly; прежние файлы сохранены")?;
        }
        Ok(())
    }
}
pub fn prepare_config_layout(app:&AppHandle)->Result<ConfigLayout,String>{
    let data=installation_data(app)?;
    let dest=data.join("config");
    if ordinary_layout(&dest,true)?{
        if !config_read(&dest.join(CONFIG_MARKER))?.as_deref().is_some_and(ipixly_core::service_paths::valid_config_marker){
            return Err("Неопознанный каталог настроек установки. Не перезаписываем существующие данные.".into())
        }
        return Ok(ConfigLayout{path:dest.clone(),stage:None,dest})
    }
    let stage=tempfile::Builder::new().prefix("config-migration-").tempdir_in(&data).map_err(|e|e.to_string())?;
    let path=stage.path().canonicalize().map_err(|e|e.to_string())?;
    let old_base=app.path().app_data_dir().map_err(|_|"Не удалось определить прежний каталог настроек")?;
    match std::fs::symlink_metadata(&old_base){
        Ok(m)=>{
            if !ordinary_entry(&m)||!m.is_dir(){return Err("Небезопасный прежний каталог настроек".into())}
            let old=old_base.canonicalize().map_err(|e|e.to_string())?.join("ifoto");
            if ordinary_layout(&old,true)?{
                for entry in std::fs::read_dir(&old).map_err(|e|e.to_string())?{
                    let e=entry.map_err(|e|e.to_string())?;
                    let name=e.file_name();let Some(name)=name.to_str() else{continue};
                    if name!="settings.json"&&!grants_name(name){continue}
                    let bytes=config_read(&old.join(name))?.ok_or("Настройки изменились во время переноса")?;
                    if name=="settings.json"{parse_archive(&bytes)?;}else{validate_grants(&bytes)?;}
                    sync_new(&path.join(name),&bytes)?;
                }
            }
        },
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
        Err(e)=>return Err(e.to_string()),
    }
    sync_new(&path.join(CONFIG_MARKER),ipixly_core::service_paths::CONFIG_MARKER)?;
    Ok(ConfigLayout{path,stage:Some(stage),dest})
}
fn settings_file(app:&AppHandle)->Result<PathBuf,String>{
    let dir=installation_data(app)?.join("config");
    if !ordinary_layout(&dir,true)?||!config_read(&dir.join(CONFIG_MARKER))?.as_deref().is_some_and(ipixly_core::service_paths::valid_config_marker){
        return Err("Каталог настроек установки не готов".into())
    }
    Ok(dir.join("settings.json"))
}
fn write_config_file(path:&Path,value:&impl serde::Serialize)->Result<(),String>{
    use std::io::Write;
    ordinary_layout(path,false)?;
    let parent=path.parent().ok_or("Настройки недоступны")?;
    let mut tmp=tempfile::Builder::new().prefix("config-write-").tempfile_in(parent).map_err(|e|e.to_string())?;
    serde_json::to_writer(tmp.as_file_mut(),value).map_err(|e|e.to_string())?;
    tmp.flush().and_then(|_|tmp.as_file().sync_all()).map_err(|e|e.to_string())?;
    tmp.persist(path).map_err(|_|"Не удалось атомарно сохранить настройки".to_owned())?;
    Ok(())
}
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct RememberedManualArchive { root: PathBuf, identity: [u8; 32] }

fn save_manual_archives(app: &AppHandle, selected: &Archive, previous: &AppState) -> Result<(), String> {
    let active: Vec<_> = previous.manual_archives().into_iter()
        .filter(|archive| archive.root != selected.root)
        .map(|archive| RememberedManualArchive { root: archive.root, identity: archive.identity })
        .collect();
    write_config_file(&settings_file(app)?, &serde_json::json!({"archive":selected.root, "manual_archives":active}))
}

pub(crate) fn restore_manual_archives(
    app: &AppHandle, records: Vec<RememberedManualArchive>, selected: Option<&Path>,
) -> Vec<crate::state::ManualArchive> {
    use ipixly_core::apple_archive_bindings::ArchiveGuard;
    let Ok(data) = installation_data(app) else { return Vec::new() };
    let mut seen = std::collections::HashSet::new();
    records.into_iter().filter_map(|record| {
        if records_root_unusable(&record.root, &data, selected) || !seen.insert(record.root.clone()) { return None; }
        let guard = ArchiveGuard::open(&record.root).ok()?;
        if guard.root() != record.root || guard.manual_archive_token().ok()? != record.identity { return None; }
        let meta = ipixly_core::metadata::existing_install_metadata(guard.root(), &data).ok()?;
        let jobs = ipixly_core::jobs::JobManager::open_existing(&meta.join("queue.db"), true).ok()?;
        if jobs.folder_pending().ok()? == 0 && !jobs.cancellation_requested().ok()? { return None; }
        let archive = open_resolved_install_archive(app, record.root, false).ok()?;
        let worker = spawn_archive_worker(app, &archive, true).ok()?;
        Some(crate::state::ManualArchive { identity: record.identity, root: archive.root.clone(), meta: archive.meta.clone(), worker })
    }).take(crate::state::MAX_MANUAL_ARCHIVES - 1).collect()
}

fn records_root_unusable(root: &Path, install_data: &Path, selected: Option<&Path>) -> bool {
    !root.is_absolute() || root.starts_with(install_data) || Some(root) == selected
}
fn grants_file(app:&AppHandle,root:&Path)->Result<PathBuf,String>{
    let parent=settings_file(app)?.parent().ok_or("settings parent")?.to_owned();
    let hash:String=Sha256::digest(root.to_string_lossy().as_bytes()).iter().map(|b|format!("{b:02x}")).collect();
    Ok(parent.join(format!("import-sources-{hash}.json")))
}
pub fn load_source_grants(app:&AppHandle,root:&Path)->Vec<PathBuf>{
    let Ok(data)=installation_data(app) else{return vec![]};
    grants_file(app,root).ok().and_then(|p|config_read(&p).ok().flatten()).and_then(|b|validate_grants(&b).ok()).unwrap_or_default()
        .into_iter().filter(|p|p.is_absolute()&&!p.starts_with(root)&&!root.starts_with(p)&&!p.starts_with(&data)&&!data.starts_with(p)).collect()
}
fn save_source_grant(app:&AppHandle,root:&Path,source:&Path)->Result<(),String>{
    let data=installation_data(app)?;
    if source.starts_with(&data)||data.starts_with(source){return Err("Папка источника не должна включать служебные данные iPixly".into())}
    let path=grants_file(app,root)?;
    let mut grants=config_read(&path)?.map(|b|validate_grants(&b)).transpose()?.unwrap_or_default();
    if !grants.contains(&source.to_owned()){grants.push(source.to_owned());}
    write_config_file(&path,&grants)
}

#[cfg(test)]
mod scope_tests {

    #[test]
    fn installation_config_loader_only_named_valid_json(){
        let valid=format!("import-sources-{}.json","a".repeat(64));
        assert!(super::grants_name(&valid));assert!(!super::grants_name("settings.json.bak"));
        assert!(!super::grants_name("import-sources-ab.json"));assert!(!super::grants_name("unrelated.json"));
        assert!(super::parse_archive(br#"{"archive":"C:\\archive"}"#).is_ok());
        assert!(super::parse_archive(br#"{"archive":"relative"}"#).is_err());
        assert!(super::validate_grants(br#"["relative"]"#).is_err());
        let d=tempfile::tempdir().unwrap();let p=d.path().canonicalize().unwrap().join("settings.json");
        super::write_config_file(&p,&serde_json::json!({"archive":"C:\\archive"})).unwrap();
        super::write_config_file(&p,&serde_json::json!({"archive":"F:\\other"})).unwrap();
        let result=super::config_read(&p).unwrap().unwrap();
        assert_eq!(super::parse_archive(&result).unwrap().as_deref(),Some("F:\\other"));
    }

    #[test]
    fn cleanup_removes_only_known_partial_files_and_absent_staging_is_ok(){
        let d=tempfile::tempdir().unwrap();let root=d.path().canonicalize().unwrap();
        assert_eq!(cleanup_partial_root(&root).unwrap(),0);
        let stage=root.join(".ifoto-staging");std::fs::create_dir(&stage).unwrap();
        for name in ["staged-123-456.part","usb-Ab12Cd.part","unknown.part","staged-user.part","usb-original.jpg"]{std::fs::write(stage.join(name),b"test").unwrap();}
        std::fs::create_dir(stage.join("staged-1-2.part")).unwrap();
        std::fs::write(root.join("original.jpg"),b"original").unwrap();
        assert_eq!(cleanup_partial_root(&root).unwrap(),2);
        assert!(stage.join("unknown.part").exists());assert!(stage.join("staged-user.part").exists());assert!(stage.join("usb-original.jpg").exists());assert!(stage.join("staged-1-2.part").is_dir());
        assert_eq!(std::fs::read(root.join("original.jpg")).unwrap(),b"original");
    }

    use super::*;

    #[test]
    fn asset_scope_never_allows_originals_or_metadata() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".ifoto")).unwrap();
        std::fs::create_dir(root.path().join(".ifoto-staging")).unwrap();
        let photo = root.path().join("photo.jpg");
        let metadata = root.path().join(".ifoto/catalog.db");
        let staged = root.path().join(".ifoto-staging/part.jpg");
        let outside = other.path().join("outside.jpg");
        for path in [&photo, &metadata, &staged, &outside] { std::fs::write(path, b"synthetic").unwrap(); }
        let app = tauri::test::mock_app();
        assert!(!app.asset_protocol_scope().is_allowed(&photo));
        assert!(!app.asset_protocol_scope().is_allowed(&outside));
        for path in [&photo,&outside,&metadata,&staged]{assert!(!app.asset_protocol_scope().is_allowed(path))}
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["app"]["security"]["assetProtocol"]["scope"], serde_json::json!([]));
    }
}

#[cfg(test)]
mod cooperative_resume_tests{
    use super::*;
    use std::sync::atomic::Ordering;
    use std::time::{Duration,Instant};
    fn setup()->(tempfile::TempDir,Arc<crate::importer::ImporterHandle>,ipixly_core::jobs::JobManager){
        let d=tempfile::tempdir().unwrap();let meta=d.path().join(".ifoto");
        let jobs=ipixly_core::jobs::JobManager::open(&meta.join("queue.db")).unwrap();
        let worker=crate::importer::spawn_parked_importer_at(|_|{},d.path().to_path_buf(),meta,vec![]).unwrap();
        worker.pause();
        (d,worker,jobs)
    }
    fn wait_for_yield(auto:&crate::apple_auto::AutoState, root:&Path){
        let deadline=Instant::now()+Duration::from_secs(2);
        while !auto.writer_waiting(root){
            assert!(Instant::now()<deadline,"resume never requested cooperative yield");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn one_resume_waits_for_current_wifi_file_then_releases_manual_pause(){
        let (d,worker,jobs)=setup();
        let gate=worker.gate.lock().unwrap();
        let wifi=jobs.claim_independent_wifi("synthetic","/DCIM/100APPLE/A.JPG","imported/a.jpg",5).unwrap().unwrap();
        jobs.park_folder().unwrap();assert!(worker.paused.load(Ordering::Acquire));
        let auto=crate::apple_auto::AutoState::default();
        let auto_copy=auto.clone();let w=worker.clone();let meta=d.path().join(".ifoto/queue.db");
        let request=ResumeRequest{root:d.path().to_owned(),worker:w.clone(),epoch:w.queue_epoch.load(Ordering::Acquire)};
        let (tx,rx)=std::sync::mpsc::channel();
        let thread=std::thread::spawn(move||{
            let r=wait_resume_gate(&auto_copy,&request,||{
                let j=ipixly_core::jobs::JobManager::open(&meta).map_err(|e|e.to_string())?;
                let checked=w.resume_validated_usb(&j,None)?;
                assert_eq!(checked.matched,0);
                w.begin_or_extend_batch(checked.pending);w.resume();Ok(())
            });let _=tx.send(r);
        });
        wait_for_yield(&auto,d.path());
        assert!(rx.try_recv().is_err());assert!(worker.paused.load(Ordering::Acquire));
        jobs.done_apple(wifi.id,"apple_wifi",5,&"a".repeat(64),123,None).unwrap();drop(gate);
        assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap().is_ok());
        thread.join().unwrap();assert!(!worker.paused.load(Ordering::Acquire));assert!(!auto.writer_waiting(d.path()));
        assert_eq!(jobs.state_of(wifi.id).unwrap(),"done");
        worker.stop.store(true,Ordering::Release);worker.wake();
    }
    #[test]
    fn cancellation_during_wait_wins_and_never_applies_resume(){
        let (_d,worker,jobs)=setup();let gate=worker.gate.lock().unwrap();
        let auto=crate::apple_auto::AutoState::default();let auto_copy=auto.clone();
        let request=ResumeRequest{root:_d.path().to_owned(),worker:worker.clone(),epoch:worker.queue_epoch.load(Ordering::Acquire)};
        let (tx,rx)=std::sync::mpsc::channel();
        let thread=std::thread::spawn(move||{
            let r=wait_resume_gate(&auto_copy,&request,||->Result<(),String>{panic!("stale resume must not apply")});
            let _=tx.send(r);
        });
        wait_for_yield(&auto,_d.path());
        worker.resetting.store(true,Ordering::Release);worker.queue_epoch.fetch_add(1,Ordering::AcqRel);
        jobs.request_cancel().unwrap();drop(gate);
        assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap().is_err());thread.join().unwrap();
        assert!(jobs.cancellation_requested().unwrap());assert!(worker.paused.load(Ordering::Acquire));assert!(!auto.writer_waiting(_d.path()));
        jobs.settle_cancel().unwrap();worker.stop.store(true,Ordering::Release);worker.wake();
    }
}
