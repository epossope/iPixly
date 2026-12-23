//! Explicit, read-only cleanup recommendations. Never changes files, catalog or queue.
use crate::{archive_preview::authorize_media,state::AppState};
use serde::Serialize;
use sha2::{Digest,Sha256};
use std::{collections::{HashMap,HashSet},fs::File,io::{Cursor,Read},path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::{Duration,Instant,SystemTime}};
use tauri::{AppHandle,Manager,State,WebviewWindow};

const MAX_ROWS:usize=20_000;
const MAX_HASH_BYTES:u64=8*1024*1024*1024;
const MAX_DECODE:usize=500;
const MAX_RESULTS:usize=MAX_ROWS*3;
const MAX_TIME:Duration=Duration::from_secs(180);
const PAGE:usize=100;
static NEXT:AtomicU64=AtomicU64::new(1);

#[derive(Clone,Debug,Serialize)]
pub struct Candidate {pub asset_id:i64,pub rel_path:String,pub browse_session:Option<u64>,pub size:u64,pub reason:&'static str,pub group:Option<String>,pub score:Option<f64>}
#[derive(Clone)]
struct Input {id:i64,session:Option<u64>,rel:String,size:u64,mtime:SystemTime,is_video:bool,expected_sha:Option<String>}
impl Input {fn candidate(&self,reason:&'static str,group:Option<String>,score:Option<f64>)->Candidate{Candidate{asset_id:self.id,rel_path:self.rel.clone(),browse_session:self.session,size:self.size,reason,group,score}}}
#[derive(Clone,Default,Serialize)]
pub struct Progress {pub total:usize,pub examined:usize,pub hashed:usize,pub hashed_bytes:u64,pub decoded:usize,pub decode_skipped:usize,pub skipped:usize,pub result_count:usize,pub limited:bool,pub done:bool,pub cancelled:bool}
#[derive(Default)]
struct Snapshot {progress:Progress,results:Vec<Candidate>}
struct Scan {token:u64,session:u64,root:PathBuf,stop:Arc<AtomicBool>,snapshot:Arc<Mutex<Snapshot>>}
#[derive(Default)]
pub struct CleanupState(Mutex<Option<Scan>>);
#[derive(Serialize)]
pub struct Start {pub token:u64}
#[derive(Serialize)]
pub struct Poll {pub progress:Progress,pub candidates:Vec<Candidate>,pub next:usize}
fn stopped(stop:&AtomicBool,browse:&AtomicBool)->bool{stop.load(Ordering::Acquire)||browse.load(Ordering::Acquire)}
fn screenshot_hint(path:&str)->bool{let name=Path::new(path).file_stem().and_then(|s|s.to_str()).unwrap_or("").to_lowercase();["screenshot","screen shot","screen_shot","снимок экрана","скриншот"].iter().any(|s|name==*s||name.strip_prefix(*s).is_some_and(|r|r.starts_with([' ', '_','-','('])||r.chars().next().is_some_and(|c|c.is_ascii_digit())))}
fn small_file(input:&Input)->bool{!input.is_video&&input.size>0&&input.size<=80*1024}
fn stable(file:&File,input:&Input)->bool{file.metadata().ok().is_some_and(|m|m.len()==input.size&&m.modified().ok()==Some(input.mtime))}
fn hash_file(file:&mut File,input:&Input,stop:&AtomicBool,browse:&AtomicBool,deadline:Instant,remaining:&mut u64)->Option<String>{
    if input.size>*remaining||!stable(file,input){return None}
    let mut buf=[0u8;128*1024];let mut size=0u64;let mut h=Sha256::new();
    while size<input.size{
        if stopped(stop,browse)||Instant::now()>=deadline{return None}
        let cap=(input.size-size).min(buf.len() as u64) as usize;let n=file.read(&mut buf[..cap]).ok()?;if n==0{return None}
        size+=n as u64;*remaining=(*remaining).saturating_sub(n as u64);h.update(&buf[..n]);
    }
    if file.read(&mut buf[..1]).ok()?!=0||!stable(file,input){return None}
    let hex:String=h.finalize().iter().map(|b|format!("{b:02x}")).collect();if input.expected_sha.as_ref().is_some_and(|x|!x.eq_ignore_ascii_case(&hex)){return None}Some(hex)
}
/// Variance of 4-neighbour Laplacian on an actually decoded small RGB image.
/// Low texture also scores low; candidate is a review hint, never a certainty.
fn blur_score(buf:&[u8],width:usize,height:usize,channels:usize)->Option<f64>{
    if width<32||height<32||width>256||height>256||!matches!(channels,1|2|3|4)||buf.len()!=width*height*channels{return None}
    let y=|x:usize,r:usize|{let i=(r*width+x)*channels;if channels<3{buf[i] as f64}else{0.299*buf[i] as f64+0.587*buf[i+1] as f64+0.114*buf[i+2] as f64}};
    let mut sum=0.;let mut squared=0.;let mut n=0.;for r in 1..height-1{for x in 1..width-1{let d=4.*y(x,r)-y(x-1,r)-y(x+1,r)-y(x,r-1)-y(x,r+1);sum+=d;squared+=d*d;n+=1.;}}
    Some((squared/n-(sum/n).powi(2)).max(0.))
}
#[cfg(windows)]
fn inspect_png(data:&str)->Option<f64>{
    use base64::Engine;
    let p=data.strip_prefix("data:image/png;base64,")?;if p.len()>2*1024*1024{return None}
    let raw=base64::engine::general_purpose::STANDARD.decode(p).ok()?;let mut d=png::Decoder::new(Cursor::new(raw));d.set_transformations(png::Transformations::EXPAND|png::Transformations::STRIP_16);
    let mut r=d.read_info().ok()?;if r.info().width>256||r.info().height>256{return None}let len=r.output_buffer_size()?;if len>256*256*4{return None}let mut bytes=vec![0;len];let info=r.next_frame(&mut bytes).ok()?;
    let channels=match info.color_type{png::ColorType::Grayscale=>1,png::ColorType::GrayscaleAlpha=>2,png::ColorType::Rgb=>3,png::ColorType::Rgba=>4,_=>return None};blur_score(&bytes[..info.buffer_size()],info.width as usize,info.height as usize,channels)
}
/// Only already-small PNGs: never allocate/decode a full-resolution photo.
/// Native still decoder handles supported HEIC/HEIF/AVIF. Larger PNGs and JPEG are reported as not evaluated.
fn png_original_score(file:&mut File,input:&Input,stop:&AtomicBool,browse:&AtomicBool,deadline:Instant)->Option<f64>{
    use std::io::{Seek,SeekFrom};
    if input.size>1024*1024||input.size==0{return None}
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut data=Vec::with_capacity(input.size as usize);let mut buf=[0u8;64*1024];
    while data.len()<input.size as usize{
        if stopped(stop,browse)||Instant::now()>=deadline{return None}
        let cap=(input.size as usize-data.len()).min(buf.len());let n=file.read(&mut buf[..cap]).ok()?;if n==0{return None}data.extend_from_slice(&buf[..n]);
    }
    let mut decoder=png::Decoder::new(Cursor::new(data));decoder.set_transformations(png::Transformations::EXPAND|png::Transformations::STRIP_16);
    decoder.set_limits(png::Limits{bytes:2*1024*1024});
    let mut r=decoder.read_info().ok()?;let (w,h)=(r.info().width as usize,r.info().height as usize);
    if w==0||h==0||w>256||h>256{return None}let len=r.output_buffer_size()?;if len>256*256*4{return None}
    let mut bytes=vec![0;len];let info=r.next_frame(&mut bytes).ok()?;
    let c=match info.color_type{png::ColorType::Grayscale=>1,png::ColorType::GrayscaleAlpha=>2,png::ColorType::Rgb=>3,png::ColorType::Rgba=>4,_=>return None};
    let (w,h)=(info.width as usize,info.height as usize);let scale=(256.0/w.max(h) as f64).min(1.0);let (tw,th)=((w as f64*scale).round() as usize,(h as f64*scale).round() as usize);if tw<32||th<32{return None}
    let mut sample=Vec::with_capacity(tw*th*c);
    for y in 0..th{for x in 0..tw{let at=((y*h/th)*w+x*w/tw)*c;sample.extend_from_slice(bytes.get(at..at+c)?);}}
    if !stable(file,input)||stopped(stop,browse)||Instant::now()>=deadline{return None}blur_score(&sample,tw,th,c)
}
fn publish(snapshot:&Mutex<Snapshot>,p:&mut Progress,candidates:Vec<Candidate>){if let Ok(mut s)=snapshot.lock(){let capacity=MAX_RESULTS.saturating_sub(s.results.len());if candidates.len()>capacity{p.limited=true} s.results.extend(candidates.into_iter().take(capacity));p.result_count=s.results.len();s.progress=p.clone();}}
fn run(root:PathBuf, inputs:Vec<Input>, bundle:Option<PathBuf>,stop:Arc<AtomicBool>,browse:Arc<AtomicBool>,snapshot:Arc<Mutex<Snapshot>>,initial_limited:bool){
    let deadline=Instant::now()+MAX_TIME;let mut progress=Progress{total:inputs.len(),limited:initial_limited,..Default::default()};
    let mut counts=HashMap::new();for i in &inputs{*counts.entry(i.size).or_insert(0usize)+=1;}
    let mut groups=HashMap::<(u64,String),usize>::new();let mut shown=HashSet::<(u64,String)>::new();let mut remaining=MAX_HASH_BYTES;let mut decode_attempts=0usize;
    #[cfg(windows)] let decoder=bundle.as_deref().and_then(crate::native_player::ThumbnailDecoder::new);
    #[cfg(not(windows))] let _=bundle;
    for (index,input) in inputs.iter().enumerate(){
        if stopped(&stop,&browse){progress.cancelled=true;break}if Instant::now()>=deadline{progress.limited=true;break}
        let mut results=Vec::new();progress.examined+=1;
        let Some((_path,mut holds))=crate::folder_browse::checked_browse_path(&root,&input.rel)else{progress.skipped+=1;publish(&snapshot,&mut progress,results);continue};
        let Some(file)=holds.last_mut()else{progress.skipped+=1;publish(&snapshot,&mut progress,results);continue};
        if !stable(file,input){progress.skipped+=1;publish(&snapshot,&mut progress,results);continue}
        if counts.get(&input.size).copied().unwrap_or(0)>1 {
            if input.size<=remaining{let old=remaining;let hash=hash_file(file,input,&stop,&browse,deadline,&mut remaining);progress.hashed_bytes+=old-remaining;
                if let Some(hash)=hash{progress.hashed+=1;let key=(input.size,hash);if let Some(&first)=groups.get(&key){if shown.insert(key.clone()){results.push(inputs[first].candidate("duplicate",Some(key.1.clone()),None))}results.push(input.candidate("duplicate",Some(key.1.clone()),None));}else{groups.insert(key,index);}}
                else{progress.skipped+=1;publish(&snapshot,&mut progress,results);continue}
            }else{progress.limited=true;}
        }
        if small_file(input){results.push(input.candidate("small_file",None,None));}
        if !input.is_video&&screenshot_hint(&input.rel){results.push(input.candidate("screenshot_hint",None,None));}
        if !input.is_video{
            #[cfg(windows)] {
                let is_png=Path::new(&input.rel).extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("png"));
                if decode_attempts<MAX_DECODE&&(is_png||crate::native_player::thumbnail_supports(&input.rel))&&Instant::now()<deadline&&!stopped(&stop,&browse){
                    decode_attempts+=1;
                    let score=if is_png{png_original_score(file,input,&stop,&browse,deadline)}else{decoder.as_ref().and_then(|d|d.frame_png(file.try_clone().ok()?,&input.rel,256,stop.clone(),deadline)).as_deref().and_then(inspect_png)};
                    if let Some(score)=score{if stable(file,input){progress.decoded+=1;if score<20.{results.push(input.candidate("blur_hint",None,Some(score.round())));}}else{progress.decode_skipped+=1;}}
                    else{progress.decode_skipped+=1;}
                }else{progress.decode_skipped+=1;}
            }
            #[cfg(not(windows))] {progress.decode_skipped+=1;}
        }
        if stopped(&stop,&browse){progress.cancelled=true;break}if !stable(file,input){progress.skipped+=1;results.clear()}
        publish(&snapshot,&mut progress,results);
    }
    progress.cancelled|=stopped(&stop,&browse);progress.done=true;publish(&snapshot,&mut progress,Vec::new());
}
fn main_window(w:&WebviewWindow)->Result<(),String>{if w.label()!="main"{return Err("Cleanup unavailable".into())}Ok(())}
#[tauri::command]
pub fn cleanup_start(window:WebviewWindow,app:AppHandle,state:State<'_,Mutex<AppState>>,cleanup:State<'_,CleanupState>)->Result<Start,String>{
    main_window(&window)?;let a=state.lock().map_err(|_|"Archive unavailable")?;let a=a.archive.as_ref().ok_or("Выберите папку архива")?;
    let status=a.browse.status();if !status.done{return Err("Дождитесь завершения сканирования папки".into())}
    let mut registry=cleanup.0.lock().map_err(|_|"Cleanup unavailable")?;
    if let Some(old)=registry.as_ref(){if !old.snapshot.lock().map_err(|_|"Cleanup unavailable")?.progress.done{old.stop.store(true,Ordering::Release);return Err("Дождитесь остановки предыдущего анализа".into())}}
    let library=a.catalog.library().map_err(|_|"Catalog unavailable")?;
    let hidden:HashSet<_>=library.iter().filter(|x|x.hidden).map(|x|x.rel_path.replace('\\',"/").to_lowercase()).collect();
    let known:HashMap<_,_>=library.into_iter().filter(|x|!x.hidden).map(|x|(x.rel_path.replace('\\',"/").to_lowercase(),x)).collect();
    let rows=a.browse.rows();let limited=status.limited||rows.len()>MAX_ROWS;let session=a.browse.session;
    let inputs=rows.into_iter().filter_map(|r|{
        let key=r.rel.to_lowercase();if hidden.contains(&key){return None}let grant=authorize_media(a,r.id,&r.rel,Some(session))?;let mtime=grant.modified?;
        let catalog=known.get(&key).filter(|x|x.size==r.size&&x.rel_path==r.rel);
        Some(Input{id:catalog.map_or(r.id,|x|x.asset_id),session:if catalog.is_some(){None}else{Some(session)},rel:r.rel,size:r.size,mtime,is_video:r.is_video,expected_sha:catalog.map(|x|x.sha256.clone())})
    }).take(MAX_ROWS).collect::<Vec<_>>();
    let root=a.root.clone();let browse=a.browse.cancel_flag();let token=NEXT.fetch_add(1,Ordering::Relaxed);let stop=Arc::new(AtomicBool::new(false));let snapshot=Arc::new(Mutex::new(Snapshot{progress:Progress{total:inputs.len(),limited,..Default::default()},results:Vec::new()}));
    let (worker_root,worker_stop,worker_snapshot)=(root.clone(),stop.clone(),snapshot.clone());let bundle=app.path().resource_dir().ok().map(|p|p.join("native-decoder"));
    std::thread::Builder::new().name("ifoto-cleanup".into()).spawn(move||run(worker_root,inputs,bundle,worker_stop,browse,worker_snapshot,limited)).map_err(|_|"Не удалось начать анализ")?;
    *registry=Some(Scan{token,session,root,stop,snapshot});Ok(Start{token})
}
#[tauri::command]
pub fn cleanup_poll(window:WebviewWindow,state:State<'_,Mutex<AppState>>,cleanup:State<'_,CleanupState>,token:u64,offset:usize)->Result<Poll,String>{
    main_window(&window)?;let a=state.lock().map_err(|_|"Archive unavailable")?;let a=a.archive.as_ref().ok_or("Archive closed")?;
    let r=cleanup.0.lock().map_err(|_|"Cleanup unavailable")?;let s=r.as_ref().filter(|r|r.token==token&&r.session==a.browse.session&&r.root==a.root).ok_or("Анализ больше не актуален")?;
    let s=s.snapshot.lock().map_err(|_|"Cleanup unavailable")?;if offset>s.results.len(){return Err("Invalid cleanup page".into())}let end=offset.saturating_add(PAGE).min(s.results.len());
    Ok(Poll{progress:s.progress.clone(),candidates:s.results[offset..end].to_vec(),next:end})
}
#[tauri::command]
pub fn cleanup_cancel(window:WebviewWindow,cleanup:State<'_,CleanupState>,token:u64)->Result<(),String>{main_window(&window)?;if let Some(s)=cleanup.0.lock().map_err(|_|"Cleanup unavailable")?.as_ref().filter(|s|s.token==token){s.stop.store(true,Ordering::Release)}Ok(())}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn screenshot_is_filename_hint_only(){assert!(screenshot_hint("a/Screenshot_2026.png"));assert!(screenshot_hint("Снимок экрана 1.jpg"));assert!(!screenshot_hint("IMG_1234.PNG"));assert!(!screenshot_hint("screenshotschool.png"));}
 #[test]fn low_laplacian_is_only_a_candidate(){let flat=vec![60u8;64*64];let edge=(0..64*64).map(|i|if (i%64+i/64)%2==0{0}else{255}).collect::<Vec<_>>();assert_eq!(blur_score(&flat,64,64,1),Some(0.));assert!(blur_score(&edge,64,64,1).unwrap()>20.);assert_eq!(blur_score(&flat,500,1,1),None)}
 #[test]fn scan_groups_exact_bytes_and_does_not_group_same_size_different_content(){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();let mut inputs=Vec::new();
    for (n,bytes) in [("a.jpg",b"abc"),("b.jpg",b"abc"),("c.jpg",b"abd")]{let path=root.join(n);std::fs::write(&path,bytes).unwrap();let m=std::fs::metadata(&path).unwrap();inputs.push(Input{id:-(inputs.len() as i64)-1,session:Some(1),rel:n.into(),size:m.len(),mtime:m.modified().unwrap(),is_video:false,expected_sha:None});}
    let out=Arc::new(Mutex::new(Snapshot::default()));run(root.clone(),inputs,None,Arc::new(AtomicBool::new(false)),Arc::new(AtomicBool::new(false)),out.clone(),false);
    let out=out.lock().unwrap();assert!(out.progress.done);assert_eq!(out.progress.hashed,3);let dup=out.results.iter().filter(|r|r.reason=="duplicate").collect::<Vec<_>>();assert_eq!(dup.len(),2);assert_eq!(dup[0].group,dup[1].group);assert!(dup.iter().all(|r|r.rel_path!="c.jpg"));assert_eq!(std::fs::read(root.join("a.jpg")).unwrap(),b"abc");assert_eq!(std::fs::read(root.join("c.jpg")).unwrap(),b"abd");
 }
 #[test]fn exact_hash_is_actual_bytes_and_cancelled_or_changed_refused(){let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("synthetic.jpg");std::fs::write(&path,b"abc").unwrap();let m=std::fs::metadata(&path).unwrap();let input=Input{id:-1,session:Some(1),rel:"synthetic.jpg".into(),size:3,mtime:m.modified().unwrap(),is_video:false,expected_sha:None};let stop=AtomicBool::new(false);let browse=AtomicBool::new(false);let mut remaining=4;assert_eq!(hash_file(&mut File::open(&path).unwrap(),&input,&stop,&browse,Instant::now()+Duration::from_secs(1),&mut remaining).as_deref(),Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));assert_eq!(remaining,1);stop.store(true,Ordering::Release);assert!(hash_file(&mut File::open(&path).unwrap(),&input,&stop,&browse,Instant::now()+Duration::from_secs(1),&mut 10).is_none());assert_eq!(std::fs::read(&path).unwrap(),b"abc");}
}