//! P1 ImportManager (ТЗ §5.1, §9): a persistent queue fed by `enqueue_folder`
//! and drained by a dedicated worker thread. The UI only enqueues and listens
//! for progress events, so it stays responsive; nothing is invented here —
//! every file goes through the real Store/Catalog/JobManager.

use std::path::{Path, PathBuf};
use std::collections::HashMap;
use crate::usb::{self,UsbFile,UsbScan};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use walkdir::WalkDir;

use ipixly_core::catalog::{Catalog, ImportMetadata, DateSource};
use ipixly_core::jobs::{JobManager, UsbQueueEntry, UsbQueueCommit, USB_QUEUE_MAX, CheckedResume};
use ipixly_core::store::{Store, StoreError};

use crate::state::{date_of, is_media, is_video, sha256_file};

/// The transport label for folder imports (ТЗ adapters: manual import channel).
const TRANSPORT: &str = "folder";
const DEVICE_ID: &str = "local-folder";

/// Live progress of the batch the worker is on, also sent to the UI.
#[derive(Default)]
pub struct BatchStats {
    total: AtomicU32,
    done: AtomicU32,
    imported: AtomicU32,
    duplicates: AtomicU32,
    failed: AtomicU32,
    errors: Mutex<Vec<String>>,
}

/// What the UI receives on `import:progress`.
#[derive(Serialize, Clone)]
pub struct ProgressDto {
    pub total: u32,
    pub done: u32,
    pub imported: u32,
    pub duplicates: u32,
    pub failed: u32,
    pub paused: bool,
    pub running: bool,
    pub errors: Vec<String>,
}

impl BatchStats {
    fn snapshot(&self, paused: bool, running: bool) -> ProgressDto {
        ProgressDto {
            total: self.total.load(Ordering::Relaxed),
            done: self.done.load(Ordering::Relaxed),
            imported: self.imported.load(Ordering::Relaxed),
            duplicates: self.duplicates.load(Ordering::Relaxed),
            failed: self.failed.load(Ordering::Relaxed),
            paused,
            running,
            errors: self.errors.lock().map(|e| e.clone()).unwrap_or_default(),
        }
    }
}

/// Shared handle between the UI thread and the worker.
pub struct ImporterHandle {
    pub paused: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub resetting: AtomicBool,
    pub queue_epoch: AtomicU64,
    wake: Arc<(Mutex<bool>, Condvar)>,
    pub batch: Arc<BatchStats>,
    pub gate: Mutex<()>,
    approved: Mutex<Vec<PathBuf>>,
    usb_scanned:Mutex<Option<(String,Vec<UsbFile>)>>,
    pub usb_metadata:Mutex<Option<(String,Option<Arc<ipixly_core::apple_metadata::PhotoIndex>>)>>,
    usb_grants:Mutex<HashMap<(String,String),UsbFile>>,
    archive_lock: Mutex<Option<std::fs::File>>,
}

impl ImporterHandle {
    /// Lend the actual OS-locked archive writer file for a short trusted
    /// native publication/checkpoint operation only. USB and Wi-Fi use this
    /// same gate. Never relinquish the OS lock or hold it across provider
    /// authentication, HTTPS, or media streaming. Caller still validates the
    /// selected physical archive and the borrowed file's exact identity.
    #[cfg(feature="experimental-cloud-sync-app")]
    pub(crate) fn with_held_archive_lease<T>(&self, action:impl FnOnce(&std::sync::MutexGuard<'_,()>,&std::fs::File)->T)->Option<T>{
        let _gate=self.gate.try_lock().ok()?;
        if self.stop.load(Ordering::Acquire)||self.resetting.load(Ordering::Acquire){return None}
        let held=self.archive_lock.lock().ok()?;
        let file=held.as_ref()?;
        Some(action(&_gate,file))
    }
    /// Retire an archive under its exclusive writer gate. Stale read-only
    /// preview handles may retain this Arc; they must not retain the OS lease.
    pub fn retire_locked(&self, _gate:&std::sync::MutexGuard<'_,()>){
        self.stop.store(true,Ordering::Release);
        self.queue_epoch.fetch_add(1,Ordering::AcqRel);
        self.wake();
        self.archive_lock.lock().unwrap_or_else(|e|e.into_inner()).take();
    }
    /// Start a new batch accounting from the current queue length.
    pub fn approve(&self, source: PathBuf) -> Result<(), String> {
        let mut sources = self
            .approved
            .lock()
            .map_err(|_| "source permissions unavailable")?;
        if !sources.contains(&source) {
            sources.push(source);
        }
        Ok(())
    }

    /// The scan is only a list permit; explicit selection grants exactly the
    /// listed files in this archive and this process, never paths from SQLite.
    pub fn remember_usb_scan(&self, device:String, scan:&UsbScan)->Result<(),String>{
        if self.stop.load(Ordering::Acquire){return Err("Архив закрыт".into())}
        *self.usb_scanned.lock().map_err(|_|"Список USB недоступен")?=Some((device,scan.files.clone()));
        Ok(())
    }
    pub fn remember_usb_gallery(&self,device:String,files:&[UsbFile],append:bool)->Result<(),String>{
        if self.stop.load(Ordering::Acquire){return Err("Archive closed".into())}
        let mut scan=self.usb_scanned.lock().map_err(|_|"USB scan unavailable")?;
        if !append{*scan=Some((device,files.to_vec()));return Ok(())}
        let (id,previous)=scan.as_mut().ok_or("USB scan required")?;
        if *id!=device{return Err("Wrong USB device".into())}
        if previous.len().saturating_add(files.len())>100_000{return Err("Gallery limit reached; import selected batches".into())}
        let existing:std::collections::HashSet<_>=previous.iter().map(|f|f.path.clone()).collect();
        previous.extend(files.iter().filter(|f|!existing.contains(&f.path)).cloned());
        Ok(())
    }
    pub fn usb_preview_files(&self,device:&str,paths:&[String])->Result<Vec<UsbFile>,String>{
        if self.stop.load(Ordering::Acquire)||paths.is_empty()||paths.len()>8{return Err("Preview unavailable".into())}
        let scan=self.usb_scanned.lock().map_err(|_|"USB scan unavailable")?;
        let (id,files)=scan.as_ref().ok_or("USB scan required")?;
        if id!=device{return Err("Wrong USB device".into())}
        paths.iter().map(|p|files.iter().find(|f|&f.path==p).cloned().ok_or_else(||"File not in current USB scan".into())).collect()
    }
    pub fn enqueue_usb(&self, jobs:&JobManager, device:&str, paths:&[String])->Result<u32,String>{
        self.enqueue_usb_progress(jobs,device,paths,|_|{}).map(|c|c.accepted)
    }

    pub fn enqueue_usb_progress(
        &self, jobs:&JobManager, device:&str, paths:&[String], prepared:impl FnMut(u32),
    )->Result<UsbQueueCommit,String>{
        if self.stop.load(Ordering::Acquire){return Err("Архив закрыт".into())}
        let scan=self.usb_scanned.lock().map_err(|_|"Список USB недоступен")?;
        let (id,files)=scan.as_ref().ok_or("Сначала сканируйте медиатеку USB")?;
        if id!=device||paths.is_empty()||paths.len()>USB_QUEUE_MAX{return Err("Неверный выбор USB".into())}
        let selected:std::collections::HashSet<_>=paths.iter().collect();
        if selected.len()!=paths.len(){return Err("Дубли в выборе USB".into())}
        let entries:Vec<_>=files.iter().filter(|f|selected.contains(&f.path)).collect();
        if entries.len()!=paths.len(){return Err("Выбран файл вне последнего списка USB".into())}
        let mut grants=self.usb_grants.lock().map_err(|_|"Разрешения USB недоступны")?;
        // Re-selection must not falsely hit the grant ceiling simply because
        // most of its path keys are already present in the same session.
        let new_grants=entries.iter().filter(|f|!grants.contains_key(&(device.to_string(),f.path.clone()))).count();
        if grants.len().saturating_add(new_grants)>USB_QUEUE_MAX{return Err("Слишком много разрешений USB в этой сессии".into())}
        let rows:Vec<_>=entries.iter().map(|f|UsbQueueEntry{file:&f.path,rel:&f.rel,size:f.size}).collect();
        // No grant mutations before durable SQLite commit. Caller holds the
        // importer gate, so no worker can see enqueued jobs without grants.
        let commit=jobs.enqueue_usb_batch(device,&rows,prepared).map_err(|e|e.to_string())?;
        for f in entries{grants.insert((device.to_string(),f.path.clone()),f.clone());}
        Ok(commit)
    }
    /// Caller owns writer gate and completed scan registry guard. Match
    /// only old unfinished rows against exact current allowlist fields.
    /// This is renewed user consent for the current file, not proof of
    /// historical byte identity: the old queue lacks mtime/hash for pending.
    pub fn resume_validated_usb(&self,jobs:&JobManager,completed_device:Option<&str>)->Result<CheckedResume,String>{
        let candidates=jobs.usb_resume_candidates().map_err(|e|e.to_string())?;
        if !candidates.is_empty()&&completed_device.is_none(){
            return Err("Сначала дождитесь полного сканирования подключённого iPhone, затем нажмите «Продолжить очередь». Неподтверждённые файлы пока не копируются.".into())
        }
        let scan=self.usb_scanned.lock().map_err(|_|"Список USB недоступен")?;
        let mut by_path:HashMap<&str,Option<&UsbFile>>=HashMap::new();
        if let Some(device)=completed_device{
            let (current,files)=scan.as_ref().filter(|(d,_)|d==device).ok_or("Список USB изменился; повторите сканирование")?;
            debug_assert_eq!(current,device);
            for f in files{
                by_path.entry(&f.path).and_modify(|v|*v=None).or_insert(Some(f));
            }
        }
        let mut grants=self.usb_grants.lock().map_err(|_|"Разрешения USB недоступны")?;
        let mut matching=Vec::new();let mut ids=std::collections::HashSet::new();
        for j in &candidates {
            if completed_device!=Some(j.source_device_id.as_str())||j.resource_kind!="original"{continue}
            if let Some(Some(f))=by_path.get(j.asset_uuid.as_str()){
                if j.rel_path==f.rel&&j.expected_size==Some(f.size)&&f.size>0{
                    ids.insert(j.id);
                    matching.push((j.source_device_id.clone(),(*f).clone()));
                }
            }
        }
        // Account for removing every eligible outdated grant before adding
        // the fresh exact matches, but mutate neither map nor jobs on failure.
        let removed:std::collections::HashSet<_>=candidates.iter().map(|j|(j.source_device_id.clone(),j.asset_uuid.clone())).filter(|k|grants.contains_key(k)).collect();
        if grants.len().saturating_sub(removed.len()).saturating_add(matching.len())>USB_QUEUE_MAX{
            return Err("Слишком много разрешений USB в этой сессии".into())
        }
        let commit=jobs.resume_checked(&ids).map_err(|e|e.to_string())?;
        for j in &candidates{grants.remove(&(j.source_device_id.clone(),j.asset_uuid.clone()));}
        for (device,f) in matching{grants.insert((device,f.path.clone()),f);}
        Ok(commit)
    }
    pub fn begin_batch(&self, queued: u32) {
        let b = &self.batch;
        b.total.store(queued, Ordering::Relaxed);
        b.done.store(0, Ordering::Relaxed);
        b.imported.store(0, Ordering::Relaxed);
        b.duplicates.store(0, Ordering::Relaxed);
        b.failed.store(0, Ordering::Relaxed);
        if let Ok(mut e) = b.errors.lock() {
            e.clear();
        }
    }

    /// A new selection while another batch is draining extends its total
    /// instead of resetting the reported imported/error counters.
    /// Caller holds the shared importer gate, so done+pending is coherent.
    pub fn begin_or_extend_batch(&self,pending:u32) {
        let b=&self.batch;
        let done=b.done.load(Ordering::Relaxed);
        if done<b.total.load(Ordering::Relaxed){
            b.total.store(done.saturating_add(pending),Ordering::Relaxed);
        }else{self.begin_batch(pending)}
    }
    pub fn progress(&self) -> ProgressDto {
        let running = !self.stop.load(Ordering::Acquire)
            && self.batch.done.load(Ordering::Relaxed) < self.batch.total.load(Ordering::Relaxed);
        self.batch
            .snapshot(self.paused.load(Ordering::Relaxed), running)
    }

    pub fn wake(&self) {
        if let Ok(mut w) = self.wake.0.lock() {
            *w = true;
        }
        self.wake.1.notify_all();
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Relaxed);
    }

    pub fn clear_queue_after_reset(&self){
        self.usb_grants.lock().unwrap_or_else(|e|e.into_inner()).clear();
        self.begin_batch(0);
        self.paused.store(false,Ordering::Release);
    }
    pub fn resume(&self) {
        self.paused.store(false, Ordering::Relaxed);
        self.wake();
    }

    fn wait(&self, timeout: Duration) {
        let lock = self.wake.0.lock();
        match lock {
            Ok(mut guard) => {
                if *guard {
                    *guard = false;
                    return;
                }
                let _ = self.wake.1.wait_timeout(guard, timeout);
            }
            Err(_) => std::thread::sleep(timeout),
        }
    }
}

/// Walk `source`, enqueue one persistent job per media file (no hashing here —
/// the worker does the IO). Returns how many jobs are now queued.
pub fn enqueue_folder(jobs: &JobManager, source: &Path) -> Result<u32, String> {
    let canonical = source
        .canonicalize()
        .map_err(|e| format!("не найти папку: {e}"))?;
    let mut queued = 0;
    for entry in WalkDir::new(&canonical)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if !entry.file_type().is_file() || !is_media(path) {
            continue;
        }
        let actual = path.canonicalize().map_err(|e| e.to_string())?;
        if actual != path || !actual.starts_with(&canonical) {
            continue;
        }
        let mtime = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .unwrap_or_else(|_| SystemTime::now());
        let (ym, _) = date_of(mtime);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let rel = format!("imported/{ym}/{name}");
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        // The source path is the asset identity for the queue: re-importing
        // the same folder updates the same jobs instead of duplicating them.
        let uuid = path.to_string_lossy().into_owned();
        jobs.enqueue_folder(&canonical.to_string_lossy(), &uuid, &rel, size)
            .map_err(|e| e.to_string())?;
        queued += 1;
    }
    Ok(queued)
}

/// Result of processing one claimed job.
pub(crate) enum Outcome {
    /// Bytes are (now) on disk and verified; `duplicate` = copy existed already.
    Done {
        size: u64,
        sha: String,
        duplicate: bool,
    },
    /// The job failed; `retryable` keeps it in the queue.
    Fail { retryable: bool, why: String },
}

/// Process one claimed job against the real Store/Catalog (ТЗ §5.1):
/// hash dedup, restore of missing originals, never overwrite an original,
/// and a content-unique suffix when two different files share one name.
fn process_claim(
    job: &ipixly_core::jobs::Job,
    catalog: &Catalog,
    store: &Store,
    approved: &[PathBuf],
) -> Outcome {
    let source = PathBuf::from(&job.asset_uuid);
    let source_root = PathBuf::from(&job.source_device_id);
    if job.source != TRANSPORT
        || job.resource_kind != "original"
        || !approved.contains(&source_root)
        || source_root.canonicalize().ok().as_ref() != Some(&source_root)
        || !source.starts_with(&source_root)
        || source.canonicalize().ok().as_ref() != Some(&source)
        || !is_media(&source)
        || source.starts_with(store.root())
        || std::fs::symlink_metadata(&source)
            .map(|m| !m.file_type().is_file())
            .unwrap_or(true)
    {
        return Outcome::Fail {
            retryable: false,
            why: "источник недоступен или не разрешён: выберите папку заново".into(),
        };
    }
    let meta = match std::fs::metadata(&source) {
        Ok(m) => m,
        Err(_) => {
            return Outcome::Fail {
                retryable: false,
                why: "источник недоступен: файл исчез из выбранной папки".into(),
            };
        }
    };
    if !meta.is_file() {
        return Outcome::Fail {
            retryable: false,
            why: "источник больше не файл".into(),
        };
    }
    let size = meta.len();
    if job.expected_size.is_some_and(|n| n != size) {
        return Outcome::Fail {
            retryable: true,
            why: "размер источника изменился: выберите папку заново".into(),
        };
    }
    let modified=meta.modified().ok();
    let (ym, iso)=date_of(modified.unwrap_or_else(SystemTime::now));
    let Some(name) = source.file_name().and_then(|n| n.to_str()) else {
        return Outcome::Fail {
            retryable: false,
            why: "недопустимое имя файла".into(),
        };
    };
    if job.rel_path != format!("imported/{ym}/{name}") {
        return Outcome::Fail {
            retryable: true,
            why: "путь ресурса изменился: выберите папку заново".into(),
        };
    }
    let sha = match sha256_file(&source) {
        Ok(s) => s,
        Err(e) => {
            return Outcome::Fail {
                retryable: true,
                why: e,
            };
        }
    };

    let metadata=if modified.is_some_and(|v|v.duration_since(std::time::UNIX_EPOCH).is_ok_and(|d|d.as_secs()<=i64::MAX as u64)){ImportMetadata::file_modified(&iso)}else{ImportMetadata{taken_at_utc:None,date_source:None,tz_offset_minutes:None,favorite:None}};
    let result=publish_verified_with_metadata(job,catalog,store,&source,size,&sha,metadata);
    if matches!(&result,Outcome::Done{..})&&crate::live_identity::eligible(Path::new(&job.rel_path)){
        if let Ok(Some(r))=catalog.find_resource_by_hash(&sha){
            let _=crate::archive_preview::index_live_resource(store.root(),catalog,&r,&AtomicBool::new(false));
        }
    }
    result
}

fn process_usb_claim(job:&ipixly_core::jobs::Job,catalog:&Catalog,store:&Store,grants:&HashMap<(String,String),UsbFile>,session:&mut usb::TransferSession)->Outcome {
    let key=(job.source_device_id.clone(),job.asset_uuid.clone());
    let Some(f)=grants.get(&key) else {return Outcome::Fail{retryable:false,why:"Выберите USB-файл заново после открытия архива".into()}};
    if job.source!=usb::SOURCE||job.resource_kind!="original"||job.rel_path!=f.rel||job.expected_size!=Some(f.size){
        return Outcome::Fail{retryable:false,why:"Несоответствие выбранного USB-ресурса".into()}
    }
    let (stage,sha)=match session.download(&job.source_device_id,f,store) {
        Ok(v)=>v,
        Err(why)=>return Outcome::Fail{retryable:false,why},
    };
    publish_apple_stage(job,catalog,store,f,stage,&sha,Some(session))
}

/// Shared finalization for both exact Apple transports. Caller must own the
/// archive writer gate, exact current source candidate and verified stream.
pub(crate) fn publish_apple_stage(job:&ipixly_core::jobs::Job,catalog:&Catalog,store:&Store,f:&UsbFile,stage:tempfile::NamedTempFile,sha:&str,mut usb_session:Option<&mut usb::TransferSession>)->Outcome {
    if job.source!=usb::SOURCE||job.resource_kind!="original"||job.asset_uuid!=f.path||job.rel_path!=f.rel||job.expected_size!=Some(f.size){return Outcome::Fail{retryable:false,why:"Несоответствие выбранного Apple-ресурса".into()}}
    // Independently verify exactly the transferred handle before even the
    // duplicate branch. Keep Live metadata from this verified source before a
    // successful atomic move makes the original temporary pathname disappear.
    let mut stage=match store.prepare_usb_stage(stage,f.size,&sha){
        Ok(v)=>v,Err(e)=>return Outcome::Fail{retryable:true,why:e.to_string()}
    };
    let exclusive_stage=stage.exclusively_verified();
    let identity=if exclusive_stage&&crate::live_identity::eligible(Path::new(&f.rel)){crate::live_identity::identify(stage.path(),Path::new(&f.rel))}else{None};
    let metadata=usb_import_metadata(f);
    // Optional metadata from the SAME exclusive verified stage; never open a
    // source path a second time, never block publication on metadata failure.
    let embedded=if identity.is_none()&&metadata.date_source!=Some(DateSource::AppleCapture){
        Path::new(&f.rel).extension().and_then(|v|v.to_str()).and_then(|v|stage.embedded_capture_date(&v.to_ascii_lowercase()))
    }else{None};
    let result=publish_verified_using(job,catalog,store,f.size,&sha,metadata,|rel|store.publish_usb_stage(&mut stage,rel));
    // Album metadata is advisory. Only bind a visible catalogued original
    // after its archive bytes have passed the normal verification or dedup path.
    if matches!(&result,Outcome::Done{..}){
        if let Some(m)=f.verified_metadata.as_ref(){
            let _=catalog.link_apple_user_albums(&job.source_device_id,&sha,f.size,&m.albums);
            let _=catalog.link_apple_collections(&job.source_device_id,&sha,f.size,&m.collections);
            if let Some(location)=m.location {let _=catalog.link_apple_location(&job.source_device_id,&sha,f.size,location.latitude,location.longitude);}
            let tags:Vec<&str>=m.subtypes.iter().map(|v|v.as_str()).collect();
            let _=catalog.link_apple_media_subtypes(&job.source_device_id,&sha,f.size,&tags);
        }
    }
    // The worker owns this staging file and verified its hash above. The
    // stored bytes were independently verified by publish_verified; no second
    // archive read is needed to bind this exact Live identity.
    if matches!(&result,Outcome::Done{..}){
        if crate::live_identity::eligible(Path::new(&f.rel)){
            if exclusive_stage{let _=catalog.record_live_identity(&sha,identity.as_ref().map(|(role,key)|(*role,key.as_str())));}
            else if let Ok(Some(r))=catalog.find_resource_by_hash(&sha){let _=crate::archive_preview::index_live_resource(store.root(),catalog,&r,&AtomicBool::new(false));}
        }
        // Apple preview is ancillary, preserved only under the already-published
        // original SHA. Live uses the still's cover, not its verified motion resource.
        if let (Some(date),Ok(Some(r)))=(embedded.as_ref(),catalog.find_resource_by_hash(&sha)){
            let _=catalog.record_embedded_capture_date(&r,date);
        }
        if !identity.as_ref().is_some_and(|(role,_)|*role=="motion"){
            if let Some(session)=usb_session.as_deref_mut(){session.capture_cover(&job.source_device_id,f,sha);}
        }
    }
    result
}

pub(crate) fn update_apple_metadata(catalog:&Catalog,device:&str,sha:&str,f:&UsbFile){
    if let Some(m)=f.verified_metadata.as_ref(){
        let _=catalog.link_apple_user_albums(device,sha,f.size,&m.albums);
        let _=catalog.link_apple_collections(device,sha,f.size,&m.collections);
        if let Some(location)=m.location{let _=catalog.link_apple_location(device,sha,f.size,location.latitude,location.longitude);}
        let tags:Vec<&str>=m.subtypes.iter().map(|v|v.as_str()).collect();
        let _=catalog.link_apple_media_subtypes(device,sha,f.size,&tags);
    }
}
fn usb_import_metadata(f:&UsbFile)->ImportMetadata<'_>{
    if let Some(m)=f.verified_metadata.as_ref(){
        if let Some(iso)=m.captured_iso.as_deref(){return ImportMetadata{taken_at_utc:Some(iso),date_source:Some(DateSource::AppleCapture),tz_offset_minutes:m.tz_offset_minutes,favorite:m.favorite};}
        let mut metadata=if f.modified>=0{ImportMetadata::file_modified(&f.iso)}else{ImportMetadata{taken_at_utc:None,date_source:None,tz_offset_minutes:None,favorite:None}};
        metadata.favorite=m.favorite;return metadata;
    }
    if f.modified>=0{ImportMetadata::file_modified(&f.iso)}else{ImportMetadata{taken_at_utc:None,date_source:None,tz_offset_minutes:None,favorite:None}}
}

#[cfg(test)]
fn publish_verified(job:&ipixly_core::jobs::Job,catalog:&Catalog,store:&Store,source:&Path,size:u64,sha:&str,iso:&str)->Outcome {
    publish_verified_with_metadata(job,catalog,store,source,size,sha,ImportMetadata::file_modified(iso))
}
fn publish_verified_with_metadata(job:&ipixly_core::jobs::Job,catalog:&Catalog,store:&Store,source:&Path,size:u64,sha:&str,metadata:ImportMetadata<'_>)->Outcome {
    publish_verified_using(job,catalog,store,size,sha,metadata,|rel|store.publish_checked(std::fs::File::open(source)?,rel,size,sha))
}
fn publish_verified_using(job:&ipixly_core::jobs::Job,catalog:&Catalog,store:&Store,size:u64,sha:&str,metadata:ImportMetadata<'_>,mut publish:impl FnMut(&str)->Result<ipixly_core::store::StoredFile,StoreError>)->Outcome{
    // The same bytes are already catalogued: verify the archive copy is real.
    let previous = match catalog.find_resource_by_hash(&sha) {
        Ok(v) => v,
        Err(e) => {
            return Outcome::Fail {
                retryable: true,
                why: e.to_string(),
            };
        }
    };
    if let Some(previous) = previous {
        if previous.size != size || !safe_archive_rel(&previous.rel_path, store.root()) {
            return Outcome::Fail {
                retryable: false,
                why: "небезопасный путь архивной копии".into(),
            };
        }
        return match store.verify(&previous.rel_path, previous.size, &sha) {
            Ok(Some(true)) => Outcome::Done {
                size,
                sha: sha.to_string(),
                duplicate: true,
            },
            Ok(None) => {
                // Catalogued but missing on disk: restore the original bytes
                // under the catalogued path, preserving the asset identity.
                match publish(&previous.rel_path) {
                    Ok(_) => Outcome::Done {
                        size,
                        sha: sha.to_string(),
                        duplicate: false,
                    },
                    Err(e) => Outcome::Fail {
                        retryable: true,
                        why: e.to_string(),
                    },
                }
            }
            Ok(Some(false)) => Outcome::Fail {
                retryable: false,
                why: format!(
                    "архивная копия повреждена: {}; исходник не перезаписан",
                    previous.rel_path
                ),
            },
            Err(e) => Outcome::Fail {
                retryable: true,
                why: e.to_string(),
            },
        };
    }

    if !safe_archive_rel(&job.rel_path, store.root()) {
        return Outcome::Fail {
            retryable: false,
            why: "небезопасный путь назначения".into(),
        };
    }
    match publish(&job.rel_path) {
        Ok(s) => finish_new_asset(job,catalog, &s.rel_path, s.size, &s.sha256, metadata),
        Err(StoreError::OverwriteForbidden(_)) => {
            // Two different files share one name and month: never overwrite
            // the saved original — store the newcomer under a content-unique
            // suffix (ТЗ §9: коллизии имён без перезаписи).
            let unique_rel = suffix_with_hash(&job.rel_path, &sha);
            if !safe_archive_rel(&unique_rel, store.root()) {
                return Outcome::Fail {
                    retryable: false,
                    why: "небезопасный путь назначения".into(),
                };
            }
            match publish(&unique_rel) {
                Ok(s) => finish_new_asset(job,catalog, &s.rel_path, s.size, &s.sha256, metadata),
                Err(e) => Outcome::Fail {
                    retryable: true,
                    why: e.to_string(),
                },
            }
        }
        Err(e) => Outcome::Fail {
            retryable: true,
            why: e.to_string(),
        },
    }
}

/// Register the freshly published resource in the catalog.
fn safe_archive_rel(rel: &str, root: &Path) -> bool {
    let p = Path::new(rel);
    if !matches!(p.components().next(),Some(std::path::Component::Normal(n)) if n=="imported")
        || p.components().any(|c| match c {
            std::path::Component::Normal(n) => n
                .to_str()
                .is_none_or(|v| v.contains(':') || v.chars().any(|ch| ch.is_control())),
            _ => true,
        })
    {
        return false;
    }
    let mut at = root.to_path_buf();
    for component in p.components() {
        at.push(component.as_os_str());
        if let Ok(m) = std::fs::symlink_metadata(&at) {
            if m.file_type().is_symlink() || at.canonicalize().ok().is_none_or(|v| v != at) {
                return false;
            }
        }
    }
    true
}

fn finish_new_asset(job:&ipixly_core::jobs::Job,catalog: &Catalog, rel: &str, size: u64, sha: &str, metadata:ImportMetadata<'_>) -> Outcome {
    let (source,id,alias)=if job.source==usb::SOURCE {(usb::SOURCE,job.source_device_id.as_str(),"iPhone USB")}else{("safari",DEVICE_ID,"Папка на ПК")};
    let path = Path::new(rel);
    let kind = if is_video(path) { "video" } else { "photo" };
    match catalog.register_verified_original(source,id,Some(alias),kind,rel,size,sha,metadata) {
        Ok(_) => Outcome::Done {
            size,
            sha: sha.to_string(),
            duplicate: false,
        },
        Err(e) => Outcome::Fail {
            retryable: true,
            why: e.to_string(),
        },
    }
}

/// "imported/2026-12/a.jpg" + sha → "imported/2026-12/a-3f2a9c01.jpg"
fn suffix_with_hash(rel: &str, sha: &str) -> String {
    let tail: String = sha.chars().take(32).collect();
    match rel.rfind('.') {
        Some(dot) => format!("{}-{tail}{}", &rel[..dot], &rel[dot..]),
        None => format!("{rel}-{tail}"),
    }
}

/// Drain the queue until it is empty, updating the batch stats and calling
/// `on_progress` after every file. Returns when no job is claimable. This is
/// the testable core of the worker; the thread wrapper only adds timing.
pub fn run_batch(
    jobs: &JobManager,
    catalog: &Catalog,
    store: &Store,
    stats: &BatchStats,
    approved: &[PathBuf],
    should_continue: impl Fn() -> bool,
    mut on_progress: impl FnMut(ProgressDto),
) -> u32 {
    run_batch_with_usb(jobs,catalog,store,stats,approved,&HashMap::new(),&mut usb::TransferSession::default(),u32::MAX,should_continue,on_progress)
}

fn run_batch_with_usb(
    jobs:&JobManager,catalog:&Catalog,store:&Store,stats:&BatchStats,approved:&[PathBuf],
    usb_grants:&HashMap<(String,String),UsbFile>,
    session:&mut usb::TransferSession,
    max_jobs:u32,
    should_continue:impl Fn()->bool,
    mut on_progress:impl FnMut(ProgressDto),
)->u32{
    let mut processed = 0;
    while processed<max_jobs && should_continue() {
        let job = match jobs.claim_folder() {
            Ok(Some(job)) => job,
            Ok(None) => break,
            Err(_) => break, // paused or a database hiccup: back to the outer loop
        };
        let _phone = if job.source == usb::SOURCE {
            match crate::wifi_apple_probe::lan::DeviceLease::take(&job.source_device_id) {
                Ok(lease) => Some(lease),
                Err(_) => {
                    session.disconnect();
                    // No bytes were read. The archive releases its gate and
                    // the normal idle wait retries this durable USB job.
                    let _ = jobs.defer_usb_for_transport(job.id);
                    break;
                }
            }
        } else {
            None
        };
        let outcome = if job.is_retired_icloud(){Outcome::Fail{retryable:false,why:"Старый локальный импорт iCloud снят с поддержки".into()}}else if job.source==usb::SOURCE {process_usb_claim(&job,catalog,store,usb_grants,session)}else{process_claim(&job, catalog, store, approved)};
        match outcome {
            Outcome::Done {
                size,
                sha,
                duplicate,
            } => {
                let saved=if job.source==usb::SOURCE{if let Some(f)=usb_grants.get(&(job.source_device_id.clone(),job.asset_uuid.clone())){jobs.done_apple(job.id,usb::SOURCE,size,&sha,f.modified,None)}else{jobs.done(job.id,&job.source,size,&sha)}}else{jobs.done(job.id,&job.source,size,&sha)};
                if saved.is_err() {
                    break;
                }
                if duplicate {
                    stats.duplicates.fetch_add(1, Ordering::Relaxed);
                } else {
                    stats.imported.fetch_add(1, Ordering::Relaxed);
                }
            }
            Outcome::Fail { retryable, why } => {
                if jobs.fail(job.id, retryable, &why).is_err() {
                    break;
                }
                stats.failed.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut errors) = stats.errors.lock() {
                    errors.push(format!("{}: {why}", job.rel_path));
                    if errors.len() > 20 {
                        errors.remove(0);
                    }
                }
            }
        }
        stats.done.fetch_add(1, Ordering::Relaxed);
        processed += 1;
        on_progress(stats.snapshot(false, true));
    }
    processed
}

/// Open the archive's own connections for the worker (SQLite WAL supports
/// concurrent access; the UI keeps its own handles). Recovering stuck jobs
/// first is the ТЗ §9 restoration after an interrupted run.
fn open_worker_set(root: &Path) -> Result<(Catalog, Store, JobManager), String> { open_worker_set_at(root,&root.join(".ifoto")) }
fn open_worker_set_at(root:&Path,meta:&Path)->Result<(Catalog,Store,JobManager),String>{
    let catalog = Catalog::open(&meta.join("catalog.db")).map_err(|e| e.to_string())?;
    let store =
        Store::new(root.canonicalize().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let jobs = JobManager::open(&meta.join("queue.db")).map_err(|e| e.to_string())?;
    let requeued = jobs.recover_stuck().map_err(|e| e.to_string())?;
    // A confirmed reset survives process loss while the last file settled.
    if jobs.cancellation_requested().map_err(|e|e.to_string())?{jobs.settle_cancel().map_err(|e|e.to_string())?;}
    if requeued > 0 {
        eprintln!("[importer] restored {requeued} interrupted job(s) after restart");
    }
    Ok((catalog, store, jobs))
}

/// Spawn the background import worker for the archive at `root`.
/// Returns the shared handle used by the commands to pause/resume/wake.
pub fn spawn_importer<E>(emit_progress:E,root:PathBuf,approved:Vec<PathBuf>)->Result<Arc<ImporterHandle>,String>
where E:Fn(ProgressDto)+Send+Sync+'static{
    let meta=root.join(".ifoto");spawn_importer_at(emit_progress,root,meta,approved)
}
pub fn spawn_importer_at<E>(emit_progress:E,root:PathBuf,meta:PathBuf,approved:Vec<PathBuf>)->Result<Arc<ImporterHandle>,String>
where E:Fn(ProgressDto)+Send+Sync+'static{
    spawn_importer_mode(emit_progress,root,meta,approved,false)
}
pub fn spawn_parked_importer_at<E>(emit_progress:E,root:PathBuf,meta:PathBuf,approved:Vec<PathBuf>)->Result<Arc<ImporterHandle>,String>
where E:Fn(ProgressDto)+Send+Sync+'static{
    spawn_importer_mode(emit_progress,root,meta,approved,true)
}
fn spawn_importer_mode<E>(emit_progress:E,root:PathBuf,meta:PathBuf,approved:Vec<PathBuf>,park:bool)->Result<Arc<ImporterHandle>,String>
where E:Fn(ProgressDto)+Send+Sync+'static{
    std::fs::create_dir_all(&meta).map_err(|e|e.to_string())?;
    let archive_lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(meta.join("import-worker.lock"))
        .map_err(|e| e.to_string())?;
    archive_lock
        .try_lock()
        .map_err(|_| "Архив уже открыт другим импортёром".to_string())?;
    let (catalog, store, jobs) = open_worker_set_at(&root,&meta)?;
    let pending = jobs.folder_pending().map_err(|e| e.to_string())?;
    if park&&pending>0{jobs.park_folder().map_err(|e|e.to_string())?;}
    let initially_paused = jobs.folder_has_paused().map_err(|e| e.to_string())?;
    let handle = Arc::new(ImporterHandle {
        paused: Arc::new(AtomicBool::new(initially_paused)),
        stop: Arc::new(AtomicBool::new(false)),
        resetting:AtomicBool::new(false),queue_epoch:AtomicU64::new(0),
        wake: Arc::new((Mutex::new(false), Condvar::new())),
        batch: Arc::new(BatchStats::default()),
        gate: Mutex::new(()),
        approved: Mutex::new(approved),
        usb_scanned:Mutex::new(None),usb_metadata:Mutex::new(None),
        usb_grants:Mutex::new(HashMap::new()),
        archive_lock:Mutex::new(Some(archive_lock)),
    });
    handle.begin_batch(pending);
    let weak = Arc::downgrade(&handle);
    std::thread::Builder::new()
        .name("ipixly-importer".into())
        .spawn(move || {
            let mut transfer=usb::TransferSession::with_cover_cache(meta,&root);
            loop {
                let Some(h) = weak.upgrade() else { break };
                if h.stop.load(Ordering::Relaxed) {
                    break;
                }
                if h.paused.load(Ordering::Relaxed) {
                    transfer.disconnect();
                    if !h.stop.load(Ordering::Acquire){emit_progress(h.progress());}
                    drop(h);
                    h_wait(&weak, Duration::from_millis(250));
                    continue;
                }
                let processed = {
                    let _gate = match h.gate.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    if h.stop.load(Ordering::Acquire){break}
                    jobs.synchronize_pause(h.paused.load(Ordering::Acquire));
                    let grants = h.approved.lock().map(|g| g.clone()).unwrap_or_default();
                    let usb_grants=match h.usb_grants.lock(){Ok(g)=>g,Err(_)=>break};
                    run_batch_with_usb(
                        &jobs,
                        &catalog,
                        &store,
                        &h.batch,
                        &grants,
                        &usb_grants,
                        &mut transfer,
                        1, // release the writer gate between verified originals
                        || !h.stop.load(Ordering::Acquire) && !h.paused.load(Ordering::Acquire),
                        |p| emit_progress(p),
                    )
                };
                drop(h);
                if processed == 0 {
                    transfer.disconnect();
                    // Queue drained: report the finished state and idle.
                    if let Some(h) = weak.upgrade() {
                        let paused = h.paused.load(Ordering::Relaxed);
                        if !h.stop.load(Ordering::Acquire){emit_progress(h.batch.snapshot(paused, false));}
                    }
                    h_wait(&weak, Duration::from_millis(500));
                } else { std::thread::yield_now(); }
            }
            transfer.disconnect();
        })
        .map_err(|e| e.to_string())?;
    Ok(handle)
}

fn h_wait(weak: &std::sync::Weak<ImporterHandle>, timeout: Duration) {
    match weak.upgrade() {
        Some(h) => h.wait(timeout),
        None => std::thread::sleep(timeout),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_set(root: &Path) -> (Catalog, Store, JobManager, BatchStats) {
        let (catalog, store, jobs) = open_worker_set(root).unwrap();
        (catalog, store, jobs, BatchStats::default())
    }

    #[test]
    #[ignore = "explicit disk-scale test with 10,000 synthetic PNGs"]
    fn folder_scale_10000_originals_pause_reopen_and_replay() {
        const COUNT: u32 = 10_000;
        let started = std::time::Instant::now();
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let independent_archive = tempfile::tempdir().unwrap();
        for index in 0..COUNT {
            let mut png = Vec::new();
            let mut encoder = png::Encoder::new(&mut png, 1, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&index.to_be_bytes()[1..]).unwrap();
            writer.finish().unwrap();
            std::fs::write(source.path().join(format!("fixture-{index:05}.png")), png).unwrap();
        }
        let approved = [source.path().canonicalize().unwrap()];
        let (catalog, store, jobs, stats) = open_set(root.path());
        assert_eq!(enqueue_folder(&jobs, source.path()).unwrap(), COUNT);
        let half = run_batch(&jobs, &catalog, &store, &stats, &approved,
            || stats.done.load(Ordering::Relaxed) < COUNT / 2, |_| {});
        assert_eq!(half, COUNT / 2);
        jobs.park_folder().unwrap();
        assert_eq!(jobs.folder_pending().unwrap(), COUNT - half);
        drop((jobs, catalog, store));

        let (catalog, store, jobs, stats) = open_set(root.path());
        assert!(jobs.folder_has_paused().unwrap());
        assert_eq!(run_batch(&jobs, &catalog, &store, &stats, &approved, || true, |_| {}), 0);
        jobs.resume_folder().unwrap();
        assert_eq!(run_batch(&jobs, &catalog, &store, &stats, &approved, || true, |_| {}), COUNT - half);
        let items = catalog.library().unwrap();
        assert_eq!(items.len(), COUNT as usize);
        for item in &items {
            let installed = root.path().join(&item.rel_path);
            let expected = source.path().join(installed.file_name().unwrap());
            assert_eq!(std::fs::read(installed).unwrap(), std::fs::read(expected).unwrap());
        }
        assert_eq!(jobs.queue_summary().unwrap().done, u64::from(COUNT));
        assert_eq!(enqueue_folder(&jobs, source.path()).unwrap(), COUNT);
        let replay = BatchStats::default();
        assert_eq!(run_batch(&jobs, &catalog, &store, &replay, &approved, || true, |_| {}), COUNT);
        assert_eq!(replay.imported.load(Ordering::Relaxed), 0);
        assert_eq!(replay.duplicates.load(Ordering::Relaxed), COUNT);
        assert_eq!(catalog.library().unwrap().len(), items.len());
        let (isolated, _, separate_jobs, _) = open_set(independent_archive.path());
        assert!(isolated.library().unwrap().is_empty());
        assert_eq!(separate_jobs.queue_summary().unwrap().total, 0);
        eprintln!("Verified {COUNT} synthetic PNGs and replay in {:.1}s", started.elapsed().as_secs_f64());
    }

    #[test]
    fn batch_imports_dedups_and_reports_progress() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("a.jpg"), b"bytes of photo a").unwrap();
        std::fs::write(source.path().join("b.mov"), b"bytes of video b").unwrap();
        std::fs::write(source.path().join("notes.txt"), b"not media").unwrap();
        std::fs::create_dir(source.path().join("sub")).unwrap();
        std::fs::write(source.path().join("sub").join("a.jpg"), b"bytes of photo a").unwrap();

        let (catalog, store, jobs, stats) = open_set(root.path());
        assert_eq!(enqueue_folder(&jobs, source.path()).unwrap(), 3);

        let mut events = 0;
        let roots = vec![source.path().canonicalize().unwrap()];
        let processed = run_batch(
            &jobs,
            &catalog,
            &store,
            &stats,
            &roots,
            || true,
            |_| events += 1,
        );
        assert_eq!(processed, 3);
        assert_eq!(events, 3, "one progress event per finished job");
        assert_eq!(stats.imported.load(Ordering::Relaxed), 2);
        assert_eq!(stats.duplicates.load(Ordering::Relaxed), 1);
        assert_eq!(stats.failed.load(Ordering::Relaxed), 0);

        let library = catalog.library().unwrap();
        assert_eq!(library.len(), 2);
        for item in &library {
            assert!(root.path().join(&item.rel_path).is_file());
        }

        // Re-import: the same jobs are updated, everything is a duplicate.
        assert_eq!(enqueue_folder(&jobs, source.path()).unwrap(), 3);
        let (_, stats2) = ((), BatchStats::default());
        run_batch(&jobs, &catalog, &store, &stats2, &roots, || true, |_| {});
        assert_eq!(stats2.imported.load(Ordering::Relaxed), 0);
        assert_eq!(stats2.duplicates.load(Ordering::Relaxed), 3);

        // The journal knows every job with its final state.
        let journal = jobs.recent(10).unwrap();
        assert_eq!(journal.len(), 3);
        assert!(journal.iter().all(|j| j.state == "done"));
    }

    #[test]
    fn reset_intent_survives_crash_before_current_lease_settlement(){
        let root=tempfile::tempdir().unwrap();let meta=root.path().join(".ifoto");let jobs=JobManager::open(&meta.join("queue.db")).unwrap();let done=jobs.enqueue_usb("fixture","done","done.jpg",1).unwrap();jobs.done(done,"apple_usb",1,"fixture").unwrap();let copying=jobs.enqueue_usb("fixture","copying","copying.jpg",1).unwrap();assert_eq!(jobs.claim_folder().unwrap().unwrap().id,copying);let waiting=jobs.enqueue_usb("fixture","waiting","waiting.jpg",1).unwrap();jobs.request_cancel().unwrap();drop(jobs);
        let (_catalog,_store,jobs)=open_worker_set(root.path()).unwrap();assert!(!jobs.cancellation_requested().unwrap());assert_eq!(jobs.state_of(done).unwrap(),"done");assert_eq!(jobs.state_of(copying).unwrap(),"cancelled");assert_eq!(jobs.state_of(waiting).unwrap(),"cancelled");assert!(jobs.claim_folder().unwrap().is_none());assert_eq!(jobs.queue_summary().unwrap().total,0);assert_eq!(jobs.queue_summary().unwrap().archived_cancelled,2);
    }
    #[test]
    fn reset_and_reselect_keeps_verified_original_and_reimports_only_missing_bytes(){
        let source=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("a.jpg"),b"synthetic A").unwrap();std::fs::write(source.path().join("b.jpg"),b"synthetic B").unwrap();
        let roots=vec![source.path().canonicalize().unwrap()];let (catalog,store,jobs,stats)=open_set(root.path());assert_eq!(enqueue_folder(&jobs,source.path()).unwrap(),2);
        assert_eq!(run_batch_with_usb(&jobs,&catalog,&store,&stats,&roots,&HashMap::new(),&mut usb::TransferSession::default(),1,||true,|_|{}),1);
        let library=catalog.library().unwrap();assert_eq!(library.len(),1);let original=root.path().join(&library[0].rel_path);let original_bytes=std::fs::read(&original).unwrap();jobs.request_cancel().unwrap();let result=jobs.settle_cancel().unwrap();assert_eq!((result.cancelled,result.archived_done),(1,1));assert_eq!(jobs.queue_summary().unwrap().total,0);drop(jobs);drop(store);drop(catalog);
        let (catalog,store,jobs,stats)=open_set(root.path());assert!(jobs.claim_folder().unwrap().is_none());assert_eq!(std::fs::read(&original).unwrap(),original_bytes);assert_eq!(enqueue_folder(&jobs,source.path()).unwrap(),2);
        assert_eq!(run_batch(&jobs,&catalog,&store,&stats,&roots,||true,|_|{}),2);assert_eq!(stats.imported.load(Ordering::Relaxed),1);assert_eq!(stats.duplicates.load(Ordering::Relaxed),1);assert_eq!(catalog.library().unwrap().len(),2);assert_eq!(std::fs::read(&original).unwrap(),original_bytes);assert_eq!(std::fs::read(source.path().join("a.jpg")).unwrap(),b"synthetic A");assert_eq!(std::fs::read(source.path().join("b.jpg")).unwrap(),b"synthetic B");assert_eq!(jobs.journal_page("history",None,51).unwrap().len(),2);
    }
    #[test]
    fn same_name_different_content_never_overwrites() {
        let src1 = tempfile::tempdir().unwrap();
        let src2 = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(src1.path().join("a.jpg"), b"first original").unwrap();
        std::fs::write(
            src2.path().join("a.jpg"),
            b"second different file with the same name",
        )
        .unwrap();

        let (catalog, store, jobs, stats) = open_set(root.path());
        assert_eq!(enqueue_folder(&jobs, src1.path()).unwrap(), 1);
        assert_eq!(enqueue_folder(&jobs, src2.path()).unwrap(), 1);
        assert_eq!(
            run_batch(
                &jobs,
                &catalog,
                &store,
                &stats,
                &[
                    src1.path().canonicalize().unwrap(),
                    src2.path().canonicalize().unwrap()
                ],
                || true,
                |_| {}
            ),
            2
        );
        assert_eq!(stats.imported.load(Ordering::Relaxed), 2);

        let library = catalog.library().unwrap();
        assert_eq!(library.len(), 2, "both files live in the archive");
        let first = library
            .iter()
            .find(|i| i.rel_path.ends_with("a.jpg"))
            .unwrap();
        let second = library
            .iter()
            .find(|i| i.rel_path != first.rel_path)
            .unwrap();
        // The newcomer got a content-unique suffix; the original was untouched.
        assert!(
            second.rel_path.contains("-"),
            "suffixed: {}",
            second.rel_path
        );
        assert_eq!(
            std::fs::read(root.path().join(&first.rel_path)).unwrap(),
            b"first original"
        );
        assert_eq!(
            std::fs::read(root.path().join(&second.rel_path)).unwrap(),
            b"second different file with the same name"
        );
    }

    #[test]
    fn usb_waits_for_a_wifi_owner_without_failing_the_durable_job() {
        let dir = tempfile::tempdir().unwrap();
        let (catalog, store, jobs, stats) = open_set(dir.path());
        let device = "synthetic-contention";
        let id = jobs.enqueue_usb(device, "/DCIM/100APPLE/A.JPG", "imported/a.jpg", 5).unwrap();
        let wifi = crate::wifi_apple_probe::lan::DeviceLease::take(device).unwrap();
        let _other = crate::wifi_apple_probe::lan::DeviceLease::take("synthetic-unrelated").unwrap();
        let mut usb = usb::TransferSession::default();
        assert_eq!(run_batch_with_usb(&jobs, &catalog, &store, &stats, &[], &HashMap::new(), &mut usb, 1, || true, |_| {}), 0);
        assert_eq!(jobs.state_of(id).unwrap(), "queued");
        assert_eq!(stats.failed.load(Ordering::Relaxed), 0);
        drop(wifi);
        assert_eq!(jobs.claim_folder().unwrap().unwrap().id, id);
    }

    #[test]
    fn missing_source_is_source_unavailable_not_lost() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let doomed = source.path().join("gone.jpg");
        std::fs::write(&doomed, b"will disappear").unwrap();

        let (catalog, store, jobs, stats) = open_set(root.path());
        assert_eq!(enqueue_folder(&jobs, source.path()).unwrap(), 1);
        std::fs::remove_file(&doomed).unwrap();
        assert_eq!(
            run_batch(
                &jobs,
                &catalog,
                &store,
                &stats,
                &[source.path().canonicalize().unwrap()],
                || true,
                |_| {}
            ),
            1
        );
        assert_eq!(stats.failed.load(Ordering::Relaxed), 1);
        let journal = jobs.recent(5).unwrap();
        assert_eq!(journal[0].state, "source_unavailable");
        assert!(
            journal[0]
                .last_error
                .as_deref()
                .unwrap()
                .contains("источник недоступен")
        );
        // Nothing entered the archive.
        assert!(catalog.library().unwrap().is_empty());
    }

    #[test]
    fn interrupted_job_is_recovered_on_worker_start() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("a.jpg"), b"crashed mid copy").unwrap();
        std::fs::write(source.path().join("b.jpg"), b"never started").unwrap();

        // Simulate a crash: enqueue and lease the first job, then "die".
        {
            let meta = root.path().join(".ifoto");
            let jobs = JobManager::open(&meta.join("queue.db")).unwrap();
            enqueue_folder(&jobs, source.path()).unwrap();
            let stuck = jobs.claim().unwrap().unwrap();
            assert_eq!(
                stuck.rel_path,
                jobs.recent(10)
                    .unwrap()
                    .iter()
                    .find(|j| j.id == stuck.id)
                    .unwrap()
                    .rel_path
            );
        } // connection dropped, job left in 'copying'

        // A fresh worker start recovers it and finishes the whole queue.
        let (catalog, store, jobs, stats) = open_set(root.path());
        let journal = jobs.recent(10).unwrap();
        assert_eq!(
            journal[0].state, "queued",
            "recover_stuck ran on worker start"
        );
        assert_eq!(
            run_batch(
                &jobs,
                &catalog,
                &store,
                &stats,
                &[source.path().canonicalize().unwrap()],
                || true,
                |_| {}
            ),
            2
        );
        assert_eq!(stats.imported.load(Ordering::Relaxed), 2);
        assert!(jobs.recent(10).unwrap().iter().all(|j| j.state == "done"));
        assert_eq!(catalog.library().unwrap().len(), 2);
    }
    #[test]
    fn unapproved_archive_queue_entry_does_not_read_media() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            source.path().join("private.jpg"),
            b"synthetic outside grant",
        )
        .unwrap();
        let (catalog, store, jobs, stats) = open_set(root.path());
        enqueue_folder(&jobs, source.path()).unwrap();
        assert_eq!(
            run_batch(&jobs, &catalog, &store, &stats, &[], || true, |_| {}),
            1
        );
        assert!(catalog.library().unwrap().is_empty());
        assert_eq!(jobs.recent(1).unwrap()[0].state, "source_unavailable");
        assert_eq!(
            run_batch(&jobs, &catalog, &store, &stats, &[], || true, |_| {}),
            0
        );
    }

    #[test]
    fn failed_job_does_not_spin_and_pause_stops_next_claim() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let a = source.path().join("a.jpg");
        std::fs::write(&a, b"old").unwrap();
        std::fs::write(source.path().join("b.jpg"), b"second").unwrap();
        let (catalog, store, jobs, stats) = open_set(root.path());
        let approved = vec![source.path().canonicalize().unwrap()];
        enqueue_folder(&jobs, source.path()).unwrap();
        std::fs::write(&a, b"changed length").unwrap();
        let keep = std::cell::Cell::new(true);
        assert_eq!(
            run_batch(
                &jobs,
                &catalog,
                &store,
                &stats,
                &approved,
                || keep.get(),
                |_| keep.set(false)
            ),
            1
        );
        assert_eq!(jobs.folder_pending().unwrap(), 1);
        assert_eq!(
            run_batch(&jobs, &catalog, &store, &stats, &approved, || true, |_| {}),
            1
        );
        assert_eq!(jobs.folder_pending().unwrap(), 0);
        assert_eq!(
            run_batch(&jobs, &catalog, &store, &stats, &approved, || true, |_| {}),
            0
        );
        assert_eq!(
            jobs.recent(10)
                .unwrap()
                .iter()
                .filter(|j| j.state == "error")
                .count(),
            1
        );
        assert_eq!(catalog.library().unwrap().len(), 1);
    }

    #[test]
    fn changed_file_reselected_keeps_both_originals() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let a = source.path().join("a.jpg");
        std::fs::write(&a, b"original").unwrap();
        let (catalog, store, jobs, stats) = open_set(root.path());
        let approved = vec![source.path().canonicalize().unwrap()];
        enqueue_folder(&jobs, source.path()).unwrap();
        assert_eq!(
            run_batch(&jobs, &catalog, &store, &stats, &approved, || true, |_| {}),
            1
        );
        std::fs::write(&a, b"modified").unwrap();
        enqueue_folder(&jobs, source.path()).unwrap();
        assert_eq!(
            run_batch(&jobs, &catalog, &store, &stats, &approved, || true, |_| {}),
            1
        );
        let library = catalog.library().unwrap();
        assert_eq!(library.len(), 2);
        let bytes: Vec<Vec<u8>> = library
            .iter()
            .map(|i| std::fs::read(root.path().join(&i.rel_path)).unwrap())
            .collect();
        assert!(bytes.contains(&b"original".to_vec()) && bytes.contains(&b"modified".to_vec()));
    }

    #[test]
    fn retired_worker_releases_lease_even_with_stale_readers(){
        let root=tempfile::tempdir().unwrap();
        let path=root.path().canonicalize().unwrap();
        let old=spawn_importer(|_|{},path.clone(),vec![]).unwrap();
        let stale=old.clone();
        assert!(spawn_importer(|_|{},path.clone(),vec![]).is_err());
        {let gate=old.gate.lock().unwrap();old.retire_locked(&gate);}
        let next=spawn_importer(|_|{},path.clone(),vec![]).unwrap();
        assert!(stale.stop.load(Ordering::Acquire));
        assert!(spawn_importer(|_|{},path,vec![]).is_err());
        {let gate=next.gate.lock().unwrap();next.retire_locked(&gate);}
    }
    #[test]
    fn actual_worker_recovers_and_holds_exclusive_archive_lock() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let archive_root = root.path().canonicalize().unwrap();
        let grant = source.path().canonicalize().unwrap();
        std::fs::write(
            source.path().join("resume.jpg"),
            b"synthetic recovered bytes",
        )
        .unwrap();
        let initial = crate::state::Archive::open(archive_root.clone()).unwrap();
        enqueue_folder(&initial.jobs, &grant).unwrap();
        let job = initial.jobs.claim_folder().unwrap().unwrap();
        assert_eq!(initial.jobs.state_of(job.id).unwrap(), "copying");
        let worker = spawn_importer(|_| {}, archive_root.clone(), vec![grant.clone()]).unwrap();
        assert!(spawn_importer(|_| {}, archive_root.clone(), vec![grant]).is_err());
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while initial.jobs.state_of(job.id).unwrap() != "done"
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        let status = initial.jobs.state_of(job.id).unwrap();
        worker.stop.store(true, Ordering::Release);
        worker.wake();
        assert_eq!(status, "done");
        let items = initial.catalog.library().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            std::fs::read(archive_root.join(&items[0].rel_path)).unwrap(),
            b"synthetic recovered bytes"
        );
    }
    #[test]
    fn usb_job_without_session_grant_is_parked_without_device_access() {
        let root=tempfile::tempdir().unwrap();
        let (catalog,store,jobs,stats)=open_set(root.path());
        let id=jobs.enqueue_usb("aabb","/DCIM/100APPLE/IMG_1.JPG","imported/2026-12/iphone-IMG_1.JPG",5).unwrap();
        assert_eq!(run_batch(&jobs,&catalog,&store,&stats,&[],||true,|_|{}),1);
        assert_eq!(jobs.state_of(id).unwrap(),"source_unavailable");
        assert_eq!(catalog.library().unwrap().len(),0);
    }

    #[test]
    fn direct_usb_stage_preserves_catalog_id_on_restore_and_dedup(){
        use std::io::Write;
        let root=tempfile::tempdir().unwrap();let (catalog,store,jobs,_)=open_set(root.path());let data=b"verified stage fixture";
        let sha=ipixly_core::store::StoredFile{rel_path:String::new(),size:data.len() as u64,sha256:String::new()};
        let rel="imported/2026-12/iphone-IMG_DIRECT.JPG";
        let make=||{let mut f=tempfile::Builder::new().prefix("usb-").suffix(".part").tempfile_in(store.ensure_staging_dir().unwrap()).unwrap();f.write_all(data).unwrap();f.as_file().sync_all().unwrap();f};
        let first=make();let hash=sha256_file(first.path()).unwrap();let id=jobs.enqueue_usb("aabb","/DCIM/100APPLE/IMG_DIRECT.JPG",rel,sha.size).unwrap();
        let job=jobs.claim_folder().unwrap().unwrap();
        let mut stage=store.prepare_usb_stage(first,sha.size,&hash).unwrap();let old=stage.path().to_owned();
        let run=|stage:&mut ipixly_core::store::VerifiedUsbStage|publish_verified_using(&job,&catalog,&store,sha.size,&hash,ImportMetadata::file_modified("2026-12-23T00:00:00Z"),|r|store.publish_usb_stage(stage,r));
        assert!(matches!(run(&mut stage),Outcome::Done{duplicate:false,..}));drop(stage);assert!(!old.exists());let asset=catalog.library().unwrap()[0].asset_id;
        let mut dup=store.prepare_usb_stage(make(),sha.size,&hash).unwrap();assert!(matches!(run(&mut dup),Outcome::Done{duplicate:true,..}));drop(dup);
        // Simulate missing original using strictly synthetic file, then restore
        // from fresh independently verified stage without allocating a new asset.
        std::fs::remove_file(root.path().join(rel)).unwrap();let mut restore=store.prepare_usb_stage(make(),sha.size,&hash).unwrap();
        assert!(matches!(run(&mut restore),Outcome::Done{duplicate:false,..}));drop(restore);assert_eq!(catalog.library().unwrap()[0].asset_id,asset);
        assert_eq!(std::fs::read(root.path().join(rel)).unwrap(),data);jobs.done(id,usb::SOURCE,sha.size,&hash).unwrap();
    }
    #[test]
    fn verified_usb_stage_uses_same_catalog_and_queue_without_duplicate_or_overwrite() {
        let root=tempfile::tempdir().unwrap();
        let (catalog,store,jobs,_)=open_set(root.path());
        let stage=tempfile::tempdir().unwrap();
        let src=stage.path().join("test.jpg");
        std::fs::write(&src,b"first").unwrap();
        let rel="imported/2026-12/iphone-IMG_1.JPG";
        let id=jobs.enqueue_usb("aabb","/DCIM/100APPLE/IMG_1.JPG",rel,5).unwrap();
        let job=jobs.claim_folder().unwrap().unwrap();
        assert_eq!(job.id,id);
        let sha=sha256_file(&src).unwrap();
        let outcome=publish_verified(&job,&catalog,&store,&src,5,&sha,"2026-12-23T00:00:00Z");
        assert!(matches!(outcome,Outcome::Done{duplicate:false,..}));
        jobs.done(id,usb::SOURCE,5,&sha).unwrap();
        assert_eq!(std::fs::read(root.path().join(rel)).unwrap(),b"first");
        assert_eq!(jobs.enqueue_usb("aabb","/DCIM/100APPLE/IMG_1.JPG",rel,5).unwrap(),id);
        let job=jobs.claim_folder().unwrap().unwrap();
        assert!(matches!(publish_verified(&job,&catalog,&store,&src,5,&sha,"2026-12-23T00:00:00Z"),Outcome::Done{duplicate:true,..}));
        jobs.done(id,usb::SOURCE,5,&sha).unwrap();
        std::fs::write(&src,b"other").unwrap();
        let second=sha256_file(&src).unwrap();
        let id2=jobs.enqueue_usb("ccdd","/DCIM/100APPLE/IMG_1.JPG",rel,5).unwrap();
        let job2=jobs.claim_folder().unwrap().unwrap();
        assert_eq!(job2.id,id2);
        assert!(matches!(publish_verified(&job2,&catalog,&store,&src,5,&second,"2026-12-23T00:00:00Z"),Outcome::Done{duplicate:false,..}));
        jobs.done(id2,usb::SOURCE,5,&second).unwrap();
        assert_eq!(std::fs::read(root.path().join(rel)).unwrap(),b"first");
        assert_eq!(catalog.library().unwrap().len(),2);
        assert_eq!(jobs.recent(10).unwrap().iter().filter(|j|j.transport.as_deref()==Some("apple_usb")).count(),2);
    }

    #[test]
    fn new_verified_usb_capture_and_favorite_persist_but_dedup_keeps_user_changes(){
        let root=tempfile::tempdir().unwrap();let (catalog,store,jobs,_)=open_set(root.path());
        let stage=tempfile::tempdir().unwrap();let src=stage.path().join("fixture.jpg");std::fs::write(&src,b"first").unwrap();let sha=sha256_file(&src).unwrap();
        let rel="imported/2001-01/iphone-IMG.JPG";let id=jobs.enqueue_usb("fixture","/DCIM/100APPLE/IMG.JPG",rel,5).unwrap();let job=jobs.claim_folder().unwrap().unwrap();
        let mut f=UsbFile{path:"/DCIM/100APPLE/IMG.JPG".into(),name:"IMG.JPG".into(),size:5,modified:123,rel:rel.into(),iso:"2001-01-01T00:00:01Z".into(),verified_metadata:Some(usb::VerifiedUsbMetadata{captured_iso:Some("2001-01-01T00:00:01Z".into()),tz_offset_minutes:Some(60),favorite:Some(true),albums:Vec::new(),collections:Vec::new(),location:None,subtypes:Vec::new()})};
        assert!(matches!(publish_verified_with_metadata(&job,&catalog,&store,&src,5,&sha,usb_import_metadata(&f)),Outcome::Done{duplicate:false,..}));
        let first=catalog.library().unwrap().remove(0);assert_eq!(first.date_source.as_deref(),Some("apple_capture"));assert_eq!(first.taken_at_utc.as_deref(),Some("2001-01-01T00:00:01Z"));assert_eq!(first.tz_offset_minutes,Some(60));assert!(first.favorite);assert!(!first.imported_at.is_empty());
        jobs.done(id,usb::SOURCE,5,&sha).unwrap();catalog.set_favorite(first.asset_id,false).unwrap();
        jobs.enqueue_usb("fixture","/DCIM/100APPLE/IMG.JPG",rel,5).unwrap();let job=jobs.claim_folder().unwrap().unwrap();
        f.verified_metadata=Some(usb::VerifiedUsbMetadata{captured_iso:Some("2002-01-01T00:00:01Z".into()),tz_offset_minutes:Some(120),favorite:Some(true),albums:Vec::new(),collections:Vec::new(),location:None,subtypes:Vec::new()});
        assert!(matches!(publish_verified_with_metadata(&job,&catalog,&store,&src,5,&sha,usb_import_metadata(&f)),Outcome::Done{duplicate:true,..}));
        let now=catalog.library().unwrap().remove(0);assert_eq!(now.asset_id,first.asset_id);assert_eq!(now.taken_at_utc,first.taken_at_utc);assert_eq!(now.tz_offset_minutes,first.tz_offset_minutes);assert_eq!(now.imported_at,first.imported_at);assert!(!now.favorite);
        f.verified_metadata=None;assert_eq!(usb_import_metadata(&f).date_source,Some(DateSource::FileModified));
    }
    #[test]
    fn usb_scan_selection_is_exact_and_queue_pause_survives() {
        let root=tempfile::tempdir().unwrap();
        let (_catalog,_store,jobs,_)=open_set(root.path());
        let lock=std::fs::File::create(root.path().join("test-lock")).unwrap();
        let worker=ImporterHandle{
            paused:Arc::new(AtomicBool::new(false)),stop:Arc::new(AtomicBool::new(false)),
            resetting:AtomicBool::new(false),queue_epoch:AtomicU64::new(0),
            wake:Arc::new((Mutex::new(false),Condvar::new())),batch:Arc::new(BatchStats::default()),gate:Mutex::new(()),
            approved:Mutex::new(Vec::new()),usb_scanned:Mutex::new(None),usb_metadata:Mutex::new(None),usb_grants:Mutex::new(HashMap::new()),archive_lock:Mutex::new(Some(lock)),
        };
        let f=UsbFile{path:"/DCIM/100APPLE/IMG_1.JPG".into(),name:"IMG_1.JPG".into(),size:5,modified:100,rel:"imported/1970-01/iphone-IMG_1.JPG".into(),iso:"1970-01-01T00:01:40Z".into(),verified_metadata:None};
        let path=f.path.clone();
        worker.remember_usb_scan("aabb".into(),&UsbScan{files:vec![f.clone()],truncated:false}).unwrap(); let mut g=f.clone();g.path="/DCIM/101APPLE/IMG_2.JPG".into();worker.remember_usb_gallery("aabb".into(),&[g.clone()],true).unwrap();assert_eq!(worker.usb_preview_files("aabb",&[path.clone(),g.path.clone()]).unwrap().len(),2);assert!(worker.usb_preview_files("ccdd",&[path.clone()]).is_err());assert!(worker.usb_preview_files("aabb",&["/PhotoData/secret.jpg".into()]).is_err());
        assert!(worker.enqueue_usb(&jobs,"ccdd",&[path.clone()]).is_err());
        assert!(worker.enqueue_usb(&jobs,"aabb",&["/DCIM/100APPLE/other.JPG".into()]).is_err());
        jobs.pause();
        assert_eq!(worker.enqueue_usb(&jobs,"aabb",&[path]).unwrap(),1);
        assert!(jobs.folder_has_paused().unwrap());
        jobs.resume_folder().unwrap();
        assert_eq!(jobs.claim_folder().unwrap().unwrap().source,"apple_usb");
    }

    #[test]
    fn enqueue_large_usb_selection_atomic_grants_and_progress() {
        let root=tempfile::tempdir().unwrap();
        let (_catalog,_store,jobs,_)=open_set(root.path());
        let lock=std::fs::File::create(root.path().join("test-lock")).unwrap();
        let worker=ImporterHandle{
            paused:Arc::new(AtomicBool::new(false)),stop:Arc::new(AtomicBool::new(false)),
            resetting:AtomicBool::new(false),queue_epoch:AtomicU64::new(0),
            wake:Arc::new((Mutex::new(false),Condvar::new())),batch:Arc::new(BatchStats::default()),gate:Mutex::new(()),
            approved:Mutex::new(Vec::new()),usb_scanned:Mutex::new(None),usb_metadata:Mutex::new(None),
            usb_grants:Mutex::new(HashMap::new()),archive_lock:Mutex::new(Some(lock)),
        };
        let files:Vec<_>=(0..5352).map(|i|UsbFile{path:format!("/DCIM/100APPLE/IMG_{i:05}.JPG"),name:format!("IMG_{i:05}.JPG"),size:5,modified:100,rel:format!("imported/1970-01/iphone-IMG_{i:05}.JPG"),iso:"1970-01-01T00:01:40Z".into(),verified_metadata:None}).collect();
        let paths:Vec<_>=files.iter().map(|f|f.path.clone()).collect();
        worker.remember_usb_gallery("synthetic".into(),&files,false).unwrap();
        let mut bad=paths.clone();bad.push("/DCIM/100APPLE/NOT_SCANNED.JPG".into());
        assert!(worker.enqueue_usb_progress(&jobs,"synthetic",&bad,|_|panic!("invalid selection must not prepare")).is_err());
        assert!(worker.usb_grants.lock().unwrap().is_empty());
        assert_eq!(jobs.folder_pending().unwrap(),0);
        let mut ticks=vec![];
        let c=worker.enqueue_usb_progress(&jobs,"synthetic",&paths,|n|ticks.push(n)).unwrap();
        assert_eq!((c.accepted,c.pending),(5352,5352));
        assert_eq!(ticks.last(),Some(&5352));
        assert_eq!(worker.usb_grants.lock().unwrap().len(),5352);
        assert_eq!(worker.enqueue_usb_progress(&jobs,"synthetic",&paths,|_|{}).unwrap(),c);
        assert_eq!(worker.usb_grants.lock().unwrap().len(),5352);
        assert_eq!(jobs.recent(6000).unwrap().len(),5352);
        worker.begin_or_extend_batch(c.pending);
        worker.batch.done.store(5,Ordering::Relaxed);worker.batch.imported.store(5,Ordering::Relaxed);
        worker.begin_or_extend_batch(5352);
        assert_eq!((worker.progress().total,worker.progress().done,worker.progress().imported),(5357,5,5));
        worker.stop.store(true,Ordering::Release);
        assert!(worker.enqueue_usb_progress(&jobs,"synthetic",&paths,|_|panic!("closed archive")).is_err());
    }
    #[test]
    fn resume_after_restart_requires_complete_fresh_matching_scan_and_keeps_done(){
        let root=tempfile::tempdir().unwrap();
        let db=root.path().join("queue.db");
        let jobs=JobManager::open(&db).unwrap();
        let id_done=jobs.enqueue_usb("aabb","/DCIM/100APPLE/IMG_0.JPG","imported/0.jpg",5).unwrap();
        let id_good=jobs.enqueue_usb("aabb","/DCIM/100APPLE/IMG_1.JPG","imported/1.jpg",5).unwrap();
        let id_changed=jobs.enqueue_usb("aabb","/DCIM/100APPLE/IMG_2.JPG","imported/2.jpg",5).unwrap();
        let id_other=jobs.enqueue_usb("ccdd","/DCIM/100APPLE/IMG_3.JPG","imported/3.jpg",5).unwrap();
        assert_eq!(jobs.claim_folder().unwrap().unwrap().id,id_done);
        jobs.done(id_done,"apple_usb",5,"test").unwrap();
        jobs.park_folder().unwrap();drop(jobs);
        let jobs=JobManager::open(&db).unwrap();assert!(jobs.is_paused());
        let worker=ImporterHandle{
            paused:Arc::new(AtomicBool::new(true)),stop:Arc::new(AtomicBool::new(false)),resetting:AtomicBool::new(false),queue_epoch:AtomicU64::new(0),wake:Arc::new((Mutex::new(false),Condvar::new())),
            batch:Arc::new(BatchStats::default()),gate:Mutex::new(()),approved:Mutex::new(Vec::new()),
            usb_scanned:Mutex::new(None),usb_metadata:Mutex::new(None),usb_grants:Mutex::new(HashMap::new()),
            archive_lock:Mutex::new(Some(std::fs::File::create(root.path().join("test-lock")).unwrap())),
        };
        assert!(worker.resume_validated_usb(&jobs,None).is_err());
        assert_eq!(jobs.queue_summary().unwrap().paused,3);
        let file=|n:u32,size:u64|UsbFile{path:format!("/DCIM/100APPLE/IMG_{n}.JPG"),name:format!("IMG_{n}.JPG"),size,modified:111,rel:format!("imported/{n}.jpg"),iso:"2026-12-23T00:00:00Z".into(),verified_metadata:None};
        worker.remember_usb_gallery("aabb".into(),&[file(0,5),file(1,5),file(2,6)],false).unwrap();
        assert!(worker.resume_validated_usb(&jobs,None).is_err(),"partial scan must not resume");
        let c=worker.resume_validated_usb(&jobs,Some("aabb")).unwrap();
        assert_eq!((c.matched,c.unavailable,c.pending),(1,2,1));
        assert_eq!(jobs.state_of(id_done).unwrap(),"done");
        assert_eq!(jobs.state_of(id_good).unwrap(),"queued");
        assert_eq!(jobs.state_of(id_changed).unwrap(),"source_unavailable");
        assert_eq!(jobs.state_of(id_other).unwrap(),"source_unavailable");
        let grants=worker.usb_grants.lock().unwrap();assert_eq!(grants.len(),1);
        assert!(grants.contains_key(&("aabb".into(),"/DCIM/100APPLE/IMG_1.JPG".into())));
        drop(grants);
        assert_eq!(jobs.claim_folder().unwrap().unwrap().id,id_good);
        assert_eq!(jobs.recent(10).unwrap().len(),4,"no jobs recreated");
    }
}
