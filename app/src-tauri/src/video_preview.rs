//! Optional local-only browser-compatible playback copy. FFmpeg is not bundled;
//! use only an explicitly configured trusted local executable.
//! Never invoke a shell, fetch dependencies, log media paths or modify originals.
use std::{fs::File,io::{Read,Seek,SeekFrom},path::{Path,PathBuf},process::{Child,Command,Stdio},sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use serde::Serialize;
use tauri::{AppHandle,Manager,State};
use crate::{state::AppState,archive_preview};

const INPUT_MAX:u64=256*1024*1024;
const OUTPUT_MAX:u64=160*1024*1024;
const TIME_MAX:Duration=Duration::from_secs(120);
static CONVERT:Mutex<()>=Mutex::new(());

fn command(exe:&Path)->Command{
    let mut cmd=Command::new(exe);
    if let Some(dir)=exe.parent(){cmd.current_dir(dir);}
    cmd.stdin(Stdio::null()).stderr(Stdio::null()).env_remove("FFREPORT");
    #[cfg(windows)]{use std::os::windows::process::CommandExt;cmd.creation_flags(0x08000000);}
    cmd
}
fn wait_bounded(child:&mut Child,cancel:&AtomicBool,deadline:Instant,output:Option<&Path>)->bool{
    loop{
        if cancel.load(Ordering::Acquire)||Instant::now()>=deadline||output.is_some_and(|p|std::fs::metadata(p).is_ok_and(|m|m.len()>OUTPUT_MAX)){
            let _=child.kill();let _=child.wait();return false
        }
        match child.try_wait(){Ok(Some(s))=>return s.success(),Ok(None)=>std::thread::sleep(Duration::from_millis(100)),Err(_)=>{let _=child.kill();let _=child.wait();return false}}
    }
}
fn verified_ffmpeg(path:&Path,cancel:&AtomicBool)->Option<PathBuf>{
    if !path.is_absolute()||!path.file_name()?.to_str()?.eq_ignore_ascii_case("ffmpeg.exe"){return None}
    let p=path.canonicalize().ok()?;
    if !p.is_file(){return None}
    let mut child=command(&p).args(["-hide_banner","-version"]).stdout(Stdio::piped()).spawn().ok()?;
    if !wait_bounded(&mut child,cancel,Instant::now()+Duration::from_secs(5),None){return None}
    let mut version=String::new();child.stdout.take()?.take(4096).read_to_string(&mut version).ok()?;
    version.starts_with("ffmpeg version ").then_some(p)
}
fn find_ffmpeg(cancel:&AtomicBool)->Option<PathBuf>{
    let configured=std::env::var_os("IPIXLY_FFMPEG_EXE").or_else(||std::env::var_os("IFOTO_FFMPEG_EXE")).map(PathBuf::from);
    configured.and_then(|p|verified_ffmpeg(&p,cancel))
}
/// Force recognized local-only demuxers; do not let an untrusted playlist or
/// reference movie cause a probe of unrelated paths or network protocols.
fn video_format(path:&Path)->Option<&'static str>{
    let ext=path.extension()?.to_str()?.to_ascii_lowercase();
    let mut f=File::open(path).ok()?;let len=f.metadata().ok()?.len();
    if ext=="webm" {let mut b=[0u8;4];f.read_exact(&mut b).ok()?;return b.starts_with(&[0x1a,0x45,0xdf,0xa3]).then_some("matroska")}
    if !matches!(ext.as_str(),"mov"|"mp4"|"m4v"){return None}
    // QuickTime may begin with wide/free/mdat instead of ftyp; inspect
    // structured top-level atom headers without reading compressed payload.
    let mut p=0u64;let mut moov=false;let mut media=false;let mut count=0;
    while p<len {
        count+=1;if count>4096{return None}
        f.seek(SeekFrom::Start(p)).ok()?;let mut h=[0u8;8];f.read_exact(&mut h).ok()?;
        let sz=u32::from_be_bytes(h[..4].try_into().ok()?) as u64;
        let (n,head)=match sz{0=>(len.checked_sub(p)?,8),1=>{let mut b=[0u8;8];f.read_exact(&mut b).ok()?;(u64::from_be_bytes(b),16)},_=>(sz,8)};
        if n<head||p.checked_add(n)?>len{return None}
        match &h[4..8]{b"moov"=>moov=true,b"mdat"|b"moof"=>media=true,_=>{}}
        p=p.checked_add(n)?;
    }
    (moov&&media).then_some("mov")
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum VisualProbe{Compatible,Visual,NoVisual}
fn probe_result(raw:&[u8])->Option<VisualProbe>{
    let v:serde_json::Value=serde_json::from_slice(raw).ok()?;
    let streams=v.get("streams")?.as_array()?;
    let visual:Vec<_>=streams.iter().filter(|s|s.get("codec_type").and_then(|v|v.as_str())==Some("video")&&
        s.get("width").and_then(|v|v.as_u64()).unwrap_or(0)>0&&s.get("height").and_then(|v|v.as_u64()).unwrap_or(0)>0&&
        s.get("disposition").and_then(|v|v.get("attached_pic")).and_then(|v|v.as_u64()).unwrap_or(0)==0).collect();
    if visual.is_empty(){return Some(VisualProbe::NoVisual)}
    let audio_ok=streams.iter().find(|s|s.get("codec_type").and_then(|v|v.as_str())==Some("audio")).is_none_or(|s|s.get("codec_name").and_then(|v|v.as_str())==Some("aac"));
    let compatible=audio_ok&&visual.len()==1&&visual[0].get("codec_name").and_then(|v|v.as_str())==Some("h264")&&
        visual[0].get("pix_fmt").and_then(|v|v.as_str())==Some("yuv420p");
    Some(if compatible{VisualProbe::Compatible}else{VisualProbe::Visual})
}
fn probe_visual(exe:&Path,source:&Path,cancel:&AtomicBool)->Option<VisualProbe>{
    if cancel.load(Ordering::Acquire){return None}
    let demuxer=video_format(source)?;
    let probe=exe.with_file_name("ffprobe.exe");
    if !probe.is_file(){return None}
    let mut cmd=command(&probe);cmd.args(["-v","error","-protocol_whitelist","file,pipe","-f",demuxer]);
    if demuxer=="mov"{cmd.args(["-enable_drefs","0"]);}
    let mut child=cmd.args(["-show_entries","stream=codec_type,codec_name,width,height,pix_fmt:stream_disposition=attached_pic","-of","json"]).arg(source).stdout(Stdio::piped()).spawn().ok()?;
    if !wait_bounded(&mut child,cancel,Instant::now()+Duration::from_secs(10),None){return None}
    let mut b=Vec::new();child.stdout.take()?.take(65537).read_to_end(&mut b).ok()?;
    if b.len()>65536{return None}probe_result(&b)
}fn convert_using(exe:&Path,source:&Path,cancel:&AtomicBool)->Option<tempfile::NamedTempFile>{
    if cancel.load(Ordering::Acquire){return None}
    let input=std::fs::metadata(source).ok()?;
    if !input.is_file()||input.len()==0||input.len()>INPUT_MAX{return None}
    let modified=input.modified().ok()?;
    let demuxer=video_format(source)?;
    let output=tempfile::Builder::new().prefix("ipixly-play-").suffix(".mp4").tempfile().ok()?;
    let free=fs4::available_space(output.path().parent()?).ok()?;
    if free<OUTPUT_MAX+512*1024*1024{return None}
    let mut cmd=command(exe);
    cmd.args(["-hide_banner","-loglevel","error","-nostdin","-y","-protocol_whitelist","file,pipe","-threads","2","-f",demuxer]);
    if demuxer=="mov"{cmd.args(["-enable_drefs","0"]);}
    cmd.arg("-i").arg(source)
        .args(["-map","0:V:0","-map","0:a:0?","-sn","-dn","-map_metadata","-1","-map_chapters","-1",
            "-filter_threads","1","-vf","scale=w='min(1920,iw)':h='min(1080,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2",
            "-c:v","libx264","-threads","2","-preset","veryfast","-crf","24","-pix_fmt","yuv420p","-maxrate","4M","-bufsize","8M",
            "-c:a","aac","-b:a","128k","-ac","2","-movflags","+faststart","-f","mp4"])
        .arg(output.path()).stdout(Stdio::null());
    let mut child=cmd.spawn().ok()?;
    if !wait_bounded(&mut child,cancel,Instant::now()+TIME_MAX,Some(output.path())){return None}
    let after=std::fs::metadata(source).ok()?;
    if after.len()!=input.len()||after.modified().ok()?!=modified{return None}
    let n=std::fs::metadata(output.path()).ok()?.len();
    if n<32||n>OUTPUT_MAX||video_format(output.path())!=Some("mov"){return None}
    if probe_visual(exe,output.path(),cancel)!=Some(VisualProbe::Compatible){return None}
    Some(output)
}
// Thumbnail only: one decoded frame, fixed-size bounded PNG, no media rewrite.
fn thumbnail_demux(source:&Path)->Option<(&'static str,bool)>{
    let ext=source.extension()?.to_str()?.to_ascii_lowercase();
    if matches!(ext.as_str(),"heic"|"heif"|"avif"){
        // ISO BMFF still image, reject disguised playlists and arbitrary files.
        let mut f=File::open(source).ok()?;let len=f.metadata().ok()?.len();
        if len<16||len>32*1024*1024{return None}
        let mut h=[0u8;16];f.read_exact(&mut h).ok()?;
        let n=u32::from_be_bytes(h[..4].try_into().ok()?) as u64;
        if &h[4..8]!=b"ftyp"||n<16||n>len||n>4096{return None}
        let mut brands=vec![0u8;n as usize];f.seek(SeekFrom::Start(0)).ok()?;f.read_exact(&mut brands).ok()?;
        if !brands[8..].chunks_exact(4).any(|b|matches!(b,b"heic"|b"heix"|b"hevc"|b"hevx"|b"mif1"|b"msf1"|b"avif"|b"avis")){return None}
        return Some(("mov",true))
    }
    video_format(source).map(|d|(d,false))
}
fn thumbnail_using(exe:&Path,source:&Path,size:u32,cancel:&AtomicBool,deadline:Instant)->Option<String>{
    use base64::{Engine,engine::general_purpose::STANDARD};
    if cancel.load(Ordering::Acquire)||Instant::now()>=deadline||!matches!(size,256|1600){return None}
    let before=std::fs::metadata(source).ok()?;
    if !before.is_file()||before.len()==0{return None}
    let modified=before.modified().ok()?;
    let (demuxer,still)=thumbnail_demux(source)?;
    let output=tempfile::Builder::new().prefix("ipixly-thumb-").suffix(".png").tempfile().ok()?;
    let mut cmd=command(exe);
    cmd.args(["-hide_banner","-loglevel","error","-nostdin","-y","-max_alloc","134217728",
        "-protocol_whitelist","file,pipe","-threads","1","-probesize","8388608","-analyzeduration","3000000","-f",demuxer]);
    if demuxer=="mov"{cmd.args(["-enable_drefs","0"]);}
    let scale=format!("scale=w='min({size},iw)':h='min({size},ih)':force_original_aspect_ratio=decrease");
    cmd.arg("-i").arg(source).args(["-map",if still{"0:v:0"}else{"0:V:0"},"-an","-sn","-dn",
        "-map_metadata","-1","-map_chapters","-1","-frames:v","1","-filter_threads","1","-vf",&scale,
        "-threads","1","-c:v","png","-fs","8388608","-f","image2","-update","1"]).arg(output.path()).stdout(Stdio::null());
    let mut child=cmd.spawn().ok()?;
    if !wait_bounded(&mut child,cancel,deadline.min(Instant::now()+Duration::from_secs(4)),Some(output.path())){return None}
    let after=std::fs::metadata(source).ok()?;
    if after.len()!=before.len()||after.modified().ok()?!=modified{return None}
    let mut data=Vec::new();File::open(output.path()).ok()?.take(8*1024*1024+1).read_to_end(&mut data).ok()?;
    if data.len()>8*1024*1024||data.len()<33||&data[..8]!=b"\x89PNG\r\n\x1a\n"||&data[12..16]!=b"IHDR"{return None}
    let w=u32::from_be_bytes(data[16..20].try_into().ok()?);let h=u32::from_be_bytes(data[20..24].try_into().ok()?);
    if w==0||h==0||w>size||h>size{return None}
    Some(format!("data:image/png;base64,{}",STANDARD.encode(data)))
}
pub(crate) fn thumbnail_frame(source:&Path,size:u32,cancel:&AtomicBool,deadline:Instant)->Option<String>{
    // A single optional decoder process at a time; never compete with active compatibility conversion.
    let _permit=CONVERT.try_lock().ok()?;
    if cancel.load(Ordering::Acquire)||Instant::now()>=deadline{return None}
    thumbnail_demux(source)?;
    let exe=find_ffmpeg(cancel)?;
    thumbnail_using(&exe,source,size,cancel,deadline)
}
fn remux_using(exe:&Path,source:&Path,cancel:&AtomicBool)->Option<tempfile::NamedTempFile>{
    if cancel.load(Ordering::Acquire){return None}
    let before=std::fs::metadata(source).ok()?;
    if !before.is_file()||before.len()==0||before.len()>OUTPUT_MAX{return None}
    let modified=before.modified().ok()?;
    let demuxer=video_format(source)?;
    let output=tempfile::Builder::new().prefix("ipixly-play-").suffix(".mp4").tempfile().ok()?;
    if fs4::available_space(output.path().parent()?).ok()?<OUTPUT_MAX+512*1024*1024{return None}
    let mut cmd=command(exe);
    cmd.args(["-hide_banner","-loglevel","error","-nostdin","-y","-protocol_whitelist","file,pipe","-f",demuxer]);
    if demuxer=="mov"{cmd.args(["-enable_drefs","0"]);}
    let mut child=cmd.arg("-i").arg(source)
        .args(["-map","0:V:0","-map","0:a:0?","-sn","-dn","-map_metadata","-1","-map_chapters","-1","-c","copy","-movflags","+faststart","-f","mp4"])
        .arg(output.path()).stdout(Stdio::null()).spawn().ok()?;
    if !wait_bounded(&mut child,cancel,Instant::now()+Duration::from_secs(30),Some(output.path())){return None}
    let after=std::fs::metadata(source).ok()?;
    if after.len()!=before.len()||after.modified().ok()?!=modified{return None}
    let n=std::fs::metadata(output.path()).ok()?.len();
    if n<32||n>OUTPUT_MAX||probe_visual(exe,output.path(),cancel)!=Some(VisualProbe::Compatible){return None}
    Some(output)
}/// Only one preview encoder runs at a time. A cancelled queued request exits
/// before spawning FFmpeg; originals remain unmodified.
pub fn compatible_video(source:&Path,cancel:&AtomicBool)->Option<tempfile::NamedTempFile>{
    compatible_video_mode(source,cancel,false)
}
pub(crate) fn compatible_video_mode(source:&Path,cancel:&AtomicBool,force:bool)->Option<tempfile::NamedTempFile>{
    let _permit=CONVERT.lock().ok()?;
    if cancel.load(Ordering::Acquire){return None}
    let exe=find_ffmpeg(cancel)?;
    if !force{
        match probe_visual(&exe,source,cancel){
            Some(VisualProbe::NoVisual)=>return None,
            Some(VisualProbe::Compatible)=>{
                // Already compatible: use a fast lossless container copy.
                // Oversized sources stay original; UI can explicitly request
                // bounded reencoding after an actual decoder failure.
                if std::fs::metadata(source).ok()?.len()>OUTPUT_MAX{return None}
                if let Some(v)=remux_using(&exe,source,cancel){return Some(v)}
            },
            _=>{}
        }
    }
    convert_using(&exe,source,cancel)
}
pub(crate) fn fallback_reason(source:&Path,cancel:&AtomicBool)->String{
    if cancel.load(Ordering::Acquire){return "Просмотр отменён.".into()}
    if std::fs::metadata(source).is_ok_and(|m|m.len()>INPUT_MAX){return "Видео превышает безопасный лимит локального перекодирования. Оригинал сохранён.".into()}
    let Some(exe)=find_ffmpeg(cancel)else{return "Локальный FFmpeg недоступен; Windows не смог декодировать оригинал.".into()};
    if probe_visual(&exe,source,cancel)==Some(VisualProbe::NoVisual){return "В файле не обнаружен видеопоток.".into()}
    "Не удалось подготовить совместимое видео в пределах безопасного лимита. Оригинал сохранён.".into()
}#[derive(Default)]
pub struct ArchiveVideoState(Arc<Mutex<Option<ArchiveVideo>>>);
struct ArchiveVideo{request:String,cancel:Arc<AtomicBool>,file:Option<tempfile::NamedTempFile>,allowed:Option<PathBuf>}
#[derive(Serialize)]
pub struct VideoDto{kind:&'static str,path:Option<String>,data:Option<String>,quality:&'static str,message:Option<String>,companion:Option<String>}
fn close<R:tauri::Runtime>(app:&AppHandle<R>,slot:&mut Option<ArchiveVideo>){
    if let Some(v)=slot.take(){
        v.cancel.store(true,Ordering::Release);if let Some(path)=v.allowed{let _=app.asset_protocol_scope().forbid_file(path);}drop(v.file);
    }
}
fn valid_request(s:&str)->bool{!s.is_empty()&&s.len()<=80&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}
#[tauri::command]
pub async fn archive_video_open(app:AppHandle,state:State<'_,Mutex<AppState>>,videos:State<'_,ArchiveVideoState>,archive_path:String,asset_id:i64,rel_path:String,browse_session:Option<u64>,request:String,force_transcode:Option<bool>)->Result<VideoDto,String>{
    if !valid_request(&request){return Err("Invalid viewer request".into())}
    let (root,grant,worker)={
        let g=state.lock().map_err(|_|"Archive unavailable")?;
        let a=g.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Archive changed")?;
        let grant=archive_preview::authorize_media(a,asset_id,&rel_path,browse_session).ok_or("Media not in current folder")?;
        if !crate::state::is_video(Path::new(&rel_path)){return Err("Not a video".into())}
        (a.root.clone(),grant,g.importer.clone().ok_or("Archive unavailable")?)
    };
    let reg=videos.0.clone();let cancel=Arc::new(AtomicBool::new(false));
    {
        let mut v=reg.lock().map_err(|_|"Viewer unavailable")?;close(&app,&mut v);
        *v=Some(ArchiveVideo{request:request.clone(),cancel:cancel.clone(),file:None,allowed:None});
    }
    tauri::async_runtime::spawn_blocking(move||{
        let (source,holds)=grant.open(&root).ok_or("Media path unavailable")?;
        // No original is exposed to the WebView. Native playback uses the held
        // exact file handle. Browser fallback only uses a unique temporary
        // converted copy after an explicit native playback failure.
        if worker.stop.load(Ordering::Acquire)||grant.cancelled(){return Err("Viewer cancelled".into())}
        if !force_transcode.unwrap_or(false){
            let slot=reg.lock().map_err(|_|"Viewer unavailable")?;
            if !slot.as_ref().is_some_and(|p|p.request==request&&Arc::ptr_eq(&p.cancel,&cancel)&&!p.cancel.load(Ordering::Acquire)){return Err("Viewer cancelled".into())}
            return Ok(VideoDto{kind:"unavailable",path:None,data:None,quality:"unavailable",message:Some("Native playback required for the original".into()),companion:None})
        }
        let converted=compatible_video_mode(&source,&cancel,true);
        let source_probe=if converted.is_none(){find_ffmpeg(&cancel).and_then(|exe|probe_visual(&exe,&source,&cancel))}else{None};
        let mut slot=reg.lock().map_err(|_|"Viewer unavailable")?;
        if worker.stop.load(Ordering::Acquire)||grant.cancelled()||!slot.as_ref().is_some_and(|p|p.request==request&&Arc::ptr_eq(&p.cancel,&cancel)&&!p.cancel.load(Ordering::Acquire)){return Err("Viewer cancelled".into())}
        let meta=holds.last().ok_or("Media unavailable")?.metadata().map_err(|_|"Media unavailable")?;
        if meta.len()!=grant.size||grant.modified.is_some_and(|m|meta.modified().ok()!=Some(m)){return Err("Media changed".into())}
        if let Some(file)=converted{
            let path=file.path().canonicalize().map_err(|_|"Viewer unavailable")?;
            app.asset_protocol_scope().allow_file(&path).map_err(|_|"Viewer unavailable")?;
            let text=path.to_str().ok_or("Viewer unavailable")?.to_string();
            let v=slot.as_mut().unwrap();v.file=Some(file);v.allowed=Some(path);
            return Ok(VideoDto{kind:"video",path:Some(text),data:None,quality:"compatible",message:Some("Local H.264/AAC playback copy; original unchanged".into()),companion:None})
        }
        if source_probe==Some(VisualProbe::NoVisual){
            return Ok(VideoDto{kind:"unavailable",path:None,data:None,quality:"unavailable",message:Some("В файле не обнаружен видеопоток. Оригинал сохранён.".into()),companion:None})
        }
        Ok(VideoDto{kind:"unavailable",path:None,data:None,quality:"unavailable",message:Some("Не удалось подготовить совместимое видео в пределах безопасного лимита. Оригинал сохранён.".into()),companion:None})
    }).await.map_err(|_|"Viewer unavailable".to_string())?
}
#[tauri::command]
pub fn archive_video_close(app:AppHandle,videos:State<'_,ArchiveVideoState>,request:String)->Result<(),String>{
    let mut slot=videos.0.lock().map_err(|_|"Viewer unavailable")?;
    if slot.as_ref().is_some_and(|p|p.request==request){close(&app,&mut slot);}
    Ok(())
}
static EXTERNAL_ACTIVE:AtomicBool=AtomicBool::new(false);
struct ExternalSlot;
impl Drop for ExternalSlot{fn drop(&mut self){EXTERNAL_ACTIVE.store(false,Ordering::Release);}}
fn known_ffplay(cancel:&AtomicBool)->Option<PathBuf>{
    let configured=std::env::var_os("IPIXLY_FFPLAY_EXE").or_else(||std::env::var_os("IFOTO_FFPLAY_EXE")).map(PathBuf::from);
    for p in configured{
        if !p.is_absolute()||!p.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case("ffplay.exe")){continue}
        let Ok(p)=p.canonicalize()else{continue};if !p.is_file(){continue}
        let Ok(mut child)=command(&p).args(["-hide_banner","-version"]).stdout(Stdio::piped()).spawn()else{continue};
        if !wait_bounded(&mut child,cancel,Instant::now()+Duration::from_secs(5),None){continue}
        let mut version=String::new();
        if child.stdout.take().is_some_and(|out|out.take(4096).read_to_string(&mut version).is_ok())&&version.starts_with("ffplay version "){return Some(p)}
    }None
}
/// Explicit user-click only. A visible independent local player opens the
/// catalogued original read-only, without creating a compatible copy.
/// One process at a time; archive close or 2-hour cap stops it.
#[tauri::command]
pub async fn archive_video_external_open(state:State<'_,Mutex<AppState>>,archive_path:String,asset_id:i64,rel_path:String,browse_session:Option<u64>)->Result<(),String>{
    let (root,grant,worker)={
        let g=state.lock().map_err(|_|"Архив недоступен")?;
        let a=g.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Архив изменён")?;
        let grant=archive_preview::authorize_media(a,asset_id,&rel_path,browse_session).ok_or("Файл не найден в текущей папке")?;
        if !crate::state::is_video(Path::new(&rel_path)){return Err("Не видеозапись".into())}
        (a.root.clone(),grant,g.importer.clone().ok_or("Архив недоступен")?)
    };
    if EXTERNAL_ACTIVE.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){return Err("Внешний плеер уже открыт. Закройте его перед следующим видео.".into())}
    let guard=ExternalSlot;let cancel=Arc::new(AtomicBool::new(false));let monitor_cancel=cancel.clone();
    let (tx,rx)=std::sync::mpsc::sync_channel::<Result<(),String>>(1);
    std::thread::Builder::new().name("ipixly-external-video".into()).spawn(move||{
        let _slot=guard;
        let prepared=(||{
            if worker.stop.load(Ordering::Acquire)||monitor_cancel.load(Ordering::Acquire){return Err("Архив закрыт".to_string())}
            let (source,holds)=grant.open(&root).ok_or("Файл недоступен")?;
            let demuxer=video_format(&source).ok_or("Формат видео не поддерживается внешним плеером")?;
            let exe=known_ffplay(&monitor_cancel).ok_or("Локальный FFplay не найден. Установка не выполняется.")?;
            if monitor_cancel.load(Ordering::Acquire)||worker.stop.load(Ordering::Acquire)||grant.cancelled(){return Err("Просмотр отменён".into())}
            let mut cmd=command(&exe);cmd.args(["-hide_banner","-loglevel","error","-autoexit","-window_title","iPixly original","-protocol_whitelist","file,pipe","-f",demuxer]);
            if demuxer=="mov"{cmd.args(["-enable_drefs","0"]);}
            let child=cmd.arg("-i").arg(&source).stdout(Stdio::null()).spawn().map_err(|_|"Внешний плеер не запустился")?;
            Ok((child,holds))
        })();
        match prepared{
            Ok((mut child,_holds))=>{
                let _=tx.send(Ok(()));let deadline=Instant::now()+Duration::from_secs(2*60*60);
                loop{
                    if monitor_cancel.load(Ordering::Acquire)||worker.stop.load(Ordering::Acquire)||grant.cancelled()||Instant::now()>=deadline{let _=child.kill();let _=child.wait();break}
                    match child.try_wait(){Ok(Some(_))=>break,Ok(None)=>std::thread::sleep(Duration::from_millis(200)),Err(_)=>{let _=child.kill();let _=child.wait();break}}
                }
            },
            Err(e)=>{let _=tx.send(Err(e));}
        }
    }).map_err(|_|"Внешний плеер недоступен")?;
    tauri::async_runtime::spawn_blocking(move||match rx.recv_timeout(Duration::from_secs(12)){
        Ok(result)=>result,Err(_)=>{cancel.store(true,Ordering::Release);Err("Внешний плеер не ответил вовремя".into())}
    }).await.map_err(|_|"Внешний плеер недоступен".to_string())?
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn visual_probe_rejects_audio_only_and_album_art(){
        assert_eq!(probe_result(br#"{"streams":[{"codec_type":"audio","codec_name":"aac"}]}"#),Some(VisualProbe::NoVisual));
        assert_eq!(probe_result(br#"{"streams":[{"codec_type":"video","codec_name":"mjpeg","width":300,"height":300,"disposition":{"attached_pic":1}}]}"#),Some(VisualProbe::NoVisual));
        assert_eq!(probe_result(br#"{"streams":[{"codec_type":"video","codec_name":"h264","width":320,"height":240,"pix_fmt":"yuv420p","disposition":{"attached_pic":0}}]}"#),Some(VisualProbe::Compatible));
    }
    #[test]
    fn accepts_structured_mov_without_first_ftyp_not_disguised_playlist(){
        let d=tempfile::tempdir().unwrap();let p=d.path().join("test.mov");
        let mut b=Vec::new();for tag in [b"wide",b"mdat",b"moov"]{b.extend(8u32.to_be_bytes());b.extend(tag);}
        std::fs::write(&p,b).unwrap();assert_eq!(video_format(&p),Some("mov"));
        std::fs::write(&p,b"#EXTM3U\nhttp://invalid.test").unwrap();assert!(video_format(&p).is_none());
    }    #[test]fn rejects_disguised_playlist_and_cancelled_request(){
        let d=tempfile::tempdir().unwrap();let p=d.path().join("bad.mov");std::fs::write(&p,b"#EXTM3U\nhttp://invalid.test").unwrap();
        assert!(video_format(&p).is_none());assert!(compatible_video(&p,&AtomicBool::new(true)).is_none());
    }
    #[test]#[ignore="requires installed local FFmpeg; synthetic media only"]
    fn hevc_to_playable_mp4(){
        let cancel=AtomicBool::new(false);let ff=find_ffmpeg(&cancel).expect("local FFmpeg");
        let d=tempfile::tempdir().unwrap();let p=d.path().join("synthetic.mov");
        let ok=command(&ff).args(["-hide_banner","-loglevel","error","-y","-f","lavfi","-i","testsrc2=size=320x240:rate=24","-f","lavfi","-i","sine=frequency=440:sample_rate=48000","-t","2","-c:v","libx265","-x265-params","pools=1:frame-threads=1:log-level=error","-c:a","aac","-tag:v","hvc1"]).arg(&p).stdout(Stdio::null()).status().unwrap().success();assert!(ok);
        let before=std::fs::read(&p).unwrap();
        let out=compatible_video(&p,&cancel).expect("HEVC conversion");assert_eq!(video_format(out.path()),Some("mov"));assert_eq!(std::fs::read(&p).unwrap(),before);
        let probe=ff.with_file_name("ffprobe.exe");
        let o=command(&probe).args(["-v","error","-show_entries","stream=codec_name","-of","csv=p=0"]).arg(out.path()).output().unwrap();
        let codecs=String::from_utf8_lossy(&o.stdout);assert!(codecs.lines().any(|l|l=="h264"));assert!(codecs.lines().any(|l|l=="aac"));
        let h264_before=std::fs::read(out.path()).unwrap();
        let fast=remux_using(&ff,out.path(),&cancel).expect("compatible H264/AAC lossless MP4 copy");
        assert_eq!(probe_visual(&ff,fast.path(),&cancel),Some(VisualProbe::Compatible));assert_eq!(std::fs::read(out.path()).unwrap(),h264_before);
    }
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;
    #[test]
    #[ignore="requires installed local FFmpeg, synthetic repository clips only"]
    fn bounded_hevc_and_avc_first_frame_keeps_source() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use sha2::{Digest,Sha256};
        let fixtures=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../public/codec-test");
        let cancel=AtomicBool::new(false);
        let exe=find_ffmpeg(&cancel).expect("local FFmpeg required");
        for name in ["h264.mp4","hevc.mp4"] {
            let source=fixtures.join(name);
            let before=Sha256::digest(std::fs::read(&source).unwrap());
            let data=thumbnail_using(&exe,&source,256,&cancel,Instant::now()+Duration::from_secs(6)).expect("decoded first frame");
            let png=STANDARD.decode(data.strip_prefix("data:image/png;base64,").unwrap()).unwrap();
            assert!(&png[..8]==b"\x89PNG\r\n\x1a\n"&&png.len()>100);
            assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()),128);
            assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()),72);
            assert_eq!(Sha256::digest(std::fs::read(&source).unwrap()),before);
        }
    }
    #[test]
    fn thumbnail_rejects_disguised_playlist() {
        use std::io::Write;
        let mut source=tempfile::Builder::new().suffix(".heic").tempfile().unwrap();
        source.write_all(b"#EXTM3U\nhttps://example.invalid/private.m3u8").unwrap();
        assert!(thumbnail_demux(source.path()).is_none());
    }
}
