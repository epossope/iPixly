use crate::{importer::ImporterHandle, state::AppState, usb::{self,GalleryMeta,UsbFile}};
use serde::Serialize;
use std::{collections::{HashMap,HashSet},sync::{Arc,Mutex,Weak,atomic::{AtomicBool,AtomicU64,Ordering}}};
use tauri::{AppHandle,Manager,State};

const MAX_ITEMS:usize=100_000;
static NEXT_TOKEN:AtomicU64=AtomicU64::new(1);

#[derive(Default)]
struct UsbTransport {
    gate: Arc<Mutex<()>>,
    pairing: Arc<AtomicBool>,
}

#[derive(Clone, Default)]
pub struct UsbSessionState(Arc<Mutex<Registry>>, Arc<Mutex<HashMap<String, Weak<UsbTransport>>>>);
impl UsbSessionState {
    fn transport(&self, device: &str) -> Result<Arc<UsbTransport>, String> {
        let mut transports = self.1.lock().map_err(|_| "USB connection unavailable")?;
        transports.retain(|_, lane| lane.strong_count() != 0);
        if let Some(lane) = transports.get(device).and_then(Weak::upgrade) { return Ok(lane); }
        let lane = Arc::new(UsbTransport::default());
        transports.insert(device.to_owned(), Arc::downgrade(&lane));
        Ok(lane)
    }

    pub(crate) fn with_device_io<T>(&self, device: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let lane = self.transport(device)?;
        let _io = lane.gate.lock().map_err(|_| "USB connection unavailable")?;
        f()
    }

    /// Exact current scan identity, in addition to the importer's device/path
    /// allowlist. Stale pages cannot read a replacement scan of the same phone.
    pub(crate) fn thumbnail_grant(&self,worker:&Arc<ImporterHandle>,token:&str,device:&str,paths:&[String])->Result<(Vec<UsbFile>,Arc<AtomicBool>),String>{
        let r=self.0.lock().map_err(|_|"USB session unavailable")?;
        let s=r.scans.get(token).filter(|s|matches(s,token)&&s.device==device&&Arc::ptr_eq(&s.worker,worker)).ok_or("USB gallery replaced")?;
        if paths.is_empty()||paths.len()>8||paths.iter().any(|p|!s.paths.contains(p)){return Err("File not in current USB scan".into())}
        Ok((worker.usb_preview_files(device,paths)?,s.cancel.clone()))
    }
    pub(crate) fn thumbnail_grant_current(&self,worker:&Arc<ImporterHandle>,token:&str,device:&str,cancel:&Arc<AtomicBool>)->bool{
        self.0.lock().ok().and_then(|r|r.scans.get(token).map(|s|matches(s,token)&&s.device==device&&Arc::ptr_eq(&s.worker,worker)&&Arc::ptr_eq(&s.cancel,cancel))).unwrap_or(false)
    }
    pub(crate) fn enqueue_scope_current(&self, worker: &Arc<ImporterHandle>, token: &str, device: &str) -> bool {
        self.0.lock().is_ok_and(|registry| registry.scans.get(token).is_some_and(|scan| {
            matches(scan, token) && scan.device == device && Arc::ptr_eq(&scan.worker, worker)
        }))
    }
    /// USB identity is available as soon as the user selects the device.
    /// The caller validates the cable and Apple trust independently of AFC.
    pub(crate) fn wifi_setup_selection(&self, worker: &Arc<ImporterHandle>) -> Option<WifiSelection> {
        let registry = self.0.lock().ok()?;
        let scan = registry.for_worker(worker).filter(|scan| matches(scan, &scan.token))?;
        Some(WifiSelection {
            token: scan.token.clone(),
            device: scan.device.clone(),
            replaced: scan.wifi_replaced.clone(),
        })
    }

    pub(crate) fn prioritize_wifi_setup(&self, device: &str) -> Result<WifiSetupPriority, String> {
        let lane = self.transport(device)?;
        lane.pairing.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Подключение уже настраивается".to_string())?;
        Ok(WifiSetupPriority(lane))
    }

    // Other features that require a complete USB inventory keep that check.
    pub(crate) fn wifi_selection(&self,worker:&Arc<ImporterHandle>)->Result<WifiSelection,String>{
        let r=self.0.lock().map_err(|_|"USB session unavailable")?;
        let s=r.for_worker(worker).filter(|s|s.phase=="done"&&matches(s,&s.token)).ok_or("Сначала выберите iPhone и дождитесь полного списка USB")?;
        if r.preview.as_ref().is_some_and(|p|p.scan_token==s.token&&(p.pending||p.fallback_busy||p.file.is_some())){return Err("Закройте просмотр USB перед проверкой Wi-Fi".into())}
        Ok(WifiSelection{token:s.token.clone(),device:s.device.clone(),replaced:s.wifi_replaced.clone()})
    }
    /// Cable loss cancels scan but not this exact selected generation; replacement does.
    pub(crate) fn wifi_selection_current(&self,worker:&Arc<ImporterHandle>,selection:&WifiSelection)->bool{
        self.0.lock().ok().and_then(|r|r.scans.get(&selection.token).map(|s|Arc::ptr_eq(&s.worker,worker)&&s.token==selection.token&&s.device==selection.device&&Arc::ptr_eq(&s.wifi_replaced,&selection.replaced)&&!selection.replaced.load(Ordering::Acquire)&&!worker.stop.load(Ordering::Acquire))).unwrap_or(false)
    }
    pub(crate) fn with_completed_scan<T>(&self,worker:&Arc<ImporterHandle>,f:impl FnOnce(Option<&str>)->Result<T,String>)->Result<T,String>{
        let r=self.0.lock().map_err(|_|"Список USB недоступен")?;
        let device=r.for_worker(worker).filter(|s|s.phase=="done"&&matches(s,&s.token)).map(|s|s.device.as_str());
        f(device)
    }
}
pub(crate) struct WifiSetupPriority(Arc<UsbTransport>);
impl WifiSetupPriority {
    pub(crate) fn lock(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        use std::{sync::TryLockError, time::{Duration, Instant}};
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match self.0.gate.try_lock() {
                Ok(lease) => return Ok(lease),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => return Err("Завершите просмотр USB и повторите подключение".into()),
            }
        }
    }
}
impl Drop for WifiSetupPriority {
    fn drop(&mut self) {
        self.0.pairing.store(false, Ordering::Release);
    }
}

#[cfg(windows)]
pub(crate) struct NativeUsbGrant {
    pub(crate) owner: Arc<tempfile::NamedTempFile>,
    pub(crate) source_path: String,
    pub(crate) size: u64,
    pub(crate) revoked: crate::native_player::Revocation,
}
#[cfg(windows)]
impl UsbSessionState {
    /// Resolve only the still-current, fully copied original. Never accept a UI filesystem path.
    pub(crate) fn native_video_grant(&self, request: &str) -> Result<NativeUsbGrant,String> {
        if !valid_request(request) { return Err("Invalid preview request".into()) }
        let r = self.0.lock().map_err(|_|"USB session unavailable")?;
        let p = r.preview.as_ref().filter(|p|p.request==request&&!p.pending&&!p.cancel.load(Ordering::Acquire)).ok_or("USB preview cancelled")?;
        let s = r.scans.get(&p.scan_token).filter(|s|matches(s,&s.token)).ok_or("USB scan cancelled")?;
        let f = s.files.iter().find(|f|f.path==p.source_path&&f.size==p.source_size&&f.modified==p.source_modified&&is_movie(f)).ok_or("Video no longer in gallery")?;
        let owner = p.file.clone().ok_or("USB video original unavailable")?;
        if p.allowed_path.is_none() || f.size==0 || owner.as_file().metadata().map_err(|_|"USB preview unavailable")?.len()!=f.size {
            return Err("USB preview changed".into())
        }
        Ok(NativeUsbGrant {
            owner, source_path:f.path.clone(), size:f.size,
            revoked: crate::native_player::Revocation::new(vec![p.cancel.clone(),s.cancel.clone(),s.worker.stop.clone()]),
        })
    }
}
#[derive(Clone)]
pub(crate) struct WifiSelection{pub(crate) token:String,pub(crate) device:String,pub(crate) replaced:Arc<AtomicBool>}
#[derive(Default)]
struct Registry {scans:HashMap<String,Scan>,preview:Option<Preview>}
impl Registry {
    fn for_worker(&self, worker: &Arc<ImporterHandle>) -> Option<&Scan> {
        self.scans.values().find(|scan| Arc::ptr_eq(&scan.worker, worker))
    }
    fn active_preview_scan(&self, request: &str) -> bool {
        self.preview.as_ref().filter(|p| p.request==request)
            .and_then(|p| self.scans.get(&p.scan_token))
            .is_some_and(|s| matches(s,&s.token))
    }
}
struct Scan {
    token:String,device:String,worker:Arc<ImporterHandle>,cancel:Arc<AtomicBool>,wifi_replaced:Arc<AtomicBool>,
    phase:&'static str,metadata_available:Option<bool>,error:Option<String>,
    files:Vec<UsbFile>,media:HashMap<String,GalleryMeta>,paths:HashSet<String>,
    db_counts:Option<ipixly_core::apple_metadata::PhotoCounts>,collection_capabilities:Option<CollectionCapabilities>,scanned_candidates:usize,excluded_or_unknown:usize,observed_primary_rows:HashSet<i64>,
}
struct Preview {request:String,scan_token:String,cancel:Arc<AtomicBool>,file:Option<Arc<tempfile::NamedTempFile>>,allowed_path:Option<std::path::PathBuf>,pending:bool,
    source_path:String,source_size:u64,source_modified:i64,fallback:Option<tempfile::NamedTempFile>,allowed_fallback:Option<std::path::PathBuf>,fallback_busy:bool}
#[derive(Serialize)]
pub struct ScanStarted {token:String}
#[derive(Serialize)]
pub struct ScanPage {
    phase:&'static str,metadata_available:Option<bool>,files:Vec<UsbFile>,
    media:HashMap<String,GalleryMeta>,next_offset:usize,loaded:usize,error:Option<String>,counts:ScanCounts,collection_capabilities:Option<CollectionCapabilities>,
}
#[derive(Clone,Copy,Serialize)]
struct CollectionCapabilities {user_albums:bool,persons:bool,coordinates:bool,memories:bool,media_subtypes:bool,album_order:bool}
impl CollectionCapabilities{
    fn from_index(i:&ipixly_core::apple_metadata::PhotoIndex)->Self{
        let c=i.collection_capabilities();let m=i.media_subtype_capabilities();Self{user_albums:i.has_user_album_metadata(),persons:c.persons,coordinates:c.coordinates,memories:c.memories,media_subtypes:m.kind_subtype||m.front_camera||m.portrait_depth||m.raw,album_order:false}
    }
}
#[derive(Serialize)]
pub struct PreviewDto {
    kind:&'static str,path:Option<String>,data:Option<String>,quality:&'static str,
    message:Option<String>,companion:Option<String>,
}

#[derive(Serialize,Debug,PartialEq,Eq)]
pub struct ScanCounts{
    dcim_db_rows:Option<usize>,excluded_db_rows:Option<usize>,visible_db_rows:Option<usize>,visible_live_rows:Option<usize>,
    non_dcim_db_rows:Option<usize>,non_dcim_visible_rows:Option<usize>,
    loaded_resources:usize,loaded_photos:usize,loaded_videos:usize,loaded_live_candidates:usize,loaded_items:usize,
    loaded_primary_db_rows:Option<usize>,visible_db_missing:Option<usize>,visible_db_not_listed:Option<usize>,visible_db_listed_not_importable:Option<usize>,scanned_candidates:usize,excluded_or_unknown:usize,
}
fn is_movie(f:&UsbFile)->bool{crate::state::is_video(std::path::Path::new(&f.name))}
fn reciprocal_candidate(media:&HashMap<String,GalleryMeta>,paths:&HashSet<String>,still:&str)->Option<String>{
    let m=media.get(still)?;
    if !m.primary||!m.live_photo||crate::state::is_video(std::path::Path::new(still)){return None}
    let motion=m.companion.as_ref()?;
    if !paths.contains(motion)||!motion.to_ascii_lowercase().ends_with(".mov"){return None}
    let mate=media.get(motion)?;
    if mate.primary||!mate.live_photo||mate.companion.as_deref()!=Some(still){return None}
    Some(motion.clone())
}
fn counts_for(files:&[UsbFile],media:&HashMap<String,GalleryMeta>,paths:&HashSet<String>,db:Option<ipixly_core::apple_metadata::PhotoCounts>,done:bool,scanned_candidates:usize,excluded_or_unknown:usize,observed_primary_rows:usize)->ScanCounts{
    let videos=files.iter().filter(|f|is_movie(f)).count();
    let primary=media.values().filter(|m|m.primary).map(|m|m.db_row_id).collect::<HashSet<_>>().len();
    let pairs=media.keys().filter(|p|reciprocal_candidate(media,paths,p).is_some()).count();
    let observed=db.map(|d|observed_primary_rows.max(primary).min(d.visible_db_rows));
    ScanCounts{dcim_db_rows:db.map(|d|d.dcim_db_rows),excluded_db_rows:db.map(|d|d.excluded_db_rows),
        visible_db_rows:db.map(|d|d.visible_db_rows),visible_live_rows:db.map(|d|d.visible_live_rows),
        non_dcim_db_rows:db.map(|d|d.non_dcim_db_rows),non_dcim_visible_rows:db.map(|d|d.non_dcim_visible_rows),
        loaded_resources:files.len(),loaded_photos:files.len()-videos,loaded_videos:videos,loaded_live_candidates:pairs,
        loaded_items:if db.is_some(){primary}else{files.len()},loaded_primary_db_rows:db.map(|_|primary),
        visible_db_missing:if done{db.map(|d|d.visible_db_rows.saturating_sub(primary))}else{None},visible_db_not_listed:if done{db.zip(observed).map(|(d,n)|d.visible_db_rows.saturating_sub(n))}else{None},visible_db_listed_not_importable:if done{observed.map(|n|n.saturating_sub(primary))}else{None},scanned_candidates,excluded_or_unknown}
}fn get_worker(state:&State<'_,Mutex<AppState>>)->Result<Arc<ImporterHandle>,String>{
    let guard=state.lock().map_err(|_|"App state unavailable")?;
    guard.importer.clone().ok_or_else(||"Open archive first".into())
}
fn revoke<R:tauri::Runtime>(app:&AppHandle<R>,preview:&mut Option<Preview>){
    if let Some(p)=preview.take(){
        p.cancel.store(true,Ordering::Release);
        if let Some(path)=p.allowed_path{let _=app.asset_protocol_scope().forbid_file(path);}
        if let Some(path)=p.allowed_fallback{let _=app.asset_protocol_scope().forbid_file(path);}drop(p.fallback);drop(p.file);
    }
}
fn matches(scan:&Scan,token:&str)->bool{scan.token==token&&!scan.cancel.load(Ordering::Acquire)&&!scan.worker.stop.load(Ordering::Acquire)}
fn finish(reg:&Arc<Mutex<Registry>>,token:&str,phase:&'static str,error:Option<String>){
    if let Ok(mut r)=reg.lock(){if let Some(s)=r.scans.get_mut(token).filter(|s|matches(s,token)){s.phase=phase;s.error=error;}}
}
async fn cancelled(flag:&AtomicBool){
    while !flag.load(Ordering::Acquire){tokio::time::sleep(std::time::Duration::from_millis(150)).await;}
}

fn scan_io<T, F: std::future::Future<Output = Result<T, String>>>(
    rt: &tokio::runtime::Runtime, gate: &Mutex<()>, stop: &AtomicBool,
    pairing: &AtomicBool, device: &str, mut operation: impl FnMut() -> F,
) -> Result<Option<T>, String> {
    while !stop.load(Ordering::Acquire) {
        if pairing.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        let _io = gate.lock().map_err(|_| "USB connection unavailable")?;
        if pairing.load(Ordering::Acquire) { continue; }
        let _device = match crate::wifi_apple_probe::lan::DeviceLease::take(device) {
            Ok(lease) => lease,
            Err(_) => {
                drop(_io);
                std::thread::sleep(std::time::Duration::from_millis(100));
                continue;
            }
        };
        let result = rt.block_on(async {
            tokio::select! {
                biased;
                _ = cancelled(stop) => None,
                _ = cancelled(pairing) => None,
                value = operation() => Some(value),
            }
        });
        if let Some(value) = result { return value.map(Some); }
        // Dropping an interrupted read disposes of its AFC and scratch. Wait
        // for explicit pairing to finish, then retry from the same cursor.
    }
    Ok(None)
}

fn scan_loop(reg:Arc<Mutex<Registry>>,token:String,device:String,worker:Arc<ImporterHandle>,cancel:Arc<AtomicBool>,raw:bool,lane:Arc<UsbTransport>,meta:std::path::PathBuf)->Result<(),String>{
    let rt=usb::runtime()?;
    let acquired=if raw{None}else{
        let Some(index) = scan_io(&rt, &lane.gate, &cancel, &lane.pairing, &device, || async {
            let afc = usb::connect(&device).await?;
            Ok(crate::apple_photo_acquisition::read_apple_photo_index(afc).await.ok())
        })? else { return Ok(()) };
        index
    };
    {
        let mut r=reg.lock().map_err(|_|"Scan unavailable")?;
        let Some(s)=r.scans.get_mut(&token).filter(|s|matches(s,&token)) else{return Ok(())};
        s.metadata_available=Some(acquired.is_some());s.db_counts=acquired.as_ref().map(|i|i.counts());s.collection_capabilities=acquired.as_ref().map(|i|CollectionCapabilities::from_index(i));
        if acquired.is_none()&&!raw{s.phase="needs_raw";return Ok(())}
        s.phase="scanning";
    }
    if let (Some(index),Ok(_gate))=(acquired.as_ref(),worker.gate.try_lock()){
        if !cancel.load(Ordering::Acquire)&&!worker.stop.load(Ordering::Acquire){
            if let (Some(keys),Some(crops),Ok(catalog))=(index.person_key_observations(),index.face_crop_observations(),ipixly_core::catalog::Catalog::open(&meta.join("catalog.db"))){
                let _=catalog.reconcile_apple_person_representatives(&device,&keys,&crops);
            }
        }
    }
    let mut cursor=None;
    loop{
        if cancel.load(Ordering::Acquire)||worker.stop.load(Ordering::Acquire){return Ok(())}
        // Give visible thumbnails and an explicit viewer priority at each batch boundary.
        while reg.lock().map_err(|_|"Scan unavailable")?.preview.as_ref().is_some_and(|p|p.scan_token==token&&p.pending){
            if cancel.load(Ordering::Acquire)||worker.stop.load(Ordering::Acquire){return Ok(())}
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let Some(batch) = scan_io(&rt, &lane.gate, &cancel, &lane.pairing, &device, ||
            usb::gallery(&device, cursor.clone(), acquired.as_ref(), raw))? else { return Ok(()) };
        cursor=batch.next;
        let mut r=reg.lock().map_err(|_|"Scan unavailable")?;
        let Some(s)=r.scans.get_mut(&token).filter(|s|matches(s,&token)) else{return Ok(())};
        s.scanned_candidates+=batch.scanned_candidates;s.excluded_or_unknown+=batch.excluded_or_unknown;s.observed_primary_rows.extend(batch.observed_primary_rows);
        let unique:Vec<_>=batch.files.into_iter().filter(|f|!s.paths.contains(&f.path)).collect();
        if s.files.len().saturating_add(unique.len())>MAX_ITEMS{
            s.phase="error";s.error=Some("Gallery limit (100000 files) reached. Imported and displayed files remain safe.".into());return Ok(())
        }
        worker.remember_usb_gallery(device.clone(),&unique,true)?;
        for file in unique{
            if let Some(m)=batch.media.get(&file.path){s.media.insert(file.path.clone(),m.clone());}
            s.paths.insert(file.path.clone());s.files.push(file);
        }
        if cursor.is_none(){s.phase="done";return Ok(())}
        drop(r);std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

#[tauri::command]
pub fn usb_scan_start(app:AppHandle,state:State<'_,Mutex<AppState>>,sessions:State<'_,UsbSessionState>,archive:String,device:String,raw:bool)->Result<ScanStarted,String>{
    let worker=get_worker(&state)?;
    let meta={let g=state.lock().map_err(|_|"Archive unavailable")?;
        if !g.importer.as_ref().is_some_and(|w|Arc::ptr_eq(w,&worker)){return Err("Archive changed".into())}
        g.archive.as_ref().filter(|selected| selected.root==std::path::Path::new(&archive)).ok_or("Archive changed")?.meta.clone()
    };
    let token=NEXT_TOKEN.fetch_add(1,Ordering::Relaxed).to_string();
    let cancel=Arc::new(AtomicBool::new(false));
    {
        let mut r=sessions.0.lock().map_err(|_|"USB session unavailable")?;
        r.scans.retain(|_, scan| !scan.worker.stop.load(Ordering::Acquire));
        if let Some(prior) = r.for_worker(&worker).map(|scan| scan.token.clone()) {
            if let Some(old) = r.scans.remove(&prior) {
                old.wifi_replaced.store(true,Ordering::Release);
                old.cancel.store(true,Ordering::Release);
                let _ = old.worker.remember_usb_gallery(old.device,&[],false);
            }
            if r.preview.as_ref().is_some_and(|p| p.scan_token==prior) { revoke(&app,&mut r.preview); }
        }
        worker.remember_usb_gallery(device.clone(),&[],false)?;
        r.scans.insert(token.clone(),Scan{token:token.clone(),device:device.clone(),worker:worker.clone(),cancel:cancel.clone(),wifi_replaced:Arc::new(AtomicBool::new(false)),phase:if raw{"scanning"}else{"metadata"},metadata_available:None,error:None,files:Vec::new(),media:HashMap::new(),paths:HashSet::new(),db_counts:None,collection_capabilities:None,scanned_candidates:0,excluded_or_unknown:0,observed_primary_rows:HashSet::new()});
    }
    let reg=sessions.0.clone();let id=token.clone();let lane=sessions.transport(&device)?;
    if std::thread::Builder::new().name("ipixly-usb-scan".into()).spawn(move||{
        if let Err(e)=scan_loop(reg.clone(),id.clone(),device,worker,cancel,raw,lane,meta){finish(&reg,&id,"error",Some(e))}
    }).is_err(){finish(&sessions.0,&token,"error",Some("Could not start USB scan".into()))}
    Ok(ScanStarted{token})
}
fn page_end(loaded:usize,offset:usize,limit:usize)->Result<usize,String>{
    if limit==0||limit>500||offset>loaded{return Err("Invalid gallery page".into())}
    Ok(offset.saturating_add(limit).min(loaded))
}#[tauri::command]
pub fn usb_scan_poll(sessions:State<'_,UsbSessionState>,token:String,offset:usize,limit:usize)->Result<ScanPage,String>{
    if limit==0||limit>500{return Err("Invalid gallery page size".into())}
    let r=sessions.0.lock().map_err(|_|"USB session unavailable")?;
    let s=r.scans.get(&token).ok_or("USB session replaced")?;
    let end=page_end(s.files.len(),offset,limit)?;
    let files=s.files[offset..end].to_vec();
    let media=files.iter().filter_map(|f|s.media.get(&f.path).map(|m|(f.path.clone(),m.clone()))).collect();
    Ok(ScanPage{phase:if s.worker.stop.load(Ordering::Acquire){"cancelled"}else{s.phase},metadata_available:s.metadata_available,files,media,next_offset:end,loaded:s.files.len(),error:s.error.clone(),collection_capabilities:s.collection_capabilities,counts:counts_for(&s.files,&s.media,&s.paths,s.db_counts,s.phase=="done",s.scanned_candidates,s.excluded_or_unknown,s.observed_primary_rows.len())})
}
#[tauri::command]
pub fn usb_scan_cancel(app:AppHandle,sessions:State<'_,UsbSessionState>,token:String)->Result<(),String>{
    let mut r=sessions.0.lock().map_err(|_|"USB session unavailable")?;
    if let Some(s)=r.scans.get_mut(&token){
        s.cancel.store(true,Ordering::Release);s.phase="cancelled";
        let _=s.worker.remember_usb_gallery(s.device.clone(),&[],false);
        if r.preview.as_ref().is_some_and(|p| p.scan_token==token) { revoke(&app,&mut r.preview); }
    }
    Ok(())
}
fn cached_preview(p:&Preview,f:&UsbFile)->Option<Arc<tempfile::NamedTempFile>>{
    if p.pending||p.cancel.load(Ordering::Acquire)||p.source_path!=f.path||p.source_size!=f.size||p.source_modified!=f.modified{return None}
    p.file.clone()
}fn preview_limit_reason(f:&UsbFile)->Option<&'static str>{
    match usb::preview_format(f){
        None=>Some("Формат оригинала не поддерживается локальным просмотром."),
        Some((_,_,max)) if f.size>max=>Some("Файл превышает лимит временного USB-просмотра. Импортируйте оригинал в медиатеку."),
        _=>None
    }
}fn valid_request(s:&str)->bool{!s.is_empty()&&s.len()<=80&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}
#[tauri::command]
pub async fn usb_preview_open(app:AppHandle,state:State<'_,Mutex<AppState>>,sessions:State<'_,UsbSessionState>,token:String,device:String,path:String,request:String)->Result<PreviewDto,String>{
    if !valid_request(&request){return Err("Invalid viewer request".into())}
    let worker=get_worker(&state)?;
    let reg=sessions.0.clone(); let lane=sessions.transport(&device)?;
    let cancel=Arc::new(AtomicBool::new(false));
    let (file,companion)={
        let mut r=reg.lock().map_err(|_|"USB session unavailable")?;
        let s=r.scans.get(&token).filter(|s|matches(s,&token)&&s.device==device&&Arc::ptr_eq(&s.worker,&worker)).ok_or("USB gallery is stale")?;
        let file=s.files.iter().find(|f|f.path==path).cloned().ok_or("Item is not in the current gallery")?;
        let _=worker.usb_preview_files(&device,&[path.clone()])?;
        let companion=reciprocal_candidate(&s.media,&s.paths,&path);
        revoke(&app,&mut r.preview);
        r.preview=Some(Preview{request:request.clone(),scan_token:token.clone(),cancel:cancel.clone(),file:None,allowed_path:None,pending:true,source_path:file.path.clone(),source_size:file.size,source_modified:file.modified,fallback:None,allowed_fallback:None,fallback_busy:false});
        (file,companion)
    };
    let final_reg=reg.clone();let final_cancel=cancel.clone();let final_request=request.clone();
    let result=tauri::async_runtime::spawn_blocking(move||{
        let _gate=lane.gate.lock().map_err(|_|"Viewer unavailable")?;if cancel.load(Ordering::Acquire){return Err("Viewer request cancelled".into())}
        let rt=usb::runtime()?;
        let format=usb::preview_format(&file);let unavailable_reason=preview_limit_reason(&file);
        // A small iOS JPEG thumbnail is also provided as a codec fallback.
        let thumb=if cancel.load(Ordering::Acquire)||format.is_some_and(|(kind,_,_)|kind=="video"){None}else{rt.block_on(usb::thumbnails(&device,&[file.clone()])).ok().and_then(|v|v.into_iter().next().flatten())};
        let original=if format.is_some_and(|(_,_,max)|file.size<=max)&&!cancel.load(Ordering::Acquire){
            rt.block_on(usb::preview_original(&device,&file,&cancel)).ok()
        }else{None};
        let mut r=reg.lock().map_err(|_|"USB session unavailable")?;
        if !r.scans.get(&token).is_some_and(|s|matches(s,&token))||!r.preview.as_ref().is_some_and(|p|p.request==request&&Arc::ptr_eq(&p.cancel,&cancel)&&!p.cancel.load(Ordering::Acquire)){return Err("Viewer request cancelled".into())}
        r.preview.as_mut().unwrap().pending=false;
        // Let the USB scan continue while Windows decodes a local HEIF still.
        // Do not hold the gallery registry or AFC gate for a native codec call.
        drop(r);
        drop(_gate);
        let thumb=if !cancel.load(Ordering::Acquire)&&format.is_some_and(|(_,ext,_)|matches!(ext,".heic"|".avif")) {
            original.as_ref().and_then(|f|crate::archive_preview::usb_native_preview(f.path())).or(thumb).or_else(||original.as_ref().and_then(|f|crate::archive_preview::usb_bundled_preview(&app,f,&file.path,cancel.clone())))
        } else {thumb};
        let mut r=reg.lock().map_err(|_|"USB session unavailable")?;
        if !r.scans.get(&token).is_some_and(|s|matches(s,&token))||!r.preview.as_ref().is_some_and(|p|p.request==request&&Arc::ptr_eq(&p.cancel,&cancel)&&!p.cancel.load(Ordering::Acquire)){return Err("Viewer request cancelled".into())}
        if let Some(f)=original{
            let p=f.path().canonicalize().map_err(|_|"Preview unavailable")?;
            let path=p.to_str().ok_or("Preview path unavailable")?.to_string();
            app.asset_protocol_scope().allow_file(&p).map_err(|_|"Preview access unavailable")?;
            let active=r.preview.as_mut().unwrap();active.file=Some(Arc::new(f));active.allowed_path=Some(p);
            return Ok(PreviewDto{kind:format.unwrap().0,path:Some(path),data:thumb,quality:"original",message:None,companion})
        }
        Ok(PreviewDto{kind:if thumb.is_some(){"image"}else{"unavailable"},path:None,quality:if thumb.is_some(){"thumbnail"}else{"unavailable"},data:thumb,message:Some(unavailable_reason.unwrap_or("Не удалось прочитать оригинал по USB. Проверьте подключение iPhone.").into()),companion})
    }).await.map_err(|_|"Viewer task unavailable".to_string()).and_then(|v|v);
    if result.is_err(){if let Ok(mut r)=final_reg.lock(){if let Some(p)=r.preview.as_mut().filter(|p|p.request==final_request&&Arc::ptr_eq(&p.cancel,&final_cancel)){p.pending=false;}}}
    result
}
/// Explicit Live play request: metadata candidate alone is insufficient. Both
/// resources must be currently allowlisted and have the same embedded UUID.
/// No still or motion bytes are opened until the user requests Live playback.
#[tauri::command]
pub async fn usb_live_preview_open(app:AppHandle,state:State<'_,Mutex<AppState>>,sessions:State<'_,UsbSessionState>,token:String,device:String,still_path:String,request:String)->Result<PreviewDto,String>{
    if !valid_request(&request){return Err("Недопустимый запрос просмотра".into())}
    let worker=get_worker(&state)?;let reg=sessions.0.clone();let lane=sessions.transport(&device)?;let cancel=Arc::new(AtomicBool::new(false));
    let (still,motion,cached_still)={
        let mut r=reg.lock().map_err(|_|"USB просмотр недоступен")?;
        let s=r.scans.get(&token).filter(|s|matches(s,&token)&&s.device==device&&Arc::ptr_eq(&s.worker,&worker)).ok_or("Обновите медиатеку iPhone")?;
        let motion_path=reciprocal_candidate(&s.media,&s.paths,&still_path).ok_or("Видео Live Photo не найдено или связь неоднозначна")?;
        let mut files=worker.usb_preview_files(&device,&[still_path.clone(),motion_path])?;
        let motion=files.pop().ok_or("Видео Live Photo недоступно")?;
        let still=files.pop().ok_or("Снимок Live Photo недоступен")?;
        let cached_still=r.preview.as_ref().filter(|p|p.scan_token==token).and_then(|p|cached_preview(p,&still));
        revoke(&app,&mut r.preview);r.preview=Some(Preview{request:request.clone(),scan_token:token.clone(),cancel:cancel.clone(),file:None,allowed_path:None,pending:true,source_path:motion.path.clone(),source_size:motion.size,source_modified:motion.modified,fallback:None,allowed_fallback:None,fallback_busy:false});
        (still,motion,cached_still)
    };
    let final_reg=reg.clone();let final_request=request.clone();let final_cancel=cancel.clone();
    let result=tauri::async_runtime::spawn_blocking(move||{
        let _io=lane.gate.lock().map_err(|_|"USB просмотр недоступен")?;
        if cancel.load(Ordering::Acquire){return Err("Просмотр отменён".into())}
        let rt=usb::runtime()?;
        if let Some(reason)=preview_limit_reason(&motion){return Err(format!("Live Photo: {reason}"))}
        let image=if let Some(cached)=cached_still{cached}else{
            if let Some(reason)=preview_limit_reason(&still){return Err(format!("Live Photo: {reason}"))}
            Arc::new(rt.block_on(usb::preview_original(&device,&still,&cancel)).map_err(|_|"Не удалось прочитать оригинал снимка для проверки Live Photo")?)
        };
        let movie=rt.block_on(usb::preview_original(&device,&motion,&cancel)).map_err(|_|"Не удалось прочитать видео Live Photo; проверьте подключение и размер")?;
        if cancel.load(Ordering::Acquire){return Err("Просмотр отменён".into())}
        use crate::live_identity::PairVerification;
        match crate::live_identity::verify_pair_detail(image.path(),movie.path()){
            PairVerification::Match=>{},
            PairVerification::MissingStill=>return Err("В снимке не найден поддерживаемый идентификатор Apple. Связь Live Photo не подтверждена.".into()),
            PairVerification::MissingMotion=>return Err("В видео не найден идентификатор Apple Live Photo.".into()),
            PairVerification::Mismatch=>return Err("Идентификаторы снимка и видео не совпадают. Live Photo не воспроизводится.".into()),
        }        drop(image);drop(_io);
        {
            let mut r=reg.lock().map_err(|_|"USB просмотр недоступен")?;
            if !r.scans.get(&token).is_some_and(|s|matches(s,&token))||!r.preview.as_ref().is_some_and(|p|p.request==request&&Arc::ptr_eq(&p.cancel,&cancel)&&!p.cancel.load(Ordering::Acquire)){return Err("Просмотр отменён".into())}
            r.preview.as_mut().unwrap().pending=false;
        }
        let f=movie;
        let mut r=reg.lock().map_err(|_|"USB просмотр недоступен")?;
        if !r.scans.get(&token).is_some_and(|s|matches(s,&token))||!r.preview.as_ref().is_some_and(|p|p.request==request&&Arc::ptr_eq(&p.cancel,&cancel)&&!p.cancel.load(Ordering::Acquire)){return Err("Просмотр отменён".into())}
        let p=f.path().canonicalize().map_err(|_|"Видео недоступно")?;
        let path=p.to_str().ok_or("Видео недоступно")?.to_string();
        app.asset_protocol_scope().allow_file(&p).map_err(|_|"Видео недоступно")?;
        let active=r.preview.as_mut().unwrap();active.file=Some(Arc::new(f));active.allowed_path=Some(p);
        Ok(PreviewDto{kind:"video",path:Some(path),data:None,quality:"original",
            message:Some("Live Photo: идентификаторы оригиналов Apple совпадают".into()),companion:None})
    }).await.map_err(|_|"Просмотр недоступен".to_string()).and_then(|v|v);
    if result.is_err(){if let Ok(mut r)=final_reg.lock(){if let Some(p)=r.preview.as_mut().filter(|p|p.request==final_request&&Arc::ptr_eq(&p.cancel,&final_cancel)){p.pending=false;}}}
    result
}
/// Decoder fallback for the *same* current viewer request. Retains and reuses
/// the already verified local USB original; never reconnects or re-downloads.
#[tauri::command]
pub async fn usb_preview_compatible(app:AppHandle,sessions:State<'_,UsbSessionState>,request:String,force_transcode:Option<bool>)->Result<PreviewDto,String>{
    if !valid_request(&request){return Err("Недопустимый запрос просмотра".into())}
    let reg=sessions.0.clone();
    let (source,cancel)={
        let mut r=reg.lock().map_err(|_|"USB просмотр недоступен")?;
        if !r.active_preview_scan(&request){return Err("Медиатека iPhone изменилась".into())}
        let p=r.preview.as_mut().filter(|p|p.request==request&&!p.pending&&!p.fallback_busy&&!p.cancel.load(Ordering::Acquire)).ok_or("Просмотр уже закрыт или готовится")?;
        let source=p.file.clone().ok_or("Оригинал USB недоступен")?;
        if !crate::state::is_video(source.path()){return Err("Не видеозапись".into())}
        p.fallback_busy=true;(source,p.cancel.clone())
    };
    let final_reg=reg.clone();let final_request=request.clone();let final_cancel=cancel.clone();
    let result=tauri::async_runtime::spawn_blocking(move||{
        let converted=crate::video_preview::compatible_video_mode(source.path(),&cancel,force_transcode.unwrap_or(true));
        let reason=if converted.is_none(){Some(crate::video_preview::fallback_reason(source.path(),&cancel))}else{None};
        let mut r=reg.lock().map_err(|_|"USB просмотр недоступен")?;
        if !r.active_preview_scan(&request){return Err("Просмотр отменён".into())}
        let active=r.preview.as_mut().filter(|p|p.request==request&&Arc::ptr_eq(&p.cancel,&cancel)&&!p.cancel.load(Ordering::Acquire)).ok_or("Просмотр отменён")?;
        active.fallback_busy=false;
        if let Some(file)=converted{
            let path=file.path().canonicalize().map_err(|_|"Видео недоступно")?;
            let text=path.to_str().ok_or("Видео недоступно")?.to_string();
            app.asset_protocol_scope().allow_file(&path).map_err(|_|"Видео недоступно")?;
            if let Some(old)=active.allowed_fallback.take(){let _=app.asset_protocol_scope().forbid_file(old);}
            active.fallback=Some(file);active.allowed_fallback=Some(path);
            return Ok(PreviewDto{kind:"video",path:Some(text),data:None,quality:"compatible",message:Some("Совместимая локальная копия; оригинал сохранён.".into()),companion:None})
        }
        Ok(PreviewDto{kind:"unavailable",path:None,data:None,quality:"unavailable",message:reason,companion:None})
    }).await.map_err(|_|"Просмотр недоступен".to_string()).and_then(|v|v);
    if result.is_err(){if let Ok(mut r)=final_reg.lock(){if let Some(p)=r.preview.as_mut().filter(|p|p.request==final_request&&Arc::ptr_eq(&p.cancel,&final_cancel)){p.fallback_busy=false;}}}
    result
}
#[tauri::command]
pub fn usb_preview_close(app:AppHandle,sessions:State<'_,UsbSessionState>,request:String)->Result<(),String>{
    let mut r=sessions.0.lock().map_err(|_|"USB session unavailable")?;
    if r.preview.as_ref().is_some_and(|p|p.request==request){revoke(&app,&mut r.preview);}
    Ok(())
}
#[cfg(test)]
mod tests{
    #[test]
    fn selecting_another_archive_retains_the_previous_scan_and_writer() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let a = crate::state::Archive::open(first.path().to_owned()).unwrap();
        let b = crate::state::Archive::open(second.path().to_owned()).unwrap();
        let wa = crate::importer::spawn_parked_importer_at(|_|{},a.root.clone(),a.meta.clone(),vec![]).unwrap();
        let wb = crate::importer::spawn_parked_importer_at(|_|{},b.root.clone(),b.meta.clone(),vec![]).unwrap();
        let paths=[a.root.clone(),b.root.clone()];
        let meta=[a.meta.clone(),b.meta.clone()];
        wa.pause();
        a.jobs.enqueue_usb("fixture-a", "IMG_A.JPG", "imported/a.jpg", 12).unwrap();
        let mut state = AppState::default();
        state.select_manual_archive(a, wa.clone());
        state.select_manual_archive(b, wb.clone());
        assert_eq!(state.background.len(), 1);
        assert!(Arc::ptr_eq(&state.archive_worker(&paths[0], &meta[0]).unwrap(), &wa));
        assert!(Arc::ptr_eq(&state.archive_worker(&paths[1], &meta[1]).unwrap(), &wb));
        assert_eq!(state.background[0].jobs(true).unwrap().folder_pending().unwrap(), 1);
        assert!(!wa.stop.load(Ordering::Acquire));
        assert!(!wb.stop.load(Ordering::Acquire));
        let sessions = UsbSessionState::default();
        {
            let mut registry = sessions.0.lock().unwrap();
            for (i, worker) in [wa.clone(), wb.clone()].into_iter().enumerate() {
                let token = format!("fixture-{i}");
                registry.scans.insert(token.clone(), Scan {
                    token, device: format!("synthetic-{i}"), worker,
                    cancel: Arc::new(AtomicBool::new(false)), wifi_replaced: Arc::new(AtomicBool::new(false)),
                    phase: "done", metadata_available: Some(true), error: None, files: Vec::new(),
                    media: HashMap::new(), paths: HashSet::new(), db_counts: None, collection_capabilities: None,
                    scanned_candidates: 0, excluded_or_unknown: 0, observed_primary_rows: HashSet::new(),
                });
            }
        }
        assert!(sessions.enqueue_scope_current(&wa, "fixture-0", "synthetic-0"));
        assert!(!sessions.enqueue_scope_current(&wb, "fixture-0", "synthetic-0"));
        assert!(!sessions.enqueue_scope_current(&wa, "fixture-0", "synthetic-1"));
        assert_eq!(sessions.wifi_setup_selection(&wa).unwrap().device, "synthetic-0");
        assert_eq!(sessions.wifi_setup_selection(&wb).unwrap().device, "synthetic-1");
        let lane_a = sessions.transport("synthetic-0").unwrap();
        let lane_b = sessions.transport("synthetic-1").unwrap();
        let priority = sessions.prioritize_wifi_setup("synthetic-0").unwrap();
        assert!(lane_a.pairing.load(Ordering::Acquire));
        assert!(!lane_b.pairing.load(Ordering::Acquire));
        drop(priority);
        for worker in [wa,wb] {
            let gate=worker.gate.lock().unwrap();
            worker.retire_locked(&gate);
        }
    }

    #[test]
    fn wifi_setup_pauses_an_inflight_gallery_read_and_resumes_it() {
        use std::time::Duration;
        let session = UsbSessionState::default();
        let shared = session.clone();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let rt = usb::runtime().unwrap();
            let stop = AtomicBool::new(false);
            let mut attempts = 0;
            let lane = shared.transport("synthetic-pairing").unwrap();
            let result = scan_io(&rt, &lane.gate, &stop, &lane.pairing, "synthetic-pairing", || {
                attempts += 1;
                let attempt = attempts;
                let started_tx = started_tx.clone();
                async move {
                    if attempt == 1 {
                        started_tx.send(()).unwrap();
                        std::future::pending::<()>().await;
                    }
                    Ok(attempt)
                }
            });
            finished_tx.send(result).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let priority = session.prioritize_wifi_setup("synthetic-pairing").unwrap();
        let io = priority.lock().unwrap();
        assert!(finished_rx.try_recv().is_err());
        drop(io);
        drop(priority);
        assert_eq!(finished_rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap(), Some(2));
        worker.join().unwrap();
    }
    use super::*;
    #[test]
    fn usb_thumbnail_grant_requires_current_token_device_and_exact_file(){
        let root=tempfile::tempdir().unwrap();
        let worker=crate::importer::spawn_parked_importer_at(|_|{},root.path().to_path_buf(),root.path().join(".ifoto"),vec![]).unwrap();
        let file=UsbFile{path:"/DCIM/100APPLE/A.JPG".into(),name:"A.JPG".into(),size:1,modified:1,rel:"imported/A.JPG".into(),iso:"x".into(),verified_metadata:None};
        let device="aabb".to_string();
        worker.remember_usb_gallery(device.clone(),&[file.clone()],false).unwrap();
        let state=UsbSessionState::default();
        let cancel=Arc::new(AtomicBool::new(false));
        state.0.lock().unwrap().scans.insert("original".into(),Scan{token:"original".into(),device:device.clone(),worker:worker.clone(),cancel:cancel.clone(),wifi_replaced:Arc::new(AtomicBool::new(false)),phase:"done",metadata_available:Some(true),error:None,files:vec![file.clone()],media:HashMap::new(),paths:HashSet::from([file.path.clone()]),db_counts:None,collection_capabilities:None,scanned_candidates:1,excluded_or_unknown:0,observed_primary_rows:HashSet::new()});
        let wanted=[file.path.clone()];
        let (files,grant)=state.thumbnail_grant(&worker,"original",&device,&wanted).unwrap();
        assert_eq!(files[0].path,file.path);
        assert!(state.thumbnail_grant_current(&worker,"original",&device,&grant));
        assert!(state.thumbnail_grant(&worker,"old",&device,&wanted).is_err());
        assert!(state.thumbnail_grant(&worker,"original","ccdd",&wanted).is_err());
        assert!(state.thumbnail_grant(&worker,"original",&device,&["/PhotoData/secret.JPG".into()]).is_err());
        assert!(state.thumbnail_grant(&worker,"original",&device,&[]).is_err());
        cancel.store(true,Ordering::Release);
        assert!(!state.thumbnail_grant_current(&worker,"original",&device,&grant));
        assert!(state.thumbnail_grant(&worker,"original",&device,&wanted).is_err());
        let mut r=state.0.lock().unwrap();let mut scan=r.scans.remove("original").unwrap();scan.cancel=Arc::new(AtomicBool::new(false));scan.token="replacement".into();r.scans.insert("replacement".into(),scan);drop(r);
        assert!(!state.thumbnail_grant_current(&worker,"original",&device,&grant));
        assert!(state.thumbnail_grant(&worker,"replacement",&device,&wanted).is_ok());
        let gate=worker.gate.lock().unwrap();worker.retire_locked(&gate);
        assert!(state.thumbnail_grant(&worker,"replacement",&device,&wanted).is_err());
    }
    #[test]
    fn count_resources_and_apple_rows_separately(){
        let f=|path:&str|UsbFile{path:path.into(),name:path.rsplit('/').next().unwrap().into(),size:1,modified:1,rel:"x".into(),iso:"x".into(),verified_metadata:None};
        let files=vec![f("/DCIM/100APPLE/A.HEIC"),f("/DCIM/100APPLE/A.MOV"),f("/DCIM/100APPLE/B.JPG")];
        let paths=files.iter().map(|f|f.path.clone()).collect();
        let mk=|primary,db_row_id,live,companion:Option<&str>|GalleryMeta{primary,db_row_id,favorite:None,live_photo:live,companion:companion.map(str::to_owned),captured:None,timezone:None,local_iso:None};
        let media=HashMap::from([(files[0].path.clone(),mk(true,1,true,Some(&files[1].path))),(files[1].path.clone(),mk(false,1,true,Some(&files[0].path))),(files[2].path.clone(),mk(true,2,false,None))]);
        let db=Some(ipixly_core::apple_metadata::PhotoCounts{dcim_db_rows:5,excluded_db_rows:2,visible_db_rows:3,visible_live_rows:1,non_dcim_db_rows:4,non_dcim_visible_rows:3});
        let c=counts_for(&files,&media,&paths,db,true,6,3,3);
        assert_eq!((c.loaded_resources,c.loaded_items,c.loaded_live_candidates,c.visible_db_missing),(3,2,1,Some(1)));
        assert_eq!((c.loaded_photos,c.loaded_videos),(2,1));
        assert_eq!((c.visible_db_not_listed,c.visible_db_listed_not_importable),(Some(0),Some(1)));
        let c=counts_for(&files,&media,&paths,db,true,6,3,2);assert_eq!((c.visible_db_not_listed,c.visible_db_listed_not_importable),(Some(1),Some(0)));
        assert_eq!(counts_for(&files,&media,&paths,db,false,6,3,3).visible_db_missing,None);
        assert!(reciprocal_candidate(&media,&paths,&files[1].path).is_none());
    }    #[test]
    fn polling_drains_ten_thousand_without_manual_scan(){
        let mut offset=0;
        for loaded in (500..=10_000).step_by(500){while offset<loaded{offset=page_end(loaded,offset,500).unwrap();}}
        assert_eq!(offset,10_000);assert_eq!(page_end(10_000,offset,500).unwrap(),offset);
        assert!(page_end(10,11,500).is_err());assert!(page_end(10,0,501).is_err());
    }
    #[test]
    fn viewer_temp_scope_revoked_and_file_removed_on_close(){
        let app=tauri::test::mock_app();
        let file=tempfile::Builder::new().suffix(".jpg").tempfile().unwrap();
        let fallback=tempfile::Builder::new().suffix(".mp4").tempfile().unwrap();
        let path=file.path().canonicalize().unwrap();let other=fallback.path().canonicalize().unwrap();
        let cancel=Arc::new(AtomicBool::new(false));
        let mut active=Some(Preview{request:"test".into(),scan_token:"test-scan".into(),cancel:cancel.clone(),file:Some(Arc::new(file)),allowed_path:Some(path.clone()),pending:false,source_path:"/DCIM/100APPLE/test.jpg".into(),source_size:1,source_modified:2,fallback:Some(fallback),allowed_fallback:Some(other.clone()),fallback_busy:false});
        let mut f=UsbFile{path:"/DCIM/100APPLE/test.jpg".into(),name:"test.jpg".into(),size:1,modified:2,rel:"x".into(),iso:"x".into(),verified_metadata:None};
        let held=cached_preview(active.as_ref().unwrap(),&f).unwrap();f.modified=3;assert!(cached_preview(active.as_ref().unwrap(),&f).is_none());f.modified=2;f.path="/DCIM/100APPLE/other.jpg".into();assert!(cached_preview(active.as_ref().unwrap(),&f).is_none());
        assert!(!app.asset_protocol_scope().is_allowed(&path));app.asset_protocol_scope().allow_file(&path).unwrap();app.asset_protocol_scope().allow_file(&other).unwrap();
        revoke(app.handle(),&mut active);
        assert!(cancel.load(Ordering::Acquire));assert!(active.is_none());assert!(path.exists());assert!(!other.exists());assert!(!app.asset_protocol_scope().is_allowed(&path));assert!(!app.asset_protocol_scope().is_allowed(&other));
        drop(held);assert!(!path.exists());
    }    #[test]fn viewer_request_ids_are_bounded(){assert!(valid_request("123-a_B"));assert!(!valid_request("../x"));assert!(!valid_request(&"x".repeat(81)));}
}
