//! Optional end-user acquisition of the exact official LGPL release. This
//! installer contains no decoder binary. First start checks the pinned DLL and retrieves it if absent, without blocking the UI.
use std::{fs::{self,OpenOptions},io::{Read,Write},path::{Path,PathBuf},sync::atomic::{AtomicBool,AtomicU8,Ordering},time::Duration};
use std::os::windows::fs::{MetadataExt,OpenOptionsExt};
use sha2::{Digest,Sha256};
use flate2::read::DeflateDecoder;
use tauri::{AppHandle,Emitter,Manager,WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const URL:&str="https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip";
const ZIP_LEN:usize=56_277_779;
const ZIP_SHA:&str="8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce";
const DLL_LEN:u64=125_790_720;
const DLL_SHA:&str="94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4";
// Derived from the exact pinned ZIP central directory: one root member,
// local header 826426, raw DEFLATE offset 826468, compressed length 55443558.
// Never parse an unverified archive or extract arbitrary ZIP paths.
const OFFSET:usize=826_468;
const COMPRESSED:usize=55_443_558;
const DLL_NAME:&str="libmpv-2.dll";
static ACTIVE:AtomicBool=AtomicBool::new(false);
static BOOT_ATTEMPTED:AtomicBool=AtomicBool::new(false);
static STAGE:AtomicU8=AtomicU8::new(0);
type Result<T> = std::result::Result<T,String>;
struct Busy;
impl Busy {
    fn enter()->Result<Self>{ACTIVE.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).map_err(|_|"Decoder installation already running".to_string())?;Ok(Self)}
}
impl Drop for Busy {fn drop(&mut self){ACTIVE.store(false,Ordering::Release);}}
fn hex(d:impl AsRef<[u8]>)->String{d.as_ref().iter().map(|b|format!("{b:02x}")).collect()}
fn ordinary(path:&Path,dir:bool)->Result<()> {
    let m=fs::symlink_metadata(path).map_err(|_|"Decoder path unavailable".to_string())?;
    if m.file_attributes() & 0x400 != 0 || m.is_dir()!=dir || (!dir && !m.is_file()){return Err("Linked or unexpected decoder path".into())}
    Ok(())
}
fn bundle(app:&AppHandle)->Result<PathBuf>{
    let root=app.path().resource_dir().map_err(|_|"Decoder resource unavailable")?;
    ordinary(&root,true)?;
    let canonical=root.canonicalize().map_err(|_|"Decoder resource unavailable")?;
    let dest=canonical.join("native-decoder");
    match fs::create_dir(&dest){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(_)=>return Err("Cannot create decoder directory".into())}
    ordinary(&dest,true)?;
    if dest.canonicalize().map_err(|_|"Decoder resource unavailable")? != dest{return Err("Unexpected decoder directory".into())}
    Ok(dest)
}
fn installed(dest:&Path)->Result<bool>{
    let path=dest.join(DLL_NAME);
    match fs::symlink_metadata(&path){Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(false),Err(_)=>return Err("Decoder path unavailable".into()),Ok(_)=>{}}
    ordinary(&path,false)?;
    let mut f=OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(&path).map_err(|_|"Existing decoder unreadable")?;
    if f.metadata().map_err(|_|"Decoder unreadable")?.len()!= DLL_LEN {return Err("Existing decoder differs; not replaced".into())}
    let mut h=Sha256::new();let mut buf=[0u8;65536];loop{let n=f.read(&mut buf).map_err(|_|"Decoder unreadable")?;if n==0{break} h.update(&buf[..n]);}
    if hex(h.finalize())!=DLL_SHA{return Err("Existing decoder differs; not replaced".into())}
    Ok(true)
}
fn check_zip(bytes:&[u8])->Result<()>{
    if bytes.len()!=ZIP_LEN || hex(Sha256::digest(bytes))!=ZIP_SHA{return Err("Official ZIP integrity mismatch".into())}
    Ok(())
}
fn inflate_exact(compressed:&[u8],length:u64,expected:&str,writer:&mut impl Write)->Result<()>{
    let mut d=DeflateDecoder::new(compressed);let mut count=0u64;let mut h=Sha256::new();let mut buf=[0u8;65536];
    loop{let n=d.read(&mut buf).map_err(|_|"Decoder extraction failed")?;if n==0{break} count+=n as u64;if count>length{return Err("Decoder size mismatch".into())}h.update(&buf[..n]);writer.write_all(&buf[..n]).map_err(|_|"Decoder write failed")?;}
    if count!=length || d.total_in()!=compressed.len() as u64 || hex(h.finalize())!=expected{return Err("Decoder integrity mismatch".into())}Ok(())
}
fn install(app:&AppHandle,bytes:Vec<u8>)->Result<bool>{
    check_zip(&bytes)?;
    let dest=bundle(app)?;
    if installed(&dest)? {return Ok(true)}
    for entry in fs::read_dir(&dest).map_err(|_|"Decoder directory unreadable")?{
        let path=entry.map_err(|_|"Decoder directory unreadable")?.path();
        if path.extension().is_some_and(|e|e.eq_ignore_ascii_case("dll")){return Err("Unexpected decoder dependency; not installed".into())}
    }
    let mut stage=tempfile::NamedTempFile::new_in(&dest).map_err(|_|"Decoder staging failed")?;
    inflate_exact(&bytes[OFFSET..OFFSET+COMPRESSED],DLL_LEN,DLL_SHA,stage.as_file_mut())?;
    stage.as_file().sync_all().map_err(|_|"Decoder flush failed")?;
    ordinary(&dest,true)?;
    if dest.canonicalize().map_err(|_|"Decoder directory unavailable")?!=dest{return Err("Decoder directory changed".into())}
    stage.persist_noclobber(dest.join(DLL_NAME)).map_err(|_|"Decoder not published; existing file untouched")?;
    installed(&dest)
}
fn allowed(url:&reqwest::Url)->bool{
    url.scheme()=="https" && url.port_or_known_default()==Some(443) && url.username().is_empty() && url.password().is_none() &&
    matches!(url.host_str(),Some("github.com"|"release-assets.githubusercontent.com"|"objects.githubusercontent.com"))
}
/// A partial response is usable only if its range starts at the retained
/// offset and describes the exact pinned ZIP size. A full 200 response
/// replaces (never appends to) an interrupted prefix.
fn response_extent(code:u16,offset:usize,range:Option<&str>,length:Option<u64>)->Result<(bool,usize)>{
    let (restart,extent)=match code{
        200 if range.is_none()=>(true,ZIP_LEN),
        206 if offset>0=>{
            let r=range.and_then(|v|v.strip_prefix("bytes ")).ok_or("Missing decoder byte range")?;
            let (bounds,total)=r.split_once('/').ok_or("Invalid decoder byte range")?;
            let (start,end)=bounds.split_once('-').ok_or("Invalid decoder byte range")?;
            let start=start.parse::<usize>().map_err(|_|"Invalid decoder byte range")?;
            let end=end.parse::<usize>().map_err(|_|"Invalid decoder byte range")?;
            if total.parse::<usize>().ok()!=Some(ZIP_LEN)||start!=offset||end<start||end>=ZIP_LEN{return Err("Unexpected decoder byte range".into())}
            (false,end+1)
        }
        _=>return Err("Unexpected official download response".into())
    };
    let body_size=if restart{extent}else{extent-offset};
    if length.is_some_and(|l|l!=body_size as u64){return Err("Official download size mismatch".into())}
    Ok((restart,extent))
}
async fn download()->Result<Vec<u8>>{
    use reqwest::header::{RANGE,CONTENT_RANGE,ACCEPT_ENCODING};
    let _=rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client=reqwest::Client::builder().https_only(true).connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(180))
      .redirect(reqwest::redirect::Policy::custom(|attempt|if attempt.previous().len()<4 && allowed(attempt.url()){attempt.follow()}else{attempt.error("unapproved redirect")}))
      .build().map_err(|_|"Cannot initialize official download")?;
    let mut bytes=Vec::with_capacity(ZIP_LEN);
    for attempt in 0..5u32{
        if attempt>0{tokio::time::sleep(Duration::from_secs(1u64<<attempt)).await}
        let offset=bytes.len();
        let mut request=client.get(URL).header(ACCEPT_ENCODING,"identity");
        if offset>0{request=request.header(RANGE,format!("bytes={offset}-"));}
        let mut response=match request.send().await{Ok(r)=>r,Err(_)=>continue};
        if !allowed(response.url()){return Err("Unexpected official download host".into())}
        let status=response.status();
        if status.as_u16()==429||status.is_server_error(){continue}
        let range=response.headers().get(CONTENT_RANGE).and_then(|h|h.to_str().ok());
        let (restart,extent)=response_extent(status.as_u16(),offset,range,response.content_length())?;
        if restart{bytes.clear()}
        loop{
            match response.chunk().await{
                Ok(Some(chunk))=>{
                    if bytes.len().saturating_add(chunk.len())>extent{return Err("Official download size mismatch".into())}
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None)|Err(_)=>break
            }
        }
        if bytes.len()==ZIP_LEN{check_zip(&bytes)?;return Ok(bytes)}
    }
    Err("Официальная загрузка декодера прервана сетью. Повторите позже.".into())
}
fn main_only(window:&WebviewWindow)->Result<()> {if window.label()!="main"{return Err("Main window required".into())} Ok(())}
fn take_bootstrap_once(flag:&AtomicBool)->bool{
    flag.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_ok()
}
fn status(app:&AppHandle,stage:&str){
    STAGE.store(match stage{"checking"=>1,"downloading"=>2,"ready"=>3,"unavailable"=>4,_=>0},Ordering::Release);
    let _=app.emit("decoder:bootstrap",stage);
}
#[tauri::command]
pub fn decoder_bootstrap_status(window:WebviewWindow)->Result<&'static str>{
    main_only(&window)?;
    Ok(match STAGE.load(Ordering::Acquire){1=>"checking",2=>"downloading",3=>"ready",4=>"unavailable",_=>"idle"})
}
async fn provision(app:AppHandle)->Result<bool>{
    let _busy=Busy::enter()?;
    status(&app,"checking");
    let result=async {
        // Existing DLL hashing is blocking IO: do it away from window startup.
        // A changed/linked DLL is an error, never a reason to overwrite it.
        let check=app.clone();
        let present=tauri::async_runtime::spawn_blocking(move||installed(&bundle(&check)?))
            .await.map_err(|_|"Decoder check interrupted")??;
        if present{return Ok(true)}
        status(&app,"downloading");
        let bytes=download().await?;
        let target=app.clone();
        tauri::async_runtime::spawn_blocking(move||install(&target,bytes))
            .await.map_err(|_|"Decoder installation interrupted")?
    }.await;
    status(&app,if matches!(&result,Ok(true)){"ready"}else{"unavailable"});
    result
}
/// Once per process, after writable installation data is initialized.
/// Network failure is nonfatal; the manual retry/ZIP flow remains available.
pub(crate) fn start_bootstrap(app:AppHandle){
    if !take_bootstrap_once(&BOOT_ATTEMPTED){return}
    status(&app,"checking");
    tauri::async_runtime::spawn(async move{let _=provision(app).await;});
}
#[tauri::command]
pub async fn provision_official_decoder(app:AppHandle,window:WebviewWindow)->Result<bool>{
    main_only(&window)?;
    provision(app).await
}
#[tauri::command]
pub async fn provision_decoder_zip(app:AppHandle,window:WebviewWindow)->Result<bool>{
    main_only(&window)?;
    let _busy=Busy::enter()?;
    tauri::async_runtime::spawn_blocking(move||{
        if installed(&bundle(&app)?)? {return Ok(true)}
        let Some(picked)=app.dialog().file().add_filter("Official libmpv ZIP",&["zip"]).blocking_pick_file() else {return Ok(false)};
        let path=picked.into_path().map_err(|_|"Invalid ZIP selection")?;
        ordinary(&path,false)?;
        let f=OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path).map_err(|_|"Cannot read ZIP")?;
        if f.metadata().map_err(|_|"Cannot read ZIP")?.len()!=ZIP_LEN as u64 {return Err("Official ZIP size mismatch".into())}
        let mut bytes=Vec::with_capacity(ZIP_LEN);
        f.take(ZIP_LEN as u64+1).read_to_end(&mut bytes).map_err(|_|"Cannot read ZIP")?;
        install(&app,bytes)
    }).await.map_err(|_|"Decoder installation interrupted")?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn decoder_resume_requires_exact_pinned_range(){
        let end=ZIP_LEN-1;
        let valid=format!("bytes 42-{end}/{ZIP_LEN}");
        assert_eq!(response_extent(206,42,Some(&valid),Some((ZIP_LEN-42) as u64)).unwrap(),(false,ZIP_LEN));
        assert_eq!(response_extent(200,42,None,Some(ZIP_LEN as u64)).unwrap(),(true,ZIP_LEN));
        assert!(response_extent(206,41,Some(&valid),None).is_err());
        assert!(response_extent(206,42,Some("bytes 42-99/100"),None).is_err());
        assert!(response_extent(206,42,Some(&valid),Some(10)).is_err());
        assert!(response_extent(200,0,None,Some(10)).is_err());
    }
    #[test]fn bootstrap_gate_admits_one_attempt_without_disabling_manual_retry(){
        let flag=AtomicBool::new(false);
        assert!(take_bootstrap_once(&flag));
        assert!(!take_bootstrap_once(&flag));
        let active=Busy::enter().unwrap();
        assert!(Busy::enter().is_err());
        drop(active);
        assert!(Busy::enter().is_ok());
    }
    #[test]fn rejects_unpinned_archive_and_redirects(){assert!(check_zip(b"fake zip").is_err());for u in ["http://github.com/a","https://github.com.evil.test/a","https://user@github.com/a","https://github.com:444/a","https://localhost/"]{assert!(!allowed(&reqwest::Url::parse(u).unwrap()));}assert!(allowed(&reqwest::Url::parse(URL).unwrap()));assert!(allowed(&reqwest::Url::parse("https://release-assets.githubusercontent.com/a").unwrap()));}
    #[test]
    #[ignore="requires previously verified upstream ZIP on this development machine; no network or installation"]
    fn official_archive_fixed_member_proof(){
        let p=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/mpv-proof/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip");
        let bytes=fs::read(p).unwrap();
        check_zip(&bytes).unwrap();
        inflate_exact(&bytes[OFFSET..OFFSET+COMPRESSED],DLL_LEN,DLL_SHA,&mut std::io::sink()).unwrap();
    }
    #[test]fn bounded_verified_deflate(){
        use flate2::{write::DeflateEncoder,Compression};
        let data=b"synthetic decoder bytes";let mut enc=DeflateEncoder::new(Vec::new(),Compression::default());enc.write_all(data).unwrap();let comp=enc.finish().unwrap();let digest=hex(Sha256::digest(data));
        let mut dst=Vec::new();inflate_exact(&comp,data.len() as u64,&digest,&mut dst).unwrap();assert_eq!(dst,data);
        assert!(inflate_exact(&comp,1,&digest,&mut Vec::new()).is_err());assert!(inflate_exact(&comp,data.len() as u64,&"0".repeat(64),&mut Vec::new()).is_err());
    }
}
