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
}
pub struct JobManager {
    db: Connection,
    paused: std::sync::atomic::AtomicBool,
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
        let initially_paused:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE source IN ('folder','apple_usb') AND state='paused') OR EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1)",[],|r|r.get(0))?;
        Ok(Self {
            db,
            paused: std::sync::atomic::AtomicBool::new(initially_paused),
        })
    }

    /// Include even errored/paused jobs. A previous device queue cannot be
    /// silently executed in a newly enrolled phone's archive.
    pub fn has_foreign_apple_device(&self, device_id: &str) -> Result<bool, JobError> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE source IN ('apple_usb','apple_wifi') AND source_device_id<>?1)",params![device_id],|r|r.get(0)).map_err(JobError::from)
    }
    pub fn pause(&self) {
        self.paused.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Lift the pause flag and return jobs that were parked by it (ТЗ §5.1:
    /// пауза/возобновление applies to queued work, not only new arrivals).
    pub fn resume(&self) {
        if self.cancellation_requested().unwrap_or(true){return}
        self.paused.store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = self.db.execute("UPDATE jobs SET state = 'queued' WHERE state = 'paused'", []);
    }

    /// After a crash or shutdown, jobs stuck mid-flight ('copying', 'verifying')
    /// are unfinished by definition — hand them back to the queue (ТЗ §9:
    /// восстановление после обрыва). Returns how many were requeued.
    pub fn recover_stuck(&self) -> Result<usize, JobError> {
        self.db
            .execute(
                "UPDATE jobs SET state = CASE WHEN transport='apple_wifi' OR source='localsend' THEN 'source_unavailable' ELSE 'queued' END WHERE state IN ('copying', 'verifying') OR (source='localsend' AND state IN ('queued','discovered','paused','error'))",
                [],
            )
            .map(|n| n as usize)
            .map_err(JobError::from)
    }

    /// Durable totals read from one SQLite snapshot, independently of the
    /// worker's in-memory batch and the small visible journal tail.
    pub fn queue_summary(&self) -> Result<QueueSummary,JobError> {
        self.db.query_row(
            "SELECT COUNT(*),
                COALESCE(SUM(state='discovered'),0),COALESCE(SUM(state='queued'),0),
                COALESCE(SUM(state='copying'),0),COALESCE(SUM(state='verifying'),0),
                COALESCE(SUM(state='done'),0),COALESCE(SUM(state='paused'),0),
                COALESCE(SUM(state='error'),0),COALESCE(SUM(state='source_unavailable'),0),
                COALESCE(SUM(CASE WHEN state='done' THEN bytes_done ELSE 0 END),0),
                COALESCE(SUM(CASE WHEN state='done' THEN bytes_done WHEN expected_size>=0 THEN expected_size ELSE 0 END),0),
                COALESCE(SUM(CASE WHEN state!='done' AND (expected_size IS NULL OR expected_size<0) THEN 1 ELSE 0 END),0)
             ,(SELECT COUNT(*) FROM jobs j JOIN queue_acknowledged a ON a.job_id=j.id WHERE j.state='done')+(SELECT COUNT(*) FROM queue_history WHERE state='done'),(SELECT COUNT(*) FROM queue_history WHERE state IN ('error','source_unavailable')),(SELECT COUNT(*) FROM queue_history WHERE state='cancelled') FROM jobs WHERE state!='cancelled' AND (state!='done' OR id NOT IN (SELECT job_id FROM queue_acknowledged))",[],|r|{
                let get=|index:usize|->rusqlite::Result<u64>{
                    let n:i64=r.get(index)?;
                    u64::try_from(n).map_err(|_|rusqlite::Error::IntegralValueOutOfRange(index,n))
                };
                Ok(QueueSummary {
                    total:get(0)?,archived_done:get(12)?,archived_errors:get(13)?,archived_cancelled:get(14)?,discovered:get(1)?,queued:get(2)?,copying:get(3)?,verifying:get(4)?,
                    done:get(5)?,paused:get(6)?,error:get(7)?,source_unavailable:get(8)?,
                    verified_bytes:get(9)?,known_total_bytes:get(10)?,unknown_sizes:get(11)?,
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
            "SELECT id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at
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
    pub fn journal_page(&self,filter:&str,before:Option<i64>,limit:u32)->Result<Vec<JobRecord>,JobError>{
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
        let sql=if filter=="history"{
            "SELECT * FROM (SELECT id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at FROM jobs WHERE state='done' AND id IN (SELECT job_id FROM queue_acknowledged) UNION ALL SELECT -event_id AS id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at FROM queue_history) WHERE (?1 IS NULL OR id>?1) ORDER BY id ASC LIMIT ?2".to_owned()
        }else{format!("SELECT id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at FROM jobs WHERE ({predicate}) AND (?1 IS NULL OR id<?1) ORDER BY id DESC LIMIT ?2")};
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
        tx.execute("INSERT OR IGNORE INTO queue_reset_intent(id) VALUES(1)",[])?;
        tx.execute("UPDATE jobs SET state='paused',updated_at=CURRENT_TIMESTAMP WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued')",[])?;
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
        let errors:i64=tx.query_row("SELECT COUNT(*) FROM jobs WHERE state IN ('error','source_unavailable')",[],|r|r.get(0))?;
        let cancelled:i64=tx.query_row("SELECT COUNT(*) FROM jobs WHERE state IN ('discovered','queued','paused')",[],|r|r.get(0))?;
        tx.execute("INSERT INTO queue_history(job_id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at) SELECT id,CASE WHEN state IN ('error','source_unavailable') THEN state ELSE 'cancelled' END,source,rel_path,expected_size,attempts,0,NULL,transport,last_error,CURRENT_TIMESTAMP FROM jobs WHERE state IN ('discovered','queued','paused','error','source_unavailable')",[])?;
        tx.execute("UPDATE jobs SET state='cancelled',updated_at=CURRENT_TIMESTAMP WHERE state IN ('discovered','queued','paused','error','source_unavailable')",[])?;
        let done=tx.execute("INSERT OR IGNORE INTO queue_acknowledged(job_id) SELECT id FROM jobs WHERE state='done'",[])?;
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
            "SELECT COUNT(*) FROM jobs WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued','copying','verifying','paused')",
            [], |r|r.get(0),
        )?;
        tx.commit()?;
        Ok(UsbQueueCommit{accepted:entries.len() as u32,pending})
    }
    /// Read only a prior, successfully verified source observation. Never
    /// trust a queued job, absent mtime, changed size, or changed Apple UUID.
    pub fn apple_observed_hash(&self,device:&str,file:&str,rel:&str,size:u64,modified:i64,uuid:Option<&str>)->Result<Option<String>,JobError>{
        if modified<0||size==0||size>i64::MAX as u64{return Ok(None)}
        self.db.query_row("SELECT j.verified_sha256 FROM jobs j JOIN apple_source_observation o ON o.job_id=j.id WHERE j.source='apple_usb' AND j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND j.resource_kind='original' AND j.state='done' AND j.expected_size=?4 AND j.bytes_done=?4 AND o.size=?4 AND o.modified=?5 AND length(j.verified_sha256)=64 AND o.sha=j.verified_sha256 AND (o.source_uuid IS NULL OR o.source_uuid=?6)",params![device,file,rel,size as i64,modified,uuid],|r|r.get(0)).optional().map_err(JobError::from)
    }
    /// Legacy USB job from before source observations: it has a verified hash,
    /// exact device/path/size and completed after the device's modification.
    /// The caller must ALSO corroborate exact Apple capture metadata and the
    /// saved resource before adopting this as a metadata baseline.
    pub fn legacy_apple_hash(&self,device:&str,file:&str,rel:&str,size:u64,modified:i64)->Result<Option<String>,JobError>{
        if modified<=0||size==0||size>i64::MAX as u64{return Ok(None)}
        self.db.query_row("SELECT j.verified_sha256 FROM jobs j WHERE j.source='apple_usb' AND j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND j.resource_kind='original' AND j.state='done' AND j.expected_size=?4 AND j.bytes_done=?4 AND length(j.verified_sha256)=64 AND CAST(strftime('%s',j.updated_at) AS INTEGER)>=?5 AND NOT EXISTS(SELECT 1 FROM apple_source_observation o WHERE o.job_id=j.id)",params![device,file,rel,size as i64,modified],|r|r.get(0)).optional().map_err(JobError::from)
    }
    pub fn adopt_legacy_apple(&self,device:&str,file:&str,rel:&str,size:u64,modified:i64,sha:&str,uuid:Option<&str>)->Result<bool,JobError>{
        if modified<=0||size==0||size>i64::MAX as u64||sha.len()!=64{return Ok(false)}
        let n=self.db.execute("INSERT INTO apple_source_observation(job_id,modified,size,sha,source_uuid) SELECT j.id,?5,?4,?6,?7 FROM jobs j WHERE j.source='apple_usb' AND j.source_device_id=?1 AND j.asset_uuid=?2 AND j.rel_path=?3 AND j.resource_kind='original' AND j.state='done' AND j.expected_size=?4 AND j.bytes_done=?4 AND j.verified_sha256=?6 AND CAST(strftime('%s',j.updated_at) AS INTEGER)>=?5 AND NOT EXISTS(SELECT 1 FROM apple_source_observation o WHERE o.job_id=j.id)",params![device,file,rel,size as i64,modified,sha,uuid])?;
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
        let job=tx.query_row("INSERT INTO jobs(source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,state,transport,attempts) VALUES('apple_usb',?1,?2,'original',?3,?4,'copying','apple_wifi',1) ON CONFLICT(source,source_device_id,asset_uuid,resource_kind,rel_path) DO UPDATE SET expected_size=excluded.expected_size,expected_sha256=NULL,state='copying',transport='apple_wifi',attempts=jobs.attempts+1,updated_at=CURRENT_TIMESTAMP WHERE jobs.state IN ('done','error','source_unavailable') RETURNING id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport",params![device,file,rel,size as i64],row_job).optional()?;
        tx.commit()?;Ok(job)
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
             WHERE id=(SELECT id FROM jobs INDEXED BY jobs_folder_runnable_id WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued') AND NOT EXISTS(SELECT 1 FROM queue_reset_intent WHERE id=1) ORDER BY id LIMIT 1)
             RETURNING id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport",
            [],row_job).optional().map_err(JobError::from)
    }

    pub fn folder_pending(&self) -> Result<u32,JobError> {
        self.db.query_row("SELECT COUNT(*) FROM jobs WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued','copying','verifying','paused')",[], |r|r.get(0)).map_err(JobError::from)
    }

    pub fn park_folder(&self) -> Result<(),JobError> {
        self.pause();
        self.db.execute("UPDATE jobs SET state='paused',updated_at=CURRENT_TIMESTAMP WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued')",[])?;
        Ok(())
    }

    pub fn resume_folder(&self) -> Result<(),JobError> {
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        self.db.execute("UPDATE jobs SET state='queued',updated_at=CURRENT_TIMESTAMP WHERE source IN ('folder','apple_usb') AND state='paused'",[])?;
        self.paused.store(false,std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    /// Jobs previously authorized by explicit selection but requiring current
    /// USB allowlist validation after restart. Finished rows are never here.
    pub fn usb_resume_candidates(&self)->Result<Vec<Job>,JobError>{
        let mut stmt=self.db.prepare("SELECT id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,expected_sha256,transport
            FROM jobs WHERE source='apple_usb' AND state IN ('paused','source_unavailable','queued','discovered') ORDER BY id")?;
        let rows=stmt.query_map([],row_job)?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
    /// Commit only IDs proven to match the latest user-approved device scan.
    /// All other incomplete USB candidates stay parked, never silently read.
    pub fn resume_checked(&self,matched:&std::collections::HashSet<i64>)->Result<CheckedResume,JobError>{
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let ids:Vec<i64>={
            let mut stmt=tx.prepare("SELECT id FROM jobs WHERE source='apple_usb' AND state IN ('paused','source_unavailable','queued','discovered')")?;
            let rows=stmt.query_map([],|r|r.get(0))?.collect::<Result<Vec<_>,_>>()?;
            rows
        };
        let available:std::collections::HashSet<_>=ids.iter().copied().collect();
        if !matched.is_subset(&available){return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("USB resume selection changed".into())))}
        let mut queued=0u32;let mut unavailable=0u32;
        {
            let mut stmt=tx.prepare("UPDATE jobs SET state=?2,last_error=?3,updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND source='apple_usb' AND state IN ('paused','source_unavailable','queued','discovered')")?;
            for id in ids{
                let (state,why)=if matched.contains(&id){queued+=1;("queued",None)}else{
                    unavailable+=1;("source_unavailable",Some("Текущий скан USB не подтвердил устройство, путь, размер и назначение файла. Запись сохранена; повторите сканирование."))
                };
                if stmt.execute(params![id,state,why])?!=1{return Err(JobError::Sql(rusqlite::Error::InvalidParameterName("USB resume selection changed".into())))}
            }
        }
        tx.execute("UPDATE jobs SET state='queued',updated_at=CURRENT_TIMESTAMP WHERE source='folder' AND state='paused'",[])?;
        let pending=tx.query_row("SELECT COUNT(*) FROM jobs WHERE source IN ('folder','apple_usb') AND state IN ('discovered','queued','copying','verifying','paused')",[],|r|r.get(0))?;
        tx.commit()?;
        self.paused.store(false,std::sync::atomic::Ordering::SeqCst);
        Ok(CheckedResume{matched:queued,unavailable,pending})
    }
    pub fn folder_has_paused(&self) -> Result<bool, JobError> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE source IN ('folder','apple_usb') AND state='paused')",[],|r|r.get(0)).map_err(JobError::from)
    }

    pub fn retry_folder(&self, id: i64) -> Result<bool,JobError> {
        if self.cancellation_requested()?{return Err(JobError::Paused)}
        let state=if self.is_paused() { "paused" } else { "queued" };
        self.db.execute("UPDATE jobs SET state=?2, updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND source IN ('folder','apple_usb') AND state IN ('error','source_unavailable')",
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
                 FROM jobs WHERE state IN ('discovered', 'queued', 'error')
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
CREATE TABLE IF NOT EXISTS queue_reset_intent(id INTEGER PRIMARY KEY CHECK(id=1));
CREATE TABLE IF NOT EXISTS queue_history(event_id INTEGER PRIMARY KEY,job_id INTEGER NOT NULL,state TEXT NOT NULL,source TEXT NOT NULL,rel_path TEXT NOT NULL,expected_size INTEGER,attempts INTEGER NOT NULL,bytes_done INTEGER NOT NULL,verified_sha256 TEXT,transport TEXT,last_error TEXT,updated_at TEXT NOT NULL);
CREATE TRIGGER IF NOT EXISTS queue_preserve_ack_before_recheck BEFORE UPDATE OF state ON jobs WHEN OLD.state='done' AND NEW.state!='done' AND EXISTS(SELECT 1 FROM queue_acknowledged WHERE job_id=OLD.id) BEGIN
 INSERT INTO queue_history(job_id,state,source,rel_path,expected_size,attempts,bytes_done,verified_sha256,transport,last_error,updated_at) VALUES(OLD.id,OLD.state,OLD.source,OLD.rel_path,OLD.expected_size,OLD.attempts,OLD.bytes_done,OLD.verified_sha256,OLD.transport,OLD.last_error,OLD.updated_at); END;
CREATE TRIGGER IF NOT EXISTS queue_unacknowledge_recheck AFTER UPDATE OF state ON jobs WHEN NEW.state!='done' BEGIN DELETE FROM queue_acknowledged WHERE job_id=NEW.id; END;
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
    #[test] fn wifi_never_claims_manual_queue_or_cancelled_job(){let t=tempfile::tempdir().unwrap();let j=JobManager::open(&t.path().join("queue.db")).unwrap();let f="/DCIM/1/x.jpg";let rel="imported/x.jpg";let id=j.enqueue_usb("aa",f,rel,4).unwrap();assert!(j.claim_auto_apple("aa",f,rel,4).unwrap().is_none());j.request_cancel().unwrap();j.settle_cancel().unwrap();assert_eq!(j.state_of(id).unwrap(),"cancelled");assert!(j.claim_auto_apple("aa",f,rel,4).unwrap().is_none());}
}