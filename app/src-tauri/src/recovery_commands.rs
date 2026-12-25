//! Explicit archive recovery: scan only the native-selected open archive's
//! imported/ tree; never move/copy/remove originals, never reindex metadata
//! folders, never guess Apple album/Live Photo metadata.
use crate::{
    importer::ImporterHandle,
    state::{AppState, is_media, is_video},
};
use ifoto_core::catalog::{Catalog, RecoveredOriginal};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

#[derive(Default, Debug, Serialize)]
pub struct RecoveryReport {
    pub scanned: usize,
    pub quick_matched: usize,
    pub hashed: usize,
    pub full_verify: bool,
    pub imported_missing: bool,
    pub skipped_non_media: usize,
    pub indexed: usize,
    pub already_indexed: usize,
    pub duplicates: usize,
    pub conflicts: usize,
    pub skipped_unsafe: usize,
    pub unreadable: usize,
}
fn valid_name(path: &Path) -> bool {
    let Some(n) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    !n.is_empty()
        && n != "."
        && n != ".."
        && !n.ends_with(['.', ' '])
        && !n.contains([':', '\\', '/'])
        && !n.chars().any(char::is_control)
        && !n.eq_ignore_ascii_case(".ifoto")
        && !n.eq_ignore_ascii_case(".ifoto-staging")
}
fn ordinary(path: &Path, dir: bool) -> bool {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if (dir && !m.is_dir()) || (!dir && !m.is_file()) || m.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        } // all reparse points, including junctions
    }
    path.canonicalize().ok().as_ref() == Some(&path.to_path_buf())
}
#[cfg(windows)]
pub(crate) fn checked_handle(path: &Path, dir: bool) -> std::io::Result<File> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut c_void,
            path: *mut u16,
            count: u32,
            flags: u32,
        ) -> u32;
        fn GetFileInformationByHandle(handle: *mut c_void, info: *mut u32) -> i32;
    }
    let bad = || std::io::Error::other("unsafe recovery file");
    if !ordinary(path, dir) {
        return Err(bad());
    }
    // Directory ancestors held without FILE_SHARE_DELETE during traversal;
    // media handles deny writers/deleters while hashing. Final component
    // opened with OPEN_REPARSE_POINT, never follows a switched symlink.
    let f = OpenOptions::new()
        .read(true)
        .share_mode(if dir { 3 } else { 1 })
        .custom_flags(0x0020_0000 | if dir { 0x0200_0000 } else { 0 })
        .open(path)?;
    let m = f.metadata()?;
    if m.file_attributes() & 0x400 != 0 || (dir && !m.is_dir()) || (!dir && !m.is_file()) {
        return Err(bad());
    }
    let handle = f.as_raw_handle();
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, 0) };
    if n == 0 || n as usize >= buf.len() {
        return Err(bad());
    }
    let actual = PathBuf::from(OsString::from_wide(&buf[..n as usize]));
    if actual != path || !ordinary(path, dir) {
        return Err(bad());
    }
    if !dir {
        // BY_HANDLE_FILE_INFORMATION is 13 DWORDs; numberOfLinks is #10.
        // Reject hard-link aliases too: bytes might also belong outside archive.
        let mut info = [0u32; 13];
        if unsafe { GetFileInformationByHandle(handle, info.as_mut_ptr()) } == 0 || info[10] != 1 {
            return Err(bad());
        }
    }
    Ok(f)
}
#[cfg(not(windows))]
pub(crate) fn checked_handle(path: &Path, dir: bool) -> std::io::Result<File> {
    use std::os::unix::fs::MetadataExt;
    if !ordinary(path, dir) {
        return Err(std::io::Error::other("unsafe recovery file"));
    }
    let f = OpenOptions::new().read(true).open(path)?;
    let m = f.metadata()?;
    let a = std::fs::symlink_metadata(path)?;
    if !ordinary(path, dir) || m.dev() != a.dev() || m.ino() != a.ino() || (!dir && m.nlink() != 1)
    {
        return Err(std::io::Error::other("unsafe recovery file"));
    }
    Ok(f)
}
fn relative_path(root: &Path, path: &Path) -> std::io::Result<String> {
    Ok(path.strip_prefix(root)
        .map_err(|_| std::io::Error::other("invalid archive path"))?
        .iter()
        .map(|p| p.to_str().ok_or(std::io::Error::other("invalid archive path")))
        .collect::<std::io::Result<Vec<_>>>()?
        .join("/"))
}
type KnownPaths = std::collections::HashMap<String, std::collections::BTreeSet<u64>>;
fn scan_one(root: &Path, path: &Path, stop: &AtomicBool) -> std::io::Result<RecoveredOriginal> {
    let mut f = checked_handle(path, false)?;
    let before = f.metadata()?;
    if before.len() == 0 || before.len() > i64::MAX as u64 {
        return Err(std::io::Error::other("invalid file size"));
    }
    let mut hasher = Sha256::new();
    let mut count = 0u64;
    let mut buf = [0u8; 128 * 1024];
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::other("archive closed"));
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        count = count
            .checked_add(n as u64)
            .ok_or(std::io::Error::other("size overflow"))?;
        if count > before.len() {
            return Err(std::io::Error::other("file grew"));
        }
        hasher.update(&buf[..n]);
    }
    let after = f.metadata()?;
    if count != before.len()
        || after.len() != before.len()
        || after.modified()? != before.modified()?
        || !ordinary(path, false)
    {
        return Err(std::io::Error::other("archive file changed"));
    }
    let rel_path = relative_path(root,path)?;
    Ok(RecoveredOriginal {
        rel_path,
        size: count,
        sha256: hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        is_video: is_video(path),
    })
}
fn walk(
    root: &Path,
    dir: &Path,
    depth: usize,
    stop: &AtomicBool,
    report: &mut RecoveryReport,
    rows: &mut Vec<RecoveredOriginal>,
    known: Option<&KnownPaths>,
) -> Result<(), String> {
    if stop.load(Ordering::Acquire) {
        return Err("Архив закрыт".into());
    }
    if depth > 64 || !ordinary(dir, true) {
        report.skipped_unsafe += 1;
        return Ok(());
    }
    let Ok(_hold) = checked_handle(dir, true) else {
        report.skipped_unsafe += 1;
        return Ok(());
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => {
            report.unreadable += 1;
            return Ok(());
        }
    };
    // Deterministic first path for exact duplicate hashes; other originals
    // stay physically untouched. No file-level names returned to the UI.
    let mut list = Vec::new();
    for entry in entries {
        match entry {
            Ok(e) => list.push(e.path()),
            Err(_) => report.unreadable += 1,
        }
    }
    list.sort();
    for p in list {
        if stop.load(Ordering::Acquire) {
            return Err("Архив закрыт".into());
        }
        if !valid_name(&p) {
            report.skipped_unsafe += 1;
            continue;
        }
        let m = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(_) => {
                report.unreadable += 1;
                continue;
            }
        };
        if m.is_dir() {
            // Directory scope test uses a synthetic final name only; no new file
            // is opened or created. Prevent nested archive enumeration/hash.
            let scoped=relative_path(root,&p).ok().is_some_and(|rel|crate::folder_browse::within_archive_scope(root,&format!("{rel}/placeholder.jpg")));
            if !scoped{report.skipped_unsafe+=1;continue}
            walk(root, &p, depth + 1, stop, report, rows, known)?;
        } else if ordinary(&p, false) {
            if !is_media(&p) {
                report.skipped_non_media += 1;
                continue;
            }
            if !relative_path(root,&p).ok().is_some_and(|rel|crate::folder_browse::within_archive_scope(root,&rel)){report.skipped_unsafe+=1;continue}
            report.scanned += 1;
            // Quick recovery compares registered paths/sizes without claiming
            // byte integrity. Unknown originals still require SHA-256.
            if let Some(sizes)=known.and_then(|k|relative_path(root,&p).ok().and_then(|rel|k.get(&rel))){
                match checked_handle(&p,false).and_then(|f|f.metadata()){
                    Ok(m) if m.len()>0 && sizes.len()==1 && sizes.contains(&m.len()) => report.quick_matched+=1,
                    Ok(_) => report.conflicts+=1,
                    Err(_) => report.unreadable+=1,
                }
                continue;
            }
            match scan_one(root, &p, stop) {
                Ok(row) => {report.hashed+=1;rows.push(row)},
                Err(_) => report.unreadable += 1,
            }
        } else {
            report.skipped_unsafe += 1
        }
    }
    Ok(())
}
fn repair_mode(root: &Path, catalog: &mut Catalog, stop: &AtomicBool, full_verify:bool) -> Result<RecoveryReport, String> {
    let mut report = RecoveryReport { full_verify, ..Default::default() };
    let mut rows = Vec::new();
    let known=if full_verify{None}else{
        let mut paths=KnownPaths::new();
        for r in catalog.all_resources().map_err(|_|"Каталог недоступен")?{
            paths.entry(r.rel_path).or_default().insert(r.size);
        }
        Some(paths)
    };
    let _root_hold = checked_handle(root, true).map_err(|_| "Небезопасная папка архива")?;
    let imported = root.join("imported");
    match std::fs::symlink_metadata(&imported) {
        Ok(_) => walk(root, &imported, 0, stop, &mut report, &mut rows, known.as_ref())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            report.imported_missing = true;
            return Ok(report);
        }
        Err(_) => return Err("Не удалось открыть imported".into()),
    }
    if stop.load(Ordering::Acquire) {
        return Err("Архив закрыт".into());
    }
    let c = catalog
        .recover_originals(&rows)
        .map_err(|_| "Не удалось дополнить каталог; оригиналы не изменены")?;
    report.indexed = c.indexed;
    report.already_indexed = c.already_indexed;
    report.duplicates = c.duplicates;
    report.conflicts += c.conflicts;
    Ok(report)
}
#[cfg(test)]
fn repair(root: &Path, catalog:&mut Catalog, stop:&AtomicBool)->Result<RecoveryReport,String>{
    repair_mode(root,catalog,stop,true)
}
fn authorized(
    state: &Mutex<AppState>,
    archive_path: &str,
) -> Result<(PathBuf, Arc<ImporterHandle>), String> {
    let guard = state.lock().map_err(|_| "Архив недоступен")?;
    let a = guard.archive.as_ref().ok_or("Откройте архив")?;
    if a.root.to_string_lossy() != archive_path {
        return Err("Активный архив изменён".into());
    }
    Ok((
        a.root.clone(),
        guard.importer.clone().ok_or("Очередь недоступна")?,
    ))
}
fn run_selected_mode(
    root: PathBuf,
    meta: PathBuf,
    worker: Arc<ImporterHandle>,
    selected: PathBuf,
    full_verify: bool,
) -> Result<RecoveryReport, String> {
    if selected.canonicalize().ok().as_ref() != Some(&root) || !ordinary(&root, true) {
        return Err("Выберите именно активную папку архива iPixly".into());
    }
    let _gate = worker
        .gate
        .try_lock()
        .map_err(|_| "Дождитесь завершения текущего импорта и повторите")?;
    if worker.stop.load(Ordering::Acquire) {
        return Err("Архив закрыт".into());
    }
    // Metadata belongs to the opened archive, not an inferred folder.
    let _meta_hold = checked_handle(&meta, true).map_err(|_| "Небезопасная папка каталога")?;
    for name in ["catalog.db", "catalog.db-wal", "catalog.db-shm"] {
        let p = meta.join(name);
        match std::fs::symlink_metadata(&p) {
            Ok(_) if !ordinary(&p, false) => return Err("Небезопасный файл каталога".into()),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err("Каталог недоступен".into());
            }
            _ => {}
        }
    }
    let mut catalog = Catalog::open(&meta.join("catalog.db"))
        .map_err(|_| "Каталог не читается. Повреждённый каталог не заменён.")?;
    repair_mode(&root, &mut catalog, &worker.stop, full_verify)
}
#[cfg(test)]
fn run_selected(root:PathBuf,meta:PathBuf,worker:Arc<ImporterHandle>,selected:PathBuf)->Result<RecoveryReport,String>{
    run_selected_mode(root,meta,worker,selected,true)
}
/// A separate native folder picker is confirmation: callers cannot supply
/// a new root as a string. A saved/auto-opened archive also needs this picker.
#[tauri::command]
pub async fn recover_archive(
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
    archive_path: String,
    full_verify: Option<bool>,
) -> Result<Option<RecoveryReport>, String> {
    let (root, worker) = authorized(&state, &archive_path)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(folder) = app
            .dialog()
            .file()
            .set_directory(&root)
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let selected = folder
            .into_path()
            .map_err(|_| "Не удалось выбрать папку архива")?;
        // Revalidate after modal picker. The worker gate protects the transaction
        // while AppState is released so gallery navigation stays responsive.
        let current = app.state::<Mutex<AppState>>();
        let guard = current.lock().map_err(|_| "Архив недоступен")?;
        if guard.archive.as_ref().is_none_or(|a| a.root != root)
            || guard
                .importer
                .as_ref()
                .is_none_or(|w| !Arc::ptr_eq(w, &worker))
        {
            return Err("Активный архив изменён".into());
        }
        let meta=guard.archive.as_ref().unwrap().meta.clone();
        drop(guard);
        run_selected_mode(root,meta,worker,selected,full_verify.unwrap_or(false)).map(Some)
    })
    .await
    .map_err(|_| "Восстановление прервано")?
}
#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> (tempfile::TempDir, PathBuf, Catalog) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("imported/2020-01")).unwrap();
        let catalog = Catalog::open(&root.join(".ifoto/catalog.db")).unwrap();
        (d, root, catalog)
    }
    #[test]
    fn original_files_bytes_untouched_and_catalog_recovered() {
        let (_d, r, mut c) = root();
        let a = r.join("imported/2020-01/a.jpg");
        let b = r.join("imported/2020-01/b.jpg");
        let v = r.join("imported/2020-01/v.mov");
        std::fs::write(&a, b"photo").unwrap();
        std::fs::write(&b, b"photo").unwrap();
        std::fs::write(&v, b"video").unwrap();
        std::fs::write(r.join("outside.jpg"), b"not archive").unwrap();
        std::fs::write(r.join("imported/not-media.txt"), b"not media").unwrap();
        std::fs::create_dir_all(r.join("imported/.ifoto")).unwrap();
        std::fs::write(r.join("imported/.ifoto/internal.jpg"), b"not media").unwrap();
        let stop = AtomicBool::new(false);
        let report = repair(&r, &mut c, &stop).unwrap();
        assert_eq!(
            (
                report.scanned,
                report.indexed,
                report.duplicates,
                report.skipped_unsafe
            ),
            (3, 2, 1, 1)
        );
        assert_eq!(report.skipped_non_media, 1);
        assert!(!report.imported_missing);
        assert_eq!(std::fs::read(&a).unwrap(), b"photo");
        assert_eq!(std::fs::read(&b).unwrap(), b"photo");
        assert_eq!(std::fs::read(&v).unwrap(), b"video");
        let items = c.library().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.taken_at_utc.is_none()));
        assert!(items.iter().any(|i| i.kind == "video"));
        let again = repair(&r, &mut c, &stop).unwrap();
        assert_eq!(
            (again.indexed, again.already_indexed, again.duplicates),
            (0, 2, 1)
        );
        assert_eq!(c.library().unwrap(), items);
    }
    #[test]
    fn recovery_does_not_hash_or_register_another_archive(){
        let (_d,r,mut c)=root();
        for p in ["imported/old-child/imported","imported/imported","Other iPhone/imported"]{std::fs::create_dir_all(r.join(p)).unwrap();}
        for p in ["imported/2020-01/own.jpg","imported/old-child/imported/foreign.jpg","imported/imported/foreign.jpg","Other iPhone/imported/foreign.jpg","outside.jpg"]{std::fs::write(r.join(p),p.as_bytes()).unwrap();}
        let report=repair_mode(&r,&mut c,&AtomicBool::new(false),true).unwrap();
        assert_eq!((report.scanned,report.hashed,report.indexed),(1,1,1));
        assert_eq!(c.library().unwrap()[0].rel_path,"imported/2020-01/own.jpg");
        assert_eq!(std::fs::read(r.join("imported/imported/foreign.jpg")).unwrap(),b"imported/imported/foreign.jpg");
    }
    #[test]
    fn quick_recovery_hashes_only_new_files_and_keeps_full_check_explicit() {
        let (_d,r,mut c)=root();
        let old=r.join("imported/2020-01/a.jpg");
        std::fs::write(&old,b"alpha").unwrap();
        let stop=AtomicBool::new(false);
        assert_eq!(repair_mode(&r,&mut c,&stop,false).unwrap().hashed,1);
        std::fs::write(&old,b"omega").unwrap(); // same size, different contents
        std::fs::write(r.join("imported/2020-01/b.jpg"),b"new").unwrap();
        let quick=repair_mode(&r,&mut c,&stop,false).unwrap();
        assert_eq!((quick.quick_matched,quick.hashed,quick.indexed,quick.conflicts),(1,1,1,0));
        assert!(!quick.full_verify);
        let full=repair_mode(&r,&mut c,&stop,true).unwrap();
        assert_eq!((full.quick_matched,full.hashed,full.conflicts),(0,2,1));
        assert!(full.full_verify);
    }
    #[test]
    fn ignores_hardlink_alias_and_unreadable_zero_file() {
        let (_d, r, mut c) = root();
        let external = tempfile::tempdir().unwrap();
        let p = external.path().join("private.jpg");
        std::fs::write(&p, b"external").unwrap();
        let link = r.join("imported/linked.jpg");
        std::fs::hard_link(&p, &link).unwrap();
        std::fs::write(r.join("imported/zero.jpg"), b"").unwrap();
        let report = repair(&r, &mut c, &AtomicBool::new(false)).unwrap();
        assert_eq!(report.indexed, 0);
        assert_eq!(report.unreadable, 2);
        assert!(c.library().unwrap().is_empty());
    }
    #[cfg(windows)]
    #[test]
    fn junction_cannot_escape_imported() {
        let (_d, r, mut c) = root();
        let external = tempfile::tempdir().unwrap();
        let p = external.path().join("private.jpg");
        std::fs::write(&p, b"external").unwrap();
        let junction = r.join("imported/escape");
        let status = std::process::Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(external.path())
            .status()
            .unwrap();
        assert!(status.success());
        let report = repair(&r, &mut c, &AtomicBool::new(false)).unwrap();
        assert_eq!(report.indexed, 0);
        assert_eq!(report.skipped_unsafe, 1);
        assert!(c.library().unwrap().is_empty());
        std::fs::remove_dir(junction).unwrap();
    }
    #[test]
    fn lost_database_reopen_and_recover_real_original_bytes() {
        let (_d, r, mut c) = root();
        let original = r.join("imported/a.jpg");
        std::fs::write(&original, b"original").unwrap();
        let first = repair(&r, &mut c, &AtomicBool::new(false)).unwrap();
        assert_eq!(first.indexed, 1);
        let item = c.library().unwrap().pop().unwrap();
        c.set_favorite(item.asset_id, true).unwrap();
        let album = c.create_album("Synthetic album").unwrap();
        c.add_album_assets(album, &[item.asset_id]).unwrap();
        let still = repair(&r, &mut c, &AtomicBool::new(false)).unwrap();
        assert_eq!(still.already_indexed, 1);
        assert!(c.library().unwrap()[0].favorite);
        assert_eq!(c.album_items(album).unwrap().len(), 1);
        drop(c);
        // Only synthetic TEMP DB moved out of the way to simulate loss.
        let db = r.join(".ifoto/catalog.db");
        let old = r.join(".ifoto/synthetic-old.db");
        std::fs::rename(&db, &old).unwrap();
        assert!(!db.exists());
        let mut fresh = Catalog::open(&db).unwrap();
        assert!(fresh.library().unwrap().is_empty());
        let restored = repair(&r, &mut fresh, &AtomicBool::new(false)).unwrap();
        assert_eq!(restored.indexed, 1);
        assert_eq!(std::fs::read(&original).unwrap(), b"original");
        let row = fresh.library().unwrap().pop().unwrap();
        assert_eq!(row.sha256, item.sha256);
        assert!(!row.favorite);
        assert!(row.taken_at_utc.is_none());
        assert!(fresh.albums().unwrap().is_empty());
        assert!(old.exists());
    }
    #[test]
    fn missing_imported_tree_is_reported_explicitly() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path().canonicalize().unwrap();
        let mut c = Catalog::open(&r.join(".ifoto/catalog.db")).unwrap();
        let report = repair(&r, &mut c, &AtomicBool::new(false)).unwrap();
        assert!(report.imported_missing);
        assert_eq!(report.indexed, 0);
        assert!(!r.join("imported").exists());
    }
    #[test]
    fn archive_root_token_native_selection_and_busy_gate_fail_closed() {
        let (_d, r, c) = root();
        drop(c);
        let other = tempfile::tempdir().unwrap();
        let archive = crate::state::Archive::open(r.clone()).unwrap();
        let worker = crate::importer::spawn_importer(|_| {}, r.clone(), vec![]).unwrap();
        let state = Mutex::new(AppState::default());
        {
            let mut st = state.lock().unwrap();
            st.archive = Some(archive);
            st.importer = Some(worker.clone());
        }
        assert!(authorized(&state, "wrong").is_err());
        let (_, live) = authorized(&state, &r.to_string_lossy()).unwrap();
        assert!(Arc::ptr_eq(&live, &worker));
        assert!(run_selected(r.clone(), r.join(".ifoto"), worker.clone(), other.path().to_path_buf()).is_err());
        let gate = worker.gate.lock().unwrap();
        assert!(run_selected(r.clone(), r.join(".ifoto"), worker.clone(), r.clone()).is_err());
        drop(gate);
        worker.stop.store(true, Ordering::Release);
        worker.wake();
        assert!(run_selected(r.clone(), r.join(".ifoto"), worker.clone(), r.clone()).is_err());
    }
    #[test]
    fn stop_before_scan_never_adds_rows() {
        let (_d, r, mut c) = root();
        std::fs::write(r.join("imported/one.jpg"), b"photo").unwrap();
        assert!(repair(&r, &mut c, &AtomicBool::new(true)).is_err());
        assert!(c.library().unwrap().is_empty());
    }
}
