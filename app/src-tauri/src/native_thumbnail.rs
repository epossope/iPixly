//! One-frame, local-only software render using the pinned bundled libmpv.
//! Decode in a dedicated short-lived executable process: a native assertion cannot abort the GUI.
use super::*;
#[path="native_heif.rs"] mod native_heif;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::time::Instant;
#[path="video_orientation.rs"] mod video_orientation;
const MAX_INPUT_PIXELS: i64 = 67_108_864;
const MAX_READ: u64 = 64 * 1024 * 1024;
const MAX_STILL: u64 = 32 * 1024 * 1024;
const MAX_SEEKS: u32 = 1024;
const MAX_PNG: usize = 8 * 1024 * 1024;
const MAX_FRAME_TIME: Duration = Duration::from_secs(4);
static FRAME_SLOT: Mutex<()> = Mutex::new(());
static HEIF_GRID_SLOT:Mutex<()>=Mutex::new(());
static HEIF_VIEWER_SLOT:Mutex<()>=Mutex::new(());

#[repr(C)]
struct RenderParam {
    kind: i32,
    data: *mut c_void,
}
type RenderCtx = *mut c_void;
struct RenderApi {
    create: unsafe extern "C" fn(*mut RenderCtx, Context, *const RenderParam) -> i32,
    update: unsafe extern "C" fn(RenderCtx) -> u64,
    render: unsafe extern "C" fn(RenderCtx, *const RenderParam) -> i32,
    free: unsafe extern "C" fn(RenderCtx),
}
impl RenderApi {
    fn load(api: &Api) -> Result<Self> {
        let handle = api._dll.handle;
        macro_rules! symbol {
            ($name:literal,$ty:ty) => {{
                let p = unsafe { GetProcAddress(handle, PCSTR(concat!($name, "\0").as_ptr())) }
                    .ok_or("software render ABI unavailable")?;
                unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(p) }
            }};
        }
        Ok(Self {
            create: symbol!(
                "mpv_render_context_create",
                unsafe extern "C" fn(*mut RenderCtx, Context, *const RenderParam) -> i32
            ),
            update: symbol!(
                "mpv_render_context_update",
                unsafe extern "C" fn(RenderCtx) -> u64
            ),
            render: symbol!(
                "mpv_render_context_render",
                unsafe extern "C" fn(RenderCtx, *const RenderParam) -> i32
            ),
            free: symbol!("mpv_render_context_free", unsafe extern "C" fn(RenderCtx)),
        })
    }
}
struct ReadState {
    file: File,
    read: u64,
    seeks: u32,
}
struct LimitedSource {
    inner: Mutex<ReadState>,
    len: i64,
    deadline: Instant,
    stop: Arc<AtomicBool>,
    opened: AtomicBool,
    cancelled: AtomicBool,
}
impl LimitedSource {
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
            || self.stop.load(Ordering::Acquire)
            || Instant::now() >= self.deadline
    }
}
unsafe extern "C" fn limited_read(cookie: *mut c_void, buf: *mut c_char, n: u64) -> i64 {
    let Some(s) = (unsafe { cookie.cast::<LimitedSource>().as_ref() }) else {
        return -1;
    };
    if buf.is_null() || s.stopped() {
        return -1;
    }
    let Ok(mut inner) = s.inner.lock() else {
        return -1;
    };
    let cap = MAX_READ.saturating_sub(inner.read).min(n).min(128 * 1024);
    if cap == 0 {
        return if n == 0 { 0 } else { -1 };
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(buf.cast::<u8>(), cap as usize) };
    match inner.file.read(slice) {
        Ok(n) => {
            inner.read += n as u64;
            n as i64
        }
        Err(_) => -1,
    }
}
unsafe extern "C" fn limited_seek(cookie: *mut c_void, off: i64) -> i64 {
    let Some(s) = (unsafe { cookie.cast::<LimitedSource>().as_ref() }) else {
        return -1;
    };
    if off < 0 || off > s.len || s.stopped() {
        return -1;
    }
    let Ok(mut inner) = s.inner.lock() else {
        return -1;
    };
    if inner.seeks >= MAX_SEEKS {
        return -1;
    }
    inner.seeks += 1;
    inner
        .file
        .seek(SeekFrom::Start(off as u64))
        .map_or(-1, |n| n as i64)
}
unsafe extern "C" fn limited_size(cookie: *mut c_void) -> i64 {
    let Some(s) = (unsafe { cookie.cast::<LimitedSource>().as_ref() }) else {
        return -1;
    };
    if s.stopped() { -1 } else { s.len }
}
unsafe extern "C" fn limited_close(cookie: *mut c_void) {
    if let Some(s) = unsafe { cookie.cast::<LimitedSource>().as_ref() } {
        s.opened.store(false, Ordering::Release);
    }
}
unsafe extern "C" fn limited_cancel(cookie: *mut c_void) {
    if let Some(s) = unsafe { cookie.cast::<LimitedSource>().as_ref() } {
        s.cancelled.store(true, Ordering::Release);
    }
}
unsafe extern "C" fn limited_open(
    data: *mut c_void,
    uri: *mut c_char,
    out: *mut StreamInfo,
) -> i32 {
    let Some(s) = (unsafe { data.cast::<LimitedSource>().as_ref() }) else {
        return -13;
    };
    if uri.is_null()
        || out.is_null()
        || unsafe { CStr::from_ptr(uri) } != URI
        || s.stopped()
        || s.opened.swap(true, Ordering::AcqRel)
    {
        return -13;
    }
    if s.inner
        .lock()
        .ok()
        .and_then(|mut i| i.file.seek(SeekFrom::Start(0)).ok())
        .is_none()
    {
        return -13;
    }
    unsafe {
        out.write(StreamInfo {
            cookie: data,
            read: Some(limited_read),
            seek: Some(limited_seek),
            size: Some(limited_size),
            close: Some(limited_close),
            cancel: Some(limited_cancel),
        })
    };
    0
}
fn local_format(file: &mut File, rel: &str) -> Option<&'static str> {
    let ext = Path::new(rel).extension()?.to_str()?.to_ascii_lowercase();
    let n = file.metadata().ok()?.len();
    if n < 8 || n > i64::MAX as u64 {
        return None;
    }
    if ext == "webm" {
        let mut b = [0; 4];
        file.seek(SeekFrom::Start(0)).ok()?;
        file.read_exact(&mut b).ok()?;
        return (b == [0x1a, 0x45, 0xdf, 0xa3]).then_some("matroska");
    }
    let still = matches!(ext.as_str(), "heic" | "heif" | "avif");
    if !still && !matches!(ext.as_str(), "mov" | "mp4" | "m4v") {
        return None;
    }
    if still && n > MAX_STILL {
        return None;
    }
    let (mut at, mut count, mut moov, mut meta, mut media, mut brand) =
        (0u64, 0, false, false, false, false);
    while at < n {
        count += 1;
        if count > 4096 {
            return None;
        }
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut b = [0; 8];
        file.read_exact(&mut b).ok()?;
        let sz = u32::from_be_bytes(b[..4].try_into().ok()?) as u64;
        let (len, head) = match sz {
            0 => (n - at, 8),
            1 => {
                let mut z = [0; 8];
                file.read_exact(&mut z).ok()?;
                (u64::from_be_bytes(z), 16)
            }
            _ => (sz, 8),
        };
        if len < head || at.checked_add(len)? > n {
            return None;
        }
        match &b[4..8] {
            b"moov" => moov = true,
            b"meta" => meta = true,
            b"mdat" | b"moof" => media = true,
            b"ftyp" if still && at == 0 && len >= head + 8 && len <= 4096 => {
                let mut data = vec![0; (len - head) as usize];
                file.read_exact(&mut data).ok()?;
                brand = data.chunks_exact(4).enumerate().any(|(i, b)| {
                    i != 1
                        && matches!(
                            b,
                            b"heic"
                                | b"heix"
                                | b"hevc"
                                | b"hevx"
                                | b"mif1"
                                | b"msf1"
                                | b"avif"
                                | b"avis"
                        )
                });
            }
            _ => {}
        }
        at += len;
    }
    if still {
        (brand && meta && media).then_some("mov")
    } else {
        (moov && media).then_some("mov")
    }
}
pub(crate) fn supports(rel: &str) -> bool {
    Path::new(rel)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "heic" | "heif" | "avif" | "mov" | "mp4" | "m4v" | "webm"
            )
        })
}
/// Held within one archive thumbnail worker, not Send or across Tauri/UI threads.
/// Loading hashes and locks the DLL once per batch.
struct SoftwareDecoder {
    api: Api,
    render: RenderApi,
    _not_send: PhantomData<Rc<()>>,
}
struct Frame<'a> {
    decoder: &'a SoftwareDecoder,
    ctx: Context,
    render_ctx: RenderCtx,
    source: Box<LimitedSource>,
}
impl Drop for Frame<'_> {
    fn drop(&mut self) {
        self.source.cancelled.store(true, Ordering::Release);
        unsafe {
            if !self.render_ctx.is_null() {
                (self.decoder.render.free)(self.render_ctx)
            };
            (self.decoder.api.destroy)(self.ctx)
        }
    }
}
impl Frame<'_> {
    fn opt(&self, k: &str, v: &str) -> Result<()> {
        let k = CString::new(k).map_err(|_| "invalid frame option")?;
        let v = CString::new(v).map_err(|_| "invalid frame value")?;
        check(unsafe { (self.decoder.api.set_opt)(self.ctx, k.as_ptr(), v.as_ptr()) })
    }
    fn prop_int(&self, k: &CStr) -> Option<i64> {
        let mut v = 0i64;
        (unsafe {
            (self.decoder.api.get_prop)(self.ctx, k.as_ptr(), 4, (&mut v as *mut i64).cast())
        } >= 0)
            .then_some(v)
    }
    fn events(&self) -> Result<()> {
        for _ in 0..64 {
            let e = unsafe { (self.decoder.api.wait)(self.ctx, 0.0).as_ref() }
                .ok_or("software decoder stopped")?;
            match e.id {
                0 => break,
                1 => return Err("software decoder stopped"),
                7 => {
                    if e.error < 0
                        || unsafe { e.data.cast::<EndFile>().as_ref() }
                            .is_some_and(|x| x.error < 0 || x.reason == 4)
                    {
                        return Err("software decoding failed");
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
impl SoftwareDecoder {
    pub(crate) fn new(bundle: &Path) -> Option<Self> {
        let api = Api::load(bundle).ok()?;
        let render = RenderApi::load(&api).ok()?;
        Some(Self {
            api,
            render,
            _not_send: PhantomData,
        })
    }
    /// Caller retains archive directory handles or verified USB temp owner. This function
    /// receives an exact ordinary already-open read-only file and never opens a source path.
    pub(crate) fn frame_png(
        &self,
        mut file: File,
        rel: &str,
        size: u32,
        stop: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Option<String> {
        if !matches!(size, 256 | 1600) || stop.load(Ordering::Acquire) || Instant::now() >= deadline
        {
            return None;
        }
        let deadline = deadline.min(Instant::now() + MAX_FRAME_TIME);
        let format = local_format(&mut file, rel)?;
        // The pinned libmpv software renderer ignores QuickTime display matrices.
        // Parse the held file; apply exactly one transform after software rendering.
        let mov=matches!(extension(rel)?,"mov"|"mp4"|"m4v");
        let orientation=if mov {video_orientation::mov_orientation(&mut file)?} else {video_orientation::Orientation::ID};
        let len = i64::try_from(file.metadata().ok()?.len()).ok()?;
        file.seek(SeekFrom::Start(0)).ok()?;
        let ctx = unsafe { (self.api.create)() };
        if ctx.is_null() {
            return None;
        }
        let mut f = Frame {
            decoder: self,
            ctx,
            render_ctx: ptr::null_mut(),
            source: Box::new(LimitedSource {
                inner: Mutex::new(ReadState {
                    file,
                    read: 0,
                    seeks: 0,
                }),
                len,
                deadline,
                stop,
                opened: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
            }),
        };
        for (k, v) in [
            ("config", "no"),
            ("load-scripts", "no"),
            ("ytdl", "no"),
            ("access-references", "no"),
            ("autoload-files", "no"),
            ("sub-auto", "no"),
            ("audio-file-auto", "no"),
            ("cover-art-auto", "no"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("input-cursor", "no"),
            ("window-dragging", "no"),
            ("osc", "no"),
            ("terminal", "no"),
            ("msg-level", "all=error"),
            ("vo", "libmpv"),
            ("ao", "null"),
            ("audio", "no"),
            ("pause", "yes"),
            ("keep-open", "yes"),
            ("hwdec", "no"),
            // Avoid zimg repack assertions in the pinned software renderer.
            ("sws-allow-zimg", "no"),
            ("save-position-on-quit", "no"),
            ("vd-lavc-threads", "2"),
            ("vd-lavc-o", "max_pixels=67108864"),
            ("demuxer-max-bytes", "8388608"),
            ("demuxer-max-back-bytes", "0"),
            ("cache", "no"),
            ("demuxer-readahead-secs", "0"),
            ("demuxer-lavf-probesize", "8388608"),
            ("demuxer-lavf-analyzeduration", "3"),
            ("demuxer", "lavf"),
            ("demuxer-lavf-format", format),
            ("demuxer-lavf-o", "protocol_whitelist=file,enable_drefs=0"),
        ] {
            f.opt(k, v).ok()?;
        }
        if mov{f.opt("video-rotate","no").ok()?;}
        check(unsafe { (self.api.initialize)(ctx) }).ok()?;
        let params = [
            RenderParam {
                kind: 1,
                data: c"sw".as_ptr().cast_mut().cast(),
            },
            RenderParam {
                kind: 0,
                data: ptr::null_mut(),
            },
        ];
        check(unsafe { (self.render.create)(&mut f.render_ctx, ctx, params.as_ptr()) }).ok()?;
        if f.render_ctx.is_null() {
            return None;
        }
        check(unsafe {
            (self.api.add_stream)(
                ctx,
                c"ifotolocal".as_ptr(),
                (&mut *f.source as *mut LimitedSource).cast(),
                limited_open,
            )
        })
        .ok()?;
        let command = [
            c"loadfile".as_ptr(),
            URI.as_ptr(),
            c"replace".as_ptr(),
            ptr::null(),
        ];
        check(unsafe { (self.api.command)(ctx, command.as_ptr()) }).ok()?;
        let mut update = false;
        while !f.source.stopped() {
            f.events().ok()?;
            update |= unsafe { (self.render.update)(f.render_ctx) } & 1 != 0;
            if update {
                if let (Some(w), Some(h)) =
                    (f.prop_int(c"video-params/w"), f.prop_int(c"video-params/h"))
                {
                    // libswscale handles source chroma alignment; destination dimensions below are even.
                    if w <= 0 || h <= 0 || w.checked_mul(h)? > MAX_INPUT_PIXELS {
                        return None;
                    }
                    let dw = f.prop_int(c"dwidth").filter(|n| *n > 0).unwrap_or(w);
                    let dh = f.prop_int(c"dheight").filter(|n| *n > 0).unwrap_or(h);
                    if dw > MAX_INPUT_PIXELS || dh > MAX_INPUT_PIXELS {
                        return None;
                    }
                    let (ow,oh)=aligned_dimensions(dw,dh,size)?;
                    let mut dims = [ow as i32, oh as i32];
                    let mut stride = (ow * 4).div_ceil(64) * 64;
                    let mut buf = vec![0u8; stride * oh + 64];
                    let aligned = (buf.as_mut_ptr() as usize + 63) & !63;
                    let params = [
                        RenderParam {
                            kind: 17,
                            data: dims.as_mut_ptr().cast(),
                        },
                        RenderParam {
                            kind: 18,
                            data: c"rgb0".as_ptr().cast_mut().cast(),
                        },
                        RenderParam {
                            kind: 19,
                            data: (&mut stride as *mut usize).cast(),
                        },
                        RenderParam {
                            kind: 20,
                            data: aligned as *mut c_void,
                        },
                        RenderParam {
                            kind: 0,
                            data: ptr::null_mut(),
                        },
                    ];
                    check(unsafe { (self.render.render)(f.render_ctx, params.as_ptr()) }).ok()?;
                    if f.source.stopped() {
                        return None;
                    }
                    let bytes =
                        unsafe { std::slice::from_raw_parts(aligned as *const u8, stride * oh) };
                    let mut rgb = Vec::with_capacity(ow * oh * 3);
                    for row in bytes.chunks_exact(stride) {
                        for p in row[..ow * 4].chunks_exact(4) {
                            rgb.extend_from_slice(&p[..3])
                        }
                    }
                    let (rgb,out_w,out_h)=orientation.apply_rgb(rgb,ow,oh)?;
                    let mut png = Vec::new();
                    {
                        let mut enc = png::Encoder::new(&mut png, out_w as u32, out_h as u32);
                        enc.set_color(png::ColorType::Rgb);
                        enc.set_depth(png::BitDepth::Eight);
                        let mut writer = enc.write_header().ok()?;
                        writer.write_image_data(&rgb).ok()?;
                        writer.finish().ok()?;
                    }
                    if f.source.stopped() || png.len() > MAX_PNG {
                        return None;
                    }
                    return Some(format!("data:image/png;base64,{}", STANDARD.encode(png)));
                }
            }
            thread::sleep(Duration::from_millis(12));
        }
        None
    }
}
/// Scale both axes to the largest even dimensions within the requested bound.
/// An odd display aspect must never feed an odd destination into libmpv repack.
fn aligned_dimensions(dw:i64,dh:i64,size:u32)->Option<(usize,usize)>{
    if dw<=0||dh<=0||dw>MAX_INPUT_PIXELS||dh>MAX_INPUT_PIXELS||!matches!(size,256|1600){return None}
    let scale=(size as f64/dw.max(dh) as f64).min(1.0);
    let align=|n:i64| (((n as f64*scale).round() as usize).clamp(2,size as usize))&!1usize;
    Some((align(dw),align(dh)))
}
fn extension(rel:&str)->Option<&'static str>{
    let ext=Path::new(rel).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str(){"heic"=>Some("heic"),"heif"=>Some("heif"),"avif"=>Some("avif"),"mov"=>Some("mov"),"mp4"=>Some("mp4"),"m4v"=>Some("m4v"),"webm"=>Some("webm"),_=>None}
}
const DATA_PREFIX:&str="data:image/png;base64,";
const MAX_WIRE:usize=DATA_PREFIX.len()+((MAX_PNG+2)/3)*4;
fn validate_output(data:Vec<u8>,size:u32)->Option<String>{
    if data.len()>MAX_WIRE{return None}
    let text=String::from_utf8(data).ok()?;
    let png=STANDARD.decode(text.strip_prefix(DATA_PREFIX)?).ok()?;
    if png.len()>MAX_PNG||png.get(..8)?!=b"\x89PNG\r\n\x1a\n"||png.get(8..12)?!=[0,0,0,13]||png.get(12..16)?!=b"IHDR"||!png.ends_with(b"IEND\xaeB\x60\x82"){return None}
    let w=u32::from_be_bytes(png.get(16..20)?.try_into().ok()?);
    let h=u32::from_be_bytes(png.get(20..24)?.try_into().ok()?);
    if w==0||h==0||w>size||h>size||(w&1)!=0||(h&1)!=0{return None}
    Some(text)
}
fn bundle_for_exe(exe:&Path)->Option<PathBuf>{Some(exe.parent()?.join("native-decoder"))}
fn heif_bundle_for_exe(exe:&Path)->Option<PathBuf>{Some(exe.parent()?.join("native-heif"))}
pub(crate) fn primary_heif_available(rel:&str)->bool{
    extension(rel).is_some_and(native_heif::supports)&&std::env::current_exe().ok().and_then(|p|p.canonicalize().ok()).and_then(|p|heif_bundle_for_exe(&p)).is_some_and(|p|native_heif::available(&p))
}
/// GUI-side broker has no libmpv API handles; only the worker loads the DLL.
pub(crate) struct ThumbnailDecoder{exe:PathBuf}
impl ThumbnailDecoder {
    pub(crate) fn new(bundle:&Path)->Option<Self>{
        let exe=std::env::current_exe().ok()?.canonicalize().ok()?;
        let fixed=bundle_for_exe(&exe)?;
        let exact=bundle==fixed||bundle.canonicalize().ok().is_some_and(|p|fixed.canonicalize().ok()==Some(p));
        let heif=heif_bundle_for_exe(&exe).is_some_and(|p|native_heif::available(&p));
        if !exact||!super::decoder_present(&fixed)&&!heif{return None}
        Some(Self{exe})
    }
    pub(crate) fn frame_png(&self,file:File,rel:&str,size:u32,stop:Arc<AtomicBool>,deadline:Instant)->Option<String>{
        use std::{process::{Command,Stdio},os::windows::process::CommandExt,io::Read};
        let ext=extension(rel)?;
        let slot=if primary_heif_available(rel){if size==1600{&HEIF_VIEWER_SLOT}else{&HEIF_GRID_SLOT}}else{&FRAME_SLOT};
        let _one=slot.try_lock().ok()?;
        if !matches!(size,256|1600)||stop.load(Ordering::Acquire)||Instant::now()>=deadline{return None}
        let deadline=deadline.min(Instant::now()+Duration::from_secs(6));
        let mut child=Command::new(&self.exe).arg("--thumbnail-worker").arg(ext).arg(size.to_string())
            .stdin(Stdio::from(file)).stdout(Stdio::piped()).stderr(Stdio::null())
            .creation_flags(0x0800_0000).spawn().ok()?; // CREATE_NO_WINDOW, no shell
        let Some(out)=child.stdout.take() else{let _=child.kill();let _=child.wait();return None};
        let (tx,rx)=std::sync::mpsc::sync_channel(1);
        // Always drain the bounded pipe concurrently with the child. The GUI
        // never blocks on a crashed or stuck decoder's output.
        if thread::Builder::new().name("ipixly-thumbnail-output".into()).spawn(move||{
            let mut bytes=Vec::new();let result=out.take((MAX_WIRE+1) as u64).read_to_end(&mut bytes);
            let _=tx.send(result.ok().map(|_|bytes));
        }).is_err(){let _=child.kill();let _=child.wait();return None}
        loop{
            if stop.load(Ordering::Acquire)||Instant::now()>=deadline{let _=child.kill();let _=child.wait();return None}
            match child.try_wait(){
                Ok(Some(status))=>{if !status.success(){return None}break}
                Ok(None)=>thread::sleep(Duration::from_millis(12)),
                Err(_)=>{let _=child.kill();let _=child.wait();return None}
            }
        }
        let remaining=deadline.saturating_duration_since(Instant::now());
        let bytes=rx.recv_timeout(remaining.min(Duration::from_millis(500))).ok()??;
        if stop.load(Ordering::Acquire){return None}
        validate_output(bytes,size)
    }
}
/// Earliest CLI branch, before Tauri, settings, archive, receiver, or UI.
/// A seekable inherited file is the sole input; no source path or DLL override.
pub(crate) fn run_thumbnail_worker(args:&[std::ffi::OsString])->i32{
    use std::{io::Write,os::windows::io::FromRawHandle};
    #[link(name="kernel32")] unsafe extern "system"{fn GetStdHandle(kind:u32)->*mut c_void;fn SetErrorMode(mode:u32)->u32;}
    // Child only: never show a native crash dialog on top of the GUI.
    unsafe{SetErrorMode(0x0001|0x0002);}
    let result=(||->Option<()>{
        if args.len()!=2{return None}
        let ext=args[0].to_str()?;
        if !matches!(ext,"heic"|"heif"|"avif"|"mov"|"mp4"|"m4v"|"webm"){return None}
        let size=match args[1].to_str()?{"256"=>256,"1600"=>1600,_=>return None};
        let h=unsafe{GetStdHandle(-10i32 as u32)};
        if h.is_null()||h as isize == -1{return None}
        let file=unsafe{File::from_raw_handle(h)};
        let metadata=file.metadata().ok()?;
        if !metadata.is_file()||metadata.len()==0{return None}
        let exe=std::env::current_exe().ok()?.canonicalize().ok()?;
        let heif=heif_bundle_for_exe(&exe)?;
        let frame=if native_heif::supports(ext)&&native_heif::available(&heif){
            native_heif::frame_png(&heif,file,size)?
        }else{
            let rel=format!("selected.{ext}");
            // libmpv may show the first coded tile of a derived HEIF grid.
            // Only an exact direct, untransformed single item is permissible.
            if !crate::archive_preview::software_still_safe(file.try_clone().ok()?,&rel){return None}
            let decoder=SoftwareDecoder::new(&bundle_for_exe(&exe)?)?;
            decoder.frame_png(file,&rel,size,Arc::new(AtomicBool::new(false)),Instant::now()+MAX_FRAME_TIME)?
        };
        if frame.len()>MAX_WIRE{return None}
        let mut out=std::io::stdout().lock();
        out.write_all(frame.as_bytes()).ok()?;out.flush().ok()?;
        Some(())
    })();
    if result.is_some(){0}else{1}
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn odd_scaled_aspects_are_even_and_bounded(){
        for (w,h) in [(1920,1080),(4032,3024),(1000,997),(997,1000),(1,1000),(1000,1),(127,73)] {
            for size in [256,1600] {
                let (x,y)=aligned_dimensions(w,h,size).unwrap();
                assert!(x>=2&&y>=2&&x%2==0&&y%2==0&&x<=size as usize&&y<=size as usize);
            }
        }
        assert!(aligned_dimensions(0,20,256).is_none());
        assert!(aligned_dimensions(20,20,255).is_none());
    }
    #[test]
    fn disguised_playlist_rejected() {
        let mut f = tempfile::tempfile().unwrap();
        use std::io::Write;
        f.write_all(b"#EXTM3U\nhttps://example.invalid/test")
            .unwrap();
        assert!(local_format(&mut f, "test.mov").is_none());
        assert!(local_format(&mut f, "test.heic").is_none());
    }
    #[test]
    fn bounded_read_deadline_and_seek() {
        let f = tempfile::tempfile().unwrap();
        f.set_len(32).unwrap();
        let mut s = LimitedSource {
            inner: Mutex::new(ReadState {
                file: f,
                read: MAX_READ,
                seeks: MAX_SEEKS,
            }),
            len: 32,
            deadline: Instant::now() + Duration::from_secs(1),
            stop: Arc::new(AtomicBool::new(false)),
            opened: AtomicBool::new(true),
            cancelled: AtomicBool::new(false),
        };
        let p = (&mut s as *mut LimitedSource).cast();
        let mut b = [0u8; 4];
        assert_eq!(unsafe { limited_read(p, b.as_mut_ptr().cast(), 4) }, -1);
        assert_eq!(unsafe { limited_seek(p, 0) }, -1);
        assert_eq!(unsafe { limited_seek(p, 33) }, -1);
    }
    #[test]
    #[ignore = "requires pinned bundled libmpv DLL in native-decoder resource directory; synthetic fixtures only"]
    fn native_bundled_hevc_avc_heic_frame() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let bundle = root.join("target/release/native-decoder");
        let fixture = root.join("app/public/codec-test");
        let decoder = SoftwareDecoder::new(&bundle).expect("verified native decoder");
        for path in [
            fixture.join("h264.mp4"),
            fixture.join("hevc.mp4"),
            fixture.join("still-synthetic.heic"),
        ] {
            let before = std::fs::read(&path).unwrap();
            let src = File::open(&path).unwrap();
            let png = decoder
                .frame_png(
                    src,
                    path.file_name().unwrap().to_str().unwrap(),
                    256,
                    Arc::new(AtomicBool::new(false)),
                    Instant::now() + Duration::from_secs(6),
                )
                .expect("decoded real frame");
            let png = STANDARD
                .decode(png.strip_prefix("data:image/png;base64,").unwrap())
                .unwrap();
            assert!(&png[..8] == b"\x89PNG\r\n\x1a\n");
            assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 128);
            assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 72);
            assert!(png.len() > 100);
            assert_eq!(std::fs::read(path).unwrap(), before);
        }
    }
}
