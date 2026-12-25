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
    pub token: String,
    pub device: Enrollment,
    pub archive: PathBuf,
    pub enabled: bool,
    pub label: String,
    pub network_key: Option<[u8; 32]>,
    pub last_sync: Option<String>,
}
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
        if schema > 3 {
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
        Ok(Self { db })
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
                "UPDATE apple_archive_binding SET enabled=1 WHERE device_key=?1",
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
    /// Backend-only cards. Export only token/label/archive/enabled to IPC;
    /// the device identity, certificate pin and network key stay native.
    pub fn records(&self) -> Result<Vec<BindingRecord>> {
        let mut q=self.db.prepare("SELECT device_id,certificate_pin,bonjour_service,archive_id,archive_path,dest_path,enabled,label,network_key,device_key,last_sync FROM apple_archive_binding ORDER BY label,device_key").map_err(|_|"binding_store_unavailable")?;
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
                })
            })
            .map_err(|_| "binding_store_unavailable")?;
        rows.map(|r| r.map_err(|_| "binding_store_unavailable"))
            .collect()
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
                "UPDATE apple_archive_binding SET enabled=?2 WHERE device_key=?1",
                params![rec.device.key().as_slice(), enabled],
            )
            .map_err(|_| "binding_store_unavailable")?;
        if n != 1 {
            return Err("device_not_enrolled");
        };
        Ok(())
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
    /// Disable without freeing or changing ownership. Reassignment must be a
    /// separate explicit action; it is intentionally not implemented here.
    pub fn disable(&self, device: &Enrollment) -> Result<()> {
        let key = device.key();
        let n=self.db.execute("UPDATE apple_archive_binding SET enabled=0 WHERE device_key=?1 AND device_id=?2 AND certificate_pin=?3",params![key.as_slice(),&device.id,device.pin.as_slice()]).map_err(|_|"binding_store_unavailable")?;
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
