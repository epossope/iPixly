//! Local, explicit one-device/one-archive grants for future Apple auto-import.
//! The physical directory handle protects against drive-letter reuse and folder
//! replacement. Raw pairing secrets are never saved here; USB/LAN share one
//! canonical source identity. This is not a background scheduler by itself.
use crate::{catalog::Catalog, jobs::JobManager};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
};

pub const APPLE_SOURCE: &str = "apple_usb";
pub type Result<T> = std::result::Result<T, &'static str>;

/// Only trusted backend enrollment may construct this value. Never expose its
/// fields through webview IPC or Debug/log output.
#[derive(Clone)]
pub struct Enrollment {
    id: String,
    pin: [u8; 32],
    service: String,
}
impl Enrollment {
    pub fn from_verified_usb(id: &str, pin: [u8; 32], bonjour: &str) -> Result<Self> {
        let service = bonjour.trim_end_matches('.').to_ascii_lowercase();
        if id.is_empty()
            || id.len() > 100
            || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            || !id.bytes().any(|b| b.is_ascii_hexdigit())
            || pin == [0; 32]
            || service.len() > 512
            || !service.is_ascii()
            || !service.ends_with("._apple-mobdev2._tcp.local")
            || service.contains(char::is_whitespace)
        {
            return Err("invalid_apple_enrollment");
        }
        Ok(Self {
            id: id.to_owned(),
            pin,
            service,
        })
    }
    pub fn device_id(&self) -> &str {
        &self.id
    }
    pub fn certificate_pin(&self) -> [u8; 32] {
        self.pin
    }
    pub fn bonjour_service(&self) -> &str {
        &self.service
    }
    fn key(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"iPixly Apple device v1\0");
        h.update(self.id.to_ascii_lowercase().as_bytes());
        h.finalize().into()
    }
}

/// Keep this guard alive throughout an authorized operation, not just while
/// inspecting the path. No FILE_SHARE_DELETE on Windows.
pub struct ArchiveGuard {
    root: PathBuf,
    identity: [u8; 32],
    _directory: File,
}
impl ArchiveGuard {
    pub fn open(root: &Path) -> Result<Self> {
        let canonical = root.canonicalize().map_err(|_| "archive_unavailable")?;
        if canonical.to_str().is_none() {
            return Err("archive_path_unsupported");
        }
        let directory = open_directory(&canonical)?;
        let identity = directory_identity(&directory)?;
        // If a different directory was substituted between resolution and open,
        // reject rather than trusting the old path string.
        let check = open_directory(&canonical)?;
        if directory_identity(&check)? != identity {
            return Err("archive_identity_changed");
        }
        Ok(Self {
            root: canonical,
            identity,
            _directory: directory,
        })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    #[cfg(feature = "experimental-resume-staging")]
    pub(crate) fn resume_identity(&self)->Result<[u8;32]>{self.current()?; self.validate_destination()?; Ok(self.identity)}
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn cloud_selection_token(&self)->Result<[u8;32]>{
        self.current()?;self.validate_destination()?;
        let mut h=Sha256::new();h.update(b"iPixly cloud UI selection v1");h.update(self.identity);
        Ok(h.finalize().into())
    }
    /// Persist only a domain-specific commitment to the approved physical root.
    pub fn manual_archive_token(&self) -> Result<[u8; 32]> {
        self.current()?;
        self.validate_destination()?;
        let mut digest = Sha256::new();
        digest.update(b"iPixly manual archive v1");
        digest.update(self.identity);
        Ok(digest.finalize().into())
    }

    /// Compare held physical roots without exposing the private directory ID.
    /// Both directory identities are rechecked; aliases never confer a new grant.
    pub fn same_physical_root(&self,other:&ArchiveGuard)->bool{
        self.root==other.root&&self.identity==other.identity&&self.current().is_ok()&&other.current().is_ok()
    }
    fn validate_destination(&self) -> Result<()> {
        let dest = self.dest();
        match std::fs::symlink_metadata(&dest) {
            Ok(m) => {
                if !m.is_dir() || m.file_type().is_symlink() {
                    return Err("archive_destination_unsafe");
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if m.file_attributes() & 0x400 != 0 {
                        return Err("archive_destination_unsafe");
                    }
                }
                let canonical = dest
                    .canonicalize()
                    .map_err(|_| "archive_destination_unsafe")?;
                // Path comparison accepts case aliases only, never another root.
                if canonical.parent() != Some(self.root.as_path()) {
                    return Err("archive_destination_unsafe");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("archive_destination_unsafe"),
        }
        Ok(())
    }
    fn current(&self) -> Result<()> {
        let now = open_directory(&self.root)?;
        if directory_identity(&now)? != self.identity {
            return Err("archive_identity_changed");
        }
        Ok(())
    }
    /// Complete managed-destination metadata census used only to disprove
    /// missing-history guesses. No pixel/byte reads; no reparse traversal. A
    /// directory handle is held before reading each child; fail on any mismatch.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_inventory_matches(&self,expected:&std::collections::BTreeSet<(String,u64)>)->bool{
        use std::{collections::BTreeSet,time::{Instant,Duration}};
        fn walk(root:&Path,dir:&Path,depth:usize,seen:&mut BTreeSet<(String,u64)>,count:&mut usize,deadline:Instant)->Option<()>{
            if depth>24||Instant::now()>=deadline{return None}
            let _guard=open_directory(dir).ok()?;
            for entry in std::fs::read_dir(dir).ok()?{
                *count+=1;if *count>100000||Instant::now()>=deadline{return None}
                let entry=entry.ok()?;let path=entry.path();let m=std::fs::symlink_metadata(&path).ok()?;
                if m.file_type().is_symlink(){return None}
                #[cfg(windows)]{use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return None}}
                if m.is_dir(){walk(root,&path,depth+1,seen,count,deadline)?;}else if m.is_file(){
                    let rel=path.strip_prefix(root).ok()?.iter().map(|v|v.to_str()).collect::<Option<Vec<_>>>()?.join("/");
                    if rel.len()>4096||!seen.insert((rel,m.len())){return None}
                }else{return None}
            }
            Some(())
        }
        if self.current().is_err()||self.validate_destination().is_err(){return false}
        let dest=self.dest();let mut seen=BTreeSet::new();let mut count=0;
        match std::fs::symlink_metadata(&dest){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>expected.is_empty()&&self.current().is_ok(),
            Ok(_)=>walk(self.root(),&dest,0,&mut seen,&mut count,Instant::now()+Duration::from_secs(3)).is_some()&&seen==*expected&&self.current().is_ok(),
            _=>false,
        }
    }
    fn dest(&self) -> PathBuf {
        self.root.join("imported")
    }
}
#[cfg(windows)]
fn open_directory(path: &Path) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let f = OpenOptions::new()
        .access_mode(0x80)
        .share_mode(0x3)
        .custom_flags(0x02000000 | 0x00200000)
        .open(path)
        .map_err(|_| "archive_directory_open_failed")?;
    let info = f
        .metadata()
        .map_err(|_| "archive_directory_metadata_failed")?;
    if !info.is_dir() || info.file_attributes() & 0x400 != 0 {
        return Err("archive_reparse_or_non_directory");
    }
    Ok(f)
}
#[cfg(windows)]
fn directory_identity(file: &File) -> Result<[u8; 32]> {
    use std::{ffi::c_void, os::windows::io::AsRawHandle};
    #[repr(C)]
    struct FileIdInfo {
        volume: u64,
        id: [u8; 16],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            h: *mut c_void,
            class: i32,
            info: *mut c_void,
            bytes: u32,
        ) -> i32;
    }
    let mut i = FileIdInfo {
        volume: 0,
        id: [0; 16],
    };
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18,
            (&mut i as *mut FileIdInfo).cast(),
            std::mem::size_of::<FileIdInfo>() as u32,
        )
    } == 0
        || i.volume == 0
        || i.id == [0; 16]
    {
        return Err("archive_physical_id_unavailable");
    }
    let mut h = Sha256::new();
    h.update(b"iPixly archive directory win v1\0");
    h.update(i.volume.to_le_bytes());
    h.update(i.id);
    Ok(h.finalize().into())
}
#[cfg(unix)]
fn open_directory(path: &Path) -> Result<File> {
    if std::fs::symlink_metadata(path)
        .map_err(|_| "archive_unavailable")?
        .file_type()
        .is_symlink()
    {
        return Err("archive_reparse_or_non_directory");
    }
    let f = File::open(path).map_err(|_| "archive_directory_open_failed")?;
    if !f
        .metadata()
        .map_err(|_| "archive_directory_metadata_failed")?
        .is_dir()
    {
        return Err("archive_reparse_or_non_directory");
    }
    Ok(f)
}
#[cfg(unix)]
fn directory_identity(file: &File) -> Result<[u8; 32]> {
    use std::os::unix::fs::MetadataExt;
    let m = file
        .metadata()
        .map_err(|_| "archive_directory_metadata_failed")?;
    let mut h = Sha256::new();
    h.update(b"iPixly archive directory unix v1\0");
    h.update(m.dev().to_le_bytes());
    h.update(m.ino().to_le_bytes());
    Ok(h.finalize().into())
}
fn overlap(a: &Path, b: &Path) -> bool {
    // Conservative on Windows and Linux: do not allow nested *output* trees.
    // J:\Imported and J:\PhoneB\Imported are disjoint even though the
    // archive roots themselves are nested.
    let a: Vec<_> = a
        .components()
        .map(|p| p.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let b: Vec<_> = b
        .components()
        .map(|p| p.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    a.starts_with(&b) || b.starts_with(&a)
}
fn check_archive_clean(
    catalog: &Catalog,
    jobs: &JobManager,
    enrollment: &Enrollment,
) -> Result<()> {
    if catalog
        .has_foreign_apple_device(enrollment.device_id())
        .map_err(|_| "archive_catalog_unavailable")?
        || jobs
            .has_foreign_apple_device(enrollment.device_id())
            .map_err(|_| "archive_queue_unavailable")?
    {
        return Err("archive_contains_another_apple_device");
    }
    Ok(())
}
struct Row {
    device: Enrollment,
    archive_id: Vec<u8>,
    archive_path: String,
    dest_path: String,
    enabled: bool,
}
fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let pin: Vec<u8> = r.get(1)?;
    let pin: [u8; 32] = pin.try_into().map_err(|_| rusqlite::Error::InvalidQuery)?;
    let id: String = r.get(0)?;
    let service: String = r.get(2)?;
    let device = Enrollment::from_verified_usb(&id, pin, &service)
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(Row {
        device,
        archive_id: r.get(3)?,
        archive_path: r.get(4)?,
        dest_path: r.get(5)?,
        enabled: r.get(6)?,
    })
}
const ROWS: &str = "SELECT device_id,certificate_pin,bonjour_service,archive_id,archive_path,dest_path,enabled FROM apple_archive_binding";
/// Registry lives in the application-owned data directory, never in a media
/// folder. Explicit enrollment only; default empty and no scheduler.
#[derive(Clone)]
pub struct BindingRecord {
    pub queue_control: String,
    pub token: String,
    pub device: Enrollment,
    pub archive: PathBuf,
    pub enabled: bool,
    pub label: String,
    pub network_key: Option<[u8; 32]>,
    pub last_sync: Option<String>,
}
#[cfg(feature="experimental-cloud-ingestion")]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CloudOwnershipStatus{Unbound,Active,Disconnected}
#[cfg(feature="experimental-cloud-ingestion")]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct CloudPreferences{pub auto_enabled:bool,pub paused:bool}
#[cfg(feature="experimental-cloud-ingestion")]
#[derive(Clone,Copy,PartialEq,Eq)]
struct CloudOwnerState{epoch:u64,active:bool,preferences:CloudPreferences}
pub struct Registry {
    db: Connection,
}
impl Registry {
    pub fn open(path: &Path) -> Result<Self> {
        let parent = path.parent().ok_or("binding_store_unavailable")?;
        if !parent.is_dir()
            || path.file_name().and_then(|s| s.to_str()) != Some("apple-archive-bindings.db")
        {
            return Err("binding_store_unavailable");
        }
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let p = parent.join(format!("apple-archive-bindings.db{suffix}"));
            match std::fs::symlink_metadata(&p) {
                Ok(m) => {
                    if !m.is_file() || m.file_type().is_symlink() {
                        return Err("binding_store_unsafe");
                    }
                    #[cfg(windows)]
                    {
                        use std::os::windows::fs::MetadataExt;
                        if m.file_attributes() & 0x400 != 0 {
                            return Err("binding_store_unsafe");
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("binding_store_unavailable"),
            }
        }
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| "binding_store_unavailable")?;
        db.busy_timeout(std::time::Duration::from_secs(3))
            .map_err(|_| "binding_store_unavailable")?;
        let schema: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|_| "binding_store_unavailable")?;
        if schema > 7 {
            return Err("binding_store_newer_version");
        }
        if schema == 0 {
            db.execute_batch("BEGIN IMMEDIATE; CREATE TABLE IF NOT EXISTS apple_archive_binding(device_key BLOB PRIMARY KEY CHECK(length(device_key)=32),device_id TEXT NOT NULL,certificate_pin BLOB NOT NULL CHECK(length(certificate_pin)=32),bonjour_service TEXT NOT NULL,archive_id BLOB NOT NULL UNIQUE CHECK(length(archive_id)=32),archive_path TEXT NOT NULL,dest_path TEXT NOT NULL,enabled INTEGER NOT NULL CHECK(enabled IN (0,1)));PRAGMA user_version=1;COMMIT;").map_err(|_|"binding_store_unavailable")?;
        }
        if schema < 2 {
            db.execute_batch("BEGIN IMMEDIATE; ALTER TABLE apple_archive_binding ADD COLUMN label TEXT NOT NULL DEFAULT 'iPhone'; ALTER TABLE apple_archive_binding ADD COLUMN network_key BLOB CHECK(network_key IS NULL OR length(network_key)=32); PRAGMA user_version=2; COMMIT;").map_err(|_|"binding_store_unavailable")?;
        }
        if schema < 3 {
            db.execute_batch("BEGIN IMMEDIATE; ALTER TABLE apple_archive_binding ADD COLUMN last_sync TEXT; PRAGMA user_version=3; COMMIT;").map_err(|_|"binding_store_unavailable")?;
        }
        if schema < 4 {
            db.execute_batch("BEGIN IMMEDIATE; ALTER TABLE apple_archive_binding ADD COLUMN scan_epoch INTEGER NOT NULL DEFAULT 0 CHECK(scan_epoch>=0); PRAGMA user_version=4; COMMIT;").map_err(|_|"binding_store_unavailable")?;
        }
        if schema < 5 {
            db.execute_batch("BEGIN IMMEDIATE; ALTER TABLE apple_archive_binding ADD COLUMN queue_control TEXT NOT NULL DEFAULT 'running' CHECK(queue_control IN ('running','paused','cancelled')); PRAGMA user_version=5; COMMIT;").map_err(|_|"binding_store_unavailable")?;
        }
        if schema < 6 {
            // Additive one-way migration: existing phone rows/settings untouched.
            // Old clients refuse this schema instead of bypassing ownership.
            db.execute_batch("BEGIN IMMEDIATE; CREATE TABLE cloud_archive_ownership(
                archive_id BLOB PRIMARY KEY CHECK(length(archive_id)=32),
                archive_path TEXT NOT NULL,dest_path TEXT NOT NULL,
                owner_key TEXT NOT NULL CHECK(length(owner_key)=64),
                device_key BLOB CHECK(device_key IS NULL OR length(device_key)=32),
                epoch INTEGER NOT NULL CHECK(epoch>0));
                PRAGMA user_version=6;COMMIT;").map_err(|_|"binding_store_unavailable")?;
        }
        if schema < 7 {
            // Disconnect is a durable inactive tombstone, not owner deletion.
            db.execute_batch("BEGIN IMMEDIATE;
                ALTER TABLE cloud_archive_ownership ADD COLUMN active INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0,1));
                ALTER TABLE cloud_archive_ownership ADD COLUMN auto_enabled INTEGER NOT NULL DEFAULT 1 CHECK(auto_enabled IN (0,1));
                ALTER TABLE cloud_archive_ownership ADD COLUMN paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0,1));
                ALTER TABLE cloud_archive_ownership ADD COLUMN account_key BLOB CHECK(account_key IS NULL OR length(account_key)=32);
                ALTER TABLE cloud_archive_ownership ADD COLUMN library_key BLOB CHECK(library_key IS NULL OR length(library_key)=32);
                ALTER TABLE cloud_archive_ownership ADD COLUMN zone_key BLOB CHECK(zone_key IS NULL OR length(zone_key)=32);
                ALTER TABLE cloud_archive_ownership ADD COLUMN session_epoch INTEGER NOT NULL DEFAULT 1 CHECK(session_epoch>0);
                PRAGMA user_version=7;COMMIT;").map_err(|_|"binding_store_unavailable")?;
        }
        Ok(Self { db })
    }
    /// Existing authoritative Registry only, no schema creation/migration.
    /// Intended for disabled native owner-scope revalidation, not enrollment.
    #[cfg(feature="experimental-cloud-owner-dialog")]
    pub fn open_owner_readonly(path:&Path)->Result<Self>{
        let parent=path.parent().ok_or("binding_store_unavailable")?;
        if path.file_name().and_then(|s|s.to_str())!=Some("apple-archive-bindings.db"){return Err("binding_store_unavailable")}
        let _parent=open_directory(parent)?;
        for suffix in ["","-journal","-wal","-shm"]{
            let p=parent.join(format!("apple-archive-bindings.db{suffix}"));
            match std::fs::symlink_metadata(&p){
                Ok(m)=>{
                    if !m.is_file()||m.file_type().is_symlink(){return Err("binding_store_unsafe")}
                    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return Err("binding_store_unsafe")}}
                }
                Err(e) if e.kind()==std::io::ErrorKind::NotFound&&!suffix.is_empty()=>{},
                Err(_)=>return Err("binding_store_unavailable"),
            }
        }
        let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|_|"binding_store_unavailable")?;
        db.busy_timeout(std::time::Duration::from_secs(3)).map_err(|_|"binding_store_unavailable")?;
        let schema:i64=db.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if !(5..=7).contains(&schema){return Err("binding_store_unavailable")}
        Ok(Self{db})
    }
    /// For explicit native UI enrollment only. No real account secret or
    /// pairing private key is persisted. Network identity is a local hash of
    /// the verified physical adapter and Windows network profile.
    pub fn bind_named(
        &mut self,
        device: &Enrollment,
        archive: &ArchiveGuard,
        catalog: &Catalog,
        jobs: &JobManager,
        label: &str,
        network_key: [u8; 32],
    ) -> Result<()> {
        let label = label.trim();
        if label.is_empty()
            || label.chars().count() > 80
            || label.chars().any(char::is_control)
            || network_key == [0; 32]
        {
            return Err("invalid_device_label_or_network");
        }
        self.bind_inner(device, archive, catalog, jobs, Some((label, network_key)))
    }
    pub fn bind(
        &mut self,
        device: &Enrollment,
        archive: &ArchiveGuard,
        catalog: &Catalog,
        jobs: &JobManager,
    ) -> Result<()> {
        self.bind_inner(device, archive, catalog, jobs, None)
    }
    fn bind_inner(
        &mut self,
        device: &Enrollment,
        archive: &ArchiveGuard,
        catalog: &Catalog,
        jobs: &JobManager,
        named: Option<(&str, [u8; 32])>,
    ) -> Result<()> {
        archive.current()?;
        archive.validate_destination()?;
        check_archive_clean(catalog, jobs, device)?;
        let root = archive.root().to_str().ok_or("archive_path_unsupported")?;
        let dest = archive.dest();
        let dest_str = dest.to_str().ok_or("archive_path_unsupported")?;
        let key = device.key();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "binding_store_unavailable")?;
        // Even a default build must respect durable standalone ownership.
        // The check is inside the same write transaction as ordinary binding.
        Self::cloud_check_phone_overlap(&tx,archive,&key)?;
        let existing = tx
            .query_row(
                &format!("{ROWS} WHERE device_key=?1"),
                params![key.as_slice()],
                row,
            )
            .optional()
            .map_err(|_| "binding_store_unavailable")?;
        if let Some(e) = existing {
            if e.device.id != device.id
                || e.device.pin != device.pin
                || e.device.service != device.service
            {
                return Err("device_trust_changed_reenrollment_required");
            }
            if e.archive_id != archive.identity || e.archive_path != root {
                return Err("device_already_bound_to_other_archive");
            }
            tx.execute(
                "UPDATE apple_archive_binding SET enabled=1,scan_epoch=scan_epoch+1 WHERE device_key=?1",
                params![key.as_slice()],
            )
            .map_err(|_| "binding_store_unavailable")?;
        } else {
            let mut q = tx.prepare(ROWS).map_err(|_| "binding_store_unavailable")?;
            let mut rows = q.query([]).map_err(|_| "binding_store_unavailable")?;
            while let Some(r) = rows.next().map_err(|_| "binding_store_unavailable")? {
                let e = row(r).map_err(|_| "binding_store_unavailable")?;
                if e.archive_id == archive.identity || overlap(Path::new(&e.dest_path), &dest) {
                    return Err("archive_reserved_for_other_device");
                }
            }
            drop(rows);
            drop(q);
            tx.execute("INSERT INTO apple_archive_binding(device_key,device_id,certificate_pin,bonjour_service,archive_id,archive_path,dest_path,enabled) VALUES(?1,?2,?3,?4,?5,?6,?7,1)",params![key.as_slice(),&device.id,device.pin.as_slice(),&device.service,archive.identity.as_slice(),root,dest_str]).map_err(|_|"binding_store_unavailable")?;
        }
        if let Some((label, network_key)) = named {
            tx.execute(
                "UPDATE apple_archive_binding SET label=?2,network_key=?3 WHERE device_key=?1",
                params![key.as_slice(), label, network_key.as_slice()],
            )
            .map_err(|_| "binding_store_unavailable")?;
        }
        tx.commit().map_err(|_| "binding_store_unavailable")?;
        Ok(())
    }
    /// Explicit authenticated USB repair; only the locator and cursor epoch change.
    pub fn refresh_bonjour(&mut self, previous:&BindingRecord, verified:&Enrollment,
        archive:&ArchiveGuard, catalog:&Catalog, jobs:&JobManager, network:[u8;32]) -> Result<bool> {
        archive.current()?;
        archive.validate_destination()?;
        let old=&previous.device;
        if old.id!=verified.id || old.pin!=verified.pin || previous.network_key!=Some(network) || network==[0;32] {
            return Err("device_trust_changed_reenrollment_required");
        }
        let root=archive.root().to_str().ok_or("archive_path_unsupported")?;
        let dest=archive.dest();
        let dest_str=dest.to_str().ok_or("archive_path_unsupported")?;
        if previous.archive != archive.root(){return Err("device_already_bound_to_other_archive")}
        check_archive_clean(catalog,jobs,verified)?;
        let key=old.key();
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_|"binding_store_unavailable")?;
        let current=tx.query_row(&format!("{ROWS} WHERE device_key=?1"),params![key.as_slice()],row)
            .optional().map_err(|_|"binding_store_unavailable")?.ok_or("device_not_enrolled")?;
        if current.device.id!=old.id || current.device.pin!=old.pin || current.device.service!=old.service
            || current.archive_id!=archive.identity || current.archive_path!=root || current.dest_path!=dest_str {
            return Err("device_trust_changed_reenrollment_required");
        }
        let current_net:Option<Vec<u8>>=tx.query_row("SELECT network_key FROM apple_archive_binding WHERE device_key=?1",
            params![key.as_slice()],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if current_net.as_deref()!=Some(network.as_slice()){return Err("device_trust_changed_reenrollment_required")}
        let conflict:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM apple_archive_binding WHERE device_key<>?1 AND bonjour_service=?2 COLLATE NOCASE)",
            params![key.as_slice(),&verified.service],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if conflict{return Err("device_trust_changed_reenrollment_required")}
        let changed=old.service!=verified.service;
        if changed {
            let n=tx.execute("UPDATE apple_archive_binding SET bonjour_service=?2,scan_epoch=scan_epoch+1 WHERE device_key=?1 AND scan_epoch>=0 AND scan_epoch<9223372036854775807",
                params![key.as_slice(),&verified.service]).map_err(|_|"binding_store_unavailable")?;
            if n!=1{return Err("binding_store_unavailable")}
        }
        tx.commit().map_err(|_|"binding_store_unavailable")?;
        Ok(changed)
    }
    /// Backend-only cards. Export only token/label/archive/enabled to IPC;
    /// the device identity, certificate pin and network key stay native.
    pub fn records(&self) -> Result<Vec<BindingRecord>> {
        let mut q=self.db.prepare("SELECT device_id,certificate_pin,bonjour_service,archive_id,archive_path,dest_path,enabled,label,network_key,device_key,last_sync,queue_control FROM apple_archive_binding ORDER BY label,device_key").map_err(|_|"binding_store_unavailable")?;
        let rows = q
            .query_map([], |r| {
                let row = row(r)?;
                let key: Vec<u8> = r.get(9)?;
                if key.as_slice() != row.device.key().as_slice() {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                let pin: Option<Vec<u8>> = r.get(8)?;
                let network_key = pin
                    .map(|v| v.try_into().map_err(|_| rusqlite::Error::InvalidQuery))
                    .transpose()?;
                let label: String = r.get(7)?;
                if label.is_empty()
                    || label.chars().count() > 80
                    || label.chars().any(char::is_control)
                {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                Ok(BindingRecord {
                    token: key.iter().map(|b| format!("{b:02x}")).collect(),
                    device: row.device,
                    archive: PathBuf::from(row.archive_path),
                    enabled: row.enabled,
                    label,
                    network_key,
                    last_sync: r.get(10)?,
                    queue_control: r.get(11)?,
                })
            })
            .map_err(|_| "binding_store_unavailable")?;
        rows.map(|r| r.map_err(|_| "binding_store_unavailable"))
            .collect()
    }
    /// Resolve the exact persisted physical phone relationship without opening
    /// other archive paths or probing the phone/network. A vanished/conflicting
    /// linked owner is an error, never a new standalone-cloud authorization.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn cloud_phone_binding(&self,archive:&ArchiveGuard)->Result<Option<BindingRecord>>{
        archive.current()?;archive.validate_destination()?;
        let root=archive.root().to_str().ok_or("archive_path_unsupported")?;
        let mut q=self.db.prepare(ROWS).map_err(|_|"binding_store_unavailable")?;
        let mut rows=q.query([]).map_err(|_|"binding_store_unavailable")?;let mut key=None;
        while let Some(r)=rows.next().map_err(|_|"binding_store_unavailable")?{
            let entry=row(r).map_err(|_|"binding_store_unavailable")?;
            if entry.archive_id==archive.identity||entry.archive_path==root||overlap(Path::new(&entry.dest_path),&archive.dest()){
                if entry.archive_id!=archive.identity||entry.archive_path!=root||key.is_some(){return Err("archive_reserved_for_other_device")}
                key=Some(entry.device.key());
            }
        }
        drop(rows);drop(q);
        let schema:i64=self.db.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if schema>=6{
            // Ownership status separately checks overlap/physical scope. Check
            // its linked key too so loss of a phone record cannot turn the
            // same owner's archive into a seemingly unbound destination.
            let _=self.cloud_owner_state(archive)?;
            let linked:Option<Option<Vec<u8>>>=self.db.query_row("SELECT device_key FROM cloud_archive_ownership WHERE archive_id=?1 AND archive_path=?2",params![archive.identity.as_slice(),root],|r|r.get(0)).optional().map_err(|_|"binding_store_unavailable")?;
            if let Some(owner_key)=linked{if owner_key.as_deref()!=key.as_ref().map(|k|k.as_slice()){return Err("archive_reserved_for_cloud_owner")}}
        }
        let Some(key)=key else{return Ok(None)};
        let token=key.iter().map(|v|format!("{v:02x}")).collect::<String>();
        let mut matches=self.records()?.into_iter().filter(|r|r.token==token&&r.archive==archive.root());
        let record=matches.next().ok_or("device_not_enrolled")?;
        if matches.next().is_some()||record.device.key()!=key{return Err("archive_reserved_for_other_device")}
        Ok(Some(record))
    }
    pub fn mark_synced(&self, token: &str) -> Result<()> {
        let rec = self
            .records()?
            .into_iter()
            .find(|r| r.token == token && r.enabled)
            .ok_or("device_not_enrolled")?;
        let n=self.db.execute("UPDATE apple_archive_binding SET last_sync=strftime('%Y-%m-%dT%H:%M:%SZ','now') WHERE device_key=?1 AND enabled=1",params![rec.device.key().as_slice()]).map_err(|_|"binding_store_unavailable")?;
        if n != 1 {
            return Err("autoimport_disabled");
        };
        Ok(())
    }
    pub fn set_enabled_token(&self, token: &str, enabled: bool) -> Result<()> {
        let rec = self
            .records()?
            .into_iter()
            .find(|r| r.token == token)
            .ok_or("device_not_enrolled")?;
        if enabled && rec.network_key.is_none() {
            return Err("device_trust_changed_reenrollment_required");
        }
        let n = self
            .db
            .execute(
                "UPDATE apple_archive_binding SET scan_epoch=scan_epoch+CASE WHEN enabled<>?2 THEN 1 ELSE 0 END,enabled=?2 WHERE device_key=?1",
                params![rec.device.key().as_slice(), enabled],
            )
            .map_err(|_| "binding_store_unavailable")?;
        if n != 1 {
            return Err("device_not_enrolled");
        };
        Ok(())
    }
    /// Persistent pass hold, independent from enabled enrollment. Cancel
    /// invalidates the saved scan scope, not original bytes or job history.
    pub fn set_queue_control(&self,token:&str,control:&str)->Result<()> {
        if !matches!(control,"running"|"paused"|"cancelled"){return Err("invalid_queue_control")}
        let rec=self.records()?.into_iter().find(|r|r.token==token&&r.enabled).ok_or("device_not_enrolled")?;
        let n=self.db.execute("UPDATE apple_archive_binding SET scan_epoch=scan_epoch+CASE WHEN ?2='cancelled' AND queue_control<>'cancelled' THEN 1 ELSE 0 END,queue_control=?2 WHERE device_key=?1 AND enabled=1",params![rec.device.key().as_slice(),control]).map_err(|_|"binding_store_unavailable")?;
        if n!=1{return Err("device_not_enrolled")} Ok(())
    }
    /// Only active enrolled devices. Used by backend discovery, never serialized.
    pub fn enabled(&self) -> Result<Vec<(Enrollment, PathBuf)>> {
        let mut q = self
            .db
            .prepare(&format!("{ROWS} WHERE enabled=1"))
            .map_err(|_| "binding_store_unavailable")?;
        let rows = q
            .query_map([], row)
            .map_err(|_| "binding_store_unavailable")?;
        rows.map(|r| {
            r.map(|e| (e.device, PathBuf::from(e.archive_path)))
                .map_err(|_| "binding_store_unavailable")
        })
        .collect()
    }
    /// Call again for each auto-enqueue or transfer, under the archive import
    /// gate. A browse/folder switch is not a grant. No auto-remapping.
    pub fn authorize(
        &self,
        device: &Enrollment,
        archive: &ArchiveGuard,
        catalog: &Catalog,
        jobs: &JobManager,
    ) -> Result<()> {
        archive.current()?;
        archive.validate_destination()?;
        let key = device.key();
        Self::cloud_check_phone_overlap(&self.db,archive,&key)?;
        let e = self
            .db
            .query_row(
                &format!("{ROWS} WHERE device_key=?1"),
                params![key.as_slice()],
                row,
            )
            .optional()
            .map_err(|_| "binding_store_unavailable")?
            .ok_or("device_not_enrolled")?;
        if !e.enabled {
            return Err("autoimport_disabled");
        }
        if e.device.id != device.id
            || e.device.pin != device.pin
            || e.device.service != device.service
        {
            return Err("device_trust_changed_reenrollment_required");
        }
        if e.archive_id != archive.identity || Path::new(&e.archive_path) != archive.root() {
            return Err("wrong_archive_for_device");
        }
        check_archive_clean(catalog, jobs, device)
    }
    /// Opaque scope for technical scan cursor only. Never authorizes any
    /// media read by itself. Re-evaluate under the existing writer gate;
    /// explicit enable/disable or re-enrollment invalidates old scopes.
    pub fn scan_scope(&self,device:&Enrollment,archive:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager)->Result<[u8;32]>{
        self.scan_scope_epoch(device,archive,catalog,jobs).map(|(scope,_)|scope)
    }
    fn scan_scope_epoch(&self,device:&Enrollment,archive:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager)->Result<([u8;32],i64)>{
        self.authorize(device,archive,catalog,jobs)?;
        let key=device.key();
        let epoch:i64=self.db.query_row(
            "SELECT scan_epoch FROM apple_archive_binding WHERE device_key=?1 AND device_id=?2 AND certificate_pin=?3 AND bonjour_service=?4 AND archive_id=?5 AND archive_path=?6 AND enabled=1",
            params![key.as_slice(),&device.id,device.pin.as_slice(),&device.service,archive.identity.as_slice(),archive.root().to_str().ok_or("archive_path_unsupported")?],|r|r.get(0)
        ).optional().map_err(|_|"binding_store_unavailable")?.ok_or("autoimport_disabled")?;
        if epoch<0{return Err("binding_store_unavailable")}
        let mut h=Sha256::new();h.update(b"iPixly scan scope v1\0");h.update(key);h.update(archive.identity);h.update(device.pin);h.update(epoch.to_le_bytes());
        Ok((h.finalize().into(),epoch))
    }
    /// Disabled native owner-operation bridge: same checked scan scope plus
    /// exact registry epoch translated to nonzero wire epoch (`scan_epoch+1`).
    /// No authority to sign in to a cloud account or access cloud media.
    #[cfg(feature="experimental-cloud-owner-dialog")]
    pub fn owner_operation_scope(&self,device:&Enrollment,archive:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager)->Result<([u8;32],u64)>{
        let (scope,epoch)=self.scan_scope_epoch(device,archive,catalog,jobs)?;
        Ok((scope,(epoch as u64)+1))
    }
    /// Cloud owner authority is separate from USB/Wi-Fi autoimport lane
    /// toggles, pause and transient scan epochs. Exact physical enrollment
    /// trust and cloud owner epoch remain required for every operation.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn cloud_linked_scope(&self,device:&Enrollment,archive:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager)
        ->Result<([u8;32],u64)>{
        archive.current()?;archive.validate_destination()?;
        let key=device.key();
        Self::cloud_check_phone_overlap(&self.db,archive,&key)?;
        let e=self.db.query_row(&format!("{ROWS} WHERE device_key=?1"),[key.as_slice()],row)
            .optional().map_err(|_|"binding_store_unavailable")?.ok_or("device_not_enrolled")?;
        if e.device.id!=device.id||e.device.pin!=device.pin||e.device.service!=device.service
            ||e.archive_id!=archive.identity||Path::new(&e.archive_path)!=archive.root(){
            return Err("device_trust_changed_reenrollment_required")
        }
        check_archive_clean(catalog,jobs,device)?;
        let epoch=self.cloud_owner_state(archive)?.map(|s|s.epoch).unwrap_or(1);
        let mut h=Sha256::new();h.update(b"iPixly cloud linked operation v1");
        h.update(key);h.update(archive.identity);h.update(device.pin);h.update(device.service.as_bytes());h.update(epoch.to_le_bytes());
        Ok((h.finalize().into(),epoch))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_ingest_scope(&self,device:&Enrollment,archive:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager)->Result<([u8;32],u64)>{
        let (_,epoch)=self.cloud_linked_scope(device,archive,catalog,jobs)?;
        Ok((archive.identity,epoch))
    }
    // This default-build guard is deliberately not feature gated: disabled
    // cloud functionality must not allow a second owner of its archive.
    fn cloud_check_phone_overlap(db:&Connection,archive:&ArchiveGuard,device_key:&[u8;32])->Result<()>{
        let schema:i64=db.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if schema==5{return Ok(())} // older read-only registry, no ledger exists

        let mut q=db.prepare("SELECT archive_id,dest_path,device_key FROM cloud_archive_ownership")
            .map_err(|_|"binding_store_unavailable")?;
        let mut rows=q.query([]).map_err(|_|"binding_store_unavailable")?;
        while let Some(r)=rows.next().map_err(|_|"binding_store_unavailable")?{
            let id:Vec<u8>=r.get(0).map_err(|_|"binding_store_unavailable")?;
            let dest:String=r.get(1).map_err(|_|"binding_store_unavailable")?;
            let phone:Option<Vec<u8>>=r.get(2).map_err(|_|"binding_store_unavailable")?;
            if id==archive.identity||overlap(Path::new(&dest),&archive.dest()){
                if id!=archive.identity||phone.as_deref()!=Some(device_key.as_slice()){
                    return Err("archive_reserved_for_cloud_owner")
                }
            }
        }
        Ok(())
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    fn cloud_check_owner(db:&Connection,archive:&ArchiveGuard,owner:&str,phone:Option<&Enrollment>)
        ->Result<Option<CloudOwnerState>>{
        if owner.len()!=64||!owner.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){
            return Err("invalid_cloud_owner")
        }
        let key=phone.map(|d|d.key());
        let dest=archive.dest();
        let mut q=db.prepare(ROWS).map_err(|_|"binding_store_unavailable")?;
        let mut rows=q.query([]).map_err(|_|"binding_store_unavailable")?;
        let mut matched=false;
        while let Some(r)=rows.next().map_err(|_|"binding_store_unavailable")?{
            let entry=row(r).map_err(|_|"binding_store_unavailable")?;
            if entry.archive_id==archive.identity||overlap(Path::new(&entry.dest_path),&dest){
                if entry.archive_id!=archive.identity||entry.archive_path!=archive.root().to_str().ok_or("archive_path_unsupported")?
                    ||key!=Some(entry.device.key()) {return Err("archive_reserved_for_other_device")}
                matched=true;
            }
        }
        drop(rows);drop(q);
        if phone.is_some()&&!matched{return Err("device_not_enrolled")}
        let mut q=db.prepare("SELECT archive_id,archive_path,dest_path,owner_key,device_key,epoch,active,auto_enabled,paused FROM cloud_archive_ownership")
            .map_err(|_|"binding_store_unavailable")?;
        let mut rows=q.query([]).map_err(|_|"binding_store_unavailable")?;
        let mut prior=None;
        while let Some(r)=rows.next().map_err(|_|"binding_store_unavailable")?{
            let id:Vec<u8>=r.get(0).map_err(|_|"binding_store_unavailable")?;
            let path:String=r.get(1).map_err(|_|"binding_store_unavailable")?;
            let existing_dest:String=r.get(2).map_err(|_|"binding_store_unavailable")?;
            let old_owner:String=r.get(3).map_err(|_|"binding_store_unavailable")?;
            let old_phone:Option<Vec<u8>>=r.get(4).map_err(|_|"binding_store_unavailable")?;
            let epoch:i64=r.get(5).map_err(|_|"binding_store_unavailable")?;
            if id==archive.identity||overlap(Path::new(&existing_dest),&dest){
                if id!=archive.identity||path!=archive.root().to_str().ok_or("archive_path_unsupported")?
                    ||old_owner!=owner||old_phone.as_deref()!=key.as_ref().map(|v|v.as_slice())
                    ||prior.is_some()||epoch<=0{return Err("archive_reserved_for_cloud_owner")}
                prior=Some(CloudOwnerState{epoch:epoch as u64,
                    active:r.get(6).map_err(|_|"binding_store_unavailable")?,
                    preferences:CloudPreferences{auto_enabled:r.get(7).map_err(|_|"binding_store_unavailable")?,
                        paused:r.get(8).map_err(|_|"binding_store_unavailable")?}});
            }
        }
        Ok(prior)
    }
    /// Native explicit consent transaction only. Same exact durable owner
    /// can reopen; ownership is never deleted, reassigned or downgraded.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn claim_cloud_owner(&self,archive:&ArchiveGuard,owner:&str,phone:Option<&Enrollment>,
        catalog:&Catalog,jobs:&JobManager,install:&Path)->Result<u64>{
        self.claim_cloud_owner_with_consent(archive,owner,phone,catalog,jobs,install,None,None)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn claim_cloud_owner_with_consent(&self,archive:&ArchiveGuard,owner:&str,phone:Option<&Enrollment>,
        catalog:&Catalog,jobs:&JobManager,install:&Path,reactivate_epoch:Option<u64>,principal:Option<([u8;32],[u8;32],[u8;32])>)->Result<u64>{
        archive.current()?;archive.validate_destination()?;
        let meta=crate::metadata::existing_install_metadata(archive.root(),install).map_err(|_|"archive_metadata_unavailable")?;
        if !catalog.cloud_metadata_matches(&meta.join("catalog.db"))||!jobs.cloud_metadata_matches(&meta.join("queue.db")){
            return Err("archive_metadata_unavailable")
        }
        if let Some(device)=phone{self.cloud_linked_scope(device,archive,catalog,jobs)?;}
        else if catalog.has_foreign_apple_device("").map_err(|_|"archive_catalog_unavailable")?
            ||jobs.has_foreign_apple_device("").map_err(|_|"archive_queue_unavailable")?{
            return Err("archive_contains_another_apple_device")
        }
        if catalog.has_foreign_cloud_owner(owner).map_err(|_|"archive_catalog_unavailable")?
            ||jobs.has_foreign_cloud_owner(owner,phone.map(Enrollment::device_id)).map_err(|_|"archive_queue_unavailable")?{
            return Err("archive_contains_other_cloud_owner")
        }
        let tx=rusqlite::Transaction::new_unchecked(&self.db,TransactionBehavior::Immediate).map_err(|_|"binding_store_unavailable")?;
        let epoch=match Self::cloud_check_owner(&tx,archive,owner,phone)?{
            Some(state) if state.active=>state.epoch,
            Some(state) if reactivate_epoch==Some(state.epoch)=>{
                let n=tx.execute("UPDATE cloud_archive_ownership SET active=1 WHERE archive_id=?1 AND epoch=?2 AND active=0",
                    params![archive.identity.as_slice(),state.epoch as i64]).map_err(|_|"binding_store_unavailable")?;
                if n!=1{return Err("cloud_owner_disconnected")}
                state.epoch
            },
            Some(_)=>return Err("cloud_owner_disconnected"),
            None=>{
                tx.execute("INSERT INTO cloud_archive_ownership(archive_id,archive_path,dest_path,owner_key,device_key,epoch) VALUES(?1,?2,?3,?4,?5,1)",
                    params![archive.identity.as_slice(),archive.root().to_str().ok_or("archive_path_unsupported")?,
                        archive.dest().to_str().ok_or("archive_path_unsupported")?,owner,phone.map(|d|d.key().to_vec())])
                    .map_err(|_|"binding_store_unavailable")?;
                1
            }
        };
        if let Some((account,library,zone))=principal{
            if [account,library,zone].iter().any(|v|*v==[0;32]){return Err("invalid_cloud_owner")}
            let prior:(Option<Vec<u8>>,Option<Vec<u8>>,Option<Vec<u8>>)=tx.query_row(
                "SELECT account_key,library_key,zone_key FROM cloud_archive_ownership WHERE archive_id=?1",
                [archive.identity.as_slice()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|"binding_store_unavailable")?;
            match prior{
                (None,None,None)=>{
                    // V6 prototype exact owner had no separable commitments.
                    // Authenticated same owner only can fill them.
                    tx.execute("UPDATE cloud_archive_ownership SET account_key=?2,library_key=?3,zone_key=?4 WHERE archive_id=?1",
                        params![archive.identity.as_slice(),account.as_slice(),library.as_slice(),zone.as_slice()])
                        .map_err(|_|"binding_store_unavailable")?;
                },
                (Some(a),Some(l),Some(z)) if a==account&&l==library&&z==zone=>{},
                _=>return Err("archive_reserved_for_cloud_owner"),
            }
        }
        tx.commit().map_err(|_|"binding_store_unavailable")?;
        Ok(epoch)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn current_cloud_owner(&self,archive:&ArchiveGuard,owner:&str,phone:Option<&Enrollment>)->Result<u64>{
        archive.current()?;archive.validate_destination()?;
        let state=Self::cloud_check_owner(&self.db,archive,owner,phone)?.ok_or("cloud_owner_not_enrolled")?;
        if !state.active{return Err("cloud_owner_disconnected")}Ok(state.epoch)
    }
    #[cfg(feature="experimental-cloud-rendition-gallery")]
    pub(crate) fn cloud_rendition_read_owner(&self,archive:&ArchiveGuard)->Result<(String,u64)>{
        let state=self.cloud_owner_state(archive)?.ok_or("cloud_owner_not_enrolled")?;
        if !state.active{return Err("cloud_owner_disconnected")}
        let owner:String=self.db.query_row("SELECT owner_key FROM cloud_archive_ownership WHERE archive_id=?1 AND epoch=?2 AND active=1",params![archive.identity.as_slice(),state.epoch as i64],|r|r.get(0)).map_err(|_|"cloud_owner_stale")?;
        let phone=self.cloud_phone_binding(archive)?;
        let exact=Self::cloud_check_owner(&self.db,archive,&owner,phone.as_ref().map(|r|&r.device))?.ok_or("cloud_owner_stale")?;
        if !exact.active||exact.epoch!=state.epoch{return Err("cloud_owner_stale")}
        // Paused synchronization does not revoke local read access.
        Ok((owner,state.epoch))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_writer_owner(&self,archive:&ArchiveGuard,owner:&str,phone:Option<&Enrollment>)->Result<u64>{
        archive.current()?;archive.validate_destination()?;
        let state=Self::cloud_check_owner(&self.db,archive,owner,phone)?.ok_or("cloud_owner_not_enrolled")?;
        if !state.active||state.preferences.paused{return Err("cloud_owner_paused_or_disconnected")}
        Ok(state.epoch)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_reactivation_epoch(&self,archive:&ArchiveGuard,owner:&str,phone:Option<&Enrollment>)->Result<Option<u64>>{
        archive.current()?;archive.validate_destination()?;
        Ok(Self::cloud_check_owner(&self.db,archive,owner,phone)?.filter(|s|!s.active).map(|s|s.epoch))
    }
    /// Read-only aggregate owner state for exact selected physical archive.
    /// Overlapping distinct output trees fail closed, never report unbound.
    #[cfg(feature="experimental-cloud-ingestion")]
    fn cloud_owner_state(&self,archive:&ArchiveGuard)->Result<Option<CloudOwnerState>>{
        archive.current()?;archive.validate_destination()?;
        let schema:i64=self.db.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if schema==5{return Ok(None)}
        let sql=if schema==6{"SELECT archive_id,archive_path,dest_path,epoch,1,1,0 FROM cloud_archive_ownership"}
            else{"SELECT archive_id,archive_path,dest_path,epoch,active,auto_enabled,paused FROM cloud_archive_ownership"};
        let mut q=self.db.prepare(sql).map_err(|_|"binding_store_unavailable")?;
        let mut rows=q.query([]).map_err(|_|"binding_store_unavailable")?;
        let mut state=None;
        while let Some(r)=rows.next().map_err(|_|"binding_store_unavailable")?{
            let id:Vec<u8>=r.get(0).map_err(|_|"binding_store_unavailable")?;
            let path:String=r.get(1).map_err(|_|"binding_store_unavailable")?;
            let dest:String=r.get(2).map_err(|_|"binding_store_unavailable")?;
            if id==archive.identity||overlap(Path::new(&dest),&archive.dest()){
                if id!=archive.identity||path!=archive.root().to_str().ok_or("archive_path_unsupported")?||state.is_some(){
                    return Err("archive_reserved_for_cloud_owner")
                }
                let epoch:i64=r.get(3).map_err(|_|"binding_store_unavailable")?;
                if epoch<=0{return Err("binding_store_unavailable")}
                state=Some(CloudOwnerState{epoch:epoch as u64,active:r.get(4).map_err(|_|"binding_store_unavailable")?,
                    preferences:CloudPreferences{auto_enabled:r.get(5).map_err(|_|"binding_store_unavailable")?,
                        paused:r.get(6).map_err(|_|"binding_store_unavailable")?}});
            }
        }
        Ok(state)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn cloud_ui_scope(&self,archive:&ArchiveGuard)->Result<([u8;32],u64)>{
        Ok((archive.cloud_selection_token()?,self.cloud_owner_state(archive)?.map(|s|s.epoch).unwrap_or(1)))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn cloud_ownership_status(&self,archive:&ArchiveGuard)->Result<CloudOwnershipStatus>{
        Ok(match self.cloud_owner_state(archive)?{None=>CloudOwnershipStatus::Unbound,
            Some(s) if s.active=>CloudOwnershipStatus::Active,Some(_)=>CloudOwnershipStatus::Disconnected})
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn cloud_preferences(&self,archive:&ArchiveGuard)->Result<Option<CloudPreferences>>{
        Ok(self.cloud_owner_state(archive)?.map(|s|s.preferences))
    }

    /// Candidates for the in-process scheduler. Paths alone confer no
    /// authority: callers must open the physical archive and recheck scope.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn active_cloud_archive_paths(&self, limit: usize) -> Result<Vec<PathBuf>> {
        let schema: i64 = self.db.query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|_| "binding_store_unavailable")?;
        if schema < 6 { return Ok(Vec::new()); }
        let sql = if schema == 6 {
            "SELECT archive_path FROM cloud_archive_ownership ORDER BY archive_id LIMIT ?1"
        } else {
            "SELECT archive_path FROM cloud_archive_ownership WHERE active=1 ORDER BY archive_id LIMIT ?1"
        };
        let mut query = self.db.prepare(sql).map_err(|_| "binding_store_unavailable")?;
        let rows = query.query_map([limit.min(32) as i64], |row| row.get::<_, String>(0).map(PathBuf::from))
            .map_err(|_| "binding_store_unavailable")?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(|_| "binding_store_unavailable")
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn has_any_cloud_ownership(&self)->Result<bool>{
        let schema:i64=self.db.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if schema==5{return Ok(false)}
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM cloud_archive_ownership)",[],|r|r.get(0)).map_err(|_|"binding_store_unavailable")
    }
    /// Serialize first-install key creation against any owner claim. Lock
    /// order registry -> native key store must be consistent in the app.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn with_empty_cloud_ownership<T>(&self,f:impl FnOnce()->Result<T>)->Result<T>{
        let tx=rusqlite::Transaction::new_unchecked(&self.db,TransactionBehavior::Immediate).map_err(|_|"binding_store_unavailable")?;
        let any:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM cloud_archive_ownership)",[],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if any{return Err("cloud_owner_already_exists")}
        let out=f()?;tx.commit().map_err(|_|"binding_store_unavailable")?;Ok(out)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn deactivate_cloud_owner(&self,archive:&ArchiveGuard)->Result<bool>{
        let Some(s)=self.cloud_owner_state(archive)? else{return Ok(false)};
        self.deactivate_cloud_owner_at(archive,s.epoch)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn deactivate_cloud_owner_at(&self,archive:&ArchiveGuard,epoch:u64)->Result<bool>{
        let Some(s)=self.cloud_owner_state(archive)? else{return Ok(false)};
        if s.epoch!=epoch{return Err("cloud_owner_stale")}
        if !s.active{return Ok(false)}
        let n=self.db.execute("UPDATE cloud_archive_ownership SET active=0,epoch=epoch+1,session_epoch=session_epoch+1
            WHERE archive_id=?1 AND archive_path=?2 AND epoch=?3 AND active=1 AND epoch<9223372036854775807 AND session_epoch<9223372036854775807",
            params![archive.identity.as_slice(),archive.root().to_str().ok_or("archive_path_unsupported")?,epoch as i64])
            .map_err(|_|"binding_store_unavailable")?;
        if n!=1{return Err("cloud_owner_stale")} Ok(true)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn set_cloud_auto_enabled(&self,archive:&ArchiveGuard,epoch:u64,enabled:bool)->Result<()>{
        self.set_cloud_pref(archive,epoch,Some(enabled),None)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn set_cloud_paused(&self,archive:&ArchiveGuard,epoch:u64,paused:bool)->Result<()>{
        self.set_cloud_pref(archive,epoch,None,Some(paused))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    fn set_cloud_pref(&self,archive:&ArchiveGuard,epoch:u64,auto:Option<bool>,paused:Option<bool>)->Result<()>{
        let s=self.cloud_owner_state(archive)?.ok_or("cloud_owner_not_enrolled")?;
        if !s.active||s.epoch!=epoch{return Err("cloud_owner_stale")}
        let n=self.db.execute("UPDATE cloud_archive_ownership SET auto_enabled=COALESCE(?4,auto_enabled),paused=COALESCE(?5,paused)
            WHERE archive_id=?1 AND archive_path=?2 AND epoch=?3 AND active=1",
            params![archive.identity.as_slice(),archive.root().to_str().ok_or("archive_path_unsupported")?,epoch as i64,auto,paused])
            .map_err(|_|"binding_store_unavailable")?;
        if n!=1{return Err("cloud_owner_stale")}Ok(())
    }
    /// Exact durable remembered-session authority. No names/passwords,
    /// provider raw IDs, renderer path or native scan epoch are used.
    #[cfg(all(windows,feature="experimental-cloud-ingestion",feature="experimental-cloud-session-local-candidate"))]
    pub fn cloud_session_grant(&self,archive:&ArchiveGuard)->Result<Option<crate::cloud_session_envelope::Grant>>{
        use crate::cloud_session_envelope::{Binding,Grant};
        let Some(s)=self.cloud_owner_state(archive)? else{return Ok(None)};
        if !s.active{return Ok(None)}
        let schema:i64=self.db.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|_|"binding_store_unavailable")?;
        if schema<7{return Ok(None)}
        let row=self.db.query_row("SELECT account_key,library_key,zone_key,device_key,session_epoch FROM cloud_archive_ownership
            WHERE archive_id=?1 AND epoch=?2 AND active=1",
            params![archive.identity.as_slice(),s.epoch as i64],|r|Ok((r.get::<_,Option<Vec<u8>>>(0)?,
                r.get::<_,Option<Vec<u8>>>(1)?,r.get::<_,Option<Vec<u8>>>(2)?,r.get::<_,Option<Vec<u8>>>(3)?,r.get::<_,i64>(4)?)))
            .optional().map_err(|_|"binding_store_unavailable")?.ok_or("cloud_owner_stale")?;
        let (Some(account),Some(library),Some(zone),phone,epoch)=row else{return Ok(None)};
        let account:[u8;32]=account.try_into().map_err(|_|"binding_store_unavailable")?;
        let library:[u8;32]=library.try_into().map_err(|_|"binding_store_unavailable")?;
        let zone:[u8;32]=zone.try_into().map_err(|_|"binding_store_unavailable")?;
        if epoch<=0{return Err("binding_store_unavailable")}
        // Distinct namespace for independent archive, not a fabricated phone.
        let mut h=Sha256::new();h.update(b"iPixly cloud session source scope v1");
        if let Some(phone)=phone{if phone.len()!=32{return Err("binding_store_unavailable")}h.update(b"linked");h.update(phone)}
        else{h.update(b"standalone");h.update(archive.identity)}
        let source=h.finalize().into();
        let binding=Binding::new(account,source,archive.cloud_selection_token()?,library,zone,epoch as u64)
            .map_err(|_|"invalid_cloud_owner")?;
        Ok(Some(Grant::reviewed(binding,true)))
    }
    /// Invalidate remembered auth without changing archive ownership or lane
    /// preferences. Caller deletes only its own protected session envelope.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub fn revoke_cloud_session_at(&self,archive:&ArchiveGuard,owner_epoch:u64)->Result<u64>{
        let s=self.cloud_owner_state(archive)?.ok_or("cloud_owner_not_enrolled")?;
        if !s.active||s.epoch!=owner_epoch{return Err("cloud_owner_stale")}
        let epoch:i64=self.db.query_row("UPDATE cloud_archive_ownership SET session_epoch=session_epoch+1
            WHERE archive_id=?1 AND epoch=?2 AND active=1 AND session_epoch<9223372036854775807 RETURNING session_epoch",
            params![archive.identity.as_slice(),owner_epoch as i64],|r|r.get(0))
            .map_err(|_|"binding_store_unavailable")?;
        Ok(epoch as u64)
    }
    /// Standalone cloud review only. Reserve neither archive nor source here;
    /// the future unified ownership registry must prevent races with phone
    /// enrollment before any independent cloud import is enabled.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_standalone_identity(&self,archive:&ArchiveGuard)->Result<[u8;32]>{
        archive.current()?;archive.validate_destination()?;
        let dest=archive.dest();
        let mut query=self.db.prepare(ROWS).map_err(|_|"binding_store_unavailable")?;
        let mut rows=query.query([]).map_err(|_|"binding_store_unavailable")?;
        while let Some(row_result)=rows.next().map_err(|_|"binding_store_unavailable")?{
            let enrolled=row(row_result).map_err(|_|"binding_store_unavailable")?;
            if enrolled.archive_id==archive.identity||overlap(Path::new(&enrolled.dest_path),&dest){
                return Err("archive_reserved_for_other_device")
            }
        }
        Ok(archive.identity)
    }
    /// Disable without freeing or changing ownership. Reassignment must be a
    /// separate explicit action; it is intentionally not implemented here.
    pub fn disable(&self, device: &Enrollment) -> Result<()> {
        let key = device.key();
        let n=self.db.execute("UPDATE apple_archive_binding SET scan_epoch=scan_epoch+CASE WHEN enabled=1 THEN 1 ELSE 0 END,enabled=0 WHERE device_key=?1 AND device_id=?2 AND certificate_pin=?3",params![key.as_slice(),&device.id,device.pin.as_slice()]).map_err(|_|"binding_store_unavailable")?;
        if n != 1 {
            return Err("device_not_enrolled");
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn device(id: &str, n: u8) -> Enrollment {
        Enrollment::from_verified_usb(id, [n; 32], &format!("test-{n}._apple-mobdev2._tcp.local"))
            .unwrap()
    }
    fn archive(root: &Path) -> (ArchiveGuard, Catalog, JobManager) {
        std::fs::create_dir_all(root).unwrap();
        let g = ArchiveGuard::open(root).unwrap();
        let c = Catalog::open(&root.join("catalog.db")).unwrap();
        let j = JobManager::open(&root.join("queue.db")).unwrap();
        (g, c, j)
    }
    #[cfg(feature="experimental-cloud-owner-dialog")]
    #[test]
    fn owner_scope_readonly_no_create_no_migrate_and_exact_epoch(){
        let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("apple-archive-bindings.db");
        assert!(Registry::open_owner_readonly(&path).is_err());assert!(!path.exists());
        {let old=Connection::open(&path).unwrap();old.execute_batch("PRAGMA user_version=3").unwrap();}
        assert!(Registry::open_owner_readonly(&path).is_err());
        {let old=Connection::open(&path).unwrap();let v:i64=old.query_row("PRAGMA user_version",[],|r|r.get(0)).unwrap();assert_eq!(v,3);}
        std::fs::remove_file(&path).unwrap();
        let mut reg=Registry::open(&path).unwrap();let d=device("aabb",1);let (g,c,j)=archive(&tmp.path().join("a"));reg.bind_named(&d,&g,&c,&j,"Phone",[3;32]).unwrap();
        let token=reg.records().unwrap()[0].token.clone();let ro=Registry::open_owner_readonly(&path).unwrap();
        let (scope,epoch)=ro.owner_operation_scope(&d,&g,&c,&j).unwrap();assert_eq!(scope,reg.scan_scope(&d,&g,&c,&j).unwrap());assert!(epoch>0);
        assert!(ro.set_enabled_token(&token,false).is_err());
        reg.set_enabled_token(&token,false).unwrap();assert!(ro.owner_operation_scope(&d,&g,&c,&j).is_err());
        reg.set_enabled_token(&token,true).unwrap();let (next,new_epoch)=ro.owner_operation_scope(&d,&g,&c,&j).unwrap();assert_ne!(scope,next);assert!(new_epoch>epoch);
    }
    #[test]
    fn refresh_bonjour_preserves_binding_and_rejects_stale_or_conflicting_proof(){
        let tmp=tempfile::tempdir().unwrap();
        let mut reg=Registry::open(&tmp.path().join("apple-archive-bindings.db")).unwrap();
        let a=device("aabb",1);let b=device("ccdd",2);
        let (g,c,j)=archive(&tmp.path().join("a"));let (g2,c2,j2)=archive(&tmp.path().join("b"));
        reg.bind_named(&a,&g,&c,&j,"Phone A",[3;32]).unwrap();
        reg.bind_named(&b,&g2,&c2,&j2,"Phone B",[3;32]).unwrap();
        let previous=reg.records().unwrap().into_iter().find(|r|r.device.id==a.id).unwrap();
        reg.mark_synced(&previous.token).unwrap();reg.set_queue_control(&previous.token,"cancelled").unwrap();
        let scope=reg.scan_scope(&a,&g,&c,&j).unwrap();
        let fresh=Enrollment::from_verified_usb("aabb",[1;32],"new._apple-mobdev2._tcp.local").unwrap();
        let wrong_pin=Enrollment::from_verified_usb("aabb",[2;32],fresh.bonjour_service()).unwrap();
        let conflict=Enrollment::from_verified_usb("aabb",[1;32],b.bonjour_service()).unwrap();
        assert!(reg.refresh_bonjour(&previous,&wrong_pin,&g,&c,&j,[3;32]).is_err());
        assert!(reg.refresh_bonjour(&previous,&fresh,&g,&c,&j,[4;32]).is_err());
        assert!(reg.refresh_bonjour(&previous,&fresh,&g2,&c2,&j2,[3;32]).is_err());
        assert!(reg.refresh_bonjour(&previous,&conflict,&g,&c,&j,[3;32]).is_err());
        assert!(reg.refresh_bonjour(&previous,&b,&g,&c,&j,[3;32]).is_err());
        assert_eq!(reg.scan_scope(&a,&g,&c,&j).unwrap(),scope);
        assert!(reg.refresh_bonjour(&previous,&fresh,&g,&c,&j,[3;32]).unwrap());
        let current=reg.records().unwrap().into_iter().find(|r|r.token==previous.token).unwrap();
        assert_eq!(current.queue_control,"cancelled");assert_eq!(current.label,"Phone A");
        assert_eq!(current.archive,previous.archive);assert!(current.enabled);assert!(current.last_sync.is_some());
        assert_eq!(current.network_key,previous.network_key);assert_eq!(current.device.service,fresh.service);
        assert!(reg.scan_scope(&a,&g,&c,&j).is_err());
        let changed=reg.scan_scope(&fresh,&g,&c,&j).unwrap();assert_ne!(changed,scope);
        assert!(reg.refresh_bonjour(&previous,&fresh,&g,&c,&j,[3;32]).is_err());
        assert!(!reg.refresh_bonjour(&current,&fresh,&g,&c,&j,[3;32]).unwrap());
        assert_eq!(reg.scan_scope(&fresh,&g,&c,&j).unwrap(),changed);
        reg.set_enabled_token(&current.token,false).unwrap();
        let last=Enrollment::from_verified_usb("aabb",[1;32],"last._apple-mobdev2._tcp.local").unwrap();
        assert!(reg.refresh_bonjour(&current,&last,&g,&c,&j,[3;32]).unwrap());
        let disabled=reg.records().unwrap().into_iter().find(|r|r.token==previous.token).unwrap();
        assert!(!disabled.enabled);
    }
    #[test]
    fn wifi_control_is_durable_scoped_and_cancel_invalidates_cursor(){
        let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("apple-archive-bindings.db");
        let mut reg=Registry::open(&path).unwrap();let a=device("aabb",1);let b=device("ccdd",2);
        let (g,c,j)=archive(&tmp.path().join("a"));let (g2,c2,j2)=archive(&tmp.path().join("b"));
        reg.bind_named(&a,&g,&c,&j,"iPhone A",[3;32]).unwrap();reg.bind_named(&b,&g2,&c2,&j2,"iPhone B",[3;32]).unwrap();
        let id=reg.records().unwrap().into_iter().find(|r|r.label=="iPhone A").unwrap().token;
        let initial=reg.scan_scope(&a,&g,&c,&j).unwrap();
        reg.set_queue_control(&id,"paused").unwrap();
        assert_eq!(reg.scan_scope(&a,&g,&c,&j).unwrap(),initial);
        drop(reg);let reg=Registry::open(&path).unwrap();
        assert_eq!(reg.records().unwrap().iter().find(|r|r.token==id).unwrap().queue_control,"paused");
        assert!(reg.records().unwrap().iter().any(|r|r.label=="iPhone B"&&r.queue_control=="running"));
        reg.set_queue_control(&id,"cancelled").unwrap();
        let changed=reg.scan_scope(&a,&g,&c,&j).unwrap();assert_ne!(changed,initial);
        reg.set_queue_control(&id,"cancelled").unwrap();assert_eq!(reg.scan_scope(&a,&g,&c,&j).unwrap(),changed);
        reg.set_queue_control(&id,"running").unwrap();assert_eq!(reg.scan_scope(&a,&g,&c,&j).unwrap(),changed);
    }
    #[test]
    fn scan_scope_isolated_and_explicit_reenable_invalidates(){
        let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("apple-archive-bindings.db");
        let mut reg=Registry::open(&path).unwrap();let a=device("aabb",1);let b=device("ccdd",2);
        let (g,c,j)=archive(&tmp.path().join("a"));let (g2,c2,j2)=archive(&tmp.path().join("b"));
        reg.bind_named(&a,&g,&c,&j,"iPhone A",[3;32]).unwrap();reg.bind_named(&b,&g2,&c2,&j2,"iPhone B",[3;32]).unwrap();
        let initial=reg.scan_scope(&a,&g,&c,&j).unwrap();
        assert_ne!(initial,reg.scan_scope(&b,&g2,&c2,&j2).unwrap());assert!(reg.scan_scope(&a,&g2,&c2,&j2).is_err());
        let token=reg.records().unwrap().into_iter().find(|r|r.device.device_id()=="aabb").unwrap().token;
        reg.set_enabled_token(&token,false).unwrap();assert!(reg.scan_scope(&a,&g,&c,&j).is_err());
        reg.set_enabled_token(&token,true).unwrap();let reenabled=reg.scan_scope(&a,&g,&c,&j).unwrap();assert_ne!(initial,reenabled);
        reg.bind_named(&a,&g,&c,&j,"iPhone A",[4;32]).unwrap();assert_ne!(reenabled,reg.scan_scope(&a,&g,&c,&j).unwrap());
    }
    #[test]
    fn three_phones_same_names_separate_archives_and_shared_transport_history() {
        let tmp = tempfile::tempdir().unwrap();
        let mut reg = Registry::open(&tmp.path().join("apple-archive-bindings.db")).unwrap();
        let a = device("aabb", 1);
        let b = device("ccdd", 2);
        let c = device("eeff", 3);
        let (ra, ca, ja) = archive(&tmp.path().join("disk"));
        let (rb, cb, jb) = archive(&tmp.path().join("disk/PhoneB"));
        let (rc, cc, jc) = archive(&tmp.path().join("third"));
        reg.bind(&a, &ra, &ca, &ja).unwrap();
        reg.bind(&b, &rb, &cb, &jb).unwrap();
        reg.bind(&c, &rc, &cc, &jc).unwrap();
        for (d, r, cat, jobs) in [
            (&a, &ra, &ca, &ja),
            (&b, &rb, &cb, &jb),
            (&c, &rc, &cc, &jc),
        ] {
            reg.authorize(d, r, cat, jobs).unwrap();
            let id = jobs
                .enqueue_usb(
                    d.device_id(),
                    "/DCIM/100APPLE/IMG_1.JPG",
                    "imported/2026-12/IMG_1.JPG",
                    42,
                )
                .unwrap();
            assert_eq!(
                jobs.enqueue_usb(
                    d.device_id(),
                    "/DCIM/100APPLE/IMG_1.JPG",
                    "imported/2026-12/IMG_1.JPG",
                    42
                )
                .unwrap(),
                id
            );
            assert_eq!(
                cat.device(APPLE_SOURCE, d.device_id(), None).unwrap(),
                cat.device(APPLE_SOURCE, d.device_id(), None).unwrap()
            );
        }
        assert_eq!(
            reg.authorize(&b, &ra, &ca, &ja),
            Err("wrong_archive_for_device")
        );
        assert_eq!(
            reg.authorize(&c, &rb, &cb, &jb),
            Err("wrong_archive_for_device")
        );
        assert_eq!(reg.enabled().unwrap().len(), 3);
        drop(reg);
        let reg = Registry::open(&tmp.path().join("apple-archive-bindings.db")).unwrap();
        assert_eq!(reg.enabled().unwrap().len(), 3);
        reg.authorize(&b, &rb, &cb, &jb).unwrap();
    }
    #[test]
    fn refuses_conflicts_mixed_catalog_stale_queue_and_changed_trust() {
        let tmp = tempfile::tempdir().unwrap();
        let mut reg = Registry::open(&tmp.path().join("apple-archive-bindings.db")).unwrap();
        let a = device("aabb", 1);
        let b = device("ccdd", 2);
        let (r, c, j) = archive(&tmp.path().join("one"));
        let (s, sc, sj) = archive(&tmp.path().join("two"));
        reg.bind(&a, &r, &c, &j).unwrap();
        assert_eq!(
            reg.bind(&b, &r, &c, &j),
            Err("archive_reserved_for_other_device")
        );
        assert_eq!(
            reg.bind(&a, &s, &sc, &sj),
            Err("device_already_bound_to_other_archive")
        );
        assert_eq!(
            reg.authorize(&device("aabb", 9), &r, &c, &j),
            Err("device_trust_changed_reenrollment_required")
        );
        c.device(APPLE_SOURCE, b.device_id(), None).unwrap();
        assert_eq!(
            reg.authorize(&a, &r, &c, &j),
            Err("archive_contains_another_apple_device")
        );
        sj.enqueue_usb(a.device_id(), "/DCIM/x.jpg", "imported/x.jpg", 42)
            .unwrap();
        assert_eq!(
            reg.bind(&b, &s, &sc, &sj),
            Err("archive_contains_another_apple_device")
        );
    }
    #[test]
    fn refuses_overlapping_dest_and_disabled_binding() {
        let tmp = tempfile::tempdir().unwrap();
        let mut reg = Registry::open(&tmp.path().join("apple-archive-bindings.db")).unwrap();
        let a = device("aabb", 1);
        let b = device("ccdd", 2);
        let (r, c, j) = archive(&tmp.path().join("one"));
        let (s, sc, sj) = archive(&tmp.path().join("one/imported/nested"));
        reg.bind(&a, &r, &c, &j).unwrap();
        assert_eq!(
            reg.bind(&b, &s, &sc, &sj),
            Err("archive_reserved_for_other_device")
        );
        reg.disable(&a).unwrap();
        assert!(reg.enabled().unwrap().is_empty());
        assert_eq!(reg.authorize(&a, &r, &c, &j), Err("autoimport_disabled"));
        reg.bind(&a, &r, &c, &j).unwrap();
        reg.authorize(&a, &r, &c, &j).unwrap();
    }
}

#[cfg(test)]
mod named_binding_tests {
    use super::*;
    #[cfg(feature="experimental-cloud-ingestion")]
    #[test]
    fn cloud_scheduler_lists_only_active_owned_archives() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(&dir.path().join("apple-archive-bindings.db")).unwrap();
        for (id, active) in [(1u8, true), (2, false), (3, true)] {
            let root = dir.path().join(id.to_string());
            registry.db.execute(
                "INSERT INTO cloud_archive_ownership (archive_id,archive_path,dest_path,owner_key,device_key,epoch,active) VALUES (?1,?2,?3,?4,NULL,1,?5)",
                params![[id; 32].as_slice(), root.to_str().unwrap(), root.join("imported").to_str().unwrap(), format!("{id:064x}"), active],
            ).unwrap();
        }
        assert_eq!(registry.active_cloud_archive_paths(32).unwrap(), vec![dir.path().join("1"),dir.path().join("3")]);
        assert_eq!(registry.active_cloud_archive_paths(1).unwrap(), vec![dir.path().join("1")]);
    }

    #[cfg(feature="experimental-cloud-ingestion")]
    #[test]
    fn cloud_phone_binding_survives_disabled_offline_phone_and_refuses_stale_physical_identity(){
        let tmp=tempfile::tempdir().unwrap();let root=tmp.path().join("phone");std::fs::create_dir(&root).unwrap();let other=tmp.path().join("other");std::fs::create_dir(&other).unwrap();
        let guard=ArchiveGuard::open(&root).unwrap();let unbound=ArchiveGuard::open(&other).unwrap();
        let catalog=Catalog::open(&root.join("catalog.db")).unwrap();let jobs=JobManager::open(&root.join("queue.db")).unwrap();
        let mut reg=Registry::open(&tmp.path().join("apple-archive-bindings.db")).unwrap();let d=Enrollment::from_verified_usb("aabb",[1;32],"test-1._apple-mobdev2._tcp.local").unwrap();
        assert!(reg.cloud_phone_binding(&guard).unwrap().is_none());reg.bind_named(&d,&guard,&catalog,&jobs,"Synthetic iPhone",[7;32]).unwrap();
        let record=reg.cloud_phone_binding(&guard).unwrap().unwrap();assert_eq!(record.device.device_id(),d.device_id());
        reg.set_enabled_token(&record.token,false).unwrap();let paused=reg.cloud_phone_binding(&guard).unwrap().unwrap();assert!(!paused.enabled);assert_eq!(paused.token,record.token);
        assert!(reg.cloud_phone_binding(&unbound).unwrap().is_none());
        reg.db.execute("UPDATE apple_archive_binding SET archive_id=?1",[&[9u8;32][..]]).unwrap();assert!(reg.cloud_phone_binding(&guard).is_err());
    }
    #[test]
    fn named_binding_recovers_cards_and_network_after_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("phone");
        std::fs::create_dir(&root).unwrap();
        let g = ArchiveGuard::open(&root).unwrap();
        let c = Catalog::open(&root.join("catalog.db")).unwrap();
        let j = JobManager::open(&root.join("queue.db")).unwrap();
        let p = tmp.path().join("apple-archive-bindings.db");
        let d = Enrollment::from_verified_usb("aabb", [1; 32], "phone._apple-mobdev2._tcp.local")
            .unwrap();
        let mut reg = Registry::open(&p).unwrap();
        reg.bind_named(&d, &g, &c, &j, "Synthetic iPhone", [7; 32])
            .unwrap();
        let token = reg.records().unwrap().remove(0).token;
        reg.mark_synced(&token).unwrap();
        drop(reg);
        let reg = Registry::open(&p).unwrap();
        let card = reg.records().unwrap().remove(0);
        assert_eq!(card.label, "Synthetic iPhone");
        assert_eq!(card.network_key, Some([7; 32]));
        assert!(card.last_sync.is_some());
        assert!(card.enabled);
        assert_eq!(card.token, token);
        reg.set_enabled_token(&token, false).unwrap();
        assert!(reg.enabled().unwrap().is_empty());
        assert!(reg.mark_synced(&token).is_err());
        reg.set_enabled_token(&token, true).unwrap();
        reg.authorize(&d, &g, &c, &j).unwrap();
        assert!(reg.set_enabled_token("unknown", true).is_err());
    }
}
