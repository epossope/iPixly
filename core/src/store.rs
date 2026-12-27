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

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// Bytes kept free on the archive disk, as Rollport does: at 0 bytes the
/// system and other apps start to fail, and one iPhone video can be over 1 GB.
pub const KEEP_FREE: u64 = 2_000_000_000;

/// Staging lives beside the archive (same disk) so the final rename is atomic.
#[cfg(test)]
const STAGING_DIR: &str = crate::service_paths::STAGING;

/// Larger sequential verification reads for large originals, bounded heap
/// storage. No byte, EOF, SHA or flush check is removed.
fn verification_buffer(size:u64)->Vec<u8>{
    vec![0; if size>=1024*1024 {1024*1024} else {128*1024}]
}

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

/// A downloaded stage is independently size/hash checked through its exact
/// handle. Windows fast path denies other writers/deleters and publishes that
/// handle, not another file reopened by name. Drop closes the file before
/// removing a failed stage; successful publication disables TempPath cleanup.
#[derive(Debug)]
pub struct VerifiedUsbStage {
    file: std::fs::File,
    path: tempfile::TempPath,
    direct: bool,
    size: u64,
    sha: String,
}
impl VerifiedUsbStage {
    pub fn path(&self)->&Path{self.path.as_ref()}
    pub fn exclusively_verified(&self)->bool{self.direct}
    /// Read from the very handle already SHA-verified and write-locked.
    pub fn embedded_capture_date(&mut self,extension:&str)->Option<crate::embedded_date::EmbeddedCaptureDate>{
        if !self.exclusively_verified(){return None}
        crate::embedded_date::extract_embedded_capture_date(&mut self.file,extension)
    }
}
pub struct Store {
    root: PathBuf,
    stage_dir: PathBuf,
}

impl Store {
    /// Open the archive root, creating nothing but the staging directory.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let root: PathBuf = root.into();
        if !root.is_dir() {
            return Err(StoreError::NotAFolder(root));
        }
        let root=root.canonicalize()?;
        let stage_dir=crate::service_paths::staging(&root)?;
        let store = Self { root, stage_dir };
        store.ensure_directory(&store.staging(), true)?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn staging(&self) -> PathBuf {
        self.stage_dir.clone()
    }

    /// Staging is always on the archive volume. Re-create it on demand if
    /// another idle Store instance removed an empty directory during close.
    pub fn ensure_staging_dir(&self)->Result<PathBuf,StoreError>{
        let path=self.staging();
        if crate::service_paths::staging(&self.root)?!=path{return Err(StoreError::BadPath("Служебная папка изменилась".into()))}
        self.ensure_directory(&path,true)?;
        Ok(path)
    }

    /// Space an import may use on the archive disk, keeping [`KEEP_FREE`]
    /// free. If the disk will not say, assume the import fits.
    pub fn room(&self) -> u64 {
        fs4::available_space(&self.root).map_or(u64::MAX, |free| free.saturating_sub(KEEP_FREE))
    }

    fn ensure_directory(&self, path:&Path, create:bool)->Result<bool,StoreError>{
        if path==self.stage_dir&&crate::service_paths::staging(&self.root)?!=self.stage_dir{return Err(StoreError::BadPath("Служебная папка изменилась".into()))}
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
        if parts.is_empty()||parts.iter().any(|p|crate::service_paths::reserved(p)){return Err(StoreError::BadPath(rel.into()));}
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

    /// Only same-store generated USB staging names are eligible. Verification
    /// remains independent of the AFC stream hash, including duplicate jobs.
    pub fn prepare_usb_stage(&self,stage:tempfile::NamedTempFile,size:u64,sha:&str)->Result<VerifiedUsbStage,StoreError>{
        self.prepare_named_stage(stage,size,sha,"usb-")
    }
    fn prepare_named_stage(&self,stage:tempfile::NamedTempFile,size:u64,sha:&str,prefix:&str)->Result<VerifiedUsbStage,StoreError>{
        let path=stage.path().to_owned();
        if size==0||path.parent()!=Some(self.staging().as_path())||!self.ensure_directory(&self.staging(),false)?||
            !path.file_name().and_then(|s|s.to_str()).is_some_and(|n|n.starts_with(prefix)&&n.ends_with(".part"))||
            path.canonicalize()?!=path{return Err(StoreError::BadPath("invalid USB stage".into()))}
        let (file,path)=stage.into_parts();
        #[cfg(windows)] let (mut file,direct)=stage_windows::lock_stage(file,&path);
        #[cfg(not(windows))] let (mut file,direct)=(file,false);
        let checked=(||{
            if file.metadata()?.len()!=size{return Err(StoreError::LengthMismatch{expected:size,got:file.metadata()?.len()})}
            file.seek(SeekFrom::Start(0))?;
            let mut h=Sha256::new();let mut buf=verification_buffer(size);let mut got=0u64;
            loop{let n=file.read(&mut buf)?;if n==0{break}got=got.saturating_add(n as u64);if got>size{return Err(StoreError::LengthMismatch{expected:size,got})}h.update(&buf[..n]);}
            if got!=size||file.metadata()?.len()!=size{return Err(StoreError::LengthMismatch{expected:size,got})}
            let actual=hex(&h.finalize());if !actual.eq_ignore_ascii_case(sha){return Err(StoreError::HashMismatch{expected:sha.to_string(),got:actual})}
            Ok(actual)
        })();
        match checked{Ok(sha)=>Ok(VerifiedUsbStage{file,path,direct,size,sha}),Err(e)=>{drop(file);drop(path);Err(e)}}
    }
    /// Reuses a previously verified stage in a safe no-copy path. Unsupported
    /// filesystem/locking uses the exact saved handle with the existing checked
    /// streaming implementation, preserving all original integrity checks.
    pub fn publish_usb_stage(&self,stage:&mut VerifiedUsbStage,rel:&str)->Result<StoredFile,StoreError>{
        let final_path=self.resolve(rel,true)?;
        if stage.path.parent()!=Some(self.staging().as_path())||!self.ensure_directory(&self.staging(),false)?{return Err(StoreError::BadPath("invalid USB stage".into()))}
        #[cfg(windows)]
        if stage.direct{
            let _source_holds=stage_windows::hold_parents(stage.path())?;
            let _destination_holds=stage_windows::hold_parents(&final_path)?;
            if stage_windows::final_path(&stage.file)?!=stage.path()||self.resolve(rel,true)?!=final_path{return Err(StoreError::BadPath("staging changed".into()))}
            // Existing original is never replaced; retain the exact stage for a
            // suffix retry if contents differ.
            if final_path.exists(){
                if self.verify(rel,stage.size,&stage.sha)?==Some(true){return Ok(StoredFile{rel_path:rel.into(),size:stage.size,sha256:stage.sha.clone()})}
                return Err(StoreError::OverwriteForbidden(final_path));
            }
            // Clear Windows temporary-file attributes before publication, then
            // flush the actual stage and publish by handle (no overwrite).
            stage_windows::make_normal(&stage.file)?;
            stage.file.sync_all()?;
            match stage_windows::rename(&stage.file,&final_path){
                Ok(())=>{
                    stage.path.disable_cleanup(true);
                    stage.file.sync_all()?;
                    return Ok(StoredFile{rel_path:rel.into(),size:stage.size,sha256:stage.sha.clone()})
                },
                Err(e)=>{
                    if final_path.exists(){
                        if self.verify(rel,stage.size,&stage.sha)?==Some(true){return Ok(StoredFile{rel_path:rel.into(),size:stage.size,sha256:stage.sha.clone()})}
                        return Err(StoreError::OverwriteForbidden(final_path));
                    }
                    // Known unsupported atomic handle operation: use the old
                    // verified stream only while the original stage remains held.
                    if !matches!(e.raw_os_error(),Some(1|50|87)){return Err(e.into())}
                    if stage_windows::final_path(&stage.file)?!=stage.path(){return Err(StoreError::BadPath("staging changed".into()))}
                    stage.direct=false;
                }
            }
        }
        stage.file.seek(SeekFrom::Start(0))?;
        self.publish_checked(&mut stage.file,rel,stage.size,&stage.sha)
    }

    /// Cloud role paths are never adopted by equal bytes. The current
    /// experimental path requires an exclusive verified Windows stage handle
    /// and held source/destination ancestors, with no weaker path fallback.
    #[cfg(all(windows,feature="experimental-cloud-ingestion"))]
    pub(crate) fn publish_new_cloud<R:Read>(&self,reader:R,rel:&str,size:u64,sha:&str,mut guard:impl FnMut()->bool)->Result<StoredFile,StoreError>{
        if size==0||size==u64::MAX{return Err(StoreError::BadPath("invalid cloud size".into()))}
        let final_path=self.resolve(rel,true)?;
        let free=self.room();if size>free{return Err(StoreError::NoRoom{need:size,free})}
        let dir=self.ensure_staging_dir()?;
        let mut stage=tempfile::Builder::new().prefix("cloud-").suffix(".part").tempfile_in(&dir)?;
        let got=std::io::copy(&mut reader.take(size+1),stage.as_file_mut())?;
        if got!=size{return Err(StoreError::LengthMismatch{expected:size,got})}
        stage.as_file().sync_all()?;
        // Independent full SHA over the exact stage handle, then only
        // exclusive direct rename; an unsupported filesystem stays unresolved.
        let mut stage=self.prepare_named_stage(stage,size,sha,"cloud-")?;
        if !stage.direct{return Err(std::io::Error::new(std::io::ErrorKind::Unsupported,"cloud stage is not exclusively held").into())}
        let _source_holds=stage_windows::hold_parents(stage.path())?;
        let _destination_holds=stage_windows::hold_parents(&final_path)?;
        if stage_windows::final_path(&stage.file)?!=stage.path()||self.resolve(rel,true)?!=final_path{return Err(StoreError::BadPath("cloud stage changed".into()))}
        if final_path.exists(){return Err(StoreError::OverwriteForbidden(final_path))}
        stage_windows::make_normal(&stage.file)?;stage.file.sync_all()?;
        if !guard(){return Err(std::io::Error::new(std::io::ErrorKind::Interrupted,"cloud publication guard revoked").into())}
        if stage_windows::final_path(&stage.file)?!=stage.path()||self.resolve(rel,true)?!=final_path{return Err(StoreError::BadPath("cloud stage changed".into()))}
        match stage_windows::rename(&stage.file,&final_path){
            Ok(())=>{
                stage.path.disable_cleanup(true);
                stage.file.sync_all()?;
                Ok(StoredFile{rel_path:rel.into(),size:stage.size,sha256:stage.sha.clone()})
            },
            Err(e)=>{if final_path.exists(){Err(StoreError::OverwriteForbidden(final_path))}else{Err(e.into())}}
        }
    }
    #[cfg(all(not(windows),feature="experimental-cloud-ingestion"))]
    pub(crate) fn publish_new_cloud<R:Read>(&self,_reader:R,_rel:&str,_size:u64,_sha:&str,_guard:impl FnMut()->bool)->Result<StoredFile,StoreError>{
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported,"cloud held stage unavailable").into())
    }
    /// Read only a previously settled rendition from its exact service root.
    /// Never creates folders, grants filesystem paths, follows reparse points
    /// or trusts a prior hash cache. Return bytes from the same held handle.
    #[cfg(all(windows,feature="experimental-cloud-rendition-gallery"))]
    pub(crate) fn read_cloud_rendition(root:&Path,rel:&str,size:u64,sha:&str,mut current:impl FnMut()->bool)->Result<Vec<u8>,StoreError>{
        use std::os::windows::fs::{OpenOptionsExt,MetadataExt};
        if size==0||size>16*1024*1024||!current(){return Err(StoreError::BadPath("rendition permit".into()))}
        let root=root.canonicalize()?;let stage_dir=crate::service_paths::staging(&root)?;let store=std::mem::ManuallyDrop::new(Self{root,stage_dir});
        let path=store.resolve(rel,false)?;
        let _parents=stage_windows::hold_parents(&path)?;
        let mut file=std::fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(&path)?;
        let m=file.metadata()?;
        if !m.is_file()||m.file_attributes()&0x400!=0||m.len()!=size||stage_windows::final_path(&file)?!=path{
            return Err(StoreError::BadPath("rendition identity".into()))
        }
        let mut out=Vec::with_capacity(size as usize);let mut buf=[0;65536];
        loop{
            if !current(){return Err(std::io::Error::new(std::io::ErrorKind::Interrupted,"rendition revoked").into())}
            let n=file.read(&mut buf)?;if n==0{break}
            if out.len()+n>size as usize{return Err(StoreError::LengthMismatch{expected:size,got:(out.len()+n) as u64})}
            out.extend_from_slice(&buf[..n]);
        }
        let actual=Sha256::digest(&out).iter().map(|v|format!("{v:02x}")).collect::<String>();
        if out.len() as u64!=size||actual!=sha||stage_windows::final_path(&file)?!=path||!current(){return Err(StoreError::BadPath("rendition proof".into()))}
        Ok(out)
    }
    /// Exact current local original verification for native cloud receipts.
    /// Hold all ancestors and a no-write/no-delete regular file handle; no
    /// following reparse paths or unbounded hashing without cancellation.
    #[cfg(all(windows,feature="experimental-cloud-ingestion"))]
    pub(crate) fn cloud_verify(&self,rel:&str,size:u64,sha:&str,cancelled:impl FnMut()->bool)->Result<Option<bool>,StoreError>{
        Ok(self.cloud_verify_cached(rel,size,sha,None,cancelled)?.0)
    }
    #[cfg(all(windows,feature="experimental-cloud-ingestion"))]
    pub(crate) fn cloud_verify_cached(&self,rel:&str,size:u64,sha:&str,prior:Option<[u8;32]>,cancelled:impl FnMut()->bool)->Result<(Option<bool>,Option<[u8;32]>),StoreError>{
        let (exact,fingerprint,_)=self.cloud_verify_capture(rel,size,sha,prior,false,cancelled)?;Ok((exact,fingerprint))
    }
    #[cfg(all(windows,feature="experimental-cloud-ingestion"))]
    pub(crate) fn cloud_verify_capture(&self,rel:&str,size:u64,sha:&str,prior:Option<[u8;32]>,parse_date:bool,mut cancelled:impl FnMut()->bool)->Result<(Option<bool>,Option<[u8;32]>,Option<crate::embedded_date::EmbeddedCaptureDate>),StoreError>{
        use std::os::windows::fs::{OpenOptionsExt,MetadataExt};
        let path=self.resolve(rel,false)?;
        let meta=match std::fs::symlink_metadata(&path){
            Ok(m)=>m,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok((None,None,None)),Err(e)=>return Err(e.into())
        };
        if !meta.is_file()||meta.file_attributes()&0x400!=0||meta.len()!=size{return Ok((Some(false),None,None))}
        let _parents=stage_windows::hold_parents(&path)?;
        let mut file=std::fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(&path)?;
        let held=file.metadata()?;
        if !held.is_file()||held.file_attributes()&0x400!=0||held.len()!=size
            ||stage_windows::final_path(&file)?!=path{return Ok((Some(false),None,None))}
        if cancelled(){return Err(std::io::Error::new(std::io::ErrorKind::Interrupted,"cloud verify cancelled").into())}
        let fingerprint=stage_windows::cloud_fingerprint(&file,size);
        if !parse_date&&fingerprint.is_some()&&fingerprint==prior{return Ok((Some(true),fingerprint,None))}
        let mut h=Sha256::new();let mut buffer=[0;128*1024];let mut read=0u64;
        loop{
            if cancelled(){return Err(std::io::Error::new(std::io::ErrorKind::Interrupted,"cloud verify cancelled").into())}
            let n=file.read(&mut buffer)?;if n==0{break}
            read=read.checked_add(n as u64).ok_or_else(||std::io::Error::other("cloud size overflow"))?;
            if read>size{return Ok((Some(false),None,None))}
            h.update(&buffer[..n]);
        }
        if cancelled(){return Err(std::io::Error::new(std::io::ErrorKind::Interrupted,"cloud verify cancelled").into())}
        let actual=h.finalize().iter().map(|v|format!("{v:02x}")).collect::<String>();
        let exact=read==size&&actual==sha&&stage_windows::final_path(&file)?==path;
        let date=if exact&&parse_date{Path::new(rel).extension().and_then(|x|x.to_str()).and_then(|ext|crate::embedded_date::extract_embedded_capture_date(&mut file,&ext.to_ascii_lowercase()))}else{None};
        if cancelled(){return Err(std::io::Error::new(std::io::ErrorKind::Interrupted,"cloud date cancelled").into())}
        let refreshed=stage_windows::cloud_fingerprint(&file,size);
        Ok((Some(exact),if exact&&fingerprint==refreshed{refreshed}else{None},date))
    }
    #[cfg(all(not(windows),feature="experimental-cloud-ingestion"))]
    pub(crate) fn cloud_verify(&self,_rel:&str,_size:u64,_sha:&str,_cancelled:impl FnMut()->bool)->Result<Option<bool>,StoreError>{
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported,"held cloud file unavailable").into())
    }
    #[cfg(all(not(windows),feature="experimental-cloud-ingestion"))]
    pub(crate) fn cloud_verify_cached(&self,_rel:&str,_size:u64,_sha:&str,_prior:Option<[u8;32]>,_cancelled:impl FnMut()->bool)->Result<(Option<bool>,Option<[u8;32]>),StoreError>{
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported,"held cloud file unavailable").into())
    }
    #[cfg(all(not(windows),feature="experimental-cloud-ingestion"))]
    pub(crate) fn cloud_verify_capture(&self,_rel:&str,_size:u64,_sha:&str,_prior:Option<[u8;32]>,_parse_date:bool,_cancelled:impl FnMut()->bool)->Result<(Option<bool>,Option<[u8;32]>,Option<crate::embedded_date::EmbeddedCaptureDate>),StoreError>{
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported,"held cloud file unavailable").into())
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_target_exists(&self,rel:&str)->Result<bool,StoreError>{
        let abs=self.resolve(rel,false)?;
        match std::fs::symlink_metadata(abs){
            Ok(_)=>Ok(true),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e.into())
        }
    }

    fn publish_inner<R: Read>(&self, mut reader: R, rel_path: &str, expected_size: Option<u64>, expected_sha: Option<&str>) -> Result<StoredFile, StoreError> {
        let final_path = self.resolve(rel_path,true)?;
        if let Some(expected) = expected_size {
            let free = self.room();
            if expected > free {
                return Err(StoreError::NoRoom { need: expected, free });
            }
        }

        // Windows timestamps can coincide across independent queue workers.
        // Create exclusively on the archive volume. An idle Store can remove
        // the empty directory before we open it, so revalidate once on ENOENT.
        let open_stage = || -> Result<tempfile::NamedTempFile, StoreError> {
            Ok(tempfile::Builder::new().prefix("staged-").suffix(".part")
                .tempfile_in(self.ensure_staging_dir()?)?)
        };
        let stage = match open_stage() {
            Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => open_stage()?,
            other => other?,
        };
        let (file, temp) = stage.into_parts();
        self.stream_to(&mut reader, file, &temp, &final_path, rel_path, expected_size, expected_sha)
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

    /// Fast metadata-only confirmation for a previous verified catalog row.
    /// Not a new integrity proof; real checksum verification stays explicit.
    pub fn present_with_size(&self,rel:&str,size:u64)->Result<bool,StoreError>{
        let abs=self.resolve(rel,false)?;
        match std::fs::symlink_metadata(&abs){
            Ok(m)=>Ok(m.file_type().is_file()&&!m.file_type().is_symlink()&&m.len()==size),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e.into())
        }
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

#[cfg(windows)]
mod stage_windows {
    use std::{ffi::{OsString,c_void},fs::{File,OpenOptions},io,mem::{offset_of,size_of},os::windows::{ffi::{OsStrExt,OsStringExt},fs::{MetadataExt,OpenOptionsExt},io::{AsRawHandle,FromRawHandle}},path::{Path,PathBuf},ptr};
    #[link(name="kernel32")] unsafe extern "system" {
        fn ReOpenFile(handle:*mut c_void,access:u32,share:u32,flags:u32)->*mut c_void;
        fn GetFinalPathNameByHandleW(handle:*mut c_void,path:*mut u16,count:u32,flags:u32)->u32;
        fn GetFileInformationByHandle(handle:*mut c_void,info:*mut u32)->i32;
        fn GetFileInformationByHandleEx(handle:*mut c_void,class:i32,info:*mut c_void,len:u32)->i32;
        fn GetDriveTypeW(root:*const u16)->u32;
        fn GetVolumeInformationByHandleW(handle:*mut c_void,name:*mut u16,name_size:u32,serial:*mut u32,max_component:*mut u32,flags:*mut u32,filesystem:*mut u16,filesystem_size:u32)->i32;
        fn SetFileInformationByHandle(handle:*mut c_void,class:i32,info:*const c_void,len:u32)->i32;
    }
    fn reopen(f:&File,access:u32,share:u32)->io::Result<File>{
        let h=unsafe{ReOpenFile(f.as_raw_handle(),access,share,0)};
        if h.is_null()||h as isize == -1{Err(io::Error::last_os_error())}else{Ok(unsafe{File::from_raw_handle(h)})}
    }
    pub(super) fn final_path(f:&File)->io::Result<PathBuf>{
        let mut v=vec![0u16;32768];let n=unsafe{GetFinalPathNameByHandleW(f.as_raw_handle(),v.as_mut_ptr(),v.len() as u32,0)};
        if n==0||n as usize>=v.len(){return Err(io::Error::last_os_error())}
        Ok(PathBuf::from(OsString::from_wide(&v[..n as usize])))
    }
    pub(super) fn lock_stage(file:File,path:&Path)->(File,bool){
        // ReOpenFile works by exact file identity. First acquire a reader
        // while the original writable handle is alive, then drop that writer.
        // The final handle permits other readers but no writers or deleters.
        let Ok(reader)=reopen(&file,0x8000_0000,7)else{return(file,false)};
        drop(file);
        let Ok(exclusive)=reopen(&reader,0xC001_0000,1)else{return(reader,false)};
        drop(reader);
        let mut info=[0u32;13];
        let ordinary=unsafe{GetFileInformationByHandle(exclusive.as_raw_handle(),info.as_mut_ptr())}!=0&&info[10]==1&&info[0]&(0x400|0x10)==0&&final_path(&exclusive).ok().as_deref()==Some(path);
        (exclusive,ordinary)
    }
    pub(super) fn hold_parents(path:&Path)->io::Result<Vec<File>>{
        let mut dirs=path.parent().ok_or_else(||io::Error::other("missing parent"))?.ancestors().filter(|p|p.has_root()).collect::<Vec<_>>();
        dirs.reverse();let mut holds=Vec::new();
        for dir in dirs{
            let f=OpenOptions::new().access_mode(0x80).share_mode(3).custom_flags(0x0200_0000|0x0020_0000).open(dir)?;
            let m=f.metadata()?;if !m.is_dir()||m.file_attributes()&0x400!=0||final_path(&f)?!=dir{return Err(io::Error::other("unsafe archive ancestor"))}
            holds.push(f);
        }Ok(holds)
    }
    #[repr(C)] struct Basic{creation:i64,access:i64,write:i64,change:i64,attributes:u32}
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(super) fn cloud_fingerprint(file:&File,size:u64)->Option<[u8;32]>{
        use sha2::{Digest,Sha256};
        #[repr(C)] struct Id{volume:u64,id:[u8;16]}
        let mut info=[0u32;13];let mut id=Id{volume:0,id:[0;16]};
        let mut basic=Basic{creation:0,access:0,write:0,change:0,attributes:0};let mut fs=[0u16;16];
        let handle=file.as_raw_handle();
        if unsafe{GetFileInformationByHandle(handle,info.as_mut_ptr())}==0||info[10]!=1||info[0]&(0x10|0x400)!=0
            ||unsafe{GetFileInformationByHandleEx(handle,18,(&mut id as *mut Id).cast(),size_of::<Id>() as u32)}==0
            ||unsafe{GetFileInformationByHandleEx(handle,0,(&mut basic as *mut Basic).cast(),size_of::<Basic>() as u32)}==0
            ||unsafe{GetVolumeInformationByHandleW(handle,ptr::null_mut(),0,ptr::null_mut(),ptr::null_mut(),ptr::null_mut(),fs.as_mut_ptr(),fs.len() as u32)}==0
            ||&fs[..5]!=[78,84,70,83,0]||id.volume==0||id.id==[0;16]||basic.creation<=0||basic.write<=0||basic.change<=0{return None}
        let path=final_path(file).ok()?;let path=path.as_os_str().encode_wide().collect::<Vec<_>>();
        // Only a local drive-qualified path, never UNC or a volume alias.
        if path.len()<7||path[..4]!=[92,92,63,92]||path[5]!=58||path[6]!=92{return None}
        let drive=[path[4],58,92,0];if !matches!(unsafe{GetDriveTypeW(drive.as_ptr())},2|3){return None}
        let mut hash=Sha256::new();hash.update(b"iPixly retained cloud NTFS v1\0");hash.update(id.volume.to_le_bytes());hash.update(id.id);
        hash.update(size.to_le_bytes());hash.update(basic.creation.to_le_bytes());hash.update(basic.write.to_le_bytes());hash.update(basic.change.to_le_bytes());
        Some(hash.finalize().into())
    }
    pub(super) fn make_normal(f:&File)->io::Result<()>{
        let attrs=f.metadata()?.file_attributes()&!0x100;
        let info=Basic{creation:0,access:0,write:0,change:0,attributes:if attrs==0{0x80}else{attrs}};
        if unsafe{SetFileInformationByHandle(f.as_raw_handle(),0,(&info as *const Basic).cast(),size_of::<Basic>() as u32)}==0{Err(io::Error::last_os_error())}else{Ok(())}
    }
    #[repr(C)] struct Rename{flags:u32,root:*mut c_void,name_len:u32,name:[u16;1]}
    pub(super) fn rename(f:&File,path:&Path)->io::Result<()>{
        let name=path.as_os_str().encode_wide().collect::<Vec<_>>();
        let len=offset_of!(Rename,name)+name.len()*2+2;
        let mut storage=vec![0usize;len.div_ceil(size_of::<usize>())];let p=storage.as_mut_ptr().cast::<Rename>();
        let ok=unsafe{ptr::addr_of_mut!((*p).flags).write(0);ptr::addr_of_mut!((*p).root).write(ptr::null_mut());ptr::addr_of_mut!((*p).name_len).write((name.len()*2) as u32);ptr::copy_nonoverlapping(name.as_ptr(),ptr::addr_of_mut!((*p).name).cast::<u16>(),name.len());SetFileInformationByHandle(f.as_raw_handle(),3,p.cast(),len as u32)};
        if ok==0{Err(io::Error::last_os_error())}else{Ok(())}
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
    let mut buf = verification_buffer(meta.len());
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[cfg(all(windows,feature="experimental-cloud-ingestion"))]
    #[test]
    fn cloud_retained_fingerprint_rechecks_changed_and_replaced_bytes(){
        let temp=tempfile::tempdir().unwrap();let store=Store::new(temp.path()).unwrap();
        let path=temp.path().join("original.jpg");let bytes=b"synthetic bytes";
        std::fs::write(&path,bytes).unwrap();
        let sha=Sha256::digest(bytes).iter().map(|v|format!("{v:02x}")).collect::<String>();
        let (good,first)=store.cloud_verify_cached("original.jpg",bytes.len() as u64,&sha,None,||false).unwrap();assert_eq!(good,Some(true));
        let (good,same)=store.cloud_verify_cached("original.jpg",bytes.len() as u64,&sha,first,||false).unwrap();assert_eq!(good,Some(true));assert_eq!(same,first);
        std::fs::write(&path,vec![0;bytes.len()]).unwrap();
        assert_eq!(store.cloud_verify_cached("original.jpg",bytes.len() as u64,&sha,first,||false).unwrap(),(Some(false),None));
        std::fs::rename(&path,temp.path().join("old.jpg")).unwrap();std::fs::write(&path,bytes).unwrap();
        let (good,replacement)=store.cloud_verify_cached("original.jpg",bytes.len() as u64,&sha,first,||false).unwrap();assert_eq!(good,Some(true));
        if first.is_some(){assert!(replacement.is_some());assert_ne!(replacement,first)}
    }
    use super::*;

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn usb_stage(store:&Store,bytes:&[u8])->tempfile::NamedTempFile{
        let mut stage=tempfile::Builder::new().prefix("usb-").suffix(".part").tempfile_in(store.ensure_staging_dir().unwrap()).unwrap();
        stage.write_all(bytes).unwrap();stage.as_file().sync_all().unwrap();stage
    }
    #[test]
    fn usb_stage_checked_atomic_move_and_collision(){
        let dir=root();let store=Store::new(dir.path()).unwrap();let bytes=b"verified USB bytes";let sha=hex(&Sha256::digest(bytes));
        let mut stage=store.prepare_usb_stage(usb_stage(&store,bytes),bytes.len() as u64,&sha).unwrap();let old=stage.path().to_owned();
        store.publish(&b"old original"[..],"imported/a.jpg",None).unwrap();
        assert!(matches!(store.publish_usb_stage(&mut stage,"imported/a.jpg"),Err(StoreError::OverwriteForbidden(_))));
        assert!(old.exists());assert_eq!(std::fs::read(dir.path().join("imported/a.jpg")).unwrap(),b"old original");
        let published=store.publish_usb_stage(&mut stage,"imported/b.jpg").unwrap();
        assert_eq!(published.sha256,sha);
        #[cfg(windows)]{assert!(stage.direct,"NTFS fixture should use the direct handle path");assert!(!old.exists());assert_eq!(stage_windows::final_path(&stage.file).unwrap(),store.root().join("imported/b.jpg"));}
        drop(stage);assert!(!old.exists());assert_eq!(std::fs::read(dir.path().join("imported/b.jpg")).unwrap(),bytes);
    }
    #[test]
    fn usb_stage_bad_size_hash_and_duplicate_are_safe(){
        let dir=root();let store=Store::new(dir.path()).unwrap();let bytes=b"same";
        let sha=hex(&Sha256::digest(bytes));
        assert!(matches!(store.prepare_usb_stage(usb_stage(&store,bytes),5,&sha),Err(StoreError::LengthMismatch{..})));
        assert!(matches!(store.prepare_usb_stage(usb_stage(&store,bytes),4,&"0".repeat(64)),Err(StoreError::HashMismatch{..})));
        store.publish(&bytes[..],"a.jpg",None).unwrap();
        let mut stage=store.prepare_usb_stage(usb_stage(&store,bytes),4,&sha).unwrap();let old=stage.path().to_owned();
        assert_eq!(store.publish_usb_stage(&mut stage,"a.jpg").unwrap().sha256,sha);drop(stage);assert!(!old.exists());
        assert_eq!(std::fs::read_dir(store.ensure_staging_dir().unwrap()).unwrap().count(),0);
        assert_eq!(std::fs::read(dir.path().join("a.jpg")).unwrap(),bytes);
    }
    #[test]
    fn large_usb_original_still_checks_every_byte_and_preserves_collision(){
        assert_eq!(verification_buffer(128*1024).len(),128*1024);
        assert_eq!(verification_buffer(1024*1024).len(),1024*1024);
        assert_eq!(verification_buffer(u64::MAX).len(),1024*1024);
        let dir=root();let store=Store::new(dir.path()).unwrap();
        let data:Vec<u8>=(0..8*1024*1024+17).map(|i|(i%251) as u8).collect();
        let sha=hex(&Sha256::digest(&data));
        let mut bad=data.clone();*bad.last_mut().unwrap()^=1;
        assert!(matches!(store.prepare_usb_stage(usb_stage(&store,&bad),data.len() as u64,&sha),Err(StoreError::HashMismatch{..})));
        let mut stage=store.prepare_usb_stage(usb_stage(&store,&data),data.len() as u64,&sha).unwrap();
        store.publish_usb_stage(&mut stage,"imported/large.mov").unwrap();
        drop(stage);
        assert_eq!(store.verify("imported/large.mov",data.len() as u64,&sha).unwrap(),Some(true));
        let mut changed=store.prepare_usb_stage(usb_stage(&store,&bad),bad.len() as u64,&hex(&Sha256::digest(&bad))).unwrap();
        assert!(matches!(store.publish_usb_stage(&mut changed,"imported/large.mov"),Err(StoreError::OverwriteForbidden(_))));
        assert_eq!(std::fs::read(dir.path().join("imported/large.mov")).unwrap(),data);
    }

    #[test]
    fn existing_stage_is_retained_and_collision_fails_closed(){
        let d=tempfile::tempdir().unwrap();let r=d.path().canonicalize().unwrap();
        let old=r.join(".ifoto-staging");std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("usb-retained.part"),b"interrupted").unwrap();
        let store=Store::new(&r).unwrap();assert_eq!(store.ensure_staging_dir().unwrap(),old);
        let new=r.join(crate::service_paths::STAGING);std::fs::create_dir(&new).unwrap();
        assert!(store.ensure_staging_dir().is_err());assert!(Store::new(&r).is_err());
        assert_eq!(std::fs::read(old.join("usb-retained.part")).unwrap(),b"interrupted");
        std::fs::remove_dir(new).unwrap();
        assert_eq!(store.ensure_staging_dir().unwrap(),old);drop(store);
        assert_eq!(std::fs::read(old.join("usb-retained.part")).unwrap(),b"interrupted");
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
        for _ in 0..50 {
            let dir=root();let p=dir.path().to_owned();
            let start=std::sync::Arc::new(std::sync::Barrier::new(3));
            let launch=|bytes:&'static [u8]|{let p=p.clone();let start=start.clone();std::thread::spawn(move||{let store=Store::new(p).unwrap();start.wait();store.publish(bytes,"same.jpg",Some(bytes.len() as u64))})};
            let a=launch(b"usb media");let b=launch(b"wifi media");start.wait();
            let results=[a.join().unwrap(),b.join().unwrap()];
            assert_eq!(results.iter().filter(|r|r.is_ok()).count(),1);
            assert_eq!(results.iter().filter(|r|matches!(r,Err(StoreError::OverwriteForbidden(_)))).count(),1,"{results:?}");
            let data=std::fs::read(dir.path().join("same.jpg")).unwrap();
            let winner=results.iter().find_map(|r|r.as_ref().ok()).unwrap();
            assert_eq!(winner.sha256,hex(&Sha256::digest(&data)));
        }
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


