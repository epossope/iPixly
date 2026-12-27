//! Optional HEIF primary-picture decoder. Invoked only in the inherited-handle
//! thumbnail child, never in the GUI. Only the reproducibly built decoder-only
//! Windows bundle documented by scripts/build-heif-decoder.ps1 is accepted.
use super::{aligned_dimensions, DATA_PREFIX, MAX_INPUT_PIXELS, MAX_PNG, MAX_STILL};
use base64::{Engine,engine::general_purpose::STANDARD};
use sha2::{Digest,Sha256};
use std::{ffi::{c_char,c_void,CStr},fs::File,io::{Read,Seek,SeekFrom},path::Path,os::windows::ffi::OsStrExt,ptr};
use windows::{core::{PCSTR,PCWSTR},Win32::{Foundation::{FreeLibrary,HMODULE},System::LibraryLoader::{GetProcAddress,LoadLibraryExW,LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,LOAD_LIBRARY_SEARCH_SYSTEM32}}};

// Pinned Windows x64 MSVC 14.29 decoder-only build from verified official
// libheif 1.23.7 / libde265 1.1.3 source archives. See build recipe and manifest.
const HEIF_SHA:&str="e0d7202d09b69e71ad76cb3ef3edc2a706258b1c245ec2539bd979e17ba24171";
const DE265_SHA:&str="b8a6cba21235650f7f2400f35c5e49c2d8eef4942ae3b7c44656079016b1006c";
const VERSION:&str="1.23.7";
const FILES:[&str;2]=["libde265.dll","heif.dll"];
const MAX_DLL:u64=16*1024*1024;
const HEIF_RGB:i32=1;
const INTERLEAVED_RGB:i32=10;
const INTERLEAVED_CHANNEL:i32=10;

pub(super) fn supports(ext:&str)->bool{matches!(ext,"heic"|"heif")}
pub(super) fn available(bundle:&Path)->bool{HEIF_SHA.len()==64&&DE265_SHA.len()==64&&FILES.iter().all(|n|bundle.join(n).is_file())}
fn verified(mut file:File,hash:&str)->Option<File>{
    let len=file.metadata().ok()?.len();if hash.len()!=64||len==0||len>MAX_DLL{return None}
    let mut sha=Sha256::new();let mut buf=[0u8;64*1024];let mut count=0u64;
    loop{let n=file.read(&mut buf).ok()?;if n==0{break}count+=n as u64;if count>len{return None}sha.update(&buf[..n]);}
    if count!=len||sha.finalize().iter().map(|b|format!("{b:02x}")).collect::<String>()!=hash.to_ascii_lowercase(){return None}
    Some(file)
}
struct Module(HMODULE);
impl Drop for Module{fn drop(&mut self){unsafe{let _=FreeLibrary(self.0);}}}
fn load_module(path:&Path)->Option<Module>{
    let wide:Vec<u16>=path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe{LoadLibraryExW(PCWSTR(wide.as_ptr()),None,LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR|LOAD_LIBRARY_SEARCH_SYSTEM32).ok().map(Module)}
}
#[repr(C)]
struct HeifError{code:i32,subcode:i32,message:*const c_char}
type Handle=*mut c_void;
type Release=unsafe extern "C" fn(Handle);
struct Api{
    alloc:unsafe extern "C" fn()->Handle,
    free:Release,
    max_image_size:unsafe extern "C" fn(Handle,i32),
    max_threads:unsafe extern "C" fn(Handle,i32),
    read:unsafe extern "C" fn(Handle,*const c_void,usize,Handle)->HeifError,
    primary:unsafe extern "C" fn(Handle,*mut Handle)->HeifError,
    width:unsafe extern "C" fn(Handle)->i32,
    height:unsafe extern "C" fn(Handle)->i32,
    decode:unsafe extern "C" fn(Handle,*mut Handle,i32,i32,Handle)->HeifError,
    release_handle:Release,
    release_image:Release,
    image_width:unsafe extern "C" fn(Handle)->i32,
    image_height:unsafe extern "C" fn(Handle)->i32,
    plane:unsafe extern "C" fn(Handle,i32,*mut usize)->*const u8,
    // Keep both modules and the verified handles alive until all decoded objects
    // have been released; heif is freed first, de265 second, then file locks.
    _heif:Module,_de265:Module,_holds:Vec<File>,
}
impl Api{
    fn approved(bundle:&Path)->Option<Self>{if !available(bundle){return None}Self::load(bundle,HEIF_SHA,DE265_SHA,VERSION)}
    fn load(bundle:&Path,heif_sha:&str,de265_sha:&str,version:&str)->Option<Self>{
        // Exact ordinary directory. The fixed production path is adjacent to
        // the canonical child executable; no IPC/path/ENV override is accepted.
        let bundle=bundle.to_path_buf();if bundle.canonicalize().ok().as_ref()!=Some(&bundle){return None}
        let mut holds=Vec::new();holds.push(crate::recovery_commands::checked_handle(bundle.parent()?,true).ok()?);
        holds.push(crate::recovery_commands::checked_handle(&bundle,true).ok()?);
        // No unexpected sibling DLL or plugin in a production package.
        {
            for e in std::fs::read_dir(&bundle).ok()?{let e=e.ok()?;let name=e.file_name();let n=name.to_str()?;if e.file_type().ok()?.is_dir()||n.to_ascii_lowercase().ends_with(".dll")&&!FILES.contains(&n){return None}}
        }
        let d=bundle.join(FILES[0]);let h=bundle.join(FILES[1]);
        holds.push(verified(crate::recovery_commands::checked_handle(&d,false).ok()?,de265_sha)?);
        holds.push(verified(crate::recovery_commands::checked_handle(&h,false).ok()?,heif_sha)?);
        let de265=load_module(&d)?;let heif=load_module(&h)?;
        macro_rules! sym {($name:literal,$ty:ty)=>{{let p=unsafe{GetProcAddress(heif.0,PCSTR(concat!($name,"\0").as_ptr()))}?;unsafe{std::mem::transmute::<unsafe extern "system" fn()->isize,$ty>(p)}}}}
        let get_version=sym!("heif_get_version",unsafe extern "C" fn()->*const c_char);
        let v=unsafe{get_version()};if v.is_null()||unsafe{CStr::from_ptr(v)}.to_str().ok()!=Some(version){return None}
        Some(Self{
            alloc:sym!("heif_context_alloc",unsafe extern "C" fn()->Handle),free:sym!("heif_context_free",Release),
            max_image_size:sym!("heif_context_set_maximum_image_size_limit",unsafe extern "C" fn(Handle,i32)),
            max_threads:sym!("heif_context_set_max_decoding_threads",unsafe extern "C" fn(Handle,i32)),
            read:sym!("heif_context_read_from_memory_without_copy",unsafe extern "C" fn(Handle,*const c_void,usize,Handle)->HeifError),
            primary:sym!("heif_context_get_primary_image_handle",unsafe extern "C" fn(Handle,*mut Handle)->HeifError),
            width:sym!("heif_image_handle_get_width",unsafe extern "C" fn(Handle)->i32),height:sym!("heif_image_handle_get_height",unsafe extern "C" fn(Handle)->i32),
            decode:sym!("heif_decode_image",unsafe extern "C" fn(Handle,*mut Handle,i32,i32,Handle)->HeifError),
            release_handle:sym!("heif_image_handle_release",Release),release_image:sym!("heif_image_release",Release),
            image_width:sym!("heif_image_get_primary_width",unsafe extern "C" fn(Handle)->i32),image_height:sym!("heif_image_get_primary_height",unsafe extern "C" fn(Handle)->i32),
            plane:sym!("heif_image_get_plane_readonly2",unsafe extern "C" fn(Handle,i32,*mut usize)->*const u8),
            _heif:heif,_de265:de265,_holds:holds,
        })
    }
    fn decode(&self,bytes:&[u8],size:u32)->Option<(usize,usize,Vec<u8>)>{
        if bytes.len()<24||bytes.len() as u64>MAX_STILL||!matches!(size,256|1600){return None}
        let ctx=Owned::new(unsafe{(self.alloc)()},self.free)?;
        // The official defaults retain all container/codec security limits.
        // Bound dimensions/parallel decode before parsing and memory decoding.
        unsafe{(self.max_image_size)(ctx.ptr,8192);(self.max_threads)(ctx.ptr,1)};
        if unsafe{(self.read)(ctx.ptr,bytes.as_ptr().cast(),bytes.len(),ptr::null_mut())}.code!=0{return None}
        let mut raw=ptr::null_mut();let err=unsafe{(self.primary)(ctx.ptr,&mut raw)};
        let handle=Owned::new(raw,self.release_handle)?;if err.code!=0{return None}
        let (w,h)=dimensions(unsafe{(self.width)(handle.ptr)},unsafe{(self.height)(handle.ptr)})?;
        let mut raw=ptr::null_mut();let err=unsafe{(self.decode)(handle.ptr,&mut raw,HEIF_RGB,INTERLEAVED_RGB,ptr::null_mut())};
        let image=Owned::new(raw,self.release_image)?;if err.code!=0{return None}
        // Decoding options default to applying the complete HEIF primary-item
        // transformation chain, including grid composition, rotation, mirror
        // and crop. Do not apply informational EXIF orientation a second time.
        if dimensions(unsafe{(self.image_width)(image.ptr)},unsafe{(self.image_height)(image.ptr)})? != (w,h){return None}
        let mut stride=0usize;let pixels=unsafe{(self.plane)(image.ptr,INTERLEAVED_CHANNEL,&mut stride)};
        let row=w.checked_mul(3)?;let length=stride.checked_mul(h.saturating_sub(1))?.checked_add(row)?;
        if pixels.is_null()||stride<row||stride>row+65536||length>MAX_INPUT_PIXELS as usize*4{return None}
        // Borrow only the declared interleaved RGB plane, never retain pixels.
        let rgb=unsafe{std::slice::from_raw_parts(pixels,length)};
        let (tw,th)=aligned_dimensions(w as i64,h as i64,size)?;
        // Preserve the original aspect ratio; deterministic bilinear preview.
        Some((tw,th,scale_rgb(rgb,w,h,stride,tw,th)?))
    }
}
struct Owned{ptr:Handle,release:Release}
impl Owned{fn new(ptr:Handle,release:Release)->Option<Self>{if ptr.is_null(){None}else{Some(Self{ptr,release})}}}
impl Drop for Owned{fn drop(&mut self){unsafe{(self.release)(self.ptr)}}}
fn dimensions(w:i32,h:i32)->Option<(usize,usize)>{
    if w<=0||h<=0||w>16_384||h>16_384||i64::from(w)*i64::from(h)>MAX_INPUT_PIXELS{return None}Some((w as usize,h as usize))
}
fn scale_rgb(rgb:&[u8],w:usize,h:usize,stride:usize,tw:usize,th:usize)->Option<Vec<u8>>{
    if w==0||h==0||tw==0||th==0||tw>1600||th>1600||stride<w.checked_mul(3)?{return None}
    let mut out=vec![0;tw.checked_mul(th)?.checked_mul(3)?];
    for y in 0..th{let sy=((y as f64+0.5)*h as f64/th as f64-0.5).clamp(0.,(h-1) as f64);let y0=sy.floor() as usize;let y1=(y0+1).min(h-1);let fy=sy-y0 as f64;
        for x in 0..tw{let sx=((x as f64+0.5)*w as f64/tw as f64-0.5).clamp(0.,(w-1) as f64);let x0=sx.floor() as usize;let x1=(x0+1).min(w-1);let fx=sx-x0 as f64;
            for c in 0..3{let a=*rgb.get(y0*stride+x0*3+c)? as f64;let b=*rgb.get(y0*stride+x1*3+c)? as f64;let q=*rgb.get(y1*stride+x0*3+c)? as f64;let d=*rgb.get(y1*stride+x1*3+c)? as f64;
                out[(y*tw+x)*3+c]=((a*(1.-fx)+b*fx)*(1.-fy)+(q*(1.-fx)+d*fx)*fy).round().clamp(0.,255.) as u8;
            }
        }
    }Some(out)
}
fn png_data(w:usize,h:usize,rgb:&[u8])->Option<String>{
    let mut out=Vec::new();{let mut e=png::Encoder::new(&mut out,w as u32,h as u32);e.set_color(png::ColorType::Rgb);e.set_depth(png::BitDepth::Eight);let mut wr=e.write_header().ok()?;wr.write_image_data(rgb).ok()?;wr.finish().ok()?;}
    if out.len()>MAX_PNG{return None}Some(format!("{DATA_PREFIX}{}",STANDARD.encode(out)))
}
pub(super) fn frame_png(bundle:&Path,mut file:File,size:u32)->Option<String>{
    let len=file.metadata().ok()?.len();if len<24||len>MAX_STILL{return None}
    file.seek(SeekFrom::Start(0)).ok()?;let mut bytes=Vec::with_capacity(len as usize);file.take(len+1).read_to_end(&mut bytes).ok()?;if bytes.len() as u64!=len{return None}
    let api=Api::approved(bundle)?;let (w,h,rgb)=api.decode(&bytes,size)?;png_data(w,h,&rgb)
}

#[cfg(test)]
mod tests{
    use super::*;
    const STILL:&[u8]=include_bytes!("../../public/codec-test/still-synthetic.heic");
    fn bx(kind:&[u8;4],body:&[u8])->Vec<u8>{let mut v=((body.len()+8) as u32).to_be_bytes().to_vec();v.extend(kind);v.extend(body);v}
    fn child<'a>(mut b:&'a [u8],kind:&[u8;4])->&'a [u8]{while b.len()>=8{let n=u32::from_be_bytes(b[..4].try_into().unwrap()) as usize;assert!(n>=8&&n<=b.len());if &b[4..8]==kind{return &b[8..n]}b=&b[n..];}panic!("missing synthetic box")}
    fn grid(rotation:Option<u8>,mirror:Option<u8>)->Vec<u8>{
        // Construct a new 2x2 synthetic image using four independently located
        // copies of the existing generated 128x72 coded tile. No real media.
        let ftyp=bx(b"ftyp",child(STILL,b"ftyp"));let meta=child(STILL,b"meta");let hdlr=bx(b"hdlr",child(&meta[4..],b"hdlr"));
        let props=child(child(&meta[4..],b"iprp"),b"ipco");let tile=child(STILL,b"mdat");
        let mut ipco=props.to_vec();let mut ispe=vec![0;4];ispe.extend(256u32.to_be_bytes());ispe.extend(144u32.to_be_bytes());ipco.extend(bx(b"ispe",&ispe));
        let mut grid_props=vec![0x84u8,3];let mut next=5u8;
        if let Some(r)=rotation{ipco.extend(bx(b"irot",&[r]));grid_props.push(0x80|next);next+=1;}
        if let Some(m)=mirror{ipco.extend(bx(b"imir",&[m]));grid_props.push(0x80|next);}
        let mut ipma=vec![0,0,0,0,0,0,0,5];for id in 1u16..=4{ipma.extend(id.to_be_bytes());ipma.extend([3,0x81,0x82,3]);}ipma.extend(5u16.to_be_bytes());ipma.push(grid_props.len() as u8);ipma.extend(grid_props);
        let mut iprp=bx(b"ipco",&ipco);iprp.extend(bx(b"ipma",&ipma));
        let mut iinf=vec![0,0,0,0,0,5];for id in 1u16..=5{let mut entry=vec![2,0,0,if id<5{1}else{0}];entry.extend(id.to_be_bytes());entry.extend([0,0]);entry.extend(if id<5{b"hvc1"}else{b"grid"});entry.extend(b"Synthetic\0");iinf.extend(bx(b"infe",&entry));}
        let grid_data=[0u8,0,1,1,1,0,0,144]; // version/flags, rows-1, cols-1, width/height
        let mut dimg=vec![0,5,0,4];for id in 1u16..=4{dimg.extend(id.to_be_bytes());}let mut iref=vec![0;4];iref.extend(bx(b"dimg",&dimg));
        let build_meta=|offset:u32|{let mut iloc=vec![0,0,0,0,0x44,0,0,5];let mut pos=offset;for id in 1u16..=5{let n=if id<5{tile.len()}else{grid_data.len()} as u32;iloc.extend(id.to_be_bytes());iloc.extend([0,0,0,1]);iloc.extend(pos.to_be_bytes());iloc.extend(n.to_be_bytes());pos+=n;}
            let mut m=vec![0;4];m.extend(&hdlr);m.extend(bx(b"pitm",&[0,0,0,0,0,5]));m.extend(bx(b"iloc",&iloc));m.extend(bx(b"iinf",&iinf));m.extend(bx(b"iref",&iref));m.extend(bx(b"iprp",&iprp));bx(b"meta",&m)};
        let offset=(ftyp.len()+build_meta(0).len()+8) as u32;let mut mdat=Vec::new();for _ in 0..4{mdat.extend(tile)}mdat.extend(grid_data);
        let mut out=ftyp;out.extend(build_meta(offset));out.extend(bx(b"mdat",&mdat));out
    }
    #[test]fn legacy_guard_never_feeds_derived_grid_to_mpv(){
        use std::io::Write;let mut f=tempfile::tempfile().unwrap();f.write_all(STILL).unwrap();assert!(crate::archive_preview::software_still_safe(f.try_clone().unwrap(),"direct.heic"));
        let mut f=tempfile::tempfile().unwrap();f.write_all(&grid(None,None)).unwrap();assert!(!crate::archive_preview::software_still_safe(f,"derived.heic"));
    }
    #[test]
    #[ignore="requires the exact verified decoder-only dependency output"]
    fn approved_primary_grid_and_transforms(){
        // Test-only directory selection; the worker has no such override.
        let bundle=std::path::PathBuf::from(std::env::var_os("IPIXLY_HEIF_TEST_DIR").expect("verified decoder directory")).canonicalize().unwrap();
        let api=Api::approved(&bundle).expect("exact approved decoder-only bundle");
        let (w,h,tile)=api.decode(STILL,256).expect("known generated tile");assert_eq!((w,h),(128,72));
        let (w,h,base)=api.decode(&grid(None,None),256).expect("full grid");assert_eq!((w,h),(256,144));assert_eq!(base.len(),256*144*3);
        let pixel=|a:&[u8],w:usize,x:usize,y:usize|->[u8;3]{a[(y*w+x)*3..(y*w+x+1)*3].try_into().unwrap()};
        let near=|a:[u8;3],b:[u8;3]|a.into_iter().zip(b).all(|(a,b)|a.abs_diff(b)<=6);
        for (x,y) in [(16,12),(90,50)]{for (dx,dy) in [(0,0),(128,0),(0,72),(128,72)]{assert!(near(pixel(&tile,128,x,y),pixel(&base,256,x+dx,y+dy)));}}
        let (rw,rh,rot)=api.decode(&grid(Some(1),None),256).expect("rotated full grid");assert_eq!((rw,rh),(144,256));
        for (x,y) in [(16,12),(64,42),(95,110),(30,210)]{assert!(near(pixel(&rot,rw,x,y),pixel(&base,w,w-1-y,x)));}
        let (mw,mh,mir)=api.decode(&grid(None,Some(1)),256).expect("mirrored full grid");assert_eq!((mw,mh),(w,h));
        for (x,y) in [(16,12),(64,42),(95,110)]{assert!(near(pixel(&mir,mw,x,y),pixel(&base,w,w-1-x,y)));}
        let (vw,vh,vert)=api.decode(&grid(None,Some(0)),256).expect("vertical mirror");assert_eq!((vw,vh),(w,h));
        for (x,y) in [(16,12),(64,42),(95,110)]{assert!(near(pixel(&vert,vw,x,y),pixel(&base,w,x,h-1-y)));}
        assert!(api.decode(b"not a HEIF",256).is_none());assert!(png_data(rw,rh,&rot).unwrap().starts_with(DATA_PREFIX));
    }
    #[test]fn bounds_and_rgb_resample(){
        assert!(dimensions(0,100).is_none());assert!(dimensions(16384,16384).is_none());assert!(dimensions(4032,3024).is_some());
        assert_eq!(scale_rgb(&[255,0,0,0,0,255],2,1,6,1,1),Some(vec![128,0,128]));
        assert!(scale_rgb(&[1,2],2,1,6,1,1).is_none());
        assert!(!available(Path::new("unapproved")));
    }
}
