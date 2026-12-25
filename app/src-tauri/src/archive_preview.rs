//! Read-only thumbnails for exact catalog resources in the active archive.
use crate::{recovery_commands::checked_handle, state::AppState};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle,Manager,State};

#[derive(Deserialize)]
pub struct PreviewEntry {
    asset_id: i64,
    rel_path: String,
    browse_session: Option<u64>,
}

/// Exact, read-only authorization for either a catalog resource or a row of the
/// current ephemeral folder listing. No path-only authority, no fake SHA.
pub(crate) struct MediaGrant {
    pub(crate) rel: String,
    pub(crate) size: u64,
    pub(crate) sha: Option<String>,
    pub(crate) browse_identity: Option<(u64,i64)>,
    pub(crate) modified: Option<std::time::SystemTime>,
    pub(crate) browse_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
impl MediaGrant {
    pub(crate) fn cancelled(&self)->bool {
        self.browse_cancel.as_ref().is_some_and(|c|c.load(std::sync::atomic::Ordering::Acquire))
    }
    pub(crate) fn open(&self,root:&Path)->Option<(PathBuf,Vec<File>)>{
        if self.cancelled(){return None}
        let (path,holds)=if self.browse_identity.is_some(){
            crate::folder_browse::checked_browse_path(root,&self.rel)?
        }else{safe_media_path(root,&self.rel)?};
        let meta=holds.last()?.metadata().ok()?;
        if meta.len()!=self.size||self.modified.is_some_and(|m|meta.modified().ok()!=Some(m))||self.cancelled(){return None}
        Some((path,holds))
    }
}
pub(crate) fn authorize_media(a:&crate::state::Archive,id:i64,rel:&str,browse_session:Option<u64>)->Option<MediaGrant>{
    if id<0{
        if browse_session!=Some(a.browse.session){return None}
        let row=a.browse.lookup(id,rel)?;
        // A row with unknown modification time is not a stable preview grant.
        let modified=row.modified?;
        Some(MediaGrant{rel:row.rel,size:row.size,sha:None,browse_identity:Some((a.browse.session,id)),modified:Some(modified),browse_cancel:Some(a.browse.cancel_flag())})
    }else{
        if id==0||browse_session.is_some(){return None}
        let r=a.catalog.resources_of_asset(id).ok()?.into_iter().find(|r|r.rel_path==rel)?;
        Some(MediaGrant{rel:r.rel_path,size:r.size,sha:Some(r.sha256),browse_identity:None,modified:None,browse_cancel:None})
    }
}
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
// Full-screen user requests cannot be starved by scrolling-grid batches.
static VIEWER_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
const THUMB_CACHE_BYTES:usize=32*1024*1024;
const THUMB_CACHE_ITEMS:usize=512;
#[derive(PartialEq,Eq,Clone)]
struct ThumbKey { root:PathBuf, rel:String, sha:String, size:u32, modified:std::time::SystemTime }
#[derive(Default)]
struct ThumbCache { items:std::collections::VecDeque<(ThumbKey,String)>, bytes:usize, active_root:Option<PathBuf> }
impl ThumbCache {
    fn activate(&mut self,root:&Path){
        if self.active_root.as_deref()!=Some(root){
            self.items.clear();self.bytes=0;self.active_root=Some(root.to_owned());
        }
    }
    fn get(&mut self,key:&ThumbKey)->Option<String>{
        if self.active_root.as_ref()!=Some(&key.root){return None}
        let i=self.items.iter().position(|(k,_)|k==key)?;
        let entry=self.items.remove(i)?;
        let data=entry.1.clone();self.items.push_back(entry);Some(data)
    }
    fn put(&mut self,key:ThumbKey,data:String){
        if self.active_root.as_ref()!=Some(&key.root)||data.len()>THUMB_CACHE_BYTES{return}
        if let Some(i)=self.items.iter().position(|(k,_)|k==&key){
            if let Some((_,old))=self.items.remove(i){self.bytes=self.bytes.saturating_sub(old.len())}
        }
        while self.items.len()>=THUMB_CACHE_ITEMS||self.bytes.saturating_add(data.len())>THUMB_CACHE_BYTES{
            let Some((_,old))=self.items.pop_front()else{return};
            self.bytes=self.bytes.saturating_sub(old.len());
        }
        self.bytes+=data.len();self.items.push_back((key,data));
    }
}
static THUMB_CACHE:std::sync::LazyLock<Mutex<ThumbCache>>=std::sync::LazyLock::new(||Mutex::new(ThumbCache::default()));

pub(crate) fn safe_media_path(root: &Path, rel: &str) -> Option<(PathBuf, Vec<File>)> {
    if !crate::folder_browse::within_archive_scope(root,rel){return None}
    let parts: Vec<_> = rel.split('/').collect();
    if parts.len() < 2 || parts[0] != "imported" || parts.len() > 64 {
        return None;
    }
    let mut path = root.to_path_buf();
    let mut holds = vec![checked_handle(root, true).ok()?];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty()
            || *p == "."
            || *p == ".."
            || p.contains(['\\', ':'])
            || p.ends_with(['.', ' '])
            || p.eq_ignore_ascii_case(".ifoto")
            || p.eq_ignore_ascii_case(".ifoto-staging")
            || p.chars().any(char::is_control)
        {
            return None;
        }
        path.push(p);
        holds.push(checked_handle(&path, i + 1 < parts.len()).ok()?);
    }
    if !crate::state::is_media(&path) {
        return None;
    }
    Some((path, holds))
}
/// Inspect a catalog resource under held non-reparse, non-writable handles.
/// Verify its existing SHA before recording either an identity or no-ID marker.
pub(crate) fn index_live_resource(root:&Path,catalog:&ifoto_core::catalog::Catalog,r:&ifoto_core::catalog::Resource,stop:&std::sync::atomic::AtomicBool)->Result<bool,String>{
    use sha2::{Digest,Sha256};
    use std::{io::Read,sync::atomic::Ordering};
    if stop.load(Ordering::Acquire){return Err("Archive closed".into())}
    if r.size>256*1024*1024{return Err("Resource exceeds metadata inspection limit".into())}
    let (path,mut holds)=safe_media_path(root,&r.rel_path).ok_or("Resource unavailable")?;
    let file=holds.last_mut().ok_or("Resource unavailable")?;
    if file.metadata().map_err(|_|"Resource unavailable")?.len()!=r.size{return Err("Resource changed".into())}
    let identity=crate::live_identity::identify(&path,Path::new(&r.rel_path));
    let mut hash=Sha256::new();let mut buf=[0u8;128*1024];let mut size=0u64;
    loop{
        if stop.load(Ordering::Acquire){return Err("Archive closed".into())}
        let n=file.read(&mut buf).map_err(|_|"Resource unavailable")?;if n==0{break}
        size+=n as u64;if size>r.size{return Err("Resource changed".into())}
        hash.update(&buf[..n]);
    }
    let got:String=hash.finalize().iter().map(|b|format!("{b:02x}")).collect();
    if size!=r.size||got!=r.sha256{return Err("Resource changed".into())}
    catalog.record_live_identity(&r.sha256,identity.as_ref().map(|(role,key)|(*role,key.as_str()))).map_err(|e|e.to_string())?;
    Ok(identity.is_some())
}
/// Local explicit photo viewer fallback for ordinary browser-supported images.
pub(crate) fn still_needs_orientation(rel:&str)->bool{Path::new(rel).extension().and_then(|s|s.to_str()).is_some_and(|ext|matches!(ext.to_ascii_lowercase().as_str(),"heic"|"heif"|"avif"))}
/// Software render is not an authoritative HEIF orientation provider. Refuse
/// it for any explicit transform or EXIF item when the oriented providers
/// fail. Scan only complete metadata boxes, and treat unknown as unsafe.
fn heif_untransformed(bytes:&[u8])->bool{
    fn payload<'a>(mut data:&'a [u8],kind:&[u8;4])->Option<&'a [u8]>{
        while data.len()>=8{
            let n=u32::from_be_bytes(data[..4].try_into().ok()?) as usize;
            let (n,head)=if n==1{(usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?,16)}else if n==0{(data.len(),8)}else{(n,8)};
            if n<head||n>data.len(){return None}if &data[4..8]==kind{return Some(&data[head..n])}data=&data[n..];
        }None
    }
    let Some(meta)=payload(bytes,b"meta")else{return false};let Some(meta)=meta.get(4..)else{return false};
    let Some(iprp)=payload(meta,b"iprp")else{return false};let Some(mut props)=payload(iprp,b"ipco")else{return false};
    if meta.windows(4).any(|w|w==b"Exif"){return false}
    while !props.is_empty(){
        if props.len()<8{return false}
        let n=u32::from_be_bytes(props[..4].try_into().unwrap()) as usize;
        if n<8||n>props.len(){return false}
        match &props[4..8]{b"imir"=>return false,b"irot" if n!=9||props[8]!=0=>return false,_=>{}}
        props=&props[n..];
    }true
}
fn software_still_safe(mut file:File,rel:&str)->bool{
    use std::io::{Read,Seek,SeekFrom};
    if !still_needs_orientation(rel){return true}
    let mut prefix=Vec::new();
    if file.seek(SeekFrom::Start(0)).is_err()||file.take(256*1024).read_to_end(&mut prefix).is_err(){return false}
    heif_untransformed(&prefix)
}
/// Held file only, bounded bytes and pixel dimensions; no gallery-wide reads.
fn browser_photo(mut file:File,rel:&str)->Option<String>{
    use std::io::{Read,Seek,SeekFrom};
    const MAX:u64=12*1024*1024;
    let length=file.metadata().ok()?.len();
    if length==0||length>MAX{return None}
    let ext=Path::new(rel).extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(),"jpg"|"jpeg"|"png"){return None}
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes=Vec::with_capacity(length as usize);
    file.take(MAX+1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64!=length{return None}
    let (mime,(w,h))=if ext=="png"{
        if bytes.get(..8)?!=b"\x89PNG\r\n\x1a\n"||bytes.get(12..16)?!=b"IHDR"{return None}
        ("image/png",(u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?),u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?)))
    }else{
        ("image/jpeg",jpeg_dimensions(&bytes)?)
    };
    if w==0||h==0||u64::from(w)*u64::from(h)>40_000_000||w>16_384||h>16_384{return None}
    Some(format!("data:{mime};base64,{}",STANDARD.encode(bytes)))
}
fn jpeg_dimensions(bytes:&[u8])->Option<(u32,u32)>{
    if bytes.get(..2)?!=b"\xff\xd8"{return None}
    let mut i=2usize;
    while i<bytes.len(){
        if *bytes.get(i)?!=0xff{return None}
        while bytes.get(i)==Some(&0xff){i+=1}
        let marker=*bytes.get(i)?;i+=1;
        if marker==0xda||marker==0xd9{return None}
        if marker==0x01||(0xd0..=0xd7).contains(&marker){continue}
        let n=u16::from_be_bytes(bytes.get(i..i+2)?.try_into().ok()?) as usize;
        if n<2||i.checked_add(n)?>bytes.len(){return None}
        if matches!(marker,0xc0|0xc1|0xc2|0xc3|0xc5|0xc6|0xc7|0xc9|0xca|0xcb|0xcd|0xce|0xcf){
            if n<8{return None}
            let h=u16::from_be_bytes(bytes.get(i+3..i+5)?.try_into().ok()?) as u32;
            let w=u16::from_be_bytes(bytes.get(i+5..i+7)?.try_into().ok()?) as u32;
            return Some((w,h))
        }
        i+=n;
    }
    None
}
/// A PNG thumbnail can be rendered without the Windows Shell provider,
/// which sometimes has no thumbnail for iPhone screenshots. Decode only
/// bounded verified held bytes; never cache/send the full original to grid.
fn held_png_thumbnail(mut file:File,rel:&str)->Option<String>{
    use std::io::{Read,Seek,SeekFrom};
    if !Path::new(rel).extension()?.to_str()?.eq_ignore_ascii_case("png"){return None}
    const MAX_BYTES:u64=12*1024*1024;const MAX_PIXELS:u64=16_000_000;
    let len=file.metadata().ok()?.len();if len<24||len>MAX_BYTES{return None}
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut data=Vec::new();file.take(MAX_BYTES+1).read_to_end(&mut data).ok()?;if data.len() as u64!=len{return None}
    let mut d=png::Decoder::new(std::io::Cursor::new(data));
    d.set_transformations(png::Transformations::EXPAND|png::Transformations::STRIP_16);
    d.set_limits(png::Limits{bytes:80*1024*1024});
    let mut r=d.read_info().ok()?;let (w,h)=(r.info().width,r.info().height);
    if w==0||h==0||u64::from(w)*u64::from(h)>MAX_PIXELS{return None}
    let len=r.output_buffer_size()?;if len>64_000_000{return None}
    let mut pixels=vec![0;len];let info=r.next_frame(&mut pixels).ok()?;
    let channels=match info.color_type{png::ColorType::Grayscale=>1,png::ColorType::GrayscaleAlpha=>2,png::ColorType::Rgb=>3,png::ColorType::Rgba=>4,_=>return None};
    let (w,h)=(info.width as usize,info.height as usize);let max=w.max(h);let tw=if max>256{(w*256/max).max(1)}else{w};let th=if max>256{(h*256/max).max(1)}else{h};
    let mut thumb=Vec::with_capacity(tw*th*channels);
    for y in 0..th{for x in 0..tw{let i=((y*h/th)*w+x*w/tw)*channels;thumb.extend_from_slice(pixels.get(i..i+channels)?)}}
    let mut output=Vec::new();{
        let mut encoder=png::Encoder::new(&mut output,tw as u32,th as u32);encoder.set_color(info.color_type);
        let mut writer=encoder.write_header().ok()?;writer.write_image_data(&thumb).ok()?;writer.finish().ok()?;
    }
    Some(format!("data:image/png;base64,{}",STANDARD.encode(output)))
}
#[cfg(windows)]
pub(crate) fn native_image(path: &Path, size: u32) -> Option<String> {
    use std::{mem::size_of, os::windows::ffi::OsStrExt};
    use windows::{
        Win32::{
            Foundation::SIZE,
            Graphics::Gdi::{
                BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
                DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
            },
            System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IBindCtx},
            UI::Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
            },
        },
        core::PCWSTR,
    };
    if !matches!(size, 256 | 1600) {
        return None;
    }
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    struct Bitmap(HBITMAP);
    impl Drop for Bitmap {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }
    struct Dc(HDC);
    impl Drop for Dc {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let _com = Com;
        // Some Shell thumbnail providers cannot parse the extended DOS prefix.
        // Use a normal short DOS spelling only when it resolves to the already
        // validated exact held path; never turn UNC into a new authority.
        let dos=path.to_str().and_then(|p|p.strip_prefix(r"\\?\")).filter(|p|p.as_bytes().get(1)==Some(&b':')&&p.encode_utf16().count()<260).map(PathBuf::from).filter(|p|p.canonicalize().ok().as_deref()==Some(path));
        let shell_path=dos.as_deref().unwrap_or(path);
        let wide: Vec<u16> = shell_path.as_os_str().encode_wide().chain(Some(0)).collect();
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>).ok()?;
        let bitmap = Bitmap(
            factory
                .GetImage(
                    SIZE {
                        cx: size as i32,
                        cy: size as i32,
                    },
                    SIIGBF_THUMBNAILONLY,
                )
                .ok()?,
        );
        let mut bm = BITMAP::default();
        if GetObjectW(
            bitmap.0.into(),
            size_of::<BITMAP>() as i32,
            Some((&mut bm as *mut BITMAP).cast()),
        ) == 0
        {
            return None;
        }
        let (w, h) = (
            u32::try_from(bm.bmWidth).ok()?,
            u32::try_from(bm.bmHeight).ok()?,
        );
        if w == 0 || h == 0 || w > size || h > size {
            return None;
        }
        let dc = Dc(CreateCompatibleDC(None));
        if dc.0.is_invalid() {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        if GetDIBits(
            dc.0,
            bitmap.0,
            0,
            h,
            Some(rgba.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        ) != h as i32
        {
            return None;
        }
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for p in rgba.chunks_exact(4) {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().ok()?;
            writer.write_image_data(&rgb).ok()?;
            writer.finish().ok()?;
        }
        if out.len() > 8 * 1024 * 1024 {
            return None;
        }
        Some(format!("data:image/png;base64,{}", STANDARD.encode(out)))
    }
}
#[cfg(not(windows))]
pub(crate) fn native_image(_path: &Path, _size: u32) -> Option<String> {
    None
}
#[cfg(windows)]
fn decoder_bundle(app:&AppHandle)->Option<PathBuf>{
    Some(app.path().resource_dir().ok()?.join("native-decoder"))
}
/// Uses only an already downloaded, explicitly authorized temporary original.
/// Caller must retain the NamedTempFile owner and current request cancellation flag.
#[cfg(windows)]
pub(crate) fn usb_bundled_preview(app:&AppHandle,staged:&tempfile::NamedTempFile,rel:&str,cancel:std::sync::Arc<std::sync::atomic::AtomicBool>)->Option<String>{
    use std::os::windows::io::{AsRawHandle,FromRawHandle};
    use windows::Win32::{Foundation::{HANDLE,GENERIC_READ},Storage::FileSystem::{ReOpenFile,FILE_SHARE_READ,FILE_SHARE_WRITE,FILE_SHARE_DELETE,FILE_FLAGS_AND_ATTRIBUTES}};
    if !crate::native_player::thumbnail_supports(rel){return None}
    let _permit=SLOTS.try_acquire().ok()?;
    // Existing exact temporary handle, read-only access (not reopening its filename).
    let h=unsafe{ReOpenFile(HANDLE(staged.as_file().as_raw_handle()),GENERIC_READ.0,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,FILE_FLAGS_AND_ATTRIBUTES(0))}.ok()?;
    let file=unsafe{File::from_raw_handle(h.0)};
    if !software_still_safe(file.try_clone().ok()?,rel){return None}
    if file.metadata().ok()?.len()!=staged.as_file().metadata().ok()?.len(){return None}
    let decoder=crate::native_player::ThumbnailDecoder::new(&decoder_bundle(app)?)?;
    decoder.frame_png(file,rel,1600,cancel,std::time::Instant::now()+std::time::Duration::from_secs(6))
}
/// Optional fallback from an already verified USB temporary original.
pub(crate) fn usb_native_preview(path: &Path) -> Option<String> {
    let _permit = SLOTS.try_acquire().ok()?;
    native_image(path, 1600)
}
#[tauri::command]
pub async fn archive_thumbnails(
    app:AppHandle,
    state: State<'_, Mutex<AppState>>,
    archive_path: String,
    entries: Vec<PreviewEntry>,
    size: u32,
) -> Result<Vec<Option<String>>, String> {
    if !matches!(size, 256 | 1600)
        || entries.is_empty()
        || entries.len() > 8
        || (size == 1600 && entries.len() != 1)
    {
        return Err("Недопустимый пакет миниатюр".into());
    }
    let (root, archive_meta, allowed, stop, browse_session) = {
        let g = state.lock().map_err(|_| "Архив недоступен")?;
        let a = g.archive.as_ref().ok_or("Откройте архив")?;
        if a.root.to_string_lossy() != archive_path {
            return Err("Активный архив изменён".into());
        }
        let allowed = entries
            .into_iter()
            .map(|e| authorize_media(a,e.asset_id,&e.rel_path,e.browse_session))
            .collect::<Vec<_>>();
        let stop=g.importer.as_ref().ok_or("Archive unavailable")?.stop.clone();
        (a.root.clone(),a.meta.clone(), allowed,stop,a.browse.session)
    };
    if let Ok(mut cache)=THUMB_CACHE.lock(){cache.activate(&root);}
    let permit = if size==1600 {
        tokio::time::timeout(std::time::Duration::from_secs(15),VIEWER_SLOT.acquire()).await.map_err(|_|"Предпросмотр занят")?.map_err(|_|"Предпросмотр недоступен")?
    }else{tokio::time::timeout(std::time::Duration::from_secs(3),SLOTS.acquire()).await.map_err(|_|"Миниатюры заняты, повторите")?.map_err(|_|"Миниатюры недоступны")?};
    let bundle=decoder_bundle(&app);
    let task = tauri::async_runtime::spawn_blocking(move || {
        // Keep a lightweight broker for this batch; native decoding runs only in a child.
        let mut decoder:Option<Option<crate::native_player::ThumbnailDecoder>>=None;
        let _permit = permit;
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(25);
        allowed
            .into_iter()
            .map(|entry| {
                use std::sync::atomic::Ordering;
                if stop.load(Ordering::Acquire)||std::time::Instant::now()>=deadline{return None}
                let grant = entry?;
                let (p, holds) = grant.open(&root)?;
                let meta=holds.last()?.metadata().ok()?;
                let identity=grant.sha.clone().or_else(||grant.browse_identity.map(|(session,id)|format!("browse:{session}:{id}")))?;
                let key=ThumbKey{root:root.clone(),rel:grant.rel.clone(),sha:identity,size,modified:meta.modified().ok()?};
                // Apple cached preview first for catalog grid, never replace the
                // full-size photo viewer. Check before generated cache to avoid stale covers.
                if size==256&&grant.sha.is_some(){
                    if let Some(apple)=crate::apple_cover_cache::read_cover(&archive_meta,&key.sha){return Some(apple)}
                }
                if let Some(cached)=THUMB_CACHE.lock().ok()?.get(&key){return Some(cached)}
                let data=if crate::native_player::thumbnail_supports(&key.rel){
                    let mut worker=||{
                        if !software_still_safe(holds.last()?.try_clone().ok()?,&key.rel){return None}
                        let codec=decoder.get_or_insert_with(||bundle.as_ref().and_then(|dir|crate::native_player::ThumbnailDecoder::new(dir)));
                        codec.as_ref().and_then(|c|c.frame_png(holds.last()?.try_clone().ok()?,&key.rel,size,stop.clone(),deadline))
                    };
                    // Windows cached covers are cheap in the grid. On failure,
                    // an isolated decoder handles HEIC and video; the viewer
                    // instead requests the higher-resolution child first.
                    if size==256{native_image(&p,size).or_else(||worker())}
                    else if still_needs_orientation(&key.rel){
                        native_image(&p,size).or_else(||grant.sha.as_ref().and_then(|sha|crate::apple_cover_cache::read_cover(&archive_meta,sha))).or_else(||worker())
                    }else{worker().or_else(||native_image(&p,size))}
                }else if size==1600{browser_photo(holds.last()?.try_clone().ok()?,&key.rel).or_else(||native_image(&p,size))}else{native_image(&p,size).or_else(||held_png_thumbnail(holds.last()?.try_clone().ok()?,&key.rel))}?;
                if stop.load(Ordering::Acquire)||grant.cancelled()||holds.last()?.metadata().ok()?.modified().ok()?!=key.modified{return None}
                if let Ok(mut cache)=THUMB_CACHE.lock(){cache.put(key,data.clone());}
                Some(data)
            })
            .collect::<Vec<_>>()
    });
    let result = tokio::time::timeout(std::time::Duration::from_secs(30), task)
        .await
        .map_err(|_| "Миниатюры Windows не ответили")?
        .map_err(|_| "Не удалось получить миниатюры")?;
    let g = state.lock().map_err(|_| "Архив недоступен")?;
    if g.archive
        .as_ref()
        .is_none_or(|a| a.root.to_string_lossy() != archive_path||a.browse.session!=browse_session)
    {
        return Err("Активный архив изменён".into());
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_grid_fallback_scales_real_pixels_and_rejects_mismatched_type(){
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("screen.png");
        let mut out=Vec::new();{let mut e=png::Encoder::new(&mut out,1024,512);e.set_color(png::ColorType::Rgb);let mut w=e.write_header().unwrap();w.write_image_data(&vec![127;1024*512*3]).unwrap();w.finish().unwrap();}
        std::fs::write(&p,&out).unwrap();let data=held_png_thumbnail(File::open(&p).unwrap(),"screen.png").unwrap();
        let raw=STANDARD.decode(data.split_once(',').unwrap().1).unwrap();let decoder=png::Decoder::new(std::io::Cursor::new(raw));let r=decoder.read_info().unwrap();assert_eq!((r.info().width,r.info().height),(256,128));
        assert!(held_png_thumbnail(File::open(&p).unwrap(),"screen.jpg").is_none());
    }
    #[test]
    fn heif_fallback_refuses_rotation_mirroring_and_exif(){
        fn bx(k:&[u8;4],body:&[u8])->Vec<u8>{let mut b=((8+body.len()) as u32).to_be_bytes().to_vec();b.extend(k);b.extend(body);b}
        let sample=|property:Vec<u8>,exif:bool|{let mut body=vec![0;4];body.extend(bx(b"iprp",&bx(b"ipco",&property)));if exif{body.extend(bx(b"iinf",b"Exif"))}bx(b"meta",&body)};
        assert!(heif_untransformed(&sample(bx(b"irot",&[0]),false)));
        for i in [1,2,3]{assert!(!heif_untransformed(&sample(bx(b"irot",&[i]),false)))}
        for i in [0,1]{assert!(!heif_untransformed(&sample(bx(b"imir",&[i]),false)))}
        assert!(!heif_untransformed(&sample(bx(b"irot",&[0]),true)));
        assert!(!heif_untransformed(b"truncated"));
        assert!(still_needs_orientation("a.HEIC"));assert!(!still_needs_orientation("a.MOV"));
    }
    #[test]
    fn direct_browser_photo_is_bounded_and_uses_exact_held_file(){
        let d=tempfile::tempdir().unwrap();let p=d.path().join("synthetic.png");
        let mut png=Vec::new();{let mut enc=png::Encoder::new(&mut png,1,1);enc.set_color(png::ColorType::Rgb);let mut w=enc.write_header().unwrap();w.write_image_data(&[1,2,3]).unwrap();w.finish().unwrap();}
        std::fs::write(&p,&png).unwrap();
        let f=File::open(&p).unwrap();let result=browser_photo(f,"synthetic.png").unwrap();
        assert_eq!(result,format!("data:image/png;base64,{}",STANDARD.encode(&png)));
        let f=File::open(&p).unwrap();assert!(browser_photo(f,"synthetic.jpg").is_none());
        assert!(jpeg_dimensions(b"\xff\xd8\xff\xd9").is_none());
    }
    #[test]
    fn ephemeral_preview_requires_exact_current_session_and_metadata() {
        let dir=tempfile::tempdir().unwrap();
        let p=dir.path().join("plain.jpg");
        std::fs::write(&p,b"synthetic").unwrap();
        let archive=crate::state::Archive::open(dir.path().to_path_buf()).unwrap();
        let limit=std::time::Instant::now()+std::time::Duration::from_secs(5);
        while !archive.browse.status().done&&std::time::Instant::now()<limit {std::thread::sleep(std::time::Duration::from_millis(10));}
        let row=archive.browse.rows().into_iter().find(|r|r.rel=="plain.jpg").expect("folder index");
        let session=archive.browse.session;
        assert!(authorize_media(&archive,row.id,&row.rel,None).is_none());
        assert!(authorize_media(&archive,row.id,&row.rel,Some(session+1)).is_none());
        assert!(authorize_media(&archive,row.id,"else.jpg",Some(session)).is_none());
        let grant=authorize_media(&archive,row.id,&row.rel,Some(session)).unwrap();
        assert!(grant.sha.is_none());
        assert!(grant.open(&archive.root).is_some());
        std::fs::write(&p,b"new bytes longer").unwrap();
        assert!(grant.open(&archive.root).is_none());
        drop(archive);
        assert!(grant.cancelled());
    }
    #[test]
    fn thumbnail_cache_bounded_and_exact() {
        let mut c=ThumbCache::default();
        let key=|i:u32|ThumbKey{root:PathBuf::from("X:/synthetic"),rel:format!("imported/{i}.mov"),sha:format!("{i}"),size:256,modified:std::time::UNIX_EPOCH};
        c.activate(&key(0).root);
        c.put(key(0),"first".into());
        assert_eq!(c.get(&key(0)).as_deref(),Some("first"));
        let mut changed=key(0);changed.size=1600;
        assert!(c.get(&changed).is_none());
        for i in 1..=THUMB_CACHE_ITEMS as u32{c.put(key(i),format!("thumb{i}"));}
        assert_eq!(c.items.len(),THUMB_CACHE_ITEMS);
        assert!(c.get(&key(0)).is_none());
        assert!(c.bytes<=THUMB_CACHE_BYTES);
        c.activate(Path::new("Y:/other"));
        assert_eq!(c.bytes,0);assert!(c.items.is_empty());
        c.put(key(1),"stale".into());assert!(c.items.is_empty());
    }
    #[test]
    fn restrict_to_originals_and_reject_traversal() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(r.join("imported")).unwrap();
        std::fs::write(r.join("imported/good.png"), b"test").unwrap();
        assert!(safe_media_path(&r, "imported/good.png").is_some());
        for p in [
            "../x.jpg",
            "imported/../x.jpg",
            "imported/good.png:zone",
            "imported/.ifoto/x.png",
            "notimported/good.png",
            "imported/",
            "imported/good.png.",
        ] {
            assert!(safe_media_path(&r, p).is_none(), "{p}");
        }
    }
    #[test]
    fn registered_preview_cannot_open_nested_or_sibling_archive(){
        let d=tempfile::tempdir().unwrap();let r=d.path().canonicalize().unwrap();
        for p in ["imported/season","imported/imported","imported/nested/imported","Data iPhone/imported"]{std::fs::create_dir_all(r.join(p)).unwrap()}
        for p in ["imported/season/own.png","imported/imported/other.png","imported/nested/imported/other.png","Data iPhone/imported/other.png"]{std::fs::write(r.join(p),b"test").unwrap()}
        assert!(safe_media_path(&r,"imported/season/own.png").is_some());
        for p in ["imported/imported/other.png","imported/nested/imported/other.png","Data iPhone/imported/other.png"]{assert!(safe_media_path(&r,p).is_none())}
    }
    #[test]
    fn rejects_hardlinks() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(r.join("imported")).unwrap();
        std::fs::write(r.join("other.png"), b"data").unwrap();
        std::fs::hard_link(r.join("other.png"), r.join("imported/a.png")).unwrap();
        assert!(safe_media_path(&r, "imported/a.png").is_none());
    }
    #[cfg(windows)]
    #[test]
    fn real_native_png_thumbnail() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("synthetic.png");
        let mut enc = png::Encoder::new(std::fs::File::create(&p).unwrap(), 80, 60);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&vec![127u8; 80 * 60 * 3]).unwrap();
        w.finish().unwrap();
        let data = native_image(&p, 256).expect("Windows thumbnail provider for synthetic PNG");
        let raw = STANDARD.decode(data.split_once(',').unwrap().1).unwrap();
        assert!(raw.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
