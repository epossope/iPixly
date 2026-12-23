//! Best-effort Apple-provided JPEG cover cache, entirely outside originals.
//! No frontend paths or names. Keys are verified original SHA-256, immutable first cover.
use crate::recovery_commands::checked_handle;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};
pub(crate) const MAX_COVER_BYTES: usize = 512 * 1024;
const MAX_COVER_DIMENSION: usize = 4096;
const MAX_CACHE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 20_000;
const DIR: &str = "apple-covers-v1";
type Result<T> = std::result::Result<T, &'static str>;
fn sha_key(sha: &str) -> bool {
    sha.len() == 64
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn key_name(sha: &str) -> Option<String> {
    sha_key(sha).then(|| format!("{sha}.jpg"))
}
/// Marker/segment structure and pixel bounds, not a full entropy decoder. Rejects
/// obvious truncation, invalid lengths, unsupported SOF and bomb dimensions.
pub(crate) fn bounded_jpeg(b: &[u8]) -> bool {
    if b.len() < 16
        || b.len() > MAX_COVER_BYTES
        || !b.starts_with(&[0xff, 0xd8])
        || !b.ends_with(&[0xff, 0xd9])
    {
        return false;
    }
    let mut at = 2usize;
    let mut frame = false;
    let mut scan = false;
    let mut entropy = false;
    let mut markers = 0u32;
    loop {
        if markers >= 4096 || at >= b.len() || b[at] != 0xff {
            return false;
        }
        markers += 1;
        while at < b.len() && b[at] == 0xff {
            at += 1
        }
        let Some(&marker) = b.get(at) else {
            return false;
        };
        at += 1;
        if marker == 0xd9 {
            return frame && scan && entropy && at == b.len();
        }
        if marker == 0 || marker == 0xd8 || matches!(marker, 0xd0..=0xd7 | 0x01) {
            return false;
        }
        let Some(length) = b
            .get(at..at.saturating_add(2))
            .map(|p| u16::from_be_bytes([p[0], p[1]]) as usize)
        else {
            return false;
        };
        if length < 2 {
            return false;
        }
        let Some(end) = at.checked_add(length) else {
            return false;
        };
        let Some(seg) = b.get(at + 2..end) else {
            return false;
        };
        // Baseline/extended sequential/progressive Huffman-coded JPEG only.
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            if frame || !matches!(marker, 0xc0 | 0xc1 | 0xc2) || seg.len() < 6 || seg[0] != 8 {
                return false;
            }
            let h = u16::from_be_bytes([seg[1], seg[2]]) as usize;
            let w = u16::from_be_bytes([seg[3], seg[4]]) as usize;
            let c = seg[5] as usize;
            if w == 0
                || h == 0
                || w > MAX_COVER_DIMENSION
                || h > MAX_COVER_DIMENSION
                || !matches!(c, 1 | 3 | 4)
                || seg.len() != 6 + 3 * c
            {
                return false;
            }
            frame = true;
        }
        at = end;
        if marker == 0xda {
            if !frame || seg.len() < 6 {
                return false;
            }
            let c = seg[0] as usize;
            if !matches!(c, 1..=4) || seg.len() != 4 + 2 * c {
                return false;
            }
            scan = true;
            // Scan entropy; FF00 is stuffed data, FFd0..d7 are restarts;
            // return to segment parser at any other marker.
            loop {
                let Some(&v) = b.get(at) else { return false };
                if v != 0xff {
                    entropy = true;
                    at += 1;
                    continue;
                }
                let start = at;
                while at < b.len() && b[at] == 0xff {
                    at += 1
                }
                let Some(&next) = b.get(at) else { return false };
                if next == 0 {
                    entropy = true;
                    at += 1;
                    continue;
                }
                if matches!(next, 0xd0..=0xd7) {
                    at += 1;
                    continue;
                }
                at = start;
                break;
            }
        }
    }
}
fn no_reparse(meta: &fs::Metadata, dir: bool) -> bool {
    if meta.file_type().is_symlink() || dir != meta.is_dir() || (!dir && !meta.is_file()) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}
fn lexical_same(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let Some(a) = a.to_str() else { return false };
        let Some(b) = b.to_str() else { return false };
        let a = a.strip_prefix(r"\\?\").unwrap_or(a);
        let b = b.strip_prefix(r"\\?\").unwrap_or(b);
        // Install metadata is local disk, never UNC or arbitrary junction target.
        a.as_bytes().get(1..3) == Some(b":\\") && a.eq_ignore_ascii_case(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}
/// Hold each ordinary ancestor against replacement until operation completes.
fn hold_meta(meta: &Path) -> Result<(PathBuf, Vec<File>)> {
    if !meta.is_absolute()
        || meta
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("Cover metadata path invalid");
    }
    let canonical = meta
        .canonicalize()
        .map_err(|_| "Cover metadata unavailable")?;
    if !lexical_same(meta, &canonical) {
        return Err("Cover metadata resolves elsewhere");
    }
    let mut holds = Vec::new();
    let ancestors: Vec<_> = canonical.ancestors().collect();
    for path in ancestors
        .into_iter()
        .rev()
        .filter(|p| p.is_absolute() && p.file_name().is_some())
    {
        if !no_reparse(
            &fs::symlink_metadata(path).map_err(|_| "Cover metadata unavailable")?,
            true,
        ) {
            return Err("Unsafe cover metadata directory");
        }
        holds.push(checked_handle(path, true).map_err(|_| "Unsafe cover metadata directory")?);
    }
    if holds.is_empty() {
        return Err("Cover metadata unavailable");
    }
    Ok((canonical, holds))
}
fn hold_cover_dir(meta: &Path, create: bool) -> Result<(PathBuf, Vec<File>)> {
    let (base, mut holds) = hold_meta(meta)?;
    let dir = base.join(DIR);
    if create {
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("Cover cache unavailable"),
        }
    }
    if !no_reparse(
        &fs::symlink_metadata(&dir).map_err(|_| "Cover cache unavailable")?,
        true,
    ) {
        return Err("Unsafe cover cache directory");
    }
    holds.push(checked_handle(&dir, true).map_err(|_| "Unsafe cover cache directory")?);
    Ok((dir, holds))
}
fn load_at(dir: &Path, sha: &str) -> Option<Vec<u8>> {
    let path = dir.join(key_name(sha)?);
    let mut f = checked_handle(&path, false).ok()?;
    let len = f.metadata().ok()?.len();
    if len == 0 || len > MAX_COVER_BYTES as u64 {
        return None;
    }
    let mut b = Vec::with_capacity(len as usize);
    Read::by_ref(&mut f)
        .take(MAX_COVER_BYTES as u64 + 1)
        .read_to_end(&mut b)
        .ok()?;
    if b.len() as u64 != len || !bounded_jpeg(&b) {
        return None;
    }
    Some(b)
}
pub(crate) fn read_cover(meta: &Path, sha: &str) -> Option<String> {
    if !sha_key(sha) {
        return None;
    }
    let (dir, _holds) = hold_cover_dir(meta, false).ok()?;
    Some(format!(
        "data:image/jpeg;base64,{}",
        STANDARD.encode(load_at(&dir, sha)?)
    ))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Saved {
    Added,
    AlreadyPresent,
    Skipped,
}
#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: u64,
}
impl Budget {
    fn allow(&self, n: usize) -> bool {
        self.entries < MAX_CACHE_ENTRIES && self.bytes.saturating_add(n as u64) <= MAX_CACHE_BYTES
    }
    fn record(&mut self, n: u64) {
        self.entries = self.entries.saturating_add(1);
        self.bytes = self.bytes.saturating_add(n)
    }
}
fn scan_budget(dir: &Path) -> Result<Budget> {
    let mut budget = Budget::default();
    for entry in fs::read_dir(dir).map_err(|_| "Cover cache unavailable")? {
        let e = entry.map_err(|_| "Cover cache unavailable")?;
        let m = fs::symlink_metadata(e.path()).map_err(|_| "Cover cache unavailable")?;
        // Never recurse or follow suspicious entries. Count ordinary temporary
        // leftovers too; never remove unknown files or evict originals.
        if !no_reparse(&m, false) {
            return Err("Unsafe cover cache entry");
        }
        budget.record(m.len());
        if budget.entries >= MAX_CACHE_ENTRIES || budget.bytes >= MAX_CACHE_BYTES {
            break;
        }
    }
    Ok(budget)
}
/// Exactly one import worker per archive (existing import-worker lock).
/// Budget scans at most once per worker, bounded; no O(N²) per-file enumeration.
pub(crate) struct CoverWriter {
    meta: PathBuf,
    budget: Option<Budget>,
}
impl CoverWriter {
    /// Production install data only, never inside user originals or legacy .ifoto.
    pub(crate) fn for_archive(meta: PathBuf, root: &Path) -> Option<Self> {
        let original = root.canonicalize().ok()?;
        let metadata = meta.canonicalize().ok()?;
        if metadata.starts_with(&original)
            || metadata
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(".ifoto"))
        {
            return None;
        }
        Some(Self::new(meta))
    }
    pub(crate) fn new(meta: PathBuf) -> Self {
        Self { meta, budget: None }
    }
    pub(crate) fn can_accept(&self) -> bool {
        self.budget.as_ref().is_none_or(|b| b.allow(1))
    }
    pub(crate) fn already_has(&self, sha: &str) -> bool {
        if !sha_key(sha) {
            return false;
        }
        hold_cover_dir(&self.meta, false)
            .ok()
            .is_some_and(|(dir, _holds)| load_at(&dir, sha).is_some())
    }
    pub(crate) fn save(&mut self, sha: &str, jpeg: &[u8]) -> Saved {
        if !sha_key(sha) || !bounded_jpeg(jpeg) {
            return Saved::Skipped;
        }
        let Ok((dir, _holds)) = hold_cover_dir(&self.meta, true) else {
            return Saved::Skipped;
        };
        let path = dir.join(key_name(sha).unwrap());
        if fs::symlink_metadata(&path).is_ok() {
            return if load_at(&dir, sha).is_some() {
                Saved::AlreadyPresent
            } else {
                Saved::Skipped
            };
        }
        if self.budget.is_none() {
            let Ok(budget) = scan_budget(&dir) else {
                return Saved::Skipped;
            };
            self.budget = Some(budget);
        }
        let budget = self.budget.as_mut().unwrap();
        if !budget.allow(jpeg.len()) {
            return Saved::Skipped;
        }
        // No free-space pressure on service data; optional cache never blocks the archive copy.
        if fs4::available_space(&dir)
            .ok()
            .is_none_or(|n| n < 64 * 1024 * 1024 + jpeg.len() as u64)
        {
            return Saved::Skipped;
        }
        let Ok(mut staging) = tempfile::Builder::new()
            .prefix("cover-")
            .suffix(".part")
            .tempfile_in(&dir)
        else {
            return Saved::Skipped;
        };
        if staging.write_all(jpeg).is_err() || staging.as_file().sync_all().is_err() {
            return Saved::Skipped;
        }
        match staging.persist_noclobber(&path) {
            Ok(_) => {
                budget.record(jpeg.len() as u64);
                Saved::Added
            }
            Err(_) => {
                if load_at(&dir, sha).is_some() {
                    Saved::AlreadyPresent
                } else {
                    Saved::Skipped
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const JPEG: &[u8] = include_bytes!("fixtures/apple-cover-synthetic.jpg");
    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    #[test]
    fn valid_synthetic_jpeg_and_reject_bombs() {
        assert!(bounded_jpeg(JPEG));
        assert!(!bounded_jpeg(&[0xff, 0xd8, 0xff, 0xd9]));
        assert!(!bounded_jpeg(&JPEG[..JPEG.len() - 2]));
        let mut bomb = JPEG.to_vec();
        let p = bomb.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        bomb[p + 5..p + 7].copy_from_slice(&65535u16.to_be_bytes());
        assert!(!bounded_jpeg(&bomb));
        assert!(key_name(SHA).is_some());
        assert!(key_name("../.jpg").is_none());
    }
    #[test]
    fn immutable_first_cover_and_source_separate() {
        let tmp = tempfile::tempdir().unwrap();
        let meta = tmp.path().canonicalize().unwrap();
        let mut w = CoverWriter::new(meta.clone());
        assert_eq!(w.save(SHA, JPEG), Saved::Added);
        assert!(w.already_has(SHA));
        assert_eq!(w.save(SHA, JPEG), Saved::AlreadyPresent);
        let (dir, _holds) = hold_cover_dir(&meta, false).unwrap();
        assert_eq!(load_at(&dir, SHA).unwrap(), JPEG);
        assert_eq!(
            read_cover(&meta, SHA).unwrap(),
            format!("data:image/jpeg;base64,{}", STANDARD.encode(JPEG))
        );
        assert_eq!(fs::read(dir.join(key_name(SHA).unwrap())).unwrap(), JPEG);
        assert_eq!(w.save("../outside", JPEG), Saved::Skipped);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }
    #[test]
    fn cache_budget_and_corrupt_existing_never_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let meta = tmp.path().canonicalize().unwrap();
        let mut w = CoverWriter::new(meta.clone());
        let (dir, holds) = hold_cover_dir(&meta, true).unwrap();
        let path = dir.join(key_name(SHA).unwrap());
        fs::write(&path, b"existing corrupt cover").unwrap();
        drop(holds);
        assert_eq!(w.save(SHA, JPEG), Saved::Skipped);
        assert_eq!(fs::read(&path).unwrap(), b"existing corrupt cover");
        assert!(read_cover(&meta, SHA).is_none());
        let b = Budget {
            entries: MAX_CACHE_ENTRIES,
            bytes: 0,
        };
        assert!(!b.allow(JPEG.len()));
        let b = Budget {
            entries: 0,
            bytes: MAX_CACHE_BYTES,
        };
        assert!(!b.allow(JPEG.len()));
    }
    #[cfg(windows)]
    #[test]
    fn reject_junction_cover_dir() {
        use std::os::windows::fs::symlink_dir;
        let meta = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let m = meta.path().canonicalize().unwrap();
        // Developer Mode/admin may be required; if unavailable skip only this test path.
        if symlink_dir(outside.path(), m.join(DIR)).is_err() {
            return;
        }
        let mut w = CoverWriter::new(m.clone());
        assert_eq!(w.save(SHA, JPEG), Saved::Skipped);
        assert!(read_cover(&m, SHA).is_none());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        fs::remove_dir(m.join(DIR)).unwrap(); // remove link only, never target
    }
}
