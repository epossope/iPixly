//! Experimental, adapter-independent resumable staging proof. No production
//! caller or on-disk journal is registered by this feature. The future adapter
//! MUST supply an app-owned ordinary file held exclusively under a verified
//! archive writer lease; this module never opens a path supplied by a journal.
//! Without an authenticated remote cryptographic prefix proof, reconnecting
//! requires replaying the entire prefix. This saves writes, NOT network bytes.
use crate::{
    apple_archive_bindings::ArchiveGuard,
    store::{Store, StoreError, StoredFile},
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

const CHUNK: usize = 1024 * 1024;
const MAX_FILE: u64 = 32 * 1024 * 1024 * 1024;
const MAX_AGE: u64 = 7 * 24 * 60 * 60;
const MAGIC: &[u8; 8] = b"IPXRS001";
const RECORD_LEN: usize = 8 + 5 * 32 + 6 * 8 + 32;

/// Opaque hashes come from the trusted source/authorization resolver, not IPC.
/// The scope binds the exact device and current authorization; resource binds
/// Apple asset/resource identity and exact DCIM path. Size and raw modification
/// time are never treated as content proof.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ResumeIdentity {
    archive: [u8; 32],
    pub scope: [u8; 32],
    pub resource: [u8; 32],
    destination: [u8; 32],
    pub generation: u64,
    pub job: u64,
    pub expected_size: u64,
    pub modified_ns: u64,
}
impl ResumeIdentity {
    pub fn new(
        guard: &ArchiveGuard,
        scope: [u8; 32],
        resource: [u8; 32],
        generation: u64,
        job: u64,
        expected_size: u64,
        modified_ns: u64,
        relative: &str,
    ) -> io::Result<Self> {
        let id = Self {
            archive: guard.resume_identity().map_err(invalid)?,
            scope,
            resource,
            destination: destination_hash(relative)?,
            generation,
            job,
            expected_size,
            modified_ns,
        };
        if !id.valid() {
            return Err(invalid("invalid resume identity"));
        }
        Ok(id)
    }
    fn valid(&self) -> bool {
        self.archive != [0; 32]
            && self.scope != [0; 32]
            && self.resource != [0; 32]
            && self.destination != [0; 32]
            && self.job > 0
            && self.expected_size > 0
            && self.expected_size <= MAX_FILE
            && self.modified_ns > 0
    }
    fn validate(&self, guard: &ArchiveGuard, quota: u64) -> io::Result<()> {
        if !self.valid()
            || self.expected_size > quota
            || self.archive != guard.resume_identity().map_err(invalid)?
        {
            return Err(invalid("resume identity or quota rejected"));
        }
        Ok(())
    }
}

/// A fixed, versioned record. No filesystem path, secret or serialized SHA state.
/// Persist the entire record atomically only after `checkpoint` returns. Its
/// logical scope must be checked again against live authorized queue state.
#[derive(Clone, Copy)]
pub struct Checkpoint {
    identity: ResumeIdentity,
    stage: [u8; 32],
    offset: u64,
    saved_at: u64,
    prefix_sha: [u8; 32],
}
impl Checkpoint {
    pub fn offset(&self) -> u64 {
        self.offset
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(RECORD_LEN);
        out.extend(MAGIC);
        for value in [
            &self.identity.archive,
            &self.identity.scope,
            &self.identity.resource,
            &self.identity.destination,
            &self.stage,
        ] {
            out.extend(value)
        }
        for value in [
            self.identity.generation,
            self.identity.job,
            self.identity.expected_size,
            self.identity.modified_ns,
            self.offset,
            self.saved_at,
        ] {
            out.extend(value.to_le_bytes())
        }
        out.extend(self.prefix_sha);
        out
    }
    pub fn decode(raw: &[u8]) -> io::Result<Self> {
        if raw.len() != RECORD_LEN || &raw[..8] != MAGIC {
            return Err(invalid("invalid resume record"));
        }
        let block = |i: usize| -> [u8; 32] { raw[i..i + 32].try_into().unwrap() };
        let num = |i: usize| -> u64 { u64::from_le_bytes(raw[i..i + 8].try_into().unwrap()) };
        let record = Self {
            identity: ResumeIdentity {
                archive: block(8),
                scope: block(40),
                resource: block(72),
                destination: block(104),
                generation: num(168),
                job: num(176),
                expected_size: num(184),
                modified_ns: num(192),
            },
            stage: block(136),
            offset: num(200),
            saved_at: num(208),
            prefix_sha: block(216),
        };
        if !record.identity.valid()
            || record.stage == [0; 32]
            || record.offset > record.identity.expected_size
            || record.saved_at == 0
        {
            return Err(invalid("invalid resume record fields"));
        }
        Ok(record)
    }
}

fn destination_hash(relative: &str) -> io::Result<[u8; 32]> {
    let mut components = relative.split('/');
    if relative.len() > 4096
        || components.next() != Some("imported")
        || components.clone().next().is_none()
        || components.any(|part| {
            part.is_empty()
                || matches!(part, "." | "..")
                || part.contains(['\\', ':'])
                || part.ends_with(['.', ' '])
                || part.chars().any(char::is_control)
        })
    {
        return Err(invalid("invalid resume destination"));
    }
    let mut h = Sha256::new();
    h.update(b"iPixly resume destination v1\0");
    h.update(relative.as_bytes());
    Ok(h.finalize().into())
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "resume cancelled")
}
fn check_cancel(stop: &mut impl FnMut() -> bool) -> io::Result<()> {
    if stop() { Err(cancelled()) } else { Ok(()) }
}
fn read_exact_checked(
    reader: &mut impl Read,
    buf: &mut [u8],
    stop: &mut impl FnMut() -> bool,
) -> io::Result<()> {
    let mut at = 0;
    while at < buf.len() {
        check_cancel(stop)?;
        match reader.read(&mut buf[at..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) if n <= buf.len() - at => at += n,
            Ok(_) => return Err(invalid("invalid source read length")),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The stage identity is obtained from the exact already-held handle, not path.
/// Require ordinary single-link files; hard links could truncate an original.
#[cfg(windows)]
fn stage_identity(file: &File) -> io::Result<[u8; 32]> {
    use std::{ffi::c_void, os::windows::io::AsRawHandle};
    #[repr(C)]
    struct FileId {
        volume: u64,
        id: [u8; 16],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            h: *mut c_void,
            class: i32,
            info: *mut c_void,
            len: u32,
        ) -> i32;
        fn GetFileInformationByHandle(h: *mut c_void, info: *mut u32) -> i32;
    }
    let mut basic = [0u32; 13];
    let mut id = FileId {
        volume: 0,
        id: [0; 16],
    };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), basic.as_mut_ptr()) } == 0
        || basic[10] != 1
        || basic[0] & (0x10 | 0x400) != 0
        || !file.metadata()?.is_file()
    {
        return Err(invalid("unsafe resume stage"));
    }
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18,
            (&mut id as *mut FileId).cast(),
            std::mem::size_of::<FileId>() as u32,
        )
    } == 0
        || id.volume == 0
        || id.id == [0; 16]
    {
        return Err(invalid("resume stage id unavailable"));
    }
    let mut h = Sha256::new();
    h.update(b"iPixly resume stage win v1\0");
    h.update(id.volume.to_le_bytes());
    h.update(id.id);
    Ok(h.finalize().into())
}
#[cfg(unix)]
fn stage_identity(file: &File) -> io::Result<[u8; 32]> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.ino() == 0 {
        return Err(invalid("unsafe resume stage"));
    }
    let mut h = Sha256::new();
    h.update(b"iPixly resume stage unix v1\0");
    h.update(m.dev().to_le_bytes());
    h.update(m.ino().to_le_bytes());
    Ok(h.finalize().into())
}
#[cfg(not(any(windows, unix)))]
fn stage_identity(_: &File) -> io::Result<[u8; 32]> {
    Err(invalid("resume stage identity unavailable"))
}

pub struct ResumeStage {
    file: File,
    identity: ResumeIdentity,
    stage: [u8; 32],
    offset: u64,
    hash: Sha256,
    poisoned: bool,
}
impl ResumeStage {
    /// Caller creates this empty file exclusively in its same-volume staging
    /// area with an unpredictable name and a held parent/physical archive guard.
    pub fn empty(
        file: File,
        identity: ResumeIdentity,
        guard: &ArchiveGuard,
        quota: u64,
    ) -> io::Result<Self> {
        identity.validate(guard, quota)?;
        let stage = stage_identity(&file)?;
        if file.metadata()?.len() != 0 {
            return Err(invalid("new stage is not empty"));
        }
        Ok(Self {
            file,
            identity,
            stage,
            offset: 0,
            hash: Sha256::new(),
            poisoned: false,
        })
    }
    /// `source` MUST be a newly opened authenticated original at byte zero.
    /// Replay exactly the durable prefix, comparing every byte with local disk.
    /// No mutation (even truncation) before identity, prefix and cancel checks.
    /// On success the source and stage are positioned at the same durable offset.
    pub fn replay(
        mut file: File,
        identity: ResumeIdentity,
        guard: &ArchiveGuard,
        quota: u64,
        record: &Checkpoint,
        now: u64,
        source: &mut impl Read,
        mut stop: impl FnMut() -> bool,
    ) -> io::Result<Self> {
        identity.validate(guard, quota)?;
        let stage = stage_identity(&file)?;
        if identity != record.identity
            || stage != record.stage
            || now < record.saved_at
            || now - record.saved_at > MAX_AGE
            || record.offset > identity.expected_size
        {
            return Err(invalid("stale or mismatched resume record"));
        }
        let len = file.metadata()?.len();
        if len < record.offset || len > identity.expected_size {
            return Err(invalid("resume stage length rejected"));
        }
        file.seek(SeekFrom::Start(0))?;
        let mut remote = vec![0; CHUNK];
        let mut local = vec![0; CHUNK];
        let mut left = record.offset;
        let mut hash = Sha256::new();
        while left > 0 {
            let n = left.min(CHUNK as u64) as usize;
            read_exact_checked(&mut file, &mut local[..n], &mut stop)?;
            read_exact_checked(source, &mut remote[..n], &mut stop)?;
            if local[..n] != remote[..n] {
                return Err(invalid("source prefix changed"));
            }
            hash.update(&local[..n]);
            left -= n as u64;
        }
        let digest: [u8; 32] = hash.clone().finalize().into();
        if digest != record.prefix_sha {
            return Err(invalid("durable prefix hash changed"));
        }
        check_cancel(&mut stop)?;
        identity.validate(guard, quota)?;
        if stage_identity(&file)? != stage || file.metadata()?.len() != len {
            return Err(invalid("stage changed during replay"));
        }
        if len != record.offset {
            file.set_len(record.offset)?;
            file.sync_all()?;
        }
        file.seek(SeekFrom::Start(record.offset))?;
        Ok(Self {
            file,
            identity,
            stage,
            offset: record.offset,
            hash,
            poisoned: false,
        })
    }
    pub fn offset(&self) -> u64 {
        self.offset
    }
    fn check(&self, guard: &ArchiveGuard, quota: u64) -> io::Result<()> {
        self.identity.validate(guard, quota)?;
        if self.poisoned
            || stage_identity(&self.file)? != self.stage
            || self.file.metadata()?.len() != self.offset
        {
            return Err(invalid("resume stage changed or poisoned"));
        }
        Ok(())
    }
    /// Append only bytes read from the same verified source cursor. No partial
    /// chunk advances the digest/offset; on I/O error this handle is poisoned.
    fn append(
        &mut self,
        guard: &ArchiveGuard,
        quota: u64,
        bytes: &[u8],
        mut stop: impl FnMut() -> bool,
    ) -> io::Result<()> {
        check_cancel(&mut stop)?;
        self.check(guard, quota)?;
        if bytes.is_empty()
            || bytes.len() > CHUNK
            || bytes.len() as u64 > self.identity.expected_size - self.offset
        {
            return Err(invalid("resume chunk outside bounds"));
        }
        self.poisoned = true;
        self.file.seek(SeekFrom::Start(self.offset))?;
        self.file.write_all(bytes)?;
        self.hash.update(bytes);
        self.offset += bytes.len() as u64;
        self.poisoned = false;
        Ok(())
    }
    /// Read a bounded chunk from the same source cursor, then append it.
    pub fn copy_next(
        &mut self,
        guard: &ArchiveGuard,
        quota: u64,
        source: &mut impl Read,
        mut stop: impl FnMut() -> bool,
    ) -> io::Result<usize> {
        self.check(guard, quota)?;
        check_cancel(&mut stop)?;
        let n = (self.identity.expected_size - self.offset).min(CHUNK as u64) as usize;
        if n == 0 {
            return Ok(0);
        }
        let mut buf = vec![0; n];
        self.poisoned = true;
        read_exact_checked(source, &mut buf, &mut stop)?;
        self.poisoned = false;
        if let Err(e) = self.append(guard, quota, &buf, &mut stop) {
            self.poisoned = true;
            return Err(e);
        }
        Ok(n)
    }
    /// The app's own durable journal must be committed atomically AFTER this
    /// returns. Crash after sync/before record commit preserves only old offset.
    pub fn checkpoint(&self, guard: &ArchiveGuard, quota: u64, now: u64) -> io::Result<Checkpoint> {
        if now == 0 {
            return Err(invalid("invalid resume timestamp"));
        }
        self.check(guard, quota)?;
        self.file.sync_all()?;
        self.check(guard, quota)?;
        Ok(Checkpoint {
            identity: self.identity,
            stage: self.stage,
            offset: self.offset,
            saved_at: now,
            prefix_sha: self.hash.clone().finalize().into(),
        })
    }
    /// A complete stage still requires exact EOF, live post-read source identity
    /// and full digest. The caller obtains the live identity via a fresh stat in
    /// the closure after EOF; a stale captured listing is not authorization.
    pub fn finish(
        mut self,
        guard: &ArchiveGuard,
        quota: u64,
        source: &mut impl Read,
        post: impl FnOnce() -> io::Result<ResumeIdentity>,
        mut stop: impl FnMut() -> bool,
    ) -> io::Result<CompletedStage> {
        self.check(guard, quota)?;
        if self.offset != self.identity.expected_size {
            return Err(invalid("stage incomplete"));
        }
        check_cancel(&mut stop)?;
        let mut eof = [0; 1];
        if source.read(&mut eof)? != 0 {
            return Err(invalid("source exceeds expected size"));
        }
        if post()? != self.identity {
            return Err(invalid("source changed during transfer"));
        }
        check_cancel(&mut stop)?;
        self.file.sync_all()?;
        self.check(guard, quota)?;
        // Verify the exact stage independently of the source hash, before handoff.
        self.file.seek(SeekFrom::Start(0))?;
        let mut check = Sha256::new();
        let mut buf = vec![0; CHUNK];
        let mut left = self.offset;
        while left > 0 {
            let n = left.min(CHUNK as u64) as usize;
            read_exact_checked(&mut self.file, &mut buf[..n], &mut stop)?;
            check.update(&buf[..n]);
            left -= n as u64;
        }
        if self.file.read(&mut eof)? != 0 || check.finalize() != self.hash.clone().finalize() {
            return Err(invalid("stage full hash mismatch"));
        }
        check_cancel(&mut stop)?;
        self.check(guard, quota)?;
        let sha = self
            .hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok(CompletedStage {
            file: self.file,
            identity: self.identity,
            stage: self.stage,
            sha,
        })
    }
}

pub struct CompletedStage {
    file: File,
    identity: ResumeIdentity,
    stage: [u8; 32],
    sha: String,
}
impl CompletedStage {
    /// Use existing checked atomic no-replace Store path. It deliberately
    /// requires enough free space for a second temporary file; no bypass of
    /// existing Store checks. The adapter keeps the writer lease and journal,
    /// revalidates live authorization and removes its own partial only after
    /// catalog/queue commit (not implemented or registered by this feature).
    pub fn publish(
        &mut self,
        guard: &ArchiveGuard,
        store: &Store,
        live: ResumeIdentity,
        quota: u64,
        relative: &str,
    ) -> Result<StoredFile, StoreError> {
        self.identity.validate(guard, quota)?;
        if live != self.identity
            || guard.root() != store.root()
            || destination_hash(relative)? != self.identity.destination
            || stage_identity(&self.file)? != self.stage
            || self.file.metadata()?.len() != self.identity.expected_size
        {
            return Err(invalid("publication identity changed").into());
        }
        self.file.seek(SeekFrom::Start(0))?;
        store.publish_checked(
            &mut self.file,
            relative,
            self.identity.expected_size,
            &self.sha,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::OpenOptions, io::Cursor, path::Path};
    const QUOTA: u64 = 4 * CHUNK as u64;
    const DEST: &str = "imported/recovered.mov";
    fn rw(path: &Path, create: bool) -> File {
        let mut o = OpenOptions::new();
        o.read(true).write(true).create_new(create);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.share_mode(0);
        }
        o.open(path).unwrap()
    }
    fn identity(
        guard: &ArchiveGuard,
        size: u64,
        scope: [u8; 32],
        generation: u64,
    ) -> ResumeIdentity {
        ResumeIdentity::new(guard, scope, [2; 32], generation, 17, size, 12345, DEST).unwrap()
    }
    fn data() -> Vec<u8> {
        (0..CHUNK * 2 + 17).map(|i| (i % 251) as u8).collect()
    }
    fn prefix_fixture(
        dir: &tempfile::TempDir,
        bytes: &[u8],
    ) -> (
        ArchiveGuard,
        Store,
        std::path::PathBuf,
        ResumeIdentity,
        Checkpoint,
    ) {
        let guard = ArchiveGuard::open(dir.path()).unwrap();
        let store = Store::new(dir.path()).unwrap();
        let path = store.ensure_staging_dir().unwrap().join("fixture.part");
        let id = identity(&guard, bytes.len() as u64, [1; 32], 3);
        let mut stage = ResumeStage::empty(rw(&path, true), id, &guard, QUOTA).unwrap();
        let mut src = Cursor::new(bytes);
        assert_eq!(
            stage.copy_next(&guard, QUOTA, &mut src, || false).unwrap(),
            CHUNK
        );
        let cp = stage.checkpoint(&guard, QUOTA, 100).unwrap();
        drop(stage);
        (guard, store, path, id, cp)
    }
    #[test]
    fn crash_before_journal_commit_replays_and_discards_only_uncommitted_tail_then_publishes() {
        let d = tempfile::tempdir().unwrap();
        let bytes = data();
        let (g, store, path, id, cp) = prefix_fixture(&d, &bytes);
        let mut tail = rw(&path, false);
        tail.seek(SeekFrom::End(0)).unwrap();
        tail.write_all(b"uncommitted tail").unwrap();
        tail.sync_all().unwrap();
        drop(tail);
        let record = Checkpoint::decode(&cp.encode()).unwrap();
        let mut src = Cursor::new(&bytes);
        let mut s = ResumeStage::replay(
            rw(&path, false),
            id,
            &g,
            QUOTA,
            &record,
            101,
            &mut src,
            || false,
        )
        .unwrap();
        assert_eq!(src.position(), CHUNK as u64);
        assert_eq!(s.offset(), CHUNK as u64);
        assert_eq!(s.file.metadata().unwrap().len(), CHUNK as u64);
        while s.copy_next(&g, QUOTA, &mut src, || false).unwrap() != 0 {}
        let mut completed = s.finish(&g, QUOTA, &mut src, || Ok(id), || false).unwrap();
        assert!(
            completed
                .publish(&g, &store, id, QUOTA, "imported/wrong.mov")
                .is_err()
        );
        let saved = completed.publish(&g, &store, id, QUOTA, DEST).unwrap();
        assert_eq!(saved.size, bytes.len() as u64);
        assert_eq!(std::fs::read(d.path().join(DEST)).unwrap(), bytes);
        assert_eq!(
            store.verify(DEST, saved.size, &saved.sha256).unwrap(),
            Some(true)
        );
    }
    #[test]
    fn same_metadata_changed_prefix_and_tampered_local_prefix_are_rejected_without_truncation() {
        let d = tempfile::tempdir().unwrap();
        let bytes = data();
        let (g, _store, path, id, cp) = prefix_fixture(&d, &bytes);
        let mut src = bytes.clone();
        src[11] ^= 1;
        let mut cursor = Cursor::new(&src);
        assert!(
            ResumeStage::replay(
                rw(&path, false),
                id,
                &g,
                QUOTA,
                &cp,
                101,
                &mut cursor,
                || false
            )
            .is_err()
        );
        assert_eq!(std::fs::metadata(&path).unwrap().len(), CHUNK as u64);
        let mut file = rw(&path, false);
        file.seek(SeekFrom::Start(11)).unwrap();
        file.write_all(&src[11..12]).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let mut cursor = Cursor::new(&src);
        assert!(
            ResumeStage::replay(
                rw(&path, false),
                id,
                &g,
                QUOTA,
                &cp,
                101,
                &mut cursor,
                || false
            )
            .is_err()
        );
        assert_eq!(std::fs::metadata(&path).unwrap().len(), CHUNK as u64);
    }
    #[test]
    fn exact_identity_age_quota_and_stage_object_are_required() {
        let d = tempfile::tempdir().unwrap();
        let bytes = data();
        let (g, store, path, id, cp) = prefix_fixture(&d, &bytes);
        for wrong in [
            identity(&g, id.expected_size, [3; 32], 3),
            identity(&g, id.expected_size, [1; 32], 4),
            identity(&g, id.expected_size + 1, [1; 32], 3),
        ] {
            let mut cursor = Cursor::new(&bytes);
            assert!(
                ResumeStage::replay(
                    rw(&path, false),
                    wrong,
                    &g,
                    QUOTA,
                    &cp,
                    101,
                    &mut cursor,
                    || false
                )
                .is_err()
            );
            assert_eq!(cursor.position(), 0);
        }
        for (quota, now) in [(1, 101), (QUOTA, 99), (QUOTA, 101 + MAX_AGE)] {
            let mut cursor = Cursor::new(&bytes);
            assert!(
                ResumeStage::replay(
                    rw(&path, false),
                    id,
                    &g,
                    quota,
                    &cp,
                    now,
                    &mut cursor,
                    || false
                )
                .is_err()
            );
            assert_eq!(cursor.position(), 0);
        }
        let replacement = store.ensure_staging_dir().unwrap().join("different.part");
        std::fs::write(&replacement, &bytes[..CHUNK]).unwrap();
        let mut cursor = Cursor::new(&bytes);
        assert!(
            ResumeStage::replay(
                rw(&replacement, false),
                id,
                &g,
                QUOTA,
                &cp,
                101,
                &mut cursor,
                || false
            )
            .is_err()
        );
        assert_eq!(cursor.position(), 0);
        let second = tempfile::tempdir().unwrap();
        let other = ArchiveGuard::open(second.path()).unwrap();
        assert!(
            ResumeStage::replay(
                rw(&path, false),
                id,
                &other,
                QUOTA,
                &cp,
                101,
                &mut cursor,
                || false
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&replacement).unwrap(), bytes[..CHUNK]);
    }
    #[test]
    fn cancellation_and_short_read_do_not_advance_checkpoint_or_allow_blind_retry() {
        let d = tempfile::tempdir().unwrap();
        let bytes = data();
        let (g, _store, path, id, cp) = prefix_fixture(&d, &bytes);
        let mut src = Cursor::new(&bytes);
        let mut calls = 0;
        assert!(
            ResumeStage::replay(rw(&path, false), id, &g, QUOTA, &cp, 101, &mut src, || {
                calls += 1;
                calls > 1
            })
            .is_err()
        );
        assert_eq!(std::fs::metadata(&path).unwrap().len(), CHUNK as u64);
        let mut src = Cursor::new(&bytes[..CHUNK + 3]);
        let mut s =
            ResumeStage::replay(rw(&path, false), id, &g, QUOTA, &cp, 101, &mut src, || {
                false
            })
            .unwrap();
        assert!(s.copy_next(&g, QUOTA, &mut src, || false).is_err());
        assert_eq!(s.offset(), CHUNK as u64);
        assert!(s.checkpoint(&g, QUOTA, 102).is_err());
        drop(s);
        let mut src = Cursor::new(&bytes);
        let s = ResumeStage::replay(rw(&path, false), id, &g, QUOTA, &cp, 103, &mut src, || {
            false
        })
        .unwrap();
        assert_eq!(s.offset(), CHUNK as u64);
    }
    #[test]
    fn full_eof_post_identity_and_destination_collision_are_verified() {
        let d = tempfile::tempdir().unwrap();
        let bytes = data();
        let (g, store, path, id, cp) = prefix_fixture(&d, &bytes);
        let mut extra = bytes.clone();
        extra.push(1);
        let mut src = Cursor::new(&extra);
        let mut s =
            ResumeStage::replay(rw(&path, false), id, &g, QUOTA, &cp, 101, &mut src, || {
                false
            })
            .unwrap();
        while s.copy_next(&g, QUOTA, &mut src, || false).unwrap() != 0 {}
        assert!(s.finish(&g, QUOTA, &mut src, || Ok(id), || false).is_err());
        let mut src = Cursor::new(&bytes);
        let mut s =
            ResumeStage::replay(rw(&path, false), id, &g, QUOTA, &cp, 102, &mut src, || {
                false
            })
            .unwrap();
        while s.copy_next(&g, QUOTA, &mut src, || false).unwrap() != 0 {}
        let mut wrong = id;
        wrong.modified_ns += 1;
        assert!(
            s.finish(&g, QUOTA, &mut src, || Ok(wrong), || false)
                .is_err()
        );
        let mut src = Cursor::new(&bytes);
        let mut s =
            ResumeStage::replay(rw(&path, false), id, &g, QUOTA, &cp, 103, &mut src, || {
                false
            })
            .unwrap();
        while s.copy_next(&g, QUOTA, &mut src, || false).unwrap() != 0 {}
        let mut c = s.finish(&g, QUOTA, &mut src, || Ok(id), || false).unwrap();
        store
            .publish(&b"existing original"[..], DEST, None)
            .unwrap();
        assert!(matches!(
            c.publish(&g, &store, id, QUOTA, DEST),
            Err(StoreError::OverwriteForbidden(_))
        ));
        assert_eq!(
            std::fs::read(d.path().join(DEST)).unwrap(),
            b"existing original"
        );
    }
    #[test]
    fn record_parser_rejects_truncation_version_and_unbounded_offsets() {
        let d = tempfile::tempdir().unwrap();
        let bytes = data();
        let (_g, _s, _p, _id, cp) = prefix_fixture(&d, &bytes);
        for rel in [
            "../foo",
            "imported/../bad",
            "imported/a:b",
            "imported/",
            "imported/bad ",
        ] {
            assert!(destination_hash(rel).is_err());
        }
        let encoded = cp.encode();
        assert_eq!(encoded.len(), RECORD_LEN);
        assert!(Checkpoint::decode(&encoded[..RECORD_LEN - 1]).is_err());
        let mut bad = encoded.clone();
        bad[7] = 0;
        assert!(Checkpoint::decode(&bad).is_err());
        let mut bad = encoded.clone();
        bad[200..208].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(Checkpoint::decode(&bad).is_err());
    }
    #[test]
    fn hardlinked_stage_is_rejected_before_write() {
        let d = tempfile::tempdir().unwrap();
        let g = ArchiveGuard::open(d.path()).unwrap();
        let path = d.path().join("stage");
        let second = d.path().join("other");
        std::fs::write(&path, b"").unwrap();
        if std::fs::hard_link(&path, &second).is_err() {
            return;
        }
        let id = identity(&g, 12, [1; 32], 3);
        assert!(ResumeStage::empty(rw(&path, false), id, &g, QUOTA).is_err());
        assert_eq!(std::fs::metadata(&second).unwrap().len(), 0);
    }
}
