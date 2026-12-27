//! Isolated, unshipped libmpv Windows native player candidate.
//! Do not expose this module's File/paths/HWND to IPC. See native_player_integration.md.
#![cfg(windows)]

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    marker::PhantomData,
    os::windows::ffi::OsStrExt,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    ptr,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};
use tauri::{AppHandle, WebviewWindow};
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE, HWND, RECT},
        System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetClientRect, HWND_TOP, SW_HIDE, SWP_ASYNCWINDOWPOS,
            SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindowAsync, WINDOW_EX_STYLE,
            WS_CHILD, WS_CLIPSIBLINGS, WS_DISABLED,
        },
    },
    core::{PCSTR, PCWSTR},
};

type Result<T> = std::result::Result<T, &'static str>;
// Intentionally fail closed until independently extracted and verified exact DLL SHA-256.
// No environment variable, user setting or IPC may override the pin.
const DLL_SHA256: &str = "94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4";
pub(crate) fn decoder_present(bundle: &Path) -> bool {
    DLL_SHA256.len() == 64 && bundle.join("libmpv-2.dll").is_file()
}
const URI: &CStr = c"ipixlylocal://selected";
static ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug)]
pub(crate) enum Format {
    QuickTime,
    WebM,
}
impl Format {
    fn lavf(self) -> &'static str {
        match self {
            Self::QuickTime => "mov",
            Self::WebM => "matroska",
        }
    }
}

// A capability passed only by the existing archive-ID/USB-grant resolver.
// The caller validates actual container, identity/hash/length and denies remote or nonregular
// sources BEFORE constructing this. The player receives the already opened read-only handle,
// not the filename. Keep the USB temporary-file grant alive until worker termination.
#[derive(Clone, Default)]
pub(crate) struct Revocation(Vec<Arc<AtomicBool>>);
impl Revocation {
    pub(crate) fn new(flags: Vec<Arc<AtomicBool>>) -> Self {
        Self(flags)
    }
    pub(crate) fn with_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.0.push(flag);
        self
    }
    pub(crate) fn revoked(&self) -> bool {
        self.0.iter().any(|flag| flag.load(Ordering::Acquire))
    }
}

pub(crate) struct VerifiedVideo {
    file: File,
    format: Format,
    len: i64,
    holds: Vec<File>,
    usb_owner: Option<Arc<tempfile::NamedTempFile>>,
}
impl VerifiedVideo {
    pub(crate) fn from_verified_file(file: File, format: Format, holds: Vec<File>) -> Result<Self> {
        let m = file.metadata().map_err(|_| "media unavailable")?;
        if !m.is_file() || m.len() == 0 || m.len() > i64::MAX as u64 {
            return Err("unsupported media");
        }
        Ok(Self {
            file,
            format,
            len: m.len() as i64,
            holds,
            usb_owner: None,
        })
    }
    pub(crate) fn retain_usb(mut self, owner: Arc<tempfile::NamedTempFile>) -> Self {
        self.usb_owner = Some(owner);
        self
    }
}

type Context = *mut c_void;
#[repr(C)]
struct Event {
    id: i32,
    error: i32,
    reply: u64,
    data: *mut c_void,
}
#[repr(C)]
struct EndFile {
    reason: i32,
    error: i32,
}
type ReadFn = unsafe extern "C" fn(*mut c_void, *mut c_char, u64) -> i64;
type SeekFn = unsafe extern "C" fn(*mut c_void, i64) -> i64;
type SizeFn = unsafe extern "C" fn(*mut c_void) -> i64;
type CloseFn = unsafe extern "C" fn(*mut c_void);
#[repr(C)]
struct StreamInfo {
    cookie: *mut c_void,
    read: Option<ReadFn>,
    seek: Option<SeekFn>,
    size: Option<SizeFn>,
    close: Option<CloseFn>,
    cancel: Option<CloseFn>,
}
type OpenFn = unsafe extern "C" fn(*mut c_void, *mut c_char, *mut StreamInfo) -> i32;
struct Source {
    file: Mutex<File>,
    len: i64,
    opened: AtomicBool,
    cancelled: AtomicBool,
    revoked: Revocation,
}
unsafe extern "C" fn read_stream(cookie: *mut c_void, buf: *mut c_char, n: u64) -> i64 {
    if cookie.is_null() || buf.is_null() {
        return -1;
    }
    let s = unsafe { &*cookie.cast::<Source>() };
    if s.cancelled.load(Ordering::Acquire) || s.revoked.revoked() {
        return -1;
    }
    // Short reads allowed; never construct an unbounded Rust slice.
    let b =
        unsafe { std::slice::from_raw_parts_mut(buf.cast::<u8>(), n.min(1024 * 1024) as usize) };
    s.file
        .lock()
        .ok()
        .and_then(|mut f| f.read(b).ok())
        .map_or(-1, |n| n as i64)
}
unsafe extern "C" fn seek_stream(cookie: *mut c_void, off: i64) -> i64 {
    if cookie.is_null() {
        return -1;
    }
    let s = unsafe { &*cookie.cast::<Source>() };
    if off < 0 || off > s.len || s.cancelled.load(Ordering::Acquire) || s.revoked.revoked() {
        return -1;
    }
    s.file
        .lock()
        .ok()
        .and_then(|mut f| f.seek(SeekFrom::Start(off as u64)).ok())
        .map_or(-1, |n| n as i64)
}
unsafe extern "C" fn size_stream(cookie: *mut c_void) -> i64 {
    if cookie.is_null() {
        return -1;
    }
    let s = unsafe { &*cookie.cast::<Source>() };
    if s.revoked.revoked() { -1 } else { s.len }
}
unsafe extern "C" fn cancel_stream(cookie: *mut c_void) {
    if !cookie.is_null() {
        unsafe { &*cookie.cast::<Source>() }
            .cancelled
            .store(true, Ordering::Release);
    }
}
unsafe extern "C" fn close_stream(cookie: *mut c_void) {
    if !cookie.is_null() {
        unsafe { &*cookie.cast::<Source>() }
            .opened
            .store(false, Ordering::Release);
    }
}
unsafe extern "C" fn open_stream(data: *mut c_void, uri: *mut c_char, out: *mut StreamInfo) -> i32 {
    if data.is_null() || uri.is_null() || out.is_null() {
        return -13;
    }
    if unsafe { CStr::from_ptr(uri) } != URI {
        return -13;
    }
    let s = unsafe { &*data.cast::<Source>() };
    if s.revoked.revoked() || s.opened.swap(true, Ordering::AcqRel) {
        return -13;
    }
    s.cancelled.store(false, Ordering::Release);
    if s.file
        .lock()
        .ok()
        .and_then(|mut f| f.seek(SeekFrom::Start(0)).ok())
        .is_none()
    {
        s.opened.store(false, Ordering::Release);
        return -13;
    }
    unsafe {
        out.write(StreamInfo {
            cookie: data,
            read: Some(read_stream),
            seek: Some(seek_stream),
            size: Some(size_stream),
            close: Some(close_stream),
            cancel: Some(cancel_stream),
        })
    };
    0
}

struct Dll {
    handle: HMODULE,
    _locked: File,
}
impl Drop for Dll {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.handle) };
    }
}
impl Dll {
    fn load(bundle: &Path) -> Result<Self> {
        if DLL_SHA256.len() != 64 {
            return Err("native decoder has not been verified");
        }
        // Only application-owned resource directory supplied by native code, never frontend.
        let canonical = bundle.canonicalize().map_err(|_| "decoder not installed")?;
        let expected = canonical.join("libmpv-2.dll");
        let actual = expected
            .canonicalize()
            .map_err(|_| "decoder not installed")?;
        if actual != expected || !actual.is_file() {
            return Err("invalid decoder path");
        }
        // Only this standalone DLL in its dedicated folder. Do not resolve sibling unpinned DLLs.
        for entry in std::fs::read_dir(&canonical).map_err(|_| "invalid decoder directory")? {
            let e = entry.map_err(|_| "invalid decoder directory")?;
            if e.path() != expected
                && e.path()
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("dll"))
            {
                return Err("unexpected decoder dependency");
            }
        }
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&actual)
            .map_err(|_| "decoder unavailable")?;
        const MAX: u64 = 256 * 1024 * 1024;
        if file.metadata().map_err(|_| "invalid decoder")?.len() > MAX {
            return Err("invalid decoder");
        }
        let mut h = Sha256::new();
        let mut b = [0u8; 65536];
        loop {
            let n = file.read(&mut b).map_err(|_| "decoder unreadable")?;
            if n == 0 {
                break;
            }
            h.update(&b[..n]);
        }
        let actual_sha: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if actual_sha != DLL_SHA256 {
            return Err("decoder integrity mismatch");
        }
        let w = actual
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let handle = unsafe {
            LoadLibraryExW(
                PCWSTR(w.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|_| "decoder load failed")?;
        Ok(Self {
            handle,
            _locked: file,
        })
    }
}
struct Api {
    create: unsafe extern "C" fn() -> Context,
    initialize: unsafe extern "C" fn(Context) -> i32,
    set_opt: unsafe extern "C" fn(Context, *const c_char, *const c_char) -> i32,
    set_prop: unsafe extern "C" fn(Context, *const c_char, *const c_char) -> i32,
    get_prop: unsafe extern "C" fn(Context, *const c_char, i32, *mut c_void) -> i32,
    command: unsafe extern "C" fn(Context, *const *const c_char) -> i32,
    wait: unsafe extern "C" fn(Context, f64) -> *const Event,
    destroy: unsafe extern "C" fn(Context),
    add_stream: unsafe extern "C" fn(Context, *const c_char, *mut c_void, OpenFn) -> i32,
    _dll: Dll,
}
impl Api {
    fn load(bundle: &Path) -> Result<Self> {
        let dll = Dll::load(bundle)?;
        macro_rules! symbol {
            ($name:literal,$ty:ty) => {{
                let p = unsafe { GetProcAddress(dll.handle, PCSTR(concat!($name, "\0").as_ptr())) }
                    .ok_or("decoder ABI unavailable")?;
                unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(p) }
            }};
        }
        Ok(Self {
            create: symbol!("mpv_create", unsafe extern "C" fn() -> Context),
            initialize: symbol!("mpv_initialize", unsafe extern "C" fn(Context) -> i32),
            set_opt: symbol!(
                "mpv_set_option_string",
                unsafe extern "C" fn(Context, *const c_char, *const c_char) -> i32
            ),
            set_prop: symbol!(
                "mpv_set_property_string",
                unsafe extern "C" fn(Context, *const c_char, *const c_char) -> i32
            ),
            get_prop: symbol!(
                "mpv_get_property",
                unsafe extern "C" fn(Context, *const c_char, i32, *mut c_void) -> i32
            ),
            command: symbol!(
                "mpv_command",
                unsafe extern "C" fn(Context, *const *const c_char) -> i32
            ),
            wait: symbol!(
                "mpv_wait_event",
                unsafe extern "C" fn(Context, f64) -> *const Event
            ),
            destroy: symbol!("mpv_terminate_destroy", unsafe extern "C" fn(Context)),
            add_stream: symbol!(
                "mpv_stream_cb_add_ro",
                unsafe extern "C" fn(Context, *const c_char, *mut c_void, OpenFn) -> i32
            ),
            _dll: dll,
        })
    }
}
fn check(v: i32) -> Result<()> {
    if v < 0 {
        Err("native player operation failed")
    } else {
        Ok(())
    }
}
struct Instance {
    api: Api,
    ctx: Context,
    source: Box<Source>,
    _holds: Vec<File>,
    _usb_owner: Option<Arc<tempfile::NamedTempFile>>,
    loaded: std::cell::Cell<bool>,
    window_output: bool,
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.ctx) };
    }
}
enum Output {
    Window(usize),
    #[cfg(test)]
    Headless,
}
impl Instance {
    fn start(
        bundle: &Path,
        window: usize,
        media: VerifiedVideo,
        revoked: Revocation,
    ) -> Result<Self> {
        Self::start_impl(bundle, Output::Window(window), media, revoked)
    }
    fn start_impl(
        bundle: &Path,
        output: Output,
        media: VerifiedVideo,
        revoked: Revocation,
    ) -> Result<Self> {
        if revoked.revoked() {
            return Err("Viewer cancelled");
        }
        let api = Api::load(bundle)?;
        let ctx = unsafe { (api.create)() };
        if ctx.is_null() {
            return Err("decoder initialization failed");
        }
        let format = media.format;
        let mut s = Self {
            api,
            ctx,
            _holds: media.holds,
            _usb_owner: media.usb_owner,
            loaded: std::cell::Cell::new(false),
            window_output: matches!(&output, Output::Window(_)),
            source: Box::new(Source {
                file: Mutex::new(media.file),
                len: media.len,
                opened: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
                revoked,
            }),
        };
        // Strict opt-in, direct local video, no external scripts, references, playlists, subtitles or audio.
        // Every setting is mandatory; a removed/unsupported option fails closed.
        for (k, v) in [
            ("config", "no"),
            ("load-scripts", "no"),
            ("ytdl", "no"),
            ("access-references", "no"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("osc", "no"),
            ("input-cursor", "no"),
            ("window-dragging", "no"),
            ("sub-auto", "no"),
            ("audio-file-auto", "no"),
            ("cover-art-auto", "no"),
            ("autoload-files", "no"),
            ("terminal", "no"),
            ("msg-level", "all=error"),
            ("pause", "yes"),
            ("keep-open", "yes"),
            ("hwdec", "no"),
            ("sws-allow-zimg", "no"),
            ("demuxer", "lavf"),
            ("demuxer-lavf-format", format.lavf()),
            ("demuxer-lavf-o", "protocol_whitelist=file,enable_drefs=0"),
            ("save-position-on-quit", "no"),
        ] {
            s.opt(k, v)?
        }
        match output {
            Output::Window(window) => {
                let wid = window as u32;
                if wid == 0 {
                    return Err("invalid native player window");
                }
                s.opt("vo", "gpu")?;
                s.opt("wid", &wid.to_string())?;
            }
            #[cfg(test)]
            Output::Headless => {
                s.opt("vo", "null")?;
                s.opt("ao", "null")?;
            }
        }
        check(unsafe { (s.api.initialize)(s.ctx) })?;
        check(unsafe {
            (s.api.add_stream)(
                s.ctx,
                c"ipixlylocal".as_ptr(),
                (&mut *s.source as *mut Source).cast(),
                open_stream,
            )
        })?;
        s.cmd(&[c"loadfile", URI, c"replace"])?;
        Ok(s)
    }
    fn opt(&self, k: &str, v: &str) -> Result<()> {
        let k = CString::new(k).map_err(|_| "invalid option")?;
        let v = CString::new(v).map_err(|_| "invalid option")?;
        check(unsafe { (self.api.set_opt)(self.ctx, k.as_ptr(), v.as_ptr()) })
    }
    fn prop(&self, k: &CStr, v: &str) -> Result<()> {
        let v = CString::new(v).map_err(|_| "invalid value")?;
        check(unsafe { (self.api.set_prop)(self.ctx, k.as_ptr(), v.as_ptr()) })
    }
    fn cmd(&self, args: &[&CStr]) -> Result<()> {
        let argv = args
            .iter()
            .map(|a| a.as_ptr())
            .chain(Some(ptr::null()))
            .collect::<Vec<_>>();
        check(unsafe { (self.api.command)(self.ctx, argv.as_ptr()) })
    }
    fn num(&self, k: &CStr) -> Option<f64> {
        let mut val = 0f64;
        (unsafe { (self.api.get_prop)(self.ctx, k.as_ptr(), 5, (&mut val as *mut f64).cast()) }
            >= 0
            && val.is_finite())
        .then_some(val)
    }
    fn flag(&self, k: &CStr) -> Option<bool> {
        let mut val = 0i32;
        (unsafe { (self.api.get_prop)(self.ctx, k.as_ptr(), 3, (&mut val as *mut i32).cast()) }
            >= 0)
            .then_some(val != 0)
    }
    fn status(&self, out: &mut Status) -> Result<()> {
        for _ in 0..128 {
            let event = unsafe { (self.api.wait)(self.ctx, 0.) };
            let Some(e) = (unsafe { event.as_ref() }) else {
                return Err("native player disconnected");
            };
            match e.id {
                0 => break,
                1 => return Err("native player stopped"),
                7 => {
                    // END_FILE, even when keep-open is enabled
                    if e.error < 0 {
                        return Err("video decoding failed");
                    }
                    if let Some(end) = unsafe { e.data.cast::<EndFile>().as_ref() } {
                        if end.error < 0 || end.reason == 4 {
                            return Err("video decoding failed");
                        }
                        if end.reason == 0 {
                            out.ended = true;
                        }
                    }
                }
                8 => self.loaded.set(true), // FILE_LOADED is not a visible-frame guarantee
                _ => {}
            }
        }
        out.ready =
            self.loaded.get() && (!self.window_output || self.flag(c"vo-configured") == Some(true));
        out.position = self.num(c"time-pos");
        out.duration = self.num(c"duration");
        out.paused = self.flag(c"pause").unwrap_or(true);
        out.volume = self.num(c"volume");
        if self.flag(c"eof-reached") == Some(true) {
            out.ended = true
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Status {
    pub ready: bool,
    pub paused: bool,
    pub ended: bool,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub volume: Option<f64>,
    pub error: Option<&'static str>,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            ready: false,
            paused: true,
            ended: false,
            position: None,
            duration: None,
            volume: None,
            error: None,
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub(crate) enum Action {
    Play,
    Pause,
    Seek(f64),
    Volume(f64),
}
fn apply(instance: &Instance, action: Action, status: &mut Status) -> Result<()> {
    match action {
        Action::Play => {
            if status.ended {
                instance.cmd(&[c"seek", c"0", c"absolute+exact"])?;
                status.ended = false;
            }
            instance.prop(c"pause", "no")
        }
        Action::Pause => instance.prop(c"pause", "yes"),
        Action::Seek(s) => {
            let Some(d) = status.duration else {
                return Err("duration unavailable");
            };
            if !s.is_finite() || s < 0. || s > d.max(0.) {
                return Err("seek outside video");
            }
            let v = CString::new(s.to_string()).map_err(|_| "invalid seek")?;
            instance.cmd(&[c"seek", v.as_c_str(), c"absolute+exact"])?;
            status.ended = false;
            Ok(())
        }
        Action::Volume(v) => {
            if !v.is_finite() || !(0.0..=100.0).contains(&v) {
                return Err("invalid volume");
            }
            instance.prop(c"volume", &v.to_string())
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}
fn bound(parent: HWND, r: PhysicalRect) -> Result<()> {
    let mut client = RECT::default();
    unsafe { GetClientRect(parent, &mut client) }.map_err(|_| "player surface unavailable")?;
    if r.x < 0
        || r.y < 0
        || r.width < 1
        || r.height < 1
        || r.width > 8192
        || r.height > 8192
        || r.x.checked_add(r.width).is_none_or(|x| x > client.right)
        || r.y.checked_add(r.height).is_none_or(|y| y > client.bottom)
    {
        return Err("player outside viewer");
    }
    Ok(())
}
fn handle(n: usize) -> HWND {
    HWND(n as *mut c_void)
}
fn cleanup(app: AppHandle, child: usize, alive: Arc<AtomicBool>) {
    // Release gate only after HWND destroy on owning UI thread. If event loop is exiting
    // and task cannot be posted, no new instance can open; OS reclaims native resources.
    let _ = app.run_on_main_thread(move || {
        alive.store(false, Ordering::Release);
        let _ = unsafe { DestroyWindow(handle(child)) };
        ACTIVE.store(false, Ordering::Release);
    });
}
fn worker(
    app: AppHandle,
    child: usize,
    bundle: PathBuf,
    media: VerifiedVideo,
    rx: Receiver<Action>,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Status>>,
    alive: Arc<AtomicBool>,
    revoked: Revocation,
) {
    let mut state = Status::default();
    match Instance::start(&bundle, child, media, revoked.clone()) {
        Ok(instance) => {
            while !stop.load(Ordering::Acquire) && !revoked.revoked() {
                match rx.recv_timeout(Duration::from_millis(60)) {
                    Ok(action) => {
                        if let Err(e) = apply(&instance, action, &mut state) {
                            state.error = Some(e);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if let Err(e) = instance.status(&mut state) {
                    state.error = Some(e);
                    break;
                }
                if let Ok(mut s) = shared.lock() {
                    *s = state.clone();
                }
            }
            drop(instance); // mpv worker/stream stopped before child HWND destroy
        }
        Err(e) => state.error = Some(e),
    }
    state.ready = false;
    state.paused = true;
    if let Ok(mut s) = shared.lock() {
        *s = state;
    }
    cleanup(app, child, alive);
}

// !Send and !Sync: must live in thread_local RefCell<Option<PlayerHost>>, only called
// inside Tauri run_on_main_thread. Worker never crosses HWND ownership boundary
// except posting destruction by raw handle after mpv termination.

#[derive(Clone)]
pub(crate) struct PlayerControl {
    tx: SyncSender<Action>,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Status>>,
    alive: Arc<AtomicBool>,
}
impl PlayerControl {
    pub(crate) fn action(&self, a: Action) -> Result<()> {
        if self.stop.load(Ordering::Acquire) || !self.alive.load(Ordering::Acquire) {
            return Err("player closing");
        }
        match self.tx.try_send(a) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("player busy"),
            Err(TrySendError::Disconnected(_)) => Err("player unavailable"),
        }
    }
    pub(crate) fn status(&self) -> Result<Status> {
        self.shared
            .lock()
            .map(|s| s.clone())
            .map_err(|_| "player status unavailable")
    }
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}
/// Native surface is a main-thread-only capability; no lock or RefCell is held
/// while issuing asynchronous Win32 messages. Controls are independent of HWND.
pub(crate) struct PlayerSurface {
    parent: HWND,
    child: HWND,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    _main_thread: PhantomData<Rc<()>>,
}
impl PlayerSurface {
    pub(crate) fn resize_on_main(&self, r: PhysicalRect) -> Result<()> {
        if self.stop.load(Ordering::Acquire) || !self.alive.load(Ordering::Acquire) {
            return Err("player closing");
        }
        if let Err(e) = bound(self.parent, r) {
            self.hide_on_main();
            return Err(e);
        }
        unsafe {
            SetWindowPos(
                self.child,
                Some(HWND_TOP),
                r.x,
                r.y,
                r.width,
                r.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
            )
        }
        .map_err(|_| "player resize failed")
    }
    fn hide_on_main(&self) {
        if self.alive.load(Ordering::Acquire) {
            let _ = unsafe { ShowWindowAsync(self.child, SW_HIDE) };
        }
    }
}

pub(crate) struct PlayerHost {
    parent: HWND,
    child: HWND,
    tx: SyncSender<Action>,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Status>>,
    alive: Arc<AtomicBool>,
    _main_thread: PhantomData<Rc<()>>,
}
impl PlayerHost {
    pub(crate) fn open_on_main(
        window: &WebviewWindow,
        bundle: PathBuf,
        media: VerifiedVideo,
        r: PhysicalRect,
        revoked: Revocation,
    ) -> Result<Self> {
        if window.label() != "main" || revoked.revoked() {
            return Err("not the main viewer");
        }
        let parent = window.hwnd().map_err(|_| "no native window")?;
        bound(parent, r)?;
        if ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("another player is closing");
        }
        let child = match unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("STATIC"),
                PCWSTR::null(),
                WS_CHILD
                    | WS_CLIPSIBLINGS
                    | WS_DISABLED
                    | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(4), /* SS_BLACKRECT */
                r.x,
                r.y,
                r.width,
                r.height,
                Some(parent),
                None,
                None,
                None,
            )
        } {
            Ok(v) => v,
            Err(_) => {
                ACTIVE.store(false, Ordering::Release);
                return Err("native player window failed");
            }
        };
        if unsafe {
            SetWindowPos(
                child,
                Some(HWND_TOP),
                r.x,
                r.y,
                r.width,
                r.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
            )
        }
        .is_err()
        {
            let _ = unsafe { DestroyWindow(child) };
            ACTIVE.store(false, Ordering::Release);
            return Err("native surface failed");
        }
        let (tx, rx) = mpsc::sync_channel(8);
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Status::default()));
        let app = tauri::Manager::app_handle(window).clone();
        let alive = Arc::new(AtomicBool::new(true));
        let wa = alive.clone();
        let n = child.0 as usize;
        let ws = stop.clone();
        let st = shared.clone();
        if thread::Builder::new()
            .name("ipixly-native-player".into())
            .spawn(move || worker(app, n, bundle, media, rx, ws, st, wa, revoked))
            .is_err()
        {
            let _ = unsafe { DestroyWindow(child) };
            ACTIVE.store(false, Ordering::Release);
            return Err("player worker unavailable");
        }
        Ok(Self {
            parent,
            child,
            tx,
            stop,
            shared,
            alive,
            _main_thread: PhantomData,
        })
    }
    pub(crate) fn control(&self) -> PlayerControl {
        PlayerControl {
            tx: self.tx.clone(),
            stop: self.stop.clone(),
            shared: self.shared.clone(),
            alive: self.alive.clone(),
        }
    }
    pub(crate) fn surface(&self) -> PlayerSurface {
        PlayerSurface {
            parent: self.parent,
            child: self.child,
            stop: self.stop.clone(),
            alive: self.alive.clone(),
            _main_thread: PhantomData,
        }
    }
    pub(crate) fn stop_on_main(&self) {
        // Cancellation must happen first, before any window message.
        self.stop.store(true, Ordering::Release);
        self.surface().hide_on_main();
    }
}
impl Drop for PlayerHost {
    fn drop(&mut self) {
        self.stop_on_main();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Requires official verified installed decoder in target/release/native-decoder,
    /// plus checked-in tiny *synthetic* fixture. No Wry/Window/HWND, network or audio.
    /// Explicit opt-in only; never run as ordinary test suite.
    #[test]
    #[ignore = "requires the independently hash-pinned official libmpv binary"]
    fn pinned_hevc_custom_stream_headless() {
        let project = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let bundle = project
            .join("target")
            .join("release")
            .join("native-decoder");
        let fixture = project
            .join("app")
            .join("public")
            .join("codec-test")
            .join("hevc.mp4");
        assert!(decoder_present(&bundle), "verified pinned decoder required");
        assert!(
            fixture.metadata().unwrap().len() < 4 * 1024 * 1024,
            "only tiny synthetic fixture"
        );
        fn sha(p: &Path) -> String {
            Sha256::digest(std::fs::read(p).unwrap())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        }
        let before = sha(&fixture);
        let file = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&fixture)
            .unwrap();
        let media = VerifiedVideo::from_verified_file(file, Format::QuickTime, vec![]).unwrap();
        let player =
            Instance::start_impl(&bundle, Output::Headless, media, Revocation::default()).unwrap();
        let mut status = Status::default();
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < until {
            player.status(&mut status).unwrap();
            if status.ready
                && status.position.is_some()
                && player.num(c"video-params/w").is_some_and(|n| n > 0.)
                && player.num(c"video-params/h").is_some_and(|n| n > 0.)
            {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            status.ready && status.position.is_some(),
            "FILE_LOADED/position absent"
        );
        assert!(
            player.num(c"video-params/w").is_some_and(|n| n > 0.)
                && player.num(c"video-params/h").is_some_and(|n| n > 0.),
            "no decoded video parameters"
        );
        player.cmd(&[c"seek", c"0.30", c"absolute+exact"]).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < until {
            player.status(&mut status).unwrap();
            if status.position.is_some_and(|p| p >= 0.19) {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            status.position.is_some_and(|p| p >= 0.19),
            "seek did not advance"
        );
        assert!(
            player.source.opened.load(Ordering::Acquire),
            "custom stream did not remain active"
        );
        drop(player);
        assert_eq!(sha(&fixture), before, "fixture bytes changed");
    }
}

#[path="native_thumbnail.rs"] mod native_thumbnail;
pub(crate) use native_thumbnail::{ThumbnailDecoder, supports as thumbnail_supports, run_thumbnail_worker, primary_heif_available};
