//! Feature-disabled native provider factory and exact private worker proof.
//! Real provider launch requires an immutable reviewed activated package pin;
//! no env/IPC flag, arbitrary executable/arguments, or renderer credentials.
//! Actual tests use only exact zero-capability synthetic children and fixtures.
use crate::cloud_owner_wire::Error as WireError;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const REAL_TREE: &str = "dd57000d014e7adaf0458c2ee6436c5d17e046bd477ffc0c6cc1af585c5a867d";
const REAL_DIRS: &str = "eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b";
#[derive(Clone, Copy)]
struct Pin {
    proof: PackageProof,
    tree: &'static str,
    dirs: &'static str,
}
// Deliberately compile-time reviewed pin only. Never activate with env/IPC.
#[cfg(not(feature = "experimental-cloud-provider-local"))]
const ACTIVE_PROVIDER_PIN: Option<Pin> = None;
// Exact separately reviewed local-only activated package. No production
// default; changed resource bytes or flags cannot be substituted.
#[cfg(feature = "experimental-cloud-provider-local")]
const ACTIVE_PROVIDER_PIN: Option<Pin> = Some(Pin {
    proof: PackageProof {
        files: 2156,
        directories: 206,
        bytes: 45699396,
    },
    tree: "652bd6a2fa5fdfdb6a4e8bc8bdda9e034e645edb767ff476cb8039eccc102a21",
    dirs: "eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b",
});
// V4 must receive its own separately reviewed immutable runtime/package
// pin. V3's accepted tree is explicitly NOT sufficient.
#[cfg(all(feature="experimental-cloud-v4-factory",not(feature="experimental-cloud-v4-provider-local")))]
const ACTIVE_PROVIDER_V4_PIN:Option<Pin>=None;
// Exact separately verified local candidate. Public/default builds remain off.
#[cfg(feature="experimental-cloud-v4-provider-local")]
const ACTIVE_PROVIDER_V4_PIN:Option<Pin>=Some(Pin{
    proof:PackageProof{files:2161,directories:206,bytes:45795079},
    tree:"981bff4c423e0acbd0bbe2809f28d6c41c4fa6d539d658156ec38ac2c280a091",
    dirs:"eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b",
});
/// Test-only exact candidate package, never a production activation pin.
/// Actual native first prompt fixture has zero network capabilities.
#[cfg(all(test,feature="experimental-cloud-v4-factory"))]
const V4_PROMPT_PROOF_PIN:Pin=Pin{
    proof:PackageProof{files:2160,directories:206,bytes:45750155},
    tree:"dbb3d250cbd6dd74f73a44bac68e249746732bff52af5344e6cab3c1f4b0541a",
    dirs:"eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b",
};
/// Distinct stdlib-only synthetic child; compiled only for tests, zero
/// network capability. Never valid for the reviewed provider launch path.
#[cfg(all(test,feature="experimental-cloud-v4-factory"))]
const V4_SYNTHETIC_PIN:Pin=Pin{
    proof:PackageProof{files:42,directories:1,bytes:24590607},
    tree:"73a650479d3f1940b7efdb6e38763f16daacc41c4e8269b388fd3d0328aad759",
    dirs:"2508afa33c185e4a00537421c428fcdb57ddf5db2e862955768a0ae342a62781",
};
/// Session-aware provider first-prompt proof only; never active provider.
#[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
const V4_SESSION_PROMPT_PIN:Pin=Pin{
    proof:PackageProof{files:2161,directories:206,bytes:45795079},
    tree:"981bff4c423e0acbd0bbe2809f28d6c41c4fa6d539d658156ec38ac2c280a091",
    dirs:"eb5efa83a9daf7be0a9dd149578097ebfb1740332a126143fd32ed7d4135c28b",
};
/// Separate zero-cap synthetic remembered-session child.
#[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
const V4_REMEMBER_SYNTHETIC_PIN:Pin=Pin{
    proof:PackageProof{files:43,directories:1,bytes:24597054},
    tree:"dd1ccf7d91acf53dbca0fa26da8f6b7fa57ed895343d33bf00b2fd67e418d3b7",
    dirs:"2508afa33c185e4a00537421c428fcdb57ddf5db2e862955768a0ae342a62781",
};
const STAGE_FIXTURE_PIN: Pin = Pin {
    proof: PackageProof {
        files: 42,
        directories: 0,
        bytes: 24570762,
    },
    tree: "b74f67f31186c5af729b0d16894fdc0176c677d70d69777090bd0a2497f9eed8",
    dirs: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
};
const SYNTH_TREE: &str = "6c85bf75c0eb630242652cb8c14928c6770218bd93d2b8ee6b5a6e0f5e82f31b";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Package,
    PackagePin,
    ScratchBase,
    ScratchCopy,
    ScratchAcl,
    AppContainerProfile,
    Capability,
    PrivatePipe,
    ChildCreate,
    ChildIdentity,
    ChildJob,
    ChildResume,
    WorkerTransport,
    WorkerProtocol,
    WorkerRefused,
    AuthenticationPhase(u8),
    SessionRequired,
    SessionUnavailable,
    Disabled,
    Native,
    Identity,
    Deadline,
    Cleanup,
    Stale,
    Refused,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackageProof {
    pub files: usize,
    pub directories: usize,
    pub bytes: u64,
}
fn hex(d: &[u8]) -> String {
    d.iter().map(|x| format!("{x:02x}")).collect()
}
fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 500
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-/+".contains(&b))
        && s.split('/').all(|p| {
            !p.is_empty() && p != "." && p != ".." && !p.ends_with('.') && !p.ends_with(' ')
        })
}
fn directory(path: &Path) -> Result<File, Error> {
    let f = OpenOptions::new()
        .access_mode(0x80)
        .share_mode(3)
        .custom_flags(0x02200000)
        .open(path)
        .map_err(|_| Error::Package)?;
    let m = f.metadata().map_err(|_| Error::Package)?;
    if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
        return Err(Error::Package);
    }
    Ok(f)
}
fn held_ancestors(path: &Path) -> Result<Vec<File>, Error> {
    let mut ancestors: Vec<_> = path
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    ancestors.reverse();
    ancestors.into_iter().map(directory).collect()
}
fn file(path: &Path, deletion: bool) -> Result<File, Error> {
    let f = OpenOptions::new()
        .access_mode(if deletion {
            0x80000000 | 0x00010000
        } else {
            0x80000000
        })
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(path)
        .map_err(|_| Error::Package)?;
    let m = f.metadata().map_err(|_| Error::Package)?;
    if !m.is_file() || m.file_attributes() & 0x400 != 0 {
        return Err(Error::Package);
    }
    Ok(f)
}
struct Tree {
    #[allow(dead_code)]
    root: PathBuf,
    _root: File,
    _ancestors: Vec<File>,
    _dirs: Vec<(String, File)>,
    #[allow(dead_code)]
    files: Vec<(String, File)>,
    proof: PackageProof,
    tree: String,
    dir_tree: String,
}
impl Tree {
    fn open(root: &Path) -> Result<Self, Error> {
        Self::open_mode(root, false)
    }
    fn open_mode(root: &Path, deletion: bool) -> Result<Self, Error> {
        if !root.is_absolute() {
            return Err(Error::Package);
        }
        let ancestors = held_ancestors(root)?;
        let held = directory(root)?;
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        let mut pending = vec![String::new()];
        while let Some(base) = pending.pop() {
            let p = root.join(&base);
            for entry in fs::read_dir(p).map_err(|_| Error::Package)? {
                let e = entry.map_err(|_| Error::Package)?;
                let n = e.file_name();
                let n = n.to_str().ok_or(Error::Package)?;
                let rel = if base.is_empty() {
                    n.into()
                } else {
                    format!("{base}/{n}")
                };
                if !valid_name(&rel) || files.len() + dirs.len() >= 2600 {
                    return Err(Error::Package);
                }
                let m = fs::symlink_metadata(e.path()).map_err(|_| Error::Package)?;
                if m.file_attributes() & 0x400 != 0 {
                    return Err(Error::Package);
                }
                if m.is_dir() {
                    dirs.push((rel.clone(), directory(&e.path())?));
                    pending.push(rel)
                } else if m.is_file() {
                    files.push((rel, file(&e.path(), deletion)?))
                } else {
                    return Err(Error::Package);
                }
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        dirs.sort_by(|a, b| a.0.cmp(&b.0));
        let mut h = Sha256::new();
        let mut dh = Sha256::new();
        let mut bytes = 0u64;
        let mut buf = [0u8; 65536];
        for (name, f) in &mut files {
            let size = f.metadata().map_err(|_| Error::Package)?.len();
            bytes = bytes.checked_add(size).ok_or(Error::Package)?;
            if bytes > MAX_BYTES {
                return Err(Error::Package);
            }
            let mut digest = Sha256::new();
            let mut seen = 0u64;
            loop {
                let n = f.read(&mut buf).map_err(|_| Error::Package)?;
                if n == 0 {
                    break;
                }
                seen += n as u64;
                if seen > size {
                    return Err(Error::Package);
                }
                digest.update(&buf[..n])
            }
            if seen != size {
                return Err(Error::Package);
            }
            f.seek(SeekFrom::Start(0)).map_err(|_| Error::Package)?;
            h.update((name.len() as u16).to_le_bytes());
            h.update(name.as_bytes());
            h.update(size.to_le_bytes());
            h.update(digest.finalize());
        }
        for (name, _) in &dirs {
            dh.update((name.len() as u16).to_le_bytes());
            dh.update(name.as_bytes())
        }
        let proof = PackageProof {
            files: files.len(),
            directories: dirs.len(),
            bytes,
        };
        Ok(Self {
            root: root.into(),
            _root: held,
            _ancestors: ancestors,
            _dirs: dirs,
            files,
            proof,
            tree: hex(&h.finalize()),
            dir_tree: hex(&dh.finalize()),
        })
    }
    fn matches(&self, proof: PackageProof, tree: &str, dirs: &str) -> bool {
        self.proof == proof && self.tree == tree && self.dir_tree == dirs
    }
}
/// Exact reviewed disabled 502fa6 runtime tree, no launcher. Expected path
/// from trusted native package builder only, never renderer or user album.
/// Re-pinning is required after any deliberate activation/source change.
pub fn verify_disabled_review_package(root: &Path) -> Result<PackageProof, Error> {
    let tree = Tree::open(root)?;
    let expected = PackageProof {
        files: 2156,
        directories: 206,
        bytes: 45693251,
    };
    if !tree.matches(expected, REAL_TREE, REAL_DIRS) {
        return Err(Error::Package);
    }
    Ok(expected)
}
/// Production launcher deliberately refuses: the reviewed package contains OFF
/// flags, and actual internetClient capability/output ACL and provider process
/// launch require a separate owner-approved reviewed package and proof.
pub fn reviewed_provider_launch_disabled() -> Result<(), Error> {
    Err(Error::Disabled)
}

mod native {
    use super::*;
    use crate::cloud_owner_wire::{ConnectGrant, Grant, PrivatePipe, Session};
    use std::{
        ffi::c_void,
        mem::size_of,
        os::windows::{ffi::OsStrExt, io::AsRawHandle},
        ptr::{null, null_mut},
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::*,
        Security::{Authorization::*, Cryptography::BCryptGenRandom, Isolation::*, *},
        Storage::FileSystem::*,
        System::{
            Com::CoTaskMemFree, JobObjects::*, Pipes::*, Registry::*,
            SystemInformation::GetWindowsDirectoryW, Threading::*,
        },
    };
    const FIXTURE: PackageProof = PackageProof {
        files: 41,
        directories: 0,
        bytes: 24567764,
    };
    const EMPTY_DIRS: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    fn pathwide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }
    fn str_ptr(p: *const u16) -> Result<String, Error> {
        if p.is_null() {
            return Err(Error::Native);
        }
        let mut n = 0;
        while n < 32768 && unsafe { *p.add(n) } != 0 {
            n += 1
        }
        if n == 32768 {
            return Err(Error::Native);
        }
        String::from_utf16(unsafe { std::slice::from_raw_parts(p, n) }).map_err(|_| Error::Native)
    }
    struct Handle(usize);
    impl Handle {
        fn new(h: HANDLE) -> Result<Self, Error> {
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                return Err(Error::Native);
            }
            Ok(Self(h as usize))
        }
        fn get(&self) -> HANDLE {
            self.0 as HANDLE
        }
    }
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.get());
            }
        }
    }
    struct Sid(PSID);
    impl Drop for Sid {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    FreeSid(self.0);
                }
            }
        }
    }
    struct Local(*mut c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }
    fn random() -> Result<[u8; 32], Error> {
        let mut b = [0; 32];
        if unsafe { BCryptGenRandom(null_mut(), b.as_mut_ptr(), 32, 2) } != 0 {
            return Err(Error::Native);
        }
        Ok(b)
    }
    fn token(process: HANDLE) -> Result<Handle, Error> {
        let mut h = null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut h) } == 0 {
            return Err(Error::Identity);
        }
        Handle::new(h)
    }
    fn token_u32(t: &Handle, kind: TOKEN_INFORMATION_CLASS) -> Result<u32, Error> {
        let mut v = 0u32;
        let mut n = 0;
        if unsafe { GetTokenInformation(t.get(), kind, (&mut v as *mut u32).cast(), 4, &mut n) }
            == 0
            || n != 4
        {
            return Err(Error::Identity);
        }
        Ok(v)
    }
    fn token_blob(t: &Handle, kind: TOKEN_INFORMATION_CLASS) -> Result<Vec<usize>, Error> {
        let mut n = 0;
        unsafe { GetTokenInformation(t.get(), kind, null_mut(), 0, &mut n) };
        if n == 0 || n > 65536 {
            return Err(Error::Identity);
        }
        let mut b = vec![0usize; (n as usize).div_ceil(size_of::<usize>())];
        if unsafe { GetTokenInformation(t.get(), kind, b.as_mut_ptr().cast(), n, &mut n) } == 0 {
            return Err(Error::Identity);
        }
        Ok(b)
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Provider,
        #[cfg(feature="experimental-cloud-v4-factory")]
        ProviderV4,
        #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
        V4PromptFixture,
        #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
        V4SessionPromptFixture,
        #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
        SyntheticV4,
        #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
        SyntheticV4Remember,
        Fixture,
        LegacyFixture,
        #[cfg(test)]
        CapabilityFixture,
        #[cfg(test)]
        PackagePreflight,
    }
    impl Kind {
        fn pin(self) -> Result<Pin, Error> {
            match self {
                Self::Provider => ACTIVE_PROVIDER_PIN.ok_or(Error::Disabled),
                #[cfg(feature="experimental-cloud-v4-factory")]
                Self::ProviderV4 => ACTIVE_PROVIDER_V4_PIN.ok_or(Error::Disabled),
                #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
                Self::V4PromptFixture => Ok(V4_PROMPT_PROOF_PIN),
                #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
                Self::V4SessionPromptFixture => Ok(V4_SESSION_PROMPT_PIN),
                #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
                Self::SyntheticV4 => Ok(V4_SYNTHETIC_PIN),
                #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
                Self::SyntheticV4Remember => Ok(V4_REMEMBER_SYNTHETIC_PIN),
                Self::Fixture => Ok(STAGE_FIXTURE_PIN),
                #[cfg(test)]
                Self::CapabilityFixture => Ok(STAGE_FIXTURE_PIN),
                #[cfg(test)]
                Self::PackagePreflight => ACTIVE_PROVIDER_PIN.ok_or(Error::Disabled),
                Self::LegacyFixture => Ok(Pin {
                    proof: FIXTURE,
                    tree: SYNTH_TREE,
                    dirs: EMPTY_DIRS,
                }),
            }
        }
        fn output(self) -> bool {
            self != Self::LegacyFixture
        }
        fn live(self)->bool{
            match self{
                Self::Provider=>true,
                #[cfg(feature="experimental-cloud-v4-factory")]
                Self::ProviderV4=>true,
                #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
                Self::V4PromptFixture=>true,
                #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
                Self::V4SessionPromptFixture=>true,
                _=>false,
            }
        }
    }
    struct Capability {
        storage: Vec<usize>,
    }
    impl Capability {
        fn internet() -> Result<Self, Error> {
            let mut n = SECURITY_MAX_SID_SIZE;
            let mut storage = vec![0usize; (n as usize).div_ceil(size_of::<usize>())];
            if unsafe {
                CreateWellKnownSid(
                    WinCapabilityInternetClientSid,
                    null_mut(),
                    storage.as_mut_ptr().cast(),
                    &mut n,
                )
            } == 0
            {
                return Err(Error::Identity);
            }
            Ok(Self { storage })
        }
        fn sid(&self) -> PSID {
            self.storage.as_ptr().cast_mut().cast()
        }
    }
    fn verify_child(
        process: HANDLE,
        pid: u32,
        exe: &Path,
        sid: PSID,
        capability: Option<&Capability>,
    ) -> Result<(), Error> {
        if unsafe { GetProcessId(process) } != pid {
            return Err(Error::Identity);
        }
        let mut buf = vec![0u16; 32768];
        let mut n = buf.len() as u32;
        if unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut n) } == 0 {
            return Err(Error::Identity);
        }
        let got = String::from_utf16(&buf[..n as usize]).map_err(|_| Error::Identity)?;
        fn norm(s: &str) -> String {
            s.strip_prefix(r"\\?\").unwrap_or(s).to_ascii_lowercase()
        }
        if norm(&got) != norm(exe.to_str().ok_or(Error::Identity)?) {
            return Err(Error::Identity);
        }
        let t = token(process)?;
        if token_u32(&t, TokenIsAppContainer)? != 1 {
            return Err(Error::Identity);
        }
        let blob = token_blob(&t, TokenAppContainerSid)?;
        let info = unsafe { &*(blob.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()) };
        if info.TokenAppContainer.is_null() || unsafe { EqualSid(info.TokenAppContainer, sid) } == 0
        {
            return Err(Error::Identity);
        }
        let caps = token_blob(&t, TokenCapabilities)?;
        let count = unsafe { *(caps.as_ptr().cast::<u32>()) };
        match capability {
            None if count == 0 => {}
            Some(cap)
                if count == 1 && caps.len() * size_of::<usize>() >= size_of::<TOKEN_GROUPS>() =>
            {
                let groups = unsafe { &*(caps.as_ptr().cast::<TOKEN_GROUPS>()) };
                if groups.Groups[0].Sid.is_null()
                    || unsafe { EqualSid(groups.Groups[0].Sid, cap.sid()) } == 0
                {
                    return Err(Error::Identity);
                }
            }
            _ => return Err(Error::Identity),
        }
        Ok(())
    }
    fn sid_string(sid: PSID) -> Result<String, Error> {
        let mut p = null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut p) } == 0 {
            return Err(Error::Native);
        }
        let _free = Local(p.cast());
        str_ptr(p)
    }
    fn container_folder(sid: &str) -> Option<PathBuf> {
        let mut p = null_mut();
        if unsafe { GetAppContainerFolderPath(wide(sid).as_ptr(), &mut p) } != 0 || p.is_null() {
            return None;
        }
        let path = str_ptr(p).ok().map(PathBuf::from);
        unsafe { CoTaskMemFree(p.cast()) };
        path
    }
    fn mapping_absent(sid: &str) -> bool {
        let name = wide(&format!(
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings\{sid}"
        ));
        let mut h = null_mut();
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, KEY_READ, &mut h) };
        if rc == 0 {
            unsafe { RegCloseKey(h) };
            false
        } else {
            rc == ERROR_FILE_NOT_FOUND
        }
    }
    struct Profile {
        name: String,
        sid: Sid,
        sid_text: String,
        folder: PathBuf,
        created: bool,
    }
    impl Profile {
        fn create(capability: Option<&Capability>) -> Result<Self, Error> {
            if token_u32(&token(unsafe { GetCurrentProcess() })?, TokenElevation)? != 0 {
                return Err(Error::Identity);
            }
            let name = format!("iPixly.NativeProviderWorker.{}", hex(&random()?[..16]));
            let w = wide(&name);
            let mut derived = null_mut();
            if unsafe { DeriveAppContainerSidFromAppContainerName(w.as_ptr(), &mut derived) } != 0 {
                return Err(Error::Native);
            }
            let derived = Sid(derived);
            let sid_text = sid_string(derived.0)?;
            if !mapping_absent(&sid_text) || container_folder(&sid_text).is_some_and(|p| p.exists())
            {
                return Err(Error::Identity);
            }
            let caps = capability.map(|c| SID_AND_ATTRIBUTES {
                Sid: c.sid(),
                Attributes: 4,
            });
            let mut actual = null_mut();
            if unsafe {
                CreateAppContainerProfile(
                    w.as_ptr(),
                    wide("iPixly private cloud worker").as_ptr(),
                    wide("Scoped owner-approved provider worker").as_ptr(),
                    caps.as_ref().map_or(null(), |c| c as *const _),
                    u32::from(caps.is_some()),
                    &mut actual,
                )
            } != 0
            {
                return Err(Error::Native);
            }
            let mut p = Self {
                name,
                sid: Sid(actual),
                sid_text,
                folder: PathBuf::new(),
                created: true,
            };
            if unsafe { EqualSid(p.sid.0, derived.0) } == 0 {
                return Err(Error::Identity);
            }
            p.folder = container_folder(&p.sid_text).ok_or(Error::Native)?;
            Ok(p)
        }
        fn cleanup(&mut self) -> bool {
            if !self.created {
                return true;
            }
            let ok = unsafe { DeleteAppContainerProfile(wide(&self.name).as_ptr()) } == 0
                && mapping_absent(&self.sid_text)
                && container_folder(&self.sid_text).is_none_or(|p| !p.exists())
                && !self.folder.exists();
            if ok {
                self.created = false
            }
            ok
        }
    }
    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = self.cleanup();
        }
    }
    /// Exact protected DACL on *newly created owned scratch* only: current
    /// Windows user full control, fresh package SID exactly requested rights.
    /// No inherited broad principals survive on runtime or output. Owner and
    /// package ACE inherit only into directory output created by this worker.
    fn grant_access(path: &Path, sid: PSID, rights: u32) -> Result<(), Error> {
        let current = token(unsafe { GetCurrentProcess() })?;
        let user_blob = token_blob(&current, TokenUser)?;
        if user_blob.len() * size_of::<usize>() < size_of::<TOKEN_USER>() {
            return Err(Error::Identity);
        }
        let user = unsafe { (&*(user_blob.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        if user.is_null() || sid.is_null() || unsafe { EqualSid(user, sid) } != 0 {
            return Err(Error::Identity);
        }
        let inherit = if rights & FILE_GENERIC_WRITE == FILE_GENERIC_WRITE {
            3
        } else {
            0
        };
        let mut entries: [EXPLICIT_ACCESS_W; 2] = unsafe { std::mem::zeroed() };
        for (ace, who, access) in [
            (
                &mut entries[0] as *mut EXPLICIT_ACCESS_W,
                user,
                FILE_ALL_ACCESS,
            ),
            (&mut entries[1] as *mut EXPLICIT_ACCESS_W, sid, rights),
        ] {
            unsafe {
                (*ace).grfAccessPermissions = access;
                (*ace).grfAccessMode = GRANT_ACCESS;
                (*ace).grfInheritance = inherit;
                (*ace).Trustee.TrusteeForm = TRUSTEE_IS_SID;
                (*ace).Trustee.TrusteeType = TRUSTEE_IS_UNKNOWN;
                (*ace).Trustee.ptstrName = who.cast();
            }
        }
        let mut acl = null_mut();
        let rc = unsafe { SetEntriesInAclW(2, entries.as_ptr(), null(), &mut acl) };
        let _acl = Local(acl.cast());
        if rc != 0 || acl.is_null() {
            return Err(Error::Native);
        }
        if unsafe {
            SetNamedSecurityInfoW(
                pathwide(path).as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                acl,
                null(),
            )
        } != 0
        {
            return Err(Error::Native);
        }
        Ok(())
    }
    struct Attributes {
        data: Vec<usize>,
        initialized: bool,
    }
    impl Attributes {
        fn new() -> Result<Self, Error> {
            let mut n = 0;
            unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut n) };
            if n == 0 || n > 65536 {
                return Err(Error::Native);
            }
            let mut a = Self {
                data: vec![0; n.div_ceil(size_of::<usize>())],
                initialized: false,
            };
            if unsafe { InitializeProcThreadAttributeList(a.ptr(), 2, 0, &mut n) } == 0 {
                return Err(Error::Native);
            }
            a.initialized = true;
            Ok(a)
        }
        fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.data.as_mut_ptr().cast()
        }
        fn set<T>(&mut self, key: u32, value: &T) -> Result<(), Error> {
            if unsafe {
                UpdateProcThreadAttribute(
                    self.ptr(),
                    0,
                    key as usize,
                    (value as *const T).cast(),
                    size_of::<T>(),
                    null_mut(),
                    null(),
                )
            } == 0
            {
                Err(Error::Native)
            } else {
                Ok(())
            }
        }
    }
    impl Drop for Attributes {
        fn drop(&mut self) {
            if self.initialized {
                unsafe { DeleteProcThreadAttributeList(self.ptr()) }
            }
        }
    }
    fn pipe_pair() -> Result<(Handle, Handle), Error> {
        let mut rd = null_mut();
        let mut wr = null_mut();
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };
        if unsafe { CreatePipe(&mut rd, &mut wr, &sa, 8192) } == 0 {
            return Err(Error::Native);
        }
        Ok((Handle::new(rd)?, Handle::new(wr)?))
    }
    fn inherit(h: &Handle, yes: bool) -> Result<(), Error> {
        if unsafe {
            SetHandleInformation(
                h.get(),
                HANDLE_FLAG_INHERIT,
                if yes { HANDLE_FLAG_INHERIT } else { 0 },
            )
        } == 0
        {
            return Err(Error::Native);
        }
        let mut flags = 0;
        if unsafe { GetHandleInformation(h.get(), &mut flags) } == 0
            || ((flags & HANDLE_FLAG_INHERIT) != 0) != yes
            || unsafe { GetFileType(h.get()) } != FILE_TYPE_PIPE
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
    fn job() -> Result<Handle, Error> {
        let j = Handle::new(unsafe { CreateJobObjectW(null(), null()) })?;
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        let flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        info.BasicLimitInformation.LimitFlags = flags;
        info.BasicLimitInformation.ActiveProcessLimit = 1;
        info.ProcessMemoryLimit = 512 * 1024 * 1024;
        let n = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        if unsafe {
            SetInformationJobObject(
                j.get(),
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                n,
            )
        } == 0
        {
            return Err(Error::Native);
        }
        let mut check: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe {
            QueryInformationJobObject(
                j.get(),
                JobObjectExtendedLimitInformation,
                (&mut check as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                n,
                null_mut(),
            )
        } == 0
            || check.BasicLimitInformation.LimitFlags & flags != flags
            || check.BasicLimitInformation.ActiveProcessLimit != 1
            || check.ProcessMemoryLimit != info.ProcessMemoryLimit
        {
            return Err(Error::Identity);
        }
        Ok(j)
    }
    struct ChildGuard {
        process: Handle,
        thread: Handle,
        pid: u32,
    }
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if unsafe { WaitForSingleObject(self.process.get(), 0) } != WAIT_OBJECT_0 {
                unsafe {
                    TerminateProcess(self.process.get(), 1);
                    WaitForSingleObject(self.process.get(), 5000);
                }
            }
        }
    }
    fn command_arg(s: &str) -> Result<String, Error> {
        if s.is_empty() || s.contains(['"', '\0']) || s.ends_with('\\') {
            return Err(Error::Package);
        }
        Ok(format!("\"{s}\""))
    }
    fn environment(profile: &Path) -> Result<Vec<u16>, Error> {
        let mut b = vec![0u16; 32768];
        let n = unsafe { GetWindowsDirectoryW(b.as_mut_ptr(), b.len() as u32) } as usize;
        if n == 0 || n >= b.len() {
            return Err(Error::Native);
        }
        let win = String::from_utf16(&b[..n]).map_err(|_| Error::Native)?;
        let p = profile.to_str().ok_or(Error::Native)?;
        let mut values = vec![
            format!("SYSTEMROOT={win}"),
            format!("WINDIR={win}"),
            format!("PATH={win}\\System32"),
            format!("LOCALAPPDATA={p}"),
            format!("APPDATA={p}"),
            format!("USERPROFILE={p}"),
            format!("TEMP={p}"),
            format!("TMP={p}"),
            "PYTHON_JIT=0".into(),
        ];
        values.sort_by_key(|s| s.to_ascii_uppercase());
        let mut out = Vec::new();
        for v in values {
            out.extend(wide(&v));
        }
        out.push(0);
        Ok(out)
    }

    struct VerifiedStage {
        file: File,
        id: (u32, u32, u32),
        size: u32,
        sha: [u8; 32],
    }
    fn stage_digest(f: &mut File, size: u32, sha: [u8; 32]) -> Result<(), Error> {
        if f.metadata().map_err(|_| Error::Identity)?.len() != u64::from(size) {
            return Err(Error::Identity);
        }
        f.seek(SeekFrom::Start(0)).map_err(|_| Error::Identity)?;
        let mut h = Sha256::new();
        let mut b = [0u8; 65536];
        let mut seen = 0u64;
        loop {
            let n = f.read(&mut b).map_err(|_| Error::Identity)?;
            if n == 0 {
                break;
            }
            seen += n as u64;
            if seen > u64::from(size) {
                return Err(Error::Identity);
            }
            h.update(&b[..n]);
        }
        let actual: [u8; 32] = h.finalize().into();
        if seen != u64::from(size) || actual != sha {
            return Err(Error::Identity);
        }
        f.seek(SeekFrom::Start(0)).map_err(|_| Error::Identity)?;
        Ok(())
    }
    fn output_exact(path: &Path) -> bool {
        fs::read_dir(path).is_ok_and(|mut rows| {
            rows.next()
                .is_some_and(|e| e.is_ok_and(|e| e.file_name() == "one-original.stage"))
                && rows.next().is_none()
        })
    }
    /// Shared exact-package private transport. Owned Job watchdog hard stops even
    /// when synchronous parent WriteFile blocks. Real launch requires compile pin.
    struct NativePipe {
        read: Handle,
        write: Handle,
        child: ChildGuard,
        job: Arc<Handle>,
        deadline: Instant,
        caller_cancel:Option<Arc<AtomicBool>>,
        done: Option<mpsc::Sender<()>>,
        watchdog: Option<thread::JoinHandle<()>>,
        profile: Profile,
        tree: Option<Tree>,
        scratch: PathBuf,
        scratch_hold: Option<File>,
        cleanup_ok: Arc<AtomicBool>,
        kind: Kind,
        pin: Pin,
        _base_hold: File,
        _base_ancestors: Vec<File>,
        output: Option<(PathBuf, File)>,
        retained: Option<VerifiedStage>,
        #[cfg(feature="experimental-cloud-v4-factory")]
        v4_clean_close:bool,
    }
    impl NativePipe {
        fn launch_kind(
            source: &Path,
            base: &Path,
            kind: Kind,
            seconds: u64,
        ) -> Result<(Self, u32, Arc<AtomicBool>, Arc<AtomicBool>), Error> {
            Self::launch_kind_with_cancel(source,base,kind,seconds,None)
        }
        fn launch_kind_with_cancel(source:&Path,base:&Path,kind:Kind,seconds:u64,
            caller_cancel:Option<Arc<AtomicBool>>)->Result<(Self,u32,Arc<AtomicBool>,Arc<AtomicBool>),Error>{
            if caller_cancel.as_ref().is_some_and(|c|c.load(Ordering::Acquire)){return Err(Error::Stale)}
            let pin = kind.pin()?; // provider disabled BEFORE any file/process action unless compile pin exists
            let limit=if kind.live(){300}else{15};
            #[cfg(feature="experimental-cloud-v4-factory")]
            let limit=if kind==Kind::ProviderV4{1800}else{limit};
            #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
            let limit=if kind==Kind::SyntheticV4{120}else{limit};
            #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
            let limit=if kind==Kind::SyntheticV4Remember{120}else{limit};
            if seconds == 0 || seconds > limit {
                return Err(Error::Deadline);
            }
            let mut pinned = Tree::open(source).map_err(|_| Error::PackagePin)?;
            if !pinned.matches(pin.proof, pin.tree, pin.dirs) {
                return Err(Error::PackagePin);
            }
            let base_ancestors = held_ancestors(base).map_err(|_| Error::ScratchBase)?;
            let base_hold = directory(base).map_err(|_| Error::ScratchBase)?;
            let prefix = if kind.live() {
                "provider-ipc-live-"
            } else {
                "provider-ipc-fixture-"
            };
            let scratch = base.join(format!("{prefix}{}", hex(&random()?[..16])));
            fs::create_dir(&scratch).map_err(|_| Error::ScratchCopy)?;
            let scratch_hold = directory(&scratch).map_err(|_| Error::ScratchCopy)?;
            let runtime = scratch.join("runtime");
            fs::create_dir(&runtime).map_err(|_| Error::ScratchCopy)?;
            for (name, _) in &pinned._dirs {
                fs::create_dir(runtime.join(name)).map_err(|_| Error::ScratchCopy)?
            }
            for (name, f) in &mut pinned.files {
                let mut out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(runtime.join(name))
                    .map_err(|_| Error::ScratchCopy)?;
                std::io::copy(f, &mut out).map_err(|_| Error::ScratchCopy)?;
                // Transient execution image, never a durable original or resumable
                // cache. Close each writer; the complete tree is independently
                // opened, held, rehashed and matched before any process starts.
                // A crash leaves an unused unique scratch directory, never a
                // launchable cache. No per-file physical disk flush is necessary.
                drop(out);
            }
            let tree = Tree::open(&runtime).map_err(|_| Error::ScratchCopy)?;
            if !tree.matches(pin.proof, pin.tree, pin.dirs) {
                return Err(Error::ScratchCopy);
            }
            drop(pinned);
            let use_internet = kind.live();
            #[cfg(test)]
            let use_internet =
                use_internet || kind == Kind::CapabilityFixture || kind == Kind::PackagePreflight;
            #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
            let use_internet=use_internet&&kind!=Kind::V4PromptFixture&&kind!=Kind::SyntheticV4;
            #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
            let use_internet=use_internet&&kind!=Kind::V4SessionPromptFixture&&kind!=Kind::SyntheticV4Remember;
            let capability = if use_internet {
                Some(Capability::internet().map_err(|_| Error::Capability)?)
            } else {
                None
            };
            let profile =
                Profile::create(capability.as_ref()).map_err(|_| Error::AppContainerProfile)?;
            grant_access(
                &runtime,
                profile.sid.0,
                FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            )
            .map_err(|_| Error::ScratchAcl)?;
            for (name, _) in &tree._dirs {
                grant_access(
                    &runtime.join(name),
                    profile.sid.0,
                    FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                )?
            }
            for (name, _) in &tree.files {
                grant_access(
                    &runtime.join(name),
                    profile.sid.0,
                    FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                )?
            }
            let output = if kind.output() {
                let p = scratch.join("output");
                fs::create_dir(&p)
                    .map_err(|_| Error::ScratchCopy)
                    .map_err(|_| Error::ScratchAcl)?;
                let h = directory(&p).map_err(|_| Error::ScratchAcl)?;
                grant_access(
                    &p,
                    profile.sid.0,
                    FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE,
                )
                .map_err(|_| Error::ScratchAcl)?;
                Some((p, h))
            } else {
                None
            };
            let (child_read, parent_write) = pipe_pair().map_err(|_| Error::PrivatePipe)?;
            let (parent_read, child_write) = pipe_pair().map_err(|_| Error::PrivatePipe)?;
            inherit(&parent_read, false).map_err(|_| Error::PrivatePipe)?;
            inherit(&parent_write, false).map_err(|_| Error::PrivatePipe)?;
            inherit(&child_read, true).map_err(|_| Error::PrivatePipe)?;
            inherit(&child_write, true).map_err(|_| Error::PrivatePipe)?;
            let mut attrs = Attributes::new().map_err(|_| Error::PrivatePipe)?;
            let mut cap_entry = capability.as_ref().map(|c| SID_AND_ATTRIBUTES {
                Sid: c.sid(),
                Attributes: 4,
            });
            let cap = SECURITY_CAPABILITIES {
                AppContainerSid: profile.sid.0,
                Capabilities: cap_entry.as_mut().map_or(null_mut(), |c| c as *mut _),
                CapabilityCount: u32::from(cap_entry.is_some()),
                Reserved: 0,
            };
            attrs
                .set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &cap)
                .map_err(|_| Error::PrivatePipe)?;
            let handles = [child_read.get(), child_write.get()];
            attrs
                .set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)
                .map_err(|_| Error::PrivatePipe)?;
            let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            si.lpAttributeList = attrs.ptr();
            let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
            let exe = runtime.join("python.exe");
            let (entry, mode) = match kind {
                Kind::Provider => ("provider_ipc_child.py", "--reviewed-native-child"),
                #[cfg(feature="experimental-cloud-v4-factory")]
                Kind::ProviderV4 => ("multi_original_wire_v4.py", "--reviewed-native-v4-child"),
                #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
                Kind::V4PromptFixture => ("multi_original_wire_v4.py", "--reviewed-native-v4-child"),
                #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
                Kind::V4SessionPromptFixture => ("multi_original_wire_v4.py", "--reviewed-native-v4-child"),
                #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
                Kind::SyntheticV4 => ("multi_original_fixture_v4.py", "--reviewed-synthetic-v4-child"),
                #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
                Kind::SyntheticV4Remember => ("multi_original_fixture_v4.py", "--reviewed-synthetic-remember-child"),
                Kind::Fixture => ("worker_ipc_stage_fixture.py", "--synthetic-stage-child"),
                Kind::LegacyFixture => ("worker_ipc_child.py", "--synthetic-child"),
                #[cfg(test)]
                Kind::CapabilityFixture => {
                    ("worker_ipc_stage_fixture.py", "--synthetic-stage-child")
                }
                #[cfg(test)]
                Kind::PackagePreflight => ("provider_ipc_child.py", "--import-only-fixture"),
            };
            let script = runtime.join(entry);
            let mut cmd = format!(
                "{} -I -B {} {mode} {} {}",
                command_arg(exe.to_str().ok_or(Error::Package)?)?,
                command_arg(script.to_str().ok_or(Error::Package)?)?,
                child_read.0,
                child_write.0
            );
            if let Some((path, _)) = &output {
                cmd.push(' ');
                cmd.push_str(&command_arg(path.to_str().ok_or(Error::Package)?)?);
            }
            #[cfg(test)]
            if kind == Kind::PackagePreflight {
                // Import-only preflight. Never invoke provider main/login, send a secret,
                // initialize provider worker or make network requests. Exact pinned module
                // import was independently reviewed with denied ambient actions.
                let code = "import os,sys,time,pathlib;sys.path.insert(0,os.getcwd());import provider_ipc_child as p;assert p.token_is_container();runtime=pathlib.Path(p.__file__).resolve().parent;assert runtime.name=='runtime';assert pathlib.Path(sys.argv[3]).parent==runtime.parent;endpoint=p.Endpoint(int(sys.argv[1]),int(sys.argv[2]),time.monotonic()+10);endpoint.write(b'PRECHECK');endpoint.close()";
                let output_path = &output.as_ref().expect("fixture output").0;
                cmd = format!(
                    "{} -I -B -c {} {} {} {}",
                    command_arg(exe.to_str().ok_or(Error::Package)?)?,
                    command_arg(code)?,
                    child_read.0,
                    child_write.0,
                    command_arg(output_path.to_str().ok_or(Error::Package)?)?
                );
            }
            let mut cmd = wide(&cmd);
            let env = environment(&profile.folder)?;
            let job = Arc::new(job().map_err(|_| Error::ChildJob)?);
            let flags = EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | CREATE_SUSPENDED
                | CREATE_NO_WINDOW;
            if unsafe {
                CreateProcessW(
                    pathwide(&exe).as_ptr(),
                    cmd.as_mut_ptr(),
                    null(),
                    null(),
                    1,
                    flags,
                    env.as_ptr().cast(),
                    pathwide(&runtime).as_ptr(),
                    &si.StartupInfo,
                    &mut pi,
                )
            } == 0
            {
                return Err(Error::ChildCreate);
            }
            let child = ChildGuard {
                process: Handle::new(pi.hProcess).map_err(|_| Error::ChildCreate)?,
                thread: Handle::new(pi.hThread).map_err(|_| Error::ChildCreate)?,
                pid: pi.dwProcessId,
            };
            drop(child_read);
            drop(child_write);
            verify_child(
                child.process.get(),
                child.pid,
                &exe,
                profile.sid.0,
                capability.as_ref(),
            )
            .map_err(|_| Error::ChildIdentity)?;
            if unsafe { AssignProcessToJobObject(job.get(), child.process.get()) } == 0 {
                return Err(Error::ChildJob);
            }
            let mut member = 0;
            if unsafe { IsProcessInJob(child.process.get(), job.get(), &mut member) } == 0
                || member == 0
            {
                return Err(Error::ChildJob);
            }
            let (tx, rx) = mpsc::channel();
            let j = job.clone();
            let killed = Arc::new(AtomicBool::new(false));
            let k = killed.clone();
            let deadline = Instant::now() + Duration::from_secs(seconds);
            let watchdog_cancel=caller_cancel.clone();
            let watchdog = thread::spawn(move || {
                loop{
                    let remaining=deadline.saturating_duration_since(Instant::now());
                    let abort=remaining.is_zero()||watchdog_cancel.as_ref().is_some_and(|c|c.load(Ordering::Acquire));
                    if abort{
                        if unsafe{TerminateJobObject(j.get(),1)}!=0{k.store(true,Ordering::Release)}
                        break
                    }
                    let wait=if watchdog_cancel.is_some(){remaining.min(Duration::from_millis(100))}else{remaining};
                    match rx.recv_timeout(wait){
                        Ok(())|Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                        Err(mpsc::RecvTimeoutError::Timeout)=>continue,
                    }
                }
            });
            let ok = Arc::new(AtomicBool::new(false));
            let pid = child.pid;
            let mut p = Self {
                read: parent_read,
                write: parent_write,
                child,
                job,
                deadline,
                caller_cancel,
                done: Some(tx),
                watchdog: Some(watchdog),
                profile,
                tree: Some(tree),
                scratch,
                scratch_hold: Some(scratch_hold),
                cleanup_ok: ok.clone(),
                kind,
                pin,
                _base_hold: base_hold,
                _base_ancestors: base_ancestors,
                output,
                retained: None,
                #[cfg(feature="experimental-cloud-v4-factory")]
                v4_clean_close:false,
            };
            if unsafe { ResumeThread(p.child.thread.get()) } != 1 {
                p.terminate();
                return Err(Error::ChildResume);
            }
            Ok((p, pid, ok, killed))
        }
        fn verify_stage(&mut self, size: u32, sha: [u8; 32]) -> Result<(), Error> {
            if self.retained.is_some()
                || unsafe { WaitForSingleObject(self.child.process.get(), 0) } != WAIT_OBJECT_0
            {
                return Err(Error::Identity);
            }
            let (path, held) = self.output.as_ref().ok_or(Error::Identity)?;
            if !output_exact(path) || physical_id(held) != physical_id(&directory(path)?) {
                return Err(Error::Identity);
            }
            let mut f = file(&path.join("one-original.stage"), false)?;
            stage_digest(&mut f, size, sha)?;
            let id = physical_id(&f)?;
            if !output_exact(path) {
                return Err(Error::Identity);
            }
            self.retained = Some(VerifiedStage {
                file: f,
                id,
                size,
                sha,
            });
            Ok(())
        }
        fn stop(&mut self) {
            unsafe {
                TerminateJobObject(self.job.get(), 1);
                WaitForSingleObject(self.child.process.get(), 5000);
            }
        }
    }
    impl PrivatePipe for NativePipe {
        fn read_exact(&mut self, mut buf: &mut [u8]) -> Result<(), WireError> {
            if buf.len() > 4112 {
                return Err(WireError::Transport);
            }
            while !buf.is_empty() {
                if self.caller_cancel.as_ref().is_some_and(|c|c.load(Ordering::Acquire)){return Err(WireError::Cancelled)}
                if Instant::now() >= self.deadline {
                    return Err(WireError::Transport);
                }
                let mut available = 0;
                if unsafe {
                    PeekNamedPipe(
                        self.read.get(),
                        null_mut(),
                        0,
                        null_mut(),
                        &mut available,
                        null_mut(),
                    )
                } == 0
                {
                    return Err(WireError::Transport);
                }
                if available == 0 {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let want = buf.len().min(available as usize) as u32;
                let mut n = 0;
                if unsafe { ReadFile(self.read.get(), buf.as_mut_ptr(), want, &mut n, null_mut()) }
                    == 0
                    || n == 0
                    || n > want
                {
                    return Err(WireError::Transport);
                }
                buf = &mut buf[n as usize..];
            }
            Ok(())
        }
        fn write_all(&mut self, buf: &[u8]) -> Result<(), WireError> {
            if self.caller_cancel.as_ref().is_some_and(|c|c.load(Ordering::Acquire)){return Err(WireError::Cancelled)}
            if buf.is_empty() || buf.len() > 4112 || Instant::now() >= self.deadline {
                return Err(WireError::Transport);
            }
            let mut n = 0;
            if unsafe {
                WriteFile(
                    self.write.get(),
                    buf.as_ptr(),
                    buf.len() as u32,
                    &mut n,
                    null_mut(),
                )
            } == 0
                || n as usize != buf.len()
            {
                return Err(WireError::Transport);
            }
            Ok(())
        }
        fn wait_exit(&mut self) -> Result<u32, WireError> {
            let ms = self
                .deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(15000) as u32;
            if unsafe { WaitForSingleObject(self.child.process.get(), ms) } != WAIT_OBJECT_0 {
                return Err(WireError::Transport);
            }
            let mut code = 0;
            if unsafe { GetExitCodeProcess(self.child.process.get(), &mut code) } == 0 {
                return Err(WireError::Transport);
            }
            Ok(code)
        }
        fn terminate(&mut self) {
            if unsafe { WaitForSingleObject(self.child.process.get(), 0) } != WAIT_OBJECT_0 {
                self.stop()
            }
        }
    }
    fn physical_id(file: &File) -> Result<(u32, u32, u32), Error> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } == 0 {
            return Err(Error::Cleanup);
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
    fn dispose(file: &File) -> bool {
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle() as HANDLE,
                FileDispositionInfo,
                (&info as *const FILE_DISPOSITION_INFO).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            ) != 0
        }
    }
    fn delete_directory(path: &Path, held: File) -> bool {
        let Ok(id) = physical_id(&held) else {
            return false;
        };
        drop(held);
        let Ok(f) = OpenOptions::new()
            .access_mode(0x80 | 0x00010000)
            .share_mode(3)
            .custom_flags(0x02200000)
            .open(path)
        else {
            return false;
        };
        if !f
            .metadata()
            .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
            || physical_id(&f) != Ok(id)
        {
            return false;
        }
        let ok = dispose(&f);
        drop(f);
        ok && !path.exists()
    }
    fn cleanup_runtime(mut tree: Tree, pin: Pin) -> bool {
        let expected: Result<Vec<_>, Error> = tree
            .files
            .iter()
            .map(|(n, f)| Ok((n.clone(), physical_id(f)?)))
            .collect();
        let Ok(expected) = expected else { return false };
        tree.files.clear();
        let Ok(delete_tree) = Tree::open_mode(&tree.root, true) else {
            return false;
        };
        if !delete_tree.matches(pin.proof, pin.tree, pin.dirs)
            || physical_id(&tree._root) != physical_id(&delete_tree._root)
            || delete_tree
                .files
                .iter()
                .zip(&expected)
                .any(|((n, f), (want, id))| n != want || physical_id(f) != Ok(*id))
        {
            return false;
        }
        if !delete_tree.files.iter().all(|(_, f)| dispose(f)) {
            return false;
        }
        drop(delete_tree);
        // Remove only exactly held known directory IDs, deepest first, empty.
        let mut dirs = tree._dirs;
        dirs.sort_by_key(|(n, _)| std::cmp::Reverse(n.matches('/').count()));
        for (name, held) in dirs {
            let path = tree.root.join(name);
            if fs::read_dir(&path).map_or(true, |mut it| it.next().is_some())
                || !delete_directory(&path, held)
            {
                return false;
            }
        }
        if fs::read_dir(&tree.root).map_or(true, |mut it| it.next().is_some()) {
            return false;
        }
        delete_directory(&tree.root, tree._root)
    }
    fn cleanup_output(path: &Path, held: File, retained: Option<VerifiedStage>) -> bool {
        if let Some(stage) = retained {
            let id = stage.id;
            let size = stage.size;
            let sha = stage.sha;
            drop(stage.file);
            if !output_exact(path) {
                return false;
            }
            let Ok(mut f) = file(&path.join("one-original.stage"), true) else {
                return false;
            };
            if physical_id(&f) != Ok(id) || stage_digest(&mut f, size, sha).is_err() || !dispose(&f)
            {
                return false;
            }
            drop(f);
        }
        if fs::read_dir(path).map_or(true, |mut it| it.next().is_some()) {
            return false;
        }
        delete_directory(path, held)
    }
    impl Drop for NativePipe {
        fn drop(&mut self) {
            self.terminate();
            if let Some(tx) = self.done.take() {
                let _ = tx.send(());
            }
            if let Some(w) = self.watchdog.take() {
                let _ = w.join();
            }
            let exited =
                unsafe { WaitForSingleObject(self.child.process.get(), 0) } == WAIT_OBJECT_0;
            // Do not touch runtime/output while ownership/exit is uncertain.
            if !exited {
                return;
            }
            let profile = self.profile.cleanup();
            if !profile {
                return;
            }
            let Some(tree) = self.tree.take() else { return };
            let Some(scratch_hold) = self.scratch_hold.take() else {
                return;
            };
            // Real approved original remains in held parent scratch until a
            // separate explicit native publish/retire decision; never delete it
            // implicitly. Test fixture output is cleaned only by exact proof.
            let output_ok = match self.output.take() {
                None => true,
                Some((path, held)) if !self.kind.live() => {
                    cleanup_output(&path, held, self.retained.take())
                }
                #[cfg(feature="experimental-cloud-v4-factory")]
                Some((path,held)) if self.kind==Kind::ProviderV4&&self.v4_clean_close=>{
                    // Only exact empty output after successful V4 close.
                    // Failed/unverified real stage is never implicitly erased.
                    cleanup_output(&path,held,None)
                }
                #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
                Some((path,held)) if self.kind==Kind::V4PromptFixture=>{
                    cleanup_output(&path,held,None)
                }
                #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
                Some((path,held)) if self.kind==Kind::V4SessionPromptFixture=>{
                    cleanup_output(&path,held,None)
                }
                Some((_path, _held)) => false,
            };
            if exited
                && profile
                && cleanup_runtime(tree, self.pin)
                && output_ok
                && fs::read_dir(&self.scratch).is_ok_and(|mut r| r.next().is_none())
                && delete_directory(&self.scratch, scratch_hold)
            {
                self.cleanup_ok.store(true, Ordering::Release)
            }
        }
    }
    fn wire_error(e: WireError) -> Error {
        match e {
            WireError::Cancelled | WireError::Stale => Error::Stale,
            WireError::Refused => Error::WorkerRefused,
            WireError::AuthenticationPhase(phase) => Error::AuthenticationPhase(phase),
            WireError::Transport => Error::WorkerTransport,
            WireError::Protocol | WireError::Grant => Error::WorkerProtocol,
        }
    }
    /// Native-only exact reviewed worker operation, no renderer credential or
    /// archive publication interface. The held child and verified stage remain
    /// owned by this object; one explicit operation only.
    pub struct ProviderOperation {
        session: Session<NativePipe>,
        size: u32,
        sha: [u8; 32],
    }
    impl ProviderOperation {
        fn launch(
            source: &Path,
            base: &Path,
            grant: Grant,
            kind: Kind,
            seconds: u64,
        ) -> Result<(Self, Arc<AtomicBool>), Error> {
            let (size, sha) = grant.expected_original();
            let (pipe, pid, cleanup, _) = NativePipe::launch_kind(source, base, kind, seconds)?;
            let session = Session::new(pipe, grant, pid).map_err(wire_error)?;
            Ok((Self { session, size, sha }, cleanup))
        }
        pub fn authenticate(
            &mut self,
            still_authorized: impl FnMut() -> bool,
            collect: impl FnMut(
                crate::cloud_owner_dialog::Mode,
                crate::cloud_owner_dialog::OperationScope,
            ) -> Result<crate::cloud_owner_dialog::OwnerInput, WireError>,
        ) -> Result<(), Error> {
            self.session
                .authenticate(still_authorized, collect)
                .map_err(wire_error)
        }
        pub fn prove_once(
            &mut self,
            mut still_authorized: impl FnMut() -> bool,
        ) -> Result<VerifiedOneOriginal, Error> {
            let report = self
                .session
                .prove_once(&mut still_authorized)
                .map_err(wire_error)?;
            if !still_authorized() {
                return Err(Error::Stale);
            }
            self.session.pipe_mut().verify_stage(self.size, self.sha)?;
            if !still_authorized() {
                return Err(Error::Stale);
            }
            Ok(VerifiedOneOriginal {
                count: report.count,
                bytes: report.reported_bytes,
            })
        }
    }
    pub fn launch_reviewed_provider(
        source: &Path,
        base: &Path,
        grant: Grant,
    ) -> Result<ProviderOperation, Error> {
        ProviderOperation::launch(source, base, grant, Kind::Provider, 300).map(|(op, _)| op)
    }
    /// One connect-only authentication/count operation, no media permission.
    pub struct ConnectOperation {
        session: Session<NativePipe>,
    }
    impl ConnectOperation {
        pub fn authenticate(
            &mut self,
            still_authorized: impl FnMut() -> bool,
            collect: impl FnMut(
                crate::cloud_owner_dialog::Mode,
                crate::cloud_owner_dialog::OperationScope,
            ) -> Result<crate::cloud_owner_dialog::OwnerInput, WireError>,
        ) -> Result<(), Error> {
            self.session
                .authenticate(still_authorized, collect)
                .map_err(wire_error)
        }
        pub fn stage_once(
            &mut self,
            mut still_authorized: impl FnMut() -> bool,
        ) -> Result<ConnectedStage, Error> {
            let (count, stage) = self
                .session
                .stage_once(&mut still_authorized)
                .map_err(wire_error)?;
            if !still_authorized() {
                return Err(Error::Stale);
            }
            let bytes = if let Some((size, sha)) = stage {
                self.session.pipe_mut().verify_stage(size, sha)?;
                Some(u64::from(size))
            } else {
                // A no-stage claim cannot conceal unexpected output.
                let pipe = self.session.pipe_mut();
                let (path, held) = pipe.output.as_ref().ok_or(Error::Identity)?;
                if physical_id(held) != physical_id(&directory(path)?)
                    || fs::read_dir(path).map_or(true, |mut it| it.next().is_some())
                {
                    return Err(Error::Identity);
                }
                None
            };
            if !still_authorized() {
                return Err(Error::Stale);
            }
            Ok(ConnectedStage { count, bytes })
        }
        pub fn count_once(&mut self, still_authorized: impl FnMut() -> bool) -> Result<u64, Error> {
            self.session
                .count_once(still_authorized)
                .map_err(wire_error)
        }
    }
    /// Exact held bytes matched worker receipt; NOT remote identity or archived item.
    pub struct ConnectedStage {
        count: u64,
        bytes: Option<u64>,
    }
    impl ConnectedStage {
        pub fn count(&self) -> u64 {
            self.count
        }
        pub fn bytes(&self) -> Option<u64> {
            self.bytes
        }
    }
    pub fn launch_reviewed_connect_provider(
        source: &Path,
        base: &Path,
        grant: ConnectGrant,
    ) -> Result<ConnectOperation, Error> {
        let (pipe, pid, _, _) = NativePipe::launch_kind(source, base, Kind::Provider, 300)?;
        let session = Session::connect(pipe, grant, pid).map_err(wire_error)?;
        Ok(ConnectOperation { session })
    }
    // V4 uses the exact same private Job/pipe and isolation, but cannot
    // launch until an independently reviewed V4 runtime pin is present.
    #[cfg(feature="experimental-cloud-v4-factory")]
    use crate::cloud_owner_wire::v4 as v4wire;

    #[cfg(feature="experimental-cloud-v4-factory")]
    struct HeldV4Stage{file:File,id:(u32,u32,u32),size:u64,sha:[u8;32]}
    #[cfg(feature="experimental-cloud-v4-factory")]
    fn single_stage_id(f:&File)->Result<(u32,u32,u32),Error>{
        let mut info:BY_HANDLE_FILE_INFORMATION=unsafe{std::mem::zeroed()};
        if unsafe{GetFileInformationByHandle(f.as_raw_handle() as HANDLE,&mut info)}==0||
            info.nNumberOfLinks!=1||info.dwFileAttributes&0x410!=0{return Err(Error::Identity)}
        Ok((info.dwVolumeSerialNumber,info.nFileIndexHigh,info.nFileIndexLow))
    }
    #[cfg(feature="experimental-cloud-v4-factory")]
    fn digest_v4(f:&mut File,size:u64,sha:[u8;32],deadline:Instant,authorized:&mut impl FnMut()->bool)->Result<(),Error>{
        if size==0||size>v4wire::MAX_STAGE||sha==[0;32]||f.metadata().map_err(|_|Error::Identity)?.len()!=size{return Err(Error::Identity)}
        f.seek(SeekFrom::Start(0)).map_err(|_|Error::Identity)?;
        let mut h=Sha256::new();let mut bytes=[0u8;64*1024];let mut seen=0u64;
        loop{
            if Instant::now()>=deadline{return Err(Error::Deadline)}
            if !authorized(){return Err(Error::Stale)}
            let n=f.read(&mut bytes).map_err(|_|Error::Identity)?;
            if n==0{break}
            seen=seen.checked_add(n as u64).ok_or(Error::Identity)?;
            if seen>size{return Err(Error::Identity)}
            h.update(&bytes[..n]);
        }
        let actual:[u8;32]=h.finalize().into();
        if seen!=size||actual!=sha||f.metadata().map_err(|_|Error::Identity)?.len()!=size{return Err(Error::Identity)}
        f.seek(SeekFrom::Start(0)).map_err(|_|Error::Identity)?;Ok(())
    }
    #[cfg(feature="experimental-cloud-v4-factory")]
    fn hold_v4_stage(path:&Path,held:&File,size:u64,sha:[u8;32],deadline:Instant,authorized:&mut impl FnMut()->bool)->Result<HeldV4Stage,Error>{
        if !authorized(){return Err(Error::Stale)}
        if !output_exact(path)||physical_id(held)?!=physical_id(&directory(path)?)?{return Err(Error::Identity)}
        // One fixed child stage name; READ+DELETE, share-read only denies
        // modification/replacement and permits exact handle retirement later.
        let mut f=file(&path.join("one-original.stage"),true)?;
        let id=single_stage_id(&f)?;
        if id.0!=physical_id(held)?.0{return Err(Error::Identity)}
        digest_v4(&mut f,size,sha,deadline,authorized)?;
        if single_stage_id(&f)?!=id||!output_exact(path)||physical_id(held)?!=physical_id(&directory(path)?)?{return Err(Error::Identity)}
        Ok(HeldV4Stage{file:f,id,size,sha})
    }
    /// Independent bounded container check on the retained, rehashed file.
    /// This is format evidence, not a claim that every codec is decodable.
    #[cfg(feature="experimental-cloud-v4-factory")]
    fn verify_mp4(f:&mut File,size:u64,deadline:Instant,authorized:&mut impl FnMut()->bool)->Result<(),Error>{
        use std::io::{Read,Seek,SeekFrom};
        let brand=|b:&[u8]|matches!(b,b"isom"|b"iso2"|b"iso3"|b"iso4"|b"iso5"|b"iso6"|b"iso7"|b"iso8"|b"mp41"|b"mp42"|b"avc1"|b"hev1"|b"hvc1");
        let(mut at,mut count,mut moov,mut mdat)=(0u64,0u32,false,false);
        while at<size{
            if !authorized(){return Err(Error::Stale)}if Instant::now()>=deadline{return Err(Error::Deadline)}
            count+=1;if count>4096||size-at<8{return Err(Error::Identity)}
            f.seek(SeekFrom::Start(at)).map_err(|_|Error::Identity)?;
            let mut h=[0u8;8];f.read_exact(&mut h).map_err(|_|Error::Identity)?;
            let mut len=u64::from(u32::from_be_bytes(h[..4].try_into().unwrap()));let mut head=8u64;
            if len==1{let mut x=[0;8];f.read_exact(&mut x).map_err(|_|Error::Identity)?;len=u64::from_be_bytes(x);head=16}
            else if len==0{len=size-at}
            if len<head||len>size-at{return Err(Error::Identity)}
            if at==0{
                if &h[4..]!=b"ftyp"||head!=8||!(16..=4096).contains(&len)||len%4!=0{return Err(Error::Identity)}
                let mut major=[0;4];f.read_exact(&mut major).map_err(|_|Error::Identity)?;
                if !brand(&major){return Err(Error::Identity)}
            }else if &h[4..]==b"ftyp"{return Err(Error::Identity)}
            if &h[4..]==b"moov"{if moov||len==head{return Err(Error::Identity)}moov=true}
            if &h[4..]==b"mdat"{if len==head{return Err(Error::Identity)}mdat=true}
            at+=len;
        }
        if !moov||!mdat||at!=size{return Err(Error::Identity)}
        f.seek(SeekFrom::Start(0)).map_err(|_|Error::Identity)?;Ok(())
    }
    #[cfg(feature="experimental-cloud-v4-factory")]
    fn retire_v4_stage(path:&Path,held:&File,stage:HeldV4Stage,authorized:&mut impl FnMut()->bool)->Result<(),Error>{
        if !authorized(){return Err(Error::Stale)}
        if single_stage_id(&stage.file)?!=stage.id||stage.file.metadata().map_err(|_|Error::Identity)?.len()!=stage.size||
            !output_exact(path)||physical_id(held)?!=physical_id(&directory(path)?)?{return Err(Error::Identity)}
        // Exact held object only, after durable native publication. No
        // reopen/path-based erase, no deletion of interrupted/unverified stage.
        if !dispose(&stage.file){return Err(Error::Cleanup)}
        drop(stage);
        if fs::read_dir(path).map_or(true,|mut rows|rows.next().is_some()){return Err(Error::Cleanup)}
        Ok(())
    }

    /// Internal only: exact native writer decides and verifies source/receipt.
    /// Future implementation must use reviewed durable device/archive/account
    /// binding, complete phone identity roster and writer lease; a provider
    /// claim or filename cannot construct Saved/Fetch authority. This module
    /// deliberately has no real writer implementation or renderer entrypoint.
    #[cfg(feature="experimental-cloud-v4-factory")]
    pub(crate) enum V4Decision{Saved([u8;32]),Fetch,Defer(v4wire::DeferReason)}
    #[cfg(feature="experimental-cloud-v4-factory")]
    pub(crate) trait V4NativeArchive{
        fn authorize_source(&mut self,source:&v4wire::SourceScope)->Result<(),Error>;
        fn release_unavailable(&mut self,ticket:&v4wire::Ticket)->Result<(),Error>;
        fn decide(&mut self,ticket:&v4wire::Ticket,deadline:Instant,authorized:&mut dyn FnMut()->bool)->Result<V4Decision,Error>;
        /// Must independently publish and durably record exact retained bytes
        /// under authenticated-transport proof tier, then return its local SHA.
        /// Must enforce writer capacity, binding, cancel and same deadline.
        fn publish_verified(&mut self,ticket:&v4wire::Ticket,file:&mut File,sha:[u8;32],
                            deadline:Instant,authorized:&mut dyn FnMut()->bool)->Result<[u8;32],Error>;
    }
    #[cfg(feature="experimental-cloud-v4-factory")]
    pub(crate) struct V4Operation{session:Session<NativePipe>,source_approved:bool}
    #[cfg(feature="experimental-cloud-v4-factory")]
    impl V4Operation{
        fn classify_wire(&mut self,e:WireError)->Error{
            let pipe=self.session.pipe_mut();
            if matches!(e,WireError::Transport){
                if pipe.caller_cancel.as_ref().is_some_and(|c|c.load(Ordering::Acquire)){return Error::Stale}
                if Instant::now()>=pipe.deadline{return Error::Deadline}
            }
            wire_error(e)
        }
        pub(crate) fn authenticate(&mut self,authorized:impl FnMut()->bool,
            collect:impl FnMut(crate::cloud_owner_dialog::Mode,crate::cloud_owner_dialog::OperationScope)->Result<crate::cloud_owner_dialog::OwnerInput,WireError>)->Result<(),Error>{
            let result=self.session.authenticate(authorized,collect);
            if let Err(e)=&result{
                let class=match e{WireError::Stale|WireError::Cancelled=>v4wire::FailureClass::StaleOrCancelled,
                    WireError::Transport=>v4wire::FailureClass::RetryableTransport,
                    WireError::AuthenticationPhase(_)|WireError::Refused=>v4wire::FailureClass::Authentication,
                    _=>v4wire::FailureClass::Protocol};
                self.session.v4_abort(class);
            }
            result.map_err(|e|self.classify_wire(e))
        }
        /// Low-level private transport only; caller must first inspect the
        /// exact stored DPAPI candidate against the active remembered grant.
        #[cfg(feature="experimental-cloud-v4-session-wire")]
        pub(crate) fn restore_inspected(&mut self,scope:&v4wire::remembered::RememberScope,
            cipher:v4wire::remembered::InspectedCiphertext<'_>,now:u64,authorized:impl FnMut()->bool)
            ->Result<v4wire::remembered::SessionStatus,Error>{
            if self.source_approved{self.session.v4_abort(v4wire::FailureClass::StaleOrCancelled);return Err(Error::Stale)}
            self.session.v4_restore_session(scope,cipher,now,authorized).map_err(|e|self.classify_wire(e))
        }
        /// Worker ciphertext remains untrusted until native exact DPAPI
        /// schema/scope/expiry inspection and explicit remembered permission.
        #[cfg(feature="experimental-cloud-v4-session-wire")]
        pub(crate) fn save_reported(&mut self,scope:&v4wire::remembered::RememberScope,now:u64,authorized:impl FnMut()->bool)
            ->Result<v4wire::remembered::SaveResult,Error>{
            if !self.source_approved{self.session.v4_abort(v4wire::FailureClass::StaleOrCancelled);return Err(Error::Stale)}
            self.session.v4_save_session(scope,now,authorized).map_err(|e|self.classify_wire(e))
        }
        pub(crate) fn source(&mut self,writer:&mut impl V4NativeArchive,mut authorized:impl FnMut()->bool)->Result<u64,Error>{
            let s=self.session.v4_source(&mut authorized).map_err(|e|self.classify_wire(e))?;
            if !authorized(){self.session.v4_abort(v4wire::FailureClass::StaleOrCancelled);return Err(Error::Stale)}
            if let Err(e)=writer.authorize_source(&s){self.session.v4_abort(v4wire::FailureClass::NativeVerification);return Err(e)}
            if !authorized(){self.session.v4_abort(v4wire::FailureClass::StaleOrCancelled);return Err(Error::Stale)}
            self.source_approved=true;Ok(s.library_count())
        }
        pub(crate) fn resume(&mut self,checkpoint:&v4wire::Checkpoint,authorized:impl FnMut()->bool)->Result<u32,Error>{
            if !self.source_approved{self.session.v4_abort(v4wire::FailureClass::StaleOrCancelled);return Err(Error::Stale)}
            self.session.v4_resume(checkpoint,authorized).map_err(|e|self.classify_wire(e))
        }
        pub(crate) fn checkpoint(&self)->Option<v4wire::Checkpoint>{
            if !self.source_approved{return None}
            self.session.v4_checkpoint()
        }
        pub(crate) fn page(&mut self,authorized:impl FnMut()->bool)->Result<v4wire::PageReceipt,Error>{
            if !self.source_approved{self.session.v4_abort(v4wire::FailureClass::StaleOrCancelled);return Err(Error::Stale)}
            self.session.v4_page(authorized).map_err(|e|self.classify_wire(e))
        }
        pub(crate) fn progress(&self)->v4wire::Progress{self.session.v4_progress()}
        pub(crate) fn settle_next(&mut self,writer:&mut impl V4NativeArchive,mut authorized:impl FnMut()->bool,on_fetch:impl FnOnce())->Result<v4wire::Progress,Error>{
            let result=(||{
                if !self.source_approved||!authorized(){return Err(Error::Stale)}
                let ticket=self.session.v4_next_ticket().ok_or(Error::WorkerProtocol)?;
                // Native writer's preflight runs before FETCH; no raw
                // path, URL or field is supplied to the provider.
                let deadline=self.session.pipe_mut().deadline;
                if Instant::now()>=deadline{return Err(Error::Deadline)}
                let decision=writer.decide(&ticket,deadline,&mut authorized)?;
                if !authorized(){return Err(Error::Stale)}if Instant::now()>=deadline{return Err(Error::Deadline)}
                match decision{
                    V4Decision::Saved(sha)=>self.session.v4_skip(&ticket,sha,&mut authorized).map_err(|e|self.classify_wire(e))?,
                    V4Decision::Defer(reason)=>self.session.v4_defer(&ticket,reason,&mut authorized).map_err(|e|self.classify_wire(e))?,
                    V4Decision::Fetch=>{
                        if !ticket.supported_stage(){return Err(Error::Refused)}
                        let pipe=self.session.pipe_mut();
                        let (path,held)=pipe.output.as_ref().ok_or(Error::Identity)?;
                        if physical_id(held)?!=physical_id(&directory(path)?)?||
                            fs::read_dir(path).map_or(true,|mut entries|entries.next().is_some()){return Err(Error::Identity)}
                        // Scratch volume capacity is separate from the archive
                        // writer's own reservation/identity check.
                        let needed=ticket.size().checked_add(64*1024*1024).ok_or(Error::Identity)?;
                        if fs4::available_space(path).map_or(true,|free|free<needed){
                            self.session.v4_abort(v4wire::FailureClass::LocalDisk);return Err(Error::ScratchBase)
                        }
                        on_fetch();
                        let Some(proof)=self.session.v4_fetch(&ticket,&mut authorized).map_err(|e|self.classify_wire(e))? else {
                            let pipe=self.session.pipe_mut();
                            let (path,held)=pipe.output.as_ref().ok_or(Error::Identity)?;
                            if physical_id(held)?!=physical_id(&directory(path)?)?||
                                fs::read_dir(path).map_or(true,|mut entries|entries.next().is_some()){return Err(Error::Identity)}
                            writer.release_unavailable(&ticket)?;
                            self.session.v4_defer(&ticket,v4wire::DeferReason::Unavailable,&mut authorized).map_err(|e|self.classify_wire(e))?;
                            return Ok(self.progress())
                        };
                        let deadline=self.session.pipe_mut().deadline;
                        let mut stage={
                            let pipe=self.session.pipe_mut();let (path,held)=pipe.output.as_ref().ok_or(Error::Identity)?;
                            if unsafe{WaitForSingleObject(pipe.child.process.get(),0)}!=WAIT_TIMEOUT{return Err(Error::Identity)}
                            hold_v4_stage(path,held,ticket.size(),proof.reported_sha256(),deadline,&mut authorized)?
                        };
                        if ticket.uti()==v4wire::Uti::Mpeg4{verify_mp4(&mut stage.file,ticket.size(),deadline,&mut authorized)?;}
                        self.session.v4_mark_local_verified(&proof,stage.sha).map_err(|e|self.classify_wire(e))?;
                        if !authorized(){return Err(Error::Stale)}if Instant::now()>=deadline{return Err(Error::Deadline)}
                        let committed=writer.publish_verified(&ticket,&mut stage.file,stage.sha,deadline,&mut authorized)?;
                        if committed!=stage.sha{return Err(Error::Identity)}
                        {
                            let pipe=self.session.pipe_mut();let (path,held)=pipe.output.as_ref().ok_or(Error::Identity)?;
                            retire_v4_stage(path,held,stage,&mut authorized)?;
                        }
                        self.session.v4_commit(&proof,committed,&mut authorized).map_err(|e|self.classify_wire(e))?;
                    }
                }
                Ok(self.progress())
            })();
            if let Err(e)=&result{
                let class=match e{Error::Stale=>v4wire::FailureClass::StaleOrCancelled,Error::Deadline=>v4wire::FailureClass::RetryableTransport,
                    Error::ScratchBase|Error::ScratchCopy|Error::Cleanup=>v4wire::FailureClass::LocalDisk,_=>v4wire::FailureClass::NativeVerification};
                self.session.v4_abort(class)
            }
            result
        }
        pub(crate) fn close(&mut self,mut authorized:impl FnMut()->bool)->Result<v4wire::Progress,Error>{
            let p=self.session.v4_close(&mut authorized).map_err(|e|self.classify_wire(e))?;
            let pipe=self.session.pipe_mut();let (path,held)=pipe.output.as_ref().ok_or(Error::Identity)?;
            if !authorized()||physical_id(held)?!=physical_id(&directory(path)?)?||
                fs::read_dir(path).map_or(true,|mut entries|entries.next().is_some()){return Err(Error::Cleanup)}
            pipe.v4_clean_close=true;Ok(p)
        }
    }
    #[cfg(feature="experimental-cloud-v4-factory")]
    pub(crate) fn launch_reviewed_v4_provider(source:&Path,base:&Path,grant:v4wire::Grant)->Result<V4Operation,Error>{
        let (pipe,pid,_,_)=NativePipe::launch_kind(source,base,Kind::ProviderV4,1800)?;
        let session=Session::connect_v4(pipe,grant,pid).map_err(wire_error)?;
        Ok(V4Operation{session,source_approved:false})
    }
    #[cfg(feature="experimental-cloud-v4-factory")]
    pub(crate) fn launch_reviewed_v4_provider_cancel(source:&Path,base:&Path,grant:v4wire::Grant,cancel:Arc<AtomicBool>)->Result<V4Operation,Error>{
        let (pipe,pid,_,_)=NativePipe::launch_kind_with_cancel(source,base,Kind::ProviderV4,1800,Some(cancel))?;
        let session=Session::connect_v4(pipe,grant,pid).map_err(wire_error)?;
        Ok(V4Operation{session,source_approved:false})
    }
    /// Only the exact reviewed stdlib synthetic package in a zero-capability
    /// AppContainer. This launch helper is absent from production builds.
    #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
    pub(crate) fn launch_synthetic_v4(source:&Path,base:&Path,grant:v4wire::Grant)->Result<(V4Operation,Arc<AtomicBool>),Error>{
        let (pipe,pid,cleanup,_)=NativePipe::launch_kind(source,base,Kind::SyntheticV4,120)?;
        let session=Session::connect_v4(pipe,grant,pid).map_err(wire_error)?;
        Ok((V4Operation{session,source_approved:false},cleanup))
    }
    /// Distinct synthetic session package: no provider code/account, no
    /// Internet capability, hard Job. Production launch cannot select it.
    #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
    pub(crate) fn launch_synthetic_v4_remember(source:&Path,base:&Path,grant:v4wire::Grant)->Result<(V4Operation,Arc<AtomicBool>),Error>{
        let (pipe,pid,cleanup,_)=NativePipe::launch_kind(source,base,Kind::SyntheticV4Remember,120)?;
        let session=Session::connect_v4(pipe,grant,pid).map_err(wire_error)?;
        Ok((V4Operation{session,source_approved:false},cleanup))
    }
    #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
    #[test]
    #[ignore = "exact reviewed V4 package, zero internet capability, cancel at first prompt; no credentials/account"]
    fn v4_zero_cap_first_prompt_only(){
        let source=PathBuf::from(std::env::var_os("IPIXLY_FACTORY_V4_REVIEW_SOURCE").unwrap());
        let base=tempfile::tempdir_in(std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE").unwrap()).unwrap();
        let scratch=base.path().join("iPixly data").join("cloud-owner-scratch");fs::create_dir_all(&scratch).unwrap();
        let (pipe,pid,cleanup,_)=NativePipe::launch_kind(&source,&scratch,Kind::V4PromptFixture,15).expect("exact reviewed V4 zero-cap package");
        let grant=v4wire::Grant::from_native_binding([1;32],1,[2;32]).unwrap();
        let mut worker=V4Operation{session:Session::connect_v4(pipe,grant,pid).unwrap(),source_approved:false};
        let mut prompted=false;
        let result=worker.authenticate(||true,|mode,_|{
            assert_eq!(mode,crate::cloud_owner_dialog::Mode::AppleAccount);
            prompted=true;Err(WireError::Cancelled)
        });
        assert_eq!(result,Err(Error::Stale));assert!(prompted);
        assert_eq!(worker.progress().failure,Some(v4wire::FailureClass::StaleOrCancelled));
        drop(worker);
        assert!(cleanup.load(Ordering::Acquire),"exact fixture profile/runtime/empty output cleanup");
    }
    #[cfg(all(test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
    #[test]
    #[ignore = "exact session-aware reviewed V4 package, zero internet capability and cancel before any credential"]
    fn v4_session_zero_cap_first_prompt_only(){
        let source=PathBuf::from(std::env::var_os("IPIXLY_FACTORY_V4_SESSION_REVIEW_SOURCE").unwrap());
        let base=tempfile::tempdir_in(std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE").unwrap()).unwrap();
        let scratch=base.path().join("iPixly data").join("cloud-owner-scratch");fs::create_dir_all(&scratch).unwrap();
        let (pipe,pid,cleanup,_)=NativePipe::launch_kind(&source,&scratch,Kind::V4SessionPromptFixture,15).expect("exact reviewed V4 session zero-cap package");
        let grant=v4wire::Grant::from_native_binding([1;32],1,[2;32]).unwrap();
        let mut worker=V4Operation{session:Session::connect_v4(pipe,grant,pid).unwrap(),source_approved:false};
        let mut prompted=false;
        let result=worker.authenticate(||true,|mode,_|{
            assert_eq!(mode,crate::cloud_owner_dialog::Mode::AppleAccount);
            prompted=true;Err(WireError::Cancelled)
        });
        assert_eq!(result,Err(Error::Stale));assert!(prompted);
        assert_eq!(worker.progress().failure,Some(v4wire::FailureClass::StaleOrCancelled));
        drop(worker);
        assert!(cleanup.load(Ordering::Acquire),"exact session fixture profile/runtime/empty output cleanup");
    }
    #[cfg(all(test,feature="experimental-cloud-v4-factory",not(feature="experimental-cloud-v4-provider-local")))]
    #[test]
    fn v4_factory_hard_disabled_without_distinct_pin(){
        let tmp=tempfile::tempdir().unwrap();
        let grant=v4wire::Grant::from_native_binding([1;32],1,[2;32]).unwrap();
        assert!(matches!(launch_reviewed_v4_provider(&tmp.path().join("never-read"),tmp.path(),grant),Err(Error::Disabled)));
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(),0);
    }
    /// Release guard: this exact source pin must track the reviewed package
    /// builder's immutable active tree, not just an old prompt fixture.
    #[cfg(all(test,feature="experimental-cloud-v4-provider-local"))]
    #[test]
    fn v4_local_pin_matches_reproducible_builder(){
        let p=ACTIVE_PROVIDER_V4_PIN.expect("local provider feature must pin exact package");
        let proof=p.proof;
        let builder=include_str!("../../scripts/build-cloud-provider-v4-package.py");
        let line=builder.lines().find(|l|l.starts_with("ACTIVE=")).expect("reviewed active builder pin");
        let expected=format!(r#"ACTIVE={{"files":{},"directories":{},"bytes":{},"tree":"{}","dirs":"{}"}}"#,
            proof.files,proof.directories,proof.bytes,p.tree,p.dirs);
        let compact=line.chars().filter(|c|!c.is_whitespace()).collect::<String>();
        assert_eq!(compact,expected);
        assert_eq!(V4_SESSION_PROMPT_PIN.proof,p.proof);
        assert_eq!(V4_SESSION_PROMPT_PIN.tree,p.tree);
        assert_eq!(V4_SESSION_PROMPT_PIN.dirs,p.dirs);
    }
    /// Exact local feature availability path, no subprocess or network.
    #[cfg(all(test,feature="experimental-cloud-v4-provider-local"))]
    #[test]
    #[ignore = "explicit reviewed new and obsolete exact package roots, read-only"]
    fn v4_local_package_available_exact(){
        let current=PathBuf::from(std::env::var_os("IPIXLY_FACTORY_V4_SESSION_REVIEW_SOURCE").unwrap());
        let old=PathBuf::from(std::env::var_os("IPIXLY_FACTORY_V4_OLD_SOURCE").unwrap());
        assert!(super::reviewed_v4_provider_available(&current));
        assert!(!super::reviewed_v4_provider_available(&old));
        #[cfg(feature="experimental-cloud-v4-archive")]
        {
            assert!(crate::cloud_reconciliation::ingestion::source_binding::BatchAuthority::provider_available(&current));
            assert!(!crate::cloud_reconciliation::ingestion::source_binding::BatchAuthority::provider_available(&old));
        }
    }
    #[cfg(feature="experimental-cloud-v4-factory")]
    #[test]
    fn mp4_retained_shape_refuses_wrong_brand_missing_boxes_and_cancel(){
        fn atom(kind:&[u8;4],payload:&[u8])->Vec<u8>{let mut v=((payload.len()+8)as u32).to_be_bytes().to_vec();v.extend(kind);v.extend(payload);v}
        let mut data=atom(b"ftyp",b"mp42\0\0\0\0isom");data.extend(atom(b"moov",&atom(b"free",b"fixture")));data.extend(atom(b"mdat",b"data"));
        let temp=tempfile::tempdir().unwrap();let p=temp.path().join("synthetic.mp4");
        for mode in 0..5{
            let mut candidate=data.clone();
            if mode==1{candidate[8..12].copy_from_slice(b"qt  ")}else if mode==2{candidate[24..28].copy_from_slice(b"free")}else if mode==3{candidate.pop();}
            fs::write(&p,&candidate).unwrap();let mut f=File::open(&p).unwrap();
            let result=verify_mp4(&mut f,candidate.len()as u64,Instant::now()+Duration::from_secs(5),&mut||mode!=4);
            assert_eq!(result.is_ok(),mode==0);
        }
    }
    #[cfg(all(test,feature="experimental-cloud-v4-factory"))]
    #[test]
    fn v4_streaming_held_stage_above_v3_cap_and_exact_retirement(){
        use std::io::Write;
        let temp=tempfile::tempdir().unwrap();let path=temp.path().join("output");fs::create_dir(&path).unwrap();
        let stage_path=path.join("one-original.stage");
        let size=17*1024*1024u64+7;let mut file=File::create(&stage_path).unwrap();
        let chunk=[0x5au8;64*1024];let mut written=0u64;let mut hash=Sha256::new();
        while written<size{let n=(size-written).min(chunk.len()as u64)as usize;file.write_all(&chunk[..n]).unwrap();hash.update(&chunk[..n]);written+=n as u64;}
        file.sync_all().unwrap();drop(file);let sha:[u8;32]=hash.finalize().into();
        let held=directory(&path).unwrap();let deadline=Instant::now()+Duration::from_secs(10);
        assert!(hold_v4_stage(&path,&held,size,[99;32],deadline,&mut||true).is_err());assert!(stage_path.is_file());
        assert!(hold_v4_stage(&path,&held,size,sha,deadline,&mut||false).is_err());
        assert!(hold_v4_stage(&path,&held,size,sha,Instant::now(),&mut||true).is_err());
        let alias=temp.path().join("alias.stage");fs::hard_link(&stage_path,&alias).unwrap();
        assert!(hold_v4_stage(&path,&held,size,sha,deadline,&mut||true).is_err());fs::remove_file(alias).unwrap();
        let mut stage=hold_v4_stage(&path,&held,size,sha,deadline,&mut||true).unwrap();
        assert_eq!(stage.size,size);assert_eq!(stage.sha,sha);
        let mut prefix=[0u8;8];stage.file.read_exact(&mut prefix).unwrap();assert_eq!(prefix,[0x5a;8]);
        // Held READ+DELETE handle refuses any concurrent write or replacement.
        assert!(OpenOptions::new().write(true).open(&stage_path).is_err());
        retire_v4_stage(&path,&held,stage,&mut||true).unwrap();
        assert!(!stage_path.exists());assert_eq!(fs::read_dir(&path).unwrap().count(),0);
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct VerifiedOneOriginal {
        count: u64,
        bytes: u64,
    }
    impl VerifiedOneOriginal {
        pub fn count(&self) -> u64 {
            self.count
        }
        pub fn bytes(&self) -> u64 {
            self.bytes
        }
    }

    #[test]
    #[ignore = "reviewed exact packaged provider child to first prompt only; no credential is sent"]
    fn exact_provider_first_prompt_only() {
        let source =
            PathBuf::from(std::env::var_os("IPIXLY_FACTORY_ACTIVE_REVIEW_SOURCE").unwrap());
        let base =
            tempfile::tempdir_in(std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE").unwrap())
                .unwrap();
        let sandbox = base.path().join("iPixly data").join("cloud-owner-scratch");
        fs::create_dir_all(&sandbox).unwrap();
        let mut worker = launch_reviewed_connect_provider(
            &source,
            &sandbox,
            ConnectGrant::new([1; 32], 1).unwrap(),
        )
        .expect("exact reviewed package launch");
        let mut prompted = false;
        let result = worker.authenticate(
            || true,
            |mode, _| {
                assert_eq!(mode, crate::cloud_owner_dialog::Mode::AppleAccount);
                prompted = true;
                Err(WireError::Cancelled)
            },
        );
        assert_eq!(result, Err(Error::Stale), "fixed phase before credential");
        assert!(prompted, "first credential prompt did not arrive");
        // Parent deliberately terminates child before sending any credential.
        drop(worker);
    }
    #[test]
    #[ignore = "exact active runtime import-only synthetic preflight; no provider main/account/network"]
    fn exact_active_package_import_only_preflight() {
        let source =
            PathBuf::from(std::env::var_os("IPIXLY_FACTORY_ACTIVE_REVIEW_SOURCE").unwrap());
        let base =
            tempfile::tempdir_in(std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE").unwrap())
                .unwrap();
        let sandbox = base.path().join("iPixly data").join("cloud-owner-scratch");
        fs::create_dir_all(&sandbox).unwrap();
        let (mut pipe, _, cleanup, _) =
            NativePipe::launch_kind(&source, &sandbox, Kind::PackagePreflight, 15)
                .expect("exact package fixture launch");
        let mut signal = [0; 8];
        pipe.read_exact(&mut signal)
            .expect("exact package imports and private pipe");
        assert_eq!(&signal, b"PRECHECK");
        assert_eq!(pipe.wait_exit().unwrap(), 0);
        drop(pipe);
        assert!(cleanup.load(Ordering::Acquire));
    }
    #[test]
    #[ignore = "explicit pinned synthetic child only; sole internet capability inspected but fixture performs no network"]
    fn native_capability_fixture_owner_like_scratch() {
        let source = PathBuf::from(std::env::var_os("IPIXLY_FACTORY_STAGE_SOURCE").unwrap());
        let base = tempfile::tempdir_in(
            std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE")
                .expect("isolated owner-like test root"),
        )
        .unwrap();
        let sandbox = base.path().join("iPixly data").join("cloud-owner-scratch");
        fs::create_dir_all(&sandbox).unwrap();
        let data = b"synthetic-worker-ipc-one-original";
        let grant = Grant::from_reviewed_reference(
            [1; 32],
            1,
            data.len() as u32,
            1798329600000,
            Sha256::digest(data).into(),
            "IMG_FIXTURE.HEIC",
        )
        .unwrap();
        let (mut op, cleanup) =
            ProviderOperation::launch(&source, &sandbox, grant, Kind::CapabilityFixture, 15)
                .expect("owner-like factory with sole internetClient token");
        op.session
            .synthetic_authenticate()
            .expect("private fixture handshake");
        let proof = op.prove_once(|| true).expect("fixture retained result");
        assert_eq!(proof.count(), 42);
        drop(op);
        assert!(cleanup.load(Ordering::Acquire));
    }
    #[test]
    #[ignore = "explicit exact synthetic stage runtime only; no real provider/network"]
    fn shared_native_factory_one_original_output_and_checked_scratch_publication() {
        let source = PathBuf::from(std::env::var_os("IPIXLY_FACTORY_STAGE_SOURCE").unwrap());
        let base = tempfile::tempdir().unwrap();
        let data = b"synthetic-worker-ipc-one-original";
        let sha: [u8; 32] = Sha256::digest(data).into();
        let grant = Grant::from_reviewed_reference(
            [1; 32],
            1,
            data.len() as u32,
            1798329600000,
            sha,
            "IMG_FIXTURE.HEIC",
        )
        .unwrap();
        let (mut op, cleanup) =
            ProviderOperation::launch(&source, base.path(), grant, Kind::Fixture, 12).unwrap();
        op.session.synthetic_authenticate().unwrap();
        let proof = op.prove_once(|| true).unwrap();
        assert_eq!((proof.count(), proof.bytes()), (42, data.len() as u64));
        let scratch = tempfile::tempdir().unwrap();
        let store = crate::store::Store::new(scratch.path()).unwrap();
        let stage = op.session.pipe_mut().retained.as_mut().unwrap();
        let saved = store
            .publish_checked(
                &mut stage.file,
                "proof/one-original.stage",
                u64::from(stage.size),
                &hex(&stage.sha),
            )
            .unwrap();
        assert_eq!(saved.size, data.len() as u64);
        assert_eq!(
            fs::read(scratch.path().join("proof/one-original.stage")).unwrap(),
            data
        );
        drop(op);
        assert!(cleanup.load(Ordering::Acquire));
    }
    #[test]
    #[ignore = "requires explicit pinned synthetic source path; launches only exact zero-network fixture"]
    fn native_zero_cap_private_worker_job_and_protocol() {
        let source = PathBuf::from(
            std::env::var_os("IPIXLY_FACTORY_SYNTHETIC_SOURCE").expect("explicit fixture path"),
        );
        let (pipe, pid, cleanup, _) =
            NativePipe::launch_kind(&source, &std::env::temp_dir(), Kind::LegacyFixture, 12)
                .expect("native fixture launch");
        let data = b"synthetic-worker-ipc-one-original";
        let grant = Grant::from_reviewed_reference(
            [1; 32],
            1,
            data.len() as u32,
            1798329600000,
            Sha256::digest(data).into(),
            "IMG_FIXTURE.HEIC",
        )
        .unwrap();
        let mut session = Session::new(pipe, grant, pid).unwrap();
        session.synthetic_authenticate().unwrap();
        let result = session.prove_once(|| true).unwrap();
        assert_eq!(
            (result.count, result.reported_bytes),
            (42, data.len() as u64)
        );
        drop(session);
        assert!(cleanup.load(Ordering::Acquire));
    }
    #[cfg(all(feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
    #[test]
    #[ignore="exact zero-network remembered fixture; no HELLO, no authentication"]
    fn native_caller_cancel_interrupts_blocked_worker_without_waiting_bulk_deadline(){
        let source=PathBuf::from(std::env::var_os("IPIXLY_FACTORY_V4_REMEMBER_SYNTHETIC_SOURCE").unwrap());
        let base=tempfile::tempdir_in(std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE").unwrap()).unwrap();
        let cancel=Arc::new(AtomicBool::new(false));
        let (mut pipe,_,cleanup,killed)=NativePipe::launch_kind_with_cancel(&source,base.path(),Kind::SyntheticV4Remember,120,Some(cancel.clone())).unwrap();
        let started=Instant::now();
        let trigger=thread::spawn(move||{thread::sleep(Duration::from_millis(100));cancel.store(true,Ordering::Release)});
        let mut bytes=[0u8;16];
        assert!(matches!(pipe.read_exact(&mut bytes),Err(WireError::Cancelled|WireError::Transport)));
        trigger.join().unwrap();
        let deadline=Instant::now()+Duration::from_secs(2);
        while !killed.load(Ordering::Acquire)&&Instant::now()<deadline{thread::sleep(Duration::from_millis(10))}
        assert!(killed.load(Ordering::Acquire));assert!(started.elapsed()<Duration::from_secs(3));
        drop(pipe);assert!(cleanup.load(Ordering::Acquire));
    }
    #[test]
    #[ignore = "requires explicit pinned synthetic source path; no HELLO sent, hard owned Job deadline"]
    fn native_hard_job_deadline_stops_blocked_fixture() {
        let source = PathBuf::from(std::env::var_os("IPIXLY_FACTORY_SYNTHETIC_SOURCE").unwrap());
        let (mut p, _, cleanup, killed) =
            NativePipe::launch_kind(&source, &std::env::temp_dir(), Kind::LegacyFixture, 2)
                .unwrap();
        thread::sleep(Duration::from_secs(3));
        assert!(killed.load(Ordering::Acquire));
        assert_eq!(
            unsafe { WaitForSingleObject(p.child.process.get(), 0) },
            WAIT_OBJECT_0
        );
        p.terminate();
        drop(p);
        assert!(cleanup.load(Ordering::Acquire));
    }
}
pub use native::{
    ConnectOperation, ConnectedStage, ProviderOperation, VerifiedOneOriginal,
    launch_reviewed_connect_provider, launch_reviewed_provider,
};
#[cfg(feature="experimental-cloud-v4-factory")]
pub(crate) use native::{V4Operation,V4NativeArchive,V4Decision,launch_reviewed_v4_provider,launch_reviewed_v4_provider_cancel};
#[cfg(all(windows,test,feature="experimental-cloud-v4-factory"))]
pub(crate) use native::launch_synthetic_v4;
#[cfg(all(windows,test,feature="experimental-cloud-v4-factory",feature="experimental-cloud-v4-session-wire"))]
pub(crate) use native::launch_synthetic_v4_remember;
/// Non-mutating exact active package availability. Current disabled package
/// is never sufficient; only a separately reviewed immutable activated pin.
pub fn reviewed_provider_available(root: &Path) -> bool {
    ACTIVE_PROVIDER_PIN
        .is_some_and(|p| Tree::open(root).is_ok_and(|t| t.matches(p.proof, p.tree, p.dirs)))
}

#[cfg(feature="experimental-cloud-v4-factory")]
pub fn reviewed_v4_provider_available(root:&Path)->bool{
    ACTIVE_PROVIDER_V4_PIN.is_some_and(|p|Tree::open(root).is_ok_and(|t|t.matches(p.proof,p.tree,p.dirs)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_factory_hard_disabled_and_wrong_tree_refused() {
        assert_eq!(reviewed_provider_launch_disabled(), Err(Error::Disabled));
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            verify_disabled_review_package(dir.path()),
            Err(Error::Package)
        );
    }
    #[test]
    #[ignore = "requires explicit reviewed disabled source runtime path; verification only, no process"]
    fn reviewed_disabled_runtime_exact_tree_readonly() {
        let path =
            PathBuf::from(std::env::var_os("IPIXLY_FACTORY_DISABLED_REVIEW_SOURCE").unwrap());
        let proof = verify_disabled_review_package(&path).unwrap();
        assert_eq!(
            (proof.files, proof.bytes, proof.directories),
            (2156, 45693251, 206)
        );
    }
    #[cfg(feature = "experimental-cloud-provider-local")]
    #[test]
    #[ignore = "explicit exact reviewed local package source, verification only; never launch"]
    fn active_local_package_exact_pin_readonly() {
        let path = PathBuf::from(std::env::var_os("IPIXLY_FACTORY_ACTIVE_REVIEW_SOURCE").unwrap());
        assert!(reviewed_provider_available(&path));
    }
}
