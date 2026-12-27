//! User-initiated, bounded metadata recovery. No filesystem writes, no blanket
//! scan, no rehash unless a valid standalone fallback capture date is found.
use crate::state::AppState;
use ipixly_core::{
    catalog::{Catalog, Resource},
    embedded_date::{extract_embedded_capture_date, EmbeddedCaptureDate},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State};
const MAX_HASH_BYTES: u64 = 128 * 1024 * 1024;
#[derive(Serialize)]
pub struct EmbeddedDatePage {
    next_id: Option<i64>,
    examined: usize,
    matched: usize,
    no_date: usize,
    unavailable: usize,
    too_large: usize,
}
enum Evidence {
    Valid(EmbeddedCaptureDate, Vec<std::fs::File>),
    NoDate,
    Unavailable,
    TooLarge,
}
fn inspect(root: &Path, r: &Resource, stop: &AtomicBool, deadline: Instant) -> Evidence {
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Evidence::Unavailable;
    }
    let Some(ext) = Path::new(&r.rel_path)
        .extension()
        .and_then(|v| v.to_str())
        .map(str::to_ascii_lowercase)
    else {
        return Evidence::NoDate;
    };
    if !matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "dng" | "tif" | "tiff" | "heic" | "heif" | "avif" | "mov" | "mp4" | "m4v"
    ) {
        return Evidence::NoDate;
    }
    if r.size == 0 || r.size > MAX_HASH_BYTES {
        return Evidence::TooLarge;
    }
    let Some((_path, mut holds)) = crate::archive_preview::safe_media_path(root, &r.rel_path)
    else {
        return Evidence::Unavailable;
    };
    let Some(file) = holds.last_mut() else {
        return Evidence::Unavailable;
    };
    let Ok(before) = file.metadata() else {
        return Evidence::Unavailable;
    };
    if !before.is_file() || before.len() != r.size {
        return Evidence::Unavailable;
    }
    let Some(date) = extract_embedded_capture_date(file, &ext) else {
        return Evidence::NoDate;
    };
    if file.seek(SeekFrom::Start(0)).is_err() {
        return Evidence::Unavailable;
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    let mut bytes = 0u64;
    loop {
        if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Evidence::Unavailable;
        }
        let Ok(n) = file.read(&mut buf) else {
            return Evidence::Unavailable;
        };
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > r.size {
            return Evidence::Unavailable;
        }
        hash.update(&buf[..n]);
    }
    let Ok(after) = file.metadata() else {
        return Evidence::Unavailable;
    };
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if bytes != r.size
        || after.len() != r.size
        || before.modified().ok() != after.modified().ok()
        || got != r.sha256
    {
        return Evidence::Unavailable;
    }
    Evidence::Valid(date, holds)
}
#[tauri::command]
pub async fn recover_embedded_dates_page(
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
    archive_path: String,
    after_id: i64,
    limit: u32,
) -> Result<EmbeddedDatePage, String> {
    if after_id < 0 || !(1..=16).contains(&limit) {
        return Err("Некорректная страница дат съёмки".into());
    }
    let (root, meta, worker) = {
        let g = state.lock().map_err(|_| "Архив недоступен")?;
        let a = g
            .archive
            .as_ref()
            .filter(|a| a.root.to_string_lossy() == archive_path)
            .ok_or("Архив изменился")?;
        (
            a.root.clone(),
            a.meta.clone(),
            g.importer.clone().ok_or("Архив недоступен")?,
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        // Never interrupt or pause a user's importer from date recovery.
        let _gate = worker
            .gate
            .try_lock()
            .map_err(|_| "Завершите или приостановите импорт перед восстановлением дат.")?;
        if worker.stop.load(Ordering::Acquire) || worker.resetting.load(Ordering::Acquire) {
            return Err("Архив недоступен".into());
        }
        if app
            .state::<crate::apple_auto::AutoState>()
            .active_for_switch(Some(&root), &root)
        {
            return Err("Дождитесь завершения синхронизации iPhone.".into());
        }
        let (catalog, session) = {
            let g = app.state::<Mutex<AppState>>();
            let g = g.lock().map_err(|_| "Архив недоступен")?;
            let a = g
                .archive
                .as_ref()
                .filter(|a| a.root == root && a.meta == meta)
                .ok_or("Архив изменился")?;
            let q = a.jobs.queue_summary().map_err(|e| e.to_string())?;
            if q.copying > 0
                || q.verifying > 0
                || (!worker.paused.load(Ordering::Acquire)
                    && a.jobs.folder_pending().map_err(|e| e.to_string())? > 0)
            {
                return Err("Завершите или приостановите импорт перед восстановлением дат.".into());
            }
            (
                Catalog::open(&meta.join("catalog.db")).map_err(|e| e.to_string())?,
                a.browse.session,
            )
        };
        let batch = catalog
            .embedded_date_candidates(after_id, limit as usize)
            .map_err(|e| e.to_string())?;
        let n = batch.len();
        let mut result = EmbeddedDatePage {
            next_id: None,
            examined: 0,
            matched: 0,
            no_date: 0,
            unavailable: 0,
            too_large: 0,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut cursor = after_id;
        let mut budget = 0u64;
        for r in batch {
            if worker.stop.load(Ordering::Acquire) {
                return Err("Архив изменился".into());
            }
            if result.examined > 0
                && (Instant::now() >= deadline
                    || budget.saturating_add(r.size.min(MAX_HASH_BYTES)) > MAX_HASH_BYTES)
            {
                break;
            }
            // Upper bound even when the parser rejects metadata before hashing.
            budget = budget.saturating_add(r.size.min(MAX_HASH_BYTES));
            cursor = r.id;
            result.examined += 1;
            let verdict = inspect(&root, &r, &worker.stop, deadline);
            match verdict {
                Evidence::NoDate => result.no_date += 1,
                Evidence::TooLarge => result.too_large += 1,
                Evidence::Unavailable => result.unavailable += 1,
                Evidence::Valid(date, _holds) => {
                    // Root/session must remain current. The writer gate blocks
                    // archive switches and mutations; identity checked again in SQL.
                    let state = app.state::<Mutex<AppState>>();
                    let g = state.lock().map_err(|_| "Архив недоступен")?;
                    if !g.archive.as_ref().is_some_and(|a| {
                        a.root == root && a.meta == meta && a.browse.session == session
                    }) || worker.stop.load(Ordering::Acquire)
                    {
                        return Err("Архив изменился".into());
                    }
                    if catalog
                        .record_embedded_capture_date(&r, &date)
                        .map_err(|e| e.to_string())?
                    {
                        result.matched += 1
                    } else {
                        result.unavailable += 1
                    }
                }
            }
        }
        if result.examined < n || n == limit as usize {
            result.next_id = Some(cursor)
        }
        Ok(result)
    })
    .await
    .map_err(|_| "Восстановление дат недоступно".to_owned())?
}
#[cfg(test)]
mod tests {
    use super::*;
    fn jpeg() -> Vec<u8> {
        let mut b = b"MM\0*\0\0\0\x08".to_vec();
        let entry = |tag: u16, kind: u16, count: u32, value: u32| {
            let mut a = tag.to_be_bytes().to_vec();
            a.extend(kind.to_be_bytes());
            a.extend(count.to_be_bytes());
            a.extend(value.to_be_bytes());
            a
        };
        b.extend(1u16.to_be_bytes());
        b.extend(entry(0x8769, 4, 1, 26));
        b.extend([0; 4]);
        b.extend(1u16.to_be_bytes());
        b.extend(entry(0x9003, 2, 20, 44));
        b.extend([0; 4]);
        b.extend(b"2015:01:02 03:04:05\0");
        let mut j = vec![0xff, 0xd8, 0xff, 0xe1];
        j.extend(((b.len() + 8) as u16).to_be_bytes());
        j.extend(b"Exif\0\0");
        j.extend(b);
        j.extend([0xff, 0xd9]);
        j
    }
    #[test]
    fn held_verified_original_and_stale_same_size() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("imported")).unwrap();
        let rel = "imported/synthetic.jpg";
        let p = root.join(rel);
        let original = jpeg();
        std::fs::write(&p, &original).unwrap();
        let r = Resource {
            id: 1,
            asset_id: 1,
            kind: "original".into(),
            rel_path: rel.into(),
            size: original.len() as u64,
            sha256: Sha256::digest(&original)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        };
        let stop = AtomicBool::new(false);
        match inspect(&root, &r, &stop, Instant::now() + Duration::from_secs(2)) {
            Evidence::Valid(date, _holds) => {
                assert_eq!(date.local_iso, "2015-01-02T03:04:05");
                assert_eq!(date.utc_offset_minutes, None);
            }
            _ => panic!("verified original rejected"),
        }
        assert_eq!(std::fs::read(&p).unwrap(), original);
        let mut changed = original.clone();
        let pos = changed.windows(4).position(|v| v == b"2015").unwrap();
        changed[pos + 3] = b'6';
        std::fs::write(&p, &changed).unwrap();
        assert!(matches!(
            inspect(&root, &r, &stop, Instant::now() + Duration::from_secs(2)),
            Evidence::Unavailable
        ));
        stop.store(true, Ordering::Release);
        assert!(matches!(
            inspect(&root, &r, &stop, Instant::now() + Duration::from_secs(2)),
            Evidence::Unavailable
        ));
    }
}
