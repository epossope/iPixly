//! `JobManager` is the unique import queue (ТЗ §5.1). Every job remembers its
//! source, device, resource, expected size/hash when known, verified bytes,
//! attempts, actual transport and errors. States move
//! discovered → queued → copying → verifying → done, with pause/error/source
//! unavailable kept out of `done` on purpose: an interrupted file is never
//! reported as finished, and a resumed queue continues from the first
//! unconfirmed file, not from the beginning.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug)]
pub enum JobError {
    Sql(rusqlite::Error),
    /// A lease was asked for while the queue is paused.
    Paused,
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sql(e) => write!(f, "{e}"),
            Self::Paused => write!(f, "the queue is paused"),
        }
    }
}

impl std::error::Error for JobError {}

impl From<rusqlite::Error> for JobError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}

/// The state of one import job. `done` means the bytes were verified on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Discovered,
    Queued,
    Copying,
    Verifying,
    Done,
    Paused,
    Error,
    SourceUnavailable,
}

impl State {
    fn stored(self) -> &'static str {
        match self {
            Self::Discovered => "discovered",
            Self::Queued => "queued",
            Self::Copying => "copying",
            Self::Verifying => "verifying",
            Self::Done => "done",
            Self::Paused => "paused",
            Self::Error => "error",
            Self::SourceUnavailable => "source_unavailable",
        }
    }
}

/// A claimed job, holding its lease until the caller finishes or fails it.
pub struct Job {
    pub id: i64,
    pub source: String,
    pub source_device_id: String,
    pub asset_uuid: String,
    pub resource_kind: String,
    pub rel_path: String,
    pub expected_size: Option<u64>,
    pub expected_sha256: Option<String>,
    pub transport: Option<String>,
}

impl Job {
    /// Historical local iCloud jobs are never ordinary folder jobs. Preserve
    /// their provenance and fail closed even if a stale row lacks transport.
    pub fn is_retired_icloud(&self)->bool {
        self.transport.as_deref()==Some("icloud_local")||self.source_device_id.get(..13).is_some_and(|p|p.eq_ignore_ascii_case("icloud-local:"))
    }
}

/// A journal row for the UI queue/history screen (any state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    pub id: i64,
    pub state: String,
    pub source: String,
    pub expected_size: Option<u64>,
    pub rel_path: String,
    pub attempts: i64,
    pub bytes_done: u64,
    pub verified_sha256: Option<String>,
    pub transport: Option<String>,
    pub last_error: Option<String>,
    pub updated_at: String,
}

/// Scan cache and session grant limit; one explicit selection is committed
/// as one SQLite transaction so the worker cannot drain the first 5000
/// entries while the UI is still attempting to enqueue the next chunk.
pub const USB_QUEUE_MAX: usize = 100_000;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct CheckedResume {pub matched:u32,pub unavailable:u32,pub pending:u32}
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct CancelledQueue {pub cancelled:u64,pub archived_done:u64,pub archived_errors:u64}
pub struct UsbQueueEntry<'a> {
    pub file: &'a str,
    pub rel: &'a str,
    pub size: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbQueueCommit {
    pub accepted: u32,
    pub pending: u32,
}
const USB_UPSERT: &str =
    "INSERT INTO jobs (source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,state)
     VALUES ('apple_usb',?1,?2,'original',?3,?4,?5)
     ON CONFLICT(source,source_device_id,asset_uuid,resource_kind,rel_path) DO UPDATE SET
       expected_size=CASE WHEN jobs.state IN ('copying','verifying') THEN jobs.expected_size ELSE excluded.expected_size END,
       expected_sha256=CASE WHEN jobs.state IN ('copying','verifying') THEN jobs.expected_sha256 ELSE NULL END,
       state=CASE WHEN jobs.state IN ('copying','verifying') THEN jobs.state ELSE excluded.state END,
       transport=CASE WHEN jobs.state IN ('copying','verifying') THEN jobs.transport ELSE 'apple_usb' END,
       updated_at=CURRENT_TIMESTAMP RETURNING id";
/// Durable archive-wide queue counters. Unlike in-memory BatchStats this
/// survives closing/reopening the app and never counts prepared uncommitted
/// rows or stale bytes_done from a job explicitly requeued for verification.
#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct QueueSummary {
    pub total: u64,
    pub archived_done: u64,
    pub archived_errors: u64,
    pub archived_cancelled: u64,
    pub discovered: u64,
    pub queued: u64,
    pub copying: u64,
    pub verifying: u64,
    pub done: u64,
    pub paused: u64,
    pub error: u64,
    pub source_unavailable: u64,
    pub verified_bytes: u64,
    pub known_total_bytes: u64,
    pub unknown_sizes: u64,
    /// Proven current queue objects, not source-library completeness.
    pub known_media_objects: u64,
    pub known_media_done: u64,
    pub known_media_files: u64,
}
/// Technical resume marker for one completely settled gallery page. It
/// contains no photo metadata beyond the bounded validated cursor itself.
#[derive(Clone,PartialEq,Eq)]
pub struct AppleScanRevision {
    pub db:(u64,i64),
    pub wal:Option<(u64,i64)>,
    pub snapshot_sha256:[u8;32],
}
#[derive(Clone,PartialEq,Eq)]
pub struct AppleScanCursor {pub folder:String,pub name:String}
impl AppleScanRevision {
    pub fn is_valid(&self)->bool{
        (100..=512*1024*1024).contains(&self.db.0)&&self.db.1>=0&&
        self.wal.is_none_or(|(n,t)|n<=128*1024*1024&&t>=0)&&self.snapshot_sha256!=[0;32]
    }
}
impl AppleScanCursor {
    fn valid(&self)->bool{
        let safe=|s:&str|!s.is_empty()&&s.len()<=180&&!s.starts_with('.')&&!s.ends_with('.')&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'_'|b'-'|b'.'));
        safe(&self.folder)&&safe(&self.name)
    }
}
fn invalid_scan()->JobError{JobError::Sql(rusqlite::Error::InvalidQuery)}
/// Metadata-only scheduling hints; never content identity or permission.
#[derive(Default)]
pub struct AppleHistoryHints {
    pub paths:std::collections::HashSet<String>,
    pub uuids:std::collections::HashSet<String>,
}
/// A cancelled record can be retried only if it never held verified bytes.
const CANCELLED_APPLE_ELIGIBLE:&str="j.source='apple_usb' AND j.resource_kind='original' AND j.state='cancelled' AND j.expected_size>0 AND j.bytes_done=0 AND j.expected_sha256 IS NULL AND j.verified_sha256 IS NULL AND NOT EXISTS(SELECT 1 FROM apple_source_observation o WHERE o.job_id=j.id) AND NOT EXISTS(SELECT 1 FROM queue_history h WHERE h.job_id=j.id AND h.state='done')";
pub struct JobManager {
    db: Connection,
    paused: std::sync::atomic::AtomicBool,
}

/// Source selection for the queue projection. The manual group is kept for
/// existing callers, while the USB tab shows only jobs belonging to USB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueSource {
    All,
    Manual,
    Usb,
    Wifi,
    ICloud,
}

impl QueueSource {
    fn predicate(self, history: bool) -> &'static str {
        match (self, history) {
            (Self::All, _) => "1",
            (Self::Manual, true) => "source!='icloud_native' AND COALESCE(transport,'') NOT IN ('apple_wifi','icloud_native','icloud_local')",
            (Self::Manual, false) => "source!='icloud_native' AND COALESCE(transport,'') NOT IN ('apple_wifi','icloud_native','icloud_local') AND source_device_id NOT LIKE 'icloud-local:%'",
            (Self::Usb, true) => "source='apple_usb' AND COALESCE(transport,'') IN ('','apple_usb')",
            (Self::Usb, false) => "source='apple_usb' AND COALESCE(transport,'') IN ('','apple_usb') AND source_device_id NOT LIKE 'icloud-local:%'",
            (Self::Wifi, _) => "transport='apple_wifi'",
            (Self::ICloud, true) => "(source='icloud_native' OR transport IN ('icloud_native','icloud_local'))",
            (Self::ICloud, false) => "(source='icloud_native' OR transport IN ('icloud_native','icloud_local') OR source_device_id LIKE 'icloud-local:%')",
        }
    }
}

impl JobManager {
    pub fn open(path: &Path) -> Result<Self, JobError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| JobError::Sql(rusqlite::Error::InvalidParameterName(e.to_string())))?;
        }
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.execute_batch(SCHEMA)?;
        let initially_paused:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE source IN ('folder','apple_usb') AND state='paused' AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%') OR EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get(0))?;
        Ok(Self {
            db,
            paused: std::sync::atomic::AtomicBool::new(initially_paused),
        })
    }

    /// Access the queue already opened by a native archive worker. Never
    /// create or migrate a database from a background view or action.
    pub fn open_existing(path: &Path, read_only: bool) -> Result<Self, JobError> {
        use rusqlite::OpenFlags;
        let access = if read_only { OpenFlags::SQLITE_OPEN_READ_ONLY } else { OpenFlags::SQLITE_OPEN_READ_WRITE };
        let db = Connection::open_with_flags(path, access | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        let paused = std::sync::atomic::AtomicBool::new(false);
        Ok(Self { db, paused })
    }

    pub fn apple_scan_generation(&self)->Result<i64,JobError>{
        let n=self.db.query_row("SELECT generation FROM apple_scan_generation WHERE id=1",[],|r|r.get::<_,i64>(0))?;
        if n<0{return Err(invalid_scan())}Ok(n)
    }
    /// Cursor is not a grant. Caller must obtain scan_scope from the live
    /// binding and exact coherent metadata snapshot first. Malformed/stale
    /// records fail closed to a new scan, not a guessed position.
    pub fn apple_scan_cursor(&self,scope:&[u8;32],generation:i64,revision:&AppleScanRevision)->Result<Option<AppleScanCursor>,JobError>{
        if scope==&[0;32]||!revision.is_valid()||generation<0||self.cancellation_requested()?||self.apple_scan_generation()?!=generation{return Ok(None)}
        let row=self.db.query_row("SELECT folder,name FROM apple_scan_checkpoint WHERE id=1 AND scope=?1 AND generation=?2 AND db_size=?3 AND db_mtime=?4 AND wal_size IS ?5 AND wal_mtime IS ?6 AND snapshot_sha=?7 AND version=1 AND saved_unix BETWEEN CAST(strftime('%s','now') AS INTEGER)-604800 AND CAST(strftime('%s','now') AS INTEGER)",
            params![scope.as_slice(),generation,revision.db.0 as i64,revision.db.1,revision.wal.map(|v|v.0 as i64),revision.wal.map(|v|v.1),revision.snapshot_sha256.as_slice()],
            |r|Ok(AppleScanCursor{folder:r.get(0)?,name:r.get(1)?})).optional();
        match row{
            Ok(v)=>Ok(v.filter(AppleScanCursor::valid)),
            Err(rusqlite::Error::InvalidColumnType(..))=>Ok(None),
            Err(e)=>Err(e.into()),
        }
    }
    pub fn clear_apple_scan_cursor(&self)->Result<(),JobError>{
        self.db.execute("DELETE FROM apple_scan_checkpoint WHERE id=1",[])?;Ok(())
    }
    /// Only a fully settled page may call this method, while the archive writer
    /// gate is held. The queue reset intent and generation are checked in the
    /// same IMMEDIATE transaction; a competing cancellation cannot resurrect a marker.
    pub fn save_apple_scan_cursor(&self,scope:&[u8;32],generation:i64,revision:&AppleScanRevision,cursor:&AppleScanCursor)->Result<(),JobError>{
        if scope==&[0;32]||generation<0||!revision.is_valid()||!cursor.valid(){return Err(invalid_scan())}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let current:i64=tx.query_row("SELECT generation FROM apple_scan_generation WHERE id=1",[],|r|r.get(0))?;
        if current!=generation||tx.query_row("SELECT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get::<_,bool>(0))?{return Err(JobError::Paused)}
        tx.execute("INSERT INTO apple_scan_checkpoint(id,scope,generation,db_size,db_mtime,wal_size,wal_mtime,snapshot_sha,folder,name,version,saved_unix) VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,?9,1,CAST(strftime('%s','now') AS INTEGER)) ON CONFLICT(id) DO UPDATE SET scope=excluded.scope,generation=excluded.generation,db_size=excluded.db_size,db_mtime=excluded.db_mtime,wal_size=excluded.wal_size,wal_mtime=excluded.wal_mtime,snapshot_sha=excluded.snapshot_sha,folder=excluded.folder,name=excluded.name,version=1,saved_unix=excluded.saved_unix",
            params![scope.as_slice(),generation,revision.db.0 as i64,revision.db.1,revision.wal.map(|v|v.0 as i64),revision.wal.map(|v|v.1),revision.snapshot_sha256.as_slice(),&cursor.folder,&cursor.name])?;
        tx.commit()?;Ok(())
    }
    pub fn retry_cancelled_apple_count(&self,device:&str)->Result<u32,JobError>{
        if device.is_empty()||self.is_paused()||self.cancellation_requested()?{return Err(JobError::Paused)}
        let count:i64=self.db.query_row(&format!("SELECT COUNT(*) FROM jobs j WHERE j.source_device_id=?1 AND {CANCELLED_APPLE_ELIGIBLE}"),params![device],|r|r.get(0))?;
        if count<0||count>USB_QUEUE_MAX as i64{return Err(invalid_scan())}Ok(count as u32)
    }
    pub fn cancelled_apple_retry_pending(&self,device:&str,scope:&[u8;32],generation:i64)->Result<u32,JobError>{
        if scope==&[0;32]||self.cancellation_requested()?||self.apple_scan_generation()?!=generation{return Ok(0)}
        let n:i64=self.db.query_row(&format!("SELECT COUNT(*) FROM jobs j JOIN apple_cancelled_retry g ON g.job_id=j.id WHERE j.source_device_id=?1 AND {CANCELLED_APPLE_ELIGIBLE} AND g.scope=?2 AND g.generation=?3 AND g.device=j.source_device_id AND g.resource_path=j.asset_uuid AND g.relative_path=j.rel_path AND g.size=j.expected_size AND g.issued_unix<=CAST(strftime('%s','now') AS INTEGER) AND g.expires_unix>=CAST(strftime('%s','now') AS INTEGER) AND g.expires_unix-g.issued_unix=86400 AND g.attempts_left>0"),params![device,scope.as_slice(),generation],|r|r.get(0))?;
        if n<0||n>USB_QUEUE_MAX as i64{return Err(invalid_scan())}Ok(n as u32)
    }
    /// Only the native explicit confirmation workflow calls this under the
    /// archive writer gate. Snapshot exact cancelled IDs and fields, not a
    /// blanket permission to resurrect future cancellations or mutable jobs.
    pub fn authorize_cancelled_apple_retry(&self,device:&str,scope:&[u8;32],generation:i64,confirmed_count:u32)->Result<(),JobError>{
        if device.is_empty()||scope==&[0;32]||generation<0||confirmed_count==0||confirmed_count as usize>USB_QUEUE_MAX||self.is_paused(){return Err(invalid_scan())}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let current:i64=tx.query_row("SELECT generation FROM apple_scan_generation WHERE id=1",[],|r|r.get(0))?;
        if current!=generation||tx.query_row("SELECT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get::<_,bool>(0))?{return Err(JobError::Paused)}
        let count:i64=tx.query_row(&format!("SELECT COUNT(*) FROM jobs j WHERE j.source_device_id=?1 AND {CANCELLED_APPLE_ELIGIBLE}"),params![device],|r|r.get(0))?;
        if count!=i64::from(confirmed_count){return Err(invalid_scan())}
        tx.execute("DELETE FROM apple_cancelled_retry",[])?;
        let inserted=tx.execute(&format!("INSERT INTO apple_cancelled_retry(job_id,scope,generation,device,resource_path,relative_path,size,issued_unix,expires_unix,attempts_left) SELECT j.id,?2,?3,j.source_device_id,j.asset_uuid,j.rel_path,j.expected_size,CAST(strftime('%s','now') AS INTEGER),CAST(strftime('%s','now') AS INTEGER)+86400,3 FROM jobs j WHERE j.source_device_id=?1 AND {CANCELLED_APPLE_ELIGIBLE}"),params![device,scope.as_slice(),generation])?;
        if inserted!=confirmed_count as usize{return Err(invalid_scan())}
        tx.execute("DELETE FROM apple_scan_checkpoint",[])?;
        tx.commit()?;Ok(())
    }
    /// Caller must already have a fresh validated Apple source candidate,
    /// current Registry scan scope and archive writer gate. Decrement the exact
    /// originally approved bounded attempt atomically with its copying lease.
    pub fn claim_cancelled_apple_retry(&self,device:&str,file:&str,rel:&str,size:u64,scope:&[u8;32],generation:i64)->Result<Option<Job>,JobError>{
        if self.is_paused()||self.cancellation_requested()?{return Err(JobError::Paused)}
        if device.is_empty()||file.is_empty()||rel.is_empty()||size==0||size>i64::MAX as u64||scope==&[0;32]||generation<0{return Ok(None)}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let current:i64=tx.query_row("SELECT generation FROM apple_scan_generation WHERE id=1",[],|r|r.get(0))?;
        if current!=generation||tx.query_row("SELECT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get::<_,bool>(0))?{return Err(JobError::Paused)}
        let sql=format!("UPDATE jobs SET state='copying',transport='apple_wifi',attempts=attempts+1,updated_at=CURRENT_TIMESTAMP WHERE id IN (SELECT j.id FROM jobs j JOIN apple_cancelled_retry g ON g.job_id=j.id WHERE j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND j.expected_size=?4 AND {CANCELLED_APPLE_ELIGIBLE} AND g.scope=?5 AND g.generation=?6 AND g.device=?1 AND g.resource_path=?2 AND g.relative_path=?3 AND g.size=?4 AND g.issued_unix<=CAST(strftime('%s','now') AS INTEGER) AND g.expires_unix>=CAST(strftime('%s','now') AS INTEGER) AND g.expires_unix-g.issued_unix=86400 AND g.attempts_left>0) RETURNING id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport");
        let job=tx.query_row(&sql,params![device,file,rel,size as i64,scope.as_slice(),generation],row_job).optional()?;
        if let Some(j)=job.as_ref(){
            tx.execute("INSERT INTO apple_cancelled_retry_inflight(job_id) VALUES(?1)",params![j.id])?;
            if tx.execute("UPDATE apple_cancelled_retry SET attempts_left=attempts_left-1 WHERE job_id=?1 AND attempts_left>0",params![j.id])?!=1{return Err(invalid_scan())}
        }
        tx.commit()?;Ok(job)
    }
    /// A current explicitly retried transfer that discovers an older missing/
    /// corrupt archive original must not enter the ordinary automatic retry loop.
    pub fn refuse_cancelled_apple_retry(&self,id:i64)->Result<(),JobError>{
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let n=tx.execute("UPDATE jobs SET state='cancelled',last_error='Wi-Fi: прежний оригинал требует отдельной проверки',updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND source='apple_usb' AND transport='apple_wifi' AND state='copying' AND verified_sha256 IS NULL AND bytes_done=0 AND EXISTS(SELECT 1 FROM apple_cancelled_retry_inflight i WHERE i.job_id=jobs.id)",params![id])?;
        if n!=1{return Err(invalid_scan())}
        tx.execute("DELETE FROM apple_cancelled_retry WHERE job_id=?1",params![id])?;
        tx.commit()?;Ok(())
    }
    /// Include even errored/paused jobs. A previous device queue cannot be
    /// silently executed in a newly enrolled phone's archive.
    pub fn has_foreign_apple_device(&self, device_id: &str) -> Result<bool, JobError> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE source IN ('apple_usb','apple_wifi') AND source_device_id<>?1)",params![device_id],|r|r.get(0)).map_err(JobError::from)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_metadata_matches(&self,expected:&Path)->bool{
        expected.is_file()&&expected.canonicalize().ok().is_some_and(|want|
            self.db.path().and_then(|s|Path::new(s).canonicalize().ok())==Some(want))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn has_foreign_cloud_owner(&self,owner:&str,phone:Option<&str>)->Result<bool,JobError>{
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE source='icloud_native'
            AND source_device_id<>?1 AND (?2 IS NULL OR source_device_id<>?2))",
            params![owner,phone],|r|r.get(0)).map_err(JobError::from)
    }
    pub fn pause(&self) {
        self.paused.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Lift the pause flag and return jobs that were parked by it (ТЗ §5.1:
    /// пауза/возобновление applies to queued work, not only new arrivals).
    pub fn resume(&self) {
        if self.cancellation_requested().unwrap_or(true){return}
        self.paused.store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = self.db.execute("UPDATE jobs SET state = 'queued' WHERE state = 'paused' AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'", []);
    }

    /// After a crash or shutdown, jobs stuck mid-flight ('copying', 'verifying')
    /// are unfinished by definition — hand them back to the queue (ТЗ §9:
    /// восстановление после обрыва). Returns how many were requeued.
    pub fn recover_stuck(&self) -> Result<usize, JobError> {
        self.db
            .execute(
                "UPDATE jobs SET state = CASE WHEN transport IN ('apple_wifi','icloud_local') OR source_device_id LIKE 'icloud-local:%' OR source='localsend' THEN 'source_unavailable' ELSE 'queued' END, transport=CASE WHEN transport='icloud_local' OR source_device_id LIKE 'icloud-local:%' THEN 'icloud_local' ELSE transport END WHERE state IN ('copying', 'verifying') OR ((source='localsend' OR transport='icloud_local' OR source_device_id LIKE 'icloud-local:%') AND state IN ('queued','discovered','paused','error'))",
                [],
            )
            .map(|n| n as usize)
            .map_err(JobError::from)
    }

    /// Durable totals read from one SQLite snapshot, independently of the
    /// worker's in-memory batch and the small visible journal tail.
    pub fn queue_summary(&self) -> Result<QueueSummary,JobError> {self.source_summary(QueueSource::All)}
    pub fn manual_queue_summary(&self)->Result<QueueSummary,JobError>{self.source_summary(QueueSource::Manual)}
    pub fn source_summary(&self, source: QueueSource) -> Result<QueueSummary,JobError> {
        let current = source.predicate(false);
        let history = source.predicate(true);
        self.db.query_row(
            &format!("WITH current_jobs AS (SELECT id,source,transport,asset_uuid,state,bytes_done,expected_size FROM jobs WHERE state!='cancelled' AND (state!='done' OR id NOT IN (SELECT job_id FROM queue_acknowledged)) AND ({current})),
              media_groups AS (SELECT m.scope_key,m.logical_key,COUNT(*) AS files,MIN(j.state='done') AS settled
                FROM current_jobs j JOIN queue_media_identity m ON m.job_id=j.id AND m.role_key=j.asset_uuid
                WHERE j.source='icloud_native' AND j.transport='icloud_native' GROUP BY m.scope_key,m.logical_key)
              SELECT COUNT(*),
                COALESCE(SUM(state='discovered'),0),COALESCE(SUM(state='queued'),0),
                COALESCE(SUM(state='copying'),0),COALESCE(SUM(state='verifying'),0),
                COALESCE(SUM(state='done'),0),COALESCE(SUM(state='paused'),0),
                COALESCE(SUM(state='error'),0),COALESCE(SUM(state='source_unavailable'),0),
                COALESCE(SUM(CASE WHEN state='done' THEN bytes_done ELSE 0 END),0),
                COALESCE(SUM(CASE WHEN state='done' THEN bytes_done WHEN expected_size>=0 THEN expected_size ELSE 0 END),0),
                COALESCE(SUM(CASE WHEN state!='done' AND (expected_size IS NULL OR expected_size<0) THEN 1 ELSE 0 END),0)
              ,(SELECT COUNT(*) FROM jobs WHERE state='done' AND id IN (SELECT job_id FROM queue_acknowledged) AND ({current}))
                +(SELECT COUNT(*) FROM queue_history WHERE state='done' AND ({history})),
               (SELECT COUNT(*) FROM queue_history WHERE state IN ('error','source_unavailable') AND ({history})),
               (SELECT COUNT(*) FROM queue_history WHERE state='cancelled' AND ({history})),
               (SELECT COUNT(*) FROM media_groups),
               (SELECT COALESCE(SUM(settled),0) FROM media_groups),
               (SELECT COALESCE(SUM(files),0) FROM media_groups)
             FROM current_jobs"), [], |r|{
                let get=|index:usize|->rusqlite::Result<u64>{
                    let n:i64=r.get(index)?;
                    u64::try_from(n).map_err(|_|rusqlite::Error::IntegralValueOutOfRange(index,n))
                };
                Ok(QueueSummary {
                    total:get(0)?,archived_done:get(12)?,archived_errors:get(13)?,archived_cancelled:get(14)?,discovered:get(1)?,queued:get(2)?,copying:get(3)?,verifying:get(4)?,
                    done:get(5)?,paused:get(6)?,error:get(7)?,source_unavailable:get(8)?,
                    verified_bytes:get(9)?,known_total_bytes:get(10)?,unknown_sizes:get(11)?,
                    known_media_objects:get(15)?,known_media_done:get(16)?,known_media_files:get(17)?,
                })
            })
            .map_err(JobError::from)
    }

    /// The tail of the import journal: recent jobs regardless of state.
    pub fn recent(&self, limit: u32) -> Result<Vec<JobRecord>, JobError> {
        self.journal(limit,false)
    }
    /// Show active copying/verifying jobs even when thousands of newer rows
    /// were prepared after them, then show the newest remaining journal rows.
    pub fn recent_for_queue(&self,limit:u32)->Result<Vec<JobRecord>,JobError>{
        self.journal(limit,true)
    }
    fn journal(&self,limit:u32,active_first:bool)->Result<Vec<JobRecord>,JobError>{
        let _order=if active_first{"CASE WHEN state IN ('copying','verifying') THEN 0 ELSE 1 END,id DESC"}else{"id DESC"};
        let predicate=if active_first{"WHERE state!='cancelled' AND (state!='done' OR id NOT IN (SELECT job_id FROM queue_acknowledged))"}else{""};
        let mut stmt=self.db.prepare(&format!(
            "SELECT id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,CASE WHEN source_device_id LIKE 'icloud-local:%' THEN 'icloud_local' ELSE transport END AS transport,last_error,updated_at
             FROM jobs {predicate} ORDER BY {_order} LIMIT ?1"))?;
        let rows=stmt.query_map(params![limit as i64],|row|Ok(JobRecord{
            id:row.get(0)?,state:row.get(1)?,source:row.get(2)?,rel_path:row.get(3)?,
            expected_size:row.get::<_,Option<i64>>(4)?.and_then(|n|u64::try_from(n).ok()),attempts:row.get(5)?,
            bytes_done:row.get::<_,Option<i64>>(6)?.and_then(|n|u64::try_from(n).ok()).unwrap_or(0),
            verified_sha256:row.get(7)?,transport:row.get(8)?,last_error:row.get(9)?,updated_at:row.get(10)?,
        }))?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
    // Hide verified completed rows; neither originals nor job records are deleted.
    pub fn acknowledge_done(&self)->Result<usize,JobError>{
        self.db.execute("INSERT OR IGNORE INTO queue_acknowledged(job_id) SELECT id FROM jobs WHERE state='done' AND verified_sha256 IS NOT NULL",[]).map_err(JobError::from)
    }
    pub fn acknowledge_manual_done(&self)->Result<usize,JobError>{
        self.db.execute("INSERT OR IGNORE INTO queue_acknowledged(job_id) SELECT id FROM jobs WHERE state='done' AND verified_sha256 IS NOT NULL AND COALESCE(transport,'') NOT IN ('apple_wifi','icloud_native','icloud_local') AND source!='icloud_native' AND source_device_id NOT LIKE 'icloud-local:%'",[]).map_err(JobError::from)
    }
    pub fn journal_page(&self,filter:&str,before:Option<i64>,limit:u32)->Result<Vec<JobRecord>,JobError>{self.source_journal_page(QueueSource::All,filter,before,limit)}
    pub fn manual_journal_page(&self,filter:&str,before:Option<i64>,limit:u32)->Result<Vec<JobRecord>,JobError>{self.source_journal_page(QueueSource::Manual,filter,before,limit)}
    pub fn source_journal_page(&self, source: QueueSource, filter: &str, before: Option<i64>, limit: u32)->Result<Vec<JobRecord>,JobError>{
        let predicate=match filter{
            "all"=>"state!='cancelled' AND (state!='done' OR id NOT IN (SELECT job_id FROM queue_acknowledged))",
            "active"=>"state IN ('discovered','queued','copying','verifying','paused')",
            "problems"=>"state IN ('error','source_unavailable')",
            "done"=>"state='done' AND id NOT IN (SELECT job_id FROM queue_acknowledged)",
            "history"=>"state='done' AND id IN (SELECT job_id FROM queue_acknowledged)",
            _=>return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("unknown queue filter".into())))
        };
        // History snapshots have negative opaque IDs, ordered newest first.
        // They cannot be mistaken for retryable current job IDs. Existing
        // acknowledged done rows remain browseable until explicit re-selection.
        let current = source.predicate(false);
        let history = source.predicate(true);
        let columns = "id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,
                       CASE WHEN source_device_id LIKE 'icloud-local:%' THEN 'icloud_local' ELSE transport END AS transport,last_error,updated_at";
        let sql = if filter == "history" {
            format!("SELECT * FROM (SELECT {columns} FROM jobs WHERE ({predicate}) AND ({current})
                UNION ALL SELECT -event_id AS id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at
                FROM queue_history WHERE ({history})) WHERE (?1 IS NULL OR id>?1) ORDER BY id ASC LIMIT ?2")
        } else {
            format!("SELECT {columns} FROM jobs WHERE ({predicate}) AND ({current}) AND (?1 IS NULL OR id<?1) ORDER BY id DESC LIMIT ?2")
        };
        let mut stmt=self.db.prepare(&sql)?;
        let rows=stmt.query_map(params![before,limit.clamp(1,51)],|row|Ok(JobRecord{
            id:row.get(0)?,state:row.get(1)?,source:row.get(2)?,rel_path:row.get(3)?,expected_size:row.get::<_,Option<i64>>(4)?.and_then(|n|u64::try_from(n).ok()),attempts:row.get(5)?,bytes_done:row.get::<_,Option<i64>>(6)?.and_then(|n|u64::try_from(n).ok()).unwrap_or(0),verified_sha256:row.get(7)?,transport:row.get(8)?,last_error:row.get(9)?,updated_at:row.get(10)?,
        }))?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
    /// Phase one persists intent before waiting for a worker lease. A crash or
    /// archive close cannot silently resurrect a confirmed reset.
    pub fn request_cancel(&self)->Result<(),JobError>{
        self.pause();let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        // Trigger revokes grants/advances generation even if an older
        // compatible app writes the reset intent. Repeated INSERT OR IGNORE
        // does not fire the trigger or double-advance generation.
        tx.execute("INSERT OR IGNORE INTO queue_reset_intent(id) VALUES(1)",[])?;
        tx.execute("DELETE FROM apple_scan_checkpoint",[])?;
        tx.execute("DELETE FROM apple_cancelled_retry",[])?;
        tx.execute("UPDATE jobs SET state='paused',updated_at=CURRENT_TIMESTAMP WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued') AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'",[])?;
        tx.commit()?;Ok(())
    }
    pub fn cancellation_requested(&self)->Result<bool,JobError>{self.db.query_row("SELECT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get(0)).map_err(JobError::from)}
    /// Phase two: caller owns writer gate and receiver is stopped; outstanding
    /// lease must already have settled. Preserve unresolved/error attempt rows
    /// in immutable history; done remains done and becomes acknowledged.
    pub fn settle_cancel(&self)->Result<CancelledQueue,JobError>{
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get::<_,bool>(0))?{return Ok(CancelledQueue::default())}
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE state IN ('copying','verifying'))",[],|r|r.get::<_,bool>(0))?{return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("Cannot reset an unsettled lease".into())))}
        let errors:i64=tx.query_row("SELECT COUNT(*) FROM jobs WHERE state IN ('error','source_unavailable') AND COALESCE(transport,'') NOT IN ('apple_wifi','icloud_native','icloud_local') AND source!='icloud_native' AND source_device_id NOT LIKE 'icloud-local:%'",[],|r|r.get(0))?;
        let cancelled:i64=tx.query_row("SELECT COUNT(*) FROM jobs WHERE state IN ('discovered','queued','paused') AND COALESCE(transport,'') NOT IN ('apple_wifi','icloud_native','icloud_local') AND source!='icloud_native' AND source_device_id NOT LIKE 'icloud-local:%'",[],|r|r.get(0))?;
        tx.execute("INSERT INTO queue_history(job_id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at) SELECT id,CASE WHEN state IN ('error','source_unavailable') THEN state ELSE 'cancelled' END,source,rel_path,expected_size,attempts,0,NULL,CASE WHEN source_device_id LIKE 'icloud-local:%' THEN 'icloud_local' ELSE transport END,last_error,CURRENT_TIMESTAMP FROM jobs WHERE state IN ('discovered','queued','paused','error','source_unavailable') AND COALESCE(transport,'') NOT IN ('apple_wifi','icloud_native','icloud_local') AND source!='icloud_native' AND source_device_id NOT LIKE 'icloud-local:%'",[])?;
        tx.execute("UPDATE jobs SET state='cancelled',updated_at=CURRENT_TIMESTAMP WHERE state IN ('discovered','queued','paused','error','source_unavailable') AND COALESCE(transport,'') NOT IN ('apple_wifi','icloud_native','icloud_local') AND source!='icloud_native' AND source_device_id NOT LIKE 'icloud-local:%'",[])?;
        let done=tx.execute("INSERT OR IGNORE INTO queue_acknowledged(job_id) SELECT id FROM jobs WHERE state='done' AND COALESCE(transport,'') NOT IN ('apple_wifi','icloud_native','icloud_local') AND source!='icloud_native' AND source_device_id NOT LIKE 'icloud-local:%'",[])?;
        tx.execute("DELETE FROM queue_reset_intent WHERE id=1",[])?;tx.commit()?;
        self.synchronize_pause(false);Ok(CancelledQueue{cancelled:cancelled as u64,archived_done:done as u64,archived_errors:errors as u64})
    }
    pub fn retry_candidate(&self,id:i64)->Result<Option<Job>,JobError>{
        self.db.query_row("SELECT id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport FROM jobs WHERE id=?1 AND state IN ('error','source_unavailable')",params![id],row_job).optional().map_err(JobError::from)
    }
    /// Synchronize only this connection's claim flag with the shared worker
    /// after a persisted resume performed through the UI connection.
    pub fn synchronize_pause(&self,paused:bool){
        self.paused.store(paused,std::sync::atomic::Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Add a job. A job that is already waiting for the same bytes is not a
    /// second job: the queue stays unique (ТЗ §5.1).
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue(
        &self,
        source: &str,
        source_device_id: &str,
        asset_uuid: &str,
        resource_kind: &str,
        rel_path: &str,
        expected_size: Option<u64>,
        expected_sha256: Option<&str>,
    ) -> Result<i64, JobError> {
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        let paused = if self.is_paused() { State::Paused } else { State::Queued };
        self.db
            .query_row(
                "INSERT INTO jobs (source, source_device_id, asset_uuid, resource_kind, rel_path,
                                   expected_size, expected_sha256, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(source, source_device_id, asset_uuid, resource_kind, rel_path) DO UPDATE SET
                     expected_size = COALESCE(excluded.expected_size, jobs.expected_size),
                     expected_sha256 = COALESCE(excluded.expected_sha256, jobs.expected_sha256),
                     state = CASE WHEN jobs.state = 'done' THEN jobs.state ELSE ?8 END
                 RETURNING id",
                params![
                    source,
                    source_device_id,
                    asset_uuid,
                    resource_kind,
                    rel_path,
                    expected_size.map(|v| v as i64),
                    expected_sha256,
                    paused.stored()
                ],
                |row| row.get(0),
            )
            .map_err(JobError::from)
    }

    /// A native user-selected folder is an explicit recheck request. A done
    /// job may be rechecked to detect changed/missing bytes; never requeue a lease.
    pub fn enqueue_folder(&self, root: &str, file: &str, rel: &str, size: u64) -> Result<i64, JobError> {
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        let state = if self.is_paused() { "paused" } else { "queued" };
        self.db.query_row(
            "INSERT INTO jobs (source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,state)
             VALUES ('folder',?1,?2,'original',?3,?4,?5)
             ON CONFLICT(source,source_device_id,asset_uuid,resource_kind,rel_path) DO UPDATE SET
               expected_size=CASE WHEN jobs.state IN ('copying','verifying') THEN jobs.expected_size ELSE excluded.expected_size END,
               expected_sha256=CASE WHEN jobs.state IN ('copying','verifying') THEN jobs.expected_sha256 ELSE NULL END,
               state=CASE WHEN jobs.state IN ('copying','verifying') THEN jobs.state ELSE excluded.state END,
               updated_at=CURRENT_TIMESTAMP RETURNING id",
            params![root,file,rel,size as i64,state], |r|r.get(0)).map_err(JobError::from)
    }

    /// Explicit selection is allowed to recheck a finished USB file.
    pub fn enqueue_usb(&self, device: &str, file: &str, rel: &str, size: u64) -> Result<i64, JobError> {
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        let state = if self.is_paused() { "paused" } else { "queued" };
        self.db.query_row(USB_UPSERT,params![device,file,rel,size as i64,state],|r|r.get(0)).map_err(JobError::from)
    }

    /// Persist a complete already-authorized selection in one transaction.
    /// The callback reports prepared rows, NOT committed ones. On any error
    /// SQLite rolls back everything, even previously prepared rows.
    pub fn enqueue_usb_batch(
        &self, device: &str, entries: &[UsbQueueEntry<'_>], mut prepared: impl FnMut(u32),
    ) -> Result<UsbQueueCommit, JobError> {
        if device.is_empty() || entries.is_empty() || entries.len() > USB_QUEUE_MAX
            || entries.iter().map(|e|e.file).collect::<std::collections::HashSet<_>>().len()!=entries.len()
            || entries.iter().any(|e| e.file.is_empty() || e.rel.is_empty() || e.size == 0 || e.size > i64::MAX as u64) {
            return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("invalid USB queue selection".into())));
        }
        // Use a single SQL statement and commit/fsync, preserving the exact
        // former upsert's behavior (existing leases untouched, done recheck).
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        let state = if self.is_paused() { "paused" } else { "queued" };
        let tx = rusqlite::Transaction::new_unchecked(&self.db, rusqlite::TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get::<_,bool>(0))?{return Err(JobError::Paused)}
        {
            let mut stmt = tx.prepare(USB_UPSERT)?;
            for (i,e) in entries.iter().enumerate() {
                let _:i64 = stmt.query_row(params![device,e.file,e.rel,e.size as i64,state],|r|r.get(0))?;
                let n = i + 1;
                if n % 250 == 0 || n == entries.len() { prepared(n as u32); }
            }
        }
        let pending = tx.query_row(
            "SELECT COUNT(*) FROM jobs WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued','copying','verifying','paused') AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'",
            [], |r|r.get(0),
        )?;
        tx.commit()?;
        Ok(UsbQueueCommit{accepted:entries.len() as u32,pending})
    }
    /// One bounded indexed query per fresh metadata snapshot. Only previously
    /// completed, size- and SHA-verified jobs are history hints; failed,
    /// cancelled, queued and unverified rows remain priority candidates.
    /// Only matching successful observations add a cross-path UUID hint.
    /// Over-limit history disables priority only.
    pub fn apple_history_hints(&self,device:&str)->Result<Option<AppleHistoryHints>,JobError>{
        if device.is_empty(){return Ok(None)}
        let mut q=self.db.prepare("SELECT j.asset_uuid,o.source_uuid FROM jobs j LEFT JOIN apple_source_observation o ON o.job_id=j.id AND o.size=j.bytes_done AND o.sha=j.verified_sha256 AND o.modified>=0 WHERE j.source IN ('apple_usb','apple_wifi') AND j.source_device_id=?1 AND j.state='done' AND j.expected_size>0 AND j.bytes_done=j.expected_size AND length(j.verified_sha256)=64 AND j.verified_sha256 NOT GLOB '*[^0-9A-Fa-f]*' LIMIT ?2")?;
        let mut rows=q.query(params![device,(USB_QUEUE_MAX+1) as i64])?;
        let mut hints=AppleHistoryHints::default();let mut count=0;
        while let Some(r)=rows.next()?{
            count+=1;if count>USB_QUEUE_MAX{return Ok(None)}
            let path:String=r.get(0)?;let uuid:Option<String>=r.get(1)?;
            if path.len()<=512{hints.paths.insert(path);}
            if let Some(uuid)=uuid.filter(|v|v.len()<=64){hints.uuids.insert(uuid);}
        }
        Ok(Some(hints))
    }
    /// Bounded read-only history provenance, for an explicit full check.
    /// A historical source UUID/path does not prove its current bytes.
    pub fn apple_verified_primary_history(&self,device:&str)->Result<Option<Vec<(String,String,u64,String)>>,JobError>{
        if device.is_empty(){return Ok(None)}
        let mut q=self.db.prepare("SELECT j.asset_uuid,o.source_uuid,o.size,o.sha FROM jobs j JOIN apple_source_observation o ON o.job_id=j.id WHERE j.source IN ('apple_usb','apple_wifi') AND j.source_device_id=?1 AND j.resource_kind='original' AND j.state='done' AND j.expected_size>0 AND j.bytes_done=j.expected_size AND o.size=j.bytes_done AND o.modified>=0 AND length(o.sha)=64 AND o.sha=j.verified_sha256 AND o.sha NOT GLOB '*[^0-9A-Fa-f]*' AND o.source_uuid IS NOT NULL LIMIT ?2")?;
        let mut rows=q.query(params![device,(USB_QUEUE_MAX+1) as i64])?;let mut out=Vec::new();let mut seen=0;
        while let Some(row)=rows.next()?{
            seen+=1;if seen>USB_QUEUE_MAX{return Ok(None)}
            let path:String=row.get(0)?;let uuid:String=row.get(1)?;let size:i64=row.get(2)?;let sha:String=row.get(3)?;
            if path.len()<=512&&!uuid.is_empty()&&uuid.len()<=64&&size>0{out.push((path,uuid,size as u64,sha));}
        }
        Ok(Some(out))
    }
    /// Read only a prior, successfully verified source observation. Never
    /// trust a queued job, absent mtime, changed size, or changed Apple UUID.
    pub fn apple_observed_hash(&self,device:&str,file:&str,rel:&str,size:u64,modified:i64,uuid:Option<&str>)->Result<Option<String>,JobError>{
        if modified<0||size==0||size>i64::MAX as u64{return Ok(None)}
        self.db.query_row("SELECT j.verified_sha256 FROM jobs j JOIN apple_source_observation o ON o.job_id=j.id WHERE j.source='apple_usb' AND j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND j.resource_kind='original' AND j.state='done' AND j.expected_size=?4 AND j.bytes_done=?4 AND o.size=?4 AND o.modified=?5 AND length(j.verified_sha256)=64 AND o.sha=j.verified_sha256 AND (o.source_uuid IS NULL OR o.source_uuid=?6)",params![device,file,rel,size as i64,modified,uuid],|r|r.get(0)).optional().map_err(JobError::from)
    }
    /// AFC st_mtime is UTC nanoseconds, while the legacy SQLite completed
    /// timestamp is recorded only to whole seconds. Round up conservatively:
    /// a completion earlier in the same second cannot prove ordering.
    fn legacy_mtime_seconds(modified_ns:i64)->Option<i64>{
        // Reject unknown/sentinel or implausibly old/mixed-unit values.
        // A legitimate old imported timestamp outside this conservative
        // eligibility window is safely re-read instead of adopted.
        if modified_ns<1_000_000_000_000_000_000{return None}
        let whole=modified_ns.checked_div(1_000_000_000)?;
        whole.checked_add(i64::from(modified_ns%1_000_000_000!=0))
    }
    /// Legacy USB job from before source observations: it has a verified hash,
    /// exact device/path/size and completed after the device's modification.
    /// The caller must ALSO corroborate exact Apple capture metadata and the
    /// saved resource before adopting this as a metadata baseline.
    pub fn legacy_apple_hash(&self,device:&str,file:&str,rel:&str,size:u64,modified:i64)->Result<Option<String>,JobError>{
        if size==0||size>i64::MAX as u64{return Ok(None)}
        let Some(completed_min)=Self::legacy_mtime_seconds(modified)else{return Ok(None)};
        self.db.query_row("SELECT j.verified_sha256 FROM jobs j WHERE j.source='apple_usb' AND j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND j.resource_kind='original' AND j.state='done' AND j.expected_size=?4 AND j.bytes_done=?4 AND length(j.verified_sha256)=64 AND CAST(strftime('%s',j.updated_at) AS INTEGER)>=?5 AND NOT EXISTS(SELECT 1 FROM apple_source_observation o WHERE o.job_id=j.id)",params![device,file,rel,size as i64,completed_min],|r|r.get(0)).optional().map_err(JobError::from)
    }
    pub fn adopt_legacy_apple(&self,device:&str,file:&str,rel:&str,size:u64,modified:i64,sha:&str,uuid:Option<&str>)->Result<bool,JobError>{
        if size==0||size>i64::MAX as u64||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_hexdigit()){return Ok(false)}
        let Some(completed_min)=Self::legacy_mtime_seconds(modified)else{return Ok(false)};
        let n=self.db.execute("INSERT INTO apple_source_observation(job_id,modified,size,sha,source_uuid) SELECT j.id,?5,?4,?6,?7 FROM jobs j WHERE j.source='apple_usb' AND j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND j.resource_kind='original' AND j.state='done' AND j.expected_size=?4 AND j.bytes_done=?4 AND j.verified_sha256=?6 AND CAST(strftime('%s',j.updated_at) AS INTEGER)>=?8 AND NOT EXISTS(SELECT 1 FROM apple_source_observation o WHERE o.job_id=j.id)",params![device,file,rel,size as i64,modified,sha,uuid,completed_min])?;
        Ok(n==1)
    }
    /// Claim exactly the one verified current candidate; never leave a Wifi
    /// job runnable in the ordinary USB worker or resurrect a cancelled job.
    /// Caller holds the archive writer lease and exact device/archive grant.
    pub fn claim_auto_apple(&self,device:&str,file:&str,rel:&str,size:u64)->Result<Option<Job>,JobError>{
        if self.is_paused()||self.cancellation_requested()?{return Err(JobError::Paused)}
        if device.is_empty()||file.is_empty()||rel.is_empty()||size==0||size>i64::MAX as u64{return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("invalid automatic Apple candidate".into())))}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get::<_,bool>(0))?{return Err(JobError::Paused)}
        let job=tx.query_row("INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,state,transport,attempts) VALUES('apple_usb',?1,?2,'original',?3,?4,'copying','apple_wifi',1) ON CONFLICT(source,source_device_id,asset_uuid,resource_kind,rel_path) DO UPDATE SET expected_size=excluded.expected_size,expected_sha256=NULL,state='copying',transport='apple_wifi',attempts=jobs.attempts+1,updated_at=CURRENT_TIMESTAMP WHERE jobs.state IN ('done','error','source_unavailable') AND NOT EXISTS(SELECT 1 FROM apple_cancelled_retry_inflight i WHERE i.job_id=jobs.id) RETURNING id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport",params![device,file,rel,size as i64],row_job).optional()?;
        tx.commit()?;Ok(job)
    }
    pub fn retire_legacy_wifi_retry_grants(&self)->Result<(),JobError>{
        self.db.execute("DELETE FROM apple_cancelled_retry",[])?;
        Ok(())
    }
    /// Read-only filter for an optional second temporary stage. It is not a
    /// queue claim or permission; the current binding and writer gate are
    /// required before reading. Exclude previous Wi-Fi attempts, runnable
    /// manual work, completed history, observations and refused originals.
    pub fn independent_wifi_stage_eligible(&self,device:&str,file:&str,rel:&str)->Result<bool,JobError>{
        if device.is_empty()||file.is_empty()||rel.is_empty()||self.cancellation_requested()?{return Ok(false)}
        let sql=format!("SELECT NOT EXISTS(SELECT 1 FROM jobs j WHERE j.source='apple_usb' AND j.source_device_id=?1 AND j.asset_uuid=?2 AND NOT COALESCE((j.rel_path=?3 AND COALESCE(j.transport,'') IN ('','apple_usb') AND {CANCELLED_APPLE_ELIGIBLE} AND NOT EXISTS(SELECT 1 FROM apple_auto_refused r WHERE r.job_id=j.id) AND NOT EXISTS(SELECT 1 FROM apple_cancelled_retry_inflight i WHERE i.job_id=j.id)),0))");
        self.db.query_row(&sql,params![device,file,rel],|r|r.get(0)).map_err(JobError::from)
    }
    /// Active, authenticated Wi-Fi binding is independent of a manually
    /// paused or cancelled USB queue. Caller owns the archive writer gate.
    /// A reset intent still fences new claims while the manual reset settles.
    pub fn claim_independent_wifi(&self,device:&str,file:&str,rel:&str,size:u64)->Result<Option<Job>,JobError>{
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        if device.is_empty()||file.is_empty()||rel.is_empty()||size==0||size>i64::MAX as u64{return Err(invalid_scan())}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get::<_,bool>(0))?{return Err(JobError::Paused)}
        // A previously refused missing/corrupt original is not restored automatically.
        let sql=format!("UPDATE jobs SET expected_size=?4,state='copying',transport='apple_wifi',attempts=attempts+1,updated_at=CURRENT_TIMESTAMP WHERE id IN (SELECT j.id FROM jobs j WHERE j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND {CANCELLED_APPLE_ELIGIBLE} AND NOT EXISTS(SELECT 1 FROM apple_auto_refused r WHERE r.job_id=j.id)) RETURNING id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport");
        let cancelled=tx.query_row(&sql,params![device,file,rel,size as i64],row_job).optional()?;
        if let Some(ref j)=cancelled{
            // Reuse the durable old trigger: interruption/recovery returns this
            // row to cancelled, never to an ordinary runnable USB queue.
            tx.execute("INSERT INTO apple_cancelled_retry_inflight(job_id) VALUES(?1)",params![j.id])?;
        }
        let job=if cancelled.is_some(){cancelled}else{
            tx.query_row("INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,state,transport,attempts) VALUES('apple_usb',?1,?2,'original',?3,?4,'copying','apple_wifi',1) ON CONFLICT(source,source_device_id,asset_uuid,resource_kind,rel_path) DO UPDATE SET expected_size=excluded.expected_size,expected_sha256=NULL,state='copying',transport='apple_wifi',attempts=jobs.attempts+1,updated_at=CURRENT_TIMESTAMP WHERE jobs.state IN ('done','error','source_unavailable') AND NOT EXISTS(SELECT 1 FROM apple_cancelled_retry_inflight i WHERE i.job_id=jobs.id) AND NOT EXISTS(SELECT 1 FROM apple_auto_refused r WHERE r.job_id=jobs.id) RETURNING id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport",params![device,file,rel,size as i64],row_job).optional()?
        };
        tx.commit()?;Ok(job)
    }
    /// Missing/corrupt content in the existing archive must never be restored
    /// by the automatic importer. Persist the refusal, not an ordinary error.
    pub fn refuse_wifi_restore(&self,id:i64)->Result<(),JobError>{
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE jobs SET state='cancelled',last_error='Wi-Fi: existing original needs review',updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND source='apple_usb' AND transport='apple_wifi' AND state='copying'",params![id])?!=1{return Err(invalid_scan())}
        tx.execute("INSERT OR IGNORE INTO apple_auto_refused(job_id) VALUES(?1)",params![id])?;
        tx.execute("DELETE FROM apple_cancelled_retry WHERE job_id=?1",params![id])?;
        tx.commit()?;Ok(())
    }

    /// Record a newly verified source fingerprint for an intentionally
    /// removed original without marking the cancelled Wi-Fi job as saved.
    /// This is only provenance for the next exact source comparison.
    pub fn refuse_wifi_restore_observed(&self,id:i64,size:u64,sha:&str,modified:i64,uuid:Option<&str>)->Result<(),JobError>{
        if size==0||size>i64::MAX as u64||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_hexdigit()){return Err(invalid_scan())}
        if modified<0{return self.refuse_wifi_restore(id)}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE jobs SET state='cancelled',verified_sha256=?3,last_error='Wi-Fi: verified intentional removal',updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND source='apple_usb' AND transport='apple_wifi' AND state='copying' AND expected_size=?2",params![id,size as i64,sha])?!=1{return Err(invalid_scan())}
        tx.execute("INSERT OR IGNORE INTO apple_auto_refused(job_id) VALUES(?1)",params![id])?;
        tx.execute("DELETE FROM apple_cancelled_retry WHERE job_id=?1",params![id])?;
        tx.execute("DELETE FROM apple_cancelled_retry_inflight WHERE job_id=?1",params![id])?;
        tx.execute("INSERT OR REPLACE INTO apple_source_observation(job_id,modified,size,sha,source_uuid) VALUES(?1,?2,?3,?4,?5)",params![id,modified,size as i64,sha,uuid])?;
        tx.commit()?;Ok(())
    }
    pub fn apple_refused_hash(&self,device:&str,file:&str,rel:&str,size:u64,modified:i64,uuid:Option<&str>)->Result<Option<String>,JobError>{
        if modified<0||size==0||size>i64::MAX as u64{return Ok(None)}
        self.db.query_row("SELECT o.sha FROM jobs j JOIN apple_auto_refused r ON r.job_id=j.id JOIN apple_source_observation o ON o.job_id=j.id WHERE j.source='apple_usb' AND j.transport='apple_wifi' AND j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND j.resource_kind='original' AND j.state='cancelled' AND j.last_error='Wi-Fi: verified intentional removal' AND j.expected_size=?4 AND o.size=?4 AND o.modified=?5 AND length(o.sha)=64 AND o.sha=j.verified_sha256 AND (o.source_uuid IS ?6)",params![device,file,rel,size as i64,modified,uuid],|r|r.get(0)).optional().map_err(JobError::from)
    }
    /// Atomically settle the ordinary Apple queue row and store the source
    /// metadata used by the next incremental USB or Wi-Fi pass.
    pub fn done_apple(&self,id:i64,transport:&str,size:u64,sha:&str,modified:i64,uuid:Option<&str>)->Result<(),JobError>{
        if !matches!(transport,"apple_usb"|"apple_wifi")||size==0||size>i64::MAX as u64||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_hexdigit()){return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("invalid verified Apple result".into())))}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let n=tx.execute("UPDATE jobs SET state='done',transport=?2,bytes_done=?3,verified_sha256=?4,last_error=NULL,updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND source='apple_usb' AND state IN ('copying','verifying') AND expected_size=?3",params![id,transport,size as i64,sha])?;
        if n!=1{return Err(JobError::Sql(rusqlite::Error::InvalidQuery))}
        tx.execute("DELETE FROM apple_source_observation WHERE job_id=?1",params![id])?;
        if modified>=0{tx.execute("INSERT INTO apple_source_observation(job_id,modified,size,sha,source_uuid) VALUES(?1,?2,?3,?4,?5)",params![id,modified,size as i64,sha,uuid])?;}
        tx.commit()?;Ok(())
    }
    /// The shared local/USB worker only consumes queued jobs; failed jobs wait
    /// for an explicit re-selection/retry rather than a tight retry loop.
    pub fn claim_folder(&self) -> Result<Option<Job>, JobError> {
        if self.is_paused()||self.cancellation_requested()? { return Err(JobError::Paused); }
        self.db.query_row(
            "UPDATE jobs SET state='copying', attempts=attempts+1, transport=source,updated_at=CURRENT_TIMESTAMP
             WHERE id=(SELECT id FROM jobs INDEXED BY jobs_folder_runnable_id WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued') AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%' AND NOT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1) ORDER BY id LIMIT 1)
             RETURNING id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport",
            [],row_job).optional().map_err(JobError::from)
    }

    /// Return an unstarted USB claim when its physical device is serving a
    /// different transport. It remains runnable and consumes no copy attempt.
    pub fn defer_usb_for_transport(&self, id: i64) -> Result<(), JobError> {
        let changed = self.db.execute(
            "UPDATE jobs SET state='queued',attempts=attempts-1
             WHERE id=?1 AND source='apple_usb' AND transport='apple_usb' AND state='copying' AND attempts>0",
            params![id],
        )?;
        if changed == 1 { Ok(()) } else { Err(invalid_scan()) }
    }

    pub fn folder_pending(&self) -> Result<u32,JobError> {
        self.db.query_row("SELECT COUNT(*) FROM jobs WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued','copying','verifying','paused') AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'",[], |r|r.get(0)).map_err(JobError::from)
    }

    pub fn park_folder(&self) -> Result<(),JobError> {
        self.pause();
        self.db.execute("UPDATE jobs SET state='paused',updated_at=CURRENT_TIMESTAMP WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued') AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'",[])?;
        Ok(())
    }

    pub fn resume_folder(&self) -> Result<(),JobError> {
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        self.db.execute("UPDATE jobs SET state='queued',updated_at=CURRENT_TIMESTAMP WHERE source IN ('folder','apple_usb') AND state='paused' AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'",[])?;
        self.paused.store(false,std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    /// Jobs previously authorized by explicit selection but requiring current
    /// USB allowlist validation after restart. Finished rows are never here.
    pub fn usb_resume_candidates(&self)->Result<Vec<Job>,JobError>{
        let mut stmt=self.db.prepare("SELECT id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport
            FROM jobs WHERE source='apple_usb' AND state IN ('paused','source_unavailable','queued','discovered') AND COALESCE(transport,'')!='apple_wifi' ORDER BY id")?;
        let rows=stmt.query_map([],row_job)?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
    /// Commit only IDs proven to match the latest user-approved device scan.
    /// All other incomplete USB candidates stay parked, never silently read.
    pub fn resume_checked(&self,matched:&std::collections::HashSet<i64>)->Result<CheckedResume,JobError>{
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let ids:Vec<i64>={
            let mut stmt=tx.prepare("SELECT id FROM jobs WHERE source='apple_usb' AND state IN ('paused','source_unavailable','queued','discovered') AND COALESCE(transport,'')!='apple_wifi'")?;
            let rows=stmt.query_map([],|r|r.get(0))?.collect::<Result<Vec<_>,_>>()?;
            rows
        };
        let available:std::collections::HashSet<_>=ids.iter().copied().collect();
        if !matched.is_subset(&available){return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("USB resume selection changed".into())))}
        let mut queued=0u32;let mut unavailable=0u32;
        {
            let mut stmt=tx.prepare("UPDATE jobs SET state=?2,last_error=?3,updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND source='apple_usb' AND state IN ('paused','source_unavailable','queued','discovered') AND COALESCE(transport,'')!='apple_wifi'")?;
            for id in ids{
                let (state,why)=if matched.contains(&id){queued+=1;("queued",None)}else{
                    unavailable+=1;("source_unavailable",Some("Текущий скан USB не подтвердил устройство, путь, размер и назначение файла. Запись сохранена; повторите сканирование."))
                };
                if stmt.execute(params![id,state,why])?!=1{return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("USB resume selection changed".into())))}
            }
        }
        tx.execute("UPDATE jobs SET state='queued',updated_at=CURRENT_TIMESTAMP WHERE source='folder' AND state='paused' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'",[])?;
        let pending=tx.query_row("SELECT COUNT(*) FROM jobs WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued','copying','verifying','paused') AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'",[],|r|r.get(0))?;
        tx.commit()?;
        self.paused.store(false,std::sync::atomic::Ordering::SeqCst);
        Ok(CheckedResume{matched:queued,unavailable,pending})
    }
    pub fn folder_has_paused(&self) -> Result<bool, JobError> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE source IN ('folder','apple_usb') AND state='paused' AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%')",[],|r|r.get(0)).map_err(JobError::from)
    }

    pub fn retry_folder(&self, id: i64) -> Result<bool,JobError> {
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        let state=if self.is_paused() { "paused" } else { "queued" };
        self.db.execute("UPDATE jobs SET state=?2, updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND source IN ('folder','apple_usb') AND state IN ('error','source_unavailable') AND COALESCE(transport,'')!='apple_wifi' AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'",
            params![id,state]).map(|n|n==1).map_err(JobError::from)
    }

    /// Take the next runnable job. `done` and `paused` jobs are never handed
    /// out again; an `error` job is retried until its attempts run out.
    pub fn claim(&self) -> Result<Option<Job>, JobError> {
        if self.is_paused()||self.cancellation_requested()? {
            return Err(JobError::Paused);
        }
        let next = self
            .db
            .query_row(
                "SELECT id, source, source_device_id, asset_uuid, resource_kind, rel_path,
                        expected_size, expected_sha256, transport
                 FROM jobs WHERE state IN ('discovered', 'queued', 'error') AND COALESCE(transport,'')!='icloud_local' AND source_device_id NOT LIKE 'icloud-local:%'
                 ORDER BY id LIMIT 1",
                [],
                row_job,
            )
            .optional()?;
        let Some(job) = next else {
            return Ok(None);
        };
        self.db.execute(
            "UPDATE jobs SET state = 'copying', attempts = attempts + 1,
                     transport = COALESCE(transport, ?2) WHERE id = ?1",
            params![job.id, job.source],
        )?;
        Ok(Some(job))
    }

    /// A job finished and its bytes were verified on disk. Only this call
    /// writes `done`, with the actual size and hash of the published file
    /// and the transport that carried it.
    pub fn done(&self, id: i64, transport: &str, size: u64, sha256: &str) -> Result<(), JobError> {
        self.db.execute(
            "UPDATE jobs SET state = 'done', transport = ?2, bytes_done = ?3,
                     verified_sha256 = ?4, last_error = NULL, updated_at = CURRENT_TIMESTAMP
             WHERE id = ?1",
            params![id, transport, size as i64, sha256],
        )?;
        Ok(())
    }

    /// A job failed. `retryable` keeps it in the queue (state `error`);
    /// a missing source parks it as `source_unavailable` so the queue can
    /// wait for the device without losing the rest (ТЗ §5.1).
    pub fn fail(&self, id: i64, retryable: bool, why: &str) -> Result<(), JobError> {
        let state = if retryable {
            State::Error
        } else {
            State::SourceUnavailable
        };
        self.db.execute(
            "UPDATE jobs SET state = ?2, last_error = ?3,
                     updated_at = CURRENT_TIMESTAMP WHERE id = ?1",
            params![id, state.stored(), why],
        )?;
        Ok(())
    }

    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_init(&self,scope:&str,epoch:u64)->Result<(),JobError>{
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS cloud_ingest_scope(
            id INTEGER PRIMARY KEY CHECK(id=1),scope_key TEXT NOT NULL,epoch INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS cloud_ingest_role(
            role_key TEXT PRIMARY KEY,scope_key TEXT NOT NULL,evidence TEXT NOT NULL,source_version TEXT NOT NULL,
            proof_tier TEXT NOT NULL CHECK(proof_tier IN ('independent_sha256','authenticated_transport')),
            disposition TEXT NOT NULL CHECK(disposition IN ('published_original','content_alias')),
            rel_path TEXT NOT NULL,size INTEGER NOT NULL,sha TEXT NOT NULL,
            epoch INTEGER NOT NULL,state TEXT NOT NULL CHECK(state IN ('reserved','published','done')),
            job_id INTEGER NOT NULL UNIQUE);
            CREATE INDEX IF NOT EXISTS cloud_native_uuid_observation ON apple_source_observation(lower(source_uuid))")?;
        let ep=i64::try_from(epoch).map_err(|_|invalid_scan())?;
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let prior:Option<(String,i64)>=tx.query_row("SELECT scope_key,epoch FROM cloud_ingest_scope WHERE id=1",[],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        match prior{
            None=>{tx.execute("INSERT INTO cloud_ingest_scope VALUES(1,?1,?2)",params![scope,ep])?;},
            Some((old,e)) if old==scope&&e==ep=>{},
            Some((old,e)) if old==scope&&ep>e=>{
                let pending:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM cloud_ingest_role WHERE state!='done')",[],|r|r.get(0))?;
                if pending{return Err(invalid_scan())}
                tx.execute("UPDATE cloud_ingest_scope SET epoch=?1 WHERE id=1",[ep])?;
            },
            _=>return Err(invalid_scan()),
        }
        tx.commit()?;Ok(())
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_scope_current(&self,scope:&str,epoch:u64)->Result<bool,JobError>{
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM cloud_ingest_scope WHERE id=1 AND scope_key=?1 AND epoch=?2)
            AND NOT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",params![scope,i64::try_from(epoch).map_err(|_|invalid_scan())?],|r|r.get(0))?)
    }
    /// Complete bounded native history audit, not just successful rows. Any
    /// unattributable legacy row or old acknowledgement makes absence unknown.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_native_history_audit(&self,device:&str)->Result<crate::apple_metadata::CloudJobHistory,JobError>{
        let mut out=crate::apple_metadata::CloudJobHistory::default();
        let mut q=self.db.prepare("SELECT j.source_device_id,j.resource_kind,j.state,j.rel_path,j.expected_size,j.bytes_done,j.verified_sha256,o.source_uuid,o.size,o.sha,o.modified FROM jobs j LEFT JOIN apple_source_observation o ON o.job_id=j.id WHERE j.source IN ('apple_usb','apple_wifi') LIMIT 100001")?;
        let mut rows=q.query([])?;let mut n=0;
        while let Some(r)=rows.next()?{
            n+=1;if n>100000{return Err(invalid_scan())}
            let owner:String=r.get(0)?;let kind:String=r.get(1)?;let state:String=r.get(2)?;
            let rel:String=r.get(3)?;let expected:Option<i64>=r.get(4)?;let bytes:i64=r.get(5)?;
            let hash:Option<String>=r.get(6)?;let uuid:Option<String>=r.get(7)?;
            let size:Option<i64>=r.get(8)?;let sha:Option<String>=r.get(9)?;let modified:Option<i64>=r.get(10)?;
            if owner!=device{out.unknown=true;continue}
            let Some(uid)=uuid.as_deref().and_then(crate::apple_metadata::canonical_cloud_local_uuid)else{out.unknown=true;continue};
            out.seen.insert(uid);
            if state=="done"&&kind=="original"&&bytes>0&&expected==Some(bytes)&&size==Some(bytes)&&modified.is_some_and(|v|v>=0)&&hash.as_ref()==sha.as_ref(){
                if let Some(hash)=hash.filter(|h|h.len()==64&&h.bytes().all(|b|b.is_ascii_hexdigit())){out.receipts.insert((rel,bytes as u64,hash.to_ascii_lowercase()));}
                else{out.unknown=true}
            }
        }
        let unaccounted:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM queue_history h LEFT JOIN jobs j ON j.id=h.job_id LEFT JOIN apple_source_observation o ON o.job_id=j.id WHERE h.source IN ('apple_usb','apple_wifi') AND h.state='done' AND (j.id IS NULL OR j.source_device_id!=?1 OR j.source NOT IN ('apple_usb','apple_wifi') OR o.source_uuid IS NULL OR o.size IS NOT h.bytes_done OR o.sha IS NOT h.verified_sha256 OR j.rel_path IS NOT h.rel_path))",[device],|r|r.get(0))?;
        out.unknown|=unaccounted;Ok(out)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_scope_completed_history(&self,device:&str,scope:&str)->Result<Option<std::collections::BTreeSet<crate::apple_metadata::ScopedCloudReceipt>>,JobError>{
        use crate::apple_metadata::ScopedCloudReceipt;
        let exists:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cloud_ingest_role')",[],|r|r.get(0))?;
        let mut out=std::collections::BTreeSet::new();
        if !exists{return Ok(if self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE source='icloud_native')",[],|r|r.get::<_,bool>(0))?{None}else{Some(out)})}
        let mut q=self.db.prepare("SELECT c.role_key,c.scope_key,c.evidence,c.source_version,c.proof_tier,c.rel_path,c.size,c.sha,c.state,EXISTS(SELECT 1 FROM jobs j WHERE j.id=c.job_id AND j.source='icloud_native' AND (j.source_device_id=?1 OR j.source_device_id=c.scope_key) AND j.transport='icloud_native' AND j.asset_uuid=c.role_key AND j.resource_kind='original' AND j.state='done' AND j.rel_path=c.rel_path AND j.expected_size=c.size AND j.bytes_done=c.size AND j.expected_sha256=c.sha AND j.verified_sha256=c.sha) ,c.disposition FROM cloud_ingest_role c LIMIT 100001")?;
        let mut rs=q.query([device])?;while let Some(r)=rs.next()?{
            if out.len()==100000||r.get::<_,String>(8)?!="done"||!r.get::<_,bool>(9)?{return Ok(None)}
            let size:i64=r.get(6)?;if size<=0{return Ok(None)}
            let receipt=ScopedCloudReceipt{role:r.get(0)?,scope:r.get(1)?,evidence:r.get(2)?,version:r.get(3)?,tier:r.get(4)?,rel:r.get(5)?,size:size as u64,sha:r.get(7)?,disposition:r.get(10)?};
            if !receipt.valid(scope)||!out.insert(receipt){return Ok(None)}
        }
        if self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs j WHERE j.source='icloud_native' AND NOT EXISTS(SELECT 1 FROM cloud_ingest_role c WHERE c.job_id=j.id))",[],|r|r.get::<_,bool>(0))?{return Ok(None)}
        Ok(Some(out))
    }
    /// Any prior exact native observation of this logical UUID, even a refused
    /// or removed original, blocks cloud auto-publication rather than guessing
    /// whether a resource role was the still or motion companion.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_native_history(&self,device:&str,uuid:&str)->Result<bool,JobError>{
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs j JOIN apple_source_observation o ON o.job_id=j.id
            WHERE j.source IN ('apple_usb','apple_wifi') AND j.source_device_id=?1 AND lower(o.source_uuid)=?2)",
            params![device,uuid],|r|r.get(0))?)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_journal_state(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<Option<String>,JobError>{
        let found:Option<(String,bool)>=self.db.query_row("SELECT state,scope_key=?2 AND evidence=?3 AND rel_path=?4 AND size=?5 AND sha=?6 AND epoch=?7 AND source_version=?8 AND proof_tier=?9 AND disposition=?10
            FROM cloud_ingest_role WHERE role_key=?1",params![r.role_key,r.scope_key,r.evidence,r.rel,r.size as i64,r.sha,r.epoch as i64,r.source_version,r.tier.code(),r.disposition.code()],|row|Ok((row.get(0)?,row.get(1)?))).optional()?;
        match found{None=>Ok(None),Some((s,true))=>Ok(Some(s)),_=>Err(invalid_scan())}
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_completed_prior(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<Option<bool>,JobError>{
        Ok(self.db.query_row("SELECT scope_key=?2 AND source_version=?3 AND rel_path=?4 AND size=?5 AND sha=?6 AND proof_tier=?7 AND disposition=?8
            FROM cloud_ingest_role WHERE role_key=?1 AND state='done'",
            params![r.role_key,r.scope_key,r.source_version,r.rel,r.size as i64,r.sha,r.tier.code(),r.disposition.code()],|row|row.get(0)).optional()?)
    }
    /// Bounded exact historical SHA for metadata-only cloud preflight. No
    /// path adoption and no assertion of independent Apple content digest.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_prior_transport_sha(&self,role:&str,scope:&str)->Result<Option<String>,JobError>{
        match self.cloud_prior_transport_record(role,scope)?{
            None=>Ok(None),Some((sha,_,false))=>Ok(Some(sha)),Some(_)=>Err(invalid_scan())
        }
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_prior_transport_record(&self,role:&str,scope:&str)->Result<Option<(String,String,bool)>,JobError>{
        let prior:Option<(String,String,String,String,String,String)>=self.db.query_row(
            "SELECT scope_key,proof_tier,state,sha,rel_path,disposition FROM cloud_ingest_role WHERE role_key=?1",
            [role],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        match prior{
            None=>Ok(None),
            Some((owner,tier,state,sha,rel,disposition)) if owner==scope&&tier=="authenticated_transport"
                &&matches!(state.as_str(),"done"|"published")&&sha.len()==64
                &&sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))
                &&matches!(disposition.as_str(),"published_original"|"content_alias")
                &&rel.starts_with("imported/")&&rel.len()<=512=>Ok(Some((sha,rel,disposition=="content_alias"))),
            _=>Err(invalid_scan())
        }
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_refused_content(&self,sha:&str,size:u64)->Result<bool,JobError>{
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM apple_auto_refused f JOIN apple_source_observation o ON o.job_id=f.job_id
            WHERE lower(o.sha)=?1 AND o.size=?2)",params![sha,size as i64],|r|r.get(0))?)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_historical_content(&self,sha:&str,size:u64)->Result<bool,JobError>{
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE lower(verified_sha256)=?1 AND bytes_done=?2 AND state='done')
            OR EXISTS(SELECT 1 FROM queue_history WHERE lower(verified_sha256)=?1 AND bytes_done=?2 AND state='done')",
            params![sha,size as i64],|r|r.get(0))?)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_reserve(&self,device:&str,r:&crate::cloud_reconciliation::ingestion::Record)->Result<(),JobError>{
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if !self.cloud_scope_current(&r.scope_key,r.epoch)?||(match r.uuid.as_deref(){Some(uid)=>self.cloud_native_history(device,uid)?,None=>false})||self.cloud_journal_state(r)?.is_some(){return Err(invalid_scan())}
        // Not an AFC path and never a runnable manual/USB queue job.
        let id:i64=tx.query_row("INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,state,transport,attempts)
            VALUES('icloud_native',?1,?2,'original',?3,?4,?5,'source_unavailable','icloud_native',1) RETURNING id",
            params![device,r.role_key,r.rel,r.size as i64,r.sha],|row|row.get(0))?;
        tx.execute("INSERT INTO cloud_ingest_role VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'reserved',?11)",
            params![r.role_key,r.scope_key,r.evidence,r.source_version,r.tier.code(),r.disposition.code(),r.rel,r.size as i64,r.sha,r.epoch as i64,id])?;
        // A standalone role identifies itself. Native Live motion is linked
        // only by the authenticated still role in Record (not filename/size).
        // A legacy, unproven row is never assigned a guessed identity.
        let hex_key=|v:&str|v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b));
        if hex_key(&r.scope_key)&&hex_key(&r.role_key){
            if let Some(parent)=&r.live_still {
                if parent!=&r.role_key&&hex_key(parent){
                    // The exact paired still was settled before motion can
                    // be reserved. Require its durable receipt and job row.
                    let prior:Option<i64>=tx.query_row("SELECT c.job_id FROM cloud_ingest_role c JOIN jobs j ON j.id=c.job_id
                       WHERE c.role_key=?1 AND c.scope_key=?2 AND c.state='done' AND j.source='icloud_native' AND j.transport='icloud_native'
                       AND j.asset_uuid=c.role_key AND j.state='done' AND j.rel_path=c.rel_path AND j.bytes_done=c.size AND j.verified_sha256=c.sha",
                       params![parent,r.scope_key],|row|row.get(0)).optional()?;
                    if let Some(prior)=prior {
                        // Fresh exact pair evidence may establish the old still
                        // identity, but never overwrite conflicting identity.
                        tx.execute("INSERT OR IGNORE INTO queue_media_identity VALUES(?1,?2,?3,?3)",params![prior,r.scope_key,parent])?;
                        let same:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM queue_media_identity WHERE job_id=?1 AND scope_key=?2 AND role_key=?3 AND logical_key=?3)",params![prior,r.scope_key,parent],|row|row.get(0))?;
                        if same {tx.execute("INSERT INTO queue_media_identity VALUES(?1,?2,?3,?4)",params![id,r.scope_key,r.role_key,parent])?;}
                    }
                }
            } else {
                tx.execute("INSERT INTO queue_media_identity VALUES(?1,?2,?3,?3)",params![id,r.scope_key,r.role_key])?;
            }
        }
        tx.commit()?;Ok(())
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_published(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<(),JobError>{
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if self.cloud_journal_state(r)?.as_deref()!=Some("reserved"){return Err(invalid_scan())}
        if tx.execute("UPDATE cloud_ingest_role SET state='published' WHERE role_key=?1",[&r.role_key])?!=1{return Err(invalid_scan())}
        tx.commit()?;Ok(())
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_settle(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<(),JobError>{
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if self.cloud_journal_state(r)?.as_deref()!=Some("published"){return Err(invalid_scan())}
        let n=tx.execute("UPDATE jobs SET state='done',bytes_done=?2,verified_sha256=?3,updated_at=CURRENT_TIMESTAMP
            WHERE id=(SELECT job_id FROM cloud_ingest_role WHERE role_key=?1) AND source='icloud_native' AND transport='icloud_native'
                AND asset_uuid=?1 AND rel_path=?4 AND expected_size=?2 AND expected_sha256=?3 AND state='source_unavailable'",
            params![r.role_key,r.size as i64,r.sha,r.rel])?;
        if n!=1{return Err(invalid_scan())}
        tx.execute("UPDATE cloud_ingest_role SET state='done' WHERE role_key=?1",[&r.role_key])?;
        tx.commit()?;Ok(())
    }

    /// Jobs not yet finished, oldest first: what a resumed import continues
    /// with after a restart or a transport switch.
    pub fn unfinished(&self) -> Result<Vec<(i64, String)>, JobError> {
        let mut sql = self
            .db
            .prepare("SELECT id, state FROM jobs WHERE state NOT IN ('done','cancelled') ORDER BY id")?;
        let rows = sql
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn state_of(&self, id: i64) -> Result<String, JobError> {
        self.db
            .query_row("SELECT state FROM jobs WHERE id = ?1", params![id], |row| {
                row.get(0)
            })
            .map_err(JobError::from)
    }
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS jobs (
    id               INTEGER PRIMARY KEY,
    source           TEXT NOT NULL,
    source_device_id TEXT NOT NULL,
    asset_uuid       TEXT NOT NULL,
    resource_kind    TEXT NOT NULL,
    rel_path         TEXT NOT NULL,
    expected_size    INTEGER,
    expected_sha256  TEXT,
    state            TEXT NOT NULL DEFAULT 'queued',
    bytes_done       INTEGER NOT NULL DEFAULT 0,
    verified_sha256  TEXT,
    attempts         INTEGER NOT NULL DEFAULT 0,
    transport        TEXT,
    last_error       TEXT,
    updated_at       TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(source, source_device_id, asset_uuid, resource_kind, rel_path)
);
-- Completed history does not grow the claim scan. Keep the predicate identical
-- to claim_folder's FIFO selection.
CREATE INDEX IF NOT EXISTS jobs_folder_runnable_id ON jobs(id)
    WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued');
CREATE TABLE IF NOT EXISTS apple_source_observation(job_id INTEGER PRIMARY KEY,modified INTEGER NOT NULL,size INTEGER NOT NULL,sha TEXT NOT NULL,source_uuid TEXT);
CREATE TABLE IF NOT EXISTS queue_acknowledged(job_id INTEGER PRIMARY KEY);
-- Presentation-only, native proven cloud logical identity. No authority or
-- retry policy derives from this table. Old jobs intentionally have no row.
CREATE TABLE IF NOT EXISTS queue_media_identity(job_id INTEGER PRIMARY KEY,
    scope_key TEXT NOT NULL CHECK(length(scope_key)=64 AND scope_key NOT GLOB '*[^0-9a-f]*'),
    role_key TEXT NOT NULL CHECK(length(role_key)=64 AND role_key NOT GLOB '*[^0-9a-f]*'),
    logical_key TEXT NOT NULL CHECK(length(logical_key)=64 AND logical_key NOT GLOB '*[^0-9a-f]*'));
CREATE TABLE IF NOT EXISTS queue_reset_intent(id INTEGER PRIMARY KEY CHECK(id=1));
CREATE TABLE IF NOT EXISTS apple_scan_generation(id INTEGER PRIMARY KEY CHECK(id=1),generation INTEGER NOT NULL CHECK(generation>=0));
INSERT OR IGNORE INTO apple_scan_generation(id,generation) VALUES(1,0);
CREATE TABLE IF NOT EXISTS apple_scan_checkpoint(id INTEGER PRIMARY KEY CHECK(id=1),scope BLOB NOT NULL CHECK(length(scope)=32),generation INTEGER NOT NULL,db_size INTEGER NOT NULL,db_mtime INTEGER NOT NULL,wal_size INTEGER,wal_mtime INTEGER,snapshot_sha BLOB NOT NULL CHECK(length(snapshot_sha)=32),folder TEXT NOT NULL,name TEXT NOT NULL,version INTEGER NOT NULL,saved_unix INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS apple_cancelled_retry(job_id INTEGER PRIMARY KEY,scope BLOB NOT NULL CHECK(length(scope)=32),generation INTEGER NOT NULL,device TEXT NOT NULL,resource_path TEXT NOT NULL,relative_path TEXT NOT NULL,size INTEGER NOT NULL,issued_unix INTEGER NOT NULL,expires_unix INTEGER NOT NULL,attempts_left INTEGER NOT NULL CHECK(attempts_left BETWEEN 0 AND 3));
CREATE TABLE IF NOT EXISTS apple_cancelled_retry_inflight(job_id INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS apple_auto_refused(job_id INTEGER PRIMARY KEY);
CREATE TRIGGER IF NOT EXISTS apple_scan_revoke_on_reset AFTER INSERT ON queue_reset_intent BEGIN
 UPDATE apple_scan_generation SET generation=generation+1 WHERE id=1;
 DELETE FROM apple_scan_checkpoint;
 DELETE FROM apple_cancelled_retry;
END;
-- An explicitly retried file cannot fall into an ordinary automatic
-- error retry after an interruption, crash recovery or older app rollback.
-- Done remains done; every other terminal state returns to cancelled.
CREATE TRIGGER IF NOT EXISTS apple_cancelled_retry_terminal AFTER UPDATE OF state ON jobs
 WHEN NEW.state NOT IN ('copying','verifying') AND EXISTS(SELECT 1 FROM apple_cancelled_retry_inflight i WHERE i.job_id=NEW.id) BEGIN
 UPDATE jobs SET state='cancelled' WHERE id=NEW.id AND NEW.state NOT IN ('done','cancelled');
 DELETE FROM apple_cancelled_retry WHERE job_id=NEW.id AND (NEW.state='done' OR attempts_left<=0 OR expires_unix<CAST(strftime('%s','now') AS INTEGER));
 DELETE FROM apple_cancelled_retry_inflight WHERE job_id=NEW.id;
END;
CREATE TABLE IF NOT EXISTS queue_history(event_id INTEGER PRIMARY KEY,job_id INTEGER NOT NULL,state TEXT NOT NULL,source TEXT NOT NULL,rel_path TEXT NOT NULL,expected_size INTEGER,attempts INTEGER NOT NULL,bytes_done INTEGER NOT NULL,verified_sha256 TEXT,transport TEXT,last_error TEXT,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS queue_history_done_job ON queue_history(job_id) WHERE state='done';
CREATE TRIGGER IF NOT EXISTS queue_preserve_ack_before_recheck BEFORE UPDATE OF state ON jobs WHEN OLD.state='done' AND NEW.state!='done' AND EXISTS(SELECT 1 FROM queue_acknowledged WHERE job_id=OLD.id) BEGIN
 INSERT INTO queue_history(job_id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at) VALUES(OLD.id,OLD.state,OLD.source,OLD.rel_path,OLD.expected_size,OLD.attempts,OLD.bytes_done,OLD.verified_sha256,OLD.transport,OLD.last_error,OLD.updated_at); END;
CREATE TRIGGER IF NOT EXISTS queue_unacknowledge_recheck AFTER UPDATE OF state ON jobs WHEN NEW.state!='done' BEGIN DELETE FROM queue_acknowledged WHERE job_id=NEW.id; END;
CREATE TRIGGER IF NOT EXISTS apple_auto_refusal_clear_after_done AFTER UPDATE OF state ON jobs WHEN NEW.state='done' AND NEW.transport='apple_usb' BEGIN DELETE FROM apple_auto_refused WHERE job_id=NEW.id; END;
CREATE TRIGGER IF NOT EXISTS queue_unacknowledge_delete AFTER DELETE ON jobs BEGIN DELETE FROM queue_acknowledged WHERE job_id=OLD.id; END;
"#;

fn row_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        id: row.get(0)?,
        source: row.get(1)?,
        source_device_id: row.get(2)?,
        asset_uuid: row.get(3)?,
        resource_kind: row.get(4)?,
        rel_path: row.get(5)?,
        expected_size: row.get::<_, Option<i64>>(6)?.map(|v| v as u64),
        expected_sha256: row.get(7)?,
        transport: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> (tempfile::TempDir, JobManager) {
        let dir = tempfile::tempdir().unwrap();
        let jobs = JobManager::open(&dir.path().join(".ifoto/jobs.db")).unwrap();
        (dir, jobs)
    }

    #[cfg(feature="experimental-cloud-ingestion")]
    #[test]
    fn proven_cloud_queue_object_counts_survive_reopen_partial_pair_and_legacy(){
        use crate::cloud_reconciliation::ingestion::{Record,ProofTier,ReceiptDisposition};
        let (dir,j)=manager();let path=dir.path().join(".ifoto/jobs.db");
        let scope="a".repeat(64);j.cloud_init(&scope,1).unwrap();
        let make=|ch:&str,parent:Option<String>|{
            let key=ch.repeat(64);
            Record{live_still:parent,scope_key:scope.clone(),role_key:key.clone(),evidence:"e".repeat(64),
                source_version:"f".repeat(64),uuid:None,rel:format!("imported/icloud/{key}.jpg"),size:4,
                sha:"d".repeat(64),epoch:1,tier:ProofTier::AuthenticatedTransport,disposition:ReceiptDisposition::PublishedOriginal}
        };
        let counts=|s:QueueSummary|(s.total,s.done,s.known_media_objects,s.known_media_done,s.known_media_files);
        let still=make("1",None);
        j.cloud_reserve("fixture",&still).unwrap();
        assert_eq!(counts(j.queue_summary().unwrap()),(1,0,1,0,1));
        j.cloud_published(&still).unwrap();j.cloud_settle(&still).unwrap();
        // Only the still has entered this queue so far; no assertion about
        // all source resources. As soon as motion enters, the same object's
        // current queue work is incomplete until both roles are done.
        assert_eq!(counts(j.queue_summary().unwrap()),(1,1,1,1,1));
        // Simulate old schema: absence of a proof is not guessed on reopen.
        j.db.execute_batch("DROP TABLE queue_media_identity").unwrap();drop(j);
        let j=JobManager::open(&path).unwrap();
        assert_eq!(counts(j.queue_summary().unwrap()),(1,1,0,0,0));
        let motion=make("2",Some(still.role_key.clone()));
        j.cloud_reserve("fixture",&motion).unwrap();
        assert_eq!(counts(j.queue_summary().unwrap()),(2,1,1,0,2));
        assert!(j.cloud_reserve("fixture",&motion).is_err()); // no duplicate
        let video=make("3",None);
        j.cloud_reserve("fixture",&video).unwrap();j.cloud_published(&video).unwrap();j.cloud_settle(&video).unwrap();
        assert_eq!(counts(j.source_summary(QueueSource::ICloud).unwrap()),(3,2,2,1,3));
        let usb=j.enqueue_usb("phone","/DCIM/fixture.jpg","imported/fixture.jpg",4).unwrap();
        assert_eq!(j.enqueue_usb("phone","/DCIM/fixture.jpg","imported/fixture.jpg",4).unwrap(),usb);
        j.park_folder().unwrap();
        assert_eq!(counts(j.queue_summary().unwrap()),(4,2,2,1,3));
        assert_eq!(counts(j.source_summary(QueueSource::Usb).unwrap()),(1,0,0,0,0));
        assert_eq!(counts(j.source_summary(QueueSource::Wifi).unwrap()),(0,0,0,0,0));
        drop(j);let j=JobManager::open(&path).unwrap();
        assert_eq!(counts(j.queue_summary().unwrap()),(4,2,2,1,3));
        j.cloud_published(&motion).unwrap();j.cloud_settle(&motion).unwrap();
        assert_eq!(counts(j.source_summary(QueueSource::ICloud).unwrap()),(3,3,2,2,3));
        // A missing parent receipt cannot establish a motion identity, even
        // though the technical reservation is retained for recovery.
        let unknown=make("4",Some("9".repeat(64)));
        j.cloud_reserve("fixture",&unknown).unwrap();
        assert_eq!(counts(j.source_summary(QueueSource::ICloud).unwrap()),(4,3,2,2,3));
        assert_eq!(j.acknowledge_done().unwrap(),3);
        assert_eq!(counts(j.source_summary(QueueSource::ICloud).unwrap()),(1,0,0,0,0));
        let wifi=j.claim_independent_wifi("phone2","/DCIM/wifi.jpg","imported/wifi.jpg",5).unwrap().unwrap();
        j.fail(wifi.id,false,"synthetic disconnect").unwrap();
        assert_eq!(counts(j.source_summary(QueueSource::Wifi).unwrap()),(1,0,0,0,0));
        let (_other_dir,other)=manager();assert_eq!(counts(other.queue_summary().unwrap()),(0,0,0,0,0));
    }

    #[test]
    fn cancelled_retry_history_lookup_uses_partial_index(){
        let (_dir,j)=manager();
        let mut stmt=j.db.prepare("EXPLAIN QUERY PLAN SELECT COUNT(*) FROM jobs j WHERE j.source_device_id=?1 AND j.state='cancelled' AND NOT EXISTS(SELECT 1 FROM queue_history h WHERE h.job_id=j.id AND h.state='done')").unwrap();
        let plans=stmt.query_map(["synthetic"],|r|r.get::<_,String>(3)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
        assert!(plans.iter().any(|v|v.contains("queue_history_done_job")));
    }
    #[test]
    fn legacy_queue_with_reset_intent_migrates_without_any_retry_permission(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("legacy.db");
        let db=rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE queue_reset_intent(id INTEGER PRIMARY KEY CHECK(id=1));INSERT INTO queue_reset_intent VALUES(1);").unwrap();drop(db);
        let j=JobManager::open(&path).unwrap();assert!(j.cancellation_requested().unwrap());
        assert!(j.authorize_cancelled_apple_retry("aa",&[1;32],0,1).is_err());
        j.settle_cancel().unwrap();assert_eq!(j.cancelled_apple_retry_pending("aa",&[1;32],0).unwrap(),0);
        j.request_cancel().unwrap();assert_eq!(j.apple_scan_generation().unwrap(),1);
    }
    #[test]
    fn explicit_cancelled_retry_is_exact_one_shot_and_reset_revokes(){
        let (dir,j)=manager();let path=dir.path().join(".ifoto/jobs.db");
        let a=j.enqueue_usb("aa","/DCIM/100APPLE/A.JPG","imported/a.jpg",5).unwrap();
        let b=j.enqueue_usb("aa","/DCIM/100APPLE/B.JPG","imported/b.jpg",6).unwrap();
        let old=j.enqueue_usb("aa","/DCIM/100APPLE/OLD.JPG","imported/old.jpg",5).unwrap();
        j.db.execute("UPDATE jobs SET verified_sha256=?2,bytes_done=5 WHERE id=?1",params![old,"a".repeat(64)]).unwrap();
        j.request_cancel().unwrap();j.settle_cancel().unwrap();
        let scope=[7;32];let g=j.apple_scan_generation().unwrap();assert_eq!(j.retry_cancelled_apple_count("aa").unwrap(),2);
        assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/A.JPG","imported/a.jpg",5,&scope,g).unwrap().is_none());
        assert!(j.authorize_cancelled_apple_retry("aa",&scope,g,3).is_err());
        j.authorize_cancelled_apple_retry("aa",&scope,g,2).unwrap();drop(j);
        let j=JobManager::open(&path).unwrap();
        assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/A.JPG","imported/a.jpg",5,&[8;32],g).unwrap().is_none());
        assert!(j.claim_cancelled_apple_retry("bb","/DCIM/100APPLE/A.JPG","imported/a.jpg",5,&scope,g).unwrap().is_none());
        assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/A.JPG","imported/a.jpg",6,&scope,g).unwrap().is_none());
        assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/OLD.JPG","imported/old.jpg",5,&scope,g).unwrap().is_none());
        assert_eq!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/A.JPG","imported/a.jpg",5,&scope,g).unwrap().unwrap().id,a);
        assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/A.JPG","imported/a.jpg",5,&scope,g).unwrap().is_none());
        j.refuse_cancelled_apple_retry(a).unwrap();assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/A.JPG","imported/a.jpg",5,&scope,g).unwrap().is_none());
        j.db.execute("UPDATE apple_cancelled_retry SET issued_unix=0,expires_unix=86400",[]).unwrap();
        assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/B.JPG","imported/b.jpg",6,&scope,g).unwrap().is_none());
        j.authorize_cancelled_apple_retry("aa",&scope,g,2).unwrap();
        // Simulate an older app writing only the old reset-intent SQL.
        j.db.execute("INSERT OR IGNORE INTO queue_reset_intent(id) VALUES(1)",[]).unwrap();
        j.request_cancel().unwrap();j.request_cancel().unwrap();j.settle_cancel().unwrap();
        let g2=j.apple_scan_generation().unwrap();assert_eq!(g2,g+1);
        assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/B.JPG","imported/b.jpg",6,&scope,g2).unwrap().is_none());assert_eq!(j.state_of(b).unwrap(),"cancelled");
        // Crash recovery returns the consumed explicit attempt to cancelled,
        // never to ordinary WiFi error retry.
        j.authorize_cancelled_apple_retry("aa",&scope,g2,2).unwrap();
        j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/B.JPG","imported/b.jpg",6,&scope,g2).unwrap().unwrap();
        j.recover_stuck().unwrap();assert_eq!(j.state_of(b).unwrap(),"cancelled");
        assert!(j.claim_auto_apple("aa","/DCIM/100APPLE/B.JPG","imported/b.jpg",6).unwrap().is_none());
        for _ in 0..2{
            assert_eq!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/B.JPG","imported/b.jpg",6,&scope,g2).unwrap().unwrap().id,b);
            j.fail(b,false,"synthetic WiFi interruption").unwrap();assert_eq!(j.state_of(b).unwrap(),"cancelled");
        }
        assert!(j.claim_cancelled_apple_retry("aa","/DCIM/100APPLE/B.JPG","imported/b.jpg",6,&scope,g2).unwrap().is_none());
        assert!(j.claim_auto_apple("aa","/DCIM/100APPLE/B.JPG","imported/b.jpg",6).unwrap().is_none());
    }
    #[test]
    fn apple_priority_history_is_device_scoped_and_not_filename_based(){
        let (_d,j)=manager();
        let sha="a".repeat(64);
        let a=j.enqueue_usb("aa","/DCIM/100APPLE/SAME.JPG","imported/a.jpg",5).unwrap();
        assert_eq!(j.claim_folder().unwrap().unwrap().id,a);j.done_apple(a,"apple_usb",5,&sha,1700000000000000000,Some("12345678-1234-1234-1234-123456789012")).unwrap();
        let b=j.enqueue_usb("bb","/DCIM/101APPLE/SAME.JPG","imported/b.jpg",5).unwrap();
        assert_eq!(j.claim_folder().unwrap().unwrap().id,b);j.done(b,"apple_usb",5,&sha).unwrap();
        j.enqueue_usb("aa","/DCIM/100APPLE/CANCELLED.JPG","imported/c.jpg",5).unwrap();
        j.request_cancel().unwrap();j.settle_cancel().unwrap();
        j.enqueue_usb("aa","/DCIM/100APPLE/QUEUED.JPG","imported/q.jpg",5).unwrap();
        let e=j.enqueue_usb("aa","/DCIM/100APPLE/ERROR.JPG","imported/e.jpg",5).unwrap();j.fail(e,true,"synthetic error").unwrap();
        let hints=j.apple_history_hints("aa").unwrap().unwrap();
        assert!(hints.paths.contains("/DCIM/100APPLE/SAME.JPG"));
        for other in ["/DCIM/101APPLE/SAME.JPG","/DCIM/100APPLE/CANCELLED.JPG","/DCIM/100APPLE/QUEUED.JPG","/DCIM/100APPLE/ERROR.JPG"]{assert!(!hints.paths.contains(other));}
        assert!(hints.uuids.contains("12345678-1234-1234-1234-123456789012"));
    }
    #[test]
    fn legacy_apple_mtime_raw_ns_and_sqlite_second_precision(){
        let (_dir,j)=manager();let sha="a".repeat(64);
        let file="/DCIM/100APPLE/SYNTHETIC.JPG";let rel="imported/synthetic.jpg";
        let id=j.enqueue_usb("aabb",file,rel,5).unwrap();j.claim_folder().unwrap().unwrap();
        j.done(id,"apple_usb",5,&sha).unwrap();
        j.db.execute("UPDATE jobs SET updated_at='2023-11-14 22:13:20' WHERE id=?1",[id]).unwrap();
        let ns=1_700_000_000_000_000_000i64;
        assert_eq!(JobManager::legacy_mtime_seconds(ns),Some(1_700_000_000));
        assert_eq!(JobManager::legacy_mtime_seconds(ns+1),Some(1_700_000_001));
        for invalid in [-1,0,1_700_000_000,1_700_000_000_000,1_700_000_000_000_000]{
            assert_eq!(j.legacy_apple_hash("aabb",file,rel,5,invalid).unwrap(),None);
            assert!(!j.adopt_legacy_apple("aabb",file,rel,5,invalid,&sha,None).unwrap());
        }
        assert_eq!(j.legacy_apple_hash("aabb",file,rel,5,ns+1).unwrap(),None);
        assert!(!j.adopt_legacy_apple("aabb",file,rel,5,ns+1,&sha,None).unwrap());
        assert_eq!(j.legacy_apple_hash("aabb",file,rel,5,ns-1).unwrap(),Some(sha.clone()));
        assert!(j.adopt_legacy_apple("aabb",file,rel,5,ns-1,&sha,None).unwrap());
        // Persist source timestamp in original ns, not the comparison unit.
        assert_eq!(j.apple_observed_hash("aabb",file,rel,5,ns-1,None).unwrap(),Some(sha));
        assert_eq!(j.apple_observed_hash("aabb",file,rel,5,ns,None).unwrap(),None);
    }
    #[test]
    fn scan_checkpoint_survives_reopen_but_not_changed_revision_or_cancel(){
        let (dir,j)=manager();let path=dir.path().join(".ifoto/jobs.db");
        let rev=AppleScanRevision{db:(100,1),wal:Some((0,2)),snapshot_sha256:[3;32]};
        let cursor=AppleScanCursor{folder:"100APPLE".into(),name:"IMG_1.JPG".into()};
        let scope=[1;32];let generation=j.apple_scan_generation().unwrap();
        j.save_apple_scan_cursor(&scope,generation,&rev,&cursor).unwrap();drop(j);
        let j=JobManager::open(&path).unwrap();
        assert!(j.apple_scan_cursor(&scope,generation,&rev).unwrap()==Some(cursor.clone()));
        let mut changed=rev.clone();changed.snapshot_sha256=[4;32];
        assert!(j.apple_scan_cursor(&scope,generation,&changed).unwrap().is_none());
        assert!(j.apple_scan_cursor(&[2;32],generation,&rev).unwrap().is_none());
        j.db.execute("UPDATE apple_scan_checkpoint SET saved_unix=0",[]).unwrap();
        assert!(j.apple_scan_cursor(&scope,generation,&rev).unwrap().is_none());
        j.save_apple_scan_cursor(&scope,generation,&rev,&cursor).unwrap();
        j.db.execute("UPDATE apple_scan_checkpoint SET folder=x'FF'",[]).unwrap();
        assert!(j.apple_scan_cursor(&scope,generation,&rev).unwrap().is_none());
        j.save_apple_scan_cursor(&scope,generation,&rev,&cursor).unwrap();
        let bad=AppleScanCursor{folder:"../outside".into(),name:"IMG.JPG".into()};
        assert!(j.save_apple_scan_cursor(&scope,generation,&rev,&bad).is_err());
        j.request_cancel().unwrap();assert!(j.apple_scan_cursor(&scope,generation,&rev).unwrap().is_none());
        assert!(j.save_apple_scan_cursor(&scope,generation,&rev,&cursor).is_err());j.settle_cancel().unwrap();
        assert_ne!(j.apple_scan_generation().unwrap(),generation);
        assert!(j.save_apple_scan_cursor(&scope,generation,&rev,&cursor).is_err());
    }
    #[test]
    fn runnable_index_reopens_old_queue_and_keeps_fifo_claims(){
        let (dir,j)=manager();
        let path=dir.path().join(".ifoto/jobs.db");
        let names:Vec<_>=(0..20_000).map(|i|format!("/DCIM/{i}.JPG")).collect();
        let entries:Vec<_>=names.iter().map(|file|UsbQueueEntry{file,rel:"imported/synthetic.jpg",size:100}).collect();
        j.enqueue_usb_batch("synthetic",&entries,|_|{}).unwrap();
        j.db.execute("UPDATE jobs SET state='done',bytes_done=100,verified_sha256='synthetic' WHERE id<20000",[]).unwrap();
        let a=j.enqueue_folder("folder","source","imported/folder.jpg",10).unwrap();
        let expected=j.queue_summary().unwrap();
        j.db.execute_batch("DROP INDEX jobs_folder_runnable_id").unwrap();
        let candidate="SELECT id FROM jobs WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued') AND NOT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1) ORDER BY id LIMIT 1";
        let indexed_candidate=candidate.replace("FROM jobs WHERE","FROM jobs INDEXED BY jobs_folder_runnable_id WHERE");
        let time_lookup=|db:&Connection,sql:&str|{
            let mut query=db.prepare(sql).unwrap();
            let start=std::time::Instant::now();
            for _ in 0..500{assert_eq!(query.query_row([],|r|r.get::<_,i64>(0)).unwrap(),20_000);}
            start.elapsed()
        };
        let before=time_lookup(&j.db,candidate);
        drop(j);
        let j=JobManager::open(&path).unwrap();
        assert_eq!(j.queue_summary().unwrap(),expected);
        let plan=j.db.prepare(&format!("EXPLAIN QUERY PLAN {indexed_candidate}")).unwrap().query_map([],|r|r.get::<_,String>(3)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
        assert!(plan.iter().any(|line|line.contains("jobs_folder_runnable_id")),"query plan: {plan:?}");
        let after=time_lookup(&j.db,&indexed_candidate);
        eprintln!("synthetic 20k-row queue, 500 next-candidate lookups: previous={before:?}, indexed={after:?}");
        let other=JobManager::open(&path).unwrap();
        assert_eq!(j.claim_folder().unwrap().unwrap().id,20_000);
        assert_eq!(other.claim_folder().unwrap().unwrap().id,a);
        assert!(j.claim_folder().unwrap().is_none());
        assert_eq!(j.state_of(20_000).unwrap(),"copying");
        assert_eq!(j.state_of(a).unwrap(),"copying");
        j.request_cancel().unwrap();
        assert!(matches!(other.claim_folder(),Err(JobError::Paused)));
    }

    #[test]
    fn acknowledged_done_preserves_history_and_unresolved(){
        let (dir,jobs)=manager();let good=jobs.enqueue_usb("fixture","good","good.jpg",20).unwrap();jobs.done(good,"apple_usb",20,"synthetic").unwrap();
        let bad=jobs.enqueue_usb("fixture","bad","bad.jpg",30).unwrap();jobs.fail(bad,true,"synthetic").unwrap();let gone=jobs.enqueue_usb("fixture","gone","gone.jpg",40).unwrap();jobs.fail(gone,false,"synthetic").unwrap();let waiting=jobs.enqueue_usb("fixture","waiting","waiting.jpg",50).unwrap();jobs.park_folder().unwrap();
        assert_eq!(jobs.acknowledge_done().unwrap(),1);assert_eq!(jobs.acknowledge_done().unwrap(),0);let s=jobs.queue_summary().unwrap();assert_eq!((s.total,s.archived_done,s.done,s.error,s.source_unavailable,s.paused),(3,1,0,1,1,1));assert_eq!(jobs.recent(10).unwrap().len(),4);assert_eq!(jobs.journal_page("history",None,50).unwrap()[0].id,good);let first=jobs.journal_page("problems",None,1).unwrap()[0].id;assert_eq!(first,gone);assert_eq!(jobs.journal_page("problems",Some(first),50).unwrap()[0].id,bad);assert_eq!(jobs.state_of(waiting).unwrap(),"paused");
        drop(jobs);let jobs=JobManager::open(&dir.path().join(".ifoto/jobs.db")).unwrap();assert_eq!(jobs.queue_summary().unwrap(),s);assert_eq!(jobs.enqueue_usb("fixture","good","good.jpg",20).unwrap(),good);assert_eq!(jobs.journal_page("history",None,50).unwrap()[0].state,"done");assert_eq!(jobs.queue_summary().unwrap().total,4);assert_eq!(jobs.state_of(good).unwrap(),"paused");assert!(jobs.is_paused());
    }
    #[test]
    fn cancellation_settles_only_after_lease_and_survives_reopen(){
        let (dir,j)=manager();let completed=j.enqueue_usb("fixture","a","a.jpg",20).unwrap();j.done(completed,"apple_usb",20,"verified").unwrap();let pending=j.enqueue_usb("fixture","b","b.jpg",21).unwrap();let failure=j.enqueue_usb("fixture","c","c.jpg",22).unwrap();j.fail(failure,true,"error retained").unwrap();let leased=j.enqueue_usb("fixture","d","d.jpg",23).unwrap();j.db.execute("UPDATE jobs SET state='copying' WHERE id=?1",params![leased]).unwrap();j.request_cancel().unwrap();assert!(j.cancellation_requested().unwrap());assert!(j.settle_cancel().is_err());assert_eq!(j.state_of(leased).unwrap(),"copying");assert!(matches!(j.claim_folder(),Err(JobError::Paused)));j.done(leased,"apple_usb",23,"verified2").unwrap();drop(j);
        let j=JobManager::open(&dir.path().join(".ifoto/jobs.db")).unwrap();assert!(j.cancellation_requested().unwrap());let r=j.settle_cancel().unwrap();assert_eq!(r,CancelledQueue{cancelled:1,archived_done:2,archived_errors:1});assert!(!j.cancellation_requested().unwrap());assert_eq!(j.state_of(pending).unwrap(),"cancelled");assert_eq!(j.state_of(failure).unwrap(),"cancelled");assert_eq!(j.state_of(completed).unwrap(),"done");assert!(j.claim_folder().unwrap().is_none());let s=j.queue_summary().unwrap();assert_eq!((s.total,s.archived_done,s.archived_errors,s.archived_cancelled),(0,2,1,1));assert!(j.retry_candidate(failure).unwrap().is_none());
        let history=j.journal_page("history",None,51).unwrap();assert_eq!(history.len(),4);assert!(history.iter().any(|r|r.state=="error"&&r.last_error.as_deref()==Some("error retained")));assert_eq!(j.enqueue_usb("fixture","a","a.jpg",20).unwrap(),completed);assert_eq!(j.enqueue_usb("fixture","b","b.jpg",21).unwrap(),pending);assert_eq!(j.journal_page("history",None,51).unwrap().len(),4);assert_eq!(j.folder_pending().unwrap(),2);assert_eq!(j.settle_cancel().unwrap(),CancelledQueue::default());
    }
    #[test]
    fn durable_queue_progress_survives_restart_and_ignores_unverified_bytes() {
        let (dir,jobs)=manager();
        let names:Vec<_>=(0..5352).map(|i|format!("/DCIM/{i}.JPG")).collect();
        let entries:Vec<_>=names.iter().map(|file|UsbQueueEntry{file,rel:"imported/synthetic.jpg",size:100}).collect();
        jobs.enqueue_usb_batch("synthetic",&entries,|_|{}).unwrap();
        for _ in 0..161 {
            let job=jobs.claim_folder().unwrap().unwrap();
            jobs.done(job.id,"apple_usb",100,"test").unwrap();
        }
        jobs.park_folder().unwrap();
        let before=jobs.queue_summary().unwrap();
        assert_eq!((before.total,before.done,before.paused,before.verified_bytes,before.known_total_bytes),(5352,161,5191,16100,535200));
        drop(jobs);
        let jobs=JobManager::open(&dir.path().join(".ifoto/jobs.db")).unwrap();
        assert_eq!(jobs.queue_summary().unwrap(),before);
        assert!(jobs.is_paused(),"pause must survive reopening");
        assert!(matches!(jobs.claim_folder(),Err(JobError::Paused)));
        jobs.resume_folder().unwrap();
        let active=jobs.claim_folder().unwrap().unwrap();
        assert_eq!(jobs.recent_for_queue(1).unwrap()[0].id,active.id);
        assert_eq!(jobs.queue_summary().unwrap().copying,1);
        // Explicit recheck of done row: old bytes_done must not inflate
        // the currently verified meter until the bytes verify again.
        jobs.enqueue_usb_batch("synthetic",&entries[..1],|_|{}).unwrap();
        assert_eq!(jobs.queue_summary().unwrap().verified_bytes,16000);
        jobs.fail(active.id,false,"synthetic offline").unwrap();
        assert_eq!(jobs.queue_summary().unwrap().source_unavailable,1);
        jobs.enqueue("safari","fixture","unknown","original","unknown.jpg",None,None).unwrap();
        assert_eq!(jobs.queue_summary().unwrap().unknown_sizes,1);
    }
    #[test]
    fn usb_batch_5352_one_commit_reselection_pause_and_unplug() {
        let (dir,jobs)=manager();
        let names:Vec<_>=(0..5352).map(|i|format!("/DCIM/100APPLE/IMG_{i:05}.JPG")).collect();
        let rels:Vec<_>=(0..5352).map(|i|format!("imported/2026-12/IMG_{i:05}.JPG")).collect();
        let entries:Vec<_>=names.iter().zip(&rels).map(|(file,rel)|UsbQueueEntry{file,rel,size:100}).collect();
        let other=Connection::open(dir.path().join(".ifoto/jobs.db")).unwrap();
        let mut ticks=Vec::new();
        let started=std::time::Instant::now();
        let result=jobs.enqueue_usb_batch("synthetic",&entries,|n|{
            ticks.push(n);
            assert_eq!(other.query_row("SELECT COUNT(*) FROM jobs",[],|r|r.get::<_,i64>(0)).unwrap(),0,
                "prepared rows must not be visible before commit");
        }).unwrap();
        println!("5352 rows in {:?}",started.elapsed());
        assert_eq!(result,UsbQueueCommit{accepted:5352,pending:5352});
        assert_eq!(ticks.first(),Some(&250));assert_eq!(ticks.last(),Some(&5352));
        assert_eq!(other.query_row("SELECT COUNT(*) FROM jobs",[],|r|r.get::<_,i64>(0)).unwrap(),5352);
        assert_eq!(jobs.enqueue_usb_batch("synthetic",&entries,|_|{}).unwrap(),result);
        jobs.park_folder().unwrap();assert!(jobs.folder_has_paused().unwrap());
        assert!(matches!(jobs.claim_folder(),Err(JobError::Paused)));
        assert_eq!(jobs.enqueue_usb_batch("synthetic",&entries,|_|{}).unwrap(),result);
        jobs.resume_folder().unwrap();
        let first=jobs.claim_folder().unwrap().unwrap();
        let changed=[UsbQueueEntry{file:&names[0],rel:&rels[0],size:999}];
        assert_eq!(jobs.enqueue_usb_batch("synthetic",&changed,|_|{}).unwrap().pending,5352);
        let (state,size):(String,i64)=jobs.db.query_row("SELECT state,expected_size FROM jobs WHERE id=?1",params![first.id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!((state,size),("copying".into(),100));
        jobs.fail(first.id,false,"synthetic cable unplugged").unwrap();
        assert_eq!(jobs.state_of(first.id).unwrap(),"source_unavailable");
        assert_eq!(jobs.folder_pending().unwrap(),5351);
        drop(jobs);
        let reopened=JobManager::open(&dir.path().join(".ifoto/jobs.db")).unwrap();
        assert_eq!(reopened.folder_pending().unwrap(),5351);
        assert!(reopened.retry_folder(first.id).unwrap());
        assert_eq!(reopened.folder_pending().unwrap(),5352);
        assert_eq!(reopened.recent(10000).unwrap().len(),5352);
    }

    #[test]
    fn usb_batch_rollback_even_after_prepared_callbacks() {
        let (_dir,jobs)=manager();
        let names:Vec<_>=(0..501).map(|i|format!("/DCIM/100APPLE/IMG_{i:05}.JPG")).collect();
        let entries:Vec<_>=names.iter().map(|file|UsbQueueEntry{file,rel:"imported/synthetic.jpg",size:100}).collect();
        jobs.db.execute_batch("CREATE TRIGGER fail_test BEFORE INSERT ON jobs WHEN NEW.asset_uuid LIKE '%00500.JPG' BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;").unwrap();
        let mut ticks=vec![];
        assert!(jobs.enqueue_usb_batch("synthetic",&entries,|n|ticks.push(n)).is_err());
        assert_eq!(ticks,vec![250,500]);
        assert!(jobs.recent(10000).unwrap().is_empty(),"all prepared rows rolled back");
        assert_eq!(jobs.folder_pending().unwrap(),0);
    }
    #[test]
    fn the_same_bytes_are_one_job() {
        let (_dir, jobs) = manager();
        let a = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "2026/12/a.heic", Some(5), None)
            .unwrap();
        let b = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "2026/12/a.heic", None, None)
            .unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn a_done_job_is_never_handed_out_again() {
        let (_dir, jobs) = manager();
        let id = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "a.heic", None, None)
            .unwrap();
        let job = jobs.claim().unwrap().unwrap();
        assert_eq!(job.id, id);
        jobs.done(id, "apple_usb", 5, "hash").unwrap();
        assert!(jobs.claim().unwrap().is_none());
        assert_eq!(jobs.unfinished().unwrap().len(), 0);
    }

    #[test]
    fn a_failed_retryable_job_comes_back_but_keeps_its_history() {
        let (_dir, jobs) = manager();
        let id = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "a.heic", None, None)
            .unwrap();
        let job = jobs.claim().unwrap().unwrap();
        assert_eq!(job.id, id);
        jobs.fail(id, true, "cable unplugged").unwrap();
        assert_eq!(jobs.state_of(id).unwrap(), "error");
        // It is claimable again, with the attempt recorded.
        let again = jobs.claim().unwrap().unwrap();
        assert_eq!(again.id, id);
        let attempts: i64 = jobs
            .db
            .query_row("SELECT attempts FROM jobs WHERE id = ?1", params![id], |row| row.get(0))
            .unwrap();
        assert_eq!(attempts, 2);
    }

    #[test]
    fn a_missing_source_waits_and_does_not_block_the_rest() {
        let (_dir, jobs) = manager();
        let gone = jobs
            .enqueue("apple_wifi", "UDID-1", "UUID-A", "original", "a.heic", None, None)
            .unwrap();
        jobs.fail(gone, false, "device is not on the network").unwrap();
        let other = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-B", "original", "b.heic", None, None)
            .unwrap();
        // The unavailable one is skipped, the next one is claimed.
        let job = jobs.claim().unwrap().unwrap();
        assert_eq!(job.id, other);
        assert_eq!(jobs.state_of(gone).unwrap(), "source_unavailable");
    }

    #[test]
    fn pause_stops_new_claims_and_parks_new_arrivals() {
        let (_dir, jobs) = manager();
        jobs
            .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "a.heic", None, None)
            .unwrap();
        jobs.pause();
        assert!(matches!(jobs.claim(), Err(JobError::Paused)));
        let id = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-B", "original", "b.heic", None, None)
            .unwrap();
        assert_eq!(jobs.state_of(id).unwrap(), "paused");
        jobs.resume();
        assert!(jobs.claim().unwrap().is_some());
    }

    #[test]
    fn a_claim_returns_what_a_worker_needs() {
        let (_dir, jobs) = manager();
        let id = jobs
            .enqueue("apple_usb", "UDID-9", "UUID-C", "live_video", "2026/12/c.mov", Some(1024), Some("dead"))
            .unwrap();
        let job = jobs.claim().unwrap().unwrap();
        assert_eq!(job.id, id);
        assert_eq!(job.source, "apple_usb");
        assert_eq!(job.source_device_id, "UDID-9");
        assert_eq!(job.asset_uuid, "UUID-C");
        assert_eq!(job.resource_kind, "live_video");
        assert_eq!(job.rel_path, "2026/12/c.mov");
        assert_eq!(job.expected_size, Some(1024));
        assert_eq!(job.expected_sha256.as_deref(), Some("dead"));
    }

    #[test]
    fn resume_releases_jobs_parked_by_pause() {
        let (_dir, jobs) = manager();
        jobs.pause();
        let parked = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "a.heic", None, None)
            .unwrap();
        assert_eq!(jobs.state_of(parked).unwrap(), "paused");
        jobs.resume();
        assert_eq!(jobs.state_of(parked).unwrap(), "queued");
        let job = jobs.claim().unwrap().unwrap();
        assert_eq!(job.id, parked);
    }

    #[test]
    fn recover_stuck_requeues_jobs_left_mid_flight_by_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".ifoto/jobs.db");
        let id = {
            let jobs = JobManager::open(&path).unwrap();
            let id = jobs
                .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "a.heic", Some(10), None)
                .unwrap();
            let _lease = jobs.claim().unwrap().unwrap(); // crash mid-copy
            id
        }; // the manager and its connection are gone, like a killed process
        let reopened = JobManager::open(&path).unwrap();
        assert_eq!(reopened.state_of(id).unwrap(), "copying");
        assert_eq!(reopened.recover_stuck().unwrap(), 1);
        assert_eq!(reopened.state_of(id).unwrap(), "queued");
        let job = reopened.claim().unwrap().unwrap();
        assert_eq!(job.id, id);
        // The lease attempt history is preserved.
        assert!(job.expected_size == Some(10));
    }

    #[test]
    fn recent_is_the_import_journal_newest_first() {
        let (_dir, jobs) = manager();
        let a = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "a.heic", None, None)
            .unwrap();
        let b = jobs
            .enqueue("apple_usb", "UDID-1", "UUID-B", "original", "b.heic", None, None)
            .unwrap();
        let lease = jobs.claim().unwrap().unwrap();
        jobs.done(lease.id, "apple_usb", 42, "cafe").unwrap();
        let lease = jobs.claim().unwrap().unwrap();
        jobs.fail(lease.id, true, "cable unplugged").unwrap();

        let journal = jobs.recent(10).unwrap();
        assert_eq!(journal.len(), 2);
        assert_eq!(journal[0].id, b, "newest first");
        assert_eq!(journal[0].state, "error");
        assert_eq!(journal[0].last_error.as_deref(), Some("cable unplugged"));
        assert_eq!(journal[1].id, a);
        assert_eq!(journal[1].state, "done");
        assert_eq!(journal[1].bytes_done, 42);
        assert_eq!(journal[1].verified_sha256.as_deref(), Some("cafe"));
        assert_eq!(journal[1].transport.as_deref(), Some("apple_usb"));
        // Limit applies.
        assert_eq!(jobs.recent(1).unwrap().len(), 1);
    }
}


#[cfg(test)] mod apple_auto_tests {
    use super::*;
    #[test] fn shared_identity_observation_and_safe_wifi_recovery(){
        let t=tempfile::tempdir().unwrap();let p=t.path().join("queue.db");let j=JobManager::open(&p).unwrap();let sha="a".repeat(64);let f="/DCIM/100APPLE/IMG_1.JPG";let rel="imported/a.jpg";
        let usb=j.enqueue_usb("aa",f,rel,5).unwrap();assert_eq!(j.claim_folder().unwrap().unwrap().id,usb);j.done_apple(usb,"apple_usb",5,&sha,123,Some("uuid1")).unwrap();
        assert_eq!(j.apple_observed_hash("aa",f,rel,5,123,Some("uuid1")).unwrap(),Some(sha.clone()));
        assert!(j.apple_observed_hash("bb",f,rel,5,123,Some("uuid1")).unwrap().is_none());assert!(j.apple_observed_hash("aa",f,rel,5,124,Some("uuid1")).unwrap().is_none());assert!(j.apple_observed_hash("aa",f,rel,5,123,Some("uuid2")).unwrap().is_none());
        let w=j.claim_auto_apple("aa",f,rel,5).unwrap().unwrap();assert_eq!(w.id,usb);assert_eq!(w.transport.as_deref(),Some("apple_wifi"));drop(j);
        let j=JobManager::open(&p).unwrap();assert_eq!(j.recover_stuck().unwrap(),1);assert_eq!(j.state_of(usb).unwrap(),"source_unavailable");assert!(j.claim_folder().unwrap().is_none());let w=j.claim_auto_apple("aa",f,rel,5).unwrap().unwrap();j.done_apple(w.id,"apple_wifi",5,&sha,124,Some("uuid1")).unwrap();assert_eq!(j.apple_observed_hash("aa",f,rel,5,124,Some("uuid1")).unwrap(),Some(sha));
    }
    #[test]
    fn optional_wifi_stage_eligibility_never_claims_or_reads_old_wifi_attempts(){
        let t=tempfile::tempdir().unwrap();let j=JobManager::open(&t.path().join("queue.db")).unwrap();
        let file="/DCIM/100APPLE/SYNTH.JPG";let rel="imported/synth.jpg";
        assert!(j.independent_wifi_stage_eligible("aa",file,rel).unwrap());
        let manual=j.enqueue_usb("aa",file,rel,5).unwrap();
        assert!(!j.independent_wifi_stage_eligible("aa",file,rel).unwrap());
        assert!(j.independent_wifi_stage_eligible("bb",file,rel).unwrap());
        j.park_folder().unwrap();assert!(!j.independent_wifi_stage_eligible("aa",file,rel).unwrap());
        j.request_cancel().unwrap();assert!(!j.independent_wifi_stage_eligible("aa",file,rel).unwrap());
        j.settle_cancel().unwrap();assert!(j.independent_wifi_stage_eligible("aa",file,rel).unwrap());
        assert!(!j.independent_wifi_stage_eligible("aa",file,"imported/other.jpg").unwrap());
        assert_eq!(j.state_of(manual).unwrap(),"cancelled");assert!(j.claim_folder().unwrap().is_none());
        let job=j.claim_independent_wifi("aa",file,rel,5).unwrap().unwrap();
        j.fail(job.id,false,"synthetic interrupted WiFi").unwrap();
        assert!(!j.independent_wifi_stage_eligible("aa",file,rel).unwrap());
        let other="/DCIM/100APPLE/OLD.JPG";let old=j.claim_independent_wifi("aa",other,"old.jpg",5).unwrap().unwrap();
        j.done_apple(old.id,"apple_wifi",5,&"a".repeat(64),123,None).unwrap();
        assert!(!j.independent_wifi_stage_eligible("aa",other,"old.jpg").unwrap());
    }
    #[test]
    fn independent_wifi_claims_never_verified_cancelled_not_manual_pending_or_old(){
        let t=tempfile::tempdir().unwrap();let p=t.path().join("queue.db");
        let j=JobManager::open(&p).unwrap();
        let a="/DCIM/100APPLE/A.JPG";let b="/DCIM/100APPLE/B.JPG";
        let id=j.enqueue_usb("aa",a,"a.jpg",5).unwrap();
        let old=j.enqueue_usb("aa",b,"b.jpg",5).unwrap();
        j.done(old,"apple_usb",5,&"a".repeat(64)).unwrap();
        j.enqueue_usb("aa",b,"b.jpg",5).unwrap();
        j.request_cancel().unwrap();
        assert!(j.claim_independent_wifi("aa",a,"a.jpg",5).is_err());
        j.settle_cancel().unwrap();
        assert!(j.claim_folder().unwrap().is_none());
        assert!(j.claim_independent_wifi("aa",b,"b.jpg",5).unwrap().is_none());
        // Fresh authenticated candidate may have changed size before any verified bytes.
        j.park_folder().unwrap();
        let changed=j.claim_independent_wifi("aa",a,"a.jpg",6).unwrap().unwrap();assert_eq!(changed.id,id);assert_eq!(changed.expected_size,Some(6));
        j.fail(id,false,"synthetic disconnect").unwrap();
        assert_eq!(j.state_of(id).unwrap(),"cancelled");
        drop(j);let j=JobManager::open(&p).unwrap();
        assert_eq!(j.claim_independent_wifi("aa",a,"a.jpg",5).unwrap().unwrap().id,id);
        j.refuse_wifi_restore(id).unwrap();assert_eq!(j.state_of(id).unwrap(),"cancelled");
        assert!(j.claim_independent_wifi("aa",a,"a.jpg",5).unwrap().is_none());
    }
    #[test]
    fn retired_icloud_rows_are_never_recreated_or_claimed(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("queue.db");let j=JobManager::open(&path).unwrap();
        // Synthetic fixtures model the old database directly, not a new enqueue API.
        let mut ids=Vec::new();
        for (idx,state,transport) in [(1,"queued",Some("icloud_local")),(2,"paused",None),(3,"copying",Some("icloud_local")),(4,"error",None),(5,"done",Some("icloud_local")),(6,"queued",Some("icloud_local"))]{
            let scope=if idx==6{"opaque-old-cloud".to_string()}else{format!("icloud-local:{}","a".repeat(64))};
            let id:i64=j.db.query_row("INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,state,transport) VALUES('folder',?1,?2,'original',?3,9,?4,?5) RETURNING id",params![scope,format!("fixture-{idx}"),format!("imported/cloud-{idx}.jpg"),state,transport],|r|r.get(0)).unwrap();ids.push(id);
        }
        assert_eq!(j.folder_pending().unwrap(),0);assert!(j.claim_folder().unwrap().is_none());assert!(j.claim().unwrap().is_none());assert!(!j.folder_has_paused().unwrap());
        j.resume_folder().unwrap();j.resume();assert!(!j.retry_folder(ids[3]).unwrap());assert!(j.claim_folder().unwrap().is_none());
        j.recover_stuck().unwrap();for i in [0,1,2,3,5]{assert_eq!(j.state_of(ids[i]).unwrap(),"source_unavailable");assert!(!j.retry_folder(ids[i]).unwrap());}assert_eq!(j.state_of(ids[4]).unwrap(),"done");
        let legacy=j.retry_candidate(ids[0]).unwrap().unwrap();assert!(legacy.is_retired_icloud());
        let generic=j.enqueue_usb("aa","/DCIM/1/a.jpg","imported/a.jpg",4).unwrap();assert_eq!(j.claim_folder().unwrap().unwrap().id,generic);
    }
    #[test]
    fn manual_summary_and_journal_exclude_wifi_and_ack_is_scoped(){
        let t=tempfile::tempdir().unwrap();let j=JobManager::open(&t.path().join("queue.db")).unwrap();
        let id=j.enqueue_usb("aa","/DCIM/1/manual.jpg","imported/manual.jpg",4).unwrap();
        let wifi=j.claim_independent_wifi("aa","/DCIM/1/wifi.jpg","imported/wifi.jpg",4).unwrap().unwrap();
        assert_eq!(j.queue_summary().unwrap().copying,1);
        assert_eq!(j.manual_queue_summary().unwrap().copying,0);
        assert_eq!(j.folder_pending().unwrap(),1);
        assert_eq!(j.manual_journal_page("all",None,51).unwrap().iter().map(|x|x.id).collect::<Vec<_>>(),vec![id]);
        j.done_apple(wifi.id,"apple_wifi",4,&"a".repeat(64),1,None).unwrap();
        assert_eq!(j.acknowledge_manual_done().unwrap(),0);
        assert_eq!(j.queue_summary().unwrap().done,1);
        assert_eq!(j.manual_queue_summary().unwrap().done,0);
    }
    #[test]
    fn unified_sources_keep_pagination_counts_and_history_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.db");
        let mut jobs = JobManager::open(&path).unwrap();
        {
            let txn = jobs.db.transaction().unwrap();
            txn.execute_batch("
                WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<15000)
                INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,state,transport)
                SELECT CASE n%3 WHEN 0 THEN 'icloud_native' ELSE 'apple_usb' END,
                       'fixture-'||(n%4), 'asset-'||n, 'original', 'imported/'||n||'.jpg', 101,
                       CASE n%4 WHEN 0 THEN 'queued' WHEN 1 THEN 'copying' WHEN 2 THEN 'done' ELSE 'source_unavailable' END,
                       CASE n%3 WHEN 0 THEN 'icloud_native' WHEN 1 THEN NULL ELSE 'apple_wifi' END FROM ids;
                UPDATE jobs SET bytes_done=expected_size,verified_sha256=printf('%064d',id) WHERE state='done';
                INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,state)
                    VALUES ('folder','icloud-local:legacy','asset-legacy','original','legacy.jpg','source_unavailable');
                INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,state)
                    VALUES ('folder','folder-fixture','asset-local','original','local.jpg','queued');
            ").unwrap();
            txn.commit().unwrap();
        }
        assert_eq!(jobs.queue_summary().unwrap().total, 15002);
        assert_eq!(jobs.source_summary(QueueSource::Usb).unwrap().total, 5000);
        assert_eq!(jobs.source_summary(QueueSource::Wifi).unwrap().total, 5000);
        assert_eq!(jobs.source_summary(QueueSource::ICloud).unwrap().total, 5001);
        assert_eq!(jobs.source_summary(QueueSource::ICloud).unwrap().source_unavailable, 1251);
        let first = jobs.source_journal_page(QueueSource::Wifi,"all",None,50).unwrap();
        let second = jobs.source_journal_page(QueueSource::Wifi,"all",Some(first.last().unwrap().id),50).unwrap();
        assert_eq!((first.len(),second.len()), (50,50));
        assert!(first.iter().chain(&second).all(|job|job.transport.as_deref()==Some("apple_wifi")));
        assert!(second[0].id < first.last().unwrap().id);
        assert_eq!(jobs.acknowledge_manual_done().unwrap(),1250);
        drop(jobs);
        let jobs = JobManager::open(&path).unwrap();
        for (source, archived, live) in [(QueueSource::Usb,1250,3750),(QueueSource::Wifi,0,5000),(QueueSource::ICloud,0,5001)] {
            let summary = jobs.source_summary(source).unwrap();
            assert_eq!((summary.archived_done,summary.total),(archived,live));
        }
        assert!(jobs.source_journal_page(QueueSource::ICloud,"history",None,51).unwrap().is_empty());
        assert_eq!(jobs.source_journal_page(QueueSource::Usb,"history",None,51).unwrap().len(),51);
    }

    #[test]
    fn manual_queue_never_shows_or_mutates_cloud_reservation(){
        let t=tempfile::tempdir().unwrap();let j=JobManager::open(&t.path().join("queue.db")).unwrap();
        let manual=j.enqueue_usb("aa","/DCIM/1/manual.jpg","imported/manual.jpg",4).unwrap();
        let mut cloud=Vec::new();
        for (i,source,device,transport,state) in [
            (1,"icloud_native","fixture-cloud",Some("icloud_native"),"source_unavailable"),
            (2,"icloud_native","fixture-cloud",Some("icloud_native"),"done"),
            (3,"folder","icloud-local:fixture",None,"source_unavailable"),
            (4,"folder","fixture-old",Some("icloud_local"),"done")]{
            let id:i64=j.db.query_row("INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,state,transport,verified_sha256) VALUES(?1,?2,?3,'original',?4,4,?5,?6,?7) RETURNING id",
                params![source,device,format!("fixture-cloud-{i}"),format!("imported/cloud-{i}.jpg"),state,transport,if state=="done"{Some("a".repeat(64))}else{None}],|r|r.get(0)).unwrap();
            cloud.push((id,state));
        }
        assert_eq!(j.queue_summary().unwrap().source_unavailable,2);
        assert_eq!(j.manual_queue_summary().unwrap().source_unavailable,0);
        assert_eq!(j.manual_queue_summary().unwrap().total,1);
        assert_eq!(j.manual_journal_page("all",None,51).unwrap().iter().map(|x|x.id).collect::<Vec<_>>(),vec![manual]);
        assert_eq!(j.journal_page("problems",None,51).unwrap().len(),2);
        assert_eq!(j.acknowledge_manual_done().unwrap(),0);
        j.request_cancel().unwrap();let reset=j.settle_cancel().unwrap();assert_eq!(reset.cancelled,1);assert_eq!(reset.archived_errors,0);
        assert_eq!(j.state_of(manual).unwrap(),"cancelled");
        for (id,state) in cloud{assert_eq!(j.state_of(id).unwrap(),state);}
        assert_eq!(j.queue_summary().unwrap().done,2);
        assert_eq!(j.manual_queue_summary().unwrap().done,0);
    }
    #[test]
    fn manual_reset_preserves_wifi_transport_and_manual_pause_does_not_claim_it(){
        let t=tempfile::tempdir().unwrap();let j=JobManager::open(&t.path().join("queue.db")).unwrap();
        let wifi=j.claim_independent_wifi("aa","/DCIM/100APPLE/A.JPG","a.jpg",5).unwrap().unwrap();
        j.fail(wifi.id,false,"synthetic disconnect").unwrap();
        let manual=j.enqueue_usb("aa","/DCIM/100APPLE/B.JPG","b.jpg",5).unwrap();
        j.park_folder().unwrap();
        assert!(j.claim_independent_wifi("aa","/DCIM/100APPLE/B.JPG","b.jpg",5).unwrap().is_none());
        j.request_cancel().unwrap();j.settle_cancel().unwrap();
        assert_eq!(j.state_of(manual).unwrap(),"cancelled");
        assert_eq!(j.state_of(wifi.id).unwrap(),"source_unavailable");
        assert!(j.claim_folder().unwrap().is_none());
        let w=j.claim_independent_wifi("aa","/DCIM/100APPLE/A.JPG","a.jpg",5).unwrap().unwrap();
        assert_eq!(w.id,wifi.id);j.done_apple(w.id,"apple_wifi",5,&"a".repeat(64),123,None).unwrap();
        assert_eq!(j.state_of(w.id).unwrap(),"done");
    }
    #[test]
    fn manual_usb_resume_never_requeues_unavailable_wifi_job(){
        let d=tempfile::tempdir().unwrap();let j=JobManager::open(&d.path().join("queue.db")).unwrap();
        let wifi=j.claim_independent_wifi("aa","/DCIM/100APPLE/WIFI.JPG","wifi.jpg",5).unwrap().unwrap();
        j.fail(wifi.id,false,"synthetic Wi-Fi disconnect").unwrap();
        let usb=j.enqueue_usb("aa","/DCIM/100APPLE/USB.JPG","usb.jpg",5).unwrap();
        j.park_folder().unwrap();
        let candidates=j.usb_resume_candidates().unwrap();assert_eq!(candidates.len(),1);assert_eq!(candidates[0].id,usb);
        let mut bad=std::collections::HashSet::new();bad.insert(wifi.id);
        assert!(j.resume_checked(&bad).is_err());assert_eq!(j.state_of(wifi.id).unwrap(),"source_unavailable");
        let mut verified=std::collections::HashSet::new();verified.insert(usb);
        let result=j.resume_checked(&verified).unwrap();assert_eq!((result.matched,result.unavailable),(1,0));
        assert_eq!(j.state_of(wifi.id).unwrap(),"source_unavailable");assert_eq!(j.claim_folder().unwrap().unwrap().id,usb);
    }
    #[test]
    fn refused_verified_original_is_not_done_and_only_exact_observation_is_reused(){
        let t=tempfile::tempdir().unwrap();let j=JobManager::open(&t.path().join("q.db")).unwrap();
        let f="/DCIM/100APPLE/a.jpg";let rel="imported/a.jpg";let sha="a".repeat(64);
        let row=j.claim_independent_wifi("aa",f,rel,5).unwrap().unwrap();
        j.refuse_wifi_restore_observed(row.id,5,&sha,123,Some("uuid")).unwrap();
        assert_eq!(j.state_of(row.id).unwrap(),"cancelled");assert_eq!(j.queue_summary().unwrap().done,0);
        assert_eq!(j.apple_refused_hash("aa",f,rel,5,123,Some("uuid")).unwrap(),Some(sha));
        assert!(j.apple_refused_hash("aa",f,rel,5,124,Some("uuid")).unwrap().is_none());
        assert!(j.apple_refused_hash("bb",f,rel,5,123,Some("uuid")).unwrap().is_none());
        assert!(j.apple_refused_hash("aa",f,rel,5,123,Some("other")).unwrap().is_none());
        assert!(j.claim_independent_wifi("aa",f,rel,5).unwrap().is_none());
        assert!(j.apple_verified_primary_history("aa").unwrap().unwrap().is_empty());
    }
    #[test] fn wifi_never_claims_manual_queue_or_cancelled_job(){let t=tempfile::tempdir().unwrap();let j=JobManager::open(&t.path().join("queue.db")).unwrap();let f="/DCIM/1/x.jpg";let rel="imported/x.jpg";let id=j.enqueue_usb("aa",f,rel,4).unwrap();assert!(j.claim_auto_apple("aa",f,rel,4).unwrap().is_none());j.request_cancel().unwrap();j.settle_cancel().unwrap();assert_eq!(j.state_of(id).unwrap(),"cancelled");assert!(j.claim_auto_apple("aa",f,rel,4).unwrap().is_none());}
}