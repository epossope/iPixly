//! Adapter for LocalSend's pinned v2.2 API (v1.19.1, e81861c).
//! No listener is started by this crate. UI must opt in to a TLS + PIN
//! listener; desktop may auto-select validated PIN-verified offers only during
//! an explicit bounded receive window. CLI still requests a local decision.
use bytes::Bytes;
use ifoto_core::{
    catalog::{Catalog, ResourceKind},
    jobs::JobManager,
    store::Store,
};
use localsend::{
    http::server::{
        ServerConfigV2,
        common::save::FileUploadTarget,
        v2::{PrepareUploadDecisionV2, ServerEventV2, SessionEndReasonV2},
    },
    model::transfer::FileDto,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
pub mod discovery;
pub mod receiver_guard;
const SOURCE: &str = "localsend";
const MAX_FILES: usize = 500;
const MAX_FILE: u64 = 16 * 1024 * 1024 * 1024;
const MAX_TOTAL: u64 = 64 * 1024 * 1024 * 1024;
const OFFER_TIMEOUT: Duration = Duration::from_secs(60);
const CHUNK_TIMEOUT: Duration = Duration::from_secs(60);
const OFFER_WINDOW: Duration = Duration::from_secs(600);
const SESSION_IDLE: Duration = Duration::from_secs(120);
const ACK_DRAIN: Duration = Duration::from_secs(2);
fn hash(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}
fn extension(name: &str) -> Option<(&'static str, bool)> {
    let suffix = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match suffix.as_str() {
        "jpg" | "jpeg" => Some(("jpg", false)),
        "heic" => Some(("heic", false)),
        "heif" => Some(("heif", false)),
        "png" => Some(("png", false)),
        "gif" => Some(("gif", false)),
        "tiff" | "tif" => Some(("tiff", false)),
        "webp" => Some(("webp", false)),
        "dng" => Some(("dng", false)),
        "mov" => Some(("mov", true)),
        "mp4" => Some(("mp4", true)),
        "m4v" => Some(("m4v", true)),
        "avi" => Some(("avi", true)),
        _ => None,
    }
}
/// Bounded container signature check, not a decoder or a guarantee against
/// malformed/polyglot media. Refuse obvious non-media renamed as a photo.
pub fn media_header_matches(ext: &str, h: &[u8], size: u64) -> bool {
    let tiff = h.starts_with(b"II\x2a\0") || h.starts_with(b"MM\0\x2a");
    let bmff = h.len() >= 16 && &h[4..8] == b"ftyp" && {
        let end = u32::from_be_bytes(h[0..4].try_into().unwrap()) as usize;
        end >= 16 && end as u64 <= size
    };
    let heif = bmff && h[8..12].iter().all(|b| b.is_ascii()) && {
        let brand = &h[8..12];
        [b"heic",b"heix",b"hevc",b"hevx",b"mif1",b"msf1",b"heim",b"heis",b"avci",b"avcs"].iter().any(|v| brand == &v[..])
    };
    match ext {
        "jpg" => h.starts_with(b"\xff\xd8\xff"),
        "png" => h.starts_with(b"\x89PNG\r\n\x1a\n"),
        "gif" => h.starts_with(b"GIF87a") || h.starts_with(b"GIF89a"),
        "tiff" | "dng" => tiff,
        "webp" => h.len() >= 12 && &h[0..4] == b"RIFF" && &h[8..12] == b"WEBP",
        "avi" => h.len() >= 12 && &h[0..4] == b"RIFF" && &h[8..12] == b"AVI ",
        "heic" | "heif" => heif,
        "mov" | "mp4" | "m4v" => bmff && !heif && {
            let brand = &h[8..12];
            [b"qt  ",b"isom",b"iso2",b"iso4",b"iso5",b"iso6",b"mp41",b"mp42",b"avc1",b"M4V ",b"M4VH",b"M4VP",b"hvc1",b"hevi",b"dash",b"MSNV"].iter().any(|v| brand == &v[..])
        },
        _ => false,
    }
}
/// Recognize only the exact deterministic LocalSend publication namespace.
/// The filename is a candidate digest, not evidence that these bytes match.
/// Public for the desktop browse recovery path; callers must verify the selected bytes.
pub fn legacy_candidate(rel: &str) -> Option<(&str, &'static str, bool)> {
    let name = rel.strip_prefix("imported/localsend/")?;
    let (sha, suffix) = name.rsplit_once('.')?;
    let (ext, video) = extension(name)?;
    if sha.len()!=64 || !sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)) || suffix!=ext { return None; }
    Some((sha,ext,video))
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}
fn valid_file(id: &str, f: &FileDto) -> bool {
    valid_id(id)
        && f.id == id
        && f.size > 0
        && f.size <= MAX_FILE
        && f.file_name.len() <= 240
        && !f.file_name.contains(['/', '\\', ':'])
        && !f.file_name.chars().any(char::is_control)
        && extension(&f.file_name).is_some()
        && f.sha256
            .as_ref()
            .is_none_or(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}
#[derive(Clone, Debug)]
pub struct OfferFile {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub sender_hash_present: bool,
}
#[derive(Debug)]
pub struct PendingOffer {
    pub session_id: String,
    pub alias: String,
    pub sender_fingerprint: Option<String>,
    pub pin_verified: bool,
    pub files: Vec<OfferFile>,
    /// IDs selected by explicit local decision or armed PIN-only receive. Empty declines.
    pub approve: oneshot::Sender<HashSet<String>>,
}
#[derive(Clone)]
struct Accepted {
    file: FileDto,
    device: String,
    token: String,
    cancel: Arc<AtomicBool>,
}

struct Session {
    files: HashMap<String, Accepted>,
    cancel: Arc<AtomicBool>,
    inflight: Arc<AtomicUsize>,
    activity: Arc<Mutex<Instant>>,
    ended: Option<Instant>,
}
fn touch(activity: &Mutex<Instant>) {
    if let Ok(mut at) = activity.lock() {
        *at = Instant::now();
    }
}
struct TaskLease {
    inflight: Arc<AtomicUsize>,
    activity: Arc<Mutex<Instant>>,
}
impl TaskLease {
    fn new(s: &Session) -> Self {
        s.inflight.fetch_add(1, Ordering::AcqRel);
        touch(&s.activity);
        Self {
            inflight: s.inflight.clone(),
            activity: s.activity.clone(),
        }
    }
}
impl Drop for TaskLease {
    fn drop(&mut self) {
        touch(&self.activity);
        self.inflight.fetch_sub(1, Ordering::AcqRel);
    }
}
impl Session {
    fn finish(&mut self) {
        self.files.clear();
        self.ended.get_or_insert_with(Instant::now);
    }
    fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.finish();
    }
    fn idle(&self, now: Instant, idle: Duration) -> bool {
        self.ended.is_none()
            && self.inflight.load(Ordering::Acquire) == 0
            && self
                .activity
                .lock()
                .map(|a| now.saturating_duration_since(*a) >= idle)
                .unwrap_or(true)
    }
    fn keep(&self, now: Instant) -> bool {
        // Wait for the server's exact SessionEnd, then give it a bounded grace
        // period to send the final HTTP 200/403 before its hard connection stop.
        self.inflight.load(Ordering::Acquire) > 0
            || self
                .ended
                .is_none_or(|at| now.saturating_duration_since(at) < ACK_DRAIN)
    }
}
struct OfferWindow {
    deadline: Instant,
    idle: Duration,
    active: AtomicBool,
}
impl OfferWindow {
    fn new(duration: Duration, idle: Duration) -> Self {
        Self {
            deadline: Instant::now() + duration,
            idle,
            active: AtomicBool::new(false),
        }
    }
    fn accepting(&self) -> bool {
        Instant::now() < self.deadline
    }
}

#[derive(Debug, Clone)]
pub struct Received {
    pub sha256: String,
    pub size: u64,
    pub rel_path: String,
    pub sender_hash_checked: bool,
}
/// Build the exact v2 event configuration. Caller owns listener/TLS and must
/// opt in to a trusted LAN, never expose it to the internet. PIN required.
pub fn config(
    pin: String,
    event_tx: mpsc::Sender<ServerEventV2>,
) -> Result<ServerConfigV2, String> {
    if pin.len() != 6 || !pin.bytes().all(|c| c.is_ascii_digit()) {
        return Err("Six-digit PIN required".into());
    }
    Ok(ServerConfigV2 {
        pin: Some(pin),
        verify_checksums: true,
        event_tx,
    })
}
fn safe_existing_path(root: &Path, rel: &str) -> Result<(), String> {
    let mut at = root.to_path_buf();
    for part in Path::new(rel).components() {
        let Component::Normal(p) = part else {
            return Err("Unsafe archive path".into());
        };
        if p.to_string_lossy().contains(':') {
            return Err("Unsafe archive path".into());
        }
        at.push(p);
        if at.exists() || at.symlink_metadata().is_ok() {
            if at.canonicalize().map_err(|e| e.to_string())? != at {
                return Err("Archive path contains a link".into());
            }
        }
    }
    Ok(())
}
fn open_archive(
    root: &Path,
    metadata: Option<&Path>,
) -> Result<(Store, Catalog, JobManager), String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    for path in [".ifoto-staging", "imported", "imported/localsend"] {
        safe_existing_path(&root, path)?;
    }
    let meta = if let Some(path) = metadata {
        // The desktop caller supplies its exact canonical already-opened metadata directory.
        // Never fall back to the obsolete .ifoto or create a second catalog.
        let meta = path
            .canonicalize()
            .map_err(|_| "Active archive metadata unavailable")?;
        if meta != path || meta.starts_with(&root) || root.starts_with(&meta) {
            return Err("Unsafe active archive metadata location".into());
        }
        for name in ["archive.path", "catalog.db", "queue.db"] {
            safe_existing_path(&meta, name)?;
            if !meta.join(name).is_file() {
                return Err("Active archive metadata is incomplete".into());
            }
        }
        let marker = meta.join("archive.path");
        if marker
            .metadata()
            .map_err(|_| "Invalid archive identity")?
            .len()
            > 32768
            || std::fs::read_to_string(marker).map_err(|_| "Invalid archive identity")?
                != root.to_str().ok_or("Invalid archive identity")?
        {
            return Err("Active archive identity mismatch".into());
        }
        meta
    } else {
        // Explicit standalone legacy receiver; never used by the desktop.
        safe_existing_path(&root, ".ifoto")?;
        root.join(".ifoto")
    };
    for name in [
        "catalog.db",
        "catalog.db-wal",
        "catalog.db-shm",
        "queue.db",
        "queue.db-wal",
        "queue.db-shm",
    ] {
        safe_existing_path(&meta, name)?;
    }
    let store = Store::new(root).map_err(|e| e.to_string())?;
    let cat = Catalog::open(&meta.join("catalog.db")).map_err(|e| e.to_string())?;
    let jobs = JobManager::open(&meta.join("queue.db")).map_err(|e| e.to_string())?;
    Ok((store, cat, jobs))
}
fn receive<R: Read>(
    root: &Path,
    metadata: Option<&Path>,
    a: &Accepted,
    mut stream: R,
) -> Result<Received, String> {
    if a.cancel.load(Ordering::Acquire) {
        return Err("Session cancelled".into());
    }
    let (store, cat, jobs) = open_archive(root, metadata)?;
    if a.file.size.saturating_mul(2) > store.room() {
        return Err("Insufficient free room for staging".into());
    }
    let pending = format!("imported/localsend/{}-pending", a.token);
    let id = jobs
        .enqueue(
            SOURCE,
            &a.device,
            &a.token,
            "original",
            &pending,
            Some(a.file.size),
            a.file.sha256.as_deref(),
        )
        .map_err(|e| e.to_string())?;
    if !jobs.claim_localsend(id).map_err(|e| e.to_string())? {
        return Err("Upload not available for leasing".into());
    }
    let result: Result<Received, String> = (|| {
        let mut file = tempfile::tempfile_in(store.root().join(".ifoto-staging"))
            .map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        let mut buf = [0; 128 * 1024];
        loop {
            if a.cancel.load(Ordering::Acquire) {
                return Err("Session cancelled".into());
            }
            let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            size = size.checked_add(n as u64).ok_or("Overflow")?;
            if size > a.file.size {
                return Err("Too many bytes".into());
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            hasher.update(&buf[..n]);
        }
        if size != a.file.size {
            return Err("Incomplete upload".into());
        }
        let sha: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if a.file
            .sha256
            .as_ref()
            .is_some_and(|h| !h.eq_ignore_ascii_case(&sha))
        {
            return Err("Sender checksum mismatch".into());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        if a.cancel.load(Ordering::Acquire) {
            return Err("Session cancelled".into());
        }
        let (ext, video) = extension(&a.file.file_name).ok_or("Unsupported file")?;
        let mut header = [0u8; 64];
        let header_len = size.min(header.len() as u64) as usize;
        file.read_exact(&mut header[..header_len]).map_err(|e| e.to_string())?;
        if !media_header_matches(ext, &header[..header_len], size) {
            return Err("Unsupported or mismatched media container".into());
        }
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let path = if let Some(previous) =
            cat.find_resource_by_hash(&sha).map_err(|e| e.to_string())?
        {
            if previous.size != size {
                return Err("Existing catalog size does not match incoming bytes".into());
            }
            if !Path::new(&previous.rel_path).starts_with("imported") {
                return Err("Existing catalog path outside imported subtree".into());
            }
            safe_existing_path(store.root(), &previous.rel_path)?;
            match store
                .verify(&previous.rel_path, size, &sha)
                .map_err(|e| e.to_string())?
            {
                Some(true) => (),
                None => {
                    store
                        .publish_checked(file, &previous.rel_path, size, &sha)
                        .map_err(|e| e.to_string())?;
                }
                Some(false) => return Err("Existing original damaged; will not overwrite".into()),
            };
            previous.rel_path
        } else {
            let rel = format!("imported/localsend/{sha}.{ext}");
            safe_existing_path(store.root(), &rel)?;
            store
                .publish_checked(file, &rel, size, &sha)
                .map_err(|e| e.to_string())?;
            let device = cat
                .device(SOURCE, &a.device, None)
                .map_err(|e| e.to_string())?;
            let asset = match cat
                .asset_id_by_uuid(device, &sha)
                .map_err(|e| e.to_string())?
            {
                Some(id) => id,
                None => cat
                    .upsert_asset(
                        device,
                        &sha,
                        if video { "video" } else { "photo" },
                        None,
                        None,
                        false,
                        false,
                        false,
                    )
                    .map_err(|e| e.to_string())?,
            };
            cat.record_resource(asset, ResourceKind::Original, &rel, size, &sha)
                .map_err(|e| e.to_string())?;
            rel
        };
        // Completion is only valid when the authoritative catalog contains
        // the exact published resource. Never advertise a raw-folder-only
        // item as imported if the metadata write failed or a conflicting row won.
        let registered = cat.find_resource_by_hash(&sha).map_err(|e| e.to_string())?
            .filter(|r| r.rel_path == path && r.size == size)
            .ok_or("Published LocalSend resource has no matching catalog identity")?;
        if registered.asset_id <= 0 { return Err("Invalid catalog identity".into()); }
        if !jobs
            .complete_localsend(id, &path, size, &sha)
            .map_err(|e| e.to_string())?
        {
            return Err("Upload lease lost".into());
        }
        Ok(Received {
            sha256: sha,
            size,
            rel_path: path,
            sender_hash_checked: a.file.sha256.is_some(),
        })
    })();
    if let Err(ref why) = result {
        let _ = jobs.fail(id, true, why);
    }
    result
}
struct ChannelReader {
    rx: mpsc::Receiver<Bytes>,
    runtime: tokio::runtime::Handle,
    remaining: Bytes,
    cancel: Arc<AtomicBool>,
    activity: Arc<Mutex<Instant>>,
}
impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + CHUNK_TIMEOUT;
        while self.remaining.is_empty() {
            if self.cancel.load(Ordering::Acquire) {
                return Err(std::io::Error::other("Upload cancelled"));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Upload stalled",
                ));
            }
            match self.runtime.block_on(async {
                tokio::time::timeout(left.min(Duration::from_millis(200)), self.rx.recv()).await
            }) {
                Ok(Some(b)) if !b.is_empty() => {
                    self.remaining = b;
                    touch(&self.activity);
                }
                Ok(Some(_)) | Err(_) => {}
                Ok(None) => return Ok(0),
            }
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err(std::io::Error::other("Upload cancelled"));
        }
        let n = buf.len().min(self.remaining.len());
        buf[..n].copy_from_slice(&self.remaining.split_to(n));
        Ok(n)
    }
}
/// Real pinned LocalSend event loop. Wire from server config; no sockets opened here.
/// offer_tx is sent to an owner-controlled UI; only the matching one-shot grants rights.
/// Transfers use one shared disk writer to prevent simultaneous same-hash publication.
/// Caller ensures this gate belongs to the exact selected archive. The app
/// delegates to its existing importer gate and keeps the OS archive lock alive.
pub trait ArchiveWriteGate: Send + Sync {
    fn recover_exclusive(
        &self,
        job: Box<dyn FnOnce() -> Result<(), String> + Send>,
    ) -> Result<(), String>;
    fn write_exclusive(
        &self,
        job: Box<dyn FnOnce() -> Result<Received, String> + Send>,
    ) -> Result<Received, String>;
}
struct StandaloneGate(std::fs::File);
impl ArchiveWriteGate for StandaloneGate {
    fn recover_exclusive(
        &self,
        job: Box<dyn FnOnce() -> Result<(), String> + Send>,
    ) -> Result<(), String> {
        job()
    }
    fn write_exclusive(
        &self,
        job: Box<dyn FnOnce() -> Result<Received, String> + Send>,
    ) -> Result<Received, String> {
        job()
    }
}

async fn run(
    root: PathBuf,
    metadata: Option<PathBuf>,
    mut events: mpsc::Receiver<ServerEventV2>,
    offer_tx: mpsc::Sender<PendingOffer>,
    shutdown: Arc<AtomicBool>,
    lease: Arc<dyn ArchiveWriteGate>,
    window: Arc<OfferWindow>,
) {
    let mut sessions: HashMap<String, Session> = HashMap::new();
    let writer = Arc::new(tokio::sync::Semaphore::new(1));
    let runtime = tokio::runtime::Handle::current();
    let mut tasks = tokio::task::JoinSet::new();
    let mut refusal_grace: Option<Instant> = None;
    loop {
        while tasks.try_join_next().is_some() {}
        let now = Instant::now();
        // The upstream has a single active session slot; locally dropping an idle
        // grant alone leaves that slot occupied. Close the listener on true idle.
        if sessions.values().any(|s| s.idle(now, window.idle)) {
            break;
        }
        sessions.retain(|_, s| s.keep(now));
        window
            .active
            .store(!sessions.is_empty() || !tasks.is_empty(), Ordering::Release);
        if shutdown.load(Ordering::Acquire)
            || (!window.accepting()
                && sessions.is_empty()
                && tasks.is_empty()
                && refusal_grace.is_none_or(|at| now >= at))
        {
            break;
        }
        let event = tokio::select! {e=events.recv()=>{let Some(e)=e else{break};e},_=tokio::time::sleep(Duration::from_millis(100))=>continue};
        match event {
            ServerEventV2::PrepareUpload {
                session_id,
                info,
                sender_fingerprint,
                pin_verified,
                files,
                mut decision_tx,
                ..
            } => {
                let total = files.values().try_fold(0u64, |t, f| t.checked_add(f.size));
                if shutdown.load(Ordering::Acquire)
                    || !window.accepting()
                    || !pin_verified
                    || !sessions.is_empty()
                    || !tasks.is_empty()
                    || !valid_id(&session_id)
                    || files.is_empty()
                    || files.len() > MAX_FILES
                    || total.is_none_or(|t| t > MAX_TOTAL)
                    || !files.iter().all(|(id, f)| valid_file(id, f))
                {
                    if !window.accepting() {
                        refusal_grace.get_or_insert_with(|| Instant::now() + ACK_DRAIN);
                    }
                    let _ = decision_tx.send(PrepareUploadDecisionV2::Decline);
                    continue;
                }
                let (approve, answer) = oneshot::channel();
                let offer = PendingOffer {
                    session_id: session_id.clone(),
                    alias: info
                        .alias
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(100)
                        .collect(),
                    sender_fingerprint: sender_fingerprint.clone(),
                    pin_verified,
                    files: files
                        .iter()
                        .map(|(id, f)| OfferFile {
                            id: id.clone(),
                            name: f.file_name.clone(),
                            size: f.size,
                            sender_hash_present: f.sha256.is_some(),
                        })
                        .collect(),
                    approve,
                };
                // Pending native prompt does not prolong the opening window.
                // A closed decision receiver (aborted HTTP request) invalidates the one-shot.
                let until = Instant::now() + OFFER_TIMEOUT;
                let answer = async {
                    if offer_tx.send(offer).await.is_err() {
                        return None;
                    }
                    answer.await.ok()
                };
                tokio::pin!(answer);
                let approved = loop {
                    if shutdown.load(Ordering::Acquire)
                        || !window.accepting()
                        || Instant::now() >= until
                    {
                        break HashSet::new();
                    }
                    tokio::select! {
                        result=&mut answer=>break result.unwrap_or_default(),
                        _=decision_tx.closed()=>break HashSet::new(),
                        _=tokio::time::sleep(Duration::from_millis(50))=>{}
                    }
                };
                if shutdown.load(Ordering::Acquire)
                    || !window.accepting()
                    || approved.is_empty()
                    || !approved.iter().all(|id| files.contains_key(id))
                {
                    if !window.accepting() {
                        refusal_grace.get_or_insert_with(|| Instant::now() + ACK_DRAIN);
                    }
                    let _ = decision_tx.send(PrepareUploadDecisionV2::Decline);
                    continue;
                }
                let device = sender_fingerprint
                    .filter(|s| s.len() == 64 && s.bytes().all(|x| x.is_ascii_hexdigit()))
                    .unwrap_or_else(|| {
                        format!("anonymous-session-{}", hash(session_id.as_bytes()))
                    });
                let cancel = Arc::new(AtomicBool::new(false));
                let accepted = files
                    .into_iter()
                    .filter(|(id, _)| approved.contains(id))
                    .map(|(id, f)| {
                        let token = hash(format!("{session_id}:{id}").as_bytes());
                        (
                            id,
                            Accepted {
                                file: f,
                                device: device.clone(),
                                token,
                                cancel: cancel.clone(),
                            },
                        )
                    })
                    .collect();
                if decision_tx
                    .send(PrepareUploadDecisionV2::Accept(approved))
                    .is_ok()
                {
                    sessions.insert(
                        session_id,
                        Session {
                            files: accepted,
                            cancel,
                            inflight: Arc::new(AtomicUsize::new(0)),
                            activity: Arc::new(Mutex::new(Instant::now())),
                            ended: None,
                        },
                    );
                    window.active.store(true, Ordering::Release);
                }
            }
            ServerEventV2::FileUpload {
                session_id,
                file_id,
                file,
                target_tx,
            } => {
                let Some(session) = sessions.get_mut(&session_id) else {
                    continue;
                };
                if shutdown.load(Ordering::Acquire) || session.cancel.load(Ordering::Acquire) {
                    continue;
                }
                let Some(a) = session.files.get(&file_id) else {
                    continue;
                };
                if !valid_file(&file_id, &file)
                    || file.size != a.file.size
                    || file.file_name != a.file.file_name
                    || file.sha256 != a.file.sha256
                {
                    continue;
                }
                // Consume just once, including sender disappearing before the channel target.
                let a = session.files.remove(&file_id).unwrap();
                let (tx, rx) = mpsc::channel(4);
                let (result_tx, result_rx) = oneshot::channel();
                if target_tx
                    .send(FileUploadTarget::Stream {
                        binary_tx: tx,
                        result_rx,
                    })
                    .is_err()
                {
                    continue;
                }
                let task_lease = TaskLease::new(session);
                let activity = session.activity.clone();
                let root = root.clone();
                let metadata = metadata.clone();
                let rt = runtime.clone();
                let writer = writer.clone();
                let lease = lease.clone();
                tasks.spawn(async move {
                    let _task_lease = task_lease;
                    let Ok(permit) = writer.acquire_owned().await else {
                        return;
                    };
                    let result = tokio::task::spawn_blocking(move || {
                        lease.write_exclusive(Box::new(move || {
                            receive(
                                &root,
                                metadata.as_deref(),
                                &a,
                                ChannelReader {
                                    rx,
                                    runtime: rt,
                                    remaining: Bytes::new(),
                                    cancel: a.cancel.clone(),
                                    activity,
                                },
                            )
                        }))
                    })
                    .await;
                    let outcome = match result {
                        Ok(Ok(_)) => Ok(()),
                        Ok(Err(e)) => Err(e),
                        Err(_) => Err("Archive worker interrupted".into()),
                    };
                    drop(permit);
                    let _ = result_tx.send(outcome);
                });
            }
            ServerEventV2::SessionEnd { session_id, reason } => {
                if let Some(s) = sessions.get_mut(&session_id) {
                    if reason == SessionEndReasonV2::Cancelled {
                        s.cancel();
                    } else {
                        s.finish();
                    }
                }
            }
            ServerEventV2::PrepareUploadAborted { session_id } => {
                if let Some(s) = sessions.get_mut(&session_id) {
                    s.cancel();
                }
            }
            ServerEventV2::ListenerFailed { .. } => break,
            _ => (),
        }
    }
    for (_, mut s) in sessions {
        s.cancel();
    }
    while tasks.join_next().await.is_some() {}
    window.active.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(bytes: &[u8]) -> FileDto {
        FileDto {
            id: "1".into(),
            file_name: "IMG_1.jpg".into(),
            size: bytes.len() as u64,
            file_type: "image/jpeg".into(),
            sha256: Some(hash(bytes)),
            preview: None,
            metadata: None,
        }
    }
    fn accepted(b: &[u8], s: &str) -> Accepted {
        Accepted {
            file: file(b),
            device: "fixture-device".into(),
            token: hash(s.as_bytes()),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
    #[test]
    fn receipt_and_dedup() {
        let d = tempfile::tempdir().unwrap();
        let b = b"\xff\xd8\xffsynthetic original";
        let one = receive(d.path(), None, &accepted(b, "session1"), &b[..]).unwrap();
        let two = receive(d.path(), None, &accepted(b, "session2"), &b[..]).unwrap();
        assert_eq!(one.rel_path, two.rel_path);
        assert_eq!(std::fs::read(d.path().join(one.rel_path)).unwrap(), b);
        let (_, cat, jobs) = open_archive(d.path(), None).unwrap();
        assert_eq!(cat.library().unwrap().len(), 1);
        assert!(jobs.recent(9).unwrap().iter().all(|j| j.state == "done"));
    }
    #[test]
    fn park_only_interrupted_localsend_and_preserve_mismatched_catalog_size() {
        let d = tempfile::tempdir().unwrap();
        let (_, cat, jobs) = open_archive(d.path(), None).unwrap();
        let usb = jobs
            .enqueue(
                "apple_usb",
                "fixture",
                "1",
                "original",
                "a.jpg",
                Some(5),
                None,
            )
            .unwrap();
        let wifi = jobs
            .enqueue(
                "localsend",
                "fixture",
                "2",
                "original",
                "b.jpg",
                Some(5),
                None,
            )
            .unwrap();
        assert!(jobs.claim_localsend(wifi).unwrap());
        assert_eq!(jobs.park_interrupted_localsend().unwrap(), 1);
        let recent = jobs.recent(8).unwrap();
        assert_eq!(
            recent.iter().find(|j| j.id == wifi).unwrap().state,
            "source_unavailable"
        );
        assert_ne!(
            recent.iter().find(|j| j.id == usb).unwrap().state,
            "source_unavailable"
        );
        let bytes = b"\xff\xd8\xfflo";
        let sha = hash(bytes);
        let device = cat.device("folder", "fixture", None).unwrap();
        let asset = cat
            .upsert_asset(
                device,
                "fixture-id",
                "photo",
                None,
                None,
                false,
                false,
                false,
            )
            .unwrap();
        let rel = "imported/fixture.jpg";
        cat.record_resource(asset, ResourceKind::Original, rel, 999, &sha)
            .unwrap();
        assert!(receive(d.path(), None, &accepted(bytes, "new-session"), &bytes[..]).is_err());
        assert!(!d.path().join(rel).exists());
    }
    #[test]
    fn rejects_wrong_length_hash_and_cancel() {
        let d = tempfile::tempdir().unwrap();
        let b = b"original";
        assert!(receive(d.path(), None, &accepted(b, "s1"), &b[..3]).is_err());
        assert!(receive(d.path(), None, &accepted(b, "s2"), &b"tampered"[..]).is_err());
        let a = accepted(b, "s3");
        a.cancel.store(true, Ordering::Release);
        assert!(receive(d.path(), None, &a, &b[..]).is_err());
        let (_, cat, jobs) = open_archive(d.path(), None).unwrap();
        assert!(cat.library().unwrap().is_empty());
        assert!(jobs.recent(9).unwrap().iter().all(|j| j.state != "done"));
    }
    #[test]
    fn legacy_candidate_is_exact_generated_namespace_not_arbitrary_folder() {
        let sha="a".repeat(64);
        let rel=format!("imported/localsend/{sha}.jpg");
        assert_eq!(legacy_candidate(&rel),Some((sha.as_str(),"jpg",false)));
        assert!(legacy_candidate(&format!("imported/localsend/{sha}.mov")).is_some());
        for path in [format!("external/{sha}.jpg"),format!("imported/localsend/nested/{sha}.jpg"),format!("imported/localsend/{sha}.exe"),format!("imported/localsend/{sha}.JPG"),format!("imported/localsend/{}-pending.jpg",sha),format!("imported/localsend/{}.jpg",sha.to_uppercase())] { assert!(legacy_candidate(&path).is_none()); }
    }
    #[test]
    fn rejects_names_and_bad_hash() {
        let mut f = file(b"fixture");
        f.file_name = "../secret.jpg".into();
        assert!(!valid_file("1", &f));
        f.file_name = "photo.jpg".into();
        f.sha256 = Some("wrong".into());
        assert!(!valid_file("1", &f));
    }
    #[test]
    fn rejects_fake_media_even_with_matching_hash() {
        let d = tempfile::tempdir().unwrap();
        let b = b"MZ not media";
        let a = accepted(b, "fake");
        assert!(receive(d.path(), None, &a, &b[..]).unwrap_err().contains("media container"));
        let (_, cat, jobs) = open_archive(d.path(), None).unwrap();
        assert!(cat.library().unwrap().is_empty());
        assert!(jobs.recent(10).unwrap().iter().all(|j| j.state != "done"));
        assert!(media_header_matches("heic", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", 24));
        assert!(!media_header_matches("mov", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", 24));
        assert!(media_header_matches("mov", b"\0\0\0\x18ftypqt  \0\0\0\0qt  isom", 24));
    }
    #[test]
    fn absent_hash_explicit() {
        let d = tempfile::tempdir().unwrap();
        let b = b"\xff\xd8\xffes";
        let mut a = accepted(b, "s");
        a.file.sha256 = None;
        let r = receive(d.path(), None, &a, &b[..]).unwrap();
        assert!(!r.sender_hash_checked);
        assert_eq!(r.sha256, hash(b));
    }
}

/// Standalone receiver. A desktop UI should invoke this only after native
/// owner consent and firewall/trusted-network check. Exact physical private IPv4 only.
pub struct Receiver {
    pub port: u16,
    pub pin: String,
    pub fingerprint: String,
    pub addresses: Vec<std::net::SocketAddr>,
    stop: discovery::ServerStop,
    pub discovery_status: discovery::DiscoveryStatus,
    supervisor: Option<tokio::task::JoinHandle<()>>,
    supervisor_stop: Option<oneshot::Sender<()>>,
    server: localsend::http::server::ServerHandle,
    worker: Option<tokio::task::JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
    window: Arc<OfferWindow>,
    _reservation: Arc<receiver_guard::ReceiverReservation>,
}
impl Receiver {
    pub fn is_closed(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }
    pub fn offer_deadline(&self) -> Instant {
        self.window.deadline
    }
    pub fn accepting_offers(&self) -> bool {
        !self.is_closed() && self.window.accepting()
    }
    pub fn transfer_active(&self) -> bool {
        self.window.active.load(Ordering::Acquire)
    }
    /// Close listeners first, then wait for worker cancellation.
    pub async fn stop(mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(tx) = self.supervisor_stop.take() {
            let _ = tx.send(());
        }
        discovery::close_server(&self.stop);
        if let Some(task) = self.supervisor.take() {
            let _ = task.await;
        }
        self.server.wait_stopped().await;
        if let Some(worker) = self.worker.take() {
            let _ = worker.await;
        }
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(tx) = self.supervisor_stop.take() {
            let _ = tx.send(());
        }
        discovery::close_server(&self.stop);
    }
}
/// This does not run implicitly at startup. Explicit confirm_trusted_lan must
/// be provided by a native consent prompt. Optional announce-only multicast.
/// Only a selected private IPv4 address is allowed. No subnet scan,
/// automatic HTTP dial-back, web upload, web download or remote access.
pub async fn start_receiver(
    root: PathBuf,
    bind_ip: std::net::Ipv4Addr,
    port: u16,
    confirm_trusted_lan: bool,
    announce: bool,
    offer_tx: mpsc::Sender<PendingOffer>,
) -> Result<Receiver, String> {
    if !confirm_trusted_lan || !bind_ip.is_private() {
        return Err("Explicit consent and private IPv4 required".into());
    }
    discovery::select_interface(bind_ip)?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    safe_existing_path(&root, ".ifoto/import-worker.lock")?;
    std::fs::create_dir_all(root.join(".ifoto")).map_err(|e| e.to_string())?;
    let lease = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join(".ifoto/import-worker.lock"))
        .map_err(|e| e.to_string())?;
    lease
        .try_lock()
        .map_err(|_| "Archive already opened by another importer")?;
    let selected = discovery::select_interface(bind_ip)?;
    let reservation = receiver_guard::ReceiverReservation::acquire()?;
    start_reserved_receiver_inner(
        root,
        None,
        selected,
        port,
        confirm_trusted_lan,
        announce,
        offer_tx,
        Arc::new(StandaloneGate(lease)),
        reservation,
    )
    .await
}

/// Native Tauri caller passes existing archive owner (not a second lock or worker).
/// A private IPv4-only listener is guaranteed by the pinned Apache fork.
pub async fn start_managed_receiver(
    root: PathBuf,
    metadata: PathBuf,
    bind_ip: std::net::Ipv4Addr,
    port: u16,
    confirm_trusted_lan: bool,
    announce: bool,
    offer_tx: mpsc::Sender<PendingOffer>,
    lease: Arc<dyn ArchiveWriteGate>,
) -> Result<Receiver, String> {
    if !confirm_trusted_lan || !bind_ip.is_private() {
        return Err("Explicit consent and private IPv4 required".into());
    }
    let selected = discovery::select_interface(bind_ip)?;
    start_managed_receiver_on_interface(
        root,
        metadata,
        selected,
        port,
        confirm_trusted_lan,
        announce,
        offer_tx,
        lease,
    )
    .await
}
/// Native caller preserves the exact selected network identity across its modal.
pub async fn start_managed_receiver_on_interface(
    root: PathBuf,
    metadata: PathBuf,
    selected: discovery::LanInterface,
    port: u16,
    confirm_trusted_lan: bool,
    announce: bool,
    offer_tx: mpsc::Sender<PendingOffer>,
    lease: Arc<dyn ArchiveWriteGate>,
) -> Result<Receiver, String> {
    if !confirm_trusted_lan || !selected.ip.is_private() {
        return Err("Explicit consent and private IPv4 required".into());
    }
    let reservation = receiver_guard::ReceiverReservation::acquire()?;
    start_reserved_receiver_on_interface(
        root,
        metadata,
        selected,
        port,
        confirm_trusted_lan,
        announce,
        offer_tx,
        lease,
        reservation,
    )
    .await
}
/// Reserve before showing the native consent dialog, so another iPixly window
/// cannot trigger a second listener while the first is being configured.
pub async fn start_reserved_receiver_on_interface(
    root: PathBuf,
    metadata: PathBuf,
    selected: discovery::LanInterface,
    port: u16,
    confirm_trusted_lan: bool,
    announce: bool,
    offer_tx: mpsc::Sender<PendingOffer>,
    lease: Arc<dyn ArchiveWriteGate>,
    reservation: receiver_guard::ReceiverReservation,
) -> Result<Receiver, String> {
    start_reserved_receiver_inner(
        root,
        Some(metadata),
        selected,
        port,
        confirm_trusted_lan,
        announce,
        offer_tx,
        lease,
        reservation,
    )
    .await
}
async fn start_reserved_receiver_inner(
    root: PathBuf,
    metadata: Option<PathBuf>,
    selected: discovery::LanInterface,
    port: u16,
    confirm_trusted_lan: bool,
    announce: bool,
    offer_tx: mpsc::Sender<PendingOffer>,
    lease: Arc<dyn ArchiveWriteGate>,
    reservation: receiver_guard::ReceiverReservation,
) -> Result<Receiver, String> {
    let bind_ip = selected.ip;
    if !confirm_trusted_lan || !bind_ip.is_private() {
        return Err("Explicit consent and private IPv4 required".into());
    }
    if discovery::select_interface(bind_ip)? != selected {
        return Err("Сетевой адаптер изменился; повторите запуск".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    // Park only old LocalSend sessions while holding the existing archive writer gate.
    let recovery_root = root.clone();
    let recovery_meta = metadata.clone();
    let recovery_gate = lease.clone();
    tokio::task::spawn_blocking(move || {
        recovery_gate.recover_exclusive(Box::new(move || {
            let (_, _, jobs) = open_archive(&recovery_root, recovery_meta.as_deref())?;
            jobs.park_interrupted_localsend()
                .map_err(|e| e.to_string())?;
            Ok(())
        }))
    })
    .await
    .map_err(|e| e.to_string())??;
    let cert = tokio::task::spawn_blocking(localsend::crypto::cert::generate_self_signed)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let pin = format!("{:06}", rand::random_range(0u32..1_000_000));
    let (tx, rx) = mpsc::channel(32);
    let (stop, stop_rx) = oneshot::channel();
    use localsend::{
        http::{
            server::{TlsConfig, start_with_private_ipv4},
            state::ClientInfo,
        },
        model::discovery::DeviceType,
    };
    let info = ClientInfo {
        alias: "iPixly".into(),
        version: "2.2".into(),
        device_model: Some("Windows".into()),
        device_type: Some(DeviceType::Desktop),
        token: cert.fingerprint.clone(),
    };
    if discovery::select_interface(bind_ip)? != selected {
        return Err("Сетевой адаптер изменился; повторите запуск".into());
    }
    let server = start_with_private_ipv4(
        bind_ip,
        selected.prefix,
        port,
        TlsConfig {
            cert: cert.certificate_pem,
            private_key: cert.private_key_pem,
        },
        info,
        config(pin.clone(), tx)?,
        stop_rx,
    )
    .await
    .map_err(|e| receiver_guard::listener_error(e.as_ref()))?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(std::sync::Mutex::new(Some(stop)));
    let window = Arc::new(OfferWindow::new(OFFER_WINDOW, SESSION_IDLE));
    let (discovery_status, supervisor, supervisor_stop) = discovery::supervise(
        selected,
        announce,
        cert.fingerprint.clone(),
        server.port(),
        stop.clone(),
        shutdown.clone(),
        window.deadline,
    );
    let reservation = Arc::new(reservation);
    let worker_reservation = reservation.clone();
    let worker_shutdown = shutdown.clone();
    let worker_window = window.clone();
    let worker_stop = stop.clone();
    let worker = tokio::spawn(async move {
        let _hold = worker_reservation;
        run(
            root,
            metadata,
            rx,
            offer_tx,
            worker_shutdown.clone(),
            lease,
            worker_window,
        )
        .await;
        worker_shutdown.store(true, Ordering::Release);
        discovery::close_server(&worker_stop);
    });
    Ok(Receiver {
        port: server.port(),
        pin,
        fingerprint: cert.fingerprint,
        addresses: vec![std::net::SocketAddr::new(bind_ip.into(), server.port())],
        stop,
        discovery_status,
        supervisor: Some(supervisor),
        supervisor_stop: Some(supervisor_stop),
        server,
        worker: Some(worker),
        shutdown,
        window,
        _reservation: reservation,
    })
}

#[cfg(test)]
mod event_tests {
    use super::*;
    use localsend::{
        http::{dto_v2::RegisterDtoV2, server::PeerIp},
        model::discovery::ProtocolType,
    };
    fn fixture() -> (FileDto, RegisterDtoV2, PeerIp) {
        let f = FileDto {
            id: "fixture-id".into(),
            file_name: "IMG_fixture.jpg".into(),
            size: 5,
            file_type: "image/jpeg".into(),
            sha256: Some(hash(b"\xff\xd8\xfflo")),
            preview: None,
            metadata: None,
        };
        let info = RegisterDtoV2 {
            alias: "fixture".into(),
            version: "2.2".into(),
            device_model: None,
            device_type: None,
            fingerprint: "A".repeat(64),
            port: 53317,
            protocol: ProtocolType::Https,
            download: false,
        };
        (
            f,
            info,
            PeerIp {
                ip: "192.0.2.1".parse().unwrap(),
                scope_id: None,
            },
        )
    }
    #[tokio::test]
    async fn explicit_approval_required_and_actual_event_stream_is_recorded() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().to_path_buf();
        struct SharedFixture {
            calls: std::sync::atomic::AtomicUsize,
            gate: std::sync::Mutex<()>,
        }
        impl ArchiveWriteGate for SharedFixture {
            fn recover_exclusive(
                &self,
                job: Box<dyn FnOnce() -> Result<(), String> + Send>,
            ) -> Result<(), String> {
                let _gate = self
                    .gate
                    .try_lock()
                    .map_err(|_| "Unexpected concurrent write")?;
                job()
            }
            fn write_exclusive(
                &self,
                job: Box<dyn FnOnce() -> Result<Received, String> + Send>,
            ) -> Result<Received, String> {
                let _gate = self
                    .gate
                    .try_lock()
                    .map_err(|_| "Unexpected concurrent write")?;
                self.calls.fetch_add(1, Ordering::AcqRel);
                job()
            }
        }
        let lease = Arc::new(SharedFixture {
            calls: std::sync::atomic::AtomicUsize::new(0),
            gate: std::sync::Mutex::new(()),
        });
        let (tx, rx) = mpsc::channel(8);
        let (offer_tx, mut offers) = mpsc::channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let worker = tokio::spawn(run(
            root.clone(),
            None,
            rx,
            offer_tx,
            stop.clone(),
            lease.clone(),
            Arc::new(OfferWindow::new(OFFER_WINDOW, SESSION_IDLE)),
        ));
        let (file, info, ip) = fixture();
        let (unverified_tx, unverified_rx) = oneshot::channel();
        tx.send(ServerEventV2::PrepareUpload {
            session_id: "unverified".into(), ip, info: info.clone(),
            sender_fingerprint: Some("A".repeat(64)), pin_verified: false,
            files: HashMap::from([(file.id.clone(), file.clone())]), decision_tx: unverified_tx,
        }).await.unwrap();
        assert!(matches!(unverified_rx.await.unwrap(), PrepareUploadDecisionV2::Decline));
        assert!(offers.try_recv().is_err());
        let (decision_tx, decision_rx) = oneshot::channel();
        tx.send(ServerEventV2::PrepareUpload {
            session_id: "declined".into(),
            ip,
            info: info.clone(),
            sender_fingerprint: Some("A".repeat(64)),
            pin_verified: true,
            files: HashMap::from([(file.id.clone(), file.clone())]),
            decision_tx,
        })
        .await
        .unwrap();
        let offer = offers.recv().await.unwrap();
        offer.approve.send(HashSet::new()).unwrap();
        assert!(matches!(
            decision_rx.await.unwrap(),
            PrepareUploadDecisionV2::Decline
        ));
        let (decision_tx, decision_rx) = oneshot::channel();
        tx.send(ServerEventV2::PrepareUpload {
            session_id: "approved".into(),
            ip,
            info,
            sender_fingerprint: Some("A".repeat(64)),
            pin_verified: true,
            files: HashMap::from([(file.id.clone(), file.clone())]),
            decision_tx,
        })
        .await
        .unwrap();
        let offer = offers.recv().await.unwrap();
        assert_eq!(offer.files[0].size, 5);
        offer
            .approve
            .send(HashSet::from([file.id.clone()]))
            .unwrap();
        assert!(
            matches!(decision_rx.await.unwrap(),PrepareUploadDecisionV2::Accept(ids) if ids.contains(&file.id))
        );
        let (target_tx, target_rx) = oneshot::channel();
        tx.send(ServerEventV2::FileUpload {
            session_id: "approved".into(),
            file_id: file.id.clone(),
            file: file.clone(),
            target_tx,
        })
        .await
        .unwrap();
        let FileUploadTarget::Stream {
            binary_tx,
            result_rx,
        } = target_rx.await.unwrap()
        else {
            panic!("Expected actual stream API")
        };
        binary_tx.send(Bytes::from_static(b"\xff\xd8")).await.unwrap();
        binary_tx.send(Bytes::from_static(b"\xfflo")).await.unwrap();
        drop(binary_tx);
        assert!(result_rx.await.unwrap().is_ok());
        // No replay of consumed approval.
        let (target_tx, target_rx) = oneshot::channel();
        tx.send(ServerEventV2::FileUpload {
            session_id: "approved".into(),
            file_id: file.id.clone(),
            file,
            target_tx,
        })
        .await
        .unwrap();
        assert!(target_rx.await.is_err());
        tx.send(ServerEventV2::SessionEnd {
            session_id: "approved".into(),
            reason: SessionEndReasonV2::Finished,
        })
        .await
        .unwrap();
        drop(tx);
        worker.await.unwrap();
        assert_eq!(lease.calls.load(Ordering::Acquire), 1);
        let (_, cat, jobs) = open_archive(&root, None).unwrap();
        let items = cat.library().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            std::fs::read(root.join(&items[0].rel_path)).unwrap(),
            b"\xff\xd8\xfflo"
        );
        assert_eq!(
            jobs.recent(1).unwrap()[0].transport.as_deref(),
            Some("localsend")
        );
    }
    #[tokio::test]
    async fn no_consent_never_binds_or_creates_archive() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path().join("does-not-exist");
        let (tx, _rx) = mpsc::channel(1);
        assert!(
            start_receiver(
                p.clone(),
                "192.168.1.1".parse().unwrap(),
                0,
                false,
                false,
                tx
            )
            .await
            .is_err()
        );
        assert!(!p.exists());
        let (tx, _rx) = mpsc::channel(1);
        assert!(
            start_receiver(p.clone(), "0.0.0.0".parse().unwrap(), 0, true, false, tx)
                .await
                .is_err()
        );
        assert!(!p.exists());
        let (tx, _rx) = mpsc::channel(1);
        assert!(
            start_receiver(p.clone(), "127.0.0.1".parse().unwrap(), 0, true, false, tx)
                .await
                .is_err()
        );
        assert!(!p.exists());
        let (tx, _rx) = mpsc::channel(1);
        assert!(
            start_receiver(
                p.clone(),
                "192.168.1.1".parse().unwrap(),
                0,
                false,
                true,
                tx
            )
            .await
            .is_err()
        );
        assert!(!p.exists());
    }

    struct FixtureGate;
    impl ArchiveWriteGate for FixtureGate {
        fn recover_exclusive(
            &self,
            job: Box<dyn FnOnce() -> Result<(), String> + Send>,
        ) -> Result<(), String> {
            job()
        }
        fn write_exclusive(
            &self,
            job: Box<dyn FnOnce() -> Result<Received, String> + Send>,
        ) -> Result<Received, String> {
            job()
        }
    }
    async fn offer(
        tx: &mpsc::Sender<ServerEventV2>,
        session: &str,
        file: &FileDto,
        info: &RegisterDtoV2,
        ip: PeerIp,
    ) -> oneshot::Receiver<PrepareUploadDecisionV2> {
        let (decision_tx, rx) = oneshot::channel();
        tx.send(ServerEventV2::PrepareUpload {
            session_id: session.into(),
            ip,
            info: info.clone(),
            sender_fingerprint: Some("A".repeat(64)),
            pin_verified: true,
            files: HashMap::from([(file.id.clone(), file.clone())]),
            decision_tx,
        })
        .await
        .unwrap();
        rx
    }
    async fn upload(
        tx: &mpsc::Sender<ServerEventV2>,
        session: &str,
        file: &FileDto,
    ) -> FileUploadTarget {
        let (target_tx, target_rx) = oneshot::channel();
        tx.send(ServerEventV2::FileUpload {
            session_id: session.into(),
            file_id: file.id.clone(),
            file: file.clone(),
            target_tx,
        })
        .await
        .unwrap();
        target_rx.await.unwrap()
    }
    #[tokio::test]
    async fn expired_offer_window_drains_approved_transfer_into_exact_managed_metadata() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let meta = ifoto_core::metadata::prepare_local_metadata(root.path(), data.path()).unwrap();
        let window = Arc::new(OfferWindow::new(
            Duration::from_secs(1),
            Duration::from_secs(3),
        ));
        let (stop, gate) = (Arc::new(AtomicBool::new(false)), Arc::new(FixtureGate));
        let (tx, rx) = mpsc::channel(8);
        let (offer_tx, mut offers) = mpsc::channel(1);
        let worker = tokio::spawn(run(
            root.path().to_path_buf(),
            Some(meta.clone()),
            rx,
            offer_tx,
            stop.clone(),
            gate,
            window.clone(),
        ));
        let (f, info, ip) = fixture();
        let decision = offer(&tx, "keep", &f, &info, ip).await;
        let pending = offers.recv().await.unwrap();
        pending.approve.send(HashSet::from([f.id.clone()])).unwrap();
        assert!(matches!(
            decision.await.unwrap(),
            PrepareUploadDecisionV2::Accept(_)
        ));
        let FileUploadTarget::Stream {
            binary_tx,
            result_rx,
        } = upload(&tx, "keep", &f).await
        else {
            panic!("stream target expected")
        };
        binary_tx.send(Bytes::from_static(b"\xff\xd8")).await.unwrap();
        tokio::time::sleep(
            window.deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(30),
        )
        .await;
        assert!(!window.accepting() && window.active.load(Ordering::Acquire));
        assert!(matches!(
            offer(&tx, "new", &f, &info, ip).await.await.unwrap(),
            PrepareUploadDecisionV2::Decline
        ));
        binary_tx.send(Bytes::from_static(b"\xfflo")).await.unwrap();
        drop(binary_tx);
        assert!(result_rx.await.unwrap().is_ok());
        assert!(!worker.is_finished(), "must wait for upstream SessionEnd");
        tx.send(ServerEventV2::SessionEnd {
            session_id: "keep".into(),
            reason: SessionEndReasonV2::Finished,
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!worker.is_finished(), "final HTTP acknowledgement grace");
        tokio::time::timeout(Duration::from_secs(4), worker)
            .await
            .unwrap()
            .unwrap();
        assert!(!root.path().join(".ifoto").exists());
        let (_, cat, jobs) = open_archive(root.path(), Some(&meta)).unwrap();
        assert_eq!(cat.library().unwrap().len(), 1);
        assert_eq!(jobs.recent(1).unwrap()[0].state, "done");
        assert!(!window.active.load(Ordering::Acquire));
    }
    #[tokio::test]
    async fn pending_abort_and_manual_stop_cancel_without_publishing_partial() {
        let root = tempfile::tempdir().unwrap();
        let window = Arc::new(OfferWindow::new(
            Duration::from_secs(10),
            Duration::from_secs(3),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel(8);
        let (offer_tx, mut offers) = mpsc::channel(1);
        let worker = tokio::spawn(run(
            root.path().to_path_buf(),
            None,
            rx,
            offer_tx,
            stop.clone(),
            Arc::new(FixtureGate),
            window.clone(),
        ));
        let (f, info, ip) = fixture();
        let decision = offer(&tx, "abort", &f, &info, ip).await;
        let p = offers.recv().await.unwrap();
        drop(decision);
        tokio::time::timeout(Duration::from_secs(1), async {
            while !p.approve.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await
            }
        })
        .await
        .unwrap();
        assert!(p.approve.send(HashSet::from([f.id.clone()])).is_err());
        let decision = offer(&tx, "allowed", &f, &info, ip).await;
        offers
            .recv()
            .await
            .unwrap()
            .approve
            .send(HashSet::from([f.id.clone()]))
            .unwrap();
        assert!(matches!(
            decision.await.unwrap(),
            PrepareUploadDecisionV2::Accept(_)
        ));
        let FileUploadTarget::Stream {
            binary_tx,
            result_rx,
        } = upload(&tx, "allowed", &f).await
        else {
            panic!("stream target expected")
        };
        binary_tx.send(Bytes::from_static(b"\xff\xd8")).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        stop.store(true, Ordering::Release);
        assert!(
            tokio::time::timeout(Duration::from_secs(3), result_rx)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        drop(binary_tx);
        tokio::time::timeout(Duration::from_secs(3), worker)
            .await
            .unwrap()
            .unwrap();
        let (_, cat, jobs) = open_archive(root.path(), None).unwrap();
        assert!(cat.library().unwrap().is_empty());
        assert!(jobs.recent(10).unwrap().iter().all(|j| j.state != "done"));
    }
    #[tokio::test]
    async fn approved_but_idle_session_expires_and_does_not_hold_listener() {
        let root = tempfile::tempdir().unwrap();
        let window = Arc::new(OfferWindow::new(
            Duration::from_millis(500),
            Duration::from_millis(150),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel(8);
        let (offer_tx, mut offers) = mpsc::channel(1);
        let worker = tokio::spawn(run(
            root.path().to_path_buf(),
            None,
            rx,
            offer_tx,
            stop,
            Arc::new(FixtureGate),
            window.clone(),
        ));
        let (f, info, ip) = fixture();
        let decision = offer(&tx, "idle", &f, &info, ip).await;
        offers
            .recv()
            .await
            .unwrap()
            .approve
            .send(HashSet::from([f.id.clone()]))
            .unwrap();
        assert!(matches!(
            decision.await.unwrap(),
            PrepareUploadDecisionV2::Accept(_)
        ));
        tokio::time::timeout(Duration::from_secs(3), worker)
            .await
            .unwrap()
            .unwrap();
        assert!(!window.active.load(Ordering::Acquire));
        assert!(!root.path().join(".ifoto").exists());
    }
}
