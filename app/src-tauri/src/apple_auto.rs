//! Opt-in native Apple autoimport. Independent bound archives can check and
//! import concurrently within the scheduler limit, one original per pass.
//! No new pairing, no plaintext, no phone deletion, no cloud, no UI-thread I/O.
use crate::{
    commands,
    importer::{self, ImporterHandle, Outcome},
    state::AppState,
    usb::{UsbCursor, UsbFile},
    usb_session::UsbSessionState,
    wifi_apple_probe::{self, ApprovedDevice, lan},
};
use ipixly_core::{
    apple_archive_bindings::{ArchiveGuard, BindingRecord, Enrollment, Registry},
    apple_metadata::PhotoIndex,
    catalog::Catalog,
    jobs::{JobManager,AppleScanRevision,AppleScanCursor,AppleHistoryHints},
    store::Store,
};
use crate::lan_interfaces::{self as discovery, LanInterface};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::{Notify, watch};

// Healthy polling only authenticates and stats the metadata revision.
// A full traversal is much more expensive; its cadence stays separate.
const NORMAL: Duration = Duration::from_secs(10 * 60);
const INCOMPLETE_AUDIT: Duration = Duration::from_secs(30 * 60);
const WAIT: Duration = Duration::from_secs(5 * 60);
const ARRIVAL: Duration = Duration::from_secs(60);
const FULL: Duration = Duration::from_secs(6 * 60 * 60);
const BATCH_FILES: usize = 32;
const PRIORITY_MAX:usize=512; // newest not-seen hints, then normal full scan
// A DB row may precede visibility in live AFC. Bounded late reconciliation:
// selected recent/new rows only; never a repeat of the old missing backlog.
const LATE_RETRY_MAX:usize=16;
const LATE_RETRY_ROUNDS:u8=2;
const LATE_RECENT_SECONDS:i64=24*60*60;
const LATE_FUTURE_SKEW:i64=5*60;
const BATCH_TIME: Duration = Duration::from_secs(180);
const MAX_ACTIVE_BINDINGS: usize = 2;
const SCHEDULER_POLL: Duration = Duration::from_secs(5);
const WAITING_BINDING_CHECK: Duration = Duration::from_secs(30);

#[derive(Clone, Serialize)]
pub(crate) struct CardDto {
    id: String,
    label: String,
    archive: String,
    enabled: bool,
    queue_control: String,
    pause_pending: bool,
    pass_active: bool,
    revision_only:bool,
    phase: String,
    detail: Option<String>,
    last_sync: Option<String>,
    queued: usize,
    active: bool,
    counts: Option<SyncCounts>,
    current_transfer:Option<lan::TransferSnapshot>,
    secondary_transfer:Option<lan::TransferSnapshot>,
    coverage:Option<CoverageDto>,
    preview_check_available:bool,
    preview_check:Option<PreviewProbeDto>,
}
#[derive(Clone,Copy,Serialize)]
struct PreviewProbeDto{phase:&'static str,candidates:usize,checked:usize,available:usize}
impl PreviewProbeDto {
    fn pending()->Self{Self{phase:"pending",candidates:0,checked:0,available:0}}
    fn unavailable()->Self{Self{phase:"unavailable",..Self::pending()}}
}
struct PreviewIntent{scope:[u8;32],generation:i64,expires:Instant}
#[derive(Serialize)]
pub(crate) struct StatusDto {
    devices: Vec<CardDto>,
    can_enroll: bool,
    available: bool,
    reason: Option<String>,
}
#[derive(Clone)]
struct Candidate {
    f: UsbFile,
    uuid: Option<String>,
}
/// Per-pass counts, not whole-iPhone totals. Fresh downloads count only
/// after verified publication and durable done_apple settlement.
#[derive(Clone, Copy, Default, Serialize)]
struct SyncCounts {
    new_files: usize,
    restored: usize,
    rechecked: usize,
    known: usize,
    missing: usize,
    in_trash: usize,
    purged: usize,
    deferred: usize,
    listed: usize,
    priority_listed: usize,
    remaining_page: usize,
    more_pages: bool,
    transfer_bytes:u64,
    transfer_ms:u64,
    prefetch_hits:u64,
    prefetch_fallbacks:u64,
    dual_originals:u64,
    dual_fallbacks:u64,
}
impl SyncCounts{
    fn downloaded(&mut self,existing_hash:bool,duplicate:bool){
        if duplicate{self.rechecked+=1;}else if existing_hash{self.restored+=1;}else{self.new_files+=1;}
    }
}
// Primary Apple assets, not physical files: a Live MOV companion must not
// inflate any year bucket. IDs remain process-local, scoped to this snapshot.
const COVERAGE_MAX:usize=100_000;
#[derive(Clone,Default,Serialize)]
struct CoverageYear{
    year:Option<i32>,visible_dcim:usize,observed_dcim:usize,eligible_dcim:usize,settled_dcim:usize,removed_dcim:usize,non_dcim_visible:usize,
    outside_sync:usize,outside_cpl:usize,outside_other:usize,outside_unset:usize,
}
#[derive(Clone,Default,Serialize)]
struct CoverageDto{
    full:bool,visible_dcim:usize,observed_dcim:usize,eligible_dcim:usize,settled_dcim:usize,removed_dcim:usize,non_dcim_visible:usize,
    outside_sync:usize,outside_cpl:usize,outside_other:usize,outside_unset:usize,
    bounded:bool,history_dcim:Option<usize>,history_unconfirmed_dcim:Option<usize>,years:Vec<CoverageYear>,
    source_unobserved:Option<UnobservedSource>,outside_other_detail:Option<OutsideOtherDetail>,
}
#[derive(Clone,Default,Serialize)]
struct OutsideOtherDetail{missing_filename:usize,mutations:usize,thumbnails:usize,metadata:usize,other_photodata:usize,other_root:usize}
#[derive(Clone,Default,Serialize)]
struct UnobservedSource{
    nested:usize,unsafe_path:usize,unsupported_type:usize,root_not_seen:usize,root_seen_path_unobserved:usize,root_unknown:usize,
    cloud_linked:usize,cloud_unlinked:usize,cloud_link_unknown:usize,
    // Raw private DB state (0..=8, other integer, missing/invalid).
    // No local availability semantics asserted for the current iOS version.
    cloud_state_as_stored:[usize;11],
}
#[derive(Default)]
struct SourceCoverage{
    hints:HashMap<i64,(crate::usb::DirectPathPolicy,Option<String>,ipixly_core::apple_metadata::CloudHint)>,
    root_entries:Option<std::collections::BTreeSet<String>>,
}
impl SourceCoverage{
    fn new(index:&PhotoIndex)->Self{
        let mut this=Self{root_entries:Some(Default::default()),..Default::default()};
        for a in index.assets().filter(|a|!a.excluded){
            let (policy,folder)=crate::usb::direct_path_policy(&a.path);
            this.hints.insert(a.row_id,(policy,folder.map(str::to_owned),index.cloud_hint(a.row_id)));
        }
        this
    }
    fn note_root(&mut self,entries:&[String]){
        if let Some(seen)=self.root_entries.as_mut(){
            seen.extend(entries.iter().cloned());
            if seen.len()>10_000{self.root_entries=None}
        }
    }
    fn finish(&self,rows:&HashMap<i64,(Option<i32>,u8)>)->Option<UnobservedSource>{
        use crate::usb::DirectPathPolicy::*;
        if self.hints.len()!=rows.len(){return None}
        let mut d=UnobservedSource::default();
        for (id,(_,flags)) in rows{
            if flags&OBSERVED!=0{continue}
            let (policy,folder,cloud)=self.hints.get(id)?;
            match policy{
                Nested=>d.nested+=1,Unsafe=>d.unsafe_path+=1,UnsupportedType=>d.unsupported_type+=1,
                Supported=>match (&self.root_entries,folder){
                    (Some(entries),Some(folder)) if entries.contains(folder)=>d.root_seen_path_unobserved+=1,
                    (Some(_),Some(_))=>d.root_not_seen+=1,_=>d.root_unknown+=1,
                }
            }
            match cloud.linked{Some(true)=>d.cloud_linked+=1,Some(false)=>d.cloud_unlinked+=1,None=>d.cloud_link_unknown+=1}
            let bucket=cloud.local_state.map(|n|if (0..=8).contains(&n){n as usize}else{9}).unwrap_or(10);
            d.cloud_state_as_stored[bucket]+=1;
        }
        Some(d)
    }
}
const OBSERVED:u8=1;
const ELIGIBLE:u8=2;
const SETTLED:u8=4;
const REMOVED:u8=8;
const HISTORY:u8=16; // process-local exact previous observation, not current source proof
struct CoverageTracker{
    rows:HashMap<i64,(Option<i32>,u8)>,
    years:BTreeMap<Option<i32>,CoverageYear>,
    summary:CoverageDto,
    source:SourceCoverage,
}
fn capture_year(second:Option<i64>)->Option<i32>{
    // Civil UTC conversion, including older scans with negative Unix dates.
    let z=second?.div_euclid(86400).checked_add(719468)?;
    let era=z.div_euclid(146097);let doe=z.rem_euclid(146097);
    let yoe=(doe-doe/1460+doe/36524-doe/146096)/365;
    let doy=doe-(365*yoe+yoe/4-yoe/100);
    let mp=(5*doy+2)/153;let y=yoe+era*400+i64::from(mp>=10);
    i32::try_from(y).ok().filter(|v|(1..=9999).contains(v))
}
impl CoverageTracker{
    fn new(index:&PhotoIndex)->Self{
        let total=index.counts().visible_db_rows;
        let mut rows=HashMap::new();let mut bounded=total<=COVERAGE_MAX;
        let mut years:BTreeMap<Option<i32>,CoverageYear>=BTreeMap::new();
        if bounded{
            for a in index.assets().filter(|a|!a.excluded){
                let year=capture_year(a.captured_unix_seconds);
                if rows.insert(a.row_id,(year,0)).is_some(){bounded=false;break}
                years.entry(year).or_insert_with(||CoverageYear{year,..Default::default()}).visible_dcim+=1;
            }
        }
        if !bounded{rows.clear();years.clear();}
        let mut summary=CoverageDto{bounded,visible_dcim:total,..Default::default()};
        for (&year,&count) in index.non_dcim_years(){
            summary.non_dcim_visible+=count;
            let y=years.entry(year).or_insert_with(||CoverageYear{year,..Default::default()});
            y.non_dcim_visible=count;
            if let Some(c)=index.non_dcim_classes().get(&year){
                y.outside_sync=c.sync;y.outside_cpl=c.cpl;y.outside_other=c.other;y.outside_unset=c.unset;
                summary.outside_sync+=c.sync;summary.outside_cpl+=c.cpl;summary.outside_other+=c.other;summary.outside_unset+=c.unset;
            }
        }
        let outside=index.other_source_detail();
        if outside.missing_filename+outside.mutations+outside.thumbnails+outside.metadata+outside.other_photodata+outside.other_root==summary.outside_other{
            summary.outside_other_detail=Some(OutsideOtherDetail{missing_filename:outside.missing_filename,mutations:outside.mutations,thumbnails:outside.thumbnails,metadata:outside.metadata,other_photodata:outside.other_photodata,other_root:outside.other_root});
        }
        let source=if bounded{SourceCoverage::new(index)}else{SourceCoverage::default()};
        Self{rows,years,summary,source}
    }
    fn mark(&mut self,id:i64,flags:u8){
        let Some(row)=self.rows.get_mut(&id)else{return};
        let Some(y)=self.years.get_mut(&row.0)else{return};
        // Historical presence is a separate overlap, not a current coverage
        // bucket. Decrement exactly once when this row is currently settled or
        // intentionally removed. Switching between those two is still resolved.
        if row.1&HISTORY!=0&&row.1&(SETTLED|REMOVED)==0&&flags&(SETTLED|REMOVED)!=0{
            if let Some(n)=self.summary.history_unconfirmed_dcim.as_mut(){*n=n.saturating_sub(1);}
        }
        // Current-success and intentional-removal classifications are mutually exclusive.
        if flags&SETTLED!=0&&row.1&REMOVED!=0{row.1&=!REMOVED;y.removed_dcim-=1;self.summary.removed_dcim-=1}
        if flags&REMOVED!=0&&row.1&SETTLED!=0{row.1&=!SETTLED;y.settled_dcim-=1;self.summary.settled_dcim-=1}
        let new=flags&!row.1;row.1|=flags;
        if new&OBSERVED!=0{y.observed_dcim+=1;self.summary.observed_dcim+=1;}
        if new&ELIGIBLE!=0{y.eligible_dcim+=1;self.summary.eligible_dcim+=1;}
        if new&SETTLED!=0{y.settled_dcim+=1;self.summary.settled_dcim+=1;}
        if new&REMOVED!=0{y.removed_dcim+=1;self.summary.removed_dcim+=1;}
    }
    // Metadata can refer to originals which are not yet present in AFC
    // (e.g. storage-optimized iPhone). A full *traversal* with no explicit
    // job errors is not enough to enter the six-hour recent-only shortcut.
    fn dcim_settled(&self)->bool{
        let d=&self.summary;
        d.bounded&&d.observed_dcim==d.visible_dcim&&d.eligible_dcim==d.visible_dcim&&d.settled_dcim.saturating_add(d.removed_dcim)==d.visible_dcim
    }
    /// Explicit full-check diagnostic: current exact primary path+UUID,
    /// verified done observation, current catalog SHA and present size.
    /// This is history, not proof of current source stat/bytes.
    fn history_count(&mut self,index:&PhotoIndex,jobs:&JobManager,catalog:&Catalog,store:&Store,device:&str){
        if !self.summary.bounded{return}
        self.summary.history_dcim=None;
        self.summary.history_unconfirmed_dcim=None;
        // Retire previous diagnostic atomically before attempting a replacement.
        for (_,flags) in self.rows.values_mut(){*flags&=!HISTORY;}
        let Ok(Some(history))=jobs.apple_verified_primary_history(device)else{return};
        let mut candidates:HashMap<i64,Option<(u64,String)>>=HashMap::new();
        for (path,uuid,size,sha) in history{
            let Some(asset)=index.classify(&path).filter(|a|!a.excluded&&a.path==path&&a.source_uuid.as_deref()==Some(uuid.as_str()))else{continue};
            let pair=(size,sha.to_ascii_lowercase());
            candidates.entry(asset.row_id).and_modify(|old|{if old.as_ref()!=Some(&pair){*old=None}}).or_insert(Some(pair));
        }
        if candidates.len()>20_000{return}
        let deadline=Instant::now()+Duration::from_secs(8);
        let mut confirmed=Vec::new();
        for (row,pair) in candidates{
            if Instant::now()>=deadline{return}
            let Some((size,sha))=pair else{continue};
            let Ok(Some(resource))=catalog.find_resource_by_hash(&sha)else{continue};
            if resource.size==size&&store.present_with_size(&resource.rel_path,size).unwrap_or(false){confirmed.push(row)}
        }
        // Publish only a completed bounded history pass. O(1) updates per
        // subsequent current-pass row; no additional catalog or filesystem reads.
        let mut unresolved=0;
        for row in &confirmed{
            if let Some((_,flags))=self.rows.get_mut(row){
                *flags|=HISTORY;
                if *flags&(SETTLED|REMOVED)==0{unresolved+=1;}
            }
        }
        self.summary.history_dcim=Some(confirmed.len());
        self.summary.history_unconfirmed_dcim=Some(unresolved);
    }
    fn snapshot(&self,full:bool)->CoverageDto{
        let mut d=self.summary.clone();
        d.full=full&&d.bounded;d.years=self.years.values().cloned().collect();
        if d.full{d.source_unobserved=self.source.finish(&self.rows);}
        d
    }
}
struct ScanCache {
    index: PhotoIndex,
    coverage:CoverageTracker,
    revision: lan::CatalogRevision,
    durable_revision: AppleScanRevision,
    // Independent age of the last coherent DB/WAL fingerprint, not last
    // successful original sync. Rehash on the next due full audit at 6h.
    snapshot_obtained:Instant,
    scope:[u8;32],
    generation:i64,
    page_dirty:bool,
    checkpoint_blocked:bool,
    refresh_required:bool,
    resumed_from_disk:bool,
    cursor: Option<UsbCursor>,
    priority_paths:VecDeque<String>,
    priority_active:bool,
    priority_attempts:u8,
    priority_done:HashMap<String,(u64,i64,Option<String>)>,
    late_novel:std::collections::HashSet<String>,
    // Exact priority checks that returned no eligible file in this current
    // authenticated pass. Retained across transient reconnect; reconstructed
    // from fresh recent metadata after process restart, not stored on disk.
    late_unseen:std::collections::HashSet<String>,
    late_retry_round:u8,
    pending: VecDeque<Candidate>,
    page_last: bool,
    complete: bool,
    last_full: Option<Instant>,
    // Last fresh, bounded, stable full *traversal*, regardless of missing
    // originals. Not a successful archive sync and never persisted as one.
    last_audit: Option<Instant>,
    // Bounded unresolved recent paths from the last actual full traversal;
    // rotated across short probes, removed only on ordinary verified settle.
    recent_pending:VecDeque<String>,
    recent_only: bool,
    counts: SyncCounts,
    refresh_metadata: bool,
}
struct Entry {
    due: Instant,
    phase: &'static str,
    detail: Option<&'static str>,
    queued: usize,
    counts: Option<SyncCounts>,
    coverage:Option<CoverageDto>,
    transfers:Option<Arc<ActiveTransfers>>,
    force: bool,
    cache: Option<ScanCache>,
    cancel: Option<watch::Sender<bool>>,
    active_archive: Option<PathBuf>,
    transport_failures:u8,
    connect_misses:u8,
    queue_control:String,
    drain:bool,
    discard_cache:bool,
    pass_active:bool,
    revision_only:bool,
    preview_intent:Option<PreviewIntent>,
    preview_check:Option<PreviewProbeDto>,
}
impl Entry {
    fn new() -> Self {
        Self {
            due: Instant::now() + ARRIVAL,
            phase: "waiting",
            detail: None,
            queued: 0,
            counts: None,
            coverage:None,
            transfers:None,
            force: false,
            cache: None,
            cancel: None,
            active_archive: None,
            transport_failures:0,
            connect_misses:0,
            queue_control:"running".into(),
            drain:false,discard_cache:false,pass_active:false,revision_only:false,preview_intent:None,preview_check:None,
        }
    }
}
struct ActiveTransfers{
    primary:Arc<lan::TransferMeter>,secondary:Option<Arc<lan::TransferMeter>>,
}
/// Clear the native ephemeral transfer on every path (including drop on
/// cancellation/error), without interfering with a newer generation.
struct MeterLease{auto:AutoState,token:String,meters:Arc<ActiveTransfers>}
impl MeterLease{
    fn start(auto:&AutoState,token:&str,size:u64,second:Option<u64>,active:bool)->Self{
        let meters=Arc::new(ActiveTransfers{primary:Arc::new(lan::TransferMeter::new(size,active)),
            secondary:second.map(|n|Arc::new(lan::TransferMeter::new(n,false)))});
        if let Ok(mut rt)=auto.inner.lock(){if let Some(e)=rt.entries.get_mut(token){e.transfers=Some(meters.clone());}}
        Self{auto:auto.clone(),token:token.to_owned(),meters}
    }
}
impl Drop for MeterLease{
    fn drop(&mut self){
        if let Ok(mut rt)=self.auto.inner.lock(){if let Some(e)=rt.entries.get_mut(&self.token){
            if e.transfers.as_ref().is_some_and(|m|Arc::ptr_eq(m,&self.meters)){e.transfers=None;}
        }}
    }
}
#[derive(Default)]
struct RuntimeState {
    entries: HashMap<String, Entry>,
    setup_needed: bool,
    writers_waiting: HashMap<PathBuf, usize>,
}
#[derive(Clone, Default)]
pub(crate) struct AutoState {
    inner: Arc<Mutex<RuntimeState>>,
    stop: Arc<AtomicBool>,
    enrolling: Arc<AtomicBool>,
    suspended: Arc<AtomicBool>,
    wake: Arc<Notify>,
}
/// Prevent a new background job while a native archive switch/installer is
/// in progress. Dropping the guard resumes scheduling, not device enrollment.
pub(crate) struct Inhibit(Arc<AtomicBool>);
impl Drop for Inhibit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
impl AutoState {
    pub(crate) fn busy(&self) -> bool {
        self.enrolling.load(Ordering::Acquire)
            || self
                .inner
                .lock()
                .map(|g| g.entries.values().any(|e| e.cancel.is_some()))
                .unwrap_or(true)
    }
    pub(crate) fn inhibit_if_idle(&self) -> Result<Inhibit, String> {
        let g = self.inner.lock().map_err(|_| "Автоимпорт недоступен")?;
        if self.enrolling.load(Ordering::Acquire)
            || g.entries.values().any(|e| e.cancel.is_some())
            || self.suspended.swap(true, Ordering::AcqRel)
        {
            return Err("Дождитесь завершения автоимпорта iPhone".into());
        }
        Ok(Inhibit(self.suspended.clone()))
    }
    /// A manual writer waits for the next safe file boundary rather than
    /// forcing the phone transfer to abort or waiting through a full backlog.
    pub(crate) fn yield_for_writer(&self, archive: &Path) -> Result<ArchiveWriterYield, String> {
        let mut state = self.inner.lock().map_err(|_| "Состояние недоступно")?;
        *state.writers_waiting.entry(archive.to_owned()).or_default() += 1;
        Ok(ArchiveWriterYield { auto: self.clone(), archive: archive.to_owned() })
    }

    #[cfg(test)]
    pub(crate) fn writer_waiting(&self, archive: &Path) -> bool {
        self.inner.lock().unwrap().writers_waiting.contains_key(archive)
    }
    pub(crate) fn inhibit_switch(
        &self,
        old: Option<&Path>,
        target: &Path,
    ) -> Result<Inhibit, String> {
        let g = self.inner.lock().map_err(|_| "Автоимпорт недоступен")?;
        if self.suspended.swap(true, Ordering::AcqRel) {
            return Err("Дождитесь завершения предыдущего действия".into());
        }
        for e in g.entries.values() {
            if e.active_archive
                .as_deref()
                .is_some_and(|p| p == target || old == Some(p))
            {
                if let Some(s) = &e.cancel {
                    s.send_replace(true);
                }
            }
        }
        Ok(Inhibit(self.suspended.clone()))
    }
    pub(crate) fn active_for_switch(&self, old: Option<&Path>, target: &Path) -> bool {
        self.inner
            .lock()
            .map(|g| {
                g.entries.values().any(|e| {
                    e.cancel.is_some()
                        && e.active_archive
                            .as_deref()
                            .is_some_and(|p| p == target || old == Some(p))
                })
            })
            .unwrap_or(true)
    }
    pub(crate) fn inhibit_close(&self) -> Result<Inhibit, String> {
        let g = self.inner.lock().map_err(|_| "Автоимпорт недоступен")?;
        if self.suspended.swap(true, Ordering::AcqRel) {
            return Err("Дождитесь завершения предыдущего действия".into());
        }
        for e in g.entries.values() {
            if let Some(s) = &e.cancel {
                s.send_replace(true);
            }
        }
        Ok(Inhibit(self.suspended.clone()))
    }
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake.notify_one();
        if let Ok(g) = self.inner.lock() {
            for e in g.entries.values() {
                if let Some(s) = &e.cancel {
                    s.send_replace(true);
                }
            }
        }
    }
}
pub(crate) struct ArchiveWriterYield {
    auto: AutoState,
    archive: PathBuf,
}
impl Drop for ArchiveWriterYield {
    fn drop(&mut self) {
        if let Ok(mut state) = self.auto.inner.lock() {
            if let Some(count) = state.writers_waiting.get_mut(&self.archive) {
                *count -= 1;
                if *count == 0 { state.writers_waiting.remove(&self.archive); }
            }
        }
        self.auto.wake.notify_one();
    }
}

struct EnrollGuard(Arc<AtomicBool>);
impl Drop for EnrollGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
fn main_only(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("Настройка доступна только в главном окне".into())
    }
}
fn registry_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(commands::installation_data(app)?.join("apple-archive-bindings.db"))
}
fn read_records(app: &AppHandle) -> Result<Vec<BindingRecord>, String> {
    let p = registry_path(app)?;
    if !p.exists() {
        return Ok(Vec::new());
    }
    Registry::open(&p)
        .map_err(|_| "Настройки синхронизации недоступны".to_string())?
        .records()
        .map_err(|_| "Настройки синхронизации недоступны".into())
}
fn network_key(lan: &LanInterface) -> Option<[u8; 32]> {
    let (adapter, profile) = lan.network_identity();
    if adapter.is_empty() || profile.is_empty() {
        return None;
    }
    let mut h = Sha256::new();
    h.update(b"iPixly private network v1\0");
    h.update((adapter.len() as u64).to_le_bytes());
    h.update(adapter.as_bytes());
    h.update(profile.as_bytes());
    Some(h.finalize().into())
}
fn select_lan(ip: Option<&str>) -> Result<LanInterface, String> {
    let mut rows = discovery::local_interfaces()?
        .into_iter()
        .filter(|r| ip.is_none_or(|s| r.ip.to_string() == s) && network_key(r).is_some());
    let one = rows.next().ok_or("Подключите ПК к домашней сети")?;
    if rows.next().is_some() {
        return Err("Выберите домашнюю сеть".into());
    }
    Ok(one)
}
fn bound_lan(key: [u8; 32]) -> Result<LanInterface, String> {
    bound_lan_from(discovery::local_interfaces()?,key)
}
fn bound_lan_from(rows:Vec<LanInterface>,key:[u8;32])->Result<LanInterface,String>{
    let mut rows=rows.into_iter().filter(|r|network_key(r)==Some(key));
    let one = rows.next().ok_or("Ожидаем домашнюю сеть")?;
    if rows.next().is_some() {
        return Err("Домашняя сеть изменилась".into());
    }
    Ok(one)
}
// Native cloud roster bridge. Wi-Fi *transfer* enable/pause is independent of
// the trusted pairing/network relationship; never auto-enroll or discover a
// different network/device to recover a cloud run.
#[cfg(feature="experimental-cloud-phone-roster")]
fn cloud_phone_record(records:Vec<BindingRecord>,binding:&str,root:&Path)->Result<BindingRecord,String>{
    let mut candidates=records.into_iter().filter(|r|r.token==binding);
    let record=candidates.next().ok_or("Привязанный iPhone недоступен")?;
    if candidates.next().is_some()||record.archive!=root||record.network_key.is_none(){return Err("Привязка iPhone изменилась".into())}
    Ok(record)
}
#[cfg(feature="experimental-cloud-phone-roster")]
fn same_cloud_phone_record(a:&BindingRecord,b:&BindingRecord)->bool{
    a.token==b.token&&a.archive==b.archive&&a.network_key==b.network_key&&a.device.device_id()==b.device.device_id()
        &&a.device.certificate_pin()==b.device.certificate_pin()&&a.device.bonjour_service()==b.device.bonjour_service()
}
#[cfg(feature="experimental-cloud-phone-roster")]
fn current_cloud_roster_archive(install: &Path, archive: &ArchiveGuard, meta: &Path) -> bool {
    ArchiveGuard::open(archive.root()).is_ok_and(|current| current.same_physical_root(archive))
        && ipixly_core::metadata::existing_install_metadata(archive.root(), install).is_ok_and(|current| current == meta)
}
#[cfg(feature="experimental-cloud-phone-roster")]
async fn drive_cloud_phone_roster<T>(sender:&watch::Sender<bool>,operation:impl std::future::Future<Output=T>,mut cancelled:impl FnMut()->bool)->T{
    if cancelled(){sender.send_replace(true);}
    tokio::pin!(operation);
    loop{
        tokio::select!{biased;
            result=&mut operation=>break result,
            _=tokio::time::sleep(Duration::from_millis(200))=>{if cancelled(){sender.send_replace(true);}}
        }
    }
}
/// Explicit native worker only. Caller owns its cloud operation and existing
/// archive writer coordination; no duplicate inhibit/gate acquisition here.
/// Keep the exact physical archive guard and native registry alive through
/// acquisition. No live AppState mutex crosses an async await, and a cancelled
/// provider operation signals the existing AFC cancellation channel.
#[cfg(feature="experimental-cloud-phone-roster")]
pub(crate) fn acquire_cloud_phone_roster(
    app:&AppHandle,binding:&str,expected_scope:[u8;32],expected_epoch:u64,
    registry:&Registry,archive:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager,
    ctx:ipixly_core::apple_metadata::CloudCommitmentContext,mut cancelled:impl FnMut()->bool,
)->Result<lan::BoundCloudRoster,String>{
    let data=commands::installation_data(app)?;
    let meta=ipixly_core::metadata::existing_install_metadata(archive.root(),&data).map_err(|_|"Каталог архива недоступен")?;
    if cancelled()||!current_cloud_roster_archive(&data,archive,&meta){return Err("Операция iCloud остановлена".into())}
    let record=cloud_phone_record(registry.records().map_err(binding_error)?,binding,archive.root())?;
    if registry.cloud_linked_scope(&record.device,archive,catalog,jobs).ok()!=Some((expected_scope,expected_epoch)){
        return Err("Привязка iPhone изменилась".into())
    }
    let net=bound_lan(record.network_key.ok_or("Требуется настройка домашней сети")?)?;
    let trusted=lan::TrustedLan::from_verified_adapter(net.ip,net.prefix,true).map_err(|_|"Ожидаем домашнюю сеть")?;
    if cancelled(){return Err("Операция iCloud остановлена".into())}
    let (sender,cancel)=lan::Cancel::channel();
    let result=crate::usb::runtime()?.block_on(async{
        let operation=async{
            let enrolled=lan::Enrollment::from_authorized_binding(record.device.device_id(),record.device.bonjour_service(),record.device.certificate_pin(),trusted,true,&cancel)
                .await.map_err(|_|"Ожидаем доверенный iPhone")?;
            lan::confirm_detached(&enrolled,&cancel).await.map_err(|_|"Ожидаем iPhone по Wi-Fi без USB")?;
            lan::acquire_bound_cloud_roster(&enrolled,&record.device,registry,archive,catalog,jobs,ctx,&cancel)
                .await.map_err(|_|"Не удалось получить актуальный список iPhone")
        };
        drive_cloud_phone_roster(&sender,operation,||cancelled()||!current_cloud_roster_archive(&data,archive,&meta)).await
    })?;
    if cancelled()||*sender.borrow()||!current_cloud_roster_archive(&data,archive,&meta){return Err("Операция iCloud остановлена".into())}
    let current=cloud_phone_record(registry.records().map_err(binding_error)?,binding,archive.root())?;
    if !same_cloud_phone_record(&record,&current)||registry.cloud_linked_scope(&current.device,archive,catalog,jobs).ok()!=Some((expected_scope,expected_epoch)){
        return Err("Привязка iPhone изменилась".into())
    }
    Ok(result)
}
// Resolve identity before offering a network or asking to change a setting.
fn enrollment_binding<'a>(records:&'a [BindingRecord], root:&Path, udid:&str, repair_id:Option<&str>)->Result<Option<&'a BindingRecord>,String>{
    let mut by_device=records.iter().filter(|r|r.device.device_id()==udid);
    let device=by_device.next();
    let mut by_archive=records.iter().filter(|r|r.archive==root);
    let archive=by_archive.next();
    if by_device.next().is_some()||by_archive.next().is_some(){return Err("Не удалось однозначно определить привязку устройства.".into())}
    if repair_id.is_some_and(|id|device.is_none_or(|d|d.token!=id)){return Err("Подключён другой iPhone или iPad. Для восстановления подключите устройство из выбранной карточки.".into())}
    if device.is_some_and(|d|d.archive!=root){return Err(binding_error("device_already_bound_to_other_archive"))}
    if archive.is_some_and(|a|a.device.device_id()!=udid){return Err(binding_error("archive_reserved_for_other_device"))}
    Ok(device)
}
fn same_enrollment_binding(a:Option<&BindingRecord>,b:Option<&BindingRecord>)->bool{
    match (a,b){
        (None,None)=>true,
        (Some(a),Some(b))=>a.token==b.token&&a.archive==b.archive&&a.network_key==b.network_key&&a.device.device_id()==b.device.device_id()
            &&a.device.certificate_pin()==b.device.certificate_pin()&&a.device.bonjour_service()==b.device.bonjour_service(),
        _=>false,
    }
}
fn enrollment_network(existing:Option<&BindingRecord>, requested:Option<&str>)->Result<LanInterface,String>{
    if let Some(old)=existing{
        let key=old.network_key.ok_or("Прежняя доверенная сеть для устройства не сохранена.")?;
        let previous=bound_lan(key)?;
        if requested.is_some_and(|ip|ip!=previous.ip.to_string()){return Err("Для восстановления нужна прежняя доверенная сеть этого устройства.".into())}
        Ok(previous)
    }else{select_lan(requested)}
}
async fn approved_enrollment_usb(selection:Option<&crate::usb_session::WifiSelection>)->Result<ApprovedDevice,String>{
    if let Some(s)=selection{
        let approved=ApprovedDevice::from_existing_trusted_usb_selection(&s.device,true).map_err(enroll_error)?;
        wifi_apple_probe::confirm_selected_usb(&approved).await.map_err(enroll_error)?;
        Ok(approved)
    }else{
        wifi_apple_probe::unique_approved_usb().await.map_err(enroll_error)
    }
}
pub(crate) fn enrollment_interfaces(app:&AppHandle,repair_id:Option<&str>)->Result<Vec<LanInterface>,String>{
    let state=app.state::<Mutex<AppState>>();
    let sessions=app.state::<UsbSessionState>();
    let (root,selection)={let s=state.lock().map_err(|_|"Медиатека недоступна")?;
        let root=s.archive.as_ref().map(|a|a.root.clone()).ok_or("Сначала выберите архив")?;
        let worker=s.importer.as_ref().ok_or("Архив недоступен")?;
        (root,sessions.wifi_setup_selection(worker))};
    let approved=crate::usb::runtime()?.block_on(approved_enrollment_usb(selection.as_ref()))?;
    let rows=read_records(app)?;
    if let Some(old)=enrollment_binding(&rows,&root,approved.udid(),repair_id)?{
        return enrollment_network(Some(old),None).map(|v|vec![v]);
    }
    Ok(discovery::local_interfaces()?.into_iter().filter(|v|network_key(v).is_some()).collect())
}
fn status(app: &AppHandle, auto: &AutoState) -> StatusDto {
    let records = match read_records(app) {
        Ok(r) => r,
        Err(e) => {
            return StatusDto {
                devices: vec![],
                can_enroll: false,
                available: false,
                reason: Some(e),
            };
        }
    };
    let can_enroll = app
        .state::<Mutex<AppState>>()
        .lock()
        .ok()
        .is_some_and(|s| s.archive.is_some() && s.importer.is_some())
        && !auto.enrolling.load(Ordering::Acquire);
    let rt = auto.inner.lock().ok();
    let setup = rt.as_ref().is_some_and(|g| g.setup_needed);
    let devices = records
        .into_iter()
        .map(|r| {
            let e = rt.as_ref().and_then(|g| g.entries.get(&r.token));
            let control=r.queue_control.as_str();
            let draining=e.is_some_and(|v|v.cancel.is_some()&&v.drain);
            let phase = if !r.enabled {
                "paused"
            } else if draining { "pausing" } else if control!="running" {control} else {
                e.map(|v| v.phase).unwrap_or("waiting")
            };
            CardDto {
                id: r.token,
                label: r.label,
                archive: r.archive.to_string_lossy().into_owned(),
                enabled: r.enabled,
                queue_control:control.to_owned(),
                pause_pending:draining,
                pass_active:r.enabled&&e.is_some_and(|v|v.pass_active),
                revision_only:e.is_some_and(|v|v.revision_only),
                phase: phase.into(),
                detail: if !r.enabled || control!="running" || draining {
                    None
                } else {
                    e.and_then(|v| v.detail).map(str::to_owned)
                },
                last_sync: r.last_sync,
                queued: e.map(|v| v.queued).unwrap_or(0),
                active: e.is_some_and(|v| v.cancel.is_some()),
                counts: e.and_then(|v| v.counts),
                coverage:e.and_then(|v|v.coverage.clone()),
                preview_check_available:cfg!(feature="experimental-apple-preview-only")&&r.enabled&&control=="running"&&e.is_some_and(preview_check_allowed),
                preview_check:e.and_then(|v|if v.preview_intent.as_ref().is_some_and(|i|Instant::now()>=i.expires){Some(PreviewProbeDto::unavailable())}else{v.preview_check}),
                current_transfer:if r.enabled&&(phase=="syncing"||draining){e.and_then(|v|v.transfers.as_ref()).and_then(|m|m.primary.snapshot())}else{None},
                secondary_transfer:if r.enabled&&(phase=="syncing"||draining){e.and_then(|v|v.transfers.as_ref()).and_then(|m|m.secondary.as_ref()).and_then(|m|m.snapshot())}else{None},
            }
        })
        .collect();
    StatusDto {
        devices,
        can_enroll,
        available: !setup,
        reason: setup.then(|| "Установите Apple Devices и подключите iPhone кабелем".into()),
    }
}
#[tauri::command]
pub(crate) fn apple_auto_status(
    app: AppHandle,
    window: WebviewWindow,
    auto: State<'_, AutoState>,
) -> Result<StatusDto, String> {
    main_only(&window)?;
    Ok(status(&app, &auto))
}
#[tauri::command]
pub(crate) fn apple_auto_open_setup(
    window: WebviewWindow,
    auto: State<'_, AutoState>,
) -> Result<(), String> {
    main_only(&window)?;
    let base = std::env::var_os("SystemRoot").ok_or("Windows не найден")?;
    std::process::Command::new(PathBuf::from(base).join("explorer.exe"))
        .arg("https://support.apple.com/en-ca/118290")
        .spawn()
        .map_err(|_| "Не удалось открыть инструкцию Apple")?;
    if let Ok(mut g) = auto.inner.lock() {
        g.setup_needed = false;
    }
    Ok(())
}
#[tauri::command]
pub(crate) async fn apple_auto_enroll(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Mutex<AppState>>,
    sessions: State<'_, UsbSessionState>,
    auto: State<'_, AutoState>,
    lan_ip: Option<String>,
    repair_id: Option<String>,
) -> Result<StatusDto, String> {
    main_only(&window)?;
    if auto.suspended.load(Ordering::Acquire) || auto.enrolling.swap(true, Ordering::AcqRel) {
        return Err("Подключение уже настраивается".into());
    }
    let _enrolling = EnrollGuard(auto.enrolling.clone());
    let (root, meta, worker, selection) = {
        let s = state.lock().map_err(|_| "Медиатека недоступна")?;
        let a = s.archive.as_ref().ok_or("Сначала выберите архив")?;
        let w = s.importer.as_ref().ok_or("Архив недоступен")?.clone();
        (
            a.root.clone(),
            a.meta.clone(),
            w.clone(),
            sessions.wifi_setup_selection(&w),
        )
    };
    let pre_selection=selection.clone();
    let pre_approved=tauri::async_runtime::spawn_blocking(move||{
        crate::usb::runtime()?.block_on(approved_enrollment_usb(pre_selection.as_ref()))
    }).await.map_err(|_|"Не удалось проверить USB-подключение")??;
    let records=read_records(&app)?;
    let existing=enrollment_binding(&records,&root,pre_approved.udid(),repair_id.as_deref())?;
    let requested=lan_ip.as_deref().filter(|s|!s.is_empty());
    let actual=enrollment_network(existing,requested)?;
    let previous_binding=existing.cloned();
    let key = network_key(&actual).ok_or("Домашняя сеть недоступна")?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let msg = format!(
        "Фото и видео будут автоматически копироваться по домашнему Wi-Fi в ваш архив:\n{}\n\nОригиналы останутся на iPhone или iPad. Автоимпорт можно выключить в любой момент.\n\nРазблокируйте устройство, подключите по USB и при необходимости подтвердите доверие. Разрешить iPixly включить или восстановить на этом устройстве показ по Wi-Fi, если он выключен?",
        root.display()
    );
    app.dialog()
        .message(msg)
        .title("Подключение iPhone / iPad")
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom("Подключить".into(),"Не сейчас".into()))
        .parent(&window)
        .show(move |ok| {
            let _ = tx.send(ok);
        });
    if !tokio::time::timeout(Duration::from_secs(90), rx)
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or(false)
    {
        return Err("Подключение отменено".into());
    }
    {
        let s = state.lock().map_err(|_| "Медиатека недоступна")?;
        if !s.importer.as_ref().is_some_and(|w| Arc::ptr_eq(w, &worker))
            || s.archive
                .as_ref()
                .is_none_or(|a| a.root != root || a.meta != meta)
        {
            return Err("Архив изменился. Повторите настройку".into());
        }
    }
    let data = commands::installation_data(&app)?;
    let reg_path = registry_path(&app)?;
    let writer_yield = auto.yield_for_writer(&root)?;
    let priority = sessions.prioritize_wifi_setup(pre_approved.udid())?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _writer_yield = writer_yield;
        let _io = priority.lock()?;
        let _gate = worker
            .gate
            .try_lock()
            .map_err(|_| "Дождитесь завершения текущего файла")?;
        if worker.stop.load(Ordering::Acquire)
            || selection
                .as_ref()
                .is_some_and(|s| s.replaced.load(Ordering::Acquire))
        {
            return Err("Архив или iPhone изменился".to_string());
        }
        let guard = ArchiveGuard::open(&root).map_err(binding_error)?;
        let checked = ipixly_core::metadata::existing_install_metadata(guard.root(), &data)
            .map_err(|_| "Каталог архива недоступен")?;
        if checked != meta {
            return Err("Архив изменился".into());
        }
        let catalog =
            Catalog::open(&meta.join("catalog.db")).map_err(|_| "Каталог архива недоступен")?;
        let jobs = JobManager::open(&meta.join("queue.db")).map_err(|_| "Очередь недоступна")?;
        let fresh =
            discovery::select_interface(actual.ip).map_err(|_| "Домашняя сеть изменилась")?;
        if fresh != actual {
            return Err("Домашняя сеть изменилась".into());
        }
        let trusted = lan::TrustedLan::from_verified_adapter(actual.ip, actual.prefix, true)
            .map_err(|_| "Домашняя сеть недоступна")?;
        let mut reg = Registry::open(&reg_path).map_err(binding_error)?;
        let records = reg.records().map_err(binding_error)?;
        let rt = crate::usb::runtime()?;
        let (enrollment, previous) = rt.block_on(async {
            let (_sender, cancel) = lan::Cancel::channel();
            let approved=approved_enrollment_usb(selection.as_ref()).await?;
            if approved.udid()!=pre_approved.udid(){return Err("Подключённое USB-устройство изменилось. Повторите настройку.".into())}
            let existing=enrollment_binding(&records,guard.root(),approved.udid(),repair_id.as_deref())?;
            if !same_enrollment_binding(previous_binding.as_ref(),existing){return Err("Привязка изменилась. Повторите настройку.".into())}
            let enrollment=if let Some(old)=existing {
                if old.archive!=guard.root() || old.network_key!=Some(key) || old.device.device_id()!=approved.udid(){
                    return Err(binding_error("device_trust_changed_reenrollment_required"));
                }
                // Verify the exact persisted physical archive, catalog and binding
                // before permitting the owner-approved device setting write.
                // Reusing the old locator is a checked no-op CAS (no registry changes).
                reg.refresh_bonjour(old,&old.device,&guard,&catalog,&jobs,key).map_err(binding_error)?;
                lan::repair_existing_after_consent(&approved,old.device.device_id(),old.device.certificate_pin(),trusted,&cancel).await
            }else{
                lan::enroll_for_auto(&approved,trusted,&cancel).await
            }.map_err(enroll_error)?;
            Ok::<_,String>((enrollment,existing.cloned()))
        })?;
        if worker.stop.load(Ordering::Acquire)
            || selection
                .as_ref()
                .is_some_and(|s| s.replaced.load(Ordering::Acquire))
        {
            return Err("Архив или iPhone изменился".into());
        }
        let device = Enrollment::from_verified_usb(
            enrollment.udid(),
            enrollment.certificate_sha256(),
            &enrollment.bonjour_full_service_name(),
        )
        .map_err(binding_error)?;
        if let Some(old)=previous {
            reg.refresh_bonjour(&old,&device,&guard,&catalog,&jobs,key).map_err(binding_error)?;
            // Even if Bonjour stays unchanged, the device flag may have been
            // restored. Promptly recheck the network, without resuming a paused pass.
            Ok::<Option<String>,String>(Some(old.token))
        }else{
            reg.bind_named(&device,&guard,&catalog,&jobs,enrollment.label(),key).map_err(binding_error)?;
            Ok(None)
        }
    })
    .await
    .map_err(|_| "Не удалось настроить подключение")?;
    match result {
        Ok(repaired) => {
            if let Ok(mut r) = auto.inner.lock() {
                r.setup_needed = false;
                if let Some(id)=repaired {
                    if let Some(e)=r.entries.get_mut(&id) {
                        e.cache=None;e.counts=None;e.coverage=None;e.queued=0;e.transfers=None;
                        e.transport_failures=0;e.connect_misses=0;e.force=true;e.due=Instant::now();
                        if e.queue_control=="running" {e.phase="waiting";e.detail=Some("Подключение обновлено. Отсоедините USB.");}
                    }
                }
            }
            Ok(status(&app, &auto))
        }
        Err(e) => {
            if e.contains("Apple Devices") {
                if let Ok(mut r) = auto.inner.lock() {
                    r.setup_needed = true;
                }
            }
            Err(e)
        }
    }
}
fn binding_error(e: &str) -> String {
    match e {
        "archive_reserved_for_other_device" | "archive_contains_another_apple_device" => {
            "Выбранный архив уже привязан к другому устройству. Выберите отдельный архив."
        }
        "device_already_bound_to_other_archive" => "Это устройство уже привязано к другому архиву. Выберите прежний архив, указанный в его карточке.",
        "device_trust_changed_reenrollment_required" => {
            "Доверие к iPhone изменилось. Подключите телефон кабелем."
        }
        "autoimport_disabled" => "Синхронизация выключена",
        _ => "Архив или настройки подключения недоступны",
    }
    .into()
}
fn enroll_error(e: &str) -> String {
    if e == "Selected iPhone is not connected by cable" {
        return "Выбранное ранее устройство отключено. На вкладке USB выберите подключённый iPhone или iPad и повторите.".into();
    }
    if e == "Connect iPhone using USB" {
        return "Устройство не найдено по USB. Подключите разблокированный iPhone или iPad.".into();
    }
    if e.contains("No existing Apple trust record") {
        return "Нет сохранённого доверия к этому устройству. Разблокируйте его и подтвердите доверие к компьютеру через USB.".into();
    }
    if e == "Apple pair identity changed" {
        return "Доверие к этому устройству изменилось. Прежняя привязка сохранена; подтвердите доверие по USB.".into();
    }
    if e.contains("daemon")
        || e.contains("usbmux")
        || e.contains("Apple Devices")
    {
        "Нужен официальный Apple Devices и доверенное USB-подключение".into()
    } else if e.contains("Select one") || e.contains("Ambiguous") {
        "Подключите один iPhone или выберите нужный на вкладке USB".into()
    } else if e == "Apple USB session refused" {
        "iPhone отклонил открытие USB-сеанса Apple. Проверьте, что телефон разблокирован и доступен в Apple Devices.".into()
    } else if matches!(e, "Apple USB identity refused" | "Apple USB product lookup refused") {
        "USB-сеанс открыт, но iPhone отказал в чтении данных для подключения. Оставьте телефон разблокированным и повторите.".into()
    } else if matches!(e, "Apple Wi-Fi status refused" | "Apple Wi-Fi capability refused" | "Apple Wi-Fi readback refused") {
        "iPhone отказал в чтении параметров Wi-Fi по USB. Проверьте показ устройства по Wi-Fi в Apple Devices.".into()
    } else if e == "Apple Bonjour lookup refused" {
        "iPhone отказал в чтении сетевого имени по USB. Проверьте показ устройства по Wi-Fi в Apple Devices.".into()
    } else if e == "Apple Wi-Fi unsupported" {
        "Устройство не подтвердило поддержку подключения по Wi-Fi.".into()
    } else if matches!(e,"Apple Wi-Fi disabled"|"Apple Wi-Fi setting refused"|"Apple Wi-Fi setting not retained"|"Apple Wi-Fi setting unavailable") {
        "Не удалось подтвердить включение Wi-Fi на устройстве. Оставьте USB, откройте Apple Devices, включите показ по Wi-Fi, нажмите «Применить» и повторите.".into()
    } else if e == "Apple Bonjour identity invalid" {
        "Wi-Fi включён, но устройство не сообщило корректное сетевое имя. Проверьте домашнюю сеть и повторите с USB.".into()
    } else if e.contains("rejected") {
        "Устройство отклонило запрос. Разблокируйте его, проверьте доверие и повторите с USB.".into()
    } else {
        "Подключите и разблокируйте iPhone по USB, подтвердите доверие".into()
    }
}
#[tauri::command]
pub(crate) fn apple_auto_set_enabled(
    app: AppHandle,
    window: WebviewWindow,
    auto: State<'_, AutoState>,
    id: String,
    enabled: bool,
) -> Result<StatusDto, String> {
    main_only(&window)?;
    let p = registry_path(&app)?;
    if !p.exists() {
        return Err("iPhone не найден".into());
    }
    let reg = Registry::open(&p).map_err(binding_error)?;
    reg.set_enabled_token(&id, enabled).map_err(binding_error)?;
    let control=reg.records().map_err(binding_error)?.into_iter().find(|r|r.token==id).ok_or("iPhone не найден")?.queue_control;
    if let Ok(mut g) = auto.inner.lock() {
        let e = g.entries.entry(id).or_insert_with(Entry::new);
        e.queue_control=control;
        if !enabled {
            if let Some(s) = &e.cancel {
                s.send_replace(true);
            }
            e.phase = "paused";
            e.cache = None;
            e.transfers=None;
            e.queued = 0;
            e.counts = None;
            e.coverage=None;e.preview_intent=None;e.preview_check=None;
        } else {
            e.phase = "waiting";
            e.detail = None;
            e.due = Instant::now() + ARRIVAL;
        }
    }
    Ok(status(&app, &auto))
}
#[tauri::command]
pub(crate) fn apple_auto_sync_now(
    app: AppHandle,
    window: WebviewWindow,
    auto: State<'_, AutoState>,
    id: String,
    preview_check:Option<bool>,
) -> Result<StatusDto, String> {
    main_only(&window)?;
    if !read_records(&app)?
        .iter()
        .any(|r| r.token == id && r.enabled)
    {
        return Err("Включите синхронизацию для этого iPhone".into());
    }
    if preview_check==Some(true){
        // This does not resume a paused/cancelled device or create a new binding.
        if !read_records(&app)?.iter().any(|r|r.token==id&&r.enabled&&r.queue_control=="running"){
            return Err("Сначала возобновите синхронизацию iPhone.".into())
        }
        let mut g=auto.inner.lock().map_err(|_|"Синхронизация недоступна")?;
        if auto.suspended.load(Ordering::Acquire)||auto.enrolling.load(Ordering::Acquire)||
            !g.entries.get_mut(&id).is_some_and(arm_preview_check){
            return Err("Нужна свежая завершённая сверка iPhone.".into())
        }
        drop(g);
        auto.wake.notify_one();
        return Ok(status(&app,&auto))
    }
    change_control(&app,&auto,&id,"running")?;
    if let Ok(mut g) = auto.inner.lock() {
        let e = g.entries.entry(id).or_insert_with(Entry::new);
        clear_preview_intent(e);e.preview_check=None;
        e.force=true;
        if e.cancel.is_none() {
            e.due = Instant::now();
            e.phase = "waiting";
            e.detail = Some("Проверка поставлена в очередь");
        }
    }
    auto.wake.notify_one();
    Ok(status(&app, &auto))
}

fn preview_check_allowed(e:&Entry)->bool{
    e.cancel.is_none()&&!e.pass_active&&!e.drain&&e.queue_control=="running"&&e.preview_intent.as_ref().is_none_or(|i|Instant::now()>=i.expires)&&
    e.cache.as_ref().is_some_and(|c|c.complete&&!c.recent_only&&!c.resumed_from_disk&&c.coverage.summary.bounded&&c.coverage.summary.visible_dcim>c.coverage.summary.observed_dcim)
}
fn arm_preview_check(e:&mut Entry)->bool{
    if !cfg!(feature="experimental-apple-preview-only")||!preview_check_allowed(e){return false}
    let Some(c)=e.cache.as_ref()else{return false};
    e.preview_intent=Some(PreviewIntent{scope:c.scope,generation:c.generation,expires:Instant::now()+Duration::from_secs(600)});
    e.preview_check=Some(PreviewProbeDto::pending());e.force=true;e.due=Instant::now();true
}
fn clear_preview_intent(e:&mut Entry){
    if e.preview_intent.take().is_some()||e.preview_check.is_some_and(|v|v.phase=="pending"){e.preview_check=Some(PreviewProbeDto::unavailable());}
}
fn apply_control(e:&mut Entry,control:&str){
    e.queue_control=control.to_owned();
    if control!="running"{
        clear_preview_intent(e);
        if e.cancel.is_some(){e.drain=true;}else{e.phase=if control=="cancelled"{"cancelled"}else{"paused"};e.pass_active=false;}
        if control=="cancelled"{e.discard_cache=true;if e.cancel.is_none(){e.cache=None;e.counts=None;e.coverage=None;e.queued=0;e.discard_cache=false;}}
    }else{
        e.due=Instant::now();
        if e.cancel.is_none(){e.phase="waiting";e.detail=None;e.pass_active=false;}
    }
}
fn change_control(app:&AppHandle,auto:&AutoState,id:&str,control:&str)->Result<(),String>{
    let mut g=auto.inner.lock().map_err(|_|"Состояние недоступно")?;
    let p=registry_path(app)?;
    if !p.exists(){return Err("iPhone не найден".into())}
    Registry::open(&p).map_err(binding_error)?.set_queue_control(id,control).map_err(binding_error)?;
    let e=g.entries.entry(id.to_owned()).or_insert_with(Entry::new);
    apply_control(e,control);Ok(())
}
#[tauri::command]
pub(crate) fn apple_auto_pause(app:AppHandle,window:WebviewWindow,auto:State<'_,AutoState>,id:String)->Result<StatusDto,String>{
    main_only(&window)?;change_control(&app,&auto,&id,"paused")?;Ok(status(&app,&auto))
}
#[tauri::command]
pub(crate) fn apple_auto_resume(app:AppHandle,window:WebviewWindow,auto:State<'_,AutoState>,id:String)->Result<StatusDto,String>{
    main_only(&window)?;
    change_control(&app, &auto, &id, "running")?;
    auto.wake.notify_one();
    Ok(status(&app, &auto))
}
#[tauri::command]
pub(crate) fn apple_auto_cancel_pass(app:AppHandle,window:WebviewWindow,auto:State<'_,AutoState>,id:String)->Result<StatusDto,String>{
    main_only(&window)?;change_control(&app,&auto,&id,"cancelled")?;Ok(status(&app,&auto))
}
fn boundary_held(auto:&AutoState,id:&str)->bool{
    if crate::mini::automatic_paused() { return true; }
    auto.inner.lock().map(|state| state.entries.get(id).is_some_and(|entry|
        entry.drain || entry.queue_control != "running" ||
        entry.active_archive.as_ref().is_some_and(|root| state.writers_waiting.contains_key(root))
    )).unwrap_or(true)
}
fn report(auto:&AutoState,id:&str,phase:&'static str,detail:Option<&'static str>){
    if let Ok(mut g)=auto.inner.lock(){if let Some(e)=g.entries.get_mut(id){
        e.phase=phase;e.detail=detail;
        // catalog_check follows a newly authenticated device/session.
        if phase=="catalog_check"{e.connect_misses=0}
    }}
}
fn report_progress(auto:&AutoState,id:&str,cache:&ScanCache){
    if let Ok(mut g)=auto.inner.lock(){if let Some(e)=g.entries.get_mut(id){
        e.queued=cache.pending.len();e.counts=Some(cache.counts);
        if !cache.recent_only || e.coverage.is_none(){e.coverage=Some(cache.coverage.snapshot(cache.complete&&!cache.recent_only&&!cache.resumed_from_disk));}
    }}
}
fn queue_paused(worker:Option<&ImporterHandle>,jobs:&JobManager)->bool{
    worker.is_some_and(|w|w.stop.load(Ordering::Acquire)||w.resetting.load(Ordering::Acquire))
        || jobs.cancellation_requested().unwrap_or(true)
}
fn failure_stage(phase:&str)->(&'static str,&'static str,Duration){
    match phase {
        "network_check"=>("network_wait","Подключите ПК к выбранной домашней сети.",Duration::from_secs(30)),
        "trust_check"=>("trust_wait","Проверьте доверие iPhone и Apple Devices.",WAIT),
        "usb_check"=>("usb_wait","Не подтверждено отключение USB. Проверьте кабель и Apple Devices.",Duration::from_secs(30)),
        "connecting"=>("phone_wait","iPhone недоступен по домашней сети. Повторим подключение.",Duration::from_secs(60)),
        "archive_check"=>("archive_error","Проверьте привязанный архив и подключение диска.",WAIT),
        "queue_paused"=>("queue_paused","Возобновите очередь для автопереноса.",Duration::from_secs(15)),
        "queue_check"=>("queue_busy","Архив занят другой операцией. Повторим после освобождения.",Duration::from_secs(15)),
        "catalog_check"|"metadata_read"=>("metadata_wait","Не удалось прочитать актуальную медиатеку iPhone. Повторим проверку.",Duration::from_secs(60)),
        "comparing"=>("archive_error","Не удалось сопоставить файл с журналом архива.",WAIT),
        "listing"=>("listing_wait","Список файлов не дочитан. Продолжим проверку.",Duration::from_secs(30)),
        "syncing"=>("transfer_wait","Файл не завершён. Повторим с проверкой исходника.",Duration::from_secs(30)),
        "saving"=>("archive_error","Файл не сохранён. Проверьте диск архива.",WAIT),
        _=>("error","Не удалось завершить проверку. Повторим попытку.",WAIT),
    }
}
/// Only expose fixed classifications; never forward arbitrary LAN errors,
/// device identifiers, certificates, addresses, or paths to the interface.
fn metadata_reason(error:&str)->Option<(&'static str,Duration)>{
    let (detail,delay)=match error {
        "Apple catalog unavailable"|"Apple metadata unavailable"|"Apple AFC unavailable"=>("iPhone пока не предоставляет каталог. Повторим проверку.",60),
        "Apple metadata read timed out"|"Apple metadata timed out"=>("Не успели загрузить каталог iPhone. Повторим проверку.",30),
        "Apple metadata changed during transfer"=>("iPhone обновляет медиатеку. Повторим после завершения.",60),
        "Apple metadata transfer incomplete"=>("Загрузка каталога прервалась. Повторим проверку.",30),
        "Apple metadata file is invalid"=>("Каталог iPhone пока не удалось проверить.",120),
        "Apple metadata exceeds local safety limits"=>("Каталог iPhone превышает безопасный размер.",300),
        "Apple metadata schema/snapshot unsupported"=>("Формат каталога этой версии iOS пока не удалось прочитать.",300),
        "Apple metadata scratch I/O failed"=>("Не удалось сохранить временный каталог на ПК. Проверьте свободное место.",120),
        _=>return None,
    };Some((detail,Duration::from_secs(delay)))
}
fn transport_reason(error:&str)->Option<&'static str>{
    Some(match error{
        "Disconnect the selected iPhone cable manually first"=>"iPhone подключён по USB. Для автопереноса нужен Wi-Fi.",
        "Apple Bonjour service absent"|"Apple Bonjour endpoint absent"=> "iPhone пока не найден в домашней сети.",
        "Apple Bonjour service ambiguous"|"Apple Bonjour endpoint ambiguous"|"Apple Bonjour source ambiguous"|"Apple Bonjour service invalid"|"Apple Bonjour endpoint invalid"=>"Не удалось однозначно найти iPhone в домашней сети.",
        "Apple LAN device already connected"=> "На этом устройстве завершается передача по другому подключению.",
        "Apple LAN connect failed"=>"iPhone найден, но сетевое соединение не установлено.",
        "Apple LAN timed out"|"Apple metadata timed out"|"Apple download timed out"|"Apple gallery timed out"|"Apple priority listing timed out"|"Apple AFC request timed out"=>"iPhone не ответил вовремя.",
        "Apple heartbeat stopped"|"Apple heartbeat missing"|"Apple heartbeat incomplete"|"Apple heartbeat reply failed"=>"iPhone прервал поддерживаемое соединение.",
        "Apple AFC response missing"|"Incomplete Apple AFC reply"|"Incomplete Apple AFC data"|"Apple AFC read failed"|"Apple AFC write failed"|"Apple AFC flush failed"|"Apple connection interrupted"=>"Соединение с файлами iPhone прервано.",
        "Apple paired TLS failed"|"Apple pair identity changed"|"Apple authenticated identity mismatch"|"Encrypted Apple service required"=>"Не подтверждено защищённое подключение iPhone.",
        _=>return None
    })
}
fn is_connect_miss(phase:&str,error:&str)->bool{
    phase=="connecting"&&matches!(error,"Apple Bonjour service absent"|"Apple Bonjour endpoint absent"|"Apple LAN connect failed"|"Apple LAN timed out")
}
fn is_locator_conflict(error:&str)->bool{
    matches!(error,"Apple Bonjour service ambiguous"|"Apple Bonjour endpoint ambiguous"|"Apple Bonjour source ambiguous"|"Apple Bonjour service invalid"|"Apple Bonjour endpoint invalid")
}
fn transport_backoff(failures:u8)->Duration{
    Duration::from_secs((5u64 << failures.saturating_sub(1).min(4)).min(60))
}
fn checkpoint_due(start:Instant,files:usize,groups:usize,pages:usize)->bool{
    start.elapsed()>=BATCH_TIME||files>=BATCH_FILES||groups>=BATCH_FILES||pages>=4
}
fn eligible_binding(record: &BindingRecord, entry: &Entry, now: Instant) -> bool {
    record.enabled && record.queue_control == "running" && record.network_key.is_some()
        && entry.cancel.is_none() && entry.queue_control == "running" && entry.due <= now
}
struct ScheduledPass {
    record: BindingRecord,
    cache: Option<ScanCache>,
    force: bool,
    sender: watch::Sender<bool>,
    cancel: lan::Cancel,
}

impl RuntimeState {
    fn active_count(&self) -> usize {
        self.entries.values().filter(|entry| entry.cancel.is_some()).count()
    }

    fn oldest_due<'a>(&self, records: &'a [BindingRecord], now: Instant) -> Option<&'a BindingRecord> {
        records.iter().filter_map(|record| {
            let entry = self.entries.get(&record.token)?;
            (eligible_binding(record, entry, now) && !self.writers_waiting.contains_key(&record.archive))
                .then_some((record, entry.due))
        }).min_by_key(|(_, due)| *due).map(|(record, _)| record)
    }

    fn turn_waiting(&self, records: &[BindingRecord], now: Instant) -> bool {
        self.active_count() >= MAX_ACTIVE_BINDINGS && self.oldest_due(records, now).is_some()
    }

    fn take_due(&mut self, records: &[BindingRecord], now: Instant) -> Option<ScheduledPass> {
        for record in records {
            self.entries.entry(record.token.clone()).or_insert_with(|| {
                let mut entry = Entry::new();
                entry.due = now + ARRIVAL;
                entry.queue_control = record.queue_control.clone();
                entry
            });
        }
        if self.active_count() >= MAX_ACTIVE_BINDINGS {
            return None;
        }
        let record = self.oldest_due(records, now)?;
        let entry = self.entries.get_mut(&record.token)?;
        let (sender, cancel) = lan::Cancel::channel();
        entry.cancel = Some(sender.clone());
        entry.pass_active = true;
        entry.revision_only = false;
        entry.active_archive = Some(record.archive.clone());
        entry.phase = "archive_check";
        entry.detail = Some("Проверяем привязанный архив");
        Some(ScheduledPass {
            record: record.clone(),
            cache: entry.cache.take(),
            force: std::mem::take(&mut entry.force),
            sender,
            cancel,
        })
    }
}

fn another_binding_needs_turn(app: &AppHandle, auto: &AutoState, now: Instant) -> bool {
    // A transient registry read error cannot interrupt a healthy transfer.
    let Ok(records) = read_records(app) else { return false };
    auto.inner.lock().is_ok_and(|state| state.turn_waiting(&records, now))
}

fn idle(worker: Option<&ImporterHandle>, jobs: &JobManager) -> bool {
    if worker.is_some_and(|w| {
        w.stop.load(Ordering::Acquire)
            || w.resetting.load(Ordering::Acquire)
    }) {
        return false;
    }
    if jobs.cancellation_requested().unwrap_or(true) {
        return false;
    }
    jobs.queue_summary().is_ok_and(|q| {
        q.copying == 0 && q.verifying == 0 && q.queued == 0 && q.discovered == 0
    })
}
pub(crate) fn inactive_lease(meta: &Path) -> Result<File, String> {
    let p = meta.join("import-worker.lock");
    let info = std::fs::symlink_metadata(&p).map_err(|_| "Архив закрыт")?;
    if !info.is_file()
        || info.file_type().is_symlink()
        || p.canonicalize().ok().as_ref() != Some(&p)
    {
        return Err("Архив недоступен".into());
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&p)
        .map_err(|_| "Архив недоступен")?;
    file.try_lock().map_err(|_| "Архив занят")?;
    Ok(file)
}
#[derive(PartialEq, Eq, Debug)]
enum Previous {
    New,
    Present,
    Missing,
    Removed(crate::cleanup_delete::IntentionalRemoval),
}
fn verified_old(
    catalog: &Catalog,
    store: &Store,
    jobs: &JobManager,
    device: &str,
    c: &Candidate,
    update_meta: bool,
) -> Result<Previous, String> {
    verified_old_with_removals(catalog,store,jobs,device,c,update_meta,None)
}
fn verified_old_with_removals(
    catalog:&Catalog,store:&Store,jobs:&JobManager,device:&str,c:&Candidate,update_meta:bool,
    mut removed:Option<&mut crate::cleanup_delete::RemovalEvidence>,
)->Result<Previous,String>{
    let f = &c.f;
    let known = jobs
        .apple_observed_hash(
            device,
            &f.path,
            &f.rel,
            f.size,
            f.modified,
            c.uuid.as_deref(),
        )
        .map_err(|_| "Очередь недоступна")?;
    let (sha,legacy,refused)=if let Some(sha)=known{
        (sha,false,false)
    }else if let Some(sha)=jobs.apple_refused_hash(device,&f.path,&f.rel,f.size,f.modified,c.uuid.as_deref()).map_err(|_|"Очередь недоступна")?{
        (sha,false,true)
    }else{
        let Some(sha) = jobs
            .legacy_apple_hash(device, &f.path, &f.rel, f.size, f.modified)
            .map_err(|_| "Очередь недоступна")?
        else {
            return Ok(Previous::New);
        };
        (sha,true,false)
    };
    // Autoimport is new originals only. A deliberately deleted / purged old
    // photo must not silently reappear; a missing archive copy can be restored
    // explicitly through the existing recovery/manual import flow instead.
    let Some(r) = catalog
        .find_resource_by_hash(&sha)
        .map_err(|_| "Каталог недоступен")?
    else {
        return Ok(Previous::Missing);
    };
    if r.size != f.size{return Ok(Previous::Missing)}
    if !store.present_with_size(&r.rel_path,r.size).map_err(|_|"Архивная копия недоступна")?{
        // Legacy inference alone does not prove the current source bytes.
        if !legacy{
            if let Some(kind)=removed.as_mut().and_then(|e|e.classify(store.root(),&r.rel_path,r.size,&sha)){
                return Ok(Previous::Removed(kind))
            }
        }
        return Ok(Previous::Missing)
    }
    if refused{
        // A cancelled source fingerprint does not prove a saved original.
        // If the user restored it, verify the actual restored bytes.
        if store.verify(&r.rel_path,r.size,&sha).map_err(|_|"Не удалось проверить архивный файл")?!=Some(true){return Ok(Previous::Missing)}
    }
    if legacy {
        // Legacy history is only a candidate association. Verify local bytes
        // against the prior recorded SHA (never treat size/mtime as content).
        if store.verify(&r.rel_path,r.size,&sha).map_err(|_|"Не удалось проверить архивный файл")?!=Some(true){
            return Ok(Previous::Missing);
        }
        let Some(captured) = f
            .verified_metadata
            .as_ref()
            .and_then(|m| m.captured_iso.as_deref())
        else {
            return Ok(Previous::New);
        };
        if !catalog
            .matches_verified_apple_capture(device, &sha, f.size, captured)
            .map_err(|_| "Каталог недоступен")?
        {
            return Ok(Previous::New);
        }
        if !jobs
            .adopt_legacy_apple(
                device,
                &f.path,
                &f.rel,
                f.size,
                f.modified,
                &sha,
                c.uuid.as_deref(),
            )
            .map_err(|_| "Очередь недоступна")?
        {
            return Ok(Previous::New);
        }
    }
    if update_meta {
        importer::update_apple_metadata(catalog, device, &sha, f);
    }
    Ok(Previous::Present)
}
fn worker_paused(worker: Option<&ImporterHandle>, jobs: &JobManager) -> bool {
    worker.is_some_and(|w| {
        w.stop.load(Ordering::Acquire)
            || w.resetting.load(Ordering::Acquire)
    }) || jobs.cancellation_requested().unwrap_or(true)
}

struct BatchResult {
    finished: bool,
    paused: bool,
    revision_only: bool,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Followup { FullAudit, RevisionOnly, RecentCandidates }
/// Called only after fresh authenticated stat matched this retained snapshot.
/// A changed revision/forced check/restart takes the ordinary full branch
/// before reaching this function. Keep 6h complete and 30min incomplete
/// audits for originals that appear without a metadata revision change.
fn refresh_snapshot(cache:Option<&ScanCache>,current:&lan::CatalogRevision,force:bool,now:Instant)->bool{
    cache.is_none_or(|c|&c.revision!=current||c.refresh_required||(force&&c.complete)||
        (c.complete&&now.saturating_duration_since(c.snapshot_obtained)>=FULL&&
         followup_mode(c,false,now)==Followup::FullAudit))
}
fn followup_mode(cache:&ScanCache,force:bool,now:Instant)->Followup{
    if force||!cache.complete||cache.refresh_required||cache.resumed_from_disk||
        !cache.durable_revision.is_valid(){return Followup::FullAudit}
    let Some(audit)=cache.last_audit else{return Followup::FullAudit};
    let interval=if cache.last_full.is_some(){FULL}else{INCOMPLETE_AUDIT};
    if now.saturating_duration_since(audit)>=interval{return Followup::FullAudit}
    if cache.last_full.is_some()||cache.recent_pending.is_empty(){Followup::RevisionOnly}else{Followup::RecentCandidates}
}
/// A priority hint is only "not in this device's local history", never proof
/// of new content. All actual candidates go through the ordinary SHA/Store path.
fn priority_plan<'a>(assets:impl Iterator<Item=&'a ipixly_core::apple_metadata::AppleAsset>,history:&AppleHistoryHints)->VecDeque<String>{
    let mut eligible=Vec::new();let mut examined=0;
    for a in assets{
        examined+=1;if examined>ipixly_core::jobs::USB_QUEUE_MAX{return VecDeque::new()}
        if a.excluded||!crate::usb::valid_file(&a.path)||history.paths.contains(&a.path)||
            a.source_uuid.as_ref().is_some_and(|id|history.uuids.contains(id)){continue}
        eligible.push(a);
    }
    eligible.sort_by(|a,b|b.captured_unix_seconds.cmp(&a.captured_unix_seconds).then_with(||b.path.cmp(&a.path)));
    eligible.into_iter().take(PRIORITY_MAX).map(|a|a.path.clone()).collect()
}
/// Exact current metadata path that was absent/different in an earlier
/// coherent snapshot of this same authorized device/archive. A hint only.
fn novel_primary_paths(old:Option<&PhotoIndex>,new:&PhotoIndex)->std::collections::HashSet<String>{
    let Some(old)=old else{return Default::default()};
    let mut rows=Vec::new();
    for (n,a) in new.assets().enumerate(){
        if n>=COVERAGE_MAX{return Default::default()}
        if a.excluded||!crate::usb::valid_file(&a.path){continue}
        let novel=old.classify(&a.path).is_none_or(|b|b.excluded||
            a.source_uuid.as_ref().zip(b.source_uuid.as_ref()).is_some_and(|(x,y)|x!=y));
        if novel{rows.push(a)}
    }
    rows.sort_by(|a,b|b.captured_unix_seconds.cmp(&a.captured_unix_seconds).then_with(||b.path.cmp(&a.path)));
    rows.into_iter().take(LATE_RETRY_MAX).map(|a|a.path.clone()).collect()
}
type ExactHistory=std::collections::HashMap<String,std::collections::HashSet<String>>;
fn exact_late_history(jobs:&JobManager,device:&str)->ExactHistory{
    let mut known=ExactHistory::new();
    if let Ok(Some(rows))=jobs.apple_verified_primary_history(device){
        for (path,uuid,_,_) in rows{known.entry(path).or_default().insert(uuid);}
    }
    known
}
fn known_late_primary(a:&ipixly_core::apple_metadata::AppleAsset,known:&ExactHistory)->bool{
    a.source_uuid.as_ref().is_some_and(|uuid|known.get(&a.path).is_some_and(|ids|ids.contains(uuid)))
}
fn recent_primary(a:&ipixly_core::apple_metadata::AppleAsset,now:i64)->bool{
    a.captured_unix_seconds.is_some_and(|v|v>=now.saturating_sub(LATE_RECENT_SECONDS)&&v<=now.saturating_add(LATE_FUTURE_SKEW))
}
/// Recreate a small priority cohort from the snapshot after restart. Exact
/// completed path+UUID history is only a reason to avoid *extra retries*;
/// ordinary scan/import and actual SHA verification are unchanged.
fn recent_priority(index:&PhotoIndex,now:i64,known:&ExactHistory)->VecDeque<String>{
    let mut rows=Vec::new();
    for (n,a) in index.assets().enumerate(){
        if n>=COVERAGE_MAX{return VecDeque::new()}
        if a.excluded||!crate::usb::valid_file(&a.path)||!recent_primary(a,now)||known_late_primary(a,known){continue}
        rows.push(a);
    }
    rows.sort_by(|a,b|b.captured_unix_seconds.cmp(&a.captured_unix_seconds).then_with(||b.path.cmp(&a.path)));
    rows.into_iter().take(LATE_RETRY_MAX).map(|a|a.path.clone()).collect()
}
/// Derive a bounded rotating set from actual current full traversal flags.
fn unresolved_recent_paths(cache:&ScanCache,now:i64,known:&ExactHistory)->VecDeque<String>{
    if cache.recent_only||cache.resumed_from_disk||!cache.coverage.summary.bounded{return VecDeque::new()}
    let mut rows=Vec::new();
    for a in cache.index.assets(){
        if a.excluded||!crate::usb::valid_file(&a.path)||!recent_primary(a,now)||known_late_primary(a,known)||
            !cache.coverage.rows.get(&a.row_id).is_some_and(|(_,flags)|flags&(SETTLED|REMOVED|HISTORY)==0){continue}
        rows.push(a);
    }
    rows.sort_by(|a,b|b.captured_unix_seconds.cmp(&a.captured_unix_seconds).then_with(||b.path.cmp(&a.path)));
    rows.into_iter().take(LATE_RETRY_MAX*2).map(|a|a.path.clone()).collect()
}
fn take_recent_probe(pending:&mut VecDeque<String>,index:&PhotoIndex,now:i64)->VecDeque<String>{
    let mut selected=VecDeque::new();
    let existing=pending.len().min(LATE_RETRY_MAX*2);
    for _ in 0..existing {
        if selected.len()>=LATE_RETRY_MAX{break}
        let Some(path)=pending.pop_front()else{break};
        if index.classify(&path).is_some_and(|a|!a.excluded&&a.path==path&&recent_primary(a,now)){
            selected.push_back(path.clone());pending.push_back(path);
        }
    }
    selected
}
fn note_priority_unseen(cache:&mut ScanCache,primary:&str,found:bool,now:i64){
    if found{cache.late_unseen.remove(primary);return}
    if cache.late_unseen.len()>=LATE_RETRY_MAX{return}
    if cache.index.classify(primary).is_some_and(|a|!a.excluded&&a.path==primary&&
        (recent_primary(a,now)||cache.late_novel.contains(primary))){
        cache.late_unseen.insert(primary.to_owned());
    }
}
fn bounded_late_paths(mut rows:Vec<&ipixly_core::apple_metadata::AppleAsset>,round:u8)->Vec<String>{
    rows.sort_by(|a,b|b.captured_unix_seconds.cmp(&a.captured_unix_seconds).then_with(||b.path.cmp(&a.path)));
    // If more than one cohort awaits, give the next candidates their turn
    // on the second round. Normally (<16) both rounds re-list the same set.
    if round>0&&rows.len()>LATE_RETRY_MAX{rows.rotate_left(LATE_RETRY_MAX);}
    rows.into_iter().take(LATE_RETRY_MAX).map(|a|a.path.clone()).collect()
}
fn late_retry_plan(cache:&ScanCache,now:i64,known:&ExactHistory)->Vec<String>{
    if cache.refresh_required||!cache.coverage.summary.bounded||cache.late_retry_round>=LATE_RETRY_ROUNDS||
        !cache.page_last||!cache.pending.is_empty()||cache.priority_active||!cache.priority_paths.is_empty(){return Vec::new()}
    let partial=cache.recent_only||cache.resumed_from_disk;
    let mut rows=Vec::new();
    for a in cache.index.assets(){
        // Partial traversal flags are not evidence about skipped pages.
        // Only explicit, exact priority checks in this pass can authorize
        // re-listing a candidate omitted from recent/resumed coverage.
        if partial&&!cache.late_unseen.contains(&a.path){continue}
        if a.excluded||!crate::usb::valid_file(&a.path)||
            !cache.coverage.rows.get(&a.row_id).is_some_and(|(_,flags)|flags&(OBSERVED|SETTLED|REMOVED|HISTORY)==0){continue}
        if (recent_primary(a,now)||cache.late_novel.contains(&a.path))&&!known_late_primary(a,known){rows.push(a)}
    }
    bounded_late_paths(rows,cache.late_retry_round)
}
fn unix_now()->Option<i64>{
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|d|i64::try_from(d.as_secs()).ok())
}
fn count_known(cache:&mut ScanCache,c:&Candidate){
    // The ordinary full traversal still checks this candidate's observation;
    // do not double-count a resource just successfully imported in priority.
    let same=cache.priority_done.get(&c.f.path).is_some_and(|v|v.0==c.f.size&&v.1==c.f.modified&&v.2==c.uuid);
    if !same{cache.counts.known+=1;}
}
fn count_removed(cache:&mut ScanCache,c:&Candidate,kind:crate::cleanup_delete::IntentionalRemoval){
    let same=cache.priority_done.get(&c.f.path).is_some_and(|v|v.0==c.f.size&&v.1==c.f.modified&&v.2==c.uuid);
    if !same{match kind{crate::cleanup_delete::IntentionalRemoval::InTrash=>cache.counts.in_trash+=1,crate::cleanup_delete::IntentionalRemoval::Purged=>cache.counts.purged+=1}}
}
fn settled_page(cache:&ScanCache)->Option<AppleScanCursor>{
    if cache.priority_active||!cache.page_dirty||!cache.pending.is_empty()||cache.checkpoint_blocked||cache.recent_only{return None}
    cache.cursor.as_ref().map(|v|AppleScanCursor{folder:v.folder.clone(),name:v.name.clone()})
}
async fn checkpoint_page(cache:&mut ScanCache,connection:&mut lan::LanConnection,registry:&Registry,record:&BindingRecord,guard:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager)->Result<(),String>{
    if !cache.page_dirty||!cache.pending.is_empty(){return Ok(())}
    if cache.checkpoint_blocked||cache.recent_only{cache.page_dirty=false;return Ok(())}
    let scope=registry.scan_scope(&record.device,guard,catalog,jobs).map_err(binding_error)?;
    if scope!=cache.scope||jobs.apple_scan_generation().map_err(|_|"Очередь недоступна")?!=cache.generation{return Err("Граница проверки изменилась".into())}
    // Bounded stat is advisory; the fresh restart will also check the SHA-256
    // of the full coherent PhotoDB/WAL. Do not advance if revision changed.
    if connection.stat_catalog_revision().await?!=cache.revision{
        jobs.clear_apple_scan_cursor().map_err(|_|"Очередь недоступна")?;
        cache.checkpoint_blocked=true;cache.refresh_required=true;return Err("Медиатека изменилась, повторим сверку".into())
    }
    if let Some(cursor)=settled_page(cache){
        jobs.save_apple_scan_cursor(&scope,cache.generation,&cache.durable_revision,&cursor).map_err(|_|"Не удалось записать ход проверки")?;
    }else if cache.page_last{
        jobs.clear_apple_scan_cursor().map_err(|_|"Очередь недоступна")?;
    }
    cache.page_dirty=false;Ok(())
}
/// Production defaults to serial even when experimental Cargo code is
/// compiled. Only one explicitly chosen, physically bound lab archive can
/// exercise it; the ordinary archive (including a drive root) never can.
fn experimental_archive_matches(guard:&ArchiveGuard,explicit:Option<&str>,path:Option<&Path>)->bool{
    if explicit!=Some("YES"){return false}
    let Some(path)=path.filter(|p|p.is_absolute()) else{return false};
    let Some(leaf)=guard.root().file_name().and_then(|x|x.to_str()) else{return false};
    let Some(suffix)=leaf.strip_prefix("iPixly-AFC-Lab-") else{return false};
    if !(8..=32).contains(&suffix.len())||!suffix.bytes().all(|b|b.is_ascii_hexdigit()){return false}
    ArchiveGuard::open(path).is_ok_and(|other|guard.same_physical_root(&other))
}
fn experimental_archive_enabled(guard:&ArchiveGuard)->bool{
    if !cfg!(any(feature="experimental-afc-prefetch",feature="experimental-afc-dual-originals")){return false}
    let explicit=std::env::var("IPIXLY_EXPERIMENTAL_AFC").ok();
    let path=std::env::var_os("IPIXLY_EXPERIMENTAL_AFC_ARCHIVE").map(PathBuf::from);
    experimental_archive_matches(guard,explicit.as_deref(),path.as_deref())
}
const MIN_PREFETCH_FILE:u64=8*1024*1024;
const PREFETCH_TTL:Duration=Duration::from_secs(45);
struct PendingAhead{
    request:lan::ScanAhead,result:lan::ScanAheadResult,received:Instant,
    scope:[u8;32],generation:i64,revision:AppleScanRevision,
}
fn same_ahead(a:&lan::ScanAhead,b:&lan::ScanAhead)->bool{
    match (a,b){
        (lan::ScanAhead::Priority(a),lan::ScanAhead::Priority(b))=>a==b,
        (lan::ScanAhead::Gallery(a),lan::ScanAhead::Gallery(b))=>a.folder==b.folder&&a.name==b.name,
        _=>false
    }
}
fn next_ahead(cache:&ScanCache,file_size:u64,enabled:bool,already_prefetched:bool)->Option<lan::ScanAhead>{
    if !enabled||already_prefetched||file_size<MIN_PREFETCH_FILE||cache.pending.len()!=1||cache.refresh_required{return None}
    if let Some(path)=cache.priority_paths.front(){
        if cache.priority_active{return Some(lan::ScanAhead::Priority(path.clone()))}
    }
    if cache.priority_active||cache.page_last||cache.recent_only||cache.checkpoint_blocked||!cache.page_dirty{return None}
    cache.cursor.clone().map(lan::ScanAhead::Gallery)
}
fn take_ahead(cache:&ScanCache,pending:&mut Option<PendingAhead>,wanted:&lan::ScanAhead)->Option<lan::ScanAheadResult>{
    let value=pending.take()?;
    if cache.page_dirty||cache.refresh_required||!cache.pending.is_empty()||value.received.elapsed()>PREFETCH_TTL||
        value.scope!=cache.scope||value.generation!=cache.generation||value.revision!=cache.durable_revision||!same_ahead(&value.request,wanted){return None}
    // A gallery result may only be applied after the verified checkpoint.
    if matches!(wanted,lan::ScanAhead::Gallery(_))&&(cache.checkpoint_blocked||cache.recent_only||cache.page_last){return None}
    Some(value.result)
}
struct NextOriginal{
    candidate:Candidate,device:String,scope:[u8;32],generation:i64,revision:AppleScanRevision,
    verified:lan::VerifiedStage,
}
fn exact_candidate(a:&Candidate,b:&Candidate)->bool{
    a.f.path==b.f.path&&a.f.rel==b.f.rel&&a.f.size==b.f.size&&a.f.modified==b.f.modified&&a.uuid==b.uuid
}
fn take_next_original(cache:&ScanCache,slot:&mut Option<NextOriginal>,device:&str,c:&Candidate)->Option<lan::VerifiedStage>{
    let stage=slot.take()?;
    if stage.device!=device||stage.scope!=cache.scope||stage.generation!=cache.generation||stage.revision!=cache.durable_revision||
        cache.refresh_required||!exact_candidate(&stage.candidate,c)||stage.verified.received.elapsed()>PREFETCH_TTL{return None}
    Some(stage.verified)
}
fn second_original(cache:&ScanCache,device:&str,jobs:&JobManager,catalog:&Catalog,store:&Store,experimental:bool)->Option<Candidate>{
    if !experimental||!cfg!(feature="experimental-afc-dual-originals")||cache.refresh_required{return None}
    let a=cache.pending.front()?;let b=cache.pending.get(1)?;
    if a.f.path==b.f.path||!lan::dual_space_budget(a.f.size,b.f.size,fs4::available_space(store.root()).ok()?)||
        !jobs.independent_wifi_stage_eligible(device,&b.f.path,&b.f.rel).ok()?{return None}
    // Do not pre-read already known/old missing assets. Errors here never
    // jeopardize the leased first original; ordinary traversal checks later.
    if !matches!(verified_old(catalog,store,jobs,device,b,false),Ok(Previous::New)){return None}
    Some(b.clone())
}
#[cfg(feature="experimental-apple-preview-only")]
async fn finish_preview_check(
    auto:&AutoState,record:&BindingRecord,guard:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager,
    registry:&Registry,cache:&ScanCache,connection:&mut lan::LanConnection,sender:&watch::Sender<bool>,
){
    use ipixly_core::apple_metadata::apple_preview_only::{Scope,CoverageGate,plan_availability};
    let intent=auto.inner.lock().ok().and_then(|mut g|g.entries.get_mut(&record.token)?.preview_intent.take());
    let Some(intent)=intent else{return};
    // Consume before any request: one bounded sample, never automatic retry.
    struct Gate<'a>{auto:&'a AutoState,token:&'a str,cache:&'a ScanCache,sender:&'a watch::Sender<bool>,scope:Scope,expires:Instant}
    impl CoverageGate for Gate<'_>{
        fn scope(&self)->Option<Scope>{
            (!self.auto.stop.load(Ordering::Acquire)&&!self.auto.suspended.load(Ordering::Acquire)&&
            !*self.sender.borrow()&&!boundary_held(self.auto,self.token)&&Instant::now()<self.expires).then(||self.scope.clone())
        }
        fn fresh_full_coverage(&self)->bool{!self.cache.recent_only&&!self.cache.resumed_from_disk&&self.cache.coverage.summary.bounded&&self.cache.page_last&&self.cache.pending.is_empty()}
        fn unobserved_visible(&self,row_id:i64,_:&str)->bool{
            self.cache.coverage.rows.get(&row_id).is_some_and(|(_,f)|f&(OBSERVED|SETTLED|REMOVED|HISTORY)==0)
        }
    }
    let mut result=PreviewProbeDto::unavailable();
    // Current registry scope commits exact device, archive and binding epoch.
    let authorized=||registry.scan_scope(&record.device,guard,catalog,jobs).ok()==Some(cache.scope)&&jobs.apple_scan_generation().ok()==Some(cache.generation);
    if intent.scope==cache.scope&&intent.generation==cache.generation&&authorized(){
        let mut device_hash=[0u8;32];device_hash.copy_from_slice(&Sha256::digest(record.device.device_id().as_bytes()));
        let scope=Scope{device:device_hash,archive:cache.scope,revision:cache.durable_revision.snapshot_sha256};
        let gate=Gate{auto,token:&record.token,cache,sender,scope:scope.clone(),expires:intent.expires};
        if let Ok(plan)=plan_availability(&cache.index,scope,&gate){
            if let Ok(sample)=connection.preview_cache_sample(&plan,&gate).await{
                if authorized()&&gate.scope().is_some()&&connection.stat_catalog_revision().await.ok().as_ref()==Some(&cache.revision){
                    result=PreviewProbeDto{phase:"complete",candidates:sample.candidates,checked:sample.checked,available:sample.available};
                }
            }
        }
    }
    if let Ok(mut g)=auto.inner.lock(){if let Some(e)=g.entries.get_mut(&record.token){
        if !e.drain&&e.queue_control=="running"&&!*sender.borrow(){e.preview_check=Some(result)}
        else{e.preview_check=None;}
    }}
}
async fn with_lan_connection(
    app: &AppHandle,
    auto: &AutoState,
    record: &BindingRecord,
    guard: &ArchiveGuard,
    catalog: &Catalog,
    jobs: &JobManager,
    store: &Store,
    worker: Option<&ImporterHandle>,
    registry: &Registry,
    cache: &mut Option<ScanCache>,
    force: bool,
    sender: &watch::Sender<bool>,
    cancel: &lan::Cancel,
) -> Result<BatchResult, String> {
    let device = &record.device;
    let scope=registry.scan_scope(device,guard,catalog,jobs).map_err(binding_error)?;
    let experimental=experimental_archive_enabled(guard);
    let generation=jobs.apple_scan_generation().map_err(|_|"Очередь недоступна")?;
    if cache.as_ref().is_some_and(|c|c.scope!=scope||c.generation!=generation){
        *cache=None;
        if let Ok(mut g)=auto.inner.lock(){if let Some(e)=g.entries.get_mut(&record.token){
            clear_preview_intent(e);e.preview_check=None;
        }}
    }
    report(auto,&record.token,"network_check",Some("Проверяем домашнюю сеть"));
    let net = bound_lan(
        record
            .network_key
            .ok_or("Требуется настройка домашней сети")?,
    )?;
    let trusted = lan::TrustedLan::from_verified_adapter(net.ip, net.prefix, true)
        .map_err(|_| "Ожидаем домашнюю сеть")?;
    report(auto,&record.token,"trust_check",Some("Проверяем доверенное устройство"));
    let enrolled = lan::Enrollment::from_authorized_binding(
        device.device_id(),
        device.bonjour_service(),
        device.certificate_pin(),
        trusted,
        true,
        cancel,
    )
    .await
    .map_err(|_| "Ожидаем доверенный iPhone")?;
    // Do not race USB on the same iPhone; no full scans while physically attached.
    report(auto,&record.token,"usb_check",Some("Проверяем подключение USB"));
    lan::confirm_detached(&enrolled, cancel)
        .await
        .map_err(|_| "Ожидаем iPhone без USB")?;
    report(auto,&record.token,"connecting",Some("Подключаем iPhone по Wi-Fi"));
    let mut connection = lan::connect(&enrolled, cancel)
        .await.map_err(str::to_owned)?;
    let outcome = async {
        report(auto,&record.token,"catalog_check",Some("Проверяем изменения медиатеки"));
        let revision = connection
            .stat_catalog_revision()
            .await?;
        // A forced check means check now, not discard an unfinished pass
        // whose metadata revision is unchanged.
        if refresh_snapshot(cache.as_ref(),&revision,force,Instant::now()) {
            report(auto,&record.token,"metadata_read",Some("Читаем метаданные Apple"));
            // A process restart has no trusted in-memory snapshot. Obtain and
            // hash new coherent DB/WAL bytes before accepting any durable cursor.
            // The initial stat only decides whether to refresh. A bounded
            // recapture may have obtained a newer coherent DB/WAL pair.
            let (index,fingerprint,revision)=connection.read_photo_index_with_fingerprint().await?;
            let stable=connection.stat_catalog_revision().await?==revision;
            if !stable{
                jobs.clear_apple_scan_cursor().map_err(|_|"Очередь недоступна")?;
                *cache=None;
                return Err("Медиатека изменилась во время чтения; повторим сверку".into());
            }
            if let (Some(keys),Some(crops))=(index.person_key_observations(),index.face_crop_observations()){let _=catalog.reconcile_apple_person_representatives(device.device_id(),&keys,&crops);}
            let durable_revision=AppleScanRevision{db:revision.db,wal:revision.wal,snapshot_sha256:fingerprint};
            // A forced fresh pass or changed in-memory revision must restart.
            // Process restart (no prior cache) may use matching marker; Check now merely schedules it sooner.
            let checkpoint_eligible=durable_revision.is_valid();
            let saved=if checkpoint_eligible&&cache.is_none(){
                jobs.apple_scan_cursor(&scope,generation,&durable_revision).map_err(|_|"Очередь недоступна")?
            }else{None};
            let resumed=saved.is_some();
            if !resumed{jobs.clear_apple_scan_cursor().map_err(|_|"Очередь недоступна")?;}
            let mut priority_paths=jobs.apple_history_hints(device.device_id()).ok().flatten()
                .map(|h|priority_plan(index.assets(),&h)).unwrap_or_default();
            if let Some(now)=unix_now(){
                let mut recent=recent_priority(&index,now,&exact_late_history(jobs,device.device_id()));
                priority_paths.retain(|path|!recent.contains(path));
                recent.extend(priority_paths);recent.truncate(PRIORITY_MAX);priority_paths=recent;
            }
            let coverage=CoverageTracker::new(&index);
            let late_novel=novel_primary_paths(cache.as_ref().map(|c|&c.index),&index);
            *cache=Some(ScanCache{
                index,coverage,revision,durable_revision,snapshot_obtained:Instant::now(),scope,generation,page_dirty:false,checkpoint_blocked:!checkpoint_eligible,refresh_required:false,resumed_from_disk:resumed,
                cursor:saved.map(|v|UsbCursor{folder:v.folder,name:v.name}),priority_paths,priority_active:false,priority_attempts:0,priority_done:HashMap::new(),late_novel,late_unseen:Default::default(),late_retry_round:0,pending:VecDeque::new(),page_last:false,complete:false,last_full:None,last_audit:None,recent_pending:VecDeque::new(),
                recent_only:false,counts:SyncCounts{more_pages:true,..Default::default()},refresh_metadata:true,
            });
            if resumed{report(auto,&record.token,"continuing",Some("Продолжаем с сохранённой позиции"));}
        }
        let cache = cache.as_mut().ok_or("Индекс медиатеки недоступен")?;
        if cache.complete {
            let mode=followup_mode(cache,force,Instant::now());
            let mut recent_candidates=VecDeque::new();
            if mode==Followup::RecentCandidates{
                if let Some(now)=unix_now(){
                    // No whole index/history scan on unchanged idle probes.
                    // Rotate only the bounded cohort proven unresolved by
                    // the prior full traversal, as current path/time hints.
                    recent_candidates=take_recent_probe(&mut cache.recent_pending,&cache.index,now);
                }
            }
            if mode==Followup::RevisionOnly||(mode==Followup::RecentCandidates&&recent_candidates.is_empty()){
                // This was a short authenticated revision stat, not a full
                // scan, not a fresh verification of originals, no last_sync.
                if *sender.borrow()||boundary_held(auto,&record.token)||auto.suspended.load(Ordering::Acquire)||worker_paused(worker,jobs){
                    return Ok(BatchResult{finished:false,paused:true,revision_only:false})
                }
                return Ok(BatchResult{finished:true,paused:false,revision_only:true})
            }
            let targeted=mode==Followup::RecentCandidates;
            cache.complete = false;
            cache.cursor = None;
            cache.pending.clear();
            cache.priority_paths.clear();cache.priority_active=false;cache.priority_attempts=0;cache.priority_done.clear();cache.late_novel.clear();cache.late_unseen.clear();
            // A normal short probe may inspect at most one recent cohort,
            // with no delayed 5/15-second re-list rounds. Those belong to
            // an ordinary fresh/explicit full scan only.
            cache.late_retry_round=if targeted{LATE_RETRY_ROUNDS}else{0};
            if targeted{cache.priority_paths=recent_candidates;}
            else if let Some(now)=unix_now(){
                cache.priority_paths=recent_priority(&cache.index,now,&exact_late_history(jobs,device.device_id()));
            }
            // Targeted path checks are independent of the full cursor and
            // must not perform an ordinary gallery page or claim full coverage.
            cache.page_last = targeted;
            cache.recent_only = targeted;
            cache.coverage=CoverageTracker::new(&cache.index);
            cache.counts=SyncCounts{more_pages:!targeted,..Default::default()};
            cache.refresh_metadata=false;
            cache.page_dirty=false;cache.checkpoint_blocked=!cache.durable_revision.is_valid();cache.resumed_from_disk=false;
        }
        if force&&cache.coverage.summary.history_dcim.is_none(){cache.coverage.history_count(&cache.index,jobs,catalog,store,device.device_id());}
        report_progress(auto,&record.token,cache);
        let mut start=Instant::now();
        let mut last_turn_check = start;
        let mut transferred=0;
        let mut paused=false;
        let mut pages=0;
        let mut priority_groups=0;
        // One result, one current LAN session; never persisted or reused on reconnect.
        let mut ahead:Option<PendingAhead>=None;
        let mut staged_next:Option<NextOriginal>=None;
        // Lazy, only known missing originals; scoped to this archive writer lease.
        let mut removals=crate::cleanup_delete::RemovalEvidence::default();
        loop {
            if *sender.borrow()||boundary_held(auto,&record.token)||auto.suspended.load(Ordering::Acquire)||worker_paused(worker,jobs){paused=true;break}
            if cache.page_dirty&&cache.pending.is_empty(){
                report(auto,&record.token,"catalog_check",Some("Сохраняем ход проверки"));
                checkpoint_page(cache,&mut connection,registry,record,guard,catalog,jobs).await?;
            }
            let now = Instant::now();
            let checkpoint = checkpoint_due(start, transferred, priority_groups, pages);
            if checkpoint || now.duration_since(last_turn_check) >= WAITING_BINDING_CHECK {
                last_turn_check = now;
                // Rotate only when both check slots are occupied and another
                // eligible binding is due. Release at a settled file boundary.
                if another_binding_needs_turn(app, auto, now) {
                    break;
                }
            }
            if checkpoint {
                registry.authorize(device,guard,catalog,jobs).map_err(binding_error)?;
                lan::confirm_detached(&enrolled,cancel).await.map_err(str::to_owned)?;
                start=Instant::now();transferred=0;priority_groups=0;pages=0;
            }
            if cache.pending.is_empty(){
                if let Some(primary)=cache.priority_paths.front().cloned(){
                    report(auto,&record.token,"listing",Some("Сначала проверяем ещё не подтверждённые файлы"));
                    priority_groups+=1;
                    let prefetched=take_ahead(cache,&mut ahead,&lan::ScanAhead::Priority(primary.clone()));
                    let files=match match prefetched{
                        Some(lan::ScanAheadResult::Priority(v))=>{cache.counts.prefetch_hits+=1;Ok(v)},
                        _=>connection.priority_primary(&cache.index,&primary).await,
                    }{
                        Ok(v)=>v,
                        Err(e)=>{
                            cache.priority_attempts=cache.priority_attempts.saturating_add(1);
                            if cache.priority_attempts>=2{cache.priority_paths.pop_front();cache.priority_attempts=0;}
                            return Err(e); // socket invalidated; normal scan will still check deferred hint
                        }
                    };
                    cache.priority_paths.pop_front();cache.priority_attempts=0;
                    if let Some(now)=unix_now(){note_priority_unseen(cache,&primary,!files.is_empty(),now);}
                    cache.priority_active=true;
                    let uuid=cache.index.classify(&primary).and_then(|a|a.source_uuid.clone());
                    cache.pending.extend(files.into_iter().map(|f|Candidate{f,uuid:uuid.clone()}));
                    cache.counts.priority_listed=cache.counts.priority_listed.saturating_add(cache.pending.len());
                    cache.counts.remaining_page=cache.pending.len();cache.counts.more_pages=true;
                    report_progress(auto,&record.token,cache);
                    if cache.pending.is_empty(){continue}
                }else{
                    cache.priority_active=false;
                if cache.page_last{
                    let retry=unix_now().map(|now|late_retry_plan(cache,now,&exact_late_history(jobs,device.device_id()))).unwrap_or_default();
                    if retry.is_empty(){break}
                    // One short delayed re-list, then one final attempt. Keep
                    // this authenticated connection; do not restart traversal.
                    // Wait cooperatively so an archive switch/manual writer
                    // or disabled/pause request is not held for the delay.
                    let ticks=if cache.late_retry_round==0{10}else{30};
                    cache.late_retry_round+=1;
                    report(auto,&record.token,"listing",Some("Повторно проверяем недавно появившиеся фотографии"));
                    for _ in 0..ticks{
                        if *sender.borrow()||boundary_held(auto,&record.token)||auto.suspended.load(Ordering::Acquire)||worker_paused(worker,jobs){paused=true;break}
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                    if paused||*sender.borrow()||boundary_held(auto,&record.token)||auto.suspended.load(Ordering::Acquire)||worker_paused(worker,jobs){paused=true;break}
                    if registry.scan_scope(device,guard,catalog,jobs).map_err(binding_error)?!=cache.scope||
                       jobs.apple_scan_generation().map_err(|_|"Очередь недоступна")?!=cache.generation{
                        return Err("Привязка iPhone изменилась".into())
                    }
                    if connection.stat_catalog_revision().await?!=cache.revision{
                        jobs.clear_apple_scan_cursor().map_err(|_|"Очередь недоступна")?;
                        cache.refresh_required=true;return Err("Медиатека изменилась, повторим сверку".into());
                    }
                    // Exact listing/stat checks (including Live companion)
                    // are shared with priority import; no direct path open.
                    // Discard an incomplete batch before publication.
                    let late=tokio::time::timeout(Duration::from_secs(15),async{
                        let mut found=Vec::new();
                        for primary in retry{
                            if *sender.borrow()||boundary_held(auto,&record.token)||auto.suspended.load(Ordering::Acquire)||worker_paused(worker,jobs){return Ok::<_,String>(None)}
                            let files=connection.priority_primary(&cache.index,&primary).await?;
                            let uuid=cache.index.classify(&primary).and_then(|a|a.source_uuid.clone());
                            found.extend(files.into_iter().map(|f|Candidate{f,uuid:uuid.clone()}));
                        }
                        Ok(Some(found))
                    }).await.map_err(|_|"Повторная проверка iPhone не завершилась вовремя".to_owned())??;
                    let Some(late)=late else{paused=true;break};
                    if connection.stat_catalog_revision().await?!=cache.revision{
                        jobs.clear_apple_scan_cursor().map_err(|_|"Очередь недоступна")?;
                        cache.refresh_required=true;return Err("Медиатека изменилась, повторим сверку".into());
                    }
                    // Treat validated late candidates as ordinary full-pass
                    // observations; all existing SHA/queue/removal gates apply.
                    for c in late{
                        cache.late_unseen.remove(&c.f.path);
                        if let Some(a)=cache.index.classify(&c.f.path).filter(|a|!a.excluded){cache.coverage.mark(a.row_id,OBSERVED|ELIGIBLE);}
                        cache.pending.push_back(c);
                    }
                    cache.counts.listed=cache.counts.listed.saturating_add(cache.pending.len());
                    cache.counts.remaining_page=cache.pending.len();
                    report_progress(auto,&record.token,cache);
                    continue
                }
                report(auto,&record.token,"listing",Some("Читаем следующую часть медиатеки"));
                pages+=1;
            let prefetched=cache.cursor.clone().and_then(|cursor|take_ahead(cache,&mut ahead,&lan::ScanAhead::Gallery(cursor)));
            let result=match prefetched{
                Some(lan::ScanAheadResult::Gallery(v))=>{cache.counts.prefetch_hits+=1;v},
                _=>connection.gallery_page(cache.cursor.clone(),Some(&cache.index),false).await?,
            };
            if result.next.as_ref().is_some_and(|next| {
                cache
                    .cursor
                    .as_ref()
                    .is_some_and(|old| (next.folder.as_str(),next.name.as_str()) >= (old.folder.as_str(),old.name.as_str()))
            }) {
                return Err("Индекс фотографий не продвинулся".into());
            }
            cache.coverage.source.note_root(&result.listed_root_entries);
            for row in &result.observed_primary_rows{cache.coverage.mark(*row,OBSERVED);}
            let ids: HashMap<i64, String> = cache
                .index
                .assets()
                .filter_map(|a| a.source_uuid.clone().map(|id| (a.row_id, id)))
                .collect();
            for f in result.files {
                if let Some(a)=cache.index.classify(&f.path).filter(|a|!a.excluded){cache.coverage.mark(a.row_id,OBSERVED|ELIGIBLE);}
                let uuid = cache
                    .index
                    .classify(&f.path)
                    .and_then(|a| a.source_uuid.clone())
                    .or_else(|| {
                        result
                            .media
                            .get(&f.path)
                            .and_then(|m| ids.get(&m.db_row_id))
                            .cloned()
                    });
                cache.pending.push_back(Candidate { f, uuid });
            }
            cache.page_last = result.next.is_none() || cache.recent_only;
                cache.cursor = result.next;
                cache.page_dirty=true;
                cache.counts.listed=cache.counts.listed.saturating_add(cache.pending.len());
                cache.counts.remaining_page=cache.pending.len();
                cache.counts.more_pages=!cache.page_last;
                report_progress(auto,&record.token,cache);
                }
            }
            let Some(c)=cache.pending.front().cloned() else{continue};
            report(auto,&record.token,"archive_check",Some("Проверяем архив"));
            registry
                .authorize(device, guard, catalog, jobs)
                .map_err(binding_error)?;
            let held=take_next_original(cache,&mut staged_next,device.device_id(),&c);
            report(auto,&record.token,"comparing",Some("Сравниваем с сохранёнными файлами"));
            match verified_old_with_removals(
                catalog,store,jobs,device.device_id(),&c,cache.refresh_metadata,Some(&mut removals),
            )? {
                Previous::Present => {
                    count_known(cache,&c);
                    if !cache.priority_active{if let Some(a)=cache.index.classify(&c.f.path){cache.coverage.mark(a.row_id,SETTLED);}}
                    if cache.priority_active{cache.priority_done.insert(c.f.path.clone(),(c.f.size,c.f.modified,c.uuid.clone()));}
                    cache.pending.pop_front();
                    cache.counts.remaining_page=cache.pending.len();report_progress(auto,&record.token,cache);continue;
                }
                Previous::Missing => {
                    cache.checkpoint_blocked=true;cache.counts.missing+=1;cache.pending.pop_front();
                    cache.counts.remaining_page=cache.pending.len();report_progress(auto,&record.token,cache);continue;
                }
                Previous::Removed(kind) => {
                    count_removed(cache,&c,kind);
                    if !cache.priority_active{if let Some(a)=cache.index.classify(&c.f.path){cache.coverage.mark(a.row_id,REMOVED);}}
                    if cache.priority_active{cache.priority_done.insert(c.f.path.clone(),(c.f.size,c.f.modified,c.uuid.clone()));}
                    cache.pending.pop_front();
                    cache.counts.remaining_page=cache.pending.len();report_progress(auto,&record.token,cache);continue;
                }
                Previous::New => {}
            }
            if *sender.borrow() || boundary_held(auto, &record.token)
                || auto.suspended.load(Ordering::Acquire) || worker_paused(worker, jobs)
            {
                paused = true;
                break;
            }
            let job={
                // Serialize new claim with durable UI hold; do not hold this
                // mutex during transfer, verification, or publication.
                let g=auto.inner.lock().map_err(|_|"Состояние недоступно")?;
                if g.entries.get(&record.token).is_some_and(|e|e.drain||e.queue_control!="running"){paused=true;break}
                jobs.claim_independent_wifi(device.device_id(),&c.f.path,&c.f.rel,c.f.size).map_err(|_|"Очередь недоступна")?
            };
            let Some(job)=job else {
                cache.checkpoint_blocked=true;cache.counts.deferred+=1;cache.pending.pop_front();
                cache.counts.remaining_page=cache.pending.len();report_progress(auto,&record.token,cache);continue;
            };
            report(auto,&record.token,"syncing",Some("Загружаем оригинал"));
            let mut pending_second=None;
            let used_staged=held.is_some();
            let second=if held.is_none()&&ahead.is_none(){second_original(cache,device.device_id(),jobs,catalog,store,experimental)}else{None};
            let meter=MeterLease::start(auto,&record.token,c.f.size,second.as_ref().map(|f|f.f.size),held.is_none());
            let download:Result<(tempfile::NamedTempFile,String,u64),String>=if let Some(held)=held{
                // No second durable lease existed while it was read. Now it
                // is the current sole claimed job; recheck authority,
                // actual catalog revision and source stat before publication.
                let checked=async{
                    let current=registry.scan_scope(device,guard,catalog,jobs).map_err(binding_error)?;
                    if current!=cache.scope||jobs.apple_scan_generation().map_err(|_|"Очередь недоступна")?!=cache.generation{return Err("Привязка iPhone изменилась".into())}
                    if connection.stat_catalog_revision().await?!=cache.revision{
                        cache.refresh_required=true;return Err("Медиатека изменилась, повторим сверку".into())
                    }
                    connection.revalidate_staged_original(&c.f).await?;
                    Ok::<_,String>((held.stage,held.sha,held.copy_ms))
                }.await;
                checked
            }else if let Some(second)=second{
                let t=Instant::now();
                let meters=&meter.meters;
                let secondary_meter=meters.secondary.clone().unwrap_or_else(||Arc::new(lan::TransferMeter::new(second.f.size,false)));
                match connection.download_dual_originals(&c.f,&second.f,store,meters.primary.clone(),secondary_meter).await{
                    Ok((primary,secondary))=>{
                        let wall_ms=t.elapsed().as_millis().min(u64::MAX as u128) as u64;
                        if let Some(mut verified)=secondary{
                            // Count the actual overlapping wall time once,
                            // only if the first successfully settles. The
                            // second contributes bytes after its own done.
                            verified.copy_ms=0;
                            pending_second=Some(NextOriginal{candidate:second,device:device.device_id().to_owned(),scope:cache.scope,generation:cache.generation,revision:cache.durable_revision.clone(),verified});
                        }else{cache.counts.dual_fallbacks=cache.counts.dual_fallbacks.saturating_add(1);}
                        Ok((primary.stage,primary.sha,wall_ms))
                    },Err(e)=>Err(e),
                }
            }else{
                let draft=next_ahead(cache,c.f.size,experimental&&cfg!(feature="experimental-afc-prefetch"),ahead.is_some());
                let primary=meter.meters.primary.clone();
                match connection.download_with_ahead(&c.f,store,draft.clone(),&cache.index,primary).await{
                    Ok(v)=>{
                        if let Some(request)=draft{
                            match v.ahead{
                                Some((result,received))=>ahead=Some(PendingAhead{request,result,received,scope:cache.scope,generation:cache.generation,revision:cache.durable_revision.clone()}),
                                None=>cache.counts.prefetch_fallbacks=cache.counts.prefetch_fallbacks.saturating_add(1),
                            }
                        }
                        Ok((v.stage,v.sha,v.copy_ms))
                    },Err(e)=>Err(e),
                }
            };
            let (stage,sha,copy_ms)=match download{
                Ok(v)=>v,
                Err(e) => {
                    let _ = jobs.fail(
                        job.id,
                        false,
                        "Wi-Fi: связь прервана, потребуется повторная проверка",
                    );
                    return Err(e);
                }
            };
            if *sender.borrow()
                || registry.authorize(device, guard, catalog, jobs).is_err()
            {
                drop(stage);
                let _=jobs.fail(job.id,false,"Wi-Fi: синхронизация остановлена");
                paused = true;
                break;
            }
            report(auto,&record.token,"saving",Some("Проверяем и сохраняем файл"));
            // Under the same archive writer gate, a non-duplicate publication
            // of an existing content hash is recovery, not a newly registered asset.
            let existing=match catalog.find_resource_by_hash(&sha){
                Ok(v)=>v,Err(_)=>{let _=jobs.fail(job.id,true,"Wi-Fi: каталог недоступен");return Err("Каталог недоступен".into());}
            };
            let existing_hash=existing.is_some();
            {
                if let Some(old)=existing.as_ref(){
                    // Automatic Wi-Fi import is not consent to restore deliberately
                    // removed or corrupted older originals. Verify old content
                    // independently before letting ordinary dedup settle it.
                    if store.verify(&old.rel_path,old.size,&sha).ok()!=Some(Some(true)){
                        drop(stage);
                        if old.size==c.f.size{
                            if let Some(kind)=removals.classify(store.root(),&old.rel_path,old.size,&sha){
                                jobs.refuse_wifi_restore_observed(job.id,c.f.size,&sha,c.f.modified,c.uuid.as_deref()).map_err(|_|"Очередь недоступна")?;
                                count_removed(cache,&c,kind);
                                if !cache.priority_active{if let Some(a)=cache.index.classify(&c.f.path){cache.coverage.mark(a.row_id,REMOVED);}}
                                if cache.priority_active{cache.priority_done.insert(c.f.path.clone(),(c.f.size,c.f.modified,c.uuid.clone()));}
                                cache.pending.pop_front();cache.counts.remaining_page=cache.pending.len();report_progress(auto,&record.token,cache);continue;
                            }
                        }
                        jobs.refuse_wifi_restore(job.id).map_err(|_|"Очередь недоступна")?;
                        cache.checkpoint_blocked=true;cache.counts.missing+=1;cache.pending.pop_front();
                        cache.counts.remaining_page=cache.pending.len();report_progress(auto,&record.token,cache);continue;
                    }
                }
            }
            match importer::publish_apple_stage(&job, catalog, store, &c.f, stage, &sha, None) {
                Outcome::Done { size, sha, duplicate } => {
                    jobs.done_apple(
                        job.id,
                        "apple_wifi",
                        size,
                        &sha,
                        c.f.modified,
                        c.uuid.as_deref(),
                    )
                    .map_err(|_| "Не удалось завершить запись очереди")?;
                    cache.counts.downloaded(existing_hash,duplicate);
                    if !cache.priority_active{if let Some(a)=cache.index.classify(&c.f.path){cache.coverage.mark(a.row_id,SETTLED);}}
                    // Retain a second temporary stage only once the first
                    // original and observation are durably committed.
                    staged_next=pending_second.take();
                    if used_staged{cache.counts.dual_originals=cache.counts.dual_originals.saturating_add(1);}
                    cache.counts.transfer_bytes=cache.counts.transfer_bytes.saturating_add(size);
                    cache.counts.transfer_ms=cache.counts.transfer_ms.saturating_add(copy_ms);
                    if let Ok(mut g)=auto.inner.lock(){if let Some(e)=g.entries.get_mut(&record.token){e.transport_failures=0;}}
                    if cache.priority_active{cache.priority_done.insert(c.f.path.clone(),(c.f.size,c.f.modified,c.uuid.clone()));}
                    cache.pending.pop_front();
                    cache.counts.remaining_page=cache.pending.len();
                    report_progress(auto,&record.token,cache);
                }
                Outcome::Fail { retryable, .. } => {
                    let _=jobs.fail(job.id,retryable,"Wi-Fi: не удалось сохранить оригинал");
                    return Err("Не удалось сохранить оригинал. Проверьте архив".into());
                }
            }
            transferred += 1;
        }
        let finished = cache.page_last && cache.pending.is_empty() && cache.priority_paths.is_empty() && !cache.priority_active && !paused;
        if finished {
            if connection.stat_catalog_revision().await?!=cache.revision{
                jobs.clear_apple_scan_cursor().map_err(|_|"Очередь недоступна")?;
                cache.refresh_required=true;return Err("Медиатека изменилась, повторим сверку".into());
            }
            #[cfg(feature="experimental-apple-preview-only")]
            finish_preview_check(auto,record,guard,catalog,jobs,registry,cache,&mut connection,sender).await;
            cache.complete = true;
            if !cache.recent_only{
                cache.last_audit=(!cache.resumed_from_disk&&cache.coverage.summary.bounded&&cache.durable_revision.is_valid()).then(Instant::now);
                cache.recent_pending=if cache.last_audit.is_some(){
                    unix_now().map(|now|unresolved_recent_paths(cache,now,&exact_late_history(jobs,device.device_id()))).unwrap_or_default()
                }else{VecDeque::new()};
            }else{
                // Targeted results settle through the exact ordinary path.
                // Keep unavailable/deferred paths for the next short probe.
                cache.recent_pending.retain(|path|!cache.priority_done.contains_key(path));
            }
            jobs.clear_apple_scan_cursor().map_err(|_|"Очередь недоступна")?;
            if cache.resumed_from_disk||cache.counts.missing>0||cache.counts.deferred>0{
                cache.last_full=None;
            }else if !cache.recent_only{
                // Outside DCIM alone is not resolved by repeating the same
                // full traversal every 30 minutes. But unobserved DCIM rows
                // may become available independently of PhotoDB revision.
                cache.last_full=cache.coverage.dcim_settled().then(Instant::now);
            }

            cache.cursor = None;
            cache.page_last = false;
        }
            cache.counts.more_pages=!finished&&!cache.page_last;
        report_progress(auto,&record.token,cache);
        Ok(BatchResult {finished,paused,revision_only:false})
    }
    .await;
    connection.close().await;
    outcome
}
fn run_one(
    app: AppHandle,
    auto: AutoState,
    record: BindingRecord,
    cache: &mut Option<ScanCache>,
    force: bool,
    sender: watch::Sender<bool>,
    cancel: lan::Cancel,
) -> Result<BatchResult, String> {
    if auto.stop.load(Ordering::Acquire) || *sender.borrow() || boundary_held(&auto,&record.token) {
        return Err("Синхронизация остановлена".into());
    }
    report(&auto,&record.token,"archive_check",Some("Проверяем привязанный архив"));
    let data = commands::installation_data(&app)?;
    let guard = ArchiveGuard::open(&record.archive).map_err(binding_error)?;
    let meta = ipixly_core::metadata::existing_install_metadata(guard.root(), &data)
        .map_err(|_| "Каталог архива недоступен")?;
    let worker = {
        let state = app.state::<Mutex<AppState>>();
        let s = state.lock().map_err(|_| "Медиатека недоступна")?;
        s.archive_worker(guard.root(), &meta)
    };
    if *sender.borrow() {
        return Err("Синхронизация остановлена".into());
    }
    // An active archive already holds the OS writer lease; acquire its gate.
    // For every other archive, acquire the exact same exclusive OS lock.
    report(&auto,&record.token,"queue_check",Some("Проверяем очередь архива"));
    let _active = worker
        .as_ref()
        .map(|w| w.gate.try_lock().map_err(|_| "Очередь занята"))
        .transpose()?;
    let _inactive = if worker.is_none() {
        Some(inactive_lease(&meta)?)
    } else {
        None
    };
    report(&auto,&record.token,"archive_check",Some("Проверяем каталог архива"));
    let catalog = Catalog::open(&meta.join("catalog.db")).map_err(|_| "Каталог недоступен")?;
    let jobs = JobManager::open(&meta.join("queue.db")).map_err(|_| "Очередь недоступна")?;
    let registry = Registry::open(&registry_path(&app)?).map_err(binding_error)?;
    if worker.is_none() {
        jobs.recover_stuck().map_err(|_| "Очередь недоступна")?;
    }
    registry
        .authorize(&record.device, &guard, &catalog, &jobs)
        .map_err(binding_error)?;
    if !idle(worker.as_deref(), &jobs) {
        report(&auto,&record.token,if queue_paused(worker.as_deref(),&jobs){"queue_paused"}else{"queue_check"},None);
        return Err("Очередь приостановлена или занята".into());
    }
    jobs.retire_legacy_wifi_retry_grants().map_err(|_|"Очередь недоступна")?;
    let store = Store::new(guard.root()).map_err(|_| "Архив недоступен")?;
    crate::usb::runtime()?.block_on(with_lan_connection(
        &app,
        &auto,
        &record,
        &guard,
        &catalog,
        &jobs,
        &store,
        worker.as_deref(),
        &registry,
        cache,
        force,
        &sender,
        &cancel,
    ))
}
fn settle_entry(e:&mut Entry,result:Result<BatchResult,String>,cache:Option<ScanCache>)->bool{
    let stopped=e.cancel.take().is_some_and(|s|*s.borrow());e.active_archive=None;e.transfers=None;e.revision_only=false;
    if e.drain||e.queue_control!="running"{
        clear_preview_intent(e);
        e.drain=false;
        e.cache=if std::mem::take(&mut e.discard_cache)||stopped{None}else{cache};
        if e.cache.is_none(){e.queued=0;e.counts=None;e.coverage=None;}
        e.phase=match e.queue_control.as_str(){"paused"=>"paused","cancelled"=>"cancelled",_=>"continuing"};
        e.detail=None;e.pass_active=false;e.due=Instant::now();return false;
    }
    if stopped{clear_preview_intent(e);e.pass_active=false;
        e.cache=None;e.phase="paused";e.detail=None;e.queued=0;e.counts=None;e.coverage=None;e.due=Instant::now()+WAIT;return false;
    }
    e.cache=cache;
    if let Some(c)=e.cache.as_ref(){e.counts=Some(c.counts);e.queued=c.pending.len();if !c.recent_only||e.coverage.is_none(){e.coverage=Some(c.coverage.snapshot(c.complete&&!c.recent_only&&!c.resumed_from_disk));}}
    match result {
        Ok(r)=>{
            e.transport_failures=0;e.connect_misses=0;e.revision_only=r.revision_only;
            let counts=e.counts.unwrap_or_default();
            let recent=e.cache.as_ref().is_some_and(|c|c.recent_only);
            let resumed=e.cache.as_ref().is_some_and(|c|c.resumed_from_disk);
            let unresolved=counts.missing>0||counts.deferred>0;
            let incomplete=e.coverage.as_ref().is_some_and(|c|c.full&&c.settled_dcim.saturating_add(c.removed_dcim)<c.visible_dcim);
            let limited=e.coverage.as_ref().is_some_and(|c|c.full&&(c.non_dcim_visible>0||c.removed_dcim>0));
            let coverage_unknown=e.coverage.as_ref().is_none_or(|c|!c.bounded||(!recent&&!resumed&&!c.full));

            e.phase=if r.paused{"queue_busy"}else if r.finished&&unresolved{"partial"}else if r.finished&&recent{"recent_ready"}else if r.finished&&(resumed||incomplete||coverage_unknown){"partial"}else if r.finished&&limited{"limited"}else if r.finished{"ready"}else{"continuing"};
            e.detail=Some(if r.revision_only{"Изменений в метаданных не обнаружено. Оригиналы не пересверялись."}else if r.paused{"Ждём завершения текущего действия с архивом."}else if r.finished{
                if unresolved{"Проверка доступных файлов закончена; часть требует отдельного решения."}
                else if resumed{"Продолженная проверка завершена; далее полная сверка."}
                else if recent{"Быстрая проверка; не вся медиатека."}
                else if incomplete{"Проверка закончена; часть объектов ещё не подтверждена в архиве."}
                else if limited{"Доступные оригиналы сверены; отдельно показаны удалённые вами и недоступные для прямого импорта объекты."}
                else if coverage_unknown{"Проверка доступных файлов закончена; полнота не подтверждена."}
                else {"Проверка медиатеки завершена."}
            }else{"Продолжим со следующей части."});
            // Unknown revision/full coverage cannot safely use the short
            // unchanged probe; retain the previous 30min audit schedule.
            let repeat=if e.cache.as_ref().is_some_and(|c|c.last_audit.is_none()&&!c.resumed_from_disk){INCOMPLETE_AUDIT}else{NORMAL};
            e.due=Instant::now()+if e.force{Duration::ZERO}else if r.paused{Duration::from_secs(3)}else if r.finished&&resumed{Duration::from_secs(30)}else if r.finished{repeat}else{Duration::from_secs(3)};
            e.pass_active=!r.finished;
            r.finished&&!r.revision_only&&!resumed&&!recent&&!unresolved&&!incomplete&&!coverage_unknown&&!limited
        }
        Err(err)=>{
            clear_preview_intent(e);
            let (mut phase,mut detail,mut delay)=failure_stage(e.phase);
            // No socket is active during an error wait. Preserve the pass
            // cache but advertise only the bounded first two reconnect attempts.
            e.pass_active=false;
            if is_connect_miss(e.phase,&err){
                e.connect_misses=e.connect_misses.saturating_add(1);
                e.transport_failures=e.transport_failures.saturating_add(1);
                delay=transport_backoff(e.connect_misses);
                if e.connect_misses<=2 {
                    phase="reconnecting";detail="Повторяем подключение к iPhone.";e.pass_active=true;
                }else{
                    phase="phone_wait";detail=transport_reason(&err).unwrap_or(detail);
                }
            }else if is_locator_conflict(&err){
                e.connect_misses=0;phase="phone_wait";detail=transport_reason(&err).unwrap_or(detail);
                delay=Duration::from_secs(60);
            }else if let Some((reason,retry))=metadata_reason(&err).filter(|_|matches!(e.phase,"catalog_check"|"metadata_read")){
                phase="metadata_wait";detail=reason;delay=retry;
            }else if let Some(reason)=transport_reason(&err){
                detail=reason;e.transport_failures=e.transport_failures.saturating_add(1);
                delay=transport_backoff(e.transport_failures);
                if matches!(err.as_str(),"Apple paired TLS failed"|"Apple pair identity changed"|"Apple authenticated identity mismatch"|"Encrypted Apple service required"){phase="trust_wait";delay=WAIT;}
                if err=="Disconnect the selected iPhone cable manually first"{phase="usb_wait";delay=Duration::from_secs(30);}
            }else if matches!(e.phase,"connecting"|"listing"|"syncing"|"metadata_read"|"catalog_check")&&e.cache.as_ref().is_some_and(|c|!c.complete){
                e.transport_failures=e.transport_failures.saturating_add(1);delay=transport_backoff(e.transport_failures);
            }
            if !is_connect_miss(e.phase,&err){e.connect_misses=0}
            e.phase=phase;e.detail=Some(detail);e.due=Instant::now()+delay;
            false
        }
    }
}
fn finish_cycle(app:&AppHandle,auto:&AutoState,id:&str,result:Result<BatchResult,String>,cache:Option<ScanCache>){
    let completed=auto.inner.lock().ok().and_then(|mut rt|rt.entries.get_mut(id).map(|e|settle_entry(e,result,cache))).unwrap_or(false);
    if completed{if let Ok(p)=registry_path(app){if let Ok(reg)=Registry::open(&p){let _=reg.mark_synced(id);}}}
}
pub(crate) fn check_enabled_now(app: &AppHandle) {
    let Ok(records) = read_records(app) else { return };
    let auto = app.state::<AutoState>();
    let Ok(mut state) = auto.inner.lock() else { return };
    for record in records.iter().filter(|r| r.enabled && r.queue_control == "running" && r.network_key.is_some()) {
        let entry = state.entries.entry(record.token.clone()).or_insert_with(Entry::new);
        if entry.cancel.is_none() && entry.queue_control == "running" { entry.due = Instant::now(); }
    }
    auto.wake.notify_one();
}

pub(crate) fn start(app: AppHandle) {
    let auto = app.state::<AutoState>().inner().clone();
    tauri::async_runtime::spawn(async move {
        loop {
            if auto.stop.load(Ordering::Acquire) {
                break;
            }
            let records = match read_records(&app) {
                Ok(r) => r,
                Err(_) => {
                    // A busy registry at startup should not suppress every archive for five minutes.
                    tokio::time::sleep(Duration::from_secs(15)).await;
                    continue;
                }
            };
            loop {
                let pass = {
                    let Ok(mut state) = auto.inner.lock() else { return };
                    if auto.stop.load(Ordering::Acquire)
                        || auto.suspended.load(Ordering::Acquire)
                        || crate::mini::automatic_paused()
                    {
                        break;
                    }
                    state.take_due(&records, Instant::now())
                };
                let Some(pass) = pass else { break };
                let app = app.clone();
                let auto = auto.clone();
                tauri::async_runtime::spawn(async move {
                    let ScheduledPass { record, mut cache, force, sender, cancel } = pass;
                    let id = record.token.clone();
                    let worker_app = app.clone();
                    let worker_auto = auto.clone();
                    let (result, cache) = tauri::async_runtime::spawn_blocking(move || {
                        let result = run_one(worker_app, worker_auto, record, &mut cache, force, sender, cancel);
                        (result, cache)
                    }).await.unwrap_or_else(|_| (Err("Синхронизация прервана".into()), None));
                    finish_cycle(&app, &auto, &id, result, cache);
                    auto.wake.notify_one();
                });
            }
            tokio::select! {
                _ = auto.wake.notified() => {}
                _ = tokio::time::sleep(SCHEDULER_POLL) => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature="experimental-cloud-phone-roster")]
    #[test]
    fn cloud_roster_binding_is_exact_but_wifi_pause_is_independent(){
        let root=PathBuf::from("fixture-archive");let binding="a".repeat(64);
        let record=BindingRecord{queue_control:"paused".into(),token:binding.clone(),device:Enrollment::from_verified_usb("1234",[1;32],"fixture._apple-mobdev2._tcp.local").unwrap(),archive:root.clone(),enabled:false,label:"Fixture".into(),network_key:Some([2;32]),last_sync:None};
        let selected=cloud_phone_record(vec![record.clone()],&binding,&root).unwrap();assert!(!selected.enabled);assert_eq!(selected.queue_control,"paused");
        assert!(cloud_phone_record(vec![record.clone(),record.clone()],&binding,&root).is_err());
        assert!(cloud_phone_record(vec![record.clone()],&binding,&PathBuf::from("other")).is_err());
        let mut changed=record.clone();changed.network_key=Some([3;32]);assert!(!same_cloud_phone_record(&record,&changed));
        changed=record.clone();changed.enabled=true;changed.queue_control="running".into();assert!(same_cloud_phone_record(&record,&changed));
    }
    #[cfg(feature="experimental-cloud-phone-roster")]
    #[tokio::test]
    async fn cloud_roster_cancellation_drains_worker_instead_of_dropping_it(){
        let (sender,mut receiver)=watch::channel(false);
        let stop=AtomicBool::new(false);let settled=AtomicBool::new(false);
        let operation=async{
            stop.store(true,Ordering::Release);
            receiver.changed().await.unwrap();assert!(*receiver.borrow());
            settled.store(true,Ordering::Release);7
        };
        let outcome=drive_cloud_phone_roster(&sender,operation,||stop.load(Ordering::Acquire)).await;
        assert_eq!(outcome,7);assert!(settled.load(Ordering::Acquire));assert!(*sender.borrow());
    }


    #[cfg(feature="experimental-apple-preview-only")]
    #[test]
    fn preview_intent_only_complete_current_idle_binding_and_revoked_on_pause(){
        let mut e=Entry::new();assert!(!arm_preview_check(&mut e));
        let mut c=cache_fixture();c.complete=true;c.coverage.summary.visible_dcim=1;c.coverage.summary.observed_dcim=0;c.coverage.summary.bounded=true;c.resumed_from_disk=true;
        e.cache=Some(c);assert!(!arm_preview_check(&mut e));
        e.cache.as_mut().unwrap().resumed_from_disk=false;e.pass_active=true;assert!(!arm_preview_check(&mut e));
        e.pass_active=false;assert!(arm_preview_check(&mut e));assert!(!arm_preview_check(&mut e));
        assert_eq!(e.preview_intent.as_ref().unwrap().scope,e.cache.as_ref().unwrap().scope);
        apply_control(&mut e,"paused");assert!(e.preview_intent.is_none());
        assert_eq!(e.preview_check.unwrap().phase,"unavailable");
        assert!(!arm_preview_check(&mut e));
    }
    #[test]
    fn wifi_hold_drains_current_and_resume_does_not_revoke_boundary(){
        let mut e=Entry::new();let (sender,_)=lan::Cancel::channel();
        e.cancel=Some(sender.clone());e.pass_active=true;
        apply_control(&mut e,"paused");assert!(e.drain);assert!(!*sender.borrow());
        apply_control(&mut e,"running");assert!(e.drain);assert!(!*sender.borrow());
        assert!(!settle_entry(&mut e,Ok(BatchResult{finished:false,paused:true,revision_only:false}),None));
        assert_eq!(e.queue_control,"running");assert!(!e.drain);assert!(e.cancel.is_none());
        e.cancel=Some(sender.clone());apply_control(&mut e,"cancelled");
        assert!(e.drain&&e.discard_cache);assert!(!*sender.borrow());
        assert!(!settle_entry(&mut e,Ok(BatchResult{finished:false,paused:true,revision_only:false}),None));
        assert_eq!(e.phase,"cancelled");assert!(!e.pass_active);assert!(e.cache.is_none());
    }
    fn candidate() -> Candidate {
        Candidate {
            f: UsbFile {
                path: "/DCIM/100APPLE/IMG_1.JPG".into(),
                name: "IMG_1.JPG".into(),
                size: 5,
                modified: 1_700_000_000_000_000_000,
                rel: "imported/2023-11/IMG_1.JPG".into(),
                iso: "2023-11-14T00:00:00Z".into(),
                verified_metadata: Some(crate::usb::VerifiedUsbMetadata {
                    captured_iso: Some("2023-11-14T00:00:00Z".into()),
                    tz_offset_minutes: Some(0),
                    favorite: None,
                    albums: vec![],
                    collections: vec![],
                    location: None,
                    subtypes: vec![],
                }),
            },
            uuid: Some("12345678-1234-1234-1234-123456789012".into()),
        }
    }
    fn cache_fixture()->ScanCache{
        let dir=tempfile::tempdir().unwrap();
        let db=dir.path().join("Photos.sqlite");
        std::fs::write(&db,include_bytes!("test_fixtures/apple_metadata_db.bin")).unwrap();
        std::fs::write(dir.path().join("Photos.sqlite-wal"),include_bytes!("test_fixtures/apple_metadata_wal.bin")).unwrap();
        let index=ipixly_core::apple_metadata::read_photo_db(&db).unwrap();
        let coverage=CoverageTracker::new(&index);
        ScanCache{index,coverage,revision:lan::CatalogRevision{db:(100,1),wal:None},durable_revision:AppleScanRevision{db:(100,1),wal:None,snapshot_sha256:[7;32]},snapshot_obtained:Instant::now(),scope:[1;32],generation:0,page_dirty:true,checkpoint_blocked:false,refresh_required:false,resumed_from_disk:false,cursor:Some(UsbCursor{folder:"100APPLE".into(),name:"IMG_1.JPG".into()}),priority_paths:VecDeque::new(),priority_active:false,priority_attempts:0,priority_done:HashMap::new(),late_novel:Default::default(),late_unseen:Default::default(),late_retry_round:0,
            pending:VecDeque::from([candidate()]),page_last:false,complete:false,last_full:None,last_audit:None,recent_pending:VecDeque::new(),recent_only:false,
            counts:SyncCounts{new_files:2,known:414,listed:417,remaining_page:1,more_pages:true,..Default::default()},refresh_metadata:false}
    }
    #[test]
    fn due_checks_are_independent_and_keep_their_archive_after_disconnect() {
        fn record(device: &str, label: &str, archive: &str) -> BindingRecord {
            BindingRecord {
                queue_control: "running".into(),
                token: label.into(),
                device: Enrollment::from_verified_usb(
                    device, [1; 32], &format!("{label}._apple-mobdev2._tcp.local")
                ).unwrap(),
                archive: archive.into(),
                enabled: true,
                label: label.into(),
                network_key: Some([3; 32]),
                last_sync: None,
            }
        }
        let records = [
            record("aabb", "one", "archive-a"),
            record("ccdd", "two", "archive-b"),
            record("eeff", "three", "archive-c"),
        ];
        let now = Instant::now();
        let mut rt = RuntimeState::default();
        assert!(rt.take_due(&records, now).is_none());
        let due = now + ARRIVAL;
        rt.entries.get_mut("one").unwrap().due = due - Duration::from_secs(1);
        let first = rt.take_due(&records, due).unwrap();
        assert_eq!(first.record.token, "one");
        let second = rt.take_due(&records, due).unwrap();
        assert_eq!(second.record.token, "two");
        assert!(rt.take_due(&records, due).is_none());
        assert!(rt.turn_waiting(&records, due));
        assert!(!rt.turn_waiting(&records[..2], due));

        let a = rt.entries.get_mut("one").unwrap();
        a.phase = "connecting";
        assert!(!settle_entry(a, Err("Apple Bonjour service absent".into()), None));
        assert_eq!(a.phase, "reconnecting");
        let retry = a.due;
        assert!(rt.entries["two"].cancel.is_some());
        assert!(!rt.turn_waiting(&records, due));
        assert!(!*second.sender.borrow());
        rt.entries.get_mut("three").unwrap().due = retry - Duration::from_secs(1);
        let third = rt.take_due(&records, retry - Duration::from_secs(1)).unwrap();
        assert_eq!(third.record.token, "three");

        let c = rt.entries.get_mut("three").unwrap();
        apply_control(c, "paused");
        assert!(!settle_entry(c, Ok(BatchResult { finished: false, paused: true, revision_only: false }), None));
        assert!(rt.take_due(&records, retry - Duration::from_millis(1)).is_none());
        let recovered = rt.take_due(&records, retry).unwrap();
        assert_eq!(recovered.record.archive, first.record.archive);
        assert_eq!(recovered.record.device.device_id(), first.record.device.device_id());
        assert_ne!(recovered.record.archive, second.record.archive);
    }

    #[test]
    fn seven_registered_archives_share_two_wifi_slots_and_retry_independently() {
        let fixture = tempfile::tempdir().unwrap();
        let registry_path = fixture.path().join("apple-archive-bindings.db");
        let mut registry = Registry::open(&registry_path).unwrap();
        for number in 1..=7u8 {
            let label = format!("fixture-{number}");
            let root = fixture.path().join(&label);
            std::fs::create_dir(&root).unwrap();
            let archive = crate::state::Archive::open(root).unwrap();
            let guard = ArchiveGuard::open(&archive.root).unwrap();
            let device = Enrollment::from_verified_usb(
                &format!("{number:04x}"),
                [number; 32],
                &format!("{label}._apple-mobdev2._tcp.local"),
            ).unwrap();
            registry.bind_named(&device, &guard, &archive.catalog, &archive.jobs, &label, [1; 32]).unwrap();
        }
        drop(registry);
        let records = Registry::open(&registry_path).unwrap().records().unwrap();
        assert_eq!(records.len(), 7);
        assert_eq!(records.iter().map(|record| &record.archive).collect::<std::collections::HashSet<_>>().len(), 7);

        let now = Instant::now();
        let mut state = RuntimeState::default();
        assert!(state.take_due(&records, now).is_none());
        for entry in state.entries.values_mut() { entry.due = now; }
        let unavailable = state.take_due(&records, now).unwrap();
        let other = state.take_due(&records, now).unwrap();
        assert_eq!(unavailable.record.archive, records[0].archive);
        assert_eq!(other.record.archive, records[1].archive);
        assert!(state.take_due(&records, now).is_none());
        assert!(state.turn_waiting(&records, now));

        let first = state.entries.get_mut(&unavailable.record.token).unwrap();
        first.phase = "connecting";
        assert!(!settle_entry(first, Err("Apple Bonjour service absent".into()), None));
        let retry = first.due;
        for expected in &records[2..] {
            let next = state.take_due(&records, now).unwrap();
            assert_eq!(next.record.archive, expected.archive);
            assert_eq!(next.record.device.device_id(), expected.device.device_id());
            assert_eq!(state.active_count(), 2);
            assert!(state.take_due(&records, now).is_none());
            assert!(!*other.sender.borrow());
            let entry = state.entries.get_mut(&expected.token).unwrap();
            settle_entry(entry, Ok(BatchResult { finished: true, paused: false, revision_only: false }), None);
            assert!(entry.cancel.is_none());
            assert!(!entry.pass_active);
        }
        assert!(state.take_due(&records, now).is_none());
        let recovered = state.take_due(&records, retry).unwrap();
        assert_eq!(recovered.record.archive, unavailable.record.archive);
        assert_eq!(recovered.record.device.device_id(), unavailable.record.device.device_id());
        assert!(!*other.sender.borrow());
        assert_eq!(state.active_count(), 2);
    }

    #[test]
    fn enrollment_resolves_device_before_network_and_never_rebinds(){
        fn record(id:&str,name:&str,path:&str,pin:u8,net:u8)->BindingRecord{
            BindingRecord{queue_control:"paused".into(),token:name.into(),
                device:Enrollment::from_verified_usb(id,[pin;32],&format!("{name}._apple-mobdev2._tcp.local")).unwrap(),
                archive:PathBuf::from(path),enabled:true,label:name.into(),network_key:Some([net;32]),last_sync:Some("synthetic".into())}
        }
        let rows=vec![record("aabb","one",r"J:\A",1,3),record("ccdd","two",r"J:\B",2,4)];
        let a=&rows[0].archive;let b=&rows[1].archive;let fresh=Path::new(r"J:\C");
        assert_eq!(enrollment_binding(&rows,b,"ccdd",Some("two")).unwrap().unwrap().network_key,Some([4;32]));
        assert!(enrollment_binding(&rows,fresh,"ccdd",None).err().unwrap().contains("другому архиву"));
        assert!(enrollment_binding(&rows,a,"ccdd",None).err().unwrap().contains("другому архиву"));
        assert!(enrollment_binding(&rows,a,"eeff",None).err().unwrap().contains("другому устройству"));
        assert!(enrollment_binding(&rows,b,"aabb",Some("two")).err().unwrap().contains("другой iPhone"));
        assert!(enrollment_binding(&rows,fresh,"eeff",None).unwrap().is_none());
        let mut changed=rows[1].clone();changed.network_key=Some([9;32]);
        assert!(!same_enrollment_binding(Some(&rows[1]),Some(&changed)));
        assert!(same_enrollment_binding(Some(&rows[1]),Some(&rows[1])));
        assert!(!same_enrollment_binding(None,Some(&rows[1])));
        assert_eq!(rows[1].queue_control,"paused");assert!(rows[1].last_sync.is_some());
        assert!(enroll_error("Connect iPhone using USB").contains("не найдено"));
        assert!(enroll_error("Selected iPhone is not connected by cable").contains("ранее"));
        assert!(enroll_error("No existing Apple trust record").contains("Нет сохранённого доверия"));
    }
    #[test]
    fn unchanged_revision_probe_never_becomes_new_full_sync_and_due_is_ten_minutes(){
        assert_eq!(NORMAL,Duration::from_secs(600));assert_eq!(ARRIVAL,Duration::from_secs(60));
        assert_eq!(INCOMPLETE_AUDIT,Duration::from_secs(1800));assert_eq!(FULL,Duration::from_secs(21600));
        let now=Instant::now();let mut c=cache_fixture();c.complete=true;c.pending.clear();c.last_audit=Some(now);c.last_full=Some(now);c.snapshot_obtained=now;
        let rows:Vec<_>=c.coverage.rows.keys().copied().collect();
        for row in rows{c.coverage.mark(row,OBSERVED|ELIGIBLE|SETTLED);}
        c.coverage.summary.non_dcim_visible=0;
        assert!(c.coverage.dcim_settled());
        assert_eq!(followup_mode(&c,false,now+NORMAL),Followup::RevisionOnly);
        assert_eq!(followup_mode(&c,false,now+FULL-Duration::from_secs(1)),Followup::RevisionOnly);
        assert_eq!(followup_mode(&c,false,now+FULL),Followup::FullAudit);
        assert!(!refresh_snapshot(Some(&c),&c.revision,false,now+NORMAL));
        assert!(!refresh_snapshot(Some(&c),&c.revision,false,now+FULL-Duration::from_secs(1)));
        assert!(refresh_snapshot(Some(&c),&c.revision,false,now+FULL));
        assert!(refresh_snapshot(Some(&c),&lan::CatalogRevision{db:(100,2),wal:None},false,now));
        assert!(refresh_snapshot(Some(&c),&c.revision,true,now));
        assert!(refresh_snapshot(None,&c.revision,false,now));
        let mut e=Entry::new();let old_counts=c.counts;
        assert!(!settle_entry(&mut e,Ok(BatchResult{finished:true,paused:false,revision_only:true}),Some(c)));
        assert!(e.revision_only&&!e.pass_active);assert_eq!(e.phase,"ready");
        let c=e.cache.as_ref().unwrap();assert_eq!(c.last_audit,Some(now));assert_eq!(c.last_full,Some(now));
        assert_eq!(e.counts.unwrap().known,old_counts.known);
        assert!(e.due.saturating_duration_since(Instant::now())>=NORMAL-Duration::from_secs(1));
        assert!(e.due.saturating_duration_since(Instant::now())<=NORMAL);
        e.phase="connecting";
        assert!(!settle_entry(&mut e,Err("Apple Bonjour service absent".into()),None));
        assert!(!e.revision_only);assert!(e.due<=Instant::now()+Duration::from_secs(5));
    }
    #[test]
    fn incomplete_full_audit_stays_thirty_minutes_and_only_recent_unresolved_are_polled(){
        let now=Instant::now();let mut c=cache_fixture();c.complete=true;c.last_audit=Some(now);c.last_full=None;c.snapshot_obtained=now;c.pending.clear();
        assert_eq!(followup_mode(&c,false,now+NORMAL),Followup::RevisionOnly);
        assert_eq!(followup_mode(&c,false,now+INCOMPLETE_AUDIT),Followup::FullAudit);
        // The 30-min partial traversal does not copy a fresh DB every time.
        assert!(!refresh_snapshot(Some(&c),&c.revision,false,now+INCOMPLETE_AUDIT));
        // A stale snapshot is refreshed at the next due ordinary audit,
        // never an extra full scan merely because the snapshot age passed 6h.
        c.last_audit=Some(now+FULL);
        assert!(!refresh_snapshot(Some(&c),&c.revision,false,now+FULL+NORMAL));
        assert!(refresh_snapshot(Some(&c),&c.revision,false,now+FULL+INCOMPLETE_AUDIT));
        c.last_audit=Some(now);
        assert_eq!(followup_mode(&c,true,now+NORMAL),Followup::FullAudit);
        let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("Photos.sqlite");
        std::fs::write(&path,include_bytes!("test_fixtures/late_retry_synthetic.bin")).unwrap();
        c.index=ipixly_core::apple_metadata::read_photo_db(&path).unwrap();c.coverage=CoverageTracker::new(&c.index);
        c.coverage.mark(1,OBSERVED|ELIGIBLE|SETTLED);
        c.recent_pending=unresolved_recent_paths(&c,1_800_000_000,&ExactHistory::new());
        assert_eq!(c.recent_pending.iter().cloned().collect::<Vec<_>>(),vec!["/DCIM/100APPLE/LATE_A.JPG","/DCIM/100APPLE/LATE_B.HEIC"]);
        assert_eq!(followup_mode(&c,false,now+NORMAL),Followup::RecentCandidates);
        let pending=take_recent_probe(&mut c.recent_pending,&c.index,1_800_000_000+16*60);
        assert_eq!(pending.len(),2);assert_eq!(c.recent_pending.len(),2);
        assert!(take_recent_probe(&mut c.recent_pending,&c.index,1_800_000_000+24*60*60+60).is_empty());
        assert!(c.recent_pending.is_empty());
        c.resumed_from_disk=true;assert_eq!(followup_mode(&c,false,now+NORMAL),Followup::FullAudit);
        c.resumed_from_disk=false;c.refresh_required=true;assert_eq!(followup_mode(&c,false,now+NORMAL),Followup::FullAudit);
        c.refresh_required=false;c.complete=false;assert!(!refresh_snapshot(Some(&c),&c.revision,true,now));
    }
    #[test]
    fn late_retry_batch_is_bounded_and_second_round_rotates_fresh_cohort(){
        let cache=cache_fixture();
        let template=cache.index.assets().next().unwrap().clone();
        let rows:Vec<_>=(0..40).map(|i|{
            let mut a=template.clone();a.path=format!("/DCIM/100APPLE/SYNTH_{i}.JPG");a.captured_unix_seconds=Some(i);a
        }).collect();
        let first=bounded_late_paths(rows.iter().collect(),0);
        let second=bounded_late_paths(rows.iter().collect(),1);
        assert_eq!(first.len(),16);assert_eq!(second.len(),16);
        assert!(first.iter().all(|p|!second.contains(p)));
        assert_eq!(first[0],"/DCIM/100APPLE/SYNTH_39.JPG");
        assert_eq!(second[0],"/DCIM/100APPLE/SYNTH_23.JPG");
    }
    #[test]
    fn late_retry_only_exact_recent_or_novel_unobserved_and_bounded_rounds(){
        let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("Photos.sqlite");
        std::fs::write(&path,include_bytes!("test_fixtures/late_retry_synthetic.bin")).unwrap();
        let index=ipixly_core::apple_metadata::read_photo_db(&path).unwrap();
        let mut cache=cache_fixture();
        let novel=novel_primary_paths(Some(&cache.index),&index);
        assert!(novel.contains("/DCIM/100APPLE/OLDER.JPG"));
        assert!(!novel.contains("/DCIM/100APPLE/HIDDEN.JPG"));
        assert!(novel_primary_paths(Some(&index),&index).is_empty());
        cache.index=index;cache.coverage=CoverageTracker::new(&cache.index);
        cache.page_last=true;cache.pending.clear();cache.coverage.mark(1,OBSERVED|ELIGIBLE|SETTLED);
        let now=1_800_000_000;
        let known=ExactHistory::new();
        assert_eq!(late_retry_plan(&cache,now,&known),vec!["/DCIM/100APPLE/LATE_A.JPG","/DCIM/100APPLE/LATE_B.HEIC"]);
        // Fresh reconstruction does not need an old in-memory snapshot, and
        // remains eligible when a restart/install exceeds the old 15min cutoff.
        assert_eq!(late_retry_plan(&cache,now+16*60,&known),vec!["/DCIM/100APPLE/LATE_A.JPG","/DCIM/100APPLE/LATE_B.HEIC"]);
        assert!(late_retry_plan(&cache,now+24*60*60+60,&known).iter().all(|p|!p.ends_with("LATE_A.JPG")&&!p.ends_with("LATE_B.HEIC")));
        let mut history=ExactHistory::new();
        let a=cache.index.classify("/DCIM/100APPLE/LATE_A.JPG").unwrap();
        history.entry(a.path.clone()).or_default().insert(a.source_uuid.clone().unwrap());
        assert!(!recent_priority(&cache.index,now+16*60,&history).contains(&a.path));
        assert_eq!(late_retry_plan(&cache,now,&history),vec!["/DCIM/100APPLE/LATE_B.HEIC"]);
        cache.late_novel.insert("/DCIM/100APPLE/OLDER.JPG".into());
        assert_eq!(late_retry_plan(&cache,now,&known).len(),3);
        cache.coverage.mark(2,OBSERVED|ELIGIBLE|SETTLED);
        cache.coverage.mark(4,HISTORY);
        cache.late_retry_round=1;
        assert_eq!(late_retry_plan(&cache,now,&known),vec!["/DCIM/100APPLE/LATE_B.HEIC"]);
        cache.late_retry_round=2;assert!(late_retry_plan(&cache,now,&known).is_empty());
        cache.late_retry_round=0;cache.resumed_from_disk=true;assert!(late_retry_plan(&cache,now,&known).is_empty());
        note_priority_unseen(&mut cache,"/DCIM/100APPLE/LATE_B.HEIC",false,now+16*60);
        note_priority_unseen(&mut cache,"/DCIM/100APPLE/HIDDEN.JPG",false,now);
        assert_eq!(cache.late_unseen.len(),1);
        assert_eq!(late_retry_plan(&cache,now,&known),vec!["/DCIM/100APPLE/LATE_B.HEIC"]);
        // The same exact hint survives a transient connection failure but
        // never makes a resumed or recent-only pass advertised as full.
        let mut e=Entry::new();e.phase="connecting";
        assert!(!settle_entry(&mut e,Err("Apple connection interrupted".into()),Some(cache)));
        let mut cache=e.cache.take().unwrap();
        assert_eq!(late_retry_plan(&cache,now,&known),vec!["/DCIM/100APPLE/LATE_B.HEIC"]);
        assert!(!cache.coverage.snapshot(false).full);
        cache.resumed_from_disk=false;cache.recent_only=true;
        assert_eq!(late_retry_plan(&cache,now,&known),vec!["/DCIM/100APPLE/LATE_B.HEIC"]);
        cache.refresh_required=true;assert!(late_retry_plan(&cache,now,&known).is_empty());
        cache.refresh_required=false;
        note_priority_unseen(&mut cache,"/DCIM/100APPLE/LATE_B.HEIC",true,now);
        assert!(late_retry_plan(&cache,now,&known).is_empty());
        cache.recent_only=false;cache.page_last=false;assert!(late_retry_plan(&cache,now,&known).is_empty());
    }
    #[test]
    fn unobserved_partition_is_disjoint_with_cloud_metadata_overlap_and_no_identifiers(){
        use crate::usb::DirectPathPolicy::*;
        use ipixly_core::apple_metadata::CloudHint;
        let mut source=SourceCoverage{root_entries:Some(Default::default()),..Default::default()};
        let cases=[("/DCIM/100APPLE/a.jpg",Supported,Some("100APPLE")),("/DCIM/101APPLE/b.jpg",Supported,Some("101APPLE")),("/DCIM/100APPLE/sub/c.jpg",Nested,None),("/DCIM/100APPLE/d x.jpg",Unsafe,None),("/DCIM/100APPLE/e.bin",UnsupportedType,Some("100APPLE")),("/DCIM/100APPLE/f.jpg",Supported,Some("100APPLE"))];
        let mut rows=HashMap::new();
        for (i,(path,expected,folder)) in cases.into_iter().enumerate(){
            let (p,f)=crate::usb::direct_path_policy(path);assert_eq!((p,f),(expected,folder));
            assert_eq!(crate::usb::valid_file(path),p==Supported);
            source.hints.insert(i as i64,(p,f.map(str::to_owned),CloudHint{linked:if i==0{Some(true)}else if i==1{Some(false)}else{None},local_state:if i==0{Some(7)}else{None}}));
            rows.insert(i as i64,(None,if i==5{OBSERVED}else{0}));
        }
        source.note_root(&["100APPLE".into(),"100APPLE".into()]);
        let d=source.finish(&rows).unwrap();
        assert_eq!((d.root_seen_path_unobserved,d.root_not_seen,d.nested,d.unsafe_path,d.unsupported_type,d.root_unknown),(1,1,1,1,1,0));
        assert_eq!((d.cloud_linked,d.cloud_unlinked,d.cloud_link_unknown),(1,1,3));assert_eq!(d.cloud_state_as_stored[7],1);assert_eq!(d.cloud_state_as_stored[10],4);
        let json=serde_json::to_string(&d).unwrap();assert!(!json.contains("100APPLE")&&!json.contains("a.jpg"));
    }
    #[test]
    fn coverage_counts_primary_once_and_never_labels_partial_as_complete(){
        assert_eq!(capture_year(Some(1420070400)),Some(2015));
        assert_eq!(capture_year(Some(1483228800)),Some(2017));
        assert_eq!(capture_year(Some(1546300800)),Some(2019));
        assert_eq!(capture_year(Some(1546300799)),Some(2018)); // UTC boundary, no guessed local timezone

        assert_eq!(capture_year(Some(-1)),Some(1969));
        assert_eq!(capture_year(None),None);
        let mut c=cache_fixture();
        // Synthetic rows from three capture years; 2015 is not listed at
        // all, 2017 exists but is unsupported/unavailable, 2019 settled.
        c.coverage=CoverageTracker{
            rows:HashMap::from([(1,(Some(2015),0)),(2,(Some(2017),0)),(3,(Some(2019),0))]),
            years:[2015,2017,2019].into_iter().map(|y|(Some(y),CoverageYear{year:Some(y),visible_dcim:1,..Default::default()})).collect(),
            summary:CoverageDto{visible_dcim:3,bounded:true,..Default::default()},source:Default::default(),
        };
        c.coverage.mark(2,OBSERVED);c.coverage.mark(3,OBSERVED|ELIGIBLE);c.coverage.mark(3,SETTLED);c.coverage.mark(3,SETTLED);
        c.coverage.mark(i64::MAX,OBSERVED|ELIGIBLE|SETTLED); // absent/companion not a primary
        let x=c.coverage.snapshot(false);
        assert_eq!((x.visible_dcim,x.observed_dcim,x.eligible_dcim,x.settled_dcim),(3,2,1,1));assert!(!x.full);
        assert!(!c.coverage.dcim_settled());

        let y=x.years.iter().find(|y|y.year==Some(2015)).unwrap();assert_eq!((y.visible_dcim,y.observed_dcim,y.settled_dcim),(1,0,0));
        c.counts=SyncCounts::default();c.complete=true;
        let mut e=Entry::new();
        assert!(!settle_entry(&mut e,Ok(BatchResult{finished:true,paused:false,revision_only:false}),Some(c)));
        assert_eq!(e.phase,"partial");
        assert!(e.coverage.as_ref().unwrap().full);
        assert!(e.due.saturating_duration_since(Instant::now())>=NORMAL-Duration::from_secs(1));
        // Hydration may later make all three DCIM originals eligible.
        // Outside metadata alone does not block quick checks.
        let mut hydrated=e.cache.take().unwrap().coverage;
        hydrated.mark(1,OBSERVED|ELIGIBLE|SETTLED);
        hydrated.mark(2,ELIGIBLE|SETTLED);
        hydrated.summary.non_dcim_visible=99;
        assert!(hydrated.dcim_settled());
        hydrated.summary.bounded=false;assert!(!hydrated.dcim_settled());

        let mut c=cache_fixture();c.recent_only=true;c.complete=true;
        let mut e=Entry::new();
        assert!(!settle_entry(&mut e,Ok(BatchResult{finished:true,paused:false,revision_only:false}),Some(c)));
        assert_eq!(e.phase,"recent_ready");
    }
    #[cfg(windows)]
    #[test]
    fn old_source_intentional_trash_does_not_become_missing_or_saved(){
        use crate::cleanup_delete::{IntentionalRemoval,RemovalEvidence};
        let t=tempfile::tempdir().unwrap();let store=Store::new(t.path()).unwrap();let cat=Catalog::open(&t.path().join("catalog.db")).unwrap();let jobs=JobManager::open(&t.path().join("q.db")).unwrap();
        let c=candidate();let original=store.root().join(&c.f.rel);std::fs::create_dir_all(original.parent().unwrap()).unwrap();std::fs::write(&original,b"photo").unwrap();
        let sha:String=Sha256::digest(b"photo").iter().map(|b|format!("{b:02x}")).collect();
        let device=cat.device("apple_usb","synthetic",None).unwrap();let id=cat.upsert_asset(device,"synthetic","photo",None,None,false,false,false).unwrap();
        cat.record_resource(id,ipixly_core::catalog::ResourceKind::Original,&c.f.rel,5,&sha).unwrap();
        let job=jobs.claim_independent_wifi("aa",&c.f.path,&c.f.rel,5).unwrap().unwrap();jobs.done_apple(job.id,"apple_wifi",5,&sha,c.f.modified,c.uuid.as_deref()).unwrap();
        assert_eq!(verified_old_with_removals(&cat,&store,&jobs,"aa",&c,false,Some(&mut RemovalEvidence::default())).unwrap(),Previous::Present);
        let opid="op-synthetic-proof-001";let op=store.root().join(".ifoto-trash").join(opid);std::fs::create_dir_all(&op).unwrap();
        let payload=op.join("IMG_1.JPG");std::fs::rename(&original,&payload).unwrap();
        assert_eq!(verified_old_with_removals(&cat,&store,&jobs,"aa",&c,false,Some(&mut RemovalEvidence::default())).unwrap(),Previous::Missing);
        let f=std::fs::File::open(&payload).unwrap();let (vol,idx)=crate::cleanup::cleanup_file_identity(&f).unwrap();drop(f);
        let journal=serde_json::json!({"version":1,"operation_id":opid,"asset_id":id,"rel_path":c.f.rel,"payload":"IMG_1.JPG","size":5,"sha256":sha,"volume":vol,"file_index":idx});
        std::fs::write(op.join("intent.json"),serde_json::to_vec(&journal).unwrap()).unwrap();
        assert_eq!(verified_old_with_removals(&cat,&store,&jobs,"aa",&c,false,Some(&mut RemovalEvidence::default())).unwrap(),Previous::Removed(IntentionalRemoval::InTrash));
        assert!(!original.exists());
        std::fs::write(&original,b"wrong-size").unwrap();
        assert_eq!(verified_old_with_removals(&cat,&store,&jobs,"aa",&c,false,Some(&mut RemovalEvidence::default())).unwrap(),Previous::Missing);
    }
    #[test]
    fn history_exact_current_primary_is_not_current_pass_coverage(){
        let db=tempfile::tempdir().unwrap();let path=db.path().join("Photos.sqlite");std::fs::write(&path,include_bytes!("test_fixtures/source_uuid_synthetic.bin")).unwrap();let index=ipixly_core::apple_metadata::read_photo_db(&path).unwrap();let mut tracker=CoverageTracker::new(&index);
        let asset=index.assets().find(|a|!a.excluded&&a.source_uuid.is_some()).expect("synthetic current UUID");
        let uuid=asset.source_uuid.as_deref().unwrap();
        let t=tempfile::tempdir().unwrap();let store=Store::new(t.path()).unwrap();let cat=Catalog::open(&t.path().join("catalog.db")).unwrap();let jobs=JobManager::open(&t.path().join("q.db")).unwrap();
        std::fs::create_dir_all(t.path().join("imported")).unwrap();
        let rel="imported/synthetic.jpg";let sha="a".repeat(64);
        std::fs::write(t.path().join(rel),b"abc").unwrap();
        let device=cat.device("apple_usb","synthetic",None).unwrap();let id=cat.upsert_asset(device,"synthetic","photo",None,None,false,false,false).unwrap();
        cat.record_resource(id,ipixly_core::catalog::ResourceKind::Original,rel,3,&sha).unwrap();
        let job=jobs.claim_independent_wifi("aa",&asset.path,rel,3).unwrap().unwrap();jobs.done_apple(job.id,"apple_wifi",3,&sha,123,Some(uuid)).unwrap();
        tracker.history_count(&index,&jobs,&cat,&store,"aa");
        assert_eq!(tracker.summary.history_dcim,Some(1));assert_eq!(tracker.summary.history_unconfirmed_dcim,Some(1));assert_eq!(tracker.summary.settled_dcim,0);
        tracker.mark(asset.row_id,OBSERVED|ELIGIBLE|SETTLED);tracker.mark(asset.row_id,SETTLED);
        assert_eq!(tracker.summary.history_unconfirmed_dcim,Some(0));
        tracker.mark(asset.row_id,REMOVED);tracker.mark(asset.row_id,SETTLED);
        assert_eq!(tracker.summary.history_unconfirmed_dcim,Some(0));
        tracker.history_count(&index,&jobs,&cat,&store,"other");assert_eq!(tracker.summary.history_dcim,Some(0));assert_eq!(tracker.summary.history_unconfirmed_dcim,Some(0));
        std::fs::remove_file(t.path().join(rel)).unwrap();tracker.history_count(&index,&jobs,&cat,&store,"aa");assert_eq!(tracker.summary.history_dcim,Some(0));assert_eq!(tracker.summary.history_unconfirmed_dcim,Some(0));
    }
    #[test]
    fn removed_primary_is_accounted_but_not_archived_and_outside_is_not_error(){
        let mut c=cache_fixture();
        c.coverage=CoverageTracker{rows:HashMap::from([(1,(Some(2020),0)),(2,(Some(2020),0))]),years:BTreeMap::from([(Some(2020),CoverageYear{year:Some(2020),visible_dcim:2,..Default::default()})]),summary:CoverageDto{visible_dcim:2,non_dcim_visible:668,bounded:true,history_dcim:Some(2),..Default::default()},source:Default::default()};
        c.coverage.mark(1,OBSERVED|ELIGIBLE|SETTLED);
        c.coverage.mark(2,OBSERVED|ELIGIBLE|REMOVED);c.coverage.mark(2,REMOVED);
        let x=c.coverage.snapshot(true);assert_eq!((x.settled_dcim,x.removed_dcim,x.history_dcim),(1,1,Some(2)));assert!(c.coverage.dcim_settled());
        c.coverage.mark(2,SETTLED);assert_eq!((c.coverage.summary.settled_dcim,c.coverage.summary.removed_dcim),(2,0));
        c.coverage.mark(2,REMOVED);assert_eq!((c.coverage.summary.settled_dcim,c.coverage.summary.removed_dcim),(1,1));
        c.complete=true;c.counts.missing=0;c.counts.in_trash=1;
        let mut e=Entry::new();assert!(!settle_entry(&mut e,Ok(BatchResult{finished:true,paused:false,revision_only:false}),Some(c)));
        assert_eq!(e.phase,"limited");
    }
    #[test]
    fn priority_finds_unseen_behind_thousand_old_and_preserves_same_name_distinction(){
        use ipixly_core::apple_metadata::AppleAsset;
        let mk=|n:i64,path:String|AppleAsset{row_id:n,source_uuid:None,path,captured_unix_seconds:Some(n),timezone_offset_seconds:None,favorite:None,live_photo:false,excluded:false};
        let mut assets=Vec::new();let mut history=AppleHistoryHints::default();
        for n in 1..=1000{let path=format!("/DCIM/100APPLE/IMG_{n:04}.JPG");history.paths.insert(path.clone());assets.push(mk(n,path));}
        let unseen="/DCIM/101APPLE/IMG_0001.JPG";assets.push(mk(0,unseen.into()));
        // Same basename on a different path is not sufficient history.
        assert_eq!(priority_plan(assets.iter(),&history),VecDeque::from([unseen.to_owned()]));
        assets.last_mut().unwrap().excluded=true;assert!(priority_plan(assets.iter(),&history).is_empty());
    }
    #[test]
    fn wifi_idle_ignores_parked_manual_queue_but_not_reset_or_runnable(){
        let t=tempfile::tempdir().unwrap();let j=JobManager::open(&t.path().join("queue.db")).unwrap();
        j.enqueue_usb("aa","/DCIM/100APPLE/A.JPG","a.jpg",5).unwrap();
        assert!(!idle(None,&j));j.park_folder().unwrap();
        assert!(idle(None,&j));assert!(!worker_paused(None,&j));
        j.request_cancel().unwrap();assert!(!idle(None,&j));assert!(worker_paused(None,&j));
        j.settle_cancel().unwrap();assert!(idle(None,&j));
    }
    #[test]
    fn priority_cancelled_job_is_not_a_completed_history_hint(){
        use ipixly_core::apple_metadata::AppleAsset;
        let d=tempfile::tempdir().unwrap();let jobs=JobManager::open(&d.path().join("queue.db")).unwrap();
        let path="/DCIM/100APPLE/CANCELLED.JPG";
        jobs.enqueue_usb("aa",path,"imported/c.jpg",5).unwrap();jobs.request_cancel().unwrap();jobs.settle_cancel().unwrap();
        let hints=jobs.apple_history_hints("aa").unwrap().unwrap();
        let a=AppleAsset{row_id:1,source_uuid:None,path:path.into(),captured_unix_seconds:Some(1),timezone_offset_seconds:None,favorite:None,live_photo:false,excluded:false};
        assert_eq!(priority_plan([&a].into_iter(),&hints),VecDeque::from([path.to_owned()]));
        // Prioritization is never authority to undo explicit cancellation.
        assert!(jobs.claim_auto_apple("aa",path,"imported/c.jpg",5).unwrap().is_none());
    }
    #[test]
    fn priority_interruption_never_advances_full_cursor_and_full_observation_not_double_counted(){
        let mut cache=cache_fixture();cache.priority_active=true;cache.page_dirty=false;
        let candidate=cache.pending.front().unwrap().clone();
        assert!(settled_page(&cache).is_none());
        cache.priority_done.insert(candidate.f.path.clone(),(candidate.f.size,candidate.f.modified,candidate.uuid.clone()));
        let known=cache.counts.known;count_known(&mut cache,&candidate);assert_eq!(cache.counts.known,known);
        let mut changed=candidate.clone();changed.f.modified+=1;count_known(&mut cache,&changed);assert_eq!(cache.counts.known,known+1);
        let mut e=Entry::new();e.phase="syncing";
        assert!(!settle_entry(&mut e,Err("synthetic disconnect".into()),Some(cache)));
        let mut cache=e.cache.take().unwrap();assert!(cache.priority_active);assert!(settled_page(&cache).is_none());
        cache.pending.clear();cache.priority_active=false;cache.page_dirty=true;assert!(settled_page(&cache).is_some());
    }
    #[test]
    fn ahead_is_single_ephemeral_exact_and_not_a_durable_cursor(){
        let mut cache=cache_fixture();
        assert!(next_ahead(&cache,MIN_PREFETCH_FILE,false,false).is_none());
        assert!(next_ahead(&cache,MIN_PREFETCH_FILE-1,true,false).is_none());
        assert!(next_ahead(&cache,MIN_PREFETCH_FILE,true,true).is_none());
        let request=next_ahead(&cache,MIN_PREFETCH_FILE,true,false).unwrap();
        assert!(matches!(request,lan::ScanAhead::Gallery(_)));
        fn draft(cache:&ScanCache,request:lan::ScanAhead)->PendingAhead{
            PendingAhead{request,result:lan::ScanAheadResult::Gallery(crate::usb::UsbGallery{
                files:vec![],next:None,metadata_available:true,media:HashMap::new(),
                scanned_candidates:0,excluded_or_unknown:0,observed_primary_rows:vec![],listed_root_entries:vec![]
            }),received:Instant::now(),scope:cache.scope,generation:cache.generation,revision:cache.durable_revision.clone()}
        }
        let mut ahead=Some(draft(&cache,request.clone()));
        assert!(take_ahead(&cache,&mut ahead,&request).is_none()); // page still pending
        assert!(settled_page(&cache).is_none());
        cache.pending.clear();assert!(settled_page(&cache).is_some());
        let mut ahead=Some(draft(&cache,request.clone()));assert!(take_ahead(&cache,&mut ahead,&request).is_none()); // checkpoint not confirmed
        cache.page_dirty=false;let mut ahead=Some(draft(&cache,request.clone()));
        assert!(take_ahead(&cache,&mut ahead,&request).is_some());assert!(ahead.is_none());
        let mut ahead=Some(draft(&cache,request.clone()));cache.generation+=1;
        assert!(take_ahead(&cache,&mut ahead,&request).is_none());
        let mut ahead=Some(draft(&cache,request.clone()));cache.checkpoint_blocked=true;
        assert!(take_ahead(&cache,&mut ahead,&request).is_none());
        cache.checkpoint_blocked=false;let mut ahead=Some(draft(&cache,request.clone()));
        ahead.as_mut().unwrap().received=Instant::now()-PREFETCH_TTL-Duration::from_secs(1);
        assert!(take_ahead(&cache,&mut ahead,&request).is_none());
        let mut ahead=Some(draft(&cache,request));cache.refresh_required=true;
        assert!(take_ahead(&cache,&mut ahead,&lan::ScanAhead::Priority("other".into())).is_none());
    }
    #[test]
    fn runtime_experiment_requires_explicit_exact_held_lab_archive(){
        let d=tempfile::tempdir().unwrap();
        let a=d.path().join("iPixly-AFC-Lab-1234abcd");let b=d.path().join("iPixly-AFC-Lab-1234abce");let ordinary=d.path().join("ordinary-archive");
        for p in [&a,&b,&ordinary]{std::fs::create_dir(p).unwrap()}
        let held=ArchiveGuard::open(&a).unwrap();
        assert!(!experimental_archive_matches(&held,None,Some(&a)));
        assert!(!experimental_archive_matches(&held,Some("YES"),None));
        assert!(!experimental_archive_matches(&held,Some("YES"),Some(&b)));
        assert!(experimental_archive_matches(&held,Some("YES"),Some(&a)));
        let normal=ArchiveGuard::open(&ordinary).unwrap();
        assert!(!experimental_archive_matches(&normal,Some("YES"),Some(&ordinary)));
    }
    #[test]
    fn dual_held_stage_only_exact_current_scope_and_candidate(){
        let cache=cache_fixture();let c=cache.pending.front().unwrap().clone();
        fn staged(cache:&ScanCache,c:&Candidate)->NextOriginal{
            NextOriginal{candidate:c.clone(),device:"aa".into(),scope:cache.scope,generation:cache.generation,revision:cache.durable_revision.clone(),verified:lan::VerifiedStage{
                stage:tempfile::NamedTempFile::new().unwrap(),sha:"a".repeat(64),copy_ms:0,received:Instant::now()}}
        }
        let mut slot=Some(staged(&cache,&c));
        assert!(take_next_original(&cache,&mut slot,"bb",&c).is_none());assert!(slot.is_none());
        let mut changed=c.clone();changed.f.modified+=1;
        let mut slot=Some(staged(&cache,&c));
        assert!(take_next_original(&cache,&mut slot,"aa",&changed).is_none());
        let mut slot=Some(staged(&cache,&c));slot.as_mut().unwrap().generation+=1;
        assert!(take_next_original(&cache,&mut slot,"aa",&c).is_none());
        let mut slot=Some(staged(&cache,&c));slot.as_mut().unwrap().verified.received=Instant::now()-PREFETCH_TTL-Duration::from_secs(1);
        assert!(take_next_original(&cache,&mut slot,"aa",&c).is_none());
        let mut slot=Some(staged(&cache,&c));assert!(take_next_original(&cache,&mut slot,"aa",&c).is_some());assert!(slot.is_none());
    }
    #[test]
    fn priority_ahead_never_moves_full_cursor(){
        let mut cache=cache_fixture();cache.priority_active=true;cache.page_dirty=false;
        let next="/DCIM/100APPLE/NEXT.JPG";cache.priority_paths.push_back(next.into());
        let request=next_ahead(&cache,MIN_PREFETCH_FILE,true,false).unwrap();
        assert!(matches!(&request,lan::ScanAhead::Priority(x) if x==next));
        assert!(settled_page(&cache).is_none());
        cache.pending.clear();
        let mut ahead=Some(PendingAhead{request:request.clone(),result:lan::ScanAheadResult::Priority(vec![]),
            received:Instant::now(),scope:cache.scope,generation:cache.generation,revision:cache.durable_revision.clone()});
        assert!(matches!(take_ahead(&cache,&mut ahead,&request),Some(lan::ScanAheadResult::Priority(_))));
        assert!(settled_page(&cache).is_none());assert_eq!(cache.cursor.as_ref().unwrap().name,"IMG_1.JPG");
    }
    #[test]
    fn durable_cursor_requires_settled_page_and_never_skips_unresolved(){
        let mut cache=cache_fixture();assert!(settled_page(&cache).is_none());
        cache.pending.pop_front();assert!(settled_page(&cache).is_some());
        cache.checkpoint_blocked=true;assert!(settled_page(&cache).is_none());
        cache.checkpoint_blocked=false;cache.recent_only=true;assert!(settled_page(&cache).is_none());
        cache.recent_only=false;cache.page_dirty=false;assert!(settled_page(&cache).is_none());
    }
    #[test]
    fn transient_transfer_keeps_exact_candidate_cursor_and_counts(){
        let mut e=Entry::new();e.phase="syncing";
        let cache=cache_fixture();
        assert!(!settle_entry(&mut e,Err("synthetic disconnect".into()),Some(cache)));
        assert_eq!(e.phase,"transfer_wait");assert_eq!(e.queued,1);
        let counts=e.counts.unwrap();assert_eq!((counts.new_files,counts.known,counts.remaining_page),(2,414,1));
        let cache=e.cache.take().unwrap();assert_eq!(cache.pending.front().unwrap().f.path,candidate().f.path);
        assert_eq!(cache.cursor.as_ref().unwrap().name,"IMG_1.JPG");
        e.phase="connecting";
        assert!(!settle_entry(&mut e,Err("synthetic offline".into()),Some(cache)));
        assert_eq!(e.phase,"phone_wait");assert_eq!(e.cache.as_ref().unwrap().pending.len(),1);
    }
    #[test]
    fn explicit_cancellation_clears_private_snapshot_and_does_not_complete(){
        let mut e=Entry::new();let (tx,_rx)=watch::channel(false);tx.send_replace(true);e.cancel=Some(tx);
        assert!(!settle_entry(&mut e,Ok(BatchResult{finished:true,paused:false,revision_only:false}),Some(cache_fixture())));
        assert_eq!(e.phase,"paused");assert!(e.cache.is_none());assert!(e.counts.is_none());
    }
    #[test]
    fn downloaded_counts_distinguish_new_restored_and_sha_duplicate(){
        let mut c=SyncCounts::default();
        c.downloaded(false,false);c.downloaded(true,false);c.downloaded(true,true);
        assert_eq!((c.new_files,c.restored,c.rechecked),(1,1,1));
    }
    #[test]
    fn session_checkpoints_keep_same_connection_and_retries_are_bounded(){
        assert!(checkpoint_due(Instant::now(),32,0,0));
        assert!(checkpoint_due(Instant::now(),0,32,0));
        assert!(checkpoint_due(Instant::now(),0,0,4));
        assert!(!checkpoint_due(Instant::now(),31,31,3));
        assert_eq!(transport_backoff(1),Duration::from_secs(5));
        assert_eq!(transport_backoff(20),Duration::from_secs(60));
        assert!(transport_reason("Apple heartbeat stopped").is_some());
        assert!(transport_reason("private synthetic device id").is_none());
        let mut e=Entry::new();e.phase="connecting";
        assert!(!settle_entry(&mut e,Err("Apple Bonjour service absent".into()),Some(cache_fixture())));
        assert_eq!(e.transport_failures,1);
        assert_eq!(e.phase,"reconnecting");assert!(e.pass_active);
        assert!(e.cache.is_some());
    }
    #[test]
    fn transfer_lease_drop_clears_only_its_own_generation(){
        let auto=AutoState::default();auto.inner.lock().unwrap().entries.insert("synthetic".into(),Entry::new());
        let first=MeterLease::start(&auto,"synthetic",6,None,true);
        assert!(auto.inner.lock().unwrap().entries["synthetic"].transfers.is_some());
        let next=MeterLease::start(&auto,"synthetic",8,Some(9),true);
        drop(first);assert!(Arc::ptr_eq(auto.inner.lock().unwrap().entries["synthetic"].transfers.as_ref().unwrap(),&next.meters));
        assert!(next.meters.secondary.as_ref().unwrap().snapshot().is_none());
        drop(next);assert!(auto.inner.lock().unwrap().entries["synthetic"].transfers.is_none());
        let hidden=MeterLease::start(&auto,"synthetic",4,None,false);
        assert!(hidden.meters.primary.snapshot().is_none());drop(hidden);
    }
    #[test]
    fn cooperative_writer_yield_is_scoped_to_its_archive() {
        let auto = AutoState::default();
        let first = Path::new("archive-a");
        let second = Path::new("archive-b");
        {
            let mut state = auto.inner.lock().unwrap();
            for (id, root) in [("a", first), ("b", second)] {
                let mut entry = Entry::new();
                entry.active_archive = Some(root.to_owned());
                state.entries.insert(id.into(), entry);
            }
        }
        let usb = auto.yield_for_writer(first).unwrap();
        let cloud = auto.yield_for_writer(first).unwrap();
        assert!(boundary_held(&auto, "a"));
        assert!(!boundary_held(&auto, "b"));
        assert!(!auto.suspended.load(Ordering::Acquire));
        drop(usb);
        assert!(boundary_held(&auto, "a"));
        drop(cloud);
        assert!(!boundary_held(&auto, "a"));
    }
    #[test]
    fn repair_network_uses_only_exact_unique_original_adapter(){
        let a=LanInterface::test_fixture("adapter-a","network-a",1);
        let b=LanInterface::test_fixture("adapter-b","network-a",2);
        let a_alias=LanInterface::test_fixture("adapter-a","network-a",3);
        let moved=LanInterface::test_fixture("adapter-a","network-b",1);
        let key=network_key(&a).unwrap();
        assert_eq!(bound_lan_from(vec![b.clone(),a.clone()],key).unwrap(),a);
        assert!(bound_lan_from(vec![b,moved],key).is_err());
        assert!(bound_lan_from(vec![a,a_alias],key).is_err());
    }
    #[test]
    fn local_prerequisites_recover_quickly_without_repairing_trust(){
        for phase in ["network_check","usb_check"]{
            assert_eq!(failure_stage(phase).2,Duration::from_secs(30));
        }
        assert_eq!(failure_stage("trust_check").2,WAIT);
    }
    #[test]
    fn transient_discovery_retries_twice_then_reports_real_absence_and_never_softens_conflict(){
        let mut e=Entry::new();
        for (i,wanted) in ["reconnecting","reconnecting","phone_wait","phone_wait"].into_iter().enumerate(){
            e.phase="connecting";e.pass_active=true;
            assert!(!settle_entry(&mut e,Err("Apple Bonjour service absent".into()),Some(cache_fixture())));
            assert_eq!(e.phase,wanted);assert_eq!(e.connect_misses,(i+1) as u8);
            assert_eq!(e.pass_active,i<2);assert!(e.cache.is_some());
            assert!(e.due.saturating_duration_since(Instant::now())<=transport_backoff((i+1) as u8));
        }
        for reason in ["Apple Bonjour source ambiguous","Apple pair identity changed","Apple metadata read timed out"]{
            e.phase=if reason=="Apple metadata read timed out"{"metadata_read"}else{"connecting"};e.pass_active=true;
            assert!(!settle_entry(&mut e,Err(reason.into()),None));
            assert!(!e.pass_active);assert_eq!(e.connect_misses,0);
            assert_ne!(e.phase,"reconnecting");assert!(e.detail.is_some());
        }
        e.phase="connecting";
        assert!(!settle_entry(&mut e,Err("Apple Bonjour endpoint absent".into()),None));
        assert_eq!(e.phase,"reconnecting");assert_eq!(e.connect_misses,1);
        apply_control(&mut e,"paused");assert!(!e.pass_active);
        apply_control(&mut e,"running");assert!(e.due<=Instant::now());
        assert_eq!(e.phase,"waiting");
    }
    #[test]
    fn metadata_reasons_are_fixed_distinct_and_do_not_report_completion(){
        use crate::apple_photo_acquisition::AcquisitionError::*;
        let codes=[Unavailable,Timeout,InvalidRemoteFile,TooLarge,Partial,Busy,LocalIo,UnsupportedMetadata];
        let mut reasons=std::collections::BTreeSet::new();
        for code in codes {
            let (reason,delay)=metadata_reason(code.reason()).unwrap();assert!(reasons.insert(reason));assert!(delay>=Duration::from_secs(30));
            let mut e=Entry::new();e.phase="metadata_read";
            assert!(!settle_entry(&mut e,Err(code.reason().into()),None));
            assert_eq!(e.phase,"metadata_wait");assert_eq!(e.detail,Some(reason));
            assert!(e.due.saturating_duration_since(Instant::now())>Duration::from_secs(28));
        }
        assert!(metadata_reason("private device identifier and file path").is_none());
    }
    #[test]
    fn stage_reasons_do_not_conflate_phone_and_queue(){
        assert_eq!(failure_stage("connecting").0,"phone_wait");
        assert_eq!(failure_stage("queue_check").0,"queue_busy");
        assert_eq!(failure_stage("queue_paused").0,"queue_paused");
        assert_eq!(failure_stage("metadata_read").0,"metadata_wait");
        assert_eq!(failure_stage("saving").0,"archive_error");
    }
    #[test]
    fn legacy_usb_baseline_then_skip_missing_old_original() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path()).unwrap();
        let cat = Catalog::open(&t.path().join("catalog.db")).unwrap();
        let jobs = JobManager::open(&t.path().join("queue.db")).unwrap();
        let c = candidate();
        let sha: String = Sha256::digest(b"photo")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        store
            .publish_checked(&b"photo"[..], &c.f.rel, 5, &sha)
            .unwrap();
        cat.register_verified_original(
            "apple_usb",
            "aa",
            None,
            "photo",
            &c.f.rel,
            5,
            &sha,
            ipixly_core::catalog::ImportMetadata {
                taken_at_utc: Some(&c.f.iso),
                date_source: Some(ipixly_core::catalog::DateSource::AppleCapture),
                tz_offset_minutes: Some(0),
                favorite: None,
            },
        )
        .unwrap();
        let id = jobs.enqueue_usb("aa", &c.f.path, &c.f.rel, 5).unwrap();
        assert_eq!(jobs.claim_folder().unwrap().unwrap().id, id);
        jobs.done(id, "apple_usb", 5, &sha).unwrap();
        std::fs::write(t.path().join(&c.f.rel),b"wrong").unwrap();
        assert_eq!(verified_old(&cat,&store,&jobs,"aa",&c,false).unwrap(),Previous::Missing);
        assert_eq!(jobs.apple_observed_hash("aa",&c.f.path,&c.f.rel,5,c.f.modified,c.uuid.as_deref()).unwrap(),None);
        std::fs::write(t.path().join(&c.f.rel),b"photo").unwrap();
        assert_eq!(
            verified_old(&cat, &store, &jobs, "aa", &c, false).unwrap(),
            Previous::Present
        );
        assert_eq!(
            jobs.apple_observed_hash(
                "aa",
                &c.f.path,
                &c.f.rel,
                5,
                c.f.modified,
                c.uuid.as_deref()
            )
            .unwrap(),
            Some(sha)
        );
        std::fs::remove_file(t.path().join(&c.f.rel)).unwrap();
        assert_eq!(
            verified_old(&cat, &store, &jobs, "aa", &c, false).unwrap(),
            Previous::Missing
        );
        let mut changed = candidate();
        changed.f.modified += 1;
        assert_eq!(
            verified_old(&cat, &store, &jobs, "aa", &changed, false).unwrap(),
            Previous::New
        );
        assert_eq!(
            verified_old(&cat, &store, &jobs, "bb", &c, false).unwrap(),
            Previous::New
        );
    }
    #[test]
    fn synthetic_two_phone_wifi_publication_isolated_and_usb_history_shared() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        for (name, device, bytes) in [("phone-a", "aa", b"first"), ("phone-b", "bb", b"other")] {
            let root = tmp.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            let store = Store::new(&root).unwrap();
            let cat = Catalog::open(&root.join("catalog.db")).unwrap();
            let jobs = JobManager::open(&root.join("queue.db")).unwrap();
            let c = candidate();
            let sha: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let job = jobs
                .claim_auto_apple(device, &c.f.path, &c.f.rel, c.f.size)
                .unwrap()
                .unwrap();
            let mut stage =
                tempfile::Builder::new().prefix("usb-").suffix(".part").tempfile_in(store.ensure_staging_dir().unwrap()).unwrap();
            stage.write_all(bytes).unwrap();
            stage.as_file().sync_all().unwrap();
            match importer::publish_apple_stage(&job, &cat, &store, &c.f, stage, &sha, None) {
                Outcome::Done {
                    size,
                    sha,
                    duplicate,
                } => {
                    assert!(!duplicate);
                    jobs.done_apple(
                        job.id,
                        "apple_wifi",
                        size,
                        &sha,
                        c.f.modified,
                        c.uuid.as_deref(),
                    )
                    .unwrap()
                }
                Outcome::Fail { why, .. } => panic!("synthetic verified publication failed: {why}"),
            }
            assert_eq!(
                verified_old(&cat, &store, &jobs, device, &c, true).unwrap(),
                Previous::Present
            );
            let resource = cat.find_resource_by_hash(&sha).unwrap().unwrap();
            assert_eq!(std::fs::read(root.join(resource.rel_path)).unwrap(), bytes);
            // Deliberate explicit USB re-selection would use the same job ID;
            // automatic recheck does NOT enqueue it or duplicate bytes.
            assert_eq!(
                jobs.enqueue_usb(device, &c.f.path, &c.f.rel, c.f.size)
                    .unwrap(),
                job.id
            );
        }
    }
    #[test]
    fn cancellation_and_inhibit_block_new_batch_without_disabling_bindings() {
        let a = AutoState::default();
        let (s, _receiver) = watch::channel(false);
        let root = PathBuf::from("archive-test");
        let mut e = Entry::new();
        e.cancel = Some(s.clone());
        e.active_archive = Some(root.clone());
        a.inner.lock().unwrap().entries.insert("device".into(), e);
        assert!(a.busy());
        assert!(a.inhibit_if_idle().is_err());
        let guard = a.inhibit_switch(None, &root).unwrap();
        assert!(*s.borrow());
        assert!(a.suspended.load(Ordering::Acquire));
        drop(guard);
        assert!(!a.suspended.load(Ordering::Acquire));
    }
}
