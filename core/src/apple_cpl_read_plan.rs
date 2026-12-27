//! Experimental, explicitly invoked plan for ONE small exact CPL original.
//! This module has no AFC implementation, no file/store/queue writes, no
//! discovery API and no app integration. All tests use synthetic snapshots
//! and synthetic transport. Metadata is only evidence, not file proof.
use super::apple_cpl_readiness_probe::{exact_local_read_evidence, ReadEvidence};
use super::apple_memory_probe::{integer, ordinary_columns};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
const MAX_ROWS: usize = 500_000;
const MAX_CHECKS: usize = 16;
const MAX_SAMPLE: u64 = 2 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
type Uuid = [u8; 16];
#[derive(Clone, Eq, PartialEq)]
pub struct BoundScope {
    device: [u8; 32],
    archive: [u8; 32],
    revision: [u8; 32],
}
impl BoundScope {
    /// The caller must derive these tokens from the already authorized device,
    /// canonical archive binding and coherent source revision, never a path hint.
    pub fn new(device: [u8; 32], archive: [u8; 32], revision: [u8; 32]) -> Option<Self> {
        if device == [0; 32] || archive == [0; 32] || revision == [0; 32] {
            None
        } else {
            Some(Self {
                device,
                archive,
                revision,
            })
        }
    }
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Disposition {
    Eligible,
    IntentionallyTrashed,
    AlreadySaved,
    QueueBusy,
    Unknown,
}
pub trait ScopeGate {
    /// Must check actual current device binding/archive/source revision.
    fn current_scope(&self) -> Option<BoundScope>;
    /// Must consult global and iPhone archive-specific intentional trash/queue
    /// evidence, not assume absence from filesystem means eligible.
    fn disposition(&self, uuid: &Uuid) -> Disposition;
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanError {
    ScopeChanged,
    Unsupported,
    Cancelled,
    Budget,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProofMode {
    MetadataCorroborated,
    TransportConsistencyOnly,
}
pub struct SmallReadPlan {
    mode: ProofMode,
    source_fingerprint_equal: bool,
    scope: BoundScope,
    uuid: Uuid,
    path: String,
    size: u64,
    resource_id: i64,
    file_id: i64,
}
pub struct PlanResult {
    pub counts: BTreeMap<&'static str, u64>,
    pub plan: Option<SmallReadPlan>,
}
fn uuid(s: &str) -> Option<Uuid> {
    if s.len() != 36 {
        return None;
    }
    let mut out = [0; 16];
    let mut n = 0usize;
    for (i, b) in s.bytes().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return None;
            }
            continue;
        }
        let v = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => return None,
        };
        out[n / 2] |= if n % 2 == 0 { v << 4 } else { v };
        n += 1;
    }
    if out == [0; 16] {
        None
    } else {
        Some(out)
    }
}
fn exact_path(directory: &str, file: &str, kind: i64) -> Option<String> {
    // No slashes, percent-encoding, alternate filename, dot directories,
    // escaped separators, Unicode normalization, case rewrite or recursion.
    let group = directory.strip_prefix("PhotoData/CPLAssets/group")?;
    if group.is_empty() || group.len() > 8 || !group.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if file.is_empty()
        || file.len() > 128
        || file.starts_with('.')
        || file.contains("..")
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return None;
    }
    let (stem, ext) = file.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    let ext = ext.to_ascii_lowercase();
    if !match kind {
        0 => matches!(
            ext.as_str(),
            "heic" | "heif" | "jpeg" | "jpg" | "png" | "dng" | "tif" | "tiff" | "gif"
        ),
        1 => matches!(ext.as_str(), "mov" | "mp4" | "m4v"),
        _ => false,
    } {
        return None;
    }
    Some(format!("{directory}/{file}"))
}
fn count(r: &mut BTreeMap<&'static str, u64>, k: &'static str) {
    *r.entry(k).or_default() += 1
}
fn scope_ok(expected: &BoundScope, gate: &impl ScopeGate) -> bool {
    gate.current_scope().as_ref() == Some(expected)
}
/// This is NOT a normal PhotoIndex entry point. Use only a coherent,
/// read-only, already authorized snapshot transaction and explicit feature.
pub fn plan_one(
    db: &Connection,
    table: &str,
    expected: &BoundScope,
    gate: &impl ScopeGate,
    cancelled: impl Fn() -> bool,
) -> Result<PlanResult, PlanError> {
    plan_one_mode(
        db,
        table,
        expected,
        gate,
        cancelled,
        ProofMode::MetadataCorroborated,
    )
}
/// A distinct explicit future diagnostic path. Lack of fingerprint equality
/// does not prove original authenticity; result can never authorize transfer.
pub fn plan_one_transport_consistency_only(
    db: &Connection,
    table: &str,
    expected: &BoundScope,
    gate: &impl ScopeGate,
    cancelled: impl Fn() -> bool,
) -> Result<PlanResult, PlanError> {
    plan_one_mode(
        db,
        table,
        expected,
        gate,
        cancelled,
        ProofMode::TransportConsistencyOnly,
    )
}
fn plan_one_mode(
    db: &Connection,
    table: &str,
    expected: &BoundScope,
    gate: &impl ScopeGate,
    cancelled: impl Fn() -> bool,
    mode: ProofMode,
) -> Result<PlanResult, PlanError> {
    if cancelled() {
        return Err(PlanError::Cancelled);
    }
    if !scope_ok(expected, gate) {
        return Err(PlanError::ScopeChanged);
    }
    if !matches!(table, "ZASSET" | "ZGENERICASSET")
        || db.is_autocommit()
        || db
            .query_row("PRAGMA query_only", [], |r| r.get::<_, i64>(0))
            .ok()
            != Some(1)
    {
        return Err(PlanError::Unsupported);
    }
    let cols = ordinary_columns(db, table).ok_or(PlanError::Unsupported)?;
    if !integer(&cols, "Z_PK")
        || !cols.get("ZUUID").is_some_and(|(ty, _)| {
            matches!(
                ty.to_ascii_uppercase().as_str(),
                "TEXT" | "VARCHAR" | "VARCHAR(36)" | "CHAR(36)"
            )
        })
    {
        return Err(PlanError::Unsupported);
    }
    let mut evidence = exact_local_read_evidence(db, table).ok_or(PlanError::Unsupported)?;
    let mut counts = BTreeMap::new();
    for k in [
        "metadata_local_candidates",
        "live_excluded",
        "unknown_subtype",
        "fingerprint_unproved",
        "fingerprint_unproved_admitted_transport_only",
        "above_sample_budget",
        "path_or_uuid_unproved",
        "duplicate_identity_or_path",
        "already_saved",
        "intentional_trash",
        "queue_busy",
        "gate_unknown",
        "checks_budget",
        "planned",
    ] {
        counts.insert(k, 0);
    }
    let mut ready: Vec<ReadEvidence> = Vec::new();
    for row in evidence.drain(..) {
        count(&mut counts, "metadata_local_candidates");
        match row.live {
            Some(true) => {
                count(&mut counts, "live_excluded");
                continue;
            }
            None => {
                count(&mut counts, "unknown_subtype");
                continue;
            }
            Some(false) => {}
        }
        if !row.equal_fingerprint {
            count(&mut counts, "fingerprint_unproved");
            if mode == ProofMode::MetadataCorroborated {
                continue;
            }
            count(&mut counts, "fingerprint_unproved_admitted_transport_only");
        }
        if row.size == 0 || row.size > MAX_SAMPLE {
            count(&mut counts, "above_sample_budget");
            continue;
        }
        ready.push(row);
    }
    ready.sort_by_key(|r| (r.size, r.row_id));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut rows_examined = 0;
    // Only the next candidate's exact recorded path/UUID is read. No source
    // filename or path discovery; duplicate checks stream booleans only.
    let fetch=format!("SELECT CASE WHEN typeof(ZUUID)='text' AND length(CAST(ZUUID AS BLOB))=36 THEN ZUUID ELSE NULL END,CASE WHEN typeof(ZDIRECTORY)='text' AND length(CAST(ZDIRECTORY AS BLOB)) BETWEEN 1 AND 64 THEN ZDIRECTORY ELSE NULL END,CASE WHEN typeof(ZFILENAME)='text' AND length(CAST(ZFILENAME AS BLOB)) BETWEEN 1 AND 128 THEN ZFILENAME ELSE NULL END FROM {table} WHERE Z_PK=?1");
    let unique=format!("SELECT Z_PK,CASE WHEN typeof(ZUUID)='text' AND length(CAST(ZUUID AS BLOB))=36 AND lower(ZUUID)=?1 THEN 1 ELSE 0 END,CASE WHEN typeof(ZDIRECTORY)='text' AND typeof(ZFILENAME)='text' AND lower(ZDIRECTORY)=?2 AND lower(ZFILENAME)=?3 THEN 1 ELSE 0 END FROM {table} LIMIT {}",MAX_ROWS+1);
    let mut fetch = db.prepare(&fetch).map_err(|_| PlanError::Unsupported)?;
    let mut unique = db.prepare(&unique).map_err(|_| PlanError::Unsupported)?;
    let mut plan = None;
    for (i, row) in ready.into_iter().enumerate() {
        if cancelled() {
            return Err(PlanError::Cancelled);
        }
        if !scope_ok(expected, gate) {
            return Err(PlanError::ScopeChanged);
        }
        if i >= MAX_CHECKS || Instant::now() >= deadline {
            count(&mut counts, "checks_budget");
            break;
        }
        let (u, d, f): (Option<String>, Option<String>, Option<String>) = fetch
            .query_row([row.row_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|_| PlanError::Unsupported)?;
        let (Some(u), Some(d), Some(f)) = (u, d, f) else {
            count(&mut counts, "path_or_uuid_unproved");
            continue;
        };
        let Some(id) = uuid(&u) else {
            count(&mut counts, "path_or_uuid_unproved");
            continue;
        };
        let Some(path) = exact_path(&d, &f, row.media_kind) else {
            count(&mut counts, "path_or_uuid_unproved");
            continue;
        };
        match gate.disposition(&id) {
            Disposition::Eligible => {}
            Disposition::IntentionallyTrashed => {
                count(&mut counts, "intentional_trash");
                continue;
            }
            Disposition::AlreadySaved => {
                count(&mut counts, "already_saved");
                continue;
            }
            Disposition::QueueBusy => {
                count(&mut counts, "queue_busy");
                continue;
            }
            Disposition::Unknown => {
                count(&mut counts, "gate_unknown");
                continue;
            }
        }
        let mut rs = unique
            .query([
                u.to_ascii_lowercase(),
                d.to_ascii_lowercase(),
                f.to_ascii_lowercase(),
            ])
            .map_err(|_| PlanError::Unsupported)?;
        let mut uuid_count = 0;
        let mut path_count = 0;
        let mut self_uuid = false;
        let mut self_path = false;
        while let Some(r) = rs.next().map_err(|_| PlanError::Unsupported)? {
            rows_examined += 1;
            if rows_examined > MAX_ROWS || Instant::now() >= deadline {
                return Err(PlanError::Budget);
            }
            if cancelled() {
                return Err(PlanError::Cancelled);
            }
            let key: i64 = r.get(0).map_err(|_| PlanError::Unsupported)?;
            if r.get::<_, i64>(1).map_err(|_| PlanError::Unsupported)? == 1 {
                uuid_count += 1;
                if key == row.row_id {
                    self_uuid = true
                }
            }
            if r.get::<_, i64>(2).map_err(|_| PlanError::Unsupported)? == 1 {
                path_count += 1;
                if key == row.row_id {
                    self_path = true
                }
            }
        }
        if uuid_count != 1 || path_count != 1 || !self_uuid || !self_path {
            count(&mut counts, "duplicate_identity_or_path");
            continue;
        }
        if !scope_ok(expected, gate) {
            return Err(PlanError::ScopeChanged);
        }
        if gate.disposition(&id) != Disposition::Eligible {
            count(&mut counts, "gate_unknown");
            continue;
        }
        plan = Some(SmallReadPlan {
            mode,
            source_fingerprint_equal: row.equal_fingerprint,
            scope: expected.clone(),
            uuid: id,
            path,
            size: row.size,
            resource_id: row.resource_id,
            file_id: row.file_id,
        });
        count(&mut counts, "planned");
        break;
    }
    Ok(PlanResult { counts, plan })
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum EntryKind {
    Regular,
    Directory,
    Link,
    Unknown,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Stat {
    pub kind: EntryKind,
    pub size: u64,
    pub mtime: Option<u64>,
    pub stable_id: Option<u64>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportError {
    Transient,
    Denied,
    NotFound,
    Unsupported,
}
/// Future implementers must enforce deadline/cancellation, non-follow metadata
/// and an exact no-follow read-only open (including parent containment); this crate supplies NO real transport.
pub trait ExactReadTransport {
    type Handle;
    fn stat_no_follow(&mut self, path: &str, deadline: Instant) -> Result<Stat, TransportError>;
    fn open_exact_no_follow_read_only(
        &mut self,
        path: &str,
        deadline: Instant,
    ) -> Result<Self::Handle, TransportError>;
    fn read(
        &mut self,
        handle: &mut Self::Handle,
        buf: &mut [u8],
        deadline: Instant,
    ) -> Result<usize, TransportError>;
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SampleError {
    ScopeChanged,
    GateDenied,
    Cancelled,
    Budget,
    Transport(TransportError),
    PathDenied,
    SizeMismatch,
    Changed,
    ReadMismatch,
}
pub struct SampleObservation {
    pub mode: ProofMode,
    pub source_fingerprint_equal: bool,
    pub bytes: u64,
    pub attempts: u8,
    sha256: [u8; 32],
}
impl SampleObservation {
    /// Only locally computed transport evidence. Not an Apple-original hash.
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }
}
fn checkpoint(
    plan: &SmallReadPlan,
    gate: &impl ScopeGate,
    cancelled: &impl Fn() -> bool,
    deadline: Instant,
) -> Result<(), SampleError> {
    if cancelled() {
        return Err(SampleError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(SampleError::Budget);
    }
    if !scope_ok(&plan.scope, gate) {
        return Err(SampleError::ScopeChanged);
    }
    if gate.disposition(&plan.uuid) != Disposition::Eligible {
        return Err(SampleError::GateDenied);
    }
    Ok(())
}
fn checked_stats(
    plan: &SmallReadPlan,
    io: &mut impl ExactReadTransport,
    gate: &impl ScopeGate,
    cancelled: &impl Fn() -> bool,
    deadline: Instant,
) -> Result<[Stat; 4], SampleError> {
    let group = plan.path.rsplit_once('/').ok_or(SampleError::PathDenied)?.0;
    let mut stats = Vec::with_capacity(4);
    for (i, p) in ["PhotoData", "PhotoData/CPLAssets", group, &plan.path]
        .into_iter()
        .enumerate()
    {
        checkpoint(plan, gate, cancelled, deadline)?;
        let s = io
            .stat_no_follow(p, deadline)
            .map_err(SampleError::Transport)?;
        if i < 3 {
            if s.kind != EntryKind::Directory {
                return Err(SampleError::PathDenied);
            }
        } else {
            if s.kind != EntryKind::Regular {
                return Err(SampleError::PathDenied);
            }
            if s.size != plan.size {
                return Err(SampleError::SizeMismatch);
            }
            if s.mtime.is_none() {
                return Err(SampleError::PathDenied);
            }
        }
        stats.push(s);
    }
    stats.try_into().map_err(|_| SampleError::PathDenied)
}
/// Executes one previously planned representative only. Caller must first
/// obtain explicit permission for a live read; synthetic tests are the only
/// callers in this candidate. No expected Apple SHA is inferred. No writes.
pub fn sample_one(
    plan: SmallReadPlan,
    io: &mut impl ExactReadTransport,
    gate: &impl ScopeGate,
    cancelled: impl Fn() -> bool,
) -> Result<SampleObservation, SampleError> {
    if plan.size == 0 || plan.size > MAX_SAMPLE || plan.resource_id <= 0 || plan.file_id <= 0 {
        return Err(SampleError::Budget);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut budget = MAX_SAMPLE * 2 + 2;
    let mut last = None;
    for attempt in 1..=2 {
        let result = (|| {
            let before = checked_stats(&plan, io, gate, &cancelled, deadline)?;
            checkpoint(&plan, gate, &cancelled, deadline)?;
            let mut handle = io
                .open_exact_no_follow_read_only(&plan.path, deadline)
                .map_err(SampleError::Transport)?;
            let mut hash = Sha256::new();
            let mut buf = [0u8; CHUNK];
            let mut read = 0u64;
            while read < plan.size {
                checkpoint(&plan, gate, &cancelled, deadline)?;
                let want = (plan.size - read).min(CHUNK as u64).min(budget) as usize;
                if want == 0 {
                    return Err(SampleError::Budget);
                }
                // Charge every requested byte BEFORE call, including a partial
                // failed read; retries cannot exceed total budget.
                budget -= want as u64;
                let n = io
                    .read(&mut handle, &mut buf[..want], deadline)
                    .map_err(SampleError::Transport)?;
                if n == 0 || n > want {
                    return Err(SampleError::ReadMismatch);
                }
                hash.update(&buf[..n]);
                read += n as u64;
            }
            checkpoint(&plan, gate, &cancelled, deadline)?;
            if budget == 0 {
                return Err(SampleError::Budget);
            }
            budget -= 1;
            if io
                .read(&mut handle, &mut buf[..1], deadline)
                .map_err(SampleError::Transport)?
                != 0
            {
                return Err(SampleError::ReadMismatch);
            }
            drop(handle);
            let after = checked_stats(&plan, io, gate, &cancelled, deadline)?;
            if before != after {
                return Err(SampleError::Changed);
            }
            checkpoint(&plan, gate, &cancelled, deadline)?;
            Ok(SampleObservation {
                mode: plan.mode,
                source_fingerprint_equal: plan.source_fingerprint_equal,
                bytes: read,
                attempts: attempt,
                sha256: hash.finalize().into(),
            })
        })();
        match result {
            Ok(v) => return Ok(v),
            Err(SampleError::Transport(TransportError::Transient)) if attempt == 1 => {
                last = Some(SampleError::Transport(TransportError::Transient));
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or(SampleError::Budget))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    fn scope() -> BoundScope {
        BoundScope::new([1; 32], [2; 32], [3; 32]).unwrap()
    }
    struct Gate {
        scope: BoundScope,
        blocked: Option<Uuid>,
        disposition: Disposition,
    }
    impl ScopeGate for Gate {
        fn current_scope(&self) -> Option<BoundScope> {
            Some(self.scope.clone())
        }
        fn disposition(&self, id: &Uuid) -> Disposition {
            if self.blocked.as_ref() == Some(id) {
                self.disposition
            } else {
                Disposition::Eligible
            }
        }
    }
    fn gate() -> Gate {
        Gate {
            scope: scope(),
            blocked: None,
            disposition: Disposition::Eligible,
        }
    }
    fn snapshot() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE Z_PRIMARYKEY(Z_ENT INTEGER PRIMARY KEY,Z_NAME TEXT);INSERT INTO Z_PRIMARYKEY VALUES(3,'Asset'),(4,'AdditionalAssetAttributes'),(5,'InternalResource');
        CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZDIRECTORY TEXT,ZFILENAME TEXT,ZUUID TEXT,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZADDITIONALATTRIBUTES INTEGER,ZKINDSUBTYPE INTEGER,ZKIND INTEGER);
        INSERT INTO ZASSET VALUES(1,3,'PhotoData/CPLAssets/group7','A.jpg','11111111-1111-1111-1111-111111111111',0,0,0,11,0,0),(2,3,'PhotoData/CPLAssets/group7','B.jpg','22222222-2222-2222-2222-222222222222',0,0,0,12,2,0),(3,3,'PhotoData/CPLAssets/group7','C.jpg','33333333-3333-3333-3333-333333333333',0,0,0,13,0,0),(4,3,'PhotoData/CPLAssets/group7','D.jpg','44444444-4444-4444-4444-444444444444',0,0,0,14,0,0),(5,3,'PhotoData/CPLAssets/group7','E.jpg','55555555-5555-5555-5555-555555555555',0,0,0,15,0,0),(6,3,'PhotoData/CPLAssets/group7','e.jpg','66666666-6666-6666-6666-666666666666',1,0,0,16,0,0),(7,3,'PhotoData/CPLAssets/group7','F.jpg','33333333-3333-3333-3333-333333333333',1,0,0,17,0,0);
        CREATE TABLE ZADDITIONALASSETATTRIBUTES(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZASSET INTEGER,ZORIGINALFILESIZE INTEGER,ZMASTERFINGERPRINT TEXT);
        INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES(11,4,1,5,'A'),(12,4,2,1,'B'),(13,4,3,2,'C'),(14,4,4,3,'D'),(15,4,5,4,'E');
        CREATE TABLE ZINTERNALRESOURCE(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZASSET INTEGER,ZRECIPEID INTEGER,ZVERSION INTEGER,ZDATASTORECLASSID INTEGER,ZDATASTORESUBTYPE INTEGER,ZRESOURCETYPE INTEGER,ZLOCALAVAILABILITY INTEGER,ZREMOTEAVAILABILITY INTEGER,ZFILEID INTEGER,ZDATALENGTH INTEGER,ZFINGERPRINT TEXT);
        INSERT INTO ZINTERNALRESOURCE VALUES(21,5,1,0,0,0,1,0,1,1,1001,5,'A'),(22,5,2,0,0,0,1,0,1,1,1002,1,'B'),(23,5,3,0,0,0,1,0,1,1,1003,2,'C'),(24,5,4,0,0,0,1,0,1,1,1004,3,'D'),(25,5,5,0,0,0,1,0,1,1,1005,4,'E');
        PRAGMA query_only=ON; BEGIN;").unwrap();
        db
    }
    #[test]
    fn plan_exact_single_scope_respects_live_hidden_collisions_and_trash() {
        let db = snapshot();
        let g = Gate {
            scope: scope(),
            blocked: uuid("44444444-4444-4444-4444-444444444444"),
            disposition: Disposition::IntentionallyTrashed,
        };
        let r = plan_one(&db, "ZASSET", &scope(), &g, || false)
            .ok()
            .unwrap();
        assert_eq!(r.counts["metadata_local_candidates"], 5);
        assert_eq!(r.counts["live_excluded"], 1);
        assert_eq!(r.counts["duplicate_identity_or_path"], 2);
        assert_eq!(r.counts["intentional_trash"], 1);
        assert_eq!(r.counts["planned"], 1);
        let p = r.plan.unwrap();
        assert_eq!(p.path, "PhotoData/CPLAssets/group7/A.jpg");
        assert_eq!(p.size, 5);
        assert_eq!(p.resource_id, 21);
        assert_eq!(p.file_id, 1001);
        let mismatch = BoundScope::new([1; 32], [4; 32], [3; 32]).unwrap();
        assert!(matches!(
            plan_one(&db, "ZASSET", &mismatch, &g, || false),
            Err(PlanError::ScopeChanged)
        ));
        assert!(matches!(
            plan_one(&db, "ZASSET", &scope(), &g, || true),
            Err(PlanError::Cancelled)
        ));
        assert!(exact_path("PhotoData/CPLAssets/group7/..", "A.jpg", 0).is_none());
        assert!(exact_path("PhotoData/CPLAssets/group7", "../A.jpg", 0).is_none());
        assert!(exact_path("PhotoData/CPLAssets/group7", "A%2fB.jpg", 0).is_none());
        assert!(exact_path("PhotoData/CPLAssets/group7", "A.mov", 0).is_none());
        assert!(exact_path("PhotoData/CPLAssets/group7", "A.mov", 1).is_some());
        assert!(exact_path("PhotoData/CPLAssets/group7", "A.jpg", 0).is_some());
    }

    #[test]
    fn fingerprint_unproved_only_explicit_transport_consistency_plan() {
        let db = snapshot();
        db.execute_batch("ROLLBACK;PRAGMA query_only=OFF;UPDATE ZINTERNALRESOURCE SET ZFINGERPRINT=NULL WHERE Z_PK=21;PRAGMA query_only=ON;BEGIN;").unwrap();
        let g = Gate {
            scope: scope(),
            blocked: uuid("44444444-4444-4444-4444-444444444444"),
            disposition: Disposition::IntentionallyTrashed,
        };
        let strict = plan_one(&db, "ZASSET", &scope(), &g, || false)
            .ok()
            .unwrap();
        assert!(strict.plan.is_none());
        assert_eq!(strict.counts["fingerprint_unproved"], 1);
        let diagnostic = plan_one_transport_consistency_only(&db, "ZASSET", &scope(), &g, || false)
            .ok()
            .unwrap();
        assert_eq!(
            diagnostic.counts["fingerprint_unproved_admitted_transport_only"],
            1
        );
        let p = diagnostic.plan.unwrap();
        assert_eq!(p.mode, ProofMode::TransportConsistencyOnly);
        assert!(!p.source_fingerprint_equal);
        let mut fake = Fake::new();
        fake.data = b"abcde".to_vec();
        let r = sample_one(p, &mut fake, &g, || false).ok().unwrap();
        assert_eq!(r.mode, ProofMode::TransportConsistencyOnly);
        assert!(!r.source_fingerprint_equal);
        assert_eq!(r.bytes, 5);
    }
    struct Fake {
        data: Vec<u8>,
        link_group: bool,
        change: bool,
        transient_once: bool,
        opened: u64,
        read_calls: u64,
        stat_calls: u64,
    }
    impl Fake {
        fn new() -> Self {
            Self {
                data: b"abc".to_vec(),
                link_group: false,
                change: false,
                transient_once: false,
                opened: 0,
                read_calls: 0,
                stat_calls: 0,
            }
        }
    }
    impl ExactReadTransport for Fake {
        type Handle = usize;
        fn stat_no_follow(&mut self, path: &str, _: Instant) -> Result<Stat, TransportError> {
            self.stat_calls += 1;
            match path {
                "PhotoData" | "PhotoData/CPLAssets" => Ok(Stat {
                    kind: EntryKind::Directory,
                    size: 0,
                    mtime: Some(1),
                    stable_id: Some(1),
                }),
                "PhotoData/CPLAssets/group7" => Ok(Stat {
                    kind: if self.link_group {
                        EntryKind::Link
                    } else {
                        EntryKind::Directory
                    },
                    size: 0,
                    mtime: Some(1),
                    stable_id: Some(2),
                }),
                "PhotoData/CPLAssets/group7/A.jpg" => Ok(Stat {
                    kind: EntryKind::Regular,
                    size: self.data.len() as u64,
                    mtime: Some(if self.change && self.stat_calls > 4 {
                        2
                    } else {
                        1
                    }),
                    stable_id: Some(3),
                }),
                _ => Err(TransportError::Denied),
            }
        }
        fn open_exact_no_follow_read_only(
            &mut self,
            path: &str,
            _: Instant,
        ) -> Result<usize, TransportError> {
            if path != "PhotoData/CPLAssets/group7/A.jpg" {
                return Err(TransportError::Denied);
            }
            self.opened += 1;
            Ok(0)
        }
        fn read(
            &mut self,
            h: &mut usize,
            buf: &mut [u8],
            _: Instant,
        ) -> Result<usize, TransportError> {
            self.read_calls += 1;
            if self.transient_once {
                self.transient_once = false;
                return Err(TransportError::Transient);
            }
            let n = (self.data.len() - *h).min(buf.len());
            buf[..n].copy_from_slice(&self.data[*h..*h + n]);
            *h += n;
            Ok(n)
        }
    }
    fn sample() -> SmallReadPlan {
        SmallReadPlan {
            mode: ProofMode::MetadataCorroborated,
            source_fingerprint_equal: true,
            scope: scope(),
            uuid: [1; 16],
            path: "PhotoData/CPLAssets/group7/A.jpg".into(),
            size: 3,
            resource_id: 21,
            file_id: 1001,
        }
    }
    #[test]
    fn bounded_sample_retry_and_no_follow_post_stat() {
        let g = gate();
        let mut f = Fake::new();
        f.transient_once = true;
        let r = sample_one(sample(), &mut f, &g, || false).ok().unwrap();
        assert_eq!(r.bytes, 3);
        assert_eq!(r.attempts, 2);
        assert_eq!(f.opened, 2);
        assert_eq!(r.sha256(), <[u8; 32]>::from(Sha256::digest(b"abc")));
        let mut f = Fake::new();
        f.link_group = true;
        assert!(matches!(
            sample_one(sample(), &mut f, &g, || false),
            Err(SampleError::PathDenied)
        ));
        assert_eq!(f.opened, 0);
        let mut f = Fake::new();
        f.change = true;
        assert!(matches!(
            sample_one(sample(), &mut f, &g, || false),
            Err(SampleError::Changed)
        ));
        assert_eq!(f.opened, 1);
        let mut f = Fake::new();
        f.data.push(b'd');
        assert!(matches!(
            sample_one(sample(), &mut f, &g, || false),
            Err(SampleError::SizeMismatch)
        ));
        assert_eq!(f.opened, 0);
        let mut f = Fake::new();
        let calls = Cell::new(0);
        assert!(matches!(
            sample_one(sample(), &mut f, &g, || {
                calls.set(calls.get() + 1);
                calls.get() > 5
            }),
            Err(SampleError::Cancelled)
        ));
        assert!(f.opened <= 1);
        let mut f = Fake::new();
        let g = Gate {
            scope: scope(),
            blocked: Some([1; 16]),
            disposition: Disposition::IntentionallyTrashed,
        };
        assert!(matches!(
            sample_one(sample(), &mut f, &g, || false),
            Err(SampleError::GateDenied)
        ));
        assert_eq!(f.stat_calls, 0);
    }
}
