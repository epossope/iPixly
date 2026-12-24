//! Explicit, read-only cleanup recommendations. Never changes files, catalog or queue.
use crate::{archive_preview::authorize_media,state::AppState};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{collections::{HashMap,HashSet},fs::File,io::{Cursor,Read},path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::{Duration,Instant,SystemTime}};
use tauri::{AppHandle,Manager,State,WebviewWindow};

const MAX_ROWS:usize=20_000;
const MAX_HASH_BYTES:u64=8*1024*1024*1024;
const MAX_DECODE:usize=20_000;
const MAX_RESULTS:usize=MAX_ROWS*5;
const MAX_TIME:Duration=Duration::from_secs(12*60);
const PAGE:usize=100;
static NEXT:AtomicU64=AtomicU64::new(1);

#[derive(Clone,Debug,Serialize)]
pub struct Candidate {pub asset_id:i64,pub rel_path:String,pub browse_session:Option<u64>,pub size:u64,pub reason:&'static str,pub group:Option<String>,pub score:Option<f64>}
#[derive(Clone)]
struct Input {id:i64,session:Option<u64>,rel:String,size:u64,mtime:SystemTime,is_video:bool,screenshot_metadata:bool,expected_sha:Option<String>}
impl Input {fn candidate(&self,reason:&'static str,group:Option<String>,score:Option<f64>)->Candidate{Candidate{asset_id:self.id,rel_path:self.rel.clone(),browse_session:self.session,size:self.size,reason,group,score}}}
#[derive(Clone,Default,Serialize)]
pub struct Progress {pub total:usize,pub examined:usize,pub hashed:usize,pub hashed_bytes:u64,pub decoded:usize,pub decode_skipped:usize,pub photos_total:usize,pub dimensions_checked:usize,pub dimensions_unknown:usize,pub low_texture:usize,pub not_examined:usize,pub skipped:usize,pub result_count:usize,pub limited:bool,pub done:bool,pub cancelled:bool}
#[derive(Default)]
struct Snapshot {progress:Progress,results:Vec<Candidate>,proofs:HashMap<(i64,String,Option<u64>),CleanupProof>}
struct Scan {token:u64,session:u64,root:PathBuf,stop:Arc<AtomicBool>,snapshot:Arc<Mutex<Snapshot>>}
#[derive(Default)]
pub struct CleanupState(Mutex<Option<Scan>>);
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq,Hash)]
pub(crate) struct CleanupRef{pub asset_id:i64,pub rel_path:String,pub browse_session:Option<u64>}
#[derive(Clone,Debug)]
pub(crate) struct CleanupProof{pub asset_id:i64,pub rel_path:String,pub browse_session:Option<u64>,pub size:u64,pub modified:SystemTime,pub expected_sha:Option<String>,pub file_identity:Option<(u32,u64)>}
#[cfg(windows)]
pub(crate) fn cleanup_file_identity(f:&File)->Option<(u32,u64)>{
    use std::os::windows::io::AsRawHandle;
    #[link(name="kernel32")] unsafe extern "system"{fn GetFileInformationByHandle(handle:*mut std::ffi::c_void,info:*mut u32)->i32;}
    let mut info=[0u32;13];if unsafe{GetFileInformationByHandle(f.as_raw_handle(),info.as_mut_ptr())}==0{return None}
    Some((info[7],(u64::from(info[11])<<32)|u64::from(info[12])))
}
#[cfg(not(windows))]
pub(crate) fn cleanup_file_identity(_f:&File)->Option<(u32,u64)>{None}
/// Caller holds AppState, preventing a concurrent cleanup_start. A stop
/// request is not completion; do not mutate the same root until worker ends.
pub(crate) fn cleanup_idle(cleanup:&CleanupState,a:&crate::state::Archive)->bool{
    cleanup.0.lock().ok().is_some_and(|registry|registry.as_ref().is_none_or(|scan|scan.root!=a.root||scan.snapshot.lock().ok().is_some_and(|s|s.progress.done)))
}
/// Analyzed candidate membership plus current archive/session, not deletion
/// authority. A caller must re-open by held identity and recheck bytes.
pub(crate) fn deletion_candidates(cleanup:&CleanupState,a:&crate::state::Archive,token:u64,refs:&[CleanupRef])->Result<Vec<CleanupProof>,String>{
    if refs.is_empty()||refs.len()>500{return Err("Недопустимое число выбранных файлов".into())}
    let registry=cleanup.0.lock().map_err(|_|"Анализ недоступен")?;
    let scan=current_scan(registry.as_ref(),token,a.browse.session,&a.root).ok_or("Анализ больше не актуален")?;
    resolve_candidate_proofs(scan,refs)
}
fn current_scan<'a>(scan:Option<&'a Scan>,token:u64,session:u64,root:&Path)->Option<&'a Scan>{scan.filter(|s|s.token==token&&s.session==session&&s.root==root)}
fn resolve_candidate_proofs(scan:&Scan,refs:&[CleanupRef])->Result<Vec<CleanupProof>,String>{
    let snapshot=scan.snapshot.lock().map_err(|_|"Анализ недоступен")?;
    if !snapshot.progress.done{return Err("Дождитесь завершения актуального анализа".into())}
    let actual=snapshot.results.iter().map(|c|(c.asset_id,c.rel_path.as_str(),c.browse_session)).collect::<HashSet<_>>();
    let mut selected=HashSet::new();let mut proofs=Vec::new();
    for r in refs{let key=(r.asset_id,r.rel_path.clone(),r.browse_session);if !selected.insert(key.clone())||!actual.contains(&(r.asset_id,r.rel_path.as_str(),r.browse_session)){return Err("Файл не входит в актуальные результаты".into())}
        proofs.push(snapshot.proofs.get(&key).filter(|p|p.file_identity.is_some()).ok_or("Не удалось подтвердить исходный файл")?.clone());
    }Ok(proofs)
}
#[derive(Serialize)]
pub struct Start {pub token:u64}
#[derive(Serialize)]
pub struct Poll {pub progress:Progress,pub candidates:Vec<Candidate>,pub next:usize}
fn stopped(stop:&AtomicBool,browse:&AtomicBool)->bool{stop.load(Ordering::Acquire)||browse.load(Ordering::Acquire)}
fn screenshot_hint(path:&str)->bool{let name=Path::new(path).file_stem().and_then(|s|s.to_str()).unwrap_or("").to_lowercase();["screenshot","screen shot","screen_shot","снимок экрана","скриншот"].iter().any(|s|name==*s||name.strip_prefix(*s).is_some_and(|r|r.starts_with([' ', '_','-','('])||r.chars().next().is_some_and(|c|c.is_ascii_digit())))}
/// Only extract dimensions from bounded, signature-checked format headers.
/// Never infer original resolution from a thumbnail or arbitrary HEIF ispe
/// property (which may belong to a tile rather than the primary image).
fn bmff_boxes(mut data:&[u8])->Vec<(&[u8],&[u8])>{
    let mut out=Vec::new();
    while data.len()>=8&&out.len()<4096{
        let n=u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        let (n,header)=if n==1&&data.len()>=16{(u64::from_be_bytes(data[8..16].try_into().unwrap()).try_into().unwrap_or(usize::MAX),16)}else if n==0{(data.len(),8)}else{(n,8)};
        if n<header||n>data.len(){break}
        out.push((&data[4..8],&data[header..n]));data=&data[n..];
    }out
}
/// HEIF dimensions only from the primary item's actual ispe association.
/// A thumbnail/tile ispe, unsupported ipma version or ambiguous property
/// is explicitly unknown, not a fabricated small-image classification.
fn heif_dimensions(data:&[u8])->Option<(u32,u32)>{
    let boxes=bmff_boxes(data);let ftyp=boxes.iter().find(|(k,_)|*k==b"ftyp")?.1;
    if !ftyp.chunks_exact(4).enumerate().any(|(i,b)|i!=1&&matches!(b,b"heic"|b"heix"|b"hevc"|b"hevx"|b"mif1"|b"msf1"|b"avif"|b"avis")){return None}
    let meta=boxes.iter().find(|(k,_)|*k==b"meta")?.1.get(4..)?;
    let meta=bmff_boxes(meta);let pitm=meta.iter().find(|(k,_)|*k==b"pitm")?.1;
    let u16at=|d:&[u8],p:usize|->Option<u32>{Some(u16::from_be_bytes(d.get(p..p+2)?.try_into().ok()?) as u32)};
    let u32at=|d:&[u8],p:usize|->Option<u32>{Some(u32::from_be_bytes(d.get(p..p+4)?.try_into().ok()?))};
    let id=match *pitm.first()?{0=>u16at(pitm,4)?,1=>u32at(pitm,4)?,_=>return None};
    let iprp=bmff_boxes(meta.iter().find(|(k,_)|*k==b"iprp")?.1);
    let props=bmff_boxes(iprp.iter().find(|(k,_)|*k==b"ipco")?.1);
    let mut found=None;
    for (_,ipma) in iprp.iter().filter(|(k,_)|*k==b"ipma"){
        let version=*ipma.first()?;if version>1{return None}let wide=ipma.get(3)?&1!=0;let count=u32at(ipma,4)?;if count>4096{return None}let mut p=8;
        for _ in 0..count{
            let iid=if version==0{let x=u16at(ipma,p)?;p+=2;x}else{let x=u32at(ipma,p)?;p+=4;x};
            let n=*ipma.get(p)? as usize;p+=1;
            for _ in 0..n{
                let idx=if wide{let x=u16at(ipma,p)?&0x7fff;p+=2;x}else{let x=u32::from(*ipma.get(p)?)&0x7f;p+=1;x};
                if iid!=id||idx==0{continue}
                let (kind,prop)=props.get(idx as usize-1)?;
                if *kind==b"ispe"{let wh=(u32at(prop,4)?,u32at(prop,8)?);if found.is_some_and(|v|v!=wh){return None}found=Some(wh);}
            }
        }
    }found
}
fn dimensions(data:&[u8])->Option<(u32,u32)>{
    let be=|p:usize|->Option<u32>{Some(u32::from_be_bytes(data.get(p..p+4)?.try_into().ok()?))};
    let le=|p:usize|->Option<u32>{Some(u32::from_le_bytes(data.get(p..p+4)?.try_into().ok()?))};
    let le16=|p:usize|->Option<u32>{Some(u16::from_le_bytes(data.get(p..p+2)?.try_into().ok()?) as u32)};
    let be16=|p:usize|->Option<u32>{Some(u16::from_be_bytes(data.get(p..p+2)?.try_into().ok()?) as u32)};
    let wh=if data.starts_with(b"\x89PNG\r\n\x1a\n")&&data.get(12..16)==Some(b"IHDR"){(be(16)?,be(20)?)}
    else if data.starts_with(b"GIF87a")||data.starts_with(b"GIF89a"){(le16(6)?,le16(8)?)}
    else if data.starts_with(b"BM")&&le(14)?>=40{(le(18)? as i32 as u32,(le(22)? as i32).unsigned_abs())}
    else if data.starts_with(b"RIFF")&&data.get(8..12)==Some(b"WEBP"){
        match data.get(12..16)?{
            b"VP8X"=>{let d=data.get(24..30)?;(1+u32::from_le_bytes([d[0],d[1],d[2],0]),1+u32::from_le_bytes([d[3],d[4],d[5],0]))},
            b"VP8L" if data.get(20)==Some(&0x2f)=>{let b=le(21)?;((b&0x3fff)+1,((b>>14)&0x3fff)+1)},
            b"VP8 " if data.get(23..26)==Some(&[0x9d,1,0x2a])=>(le16(26)?&0x3fff,le16(28)?&0x3fff),
            _=>return None
        }
    }else if data.starts_with(&[0xff,0xd8]){
        let mut p=2;loop{if *data.get(p)?!=0xff{return None}while data.get(p)==Some(&0xff){p+=1;}let marker=*data.get(p)?;p+=1;
            if matches!(marker,0xd9|0xda){return None}if marker==0x01||matches!(marker,0xd0..=0xd7){continue}
            let len=be16(p)? as usize;if len<2{return None}
            if matches!(marker,0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf){if len<8{return None}break (be16(p+5)?,be16(p+3)?)}
            p=p.checked_add(len)?;
        }
    }else{heif_dimensions(data)?};
    (wh.0>0&&wh.1>0&&wh.0<=100_000&&wh.1<=100_000).then_some(wh)
}
fn original_dimensions(file:&mut File)->Option<(u32,u32)>{use std::io::{Seek,SeekFrom};file.seek(SeekFrom::Start(0)).ok()?;let mut bytes=Vec::new();(&mut *file).take(4096).read_to_end(&mut bytes).ok()?;if let Some(wh)=dimensions(&bytes){return Some(wh)}if bytes.len()<4096{return None}file.take(252*1024).read_to_end(&mut bytes).ok()?;dimensions(&bytes)}
fn small_dimensions(w:u32,h:u32)->bool{w.max(h)<=640&&w.min(h)<=480}
fn screenshot_dimensions(path:&str,w:u32,h:u32)->bool{
    Path::new(path).extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("png"))&&matches!((w.min(h),w.max(h)),(750,1334)|(828,1792)|(1125,2436)|(1242,2208)|(1242,2688)|(1170,2532)|(1179,2556)|(1284,2778)|(1290,2796)|(1206,2622)|(1320,2868))
}
/// Flat-color and low-contrast samples don't prove lack of focus. Return
/// None for these, rather than turning blue skies and clean graphics into
/// automatic blur recommendations.
fn focus_score(buf:&[u8],w:usize,h:usize,c:usize)->Option<f64>{
    let raw=blur_score(buf,w,h,c)?;
    let y=|i:usize|if c<3{buf[i*c] as f64}else{0.299*buf[i*c] as f64+0.587*buf[i*c+1] as f64+0.114*buf[i*c+2] as f64};
    let n=(w*h) as f64;let mut sum=0.;let mut ss=0.;let mut gradients=0usize;
    for r in 0..h{for x in 0..w{let v=y(r*w+x);sum+=v;ss+=v*v;if x>0&&(v-y(r*w+x-1)).abs()>4.{gradients+=1}if r>0&&(v-y((r-1)*w+x)).abs()>4.{gradients+=1}}}
    (ss/n-(sum/n).powi(2)>=144.&&gradients as f64/n>=0.025).then_some(raw)
}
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
fn inspect_png(data:&str)->Option<Option<f64>>{
    use base64::Engine;
    let p=data.strip_prefix("data:image/png;base64,")?;if p.len()>2*1024*1024{return None}
    let raw=base64::engine::general_purpose::STANDARD.decode(p).ok()?;let mut d=png::Decoder::new(Cursor::new(raw));d.set_transformations(png::Transformations::EXPAND|png::Transformations::STRIP_16);
    let mut r=d.read_info().ok()?;if r.info().width>256||r.info().height>256{return None}let len=r.output_buffer_size()?;if len>256*256*4{return None}let mut bytes=vec![0;len];let info=r.next_frame(&mut bytes).ok()?;
    let channels=match info.color_type{png::ColorType::Grayscale=>1,png::ColorType::GrayscaleAlpha=>2,png::ColorType::Rgb=>3,png::ColorType::Rgba=>4,_=>return None};Some(focus_score(&bytes[..info.buffer_size()],info.width as usize,info.height as usize,channels))
}
/// Only already-small PNGs: never allocate/decode a full-resolution photo.
/// Native still decoder handles supported HEIC/HEIF/AVIF. Larger PNGs and JPEG are reported as not evaluated.
fn png_original_score(file:&mut File,input:&Input,stop:&AtomicBool,browse:&AtomicBool,deadline:Instant)->Option<Option<f64>>{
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
    if !stable(file,input)||stopped(stop,browse)||Instant::now()>=deadline{return None}Some(focus_score(&sample,tw,th,c))
}
fn publish(snapshot:&Mutex<Snapshot>,p:&mut Progress,candidates:Vec<Candidate>){if let Ok(mut s)=snapshot.lock(){let capacity=MAX_RESULTS.saturating_sub(s.results.len());if candidates.len()>capacity{p.limited=true} s.results.extend(candidates.into_iter().take(capacity));p.result_count=s.results.len();s.progress=p.clone();}}
fn run(root:PathBuf, inputs:Vec<Input>, bundle:Option<PathBuf>,stop:Arc<AtomicBool>,browse:Arc<AtomicBool>,snapshot:Arc<Mutex<Snapshot>>,initial_limited:bool){
    let deadline=Instant::now()+MAX_TIME;let mut progress=Progress{total:inputs.len(),photos_total:inputs.iter().filter(|i|!i.is_video).count(),not_examined:inputs.len(),limited:initial_limited,..Default::default()};
    let mut counts=HashMap::new();for i in &inputs{*counts.entry(i.size).or_insert(0usize)+=1;}
    let mut groups=HashMap::<(u64,String),usize>::new();let mut shown=HashSet::<(u64,String)>::new();let mut remaining=MAX_HASH_BYTES;let mut decode_attempts=0usize;
    #[cfg(windows)] let decoder=bundle.as_deref().and_then(crate::native_player::ThumbnailDecoder::new);
    #[cfg(not(windows))] let _=bundle;
    for (index,input) in inputs.iter().enumerate(){
        if stopped(&stop,&browse){progress.cancelled=true;break}if Instant::now()>=deadline{progress.limited=true;break}
        let mut results=Vec::new();let mut actual_sha=None;progress.examined+=1;progress.not_examined=progress.total-progress.examined;
        let Some((path,mut holds))=crate::folder_browse::checked_browse_path(&root,&input.rel)else{progress.skipped+=1;publish(&snapshot,&mut progress,results);continue};
        let Some(file)=holds.last_mut()else{progress.skipped+=1;publish(&snapshot,&mut progress,results);continue};
        if !stable(file,input){progress.skipped+=1;publish(&snapshot,&mut progress,results);continue}
        if counts.get(&input.size).copied().unwrap_or(0)>1 {
            if input.size<=remaining{let old=remaining;let hash=hash_file(file,input,&stop,&browse,deadline,&mut remaining);progress.hashed_bytes+=old-remaining;
                if let Some(hash)=hash{actual_sha=Some(hash.clone());progress.hashed+=1;let key=(input.size,hash);if let Some(&first)=groups.get(&key){if shown.insert(key.clone()){results.push(inputs[first].candidate("duplicate",Some(key.1.clone()),None))}results.push(input.candidate("duplicate",Some(key.1.clone()),None));}else{groups.insert(key,index);}}
                else{progress.skipped+=1;publish(&snapshot,&mut progress,results);continue}
            }else{progress.limited=true;}
        }
        if small_file(input){results.push(input.candidate("small_file",None,None));}
        if !input.is_video&&input.screenshot_metadata{results.push(input.candidate("screenshot_metadata",None,None));}else if !input.is_video&&screenshot_hint(&input.rel){results.push(input.candidate("screenshot_hint",None,None));}
        if !input.is_video{
            if let Some((w,h))=original_dimensions(file){progress.dimensions_checked+=1;if small_dimensions(w,h){results.push(input.candidate("small_dimensions",None,Some((u64::from(w)*u64::from(h)) as f64)));}if !input.screenshot_metadata&&!screenshot_hint(&input.rel)&&screenshot_dimensions(&input.rel,w,h){results.push(input.candidate("screenshot_dimensions",None,None));}}else{progress.dimensions_unknown+=1;}
            #[cfg(windows)] {
                let is_png=Path::new(&input.rel).extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("png"));
                if decode_attempts<MAX_DECODE&&Instant::now()<deadline&&!stopped(&stop,&browse){
                    decode_attempts+=1;
                    let score=if is_png{png_original_score(file,input,&stop,&browse,deadline)}else{None}
                        .or_else(||crate::archive_preview::native_image(&path,256).as_deref().and_then(inspect_png))
                        .or_else(||if crate::native_player::thumbnail_supports(&input.rel){decoder.as_ref().and_then(|d|d.frame_png(file.try_clone().ok()?,&input.rel,256,stop.clone(),deadline)).as_deref().and_then(inspect_png)}else{None});
                    if let Some(score)=score{if stable(file,input){if let Some(score)=score{progress.decoded+=1;if score<20.{results.push(input.candidate("blur_hint",None,Some(score.round())));}}else{progress.low_texture+=1;}}else{progress.decode_skipped+=1;}}
                    else{progress.decode_skipped+=1;}
                }else{progress.decode_skipped+=1;}
            }
            #[cfg(not(windows))] {progress.decode_skipped+=1;}
        }
        if stopped(&stop,&browse){progress.cancelled=true;break}if !stable(file,input){progress.skipped+=1;results.clear()}else if let Ok(mut snap)=snapshot.lock(){snap.proofs.insert((input.id,input.rel.clone(),input.session),CleanupProof{asset_id:input.id,rel_path:input.rel.clone(),browse_session:input.session,size:input.size,modified:input.mtime,expected_sha:actual_sha.or_else(||input.expected_sha.clone()),file_identity:cleanup_file_identity(file)});}
        publish(&snapshot,&mut progress,results);
        if index%8==0{std::thread::sleep(Duration::from_millis(12));}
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
    let screenshots:HashSet<i64>=a.catalog.list_apple_media_subtypes().map_err(|_|"Catalog unavailable")?.into_iter().filter(|x|x.kind=="screenshot").map(|x|x.asset_id).collect();
    let hidden:HashSet<_>=library.iter().filter(|x|x.hidden).map(|x|x.rel_path.replace('\\',"/").to_lowercase()).collect();
    let known:HashMap<_,_>=library.into_iter().filter(|x|!x.hidden).map(|x|(x.rel_path.replace('\\',"/").to_lowercase(),x)).collect();
    let rows=a.browse.rows();let limited=status.limited||rows.len()>MAX_ROWS;let session=a.browse.session;
    let inputs=rows.into_iter().filter_map(|r|{
        let key=r.rel.to_lowercase();if hidden.contains(&key){return None}let grant=authorize_media(a,r.id,&r.rel,Some(session))?;let mtime=grant.modified?;
        let catalog=known.get(&key).filter(|x|x.size==r.size&&x.rel_path==r.rel);
        Some(Input{id:catalog.map_or(r.id,|x|x.asset_id),session:if catalog.is_some(){None}else{Some(session)},rel:r.rel,size:r.size,mtime,is_video:r.is_video,screenshot_metadata:catalog.is_some_and(|x|x.resource_kind=="original"&&screenshots.contains(&x.asset_id)),expected_sha:catalog.map(|x|x.sha256.clone())})
    }).take(MAX_ROWS).collect::<Vec<_>>();
    let root=a.root.clone();let browse=a.browse.cancel_flag();let token=NEXT.fetch_add(1,Ordering::Relaxed);let stop=Arc::new(AtomicBool::new(false));let snapshot=Arc::new(Mutex::new(Snapshot{progress:Progress{total:inputs.len(),photos_total:inputs.iter().filter(|i|!i.is_video).count(),not_examined:inputs.len(),limited,..Default::default()},results:Vec::new(),proofs:HashMap::new()}));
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
 #[test]fn stopped_scan_only_returns_finished_proven_candidates(){
    let r=CleanupRef{asset_id:5,rel_path:"imported/a.png".into(),browse_session:None};
    let input=Input{id:5,session:None,rel:r.rel_path.clone(),size:3,mtime:SystemTime::UNIX_EPOCH,is_video:false,screenshot_metadata:true,expected_sha:None};
    let proof=CleanupProof{asset_id:5,rel_path:r.rel_path.clone(),browse_session:None,size:3,modified:input.mtime,expected_sha:None,file_identity:Some((1,2))};
    let snap=Arc::new(Mutex::new(Snapshot::default()));
    let scan=Scan{token:1,session:2,root:PathBuf::from("synthetic"),stop:Arc::new(AtomicBool::new(true)),snapshot:snap.clone()};
    {let mut s=snap.lock().unwrap();s.results.push(input.candidate("screenshot_metadata",None,None));s.proofs.insert((r.asset_id,r.rel_path.clone(),r.browse_session),proof);}
    assert!(current_scan(Some(&scan),1,2,Path::new("synthetic")).is_some());
    assert!(current_scan(None,1,2,Path::new("synthetic")).is_none());
    assert!(current_scan(Some(&scan),9,2,Path::new("synthetic")).is_none());
    assert!(current_scan(Some(&scan),1,9,Path::new("synthetic")).is_none());
    assert!(current_scan(Some(&scan),1,2,Path::new("other")).is_none());
    assert!(resolve_candidate_proofs(&scan,std::slice::from_ref(&r)).is_err());
    {let mut s=snap.lock().unwrap();s.progress.done=true;s.progress.cancelled=true;}
    assert_eq!(resolve_candidate_proofs(&scan,std::slice::from_ref(&r)).unwrap()[0].file_identity,Some((1,2)));
    let fake=CleanupRef{asset_id:6,..r.clone()};assert!(resolve_candidate_proofs(&scan,&[fake]).is_err());
    assert!(resolve_candidate_proofs(&scan,&[r.clone(),r.clone()]).is_err());
    snap.lock().unwrap().proofs.clear();assert!(resolve_candidate_proofs(&scan,&[r]).is_err());
 }
 #[test]fn dimensions_are_original_headers_not_thumbnail_sizes(){
    let mut png=b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();png.extend_from_slice(&320u32.to_be_bytes());png.extend_from_slice(&240u32.to_be_bytes());assert_eq!(dimensions(&png),Some((320,240)));assert!(small_dimensions(320,240));assert!(!small_dimensions(4032,3024));assert!(screenshot_dimensions("IMG_1245.PNG",1179,2556));assert!(!screenshot_dimensions("IMG_1245.JPG",1179,2556));
    let jpeg=[0xff,0xd8,0xff,0xc0,0,8,8,0x0b,0xd0,0x0f,0xc0,1];assert_eq!(dimensions(&jpeg),Some((4032,3024)));assert!(dimensions(&jpeg[..8]).is_none());
    let mut webp=b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();webp.extend_from_slice(&[0xff,0x03,0,0xff,0x02,0]);assert_eq!(dimensions(&webp),Some((1024,768)));
 }
 #[test]fn heif_uses_primary_exact_property_not_tile(){
    fn bx(kind:&[u8;4],body:&[u8])->Vec<u8>{let mut v=((body.len()+8) as u32).to_be_bytes().to_vec();v.extend_from_slice(kind);v.extend_from_slice(body);v}
    fn size(w:u32,h:u32)->Vec<u8>{let mut p=vec![0;4];p.extend_from_slice(&w.to_be_bytes());p.extend_from_slice(&h.to_be_bytes());bx(b"ispe",&p)}
    let mut data=bx(b"ftyp",b"heic\0\0\0\0mif1");
    let mut props=size(256,256);props.extend(size(4032,3024));let mut iprp=bx(b"ipco",&props);
    iprp.extend(bx(b"ipma",&[0,0,0,0,0,0,0,2,0,1,1,1,0,2,1,2]));let mut meta=vec![0;4];meta.extend(bx(b"pitm",&[0,0,0,0,0,2]));meta.extend(bx(b"iprp",&iprp));data.extend(bx(b"meta",&meta));
    assert_eq!(dimensions(&data),Some((4032,3024)));assert!(dimensions(&data[..data.len()-2]).is_none());
 }
 #[test]fn focus_does_not_label_flat_pixels_as_blurry(){
    let flat=vec![50;64*64];assert_eq!(focus_score(&flat,64,64,1),None);
    let smooth=(0..64*64).map(|i|(128.+90.*((i%64) as f64*std::f64::consts::TAU/32.).sin()) as u8).collect::<Vec<_>>();
    let edge=(0..64*64).map(|i|if (i%64+i/64)%2==0{0}else{255}).collect::<Vec<_>>();
    assert!(focus_score(&smooth,64,64,1).unwrap()<20.);assert!(focus_score(&edge,64,64,1).unwrap()>20.);
 }
 #[test]fn screenshot_is_filename_hint_only(){assert!(screenshot_hint("a/Screenshot_2026.png"));assert!(screenshot_hint("Снимок экрана 1.jpg"));assert!(!screenshot_hint("IMG_1234.PNG"));assert!(!screenshot_hint("screenshotschool.png"));}
 #[test]fn low_laplacian_is_only_a_candidate(){let flat=vec![60u8;64*64];let edge=(0..64*64).map(|i|if (i%64+i/64)%2==0{0}else{255}).collect::<Vec<_>>();assert_eq!(blur_score(&flat,64,64,1),Some(0.));assert!(blur_score(&edge,64,64,1).unwrap()>20.);assert_eq!(blur_score(&flat,500,1,1),None)}
 #[test]fn scan_groups_exact_bytes_and_does_not_group_same_size_different_content(){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();let mut inputs=Vec::new();
    for (n,bytes) in [("a.jpg",b"abc"),("b.jpg",b"abc"),("c.jpg",b"abd")]{let path=root.join(n);std::fs::write(&path,bytes).unwrap();let m=std::fs::metadata(&path).unwrap();inputs.push(Input{id:-(inputs.len() as i64)-1,session:Some(1),rel:n.into(),size:m.len(),mtime:m.modified().unwrap(),is_video:false,screenshot_metadata:n=="c.jpg",expected_sha:None});}
    let out=Arc::new(Mutex::new(Snapshot::default()));run(root.clone(),inputs,None,Arc::new(AtomicBool::new(false)),Arc::new(AtomicBool::new(false)),out.clone(),false);
    let out=out.lock().unwrap();assert!(out.progress.done);assert_eq!(out.progress.hashed,3);assert!(out.results.iter().any(|r|r.reason=="screenshot_metadata"&&r.rel_path=="c.jpg"));assert_eq!(out.progress.photos_total,3);assert_eq!(out.progress.not_examined,0);let dup=out.results.iter().filter(|r|r.reason=="duplicate").collect::<Vec<_>>();assert_eq!(dup.len(),2);assert_eq!(dup[0].group,dup[1].group);assert!(dup.iter().all(|r|r.rel_path!="c.jpg"));assert_eq!(std::fs::read(root.join("a.jpg")).unwrap(),b"abc");assert_eq!(std::fs::read(root.join("c.jpg")).unwrap(),b"abd");
 }
 #[test]fn exact_hash_is_actual_bytes_and_cancelled_or_changed_refused(){let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("synthetic.jpg");std::fs::write(&path,b"abc").unwrap();let m=std::fs::metadata(&path).unwrap();let input=Input{id:-1,session:Some(1),rel:"synthetic.jpg".into(),size:3,mtime:m.modified().unwrap(),is_video:false,screenshot_metadata:false,expected_sha:None};let stop=AtomicBool::new(false);let browse=AtomicBool::new(false);let mut remaining=4;assert_eq!(hash_file(&mut File::open(&path).unwrap(),&input,&stop,&browse,Instant::now()+Duration::from_secs(1),&mut remaining).as_deref(),Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));assert_eq!(remaining,1);stop.store(true,Ordering::Release);assert!(hash_file(&mut File::open(&path).unwrap(),&input,&stop,&browse,Instant::now()+Duration::from_secs(1),&mut 10).is_none());assert_eq!(std::fs::read(&path).unwrap(),b"abc");}
}