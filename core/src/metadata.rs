//! Installation-owned catalog/queue and verified, non-destructive layout migration.
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const DBS: [&str; 2] = ["catalog.db", "queue.db"];
const MARKER: &str = "archive.path";

fn validate(path: &Path, directory: bool) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return Err("Unsafe metadata path (reparse point)".into());
                }
            }
            if m.file_type().is_symlink()
                || (directory && !m.is_dir())
                || (!directory && !m.is_file())
                || path.canonicalize().map_err(|e| e.to_string())? != path
            {
                return Err("Unsafe metadata path".into());
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}
fn ensure_dir(p: &Path) -> Result<(), String> {
    if !validate(p, true)? {
        match fs::create_dir(p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
        if !validate(p, true)? {
            return Err("Metadata directory unavailable".into());
        }
    }
    Ok(())
}
fn bytes(h: &mut Sha256, val: &[u8]) {
    h.update((val.len() as u64).to_le_bytes());
    h.update(val);
}
fn row_hash(h: &mut Sha256, row: &rusqlite::Row<'_>, cols: usize) -> Result<(), String> {
    h.update(b"row");
    for i in 0..cols {
        match row.get_ref(i).map_err(|e| e.to_string())? {
            ValueRef::Null => h.update(b"N"),
            ValueRef::Integer(v) => {
                h.update(b"I");
                h.update(v.to_le_bytes());
            }
            ValueRef::Real(v) => {
                h.update(b"R");
                h.update(v.to_bits().to_le_bytes());
            }
            ValueRef::Text(v) => {
                h.update(b"T");
                bytes(h, v);
            }
            ValueRef::Blob(v) => {
                h.update(b"B");
                bytes(h, v);
            }
        }
    }
    Ok(())
}
fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
/// Compare logical schema and every row (including IDs, resource SHA, album links,
/// statuses, pause flags, and sqlite_sequence). No user content is logged.
fn inspect_db(p: &Path, table: &str) -> Result<(i64, i64, [u8; 32]), String> {
    if !validate(p, false)? {
        return Err("Required catalog/queue is missing".into());
    }
    let db = Connection::open_with_flags(p, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    db.busy_timeout(std::time::Duration::from_secs(10))
        .map_err(|e| e.to_string())?;
    let mut check = db
        .prepare("PRAGMA quick_check")
        .map_err(|e| e.to_string())?;
    let results = check
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    if results.as_slice() != ["ok"] {
        return Err("SQLite integrity check failed; original metadata retained".into());
    }
    let count = db
        .query_row(
            &format!("SELECT COUNT(*) FROM {}", quote_identifier(table)),
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let version = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut schema=db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type COLLATE BINARY,name COLLATE BINARY").map_err(|e|e.to_string())?;
    let mut rows = schema.query([]).map_err(|e| e.to_string())?;
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        row_hash(&mut hash, r, 4)?;
    }
    drop(rows);
    drop(schema);
    let mut stmt = db
        .prepare("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name COLLATE BINARY")
        .map_err(|e| e.to_string())?;
    let tables = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    for name in tables {
        bytes(&mut hash, name.as_bytes());
        let base = format!("SELECT * FROM {}", quote_identifier(&name));
        let cols = db.prepare(&base).map_err(|e| e.to_string())?.column_count();
        if cols == 0 {
            return Err("Invalid SQLite table".into());
        }
        let order = (1..=cols)
            .map(|i| format!("{i} COLLATE BINARY"))
            .collect::<Vec<_>>()
            .join(",");
        let mut st = db
            .prepare(&format!("{base} ORDER BY {order}"))
            .map_err(|e| e.to_string())?;
        let mut rows = st.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            row_hash(&mut hash, r, cols)?;
        }
        hash.update(b"end-table");
    }
    Ok((count, version, hash.finalize().into()))
}
fn snapshot(source: &Path, dest: &Path, table: &str) -> Result<(), String> {
    let baseline = inspect_db(source, table)?;
    let db = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    db.busy_timeout(std::time::Duration::from_secs(10))
        .map_err(|e| e.to_string())?;
    db.execute(
        "VACUUM INTO ?1",
        [dest.to_str().ok_or("Invalid metadata filename")?],
    )
    .map_err(|e| e.to_string())?;
    drop(db);
    if inspect_db(dest, table)? != baseline || inspect_db(source, table)? != baseline {
        return Err("Metadata migration verification failed; original retained".into());
    }
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dest)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(())
}
fn files_safe(meta: &Path) -> Result<(), String> {
    for name in [
        "catalog.db",
        "catalog.db-wal",
        "catalog.db-shm",
        "queue.db",
        "queue.db-wal",
        "queue.db-shm",
        "import-worker.lock",
        MARKER,
    ] {
        validate(&meta.join(name), false)?;
    }
    Ok(())
}
fn lock_file(p: &Path, err: &str) -> Result<fs::File, String> {
    validate(p, false)?;
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(p)
        .map_err(|e| e.to_string())?;
    if !validate(p, false)? {
        return Err("Metadata lock unavailable".into());
    }
    f.try_lock().map_err(|_| err.to_owned())?;
    Ok(f)
}
fn checked_metadata(meta: &Path, identity: &str) -> Result<(), String> {
    files_safe(meta)?;
    if !validate(&meta.join(MARKER), false)?
        || fs::read_to_string(meta.join(MARKER)).map_err(|e| e.to_string())? != identity
    {
        return Err("Archive identity mismatch; existing metadata retained".into());
    }
    for db in DBS {
        if !validate(&meta.join(db), false)? {
            return Err("Metadata incomplete; restore before resuming".into());
        }
    }
    Ok(())
}

/// Recognize an existing archive strictly from its installation/profile marker
/// or complete legacy layout, without opening any database, writing any marker,
/// or hashing media. A stale/incomplete matching layout is an error, not proof
/// that a child folder should be treated as a new independent archive.
/// Resolve an already-created, installation-owned catalog for a previously
/// authorized autoimport archive. Never migrate or create metadata here.
pub fn existing_install_metadata(root:&Path,install_data:&Path)->Result<PathBuf,String>{
    let root=root.canonicalize().map_err(|e|e.to_string())?;
    let identity=root.to_str().ok_or("Invalid archive path")?;
    let key:String=Sha256::digest(identity.as_bytes()).iter().map(|b|format!("{b:02x}")).collect();
    let data=install_data.canonicalize().map_err(|e|e.to_string())?;
    let parent=data.join("archives");
    if !validate(&parent,true)?{return Err("Archive metadata unavailable".into())}
    let meta=parent.join(key);
    checked_metadata(&meta,identity)?;
    Ok(meta)
}
/// Use the exact ordinary ImporterHandle OS lock, never a competing lease.
/// Feature-disabled standalone ingestion only; the active app worker must
/// later lend its existing held lock under its writer gate instead.
#[cfg(feature="experimental-cloud-ingestion")]
pub(crate) fn cloud_existing_writer(root:&Path,install_data:&Path)->Result<(PathBuf,fs::File),String>{
    let meta=existing_install_metadata(root,install_data)?;
    let lock=lock_file(&meta.join("import-worker.lock"),"Archive writer busy")?;
    if existing_install_metadata(root,install_data)?!=meta{return Err("Archive metadata changed".into())}
    Ok((meta,lock))
}
/// Scoped borrow from the real native ImporterHandle gate + lifetime OS
/// archive lock. Never unlocks or duplicates authority beyond the callback.
#[cfg(all(windows,feature="experimental-cloud-ingestion"))]
pub struct BorrowedArchiveLease<'a>{
    meta:PathBuf,lock:&'a fs::File,probe:fs::File,
    _gate:std::marker::PhantomData<&'a std::sync::MutexGuard<'a,()>>,
}
#[cfg(all(not(windows),feature="experimental-cloud-ingestion"))]
pub struct BorrowedArchiveLease<'a>{_borrow:std::marker::PhantomData<&'a fs::File>}
#[cfg(all(windows,feature="experimental-cloud-ingestion"))]
mod cloud_lock_windows{
    use super::*;
    use std::{os::windows::{io::AsRawHandle,ffi::OsStringExt,fs::MetadataExt},ffi::{c_void,OsString}};
    #[repr(C)]
    struct FileInfo{attrs:u32,created:[u32;2],accessed:[u32;2],written:[u32;2],volume:u32,
        size_high:u32,size_low:u32,links:u32,index_high:u32,index_low:u32}
    #[link(name="kernel32")]
    unsafe extern "system"{
        fn GetFileInformationByHandle(handle:*mut c_void,info:*mut u32)->i32;
        fn GetFinalPathNameByHandleW(handle:*mut c_void,path:*mut u16,len:u32,flags:u32)->u32;
    }
    pub(super) fn id(f:&fs::File)->Result<(u32,u32,u32),String>{
        let mut info:FileInfo=unsafe{std::mem::zeroed()};
        if unsafe{GetFileInformationByHandle(f.as_raw_handle(),(&mut info as *mut FileInfo).cast())}==0{return Err("Writer lock identity unavailable".into())}
        let m=f.metadata().map_err(|e|e.to_string())?;
        if !m.is_file()||m.file_attributes()&0x400!=0||info.links!=1{return Err("Unsafe writer lock file".into())}
        Ok((info.volume,info.index_high,info.index_low))
    }
    pub(super) fn path(f:&fs::File)->Result<PathBuf,String>{
        let mut buf=vec![0u16;32768];let n=unsafe{GetFinalPathNameByHandleW(f.as_raw_handle(),buf.as_mut_ptr(),buf.len() as u32,0)};
        if n==0||n as usize>=buf.len(){return Err("Writer lock path unavailable".into())}
        Ok(PathBuf::from(OsString::from_wide(&buf[..n as usize])))
    }
}
#[cfg(all(windows,feature="experimental-cloud-ingestion"))]
impl<'a> BorrowedArchiveLease<'a>{
    /// Native app must supply the actual ImporterHandle gate guard and its
    /// still-owned archive_lock File, not an arbitrary mutex or path.
    /// Caller retains both guards until writer callback returns.
    pub fn from_importer_guard(root:&crate::apple_archive_bindings::ArchiveGuard,install:&Path,
        _gate:&'a std::sync::MutexGuard<'_,()>,lock:&'a fs::File)->Result<Self,String>{
        use std::os::windows::fs::OpenOptionsExt;
        let meta=existing_install_metadata(root.root(),install)?;
        let expected=meta.join("import-worker.lock");
        if !validate(&expected,false)?{return Err("Writer lock unavailable".into())}
        // No CREATE, no delete sharing, no reparse follow, same physical ID.
        let probe=fs::OpenOptions::new().read(true).write(true).share_mode(3).custom_flags(0x00200000)
            .open(&expected).map_err(|e|e.to_string())?;
        let loan=Self{meta,lock,probe,_gate:std::marker::PhantomData};
        loan.validate(&loan.meta)?;
        Ok(loan)
    }
    pub(crate) fn validate(&self,meta:&Path)->Result<(),String>{
        let expected=meta.join("import-worker.lock");
        if self.meta!=meta||!validate(&expected,false)?
            ||cloud_lock_windows::path(self.lock)?!=expected||cloud_lock_windows::path(&self.probe)?!=expected
            ||cloud_lock_windows::id(self.lock)?!=cloud_lock_windows::id(&self.probe)?{
            return Err("Writer lock identity mismatch".into())
        }
        // Detect an unlocked matching handle; never relock/unlock the owner.
        match self.probe.try_lock(){
            Ok(())=>{self.probe.unlock().map_err(|e|e.to_string())?;Err("Actual archive writer lock is not held".into())},
            Err(std::fs::TryLockError::WouldBlock)=>Ok(()),
            Err(_)=>Err("Writer lock state unavailable".into())
        }
    }
}
#[cfg(all(not(windows),feature="experimental-cloud-ingestion"))]
impl<'a> BorrowedArchiveLease<'a>{
    pub fn from_importer_guard(_root:&crate::apple_archive_bindings::ArchiveGuard,_install:&Path,
        _gate:&'a std::sync::MutexGuard<'_,()>,_lock:&'a fs::File)->Result<Self,String>{
        Err("Held archive writer loan unavailable".into())
    }
    pub(crate) fn validate(&self,_meta:&Path)->Result<(),String>{Err("Held archive writer loan unavailable".into())}
}
#[cfg(feature="experimental-cloud-ingestion")]
pub(crate) enum CloudWriterLease<'a>{Owned(fs::File),Borrowed(&'a BorrowedArchiveLease<'a>)}
#[cfg(feature="experimental-cloud-ingestion")]
impl CloudWriterLease<'_>{
    pub(crate) fn current(&self,meta:&Path)->bool{
        match self{Self::Owned(f)=>f.metadata().is_ok(),Self::Borrowed(v)=>v.validate(meta).is_ok()}
    }
}
#[cfg(feature="experimental-cloud-ingestion")]
pub(crate) fn cloud_writer_lease<'a>(root:&Path,install:&Path,borrowed:Option<&'a BorrowedArchiveLease<'a>>)
    ->Result<(PathBuf,CloudWriterLease<'a>),String>{
    if let Some(loan)=borrowed{
        let meta=existing_install_metadata(root,install)?;
        loan.validate(&meta)?;
        return Ok((meta,CloudWriterLease::Borrowed(loan)))
    }
    let(meta,lock)=cloud_existing_writer(root,install)?;
    Ok((meta,CloudWriterLease::Owned(lock)))
}
pub fn existing_archive(root:&Path, install_data:&Path, previous_profile:&Path)->Result<bool,String>{
    let root=root.canonicalize().map_err(|e|e.to_string())?;
    let identity=root.to_str().ok_or("Invalid archive path")?;
    let key:String=Sha256::digest(identity.as_bytes()).iter().map(|b|format!("{b:02x}")).collect();
    for location in [install_data,previous_profile]{
        match fs::symlink_metadata(location){Err(e) if e.kind()==std::io::ErrorKind::NotFound=>continue,Err(e)=>return Err(e.to_string()),Ok(m) if m.is_dir()&&!m.file_type().is_symlink()=>{},Ok(_)=>return Err("Unsafe metadata location".into())}
        let location=location.canonicalize().map_err(|e|e.to_string())?;
        let parent=location.join("archives");
        if !validate(&parent,true)?{continue}
        let meta=parent.join(&key);
        if validate(&meta,true)?{
            checked_metadata(&meta,identity)?;
            return Ok(true)
        }
    }
    let legacy=root.join(".ifoto");
    if !validate(&legacy,true)?{return Ok(false)}
    let catalog=validate(&legacy.join("catalog.db"),false)?;
    let queue=validate(&legacy.join("queue.db"),false)?;
    if catalog!=queue{return Err("Incomplete legacy archive metadata; original files retained".into())}
    Ok(catalog&&queue)
}

/// Imported is the reserved originals directory of a demonstrably existing
/// archive, not a second library. An accidentally-created child catalog is
/// retained. If the child demonstrably has its own managed Imported tree and
/// existing catalog, it is a separate archive and remains explicitly accessible.
pub fn normalize_archive_selection(selected:&Path,install_data:&Path,previous_profile:&Path)->Result<PathBuf,String>{
    let selected=selected.canonicalize().map_err(|e|e.to_string())?;
    if !selected.is_dir(){return Err("Archive is not a directory".into())}
    if selected.file_name().and_then(|p|p.to_str()).is_some_and(|p|p.eq_ignore_ascii_case("imported")){
        if let Some(parent)=selected.parent(){
            if existing_archive(parent,install_data,previous_profile)?{
                let own=selected.join("imported");
                // Only a distinct child layout + its own exact metadata is
                // evidence of a genuinely independent archive. A mere empty
                // catalog created by the old bug is not enough to override parent.
                if let Ok(m)=fs::symlink_metadata(&own){
                    let ordinary=m.is_dir()&&!m.file_type().is_symlink()&&own.canonicalize().ok().is_some_and(|p|p.parent()==Some(selected.as_path())&&p.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case("imported")));
                    #[cfg(windows)]
                    let ordinary={use std::os::windows::fs::MetadataExt;ordinary&&m.file_attributes()&0x400==0};
                    if ordinary&&existing_archive(&selected,install_data,previous_profile)?{return Ok(selected)}
                }
                return Ok(parent.to_path_buf())
            }
        }
    }
    Ok(selected)
}

pub struct PreparedMetadata {
    pub path: PathBuf,
    /// Keep authoritative previous-profile layout/worker guards as long as the new archive
    /// is open. They prevent an older app concurrently importing into the stale database.
    pub rollback_locks: Vec<fs::File>,
}
/// Existing profile API retained for compatibility tests. New runtime must use
/// prepare_install_metadata, which prefers the previously authoritative profile.
pub fn prepare_local_metadata(root: &Path, local_data: &Path) -> Result<PathBuf, String> {
    Ok(prepare(root, local_data, None)?.path)
}
pub fn prepare_install_metadata(
    root: &Path,
    install_data: &Path,
    previous_profile: &Path,
) -> Result<PreparedMetadata, String> {
    prepare(root, install_data, Some(previous_profile))
}
fn prepare(
    root: &Path,
    new_data: &Path,
    previous_profile: Option<&Path>,
) -> Result<PreparedMetadata, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err("Archive is not a directory".into());
    }
    // App creates and validates installation data before calling this function.
    // Legacy public API still supports an explicit synthetic new data directory.
    if previous_profile.is_none() {
        fs::create_dir_all(new_data).map_err(|e| e.to_string())?;
    }
    let raw = fs::symlink_metadata(new_data).map_err(|e| e.to_string())?;
    if raw.file_type().is_symlink() || !raw.is_dir() {
        return Err("Unsafe installation metadata directory".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if raw.file_attributes() & 0x400 != 0 {
            return Err("Unsafe installation metadata directory".into());
        }
    }
    let new_data = new_data.canonicalize().map_err(|e| e.to_string())?;
    if !validate(&new_data, true)? || new_data.starts_with(&root) || root.starts_with(&new_data) {
        return Err("Choose an archive outside iPixly application data".into());
    }
    let identity = root.to_str().ok_or("Invalid archive path")?;
    let key: String = Sha256::digest(identity.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let parent = new_data.join("archives");
    ensure_dir(&parent)?;
    let meta = parent.join(&key);
    let _layout = lock_file(
        &parent.join(format!("{key}.layout.lock")),
        "Archive metadata is being opened in another process",
    )?;
    let exists = validate(&meta, true)?;
    if exists {
        checked_metadata(&meta, identity)?;
    }
    let mut rollback_locks = Vec::new();
    let mut profile_source = None;
    if let Some(old) = previous_profile {
        // Missing old profile is legitimate. Do not create it merely to migrate.
        match fs::symlink_metadata(old) {
            Ok(m) => {
                if !m.is_dir() || m.file_type().is_symlink() {
                    return Err("Previous application data is unsafe".into());
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if m.file_attributes() & 0x400 != 0 {
                        return Err("Previous application data is unsafe".into());
                    }
                }
                let old = old.canonicalize().map_err(|e| e.to_string())?;
                if old == new_data {
                    return Err("Old and new metadata locations coincide".into());
                }
                if old.starts_with(&root) || root.starts_with(&old) {
                    return Err("Previous metadata overlaps archive".into());
                }
                let old_parent = old.join("archives");
                if validate(&old_parent, true)? {
                    let old_meta = old_parent.join(&key);
                    // Hold even if this key is absent, to prevent an old version from
                    // concurrently creating stale metadata for this exact archive.
                    rollback_locks.push(lock_file(
                        &old_parent.join(format!("{key}.layout.lock")),
                        "Close the previous application instance before migration",
                    )?);
                    if validate(&old_meta, true)? {
                        if !exists {
                            checked_metadata(&old_meta, identity)?;
                        }
                        rollback_locks.push(lock_file(
                            &old_meta.join("import-worker.lock"),
                            "Close the previous application instance before migration",
                        )?);
                        profile_source = Some(old_meta);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    if exists {
        return Ok(PreparedMetadata {
            path: meta,
            rollback_locks,
        });
    }
    let legacy = root.join(".ifoto");
    let has_legacy = profile_source.is_none() && validate(&legacy, true)?;
    if has_legacy {
        files_safe(&legacy)?;
        rollback_locks.push(lock_file(
            &legacy.join("import-worker.lock"),
            "Close the previous application version before migrating metadata",
        )?);
    }
    let stage = tempfile::Builder::new()
        .prefix("metadata-migration-")
        .tempdir_in(&parent)
        .map_err(|e| e.to_string())?;
    let stage_path = stage.path().canonicalize().map_err(|e| e.to_string())?;
    if let Some(source) = profile_source {
        // Existing local-profile data is authoritative even if the archived .ifoto
        // looks newer or contains more media. Never silently recover the stale original.
        snapshot(&source.join(DBS[0]), &stage_path.join(DBS[0]), "assets")?;
        snapshot(&source.join(DBS[1]), &stage_path.join(DBS[1]), "jobs")?;
    } else if has_legacy {
        let catalog = validate(&legacy.join(DBS[0]), false)?;
        let queue = validate(&legacy.join(DBS[1]), false)?;
        if catalog != queue {
            return Err(
                "Legacy catalog or queue missing; do not replace incomplete metadata".into(),
            );
        }
        if catalog {
            snapshot(&legacy.join(DBS[0]), &stage_path.join(DBS[0]), "assets")?;
            snapshot(&legacy.join(DBS[1]), &stage_path.join(DBS[1]), "jobs")?;
        } else {
            for entry in fs::read_dir(&legacy).map_err(|e| e.to_string())? {
                if entry.map_err(|e| e.to_string())?.file_name() != "import-worker.lock" {
                    return Err("Legacy metadata incomplete; recover first".into());
                }
            }
        }
    }
    if !stage_path.join(DBS[0]).exists() {
        drop(crate::catalog::Catalog::open(&stage_path.join(DBS[0])).map_err(|e| e.to_string())?);
        drop(crate::jobs::JobManager::open(&stage_path.join(DBS[1])).map_err(|e| e.to_string())?);
    }
    inspect_db(&stage_path.join(DBS[0]), "assets")?;
    inspect_db(&stage_path.join(DBS[1]), "jobs")?;
    let mut marker = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(stage_path.join(MARKER))
        .map_err(|e| e.to_string())?;
    marker
        .write_all(identity.as_bytes())
        .and_then(|_| marker.sync_all())
        .map_err(|e| e.to_string())?;
    drop(marker);
    fs::rename(&stage_path, &meta).map_err(|e| e.to_string())?;
    Ok(PreparedMetadata {
        path: meta,
        rollback_locks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imported_alias_reuses_demonstrably_existing_parent_without_touching_child_catalog(){
        let dirs=tempfile::tempdir().unwrap();
        let root=dirs.path().join("archive");let imported=root.join("imported");let local=dirs.path().join("data");let previous=dirs.path().join("old");
        fs::create_dir_all(&imported).unwrap();
        assert_eq!(normalize_archive_selection(&imported,&local,&previous).unwrap(),imported.canonicalize().unwrap());
        let parent_meta=prepare_local_metadata(&root,&local).unwrap();
        let child_meta=prepare_local_metadata(&imported,&local).unwrap();
        let child_marker=fs::read(child_meta.join(MARKER)).unwrap();
        let catalog=crate::catalog::Catalog::open(&child_meta.join(DBS[0])).unwrap();
        let device=catalog.device("safari","synthetic",None).unwrap();
        let photo=catalog.upsert_asset(device,"child-kept","photo",None,None,true,false,false).unwrap();
        drop(catalog);
        assert_eq!(normalize_archive_selection(&imported,&local,&previous).unwrap(),root.canonicalize().unwrap());
        assert_eq!(prepare_local_metadata(&root,&local).unwrap(),parent_meta);
        assert_eq!(fs::read(child_meta.join(MARKER)).unwrap(),child_marker);
        assert_eq!(crate::catalog::Catalog::open(&child_meta.join(DBS[0])).unwrap().asset_id_by_uuid(device,"child-kept").unwrap(),Some(photo));
        // A real second archive created inside Imported has a separate media
        // subtree and remains openable across restart; no double normalization.
        let nested=imported.join("imported");fs::create_dir_all(&nested).unwrap();fs::write(nested.join("kept.jpg"),b"synthetic").unwrap();
        assert_eq!(normalize_archive_selection(&imported,&local,&previous).unwrap(),imported.canonicalize().unwrap());
        assert_eq!(normalize_archive_selection(&nested,&local,&previous).unwrap(),imported.canonicalize().unwrap());
        assert_eq!(fs::read(nested.join("kept.jpg")).unwrap(),b"synthetic");
    }
    #[test]
    fn legacy_parent_is_recognized_without_creating_install_metadata(){
        let dirs=tempfile::tempdir().unwrap();let root=dirs.path().join("archive");let imported=root.join("imported");
        fs::create_dir_all(&imported).unwrap();let legacy=root.join(".ifoto");
        drop(crate::catalog::Catalog::open(&legacy.join(DBS[0])).unwrap());drop(crate::jobs::JobManager::open(&legacy.join(DBS[1])).unwrap());
        let data=dirs.path().join("new");let old=dirs.path().join("old");
        assert_eq!(normalize_archive_selection(&imported,&data,&old).unwrap(),root.canonicalize().unwrap());
        assert!(!data.exists()&&!old.exists());
    }
    #[test]
    fn fresh_metadata_is_outside_archive_and_reopens() {
        let root = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let meta = prepare_local_metadata(root.path(), local.path()).unwrap();
        assert!(!root.path().join(".ifoto").exists());
        assert!(meta.join("catalog.db").is_file());
        assert_eq!(
            prepare_local_metadata(root.path(), local.path()).unwrap(),
            meta
        );
        assert!(prepare_local_metadata(root.path(), root.path()).is_err());
    }
    #[test]
    fn migration_preserves_catalog_queue_and_originals() {
        let root = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let legacy = root.path().join(".ifoto");
        let catalog = crate::catalog::Catalog::open(&legacy.join("catalog.db")).unwrap();
        let jobs = crate::jobs::JobManager::open(&legacy.join("queue.db")).unwrap();
        let device = catalog.device("safari", "synthetic", None).unwrap();
        let asset = catalog
            .upsert_asset(
                device,
                "test-asset",
                "photo",
                None,
                None,
                true,
                false,
                false,
            )
            .unwrap();
        jobs.enqueue_usb("synthetic", "DCIM/one.jpg", "imported/2026-12/one.jpg", 9)
            .unwrap();
        jobs.park_folder().unwrap();
        let before = jobs.queue_summary().unwrap();
        drop(catalog);
        drop(jobs);
        fs::write(root.path().join("original.jpg"), b"unchanged").unwrap();
        let meta = prepare_local_metadata(root.path(), local.path()).unwrap();
        let c = crate::catalog::Catalog::open(&meta.join("catalog.db")).unwrap();
        assert_eq!(
            c.asset_id_by_uuid(device, "test-asset").unwrap(),
            Some(asset)
        );
        let restored = crate::jobs::JobManager::open(&meta.join("queue.db")).unwrap();
        assert_eq!(restored.queue_summary().unwrap(), before);
        assert!(legacy.join("catalog.db").is_file());
        assert_eq!(
            fs::read(root.path().join("original.jpg")).unwrap(),
            b"unchanged"
        );
    }
    #[test]
    fn incomplete_legacy_or_active_worker_blocks_migration() {
        let root = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let legacy = root.path().join(".ifoto");
        drop(crate::catalog::Catalog::open(&legacy.join("catalog.db")).unwrap());
        assert!(prepare_local_metadata(root.path(), local.path()).is_err());
        drop(crate::jobs::JobManager::open(&legacy.join("queue.db")).unwrap());
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(legacy.join("import-worker.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        assert!(prepare_local_metadata(root.path(), local.path()).is_err());
        drop(lock);
        assert!(prepare_local_metadata(root.path(), local.path()).is_ok());
    }

    #[test]
    fn old_profile_is_authoritative_not_stale_archive_legacy() {
        let root = tempfile::tempdir().unwrap();
        let old = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        let original = root.path().join("original.jpg");
        fs::write(&original, b"original").unwrap();
        let legacy = root.path().join(".ifoto");
        let stale = crate::catalog::Catalog::open(&legacy.join("catalog.db")).unwrap();
        let d = stale.device("usb", "legacy", None).unwrap();
        stale
            .upsert_asset(d, "stale", "photo", None, None, false, false, false)
            .unwrap();
        drop(stale);
        drop(crate::jobs::JobManager::open(&legacy.join("queue.db")).unwrap());
        let previous = prepare_local_metadata(root.path(), old.path()).unwrap();
        let catalog = crate::catalog::Catalog::open(&previous.join("catalog.db")).unwrap();
        let device = catalog.device("usb", "authoritative", None).unwrap();
        let asset = catalog
            .upsert_asset(device, "current", "photo", None, None, true, false, false)
            .unwrap();
        let jobs = crate::jobs::JobManager::open(&previous.join("queue.db")).unwrap();
        jobs.enqueue_usb("synthetic", "DCIM/x.jpg", "imported/2026-12/x.jpg", 15)
            .unwrap();
        jobs.park_folder().unwrap();
        let before = jobs.queue_summary().unwrap();
        drop(jobs);
        drop(catalog);
        let migrated = prepare_install_metadata(root.path(), install.path(), old.path()).unwrap();
        let c = crate::catalog::Catalog::open(&migrated.path.join("catalog.db")).unwrap();
        assert_eq!(c.asset_id_by_uuid(device, "current").unwrap(), Some(asset));
        let j = crate::jobs::JobManager::open(&migrated.path.join("queue.db")).unwrap();
        assert_eq!(j.queue_summary().unwrap(), before);
        assert_eq!(fs::read(&original).unwrap(), b"original");
        assert!(previous.join("catalog.db").is_file() && legacy.join("catalog.db").is_file());
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(previous.join("import-worker.lock"))
            .unwrap();
        assert!(lock.try_lock().is_err());
        drop(c);
        drop(j);
        let path = migrated.path.clone();
        drop(migrated);
        assert!(lock.try_lock().is_ok());
        drop(lock);
        let reopened = prepare_install_metadata(root.path(), install.path(), old.path()).unwrap();
        assert_eq!(reopened.path, path);
    }
    #[test]
    fn active_or_incomplete_authoritative_profile_never_falls_back() {
        let root = tempfile::tempdir().unwrap();
        let old = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        let legacy = root.path().join(".ifoto");
        drop(crate::catalog::Catalog::open(&legacy.join("catalog.db")).unwrap());
        drop(crate::jobs::JobManager::open(&legacy.join("queue.db")).unwrap());
        let prev = prepare_local_metadata(root.path(), old.path()).unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(prev.join("import-worker.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        assert!(prepare_install_metadata(root.path(), install.path(), old.path()).is_err());
        drop(lock);
        fs::remove_file(prev.join("queue.db")).unwrap();
        assert!(prepare_install_metadata(root.path(), install.path(), old.path()).is_err());
        let count = fs::read_dir(install.path().join("archives"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().unwrap().is_dir())
            .count();
        assert_eq!(count, 0, "no empty/stale catalog should be published");
    }
}
