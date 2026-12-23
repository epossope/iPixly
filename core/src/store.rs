//! `Store` writes originals into a plain folder the user can read with
//! Explorer. Reuses the approach proven in Rollport `phone.rs::copy`
//! (temp file on the same disk, length check, flush, rename), extended with
//! SHA-256 of the stream as required by ТЗ §5.1.
//!
//! Guarantees:
//! - a file is only visible under its final name after its bytes were written,
//!   length-checked, hashed and flushed;
//! - originals are never overwritten (different content at the same path is
//!   an error, identical content is a no-op returning the existing file);
//! - relative paths stay inside the archive root (no `..`, no drives, no
//!   absolute paths);
//! - free space is checked before writing, keeping a reserve free.

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// Bytes kept free on the archive disk, as Rollport does: at 0 bytes the
/// system and other apps start to fail, and one iPhone video can be over 1 GB.
pub const KEEP_FREE: u64 = 2_000_000_000;

/// Staging lives beside the archive (same disk) so the final rename is atomic.
const STAGING_DIR: &str = ".ifoto-staging";

#[derive(Debug)]
pub enum StoreError {
    NotAFolder(PathBuf),
    BadPath(String),
    NoRoom { need: u64, free: u64 },
    Io(std::io::Error),
    /// The target exists with different content. Originals are never rewritten.
    OverwriteForbidden(PathBuf),
    /// The source did not deliver the bytes it promised.
    LengthMismatch { expected: u64, got: u64 },
    /// A source changed between hashing and copying.
    HashMismatch { expected: String, got: String },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAFolder(p) => write!(f, "cannot find the archive folder {}", p.display()),
            Self::BadPath(p) => write!(f, "path escapes the archive: {p}"),
            Self::NoRoom { need, free } => {
                write!(f, "not enough space: need {need} bytes, only {free} usable")
            }
            Self::Io(e) => write!(f, "{e}"),
            Self::OverwriteForbidden(p) => {
                write!(f, "refusing to overwrite an existing original: {}", p.display())
            }
            Self::LengthMismatch { expected, got } => {
                write!(f, "source gave {got} bytes, promised {expected}")
            }
            Self::HashMismatch { expected, got } => {
                write!(f, "source hash changed: expected {expected}, got {got}")
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Size and SHA-256 of a file's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFile {
    pub rel_path: String,
    pub size: u64,
    pub sha256: String,
}

pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Open the archive root, creating nothing but the staging directory.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let root: PathBuf = root.into();
        if !root.is_dir() {
            return Err(StoreError::NotAFolder(root));
        }
        let root=root.canonicalize()?;
        let store = Self { root };
        store.ensure_directory(&store.staging(), true)?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn staging(&self) -> PathBuf {
        self.root.join(STAGING_DIR)
    }

    /// Staging is always on the archive volume. Re-create it on demand if
    /// another idle Store instance removed an empty directory during close.
    pub fn ensure_staging_dir(&self)->Result<PathBuf,StoreError>{
        let path=self.staging();
        self.ensure_directory(&path,true)?;
        Ok(path)
    }

    /// Space an import may use on the archive disk, keeping [`KEEP_FREE`]
    /// free. If the disk will not say, assume the import fits.
    pub fn room(&self) -> u64 {
        fs4::available_space(&self.root).map_or(u64::MAX, |free| free.saturating_sub(KEEP_FREE))
    }

    fn ensure_directory(&self, path:&Path, create:bool)->Result<bool,StoreError>{
        match std::fs::symlink_metadata(path){
            Ok(m)=>{
                if !m.file_type().is_dir() || path.canonicalize()?!=path {
                    return Err(StoreError::BadPath(format!("unsafe archive directory: {}",path.display())));
                }
                Ok(true)
            }
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
                if !create{return Ok(false);}
                match std::fs::create_dir(path){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}
                self.ensure_directory(path,false)
            }
            Err(e)=>Err(e.into())
        }
    }

    /// Walk one component at a time; never create through an unverified
    /// junction and never follow an existing final symlink or ADS.
    fn resolve(&self,rel:&str,create_parents:bool)->Result<PathBuf,StoreError>{
        let mut parts=Vec::new();
        for component in Path::new(rel).components(){
            let Component::Normal(name)=component else {return Err(StoreError::BadPath(rel.into()));};
            let Some(name)=name.to_str() else {return Err(StoreError::BadPath(rel.into()));};
            if name.is_empty() || name.contains(':') || name.chars().any(|c|c.is_control()) || name.ends_with('.') || name.ends_with(' '){
                return Err(StoreError::BadPath(rel.into()));
            }
            parts.push(name);
        }
        if parts.is_empty()||parts[0].eq_ignore_ascii_case(".ifoto")||parts[0].eq_ignore_ascii_case(STAGING_DIR){return Err(StoreError::BadPath(rel.into()));}
        if self.root.canonicalize()?!=self.root{return Err(StoreError::BadPath("archive root changed".into()));}
        let mut abs=self.root.clone();
        for (i,name) in parts.iter().enumerate(){
            abs.push(name);
            if i+1<parts.len(){
                if !self.ensure_directory(&abs,create_parents)?{
                    return if create_parents{Err(StoreError::BadPath(rel.into()))}else{Ok(self.root.join(rel))};
                }
            }else{
                match std::fs::symlink_metadata(&abs){
                    Ok(m) if !m.file_type().is_file() || abs.canonicalize()?!=abs=>return Err(StoreError::BadPath(rel.into())),
                    Ok(_)=>{},
                    Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                    Err(e)=>return Err(e.into()),
                }
            }
        }
        Ok(abs)
    }

    /// Stream `reader` into the archive under `rel_path`, verifying as the
    /// ТЗ requires: temp file on the same disk, length check, SHA-256, flush,
    /// then the final name. Identical content already there is a no-op;
    /// different content is never written over an original.
    pub fn publish<R: Read>(
        &self,
        reader: R,
        rel_path: &str,
        expected_size: Option<u64>,
    ) -> Result<StoredFile, StoreError> {
        self.publish_inner(reader, rel_path, expected_size, None)
    }

    /// Publish only if the streamed bytes match the known source hash.
    pub fn publish_checked<R: Read>(&self, reader: R, rel_path: &str, expected_size: u64, expected_sha: &str) -> Result<StoredFile, StoreError> {
        self.publish_inner(reader, rel_path, Some(expected_size), Some(expected_sha))
    }

    fn publish_inner<R: Read>(&self, mut reader: R, rel_path: &str, expected_size: Option<u64>, expected_sha: Option<&str>) -> Result<StoredFile, StoreError> {
        let final_path = self.resolve(rel_path,true)?;
        self.ensure_staging_dir()?;

        if let Some(expected) = expected_size {
            let free = self.room();
            if expected > free {
                return Err(StoreError::NoRoom { need: expected, free });
            }
        }

        let temp = self.staging().join(format!(
            "staged-{}-{}.part",
            std::process::id(),
            nanos()
        ));
        let file=std::fs::OpenOptions::new().create_new(true).write(true).open(&temp)?;
        let published = self.stream_to(&mut reader, file, &temp, &final_path, rel_path, expected_size, expected_sha);
        // Remove staging bytes on error and on an identical-file no-op.
        if temp.exists() {
            let _ = std::fs::remove_file(&temp);
        }
        published
    }

    fn stream_to<R: Read>(
        &self,
        reader: &mut R,
        mut file: std::fs::File,
        temp: &Path,
        final_path: &Path,
        rel_path: &str,
        expected_size: Option<u64>,
        expected_sha: Option<&str>,
    ) -> Result<StoredFile, StoreError> {
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 128 * 1024];
        let mut size: u64 = 0;

        loop {
            let read = reader.read(&mut buf)?;
            if read == 0 {
                break;
            }
            file.write_all(&buf[..read])?;
            hasher.update(&buf[..read]);
            size += read as u64;
        }

        if let Some(expected) = expected_size
            && size != expected
        {
            return Err(StoreError::LengthMismatch { expected, got: size });
        }

        // Flush the OS buffers before the file is given its final name.
        file.sync_all()?;

        let sha256 = hex(&hasher.finalize());
        drop(file);
        if let Some(expected) = expected_sha && !sha256.eq_ignore_ascii_case(expected) {
            return Err(StoreError::HashMismatch { expected: expected.to_string(), got: sha256 });
        }

        // Revalidate just before publication. The OS operation is no-replace:
        // a concurrent source can never overwrite an existing original.
        if self.resolve(rel_path,true)?!=final_path {return Err(StoreError::BadPath(rel_path.into()));}
        if !self.ensure_directory(&self.staging(),false)?{return Err(StoreError::BadPath("staging missing".into()));}
        if let Err(e)=publish_noclobber(temp,final_path){
            let checked=self.resolve(rel_path,false)?;
            if checked.exists(){
                if let Some((existing_size,existing_sha))=hash_of(&checked)? && existing_size==size && existing_sha==sha256 {
                    return Ok(StoredFile{rel_path:rel_path.into(),size,sha256});
                }
                return Err(StoreError::OverwriteForbidden(checked));
            }
            return Err(e.into());
        }

        Ok(StoredFile {
            rel_path: rel_path.to_string(),
            size,
            sha256,
        })
    }

    /// Re-verify a file that is already on disk: same bytes, same hash.
    /// A file that is gone is `None`, not `false` or an error: the catalog
    /// should mark it missing and offer a reimport (ТЗ §5.2).
    pub fn verify(&self, rel_path: &str, size: u64, sha256: &str) -> Result<Option<bool>, StoreError> {
        let abs = self.resolve(rel_path,false)?;
        if !abs.is_file() {
            return Ok(None);
        }
        let Some((actual_size, actual_sha)) = hash_of(&abs)? else {
            return Ok(None);
        };
        Ok(Some(actual_size == size && actual_sha.eq_ignore_ascii_case(sha256)))
    }
}

// Windows MoveFileExW without REPLACE_EXISTING: same-volume move fails
// if target already exists, including FAT/exFAT where hard links fail.
#[cfg(windows)]
fn publish_noclobber(from:&Path,to:&Path)->std::io::Result<()>{
    use std::os::windows::ffi::OsStrExt;
    #[link(name="kernel32")]
    unsafe extern "system" { fn MoveFileExW(existing:*const u16,new:*const u16,flags:u32)->i32; }
    let from:Vec<u16>=from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to:Vec<u16>=to.as_os_str().encode_wide().chain(Some(0)).collect();
    // MOVEFILE_WRITE_THROUGH only, explicitly no replacement/copy flag.
    if unsafe{MoveFileExW(from.as_ptr(),to.as_ptr(),8)}==0{Err(std::io::Error::last_os_error())}else{Ok(())}
}
#[cfg(not(windows))]
fn publish_noclobber(from:&Path,to:&Path)->std::io::Result<()>{
    std::fs::hard_link(from,to)?;
    Ok(())
}

impl Drop for Store {
    fn drop(&mut self) {
        // Non-recursive removal only: interrupted .part files are kept for
        // explicit cleanup, never delete unknown files or follow a link.
        let path=self.staging();
        if self.ensure_directory(&path,false).unwrap_or(false) {
            let _=std::fs::remove_dir(&path);
        }
    }
}

/// Size and SHA-256 of an existing file, or `None` when it is not a plain file.
fn hash_of(path: &Path) -> Result<Option<(u64, String)>, StoreError> {
    let meta = std::fs::symlink_metadata(path).map_err(StoreError::Io)?;
    if !meta.is_file() {
        return Ok(None);
    }
    let mut file = std::fs::File::open(path).map_err(StoreError::Io)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    let mut size: u64 = 0;
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        size += read as u64;
    }
    Ok(Some((size, hex(&hasher.finalize()))))
}

fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn closing_removes_only_empty_staging_and_next_store_recreates_it() {
        let dir=root();
        let store=Store::new(dir.path()).unwrap();
        let other=Store::new(dir.path()).unwrap();
        drop(store);
        assert!(!dir.path().join(STAGING_DIR).exists());
        other.publish(&b"photo"[..],"a.jpg",None).unwrap();
        std::fs::write(dir.path().join(STAGING_DIR).join("unknown.part"),b"partial").unwrap();
        drop(other);
        assert!(dir.path().join(STAGING_DIR).join("unknown.part").exists());
        assert_eq!(std::fs::read(dir.path().join("a.jpg")).unwrap(),b"photo");
    }

    #[test]
    fn publishes_and_hashes() {
        let dir = root();
        let store = Store::new(dir.path()).unwrap();
        let bytes = b"original bytes of a photo";

        let stored = store.publish(&bytes[..], "2026/12/IMG_0001.HEIC", Some(25)).unwrap();

        assert_eq!(stored.size, 25);
        assert_eq!(stored.rel_path, "2026/12/IMG_0001.HEIC");
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        assert_eq!(stored.sha256, hex(&hasher.finalize()));
        assert!(dir.path().join("2026/12/IMG_0001.HEIC").is_file());
        // Staging is empty after success.
        assert_eq!(std::fs::read_dir(dir.path().join(STAGING_DIR)).unwrap().count(), 0);
    }

    #[test]
    fn same_content_is_a_noop() {
        let dir = root();
        let store = Store::new(dir.path()).unwrap();
        let first = store.publish(&b"same"[..], "a.jpg", None).unwrap();
        let second = store.publish(&b"same"[..], "a.jpg", None).unwrap();
        assert_eq!(first, second);
        assert_eq!(std::fs::read_dir(dir.path().join(STAGING_DIR)).unwrap().count(), 0);
    }

    #[test]
    fn checked_publish_rejects_changed_source_before_publish() {
        let dir = root();
        let store = Store::new(dir.path()).unwrap();
        let expected = hex(&Sha256::digest(b"original"));
        let err = store.publish_checked(&b"modified"[..], "a.jpg", 8, &expected).unwrap_err();
        assert!(matches!(err, StoreError::HashMismatch { .. }));
        assert!(!dir.path().join("a.jpg").exists());
        assert_eq!(std::fs::read_dir(dir.path().join(STAGING_DIR)).unwrap().count(), 0);
    }

    #[test]
    fn different_content_is_never_overwritten() {
        let dir = root();
        let store = Store::new(dir.path()).unwrap();
        store.publish(&b"first"[..], "a.jpg", None).unwrap();
        let err = store.publish(&b"second longer"[..], "a.jpg", None).unwrap_err();
        assert!(matches!(err, StoreError::OverwriteForbidden(_)));
        // The original survived.
        assert_eq!(std::fs::read(dir.path().join("a.jpg")).unwrap(), b"first");
    }

    #[test]
    fn a_short_source_is_an_error_and_leaves_no_file() {
        let dir = root();
        let store = Store::new(dir.path()).unwrap();
        let err = store
            .publish(&b"short"[..], "2026/IMG_0002.MOV", Some(100))
            .unwrap_err();
        assert!(matches!(err, StoreError::LengthMismatch { expected: 100, got: 5 }));
        assert!(!dir.path().join("2026/IMG_0002.MOV").exists());
        assert_eq!(std::fs::read_dir(dir.path().join(STAGING_DIR)).unwrap().count(), 0);
    }

    #[test]
    fn paths_are_confined_to_the_archive() {
        let dir = root();
        let store = Store::new(dir.path()).unwrap();
        for bad in [
            "../escape.jpg",
            "C:/windows/evil.jpg",
            "/abs.jpg",
            "..\\up.jpg",
            "a/../b.jpg",
        ] {
            assert!(store.publish(&b"x"[..], bad, None).is_err(), "{bad} was accepted");
        }
    }

    #[test]
    fn verify_finds_missing_changed_and_identical() {
        let dir = root();
        let store = Store::new(dir.path()).unwrap();
        let stored = store.publish(&b"content"[..], "a.jpg", None).unwrap();

        assert_eq!(
            store.verify("a.jpg", stored.size, &stored.sha256).unwrap(),
            Some(true)
        );
        // Wrong hash: the file changed on disk.
        assert_eq!(store.verify("a.jpg", stored.size, "00").unwrap(), Some(false));
        // Missing file: `None`, so the catalog can mark it missing.
        assert_eq!(store.verify("gone.jpg", 1, "x").unwrap(), None);
    }
    #[test]
    fn racing_transports_never_overwrite_original(){
        let dir=root();let p=dir.path().to_owned();
        let start=std::sync::Arc::new(std::sync::Barrier::new(3));
        let launch=|bytes:&'static [u8]|{let p=p.clone();let start=start.clone();std::thread::spawn(move||{let store=Store::new(p).unwrap();start.wait();store.publish(bytes,"same.jpg",Some(bytes.len() as u64))})};
        let a=launch(b"usb media");let b=launch(b"wifi media");start.wait();
        let results=[a.join().unwrap(),b.join().unwrap()];
        assert_eq!(results.iter().filter(|r|r.is_ok()).count(),1);
        assert_eq!(results.iter().filter(|r|matches!(r,Err(StoreError::OverwriteForbidden(_)))).count(),1);
        let data=std::fs::read(dir.path().join("same.jpg")).unwrap();
        let winner=results.iter().find_map(|r|r.as_ref().ok()).unwrap();
        assert_eq!(winner.sha256,hex(&Sha256::digest(&data)));
    }

    #[test]
    fn reserved_metadata_and_ads_rejected_missing_verify_read_only(){
        let dir=root();let store=Store::new(dir.path()).unwrap();
        for rel in [".ifoto/queue.db",".IFOTO-STAGING/x","photo.jpg:secret","a. /b.jpg"]{
            assert!(matches!(store.publish(&b"x"[..],rel,Some(1)),Err(StoreError::BadPath(_))));
        }
        assert!(store.verify("missing/nested/a.jpg",1,"hash").unwrap().is_none());
        assert!(!dir.path().join("missing").exists());
    }

    #[cfg(windows)]
    #[test]
    fn windows_junction_rejected_before_creating_any_external_directory(){
        let all=root();
        let archive=all.path().join("archive");let outside=all.path().join("outside");
        std::fs::create_dir(&archive).unwrap();std::fs::create_dir(&outside).unwrap();
        let link=archive.join("jump");
        let status=std::process::Command::new("powershell.exe").args(["-NoProfile","-Command","New-Item -ItemType Junction -Path $env:IFOTO_TEST_LINK -Target $env:IFOTO_TEST_TARGET | Out-Null"])
            .env("IFOTO_TEST_LINK",&link).env("IFOTO_TEST_TARGET",&outside).status().unwrap();
        assert!(status.success(),"Windows junction fixture must be created");
        let store=Store::new(&archive).unwrap();
        assert!(matches!(store.publish(&b"x"[..],"jump/nested/a.jpg",Some(1)),Err(StoreError::BadPath(_))));
        assert!(!outside.join("nested").exists());
        assert!(matches!(store.verify("jump/a.jpg",1,"hash"),Err(StoreError::BadPath(_))));
    }
}


