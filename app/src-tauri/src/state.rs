//! Bridge between the Tauri app and ipixly-core (ТЗ §6).
//!
//! `Archive` owns one opened archive: the folder with originals, the SQLite
//! catalog, the import queue and the Store that guarantees atomic publishes.
//! Nothing in this module is simulated: every item shown in the UI comes from
//! the real catalog and the real bytes on disk.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use ipixly_core::catalog::{Catalog, ResourceKind};
use ipixly_core::jobs::JobManager;
use ipixly_core::store::Store;

/// Extensions considered media (ТЗ §4: photo and video originals).
const MEDIA_EXT: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "avif", "heic", "heif", "dng", "tiff", "tif", // images
    "mp4", "mov", "m4v", "webm", "avi", // videos
];

/// The opened archive: root folder + catalog + queue + store.
pub struct Archive {
    pub(crate) manual_identity: [u8; 32],
    pub root: PathBuf,
    pub meta: PathBuf,
    pub catalog: Catalog,
    pub store: Store,
    pub jobs: JobManager,
    pub browse: crate::folder_browse::FolderBrowse,
    _rollback_locks: Vec<std::fs::File>,
}

impl Archive {
    /// Open (or create) the archive at `root` and its `.ifoto` metadata.
    pub fn open(root: PathBuf) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|e| format!("не найти папку архива: {e}"))?;
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let meta = root.join(".ifoto");
        Self::open_at(root, meta, true)
    }

    /// Application data is isolated from media; existing legacy SQLite is
    /// snapshotted and kept intact until post-migration cleanup.
    pub fn open_local(root: PathBuf, local_data: PathBuf) -> Result<Self,String> {
        let root=root.canonicalize().map_err(|e| e.to_string())?;
        let meta=ipixly_core::metadata::prepare_local_metadata(&root, &local_data)?;
        Self::open_at(root,meta,true)
    }

    pub fn open_installed(root: PathBuf, data: &Path, previous_profile:&Path, browse: bool)->Result<Self,String>{
        let root=root.canonicalize().map_err(|e|e.to_string())?;
        let prepared=ipixly_core::metadata::prepare_install_metadata(&root,data,previous_profile)?;
        let mut archive=Self::open_at(root,prepared.path,browse)?;
        archive._rollback_locks=prepared.rollback_locks;
        Ok(archive)
    }

    fn open_at(root:PathBuf, meta:PathBuf, browse_now: bool)->Result<Self,String>{
        let manual_identity = ipixly_core::apple_archive_bindings::ArchiveGuard::open(&root)
            .and_then(|guard| guard.manual_archive_token()).map_err(|_| "Архив недоступен")?;
        let staging=ipixly_core::service_paths::staging(&root).map_err(|e|e.to_string())?;
        for path in [&meta, &staging] {
            if let Ok(m)=std::fs::symlink_metadata(path) { if !m.file_type().is_dir() || path.canonicalize().ok().is_none_or(|p|p!=*path) {return Err("Папка метаданных или временных файлов не должна быть ссылкой".into());} }
        }
        std::fs::create_dir_all(&meta).map_err(|e| e.to_string())?;
        for name in ["catalog.db","catalog.db-wal","catalog.db-shm","queue.db","queue.db-wal","queue.db-shm","import-worker.lock"] {
            let path=meta.join(name);
            if let Ok(m)=std::fs::symlink_metadata(&path) {
                if !m.file_type().is_file() || path.canonicalize().ok().as_ref()!=Some(&path) {
                    return Err("Небезопасный файл метаданных архива".into());
                }
            }
        }
        let catalog = Catalog::open(&meta.join("catalog.db")).map_err(|e| e.to_string())?;
        let store = Store::new(&root).map_err(|e| e.to_string())?;
        let jobs = JobManager::open(&meta.join("queue.db")).map_err(|e| e.to_string())?;
        let browse = if browse_now {
            crate::folder_browse::FolderBrowse::start_prioritized(root.clone(), catalog.latest_browse_paths(256).unwrap_or_default())
        } else {
            crate::folder_browse::FolderBrowse::deferred(root.clone())
        };
        Ok(Self { manual_identity, root, meta, catalog, store, jobs, browse, _rollback_locks:Vec::new() })
    }

    /// Bytes free on the archive drive.
    pub fn free_bytes(&self) -> u64 {
        fs4::available_space(&self.root).unwrap_or(0)
    }

    /// Import every media file under `source`, returning per-run statistics.
    /// Duplicates by hash are skipped, originals are never overwritten.
    pub fn import_folder(&self, source: &Path) -> ImportStats {
        let mut stats = ImportStats::default();
        for entry in WalkDir::new(source)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if !path.is_file() || !is_media(path) {
                continue;
            }
            stats.scanned += 1;
            match self.import_file(path) {
                Ok(true) => stats.imported += 1,
                Ok(false) => stats.duplicates += 1,
                Err(why) => {
                    stats.failed += 1;
                    stats.errors.push(format!("{}: {why}", path.display()));
                }
            }
        }
        stats
    }

    /// Publish one file into the archive and record it. `Ok(true)` = new,
    /// `Ok(false)` = the same bytes are already in the archive.
    fn import_file(&self, path: &Path) -> Result<bool, String> {
        let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        let sha = sha256_file(path)?;
        if let Some(previous) = self.catalog.find_resource_by_hash(&sha).map_err(|e| e.to_string())? {
            // A catalog row is not proof that the original still exists.
            // Preserve its asset ID and all metadata when restoring missing bytes.
            match self.store.verify(&previous.rel_path, previous.size, &sha).map_err(|e| e.to_string())? {
                Some(true) => return Ok(false),
                Some(false) => return Err(format!("Архивная копия повреждена: {}. Исходник не перезаписан.", previous.rel_path)),
                None => {
                    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
                    self.store.publish_checked(file, &previous.rel_path, previous.size, &sha).map_err(|e| e.to_string())?;
                    return Ok(true);
                }
            }
        }

        let mtime = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .unwrap_or_else(|_| SystemTime::now());
        let (ym, iso) = date_of(mtime);

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let rel = format!("imported/{ym}/{name}");

        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let stored = self
            .store
            .publish_checked(file, &rel, size, &sha)
            .map_err(|e| e.to_string())?;

        // One source: a plain folder on this PC (ТЗ adapters: `safari` is the
        // manual drag-and-drop import; a folder picker is the same channel).
        let device = self
            .catalog
            .device("safari", "local-folder", Some("Папка на ПК"))
            .map_err(|e| e.to_string())?;
        let kind = if is_video(path) { "video" } else { "photo" };
        let asset = self
            .catalog
            .upsert_asset(device, &format!("sha256-{sha}"), kind, Some(&iso), None, false, false, false)
            .map_err(|e| e.to_string())?;
        self.catalog
            .record_resource(asset, ResourceKind::Original, &stored.rel_path, stored.size, &stored.sha256)
            .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Absolute path of a catalog item, for the frontend asset protocol.
    pub fn abs_path_of(&self, rel: &str) -> String {
        self.root.join(rel).to_string_lossy().into_owned()
    }
}

/// A manual queue may outlive the archive currently displayed by the window.
#[derive(Clone)]
pub(crate) struct ManualArchive {
    pub identity: [u8; 32],
    pub root: PathBuf,
    pub meta: PathBuf,
    pub worker: Arc<crate::importer::ImporterHandle>,
}

impl ManualArchive {
    pub(crate) fn jobs(&self, read_only: bool) -> Result<JobManager, String> {
        let identity = ipixly_core::apple_archive_bindings::ArchiveGuard::open(&self.root)
            .and_then(|guard| guard.manual_archive_token()).ok();
        if identity != Some(self.identity) { return Err("Архив недоступен или изменился".into()); }
        let path = self.meta.join("queue.db");
        if path.canonicalize().ok().as_ref() != Some(&path) {
            return Err("Очередь архива недоступна".into());
        }
        JobManager::open_existing(&path, read_only).map_err(|_| "Очередь архива недоступна".into())
    }
}

pub(crate) const MAX_MANUAL_ARCHIVES: usize = 3;

/// The view is selected independently of the resident import workers.
#[derive(Default)]
pub struct AppState {
    pub archive: Option<Archive>,
    pub startup_error: Option<String>,
    selected_folder: Option<PathBuf>,
    /// Handle of the background import worker for the opened archive.
    pub importer: Option<Arc<crate::importer::ImporterHandle>>,
    pub(crate) background: Vec<ManualArchive>,
}

impl AppState {
    pub(crate) fn selected_manual(&self) -> Option<ManualArchive> {
        let archive = self.archive.as_ref()?;
        Some(ManualArchive {
            identity: archive.manual_identity,
            root: archive.root.clone(),
            meta: archive.meta.clone(),
            worker: self.importer.clone()?,
        })
    }

    pub(crate) fn select_manual_archive(&mut self, archive: Archive, worker: Arc<crate::importer::ImporterHandle>) {
        self.background.retain(|resident| resident.root != archive.root);
        if let Some(previous) = self.selected_manual().filter(|previous| previous.root != archive.root) {
            self.background.push(previous);
        }
        self.importer = Some(worker);
        self.archive = Some(archive);
    }

    pub(crate) fn manual_archives(&self) -> Vec<ManualArchive> {
        self.selected_manual().into_iter().chain(self.background.iter().cloned()).collect()
    }

    pub(crate) fn archive_worker(&self, root: &Path, meta: &Path) -> Option<Arc<crate::importer::ImporterHandle>> {
        if self.archive.as_ref().is_some_and(|a| a.root == root && a.meta == meta) {
            return self.importer.clone();
        }
        self.background.iter().find(|a| a.root == root && a.meta == meta).map(|a| a.worker.clone())
    }

    /// The oldest finished background worker can be released. An unfinished
    /// or paused queue retains both its writer lease and in-memory USB grants.
    pub(crate) fn free_manual_slot(&mut self) -> Result<(), String> {
        if self.background.len() + usize::from(self.importer.is_some()) < MAX_MANUAL_ARCHIVES {
            return Ok(());
        }
        let slot = self.background.iter().position(|a| {
            let Ok(gate) = a.worker.gate.try_lock() else { return false };
            if a.worker.resetting.load(std::sync::atomic::Ordering::Acquire) { return false }
            let Ok(jobs) = a.jobs(true) else { return false };
            if jobs.folder_pending().ok() != Some(0) || jobs.cancellation_requested().ok() != Some(false) {
                return false;
            }
            a.worker.retire_locked(&gate);
            true
        }).ok_or("Дождитесь окончания одного из фоновых импортов")?;
        self.background.remove(slot);
        Ok(())
    }

    // Only the native folder picker can provide this one-time authorization.
    pub fn clear_folder_selection(&mut self) {
        self.selected_folder = None;
    }

    pub fn select_folder(&mut self, path: PathBuf) -> Result<PathBuf, String> {
        self.clear_folder_selection();
        let canonical = path.canonicalize().map_err(|e| e.to_string())?;
        if !canonical.is_dir() { return Err("Выберите существующую папку.".into()); }
        self.selected_folder = Some(canonical.clone());
        Ok(canonical)
    }

    pub fn consume_selected_folder(&mut self, requested: &Path) -> Result<PathBuf, String> {
        let selected = self.selected_folder.take().ok_or("Сначала выберите папку в системном диалоге.")?;
        let canonical = requested.canonicalize().map_err(|e| e.to_string())?;
        if canonical != selected || !canonical.is_dir() {
            return Err("Папка не совпадает с последним выбором пользователя.".into());
        }
        Ok(canonical)
    }
}

/// Statistics of one import run, shown in the UI toast.
#[derive(Default, Serialize)]
pub struct ImportStats {
    pub scanned: u32,
    pub imported: u32,
    pub duplicates: u32,
    pub failed: u32,
    pub errors: Vec<String>,
}

pub(crate) fn is_media(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    MEDIA_EXT.contains(&ext.as_str())
}

pub(crate) fn is_video(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "webm" | "avi")
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    use std::io::Read;
    loop {
        let read = file.read(&mut buf).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// UTC date parts for a SystemTime: ("YYYY-MM", "YYYY-MM-DDTHH:MM:SSZ").
/// Uses the standard civil-from-days algorithm (no chrono dependency).
pub(crate) fn date_of(t: SystemTime) -> (String, String) {
    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86400);
    let secs_of_day = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let hh = secs_of_day / 3600;
    let mm = (secs_of_day % 3600) / 60;
    let ss = secs_of_day % 60;
    (
        format!("{y:04}-{m:02}"),
        format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z"),
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as i64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_archive_worker_uses_migrated_queue_without_legacy_writes() {
        let root=tempfile::tempdir().unwrap();
        let local=tempfile::tempdir().unwrap();
        {
            let old=Archive::open(root.path().to_path_buf()).unwrap();
            old.jobs.enqueue_usb("synthetic","DCIM/a.jpg","imported/2026-12/a.jpg",12).unwrap();
            old.jobs.park_folder().unwrap();
            assert_eq!(old.jobs.queue_summary().unwrap().paused,1);
        }
        let archive=Archive::open_local(root.path().to_path_buf(),local.path().to_path_buf()).unwrap();
        assert!(archive.meta.starts_with(local.path().canonicalize().unwrap()));
        assert_eq!(archive.jobs.queue_summary().unwrap().paused,1);
        let w=crate::importer::spawn_importer_at(|_|{},archive.root.clone(),archive.meta.clone(),vec![]).unwrap();
        assert!(w.progress().paused);
        archive.jobs.enqueue_usb("synthetic","DCIM/b.jpg","imported/2026-12/b.jpg",15).unwrap();
        assert_eq!(archive.jobs.queue_summary().unwrap().total,2);
        let old=JobManager::open(&archive.root.join(".ifoto/queue.db")).unwrap();
        assert_eq!(old.queue_summary().unwrap().total,1);
        w.stop.store(true,std::sync::atomic::Ordering::Release);
        w.wake();
    }

    #[test]
    fn folder_selection_is_exact_and_one_time() {
        let selected = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let mut state = AppState::default();
        assert!(state.consume_selected_folder(selected.path()).is_err());
        state.select_folder(selected.path().to_path_buf()).unwrap();
        assert!(state.consume_selected_folder(outside.path()).is_err());
        assert!(state.consume_selected_folder(selected.path()).is_err());
        state.select_folder(selected.path().to_path_buf()).unwrap();
        assert_eq!(state.consume_selected_folder(selected.path()).unwrap(), selected.path().canonicalize().unwrap());
        assert!(state.consume_selected_folder(selected.path()).is_err());
        state.select_folder(selected.path().to_path_buf()).unwrap();
        state.clear_folder_selection();
        assert!(state.consume_selected_folder(selected.path()).is_err());
    }

    #[test]
    fn reimport_restores_missing_original_and_preserves_asset() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("a.jpg"), b"synthetic-photo").unwrap();
        let archive = Archive::open(root.path().to_path_buf()).unwrap();
        assert_eq!(archive.import_folder(source.path()).imported, 1);
        let row = archive.catalog.library().unwrap().remove(0);
        archive.catalog.set_favorite(row.asset_id, true).unwrap();
        let path = root.path().join(&row.rel_path);
        std::fs::remove_file(&path).unwrap();
        let stats = archive.import_folder(source.path());
        assert_eq!((stats.imported, stats.duplicates, stats.failed), (1, 0, 0));
        assert_eq!(std::fs::read(&path).unwrap(), b"synthetic-photo");
        let rows = archive.catalog.library().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].asset_id, row.asset_id);
        assert!(rows[0].favorite);
        // Never overwrite an existing damaged original; report an error.
        std::fs::write(&path, b"changed-on-disk").unwrap();
        let stats = archive.import_folder(source.path());
        assert_eq!((stats.imported, stats.duplicates, stats.failed), (0, 0, 1));
        assert_eq!(std::fs::read(&path).unwrap(), b"changed-on-disk");
    }

    #[test]
    fn import_dedups_and_lists_real_core() {
        let source = tempfile::tempdir().unwrap();
        let archive_dir = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("a.jpg"), b"bytes of photo a").unwrap();
        std::fs::write(source.path().join("b.mov"), b"bytes of video b").unwrap();
        std::fs::write(source.path().join("notes.txt"), b"not media").unwrap();
        std::fs::create_dir(source.path().join("sub")).unwrap();
        std::fs::write(source.path().join("sub").join("a.jpg"), b"bytes of photo a").unwrap();

        let archive = Archive::open(archive_dir.path().to_path_buf()).unwrap();

        let stats = archive.import_folder(source.path());
        assert_eq!(stats.scanned, 3, "txt skipped, 3 media found");
        assert_eq!(stats.imported, 2, "photo a + video b");
        assert_eq!(stats.duplicates, 1, "same bytes in sub/ is one duplicate");
        assert_eq!(stats.failed, 0);
        assert!(stats.errors.is_empty());

        // Real catalog sees both items with real paths.
        let library: Vec<ipixly_core::catalog::LibraryItem> = archive.catalog.library().unwrap();
        assert_eq!(library.len(), 2);
        assert!(library.iter().all(|i| i.rel_path.starts_with("imported/")));

        // The bytes are really on disk under the archive root.
        for item in &library {
            let abs = archive_dir.path().join(&item.rel_path);
            assert!(abs.is_file(), "{} missing", abs.display());
        }

        // Reimport of the same folder changes nothing: all duplicates.
        let again = archive.import_folder(source.path());
        assert_eq!(again.imported, 0);
        assert_eq!(again.duplicates, 3);

        // Text search works on the real catalog (LIKE over path/uuid/kind).
        let found = archive.catalog.search("a.jpg").unwrap();
        assert_eq!(found.len(), 1);
        let none = archive.catalog.search("no-such-file").unwrap();
        assert!(none.is_empty());

        // Favorite flag round-trips through the real catalog.
        let first = library[0].asset_id;
        archive.catalog.set_favorite(first, true).unwrap();
        let with_fav = archive.catalog.library().unwrap();
        assert!(with_fav.iter().any(|i| i.asset_id == first && i.favorite));
    }
}