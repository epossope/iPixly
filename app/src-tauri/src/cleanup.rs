//! Explicit, read-only cleanup recommendations. Never changes files, catalog or queue.
use crate::{archive_preview::authorize_media,state::AppState};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{collections::{HashMap,HashSet},fs::File,io::{Cursor,Read,Seek,SeekFrom},path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::{Duration,Instant,SystemTime}};
use tauri::{AppHandle,Manager,State,WebviewWindow};

const MAX_ROWS:usize=20_000;
const MAX_HASH_BYTES:u64=8*1024*1024*1024;
const PREFILTER_BLOCK:usize=4096;
const MAX_DECODE:usize=20_000;
const MAX_RESULTS:usize=MAX_ROWS*6;
const MAX_SIMILAR_CHECKS:usize=300_000;
const MAX_SIMILAR_PER_ITEM:usize=512;
const MAX_TIME:Duration=Duration::from_secs(12*60);
const PAGE:usize=100;
static NEXT:AtomicU64=AtomicU64::new(1);

#[derive(Clone,Debug,Serialize)]
pub struct Candidate {pub asset_id:i64,pub rel_path:String,pub browse_session:Option<u64>,pub size:u64,pub reason:&'static str,pub group:Option<String>,pub score:Option<f64>}
#[derive(Clone)]
struct Input {id:i64,session:Option<u64>,rel:String,size:u64,mtime:SystemTime,identity:Option<(u32,u64)>,is_video:bool,screenshot_metadata:bool,expected_sha:Option<String>}
impl Input {fn candidate(&self,reason:&'static str,group:Option<String>,score:Option<f64>)->Candidate{Candidate{asset_id:self.id,rel_path:self.rel.clone(),browse_session:self.session,size:self.size,reason,group,score}}}
#[derive(Clone,Default,Serialize)]
pub struct Progress {pub total:usize,pub examined:usize,pub hashed:usize,pub hashed_bytes:u64,pub prefiltered:usize,pub prefilter_bytes:u64,pub hash_skipped:usize,pub similar_checked:usize,pub similar_comparisons:usize,pub similar_limited:bool,pub decoded:usize,pub decode_skipped:usize,pub photos_total:usize,pub dimensions_checked:usize,pub dimensions_unknown:usize,pub low_texture:usize,pub not_examined:usize,pub skipped:usize,pub result_count:usize,pub limited:bool,pub done:bool,pub cancelled:bool}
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
pub(crate) struct CleanupPlan{pub selected:Vec<CleanupProof>,pub retained:Vec<CleanupProof>}
pub(crate) fn deletion_candidates(cleanup:&CleanupState,a:&crate::state::Archive,token:u64,refs:&[CleanupRef])->Result<CleanupPlan,String>{
    if refs.is_empty()||refs.len()>500{return Err("Недопустимое число выбранных файлов".into())}
    let registry=cleanup.0.lock().map_err(|_|"Анализ недоступен")?;
    let scan=current_scan(registry.as_ref(),token,a.browse.session,&a.root).ok_or("Анализ больше не актуален")?;
    let selected=resolve_candidate_proofs(scan,refs)?;
    let retained=retained_duplicate_proofs(scan,refs)?;
    Ok(CleanupPlan{selected,retained})
}
/// Caller holds AppState and writer gate, after exact handle moves only.
pub(crate) fn forget_moved_candidates(cleanup:&CleanupState,a:&crate::state::Archive,token:u64,moved:&[CleanupRef])->Option<usize>{
    let registry=cleanup.0.lock().ok()?;
    let scan=current_scan(registry.as_ref(),token,a.browse.session,&a.root)?;
    let mut s=scan.snapshot.lock().ok()?;
    if !s.progress.done{return None}
    let ids=moved.iter().map(|r|(r.asset_id,r.rel_path.clone(),r.browse_session)).collect::<HashSet<_>>();
    s.results.retain(|c|!ids.contains(&(c.asset_id,c.rel_path.clone(),c.browse_session)));
    s.proofs.retain(|k,_|!ids.contains(k));
    // Preserve every remaining duplicate membership, even singleton keepers.
    // The last remaining member may not be removed through cleanup.
    s.progress.result_count=s.results.len();
    Some(s.results.len())
}
fn current_scan<'a>(scan:Option<&'a Scan>,token:u64,session:u64,root:&Path)->Option<&'a Scan>{scan.filter(|s|s.token==token&&s.session==session&&s.root==root)}
fn resolve_candidate_proofs(scan:&Scan,refs:&[CleanupRef])->Result<Vec<CleanupProof>,String>{
    let snapshot=scan.snapshot.lock().map_err(|_|"Анализ недоступен")?;
    if !snapshot.progress.done{return Err("Дождитесь завершения актуального анализа".into())}
    let actual=snapshot.results.iter().filter(|c|c.reason!="similar_hint").map(|c|(c.asset_id,c.rel_path.as_str(),c.browse_session)).collect::<HashSet<_>>();
    let mut selected=HashSet::new();let mut proofs=Vec::new();
    for r in refs{let key=(r.asset_id,r.rel_path.clone(),r.browse_session);if !selected.insert(key.clone())||!actual.contains(&(r.asset_id,r.rel_path.as_str(),r.browse_session)){return Err("Файл не входит в актуальные результаты".into())}
        proofs.push(snapshot.proofs.get(&key).filter(|p|p.file_identity.is_some()).ok_or("Не удалось подтвердить исходный файл")?.clone());
    }Ok(proofs)
}
// Cleanup always leaves a separately proven exact copy of each touched
// duplicate group; manual deletion of an entire group is a different UI.
// Choose a deterministic unselected representative; a stale one requires
// a fresh scan rather than silently moving the last known original.
fn retained_duplicate_proofs(scan:&Scan,refs:&[CleanupRef])->Result<Vec<CleanupProof>,String>{
    let s=scan.snapshot.lock().map_err(|_|"Анализ недоступен")?;
    if !s.progress.done{return Err("Дождитесь завершения анализа.".into())}
    let selected=refs.iter().map(|r|(r.asset_id,r.rel_path.as_str(),r.browse_session)).collect::<HashSet<_>>();
    let selected_ids=refs.iter().filter_map(|r|s.proofs.get(&(r.asset_id,r.rel_path.clone(),r.browse_session)).and_then(|p|p.file_identity)).collect::<HashSet<_>>();
    let mut touched=HashSet::<(u64,&str)>::new();
    for c in s.results.iter().filter(|c|c.reason=="duplicate"&&selected.contains(&(c.asset_id,c.rel_path.as_str(),c.browse_session))){
        let sha=c.group.as_deref().ok_or("Группа точных копий не подтверждена. Повторите анализ.")?;
        if !s.proofs.get(&(c.asset_id,c.rel_path.clone(),c.browse_session)).is_some_and(|p|p.size==c.size&&p.expected_sha.as_deref()==Some(sha)&&p.file_identity.is_some()){
            return Err("Группа точных копий изменилась. Повторите анализ.".into())
        }
        touched.insert((c.size,sha));
    }
    let mut retained=HashMap::<(u64,&str),CleanupProof>::new();
    for c in s.results.iter().filter(|c|c.reason=="duplicate"&&!selected.contains(&(c.asset_id,c.rel_path.as_str(),c.browse_session))){
        let Some(sha)=c.group.as_deref()else{continue};let key=(c.size,sha);
        if !touched.contains(&key){continue}
        let Some(proof)=s.proofs.get(&(c.asset_id,c.rel_path.clone(),c.browse_session)).filter(|p|p.size==c.size&&p.expected_sha.as_deref()==Some(sha)&&p.file_identity.is_some_and(|id|!selected_ids.contains(&id)))else{continue};
        if retained.get(&key).is_none_or(|previous|(proof.asset_id<0,proof.rel_path.as_str())<(previous.asset_id<0,previous.rel_path.as_str())){retained.insert(key,proof.clone());}
    }
    if retained.len()!=touched.len(){return Err("Оставьте хотя бы одну проверенную копию в каждой группе.".into())}
    let mut retained=retained.into_values().collect::<Vec<_>>();retained.sort_unstable_by(|a,b|a.rel_path.cmp(&b.rel_path));Ok(retained)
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
fn stable(file:&File,input:&Input)->bool{
    file.metadata().ok().is_some_and(|m|m.len()==input.size&&m.modified().ok()==Some(input.mtime))&&cleanup_file_identity(file)==input.identity
}
/// A prefilter is only a rejection key. Equal fingerprints do NOT establish
/// equal content; candidates must subsequently pass full SHA-256.
fn fingerprint_file(file:&mut File,input:&Input,stop:&AtomicBool,browse:&AtomicBool,deadline:Instant,remaining:&mut u64)->Option<[u8;32]>{
    if input.size==0||input.size.min((2*PREFILTER_BLOCK) as u64)>*remaining||!stable(file,input)||stopped(stop,browse)||Instant::now()>=deadline{return None}
    let mut buf=[0;2*PREFILTER_BLOCK];let mut h=Sha256::new();h.update(b"ipixly-ends-v1");
    h.update(input.size.to_le_bytes());
    let small=input.size<=(2*PREFILTER_BLOCK) as u64;
    let parts=if small{[(0,input.size as usize),(0,0)]}else{[(0,PREFILTER_BLOCK),(input.size-PREFILTER_BLOCK as u64,PREFILTER_BLOCK)]};
    for (offset,len) in parts{
        if len==0{continue}
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut read=0;
        while read<len{
            if stopped(stop,browse)||Instant::now()>=deadline{return None}
            let n=file.read(&mut buf[read..len]).ok()?;if n==0{return None}
            read+=n;*remaining=remaining.saturating_sub(n as u64);
        }
        h.update(&buf[..len]);
    }
    if !stable(file,input)||stopped(stop,browse)||Instant::now()>=deadline{return None}
    Some(h.finalize().into())
}
fn hash_file(file:&mut File,input:&Input,stop:&AtomicBool,browse:&AtomicBool,deadline:Instant,remaining:&mut u64)->Option<String>{
    if input.size==0||input.size>*remaining||!stable(file,input)||stopped(stop,browse)||Instant::now()>=deadline{return None}
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut buf=[0u8;128*1024];let mut size=0u64;let mut h=Sha256::new();
    while size<input.size{
        if stopped(stop,browse)||Instant::now()>=deadline{return None}
        let cap=(input.size-size).min(buf.len() as u64) as usize;let n=file.read(&mut buf[..cap]).ok()?;if n==0{return None}
        size+=n as u64;*remaining=(*remaining).saturating_sub(n as u64);h.update(&buf[..n]);
    }
    if file.read(&mut buf[..1]).ok()?!=0||!stable(file,input)||stopped(stop,browse)||Instant::now()>=deadline{return None}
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
// Conservative visual hints, not identity. Each group member must match
// its representative directly, never just a chain of similar neighbours.
#[derive(Clone)]
struct VisualSignature{hash:u128,w:usize,h:usize,colors:[u8;48]}
struct PhotoAnalysis{focus:Option<f64>,visual:Option<VisualSignature>}
fn analyze_pixels(buf:&[u8],w:usize,h:usize,c:usize)->PhotoAnalysis{
    let focus=focus_score(buf,w,h,c);
    let visual=if focus.is_some(){visual_signature(buf,w,h,c)}else{None};
    PhotoAnalysis{focus,visual}
}
fn visual_signature(buf:&[u8],w:usize,h:usize,c:usize)->Option<VisualSignature>{
    if w<32||h<32||w>256||h>256||!matches!(c,1|2|3|4)||buf.len()!=w*h*c{return None}
    // Transparency can represent different visual backgrounds, so no hint.
    if matches!(c,2|4)&&buf.chunks_exact(c).any(|p|p[c-1]!=255){return None}
    let rgb=|x:usize,y:usize|{let at=(y*w+x)*c;if c<3{[buf[at];3]}else{[buf[at],buf[at+1],buf[at+2]]}};
    let avg=|gx:usize,gy:usize,n:usize|{
        let mut sums=[0u32;3];
        // Fixed 4x4 samples per cell regardless of decoded dimensions.
        for y in 0..4{for x in 0..4{
            let px=((gx*8+2*x+1)*w/(n*8)).min(w-1);let py=((gy*8+2*y+1)*h/(n*8)).min(h-1);
            for (sum,v) in sums.iter_mut().zip(rgb(px,py)){*sum+=u32::from(v)}
        }}
        sums.map(|v|(v/16) as u8)
    };
    let mut gray=[0u32;81];
    for y in 0..9{for x in 0..9{let [r,g,b]=avg(x,y,9);gray[y*9+x]=299*u32::from(r)+587*u32::from(g)+114*u32::from(b);}}
    let mut hash=0u128;
    for y in 0..8{for x in 0..8{let at=y*9+x;let bit=y*8+x;
        if gray[at]>gray[at+1]{hash|=1u128<<bit}
        if gray[at]>gray[at+9]{hash|=1u128<<(64+bit)}
    }}
    // Degenerate gradients provide very weak fingerprints.
    if !(12..=116).contains(&hash.count_ones()){return None}
    let mut colors=[0u8;48];for y in 0..4{for x in 0..4{let at=(y*4+x)*3;colors[at..at+3].copy_from_slice(&avg(x,y,4));}}
    Some(VisualSignature{hash,w,h,colors})
}
fn visual_match(a:&VisualSignature,b:&VisualSignature)->Option<u32>{
    let distance=(a.hash^b.hash).count_ones();
    if distance>7{return None}
    let lhs=a.w*b.h;let rhs=b.w*a.h;
    if lhs.abs_diff(rhs)*100>lhs.max(rhs)*5{return None}
    let mut sum=0u32;
    for (x,y) in a.colors.iter().zip(b.colors){let d=x.abs_diff(y);if d>40{return None}sum+=u32::from(d);}
    (sum<=48*12).then_some(distance)
}
struct VisualRepresentative{input:usize,signature:VisualSignature,sha:Option<String>,shown:bool}
#[derive(Default)]
struct VisualIndex{reps:Vec<VisualRepresentative>,bins:HashMap<(u8,u16),Vec<usize>>,exact_seen:HashSet<String>,comparisons:usize,limited:bool}
impl VisualIndex{
    fn keys(hash:u128)->impl Iterator<Item=(u8,u16)>{(0..8u8).map(move|n|(n,(hash>>(u32::from(n)*16)) as u16))}
    fn add(&mut self,index:usize,signature:VisualSignature,sha:Option<&String>)->Option<(usize,bool,u32)>{
        // Keep only one representative for a fully hashed identical file.
        if let Some(sha)=sha{if !self.exact_seen.insert(sha.clone()){return None}}
        if self.comparisons>=MAX_SIMILAR_CHECKS{self.limited=true;return None}
        let mut seen=HashSet::new();let mut best:Option<(u32,usize)>=None;
        // <=7 differing bits guarantees at least one unchanged 16-bit bin.
        'bins:for key in Self::keys(signature.hash){
            if let Some(ids)=self.bins.get(&key){for &id in ids{
                if seen.contains(&id){continue}
                if seen.len()>=MAX_SIMILAR_PER_ITEM||self.comparisons>=MAX_SIMILAR_CHECKS{self.limited=true;break 'bins}
                seen.insert(id);self.comparisons+=1;
                let rep=&self.reps[id];
                if sha.is_some()&&sha==rep.sha.as_ref(){continue}
                if let Some(distance)=visual_match(&signature,&rep.signature){
                    if best.is_none_or(|old|(distance,id)<old){best=Some((distance,id));}
                }
            }}
        }
        if let Some((distance,id))=best{
            let rep=&mut self.reps[id];let first=!rep.shown;rep.shown=true;
            return Some((rep.input,first,distance))
        }
        let id=self.reps.len();for key in Self::keys(signature.hash){self.bins.entry(key).or_default().push(id)}
        self.reps.push(VisualRepresentative{input:index,signature,sha:sha.cloned(),shown:false});None
    }
}
#[cfg(windows)]
fn inspect_png(data:&str)->Option<PhotoAnalysis>{
    use base64::Engine;
    let p=data.strip_prefix("data:image/png;base64,")?;if p.len()>2*1024*1024{return None}
    let raw=base64::engine::general_purpose::STANDARD.decode(p).ok()?;let mut d=png::Decoder::new(Cursor::new(raw));d.set_transformations(png::Transformations::EXPAND|png::Transformations::STRIP_16);
    let mut r=d.read_info().ok()?;if r.info().width>256||r.info().height>256{return None}let len=r.output_buffer_size()?;if len>256*256*4{return None}let mut bytes=vec![0;len];let info=r.next_frame(&mut bytes).ok()?;
    let channels=match info.color_type{png::ColorType::Grayscale=>1,png::ColorType::GrayscaleAlpha=>2,png::ColorType::Rgb=>3,png::ColorType::Rgba=>4,_=>return None};Some(analyze_pixels(&bytes[..info.buffer_size()],info.width as usize,info.height as usize,channels))
}
/// Only already-small PNGs: never allocate/decode a full-resolution photo.
/// Native still decoder handles supported HEIC/HEIF/AVIF. Larger PNGs and JPEG are reported as not evaluated.
fn png_original_score(file:&mut File,input:&Input,stop:&AtomicBool,browse:&AtomicBool,deadline:Instant)->Option<PhotoAnalysis>{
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
    if !stable(file,input)||stopped(stop,browse)||Instant::now()>=deadline{return None}Some(analyze_pixels(&sample,tw,th,c))
}
fn publish(snapshot:&Mutex<Snapshot>,p:&mut Progress,candidates:Vec<Candidate>){if let Ok(mut s)=snapshot.lock(){let capacity=MAX_RESULTS.saturating_sub(s.results.len());if candidates.len()>capacity{p.limited=true} s.results.extend(candidates.into_iter().take(capacity));p.result_count=s.results.len();s.progress=p.clone();}}
fn run(root:PathBuf, inputs:Vec<Input>, bundle:Option<PathBuf>,stop:Arc<AtomicBool>,browse:Arc<AtomicBool>,snapshot:Arc<Mutex<Snapshot>>,initial_limited:bool){
    let deadline=Instant::now()+MAX_TIME;let mut progress=Progress{total:inputs.len(),photos_total:inputs.iter().filter(|i|!i.is_video).count(),not_examined:inputs.len(),limited:initial_limited,..Default::default()};
    let mut counts=HashMap::new();for i in &inputs{*counts.entry(i.size).or_insert(0usize)+=1;}
    let mut groups=HashMap::<(u64,String),usize>::new();let mut shown=HashSet::<(u64,String)>::new();let mut remaining=MAX_HASH_BYTES;let mut decode_attempts=0usize;let mut visual_index=VisualIndex::default();
    // Bounded first/last blocks only for colliding file sizes, sharing the
    // original byte/time budget. A failed prefilter never suppresses quality.
    let mut fingerprints=HashMap::<(u64,[u8;32]),Vec<usize>>::new();
    for (index,input) in inputs.iter().enumerate(){
        if stopped(&stop,&browse){progress.cancelled=true;break}
        if Instant::now()>=deadline{progress.limited=true;break}
        if input.size==0||counts.get(&input.size).copied().unwrap_or(0)<=1{continue}
        let cost=input.size.min((2*PREFILTER_BLOCK) as u64);
        if cost>remaining{progress.limited=true;progress.hash_skipped+=1;continue}
        let old=remaining;
        let fingerprint=crate::folder_browse::checked_browse_path(&root,&input.rel).and_then(|(_,mut holds)|fingerprint_file(holds.last_mut()?,input,&stop,&browse,deadline,&mut remaining));
        progress.prefilter_bytes+=old-remaining;
        if let Some(fingerprint)=fingerprint{
            progress.prefiltered+=1;
            fingerprints.entry((input.size,fingerprint)).or_default().push(index);
        }else{progress.hash_skipped+=1;}
        if index%16==0{publish(&snapshot,&mut progress,Vec::new());if index%64==0{std::thread::yield_now();}}
    }
    let mut candidates=vec![false;inputs.len()];
    for members in fingerprints.into_values().filter(|v|v.len()>1){for index in members{candidates[index]=true;}}
    publish(&snapshot,&mut progress,Vec::new());
    #[cfg(windows)] let decoder=bundle.as_deref().and_then(crate::native_player::ThumbnailDecoder::new);
    #[cfg(not(windows))] let _=bundle;
    for (index,input) in inputs.iter().enumerate(){
        if stopped(&stop,&browse){progress.cancelled=true;break}if Instant::now()>=deadline{progress.limited=true;break}
        let mut results=Vec::new();let mut actual_sha=None;let mut visual=None;progress.examined+=1;progress.not_examined=progress.total-progress.examined;
        let Some((path,mut holds))=crate::folder_browse::checked_browse_path(&root,&input.rel)else{progress.skipped+=1;publish(&snapshot,&mut progress,results);continue};
        let Some(file)=holds.last_mut()else{progress.skipped+=1;publish(&snapshot,&mut progress,results);continue};
        if !stable(file,input){progress.skipped+=1;publish(&snapshot,&mut progress,results);continue}
        if candidates[index]{
            if input.size<=remaining{
                let old=remaining;actual_sha=hash_file(file,input,&stop,&browse,deadline,&mut remaining);
                progress.hashed_bytes+=old-remaining;
                if actual_sha.is_some(){progress.hashed+=1;}else{progress.hash_skipped+=1;}
            }else{progress.limited=true;progress.hash_skipped+=1;}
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
                    if let Some(analysis)=score{if stable(file,input){visual=analysis.visual;if let Some(score)=analysis.focus{progress.decoded+=1;if score<20.{results.push(input.candidate("blur_hint",None,Some(score.round())));}}else{progress.low_texture+=1;}}else{progress.decode_skipped+=1;}}
                    else{progress.decode_skipped+=1;}
                }else{progress.decode_skipped+=1;}
            }
            #[cfg(not(windows))] {progress.decode_skipped+=1;}
        }
        if stopped(&stop,&browse){progress.cancelled=true;break}
        if !stable(file,input){progress.skipped+=1;results.clear();}
        else if let Ok(mut snap)=snapshot.lock(){
            // Only a completed, stable pass contributes a proof and duplicate
            // member. Never publish a first member whose proof was discarded.
            snap.proofs.insert((input.id,input.rel.clone(),input.session),CleanupProof{asset_id:input.id,rel_path:input.rel.clone(),browse_session:input.session,size:input.size,modified:input.mtime,expected_sha:actual_sha.clone().or_else(||input.expected_sha.clone()),file_identity:cleanup_file_identity(file)});
            if let Some(signature)=visual{
                progress.similar_checked+=1;
                if let Some((first,show_first,distance))=visual_index.add(index,signature,actual_sha.as_ref()){
                    let group=format!("similar-{first}");
                    if show_first{results.push(inputs[first].candidate("similar_hint",Some(group.clone()),None));}
                    results.push(input.candidate("similar_hint",Some(group),Some(f64::from(distance))));
                }
                progress.similar_comparisons=visual_index.comparisons;progress.similar_limited=visual_index.limited;
            }
            if let Some(hash)=actual_sha{
                let key=(input.size,hash);
                if let Some(&first)=groups.get(&key){
                    if shown.insert(key.clone()){results.push(inputs[first].candidate("duplicate",Some(key.1.clone()),None))}
                    results.push(input.candidate("duplicate",Some(key.1.clone()),None));
                }else{groups.insert(key,index);}
            }
        }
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
        Some(Input{id:catalog.map_or(r.id,|x|x.asset_id),session:if catalog.is_some(){None}else{Some(session)},rel:r.rel,size:r.size,mtime,identity:r.file_identity,is_video:r.is_video,screenshot_metadata:catalog.is_some_and(|x|x.resource_kind=="original"&&screenshots.contains(&x.asset_id)),expected_sha:catalog.map(|x|x.sha256.clone())})
    }).take(MAX_ROWS).collect::<Vec<_>>();
    let root=a.root.clone();let browse=a.browse.cancel_flag();let token=NEXT.fetch_add(1,Ordering::Relaxed);let stop=Arc::new(AtomicBool::new(false));let snapshot=Arc::new(Mutex::new(Snapshot{progress:Progress{total:inputs.len(),photos_total:inputs.iter().filter(|i|!i.is_video).count(),not_examined:inputs.len(),limited,..Default::default()},results:Vec::new(),proofs:HashMap::new()}));
    let (worker_root,worker_stop,worker_snapshot)=(root.clone(),stop.clone(),snapshot.clone());let bundle=app.path().resource_dir().ok().map(|p|p.join("native-decoder"));
    std::thread::Builder::new().name("ipixly-cleanup".into()).spawn(move||run(worker_root,inputs,bundle,worker_stop,browse,worker_snapshot,limited)).map_err(|_|"Не удалось начать анализ")?;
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
    let input=Input{id:5,session:None,rel:r.rel_path.clone(),size:3,mtime:SystemTime::UNIX_EPOCH,identity:None,is_video:false,screenshot_metadata:true,expected_sha:None};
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
 #[cfg(windows)]
 #[test]fn cleanup_prunes_only_moved_grants_and_preserves_last_exact_keeper(){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();
    for name in ["a.jpg","b.jpg","c.jpg"]{std::fs::write(root.join(name),b"abc").unwrap()}
    let a=crate::state::Archive::open(root.clone()).unwrap();
    for _ in 0..100{if a.browse.status().done{break}std::thread::sleep(Duration::from_millis(20))}
    let rows=a.browse.rows();assert_eq!(rows.len(),3);
    let inputs=rows.iter().map(|r|Input{id:r.id,session:Some(a.browse.session),rel:r.rel.clone(),size:r.size,mtime:r.modified.unwrap(),identity:r.file_identity,is_video:false,screenshot_metadata:true,expected_sha:None}).collect();
    let snapshot=Arc::new(Mutex::new(Snapshot::default()));run(root.clone(),inputs,None,Arc::new(AtomicBool::new(false)),Arc::new(AtomicBool::new(false)),snapshot.clone(),false);
    let state=CleanupState(Mutex::new(Some(Scan{token:17,session:a.browse.session,root:root.clone(),stop:Arc::new(AtomicBool::new(false)),snapshot})));
    let refs=rows.iter().map(|r|CleanupRef{asset_id:r.id,rel_path:r.rel.clone(),browse_session:Some(a.browse.session)}).collect::<Vec<_>>();
    assert!(deletion_candidates(&state,&a,17,&refs[..2]).is_ok());
    let old_session=a.browse.session;
    std::fs::rename(root.join(&refs[0].rel_path),root.join(".synthetic-moved")).unwrap();
    assert!(a.browse.forget_moved_paths(&HashSet::from([refs[0].rel_path.clone()])));
    assert_eq!(a.browse.session,old_session);assert!(a.browse.lookup_id(refs[0].asset_id).is_none());
    assert!(forget_moved_candidates(&state,&a,17,&refs[..1]).is_some());
    assert!(deletion_candidates(&state,&a,17,&refs[..1]).is_err());
    assert!(deletion_candidates(&state,&a,17,&refs[1..]).is_err());
    assert!(deletion_candidates(&state,&a,17,&refs[1..2]).is_ok());
    std::fs::rename(root.join(&refs[1].rel_path),root.join(".synthetic-moved2")).unwrap();
    assert!(a.browse.forget_moved_paths(&HashSet::from([refs[1].rel_path.clone()])));
    assert!(forget_moved_candidates(&state,&a,17,&refs[1..2]).is_some());
    assert!(deletion_candidates(&state,&a,17,&refs[2..]).is_err());
    // New publication gets a fresh browse ID, never one of the removed grants.
    let path=root.join("d.jpg");std::fs::write(&path,b"abc").unwrap();let f=File::open(&path).unwrap();
    a.browse.remember_catalog_row("d.jpg",&path,&f.metadata().unwrap(),cleanup_file_identity(&f));
    let new=a.browse.rows().into_iter().find(|r|r.rel=="d.jpg").unwrap();assert!(!refs.iter().any(|r|r.asset_id==new.id));
    assert_eq!(a.browse.status().found,2);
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
    for (n,bytes) in [("a.jpg",b"abc"),("b.jpg",b"abc"),("c.jpg",b"abd")]{let path=root.join(n);std::fs::write(&path,bytes).unwrap();let m=std::fs::metadata(&path).unwrap();inputs.push(Input{id:-(inputs.len() as i64)-1,session:Some(1),rel:n.into(),size:m.len(),mtime:m.modified().unwrap(),identity:cleanup_file_identity(&File::open(&path).unwrap()),is_video:false,screenshot_metadata:n=="c.jpg",expected_sha:None});}
    let out=Arc::new(Mutex::new(Snapshot::default()));run(root.clone(),inputs,None,Arc::new(AtomicBool::new(false)),Arc::new(AtomicBool::new(false)),out.clone(),false);
    let out=out.lock().unwrap();assert!(out.progress.done);assert_eq!(out.progress.prefiltered,3);assert_eq!(out.progress.prefilter_bytes,9);assert_eq!(out.progress.hashed,2);assert_eq!(out.progress.hashed_bytes,6);assert!(out.results.iter().any(|r|r.reason=="screenshot_metadata"&&r.rel_path=="c.jpg"));assert_eq!(out.progress.photos_total,3);assert_eq!(out.progress.not_examined,0);let dup=out.results.iter().filter(|r|r.reason=="duplicate").collect::<Vec<_>>();assert_eq!(dup.len(),2);assert_eq!(dup[0].group,dup[1].group);assert!(dup.iter().all(|r|r.rel_path!="c.jpg"));assert_eq!(std::fs::read(root.join("a.jpg")).unwrap(),b"abc");assert_eq!(std::fs::read(root.join("c.jpg")).unwrap(),b"abd");
 }
 fn test_input(root:&Path,name:&str,bytes:&[u8],id:i64)->Input{
    let path=root.join(name);std::fs::write(&path,bytes).unwrap();let f=File::open(&path).unwrap();let m=f.metadata().unwrap();
    Input{id,session:Some(1),rel:name.into(),size:m.len(),mtime:m.modified().unwrap(),identity:cleanup_file_identity(&f),is_video:false,screenshot_metadata:false,expected_sha:None}
 }
 #[test]fn prefilter_different_ends_skip_full_reads_but_matching_ends_require_full_sha(){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();
    let a=vec![b'a';1024*1024];let mut middle=a.clone();middle[PREFILTER_BLOCK+1]=b'b';
    let mut first=a.clone();first[0]=b'c';let mut last=a.clone();*last.last_mut().unwrap()=b'd';
    let inputs=vec![test_input(&root,"a.jpg",&a,-1),test_input(&root,"copy.jpg",&a,-2),test_input(&root,"middle.jpg",&middle,-3),test_input(&root,"first.jpg",&first,-4),test_input(&root,"last.jpg",&last,-5)];
    let out=Arc::new(Mutex::new(Snapshot::default()));run(root,inputs,None,Arc::new(AtomicBool::new(false)),Arc::new(AtomicBool::new(false)),out.clone(),false);
    let out=out.lock().unwrap();
    assert_eq!(out.progress.prefiltered,5);assert_eq!(out.progress.prefilter_bytes,5*2*PREFILTER_BLOCK as u64);
    assert_eq!(out.progress.hashed,3);assert_eq!(out.progress.hashed_bytes,3*a.len() as u64);
    assert!(out.progress.prefilter_bytes+out.progress.hashed_bytes<5*a.len() as u64);
    let dup=out.results.iter().filter(|r|r.reason=="duplicate").collect::<Vec<_>>();
    assert_eq!(dup.len(),2);assert_eq!(dup[0].group,dup[1].group);
    assert!(dup.iter().all(|r|matches!(r.rel_path.as_str(),"a.jpg"|"copy.jpg")&&out.proofs.get(&(r.asset_id,r.rel_path.clone(),r.browse_session)).is_some_and(|p|p.expected_sha==r.group)));
 }
 #[test]fn empty_and_stale_fingerprint_and_cancellation_are_rejected(){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();
    let mut input=test_input(&root,"a.jpg",b"abc",-1);let mut file=File::open(root.join("a.jpg")).unwrap();
    let stop=AtomicBool::new(false);let browse=AtomicBool::new(false);let deadline=Instant::now()+Duration::from_secs(3);let mut bytes=10;
    assert!(fingerprint_file(&mut file,&input,&stop,&browse,deadline,&mut bytes).is_some());assert_eq!(bytes,7);
    stop.store(true,Ordering::Release);assert!(fingerprint_file(&mut file,&input,&stop,&browse,deadline,&mut bytes).is_none());assert_eq!(bytes,7);
    stop.store(false,Ordering::Release);assert!(fingerprint_file(&mut file,&input,&stop,&browse,deadline,&mut 2).is_none());
    input.mtime=SystemTime::UNIX_EPOCH;assert!(fingerprint_file(&mut file,&input,&stop,&browse,deadline,&mut bytes).is_none());assert_eq!(bytes,7);
    let empty=test_input(&root,"empty.jpg",b"",-2);assert!(fingerprint_file(&mut File::open(root.join("empty.jpg")).unwrap(),&empty,&stop,&browse,deadline,&mut bytes).is_none());assert_eq!(bytes,7);
    #[cfg(windows)]{let mut input=test_input(&root,"stale.jpg",b"abc",-3);input.identity=Some((0,0));assert!(fingerprint_file(&mut File::open(root.join("stale.jpg")).unwrap(),&input,&stop,&browse,deadline,&mut bytes).is_none());assert_eq!(bytes,7);}
 }
 #[test]fn failed_full_hash_does_not_discard_quality_hints_or_create_duplicate_without_proof(){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();
    let mut stale=test_input(&root,"bad.jpg",b"abc",-1);stale.expected_sha=Some("0".repeat(64));stale.screenshot_metadata=true;
    let valid=test_input(&root,"good.jpg",b"abc",-2);
    let out=Arc::new(Mutex::new(Snapshot::default()));run(root,vec![stale,valid],None,Arc::new(AtomicBool::new(false)),Arc::new(AtomicBool::new(false)),out.clone(),false);
    let out=out.lock().unwrap();assert_eq!(out.progress.prefiltered,2);assert_eq!(out.progress.hashed,1);assert_eq!(out.progress.hash_skipped,1);assert_eq!(out.progress.hashed_bytes,6);
    assert!(out.results.iter().any(|r|r.rel_path=="bad.jpg"&&r.reason=="screenshot_metadata"));assert!(out.results.iter().all(|r|r.reason!="duplicate"));
 }
 fn pattern(w:usize,h:usize,shift:u8)->Vec<u8>{
    let mut v=Vec::new();
    for y in 0..h{for x in 0..w{
        let xx=x*8/w;let yy=y*8/h;let n=35+((xx*37+yy*53+xx*yy*11)%160) as u8;
        v.extend_from_slice(&[n+shift,n+shift/2,n]);
    }}v
 }
 #[test]fn visual_signature_matches_minor_color_changes_not_distinct_content(){
    let a=pattern(128,128,0);let b=pattern(128,128,5);let c=a.iter().map(|v|255-v).collect::<Vec<_>>();
    let s=analyze_pixels(&a,128,128,3).visual.expect("texture");let v=analyze_pixels(&b,128,128,3).visual.expect("texture");
    assert!(visual_match(&s,&v).is_some());
    let scaled=analyze_pixels(&pattern(64,64,0),64,64,3).visual.unwrap();assert!(visual_match(&s,&scaled).is_some());
    let inverted=visual_signature(&c,128,128,3).unwrap();assert!(visual_match(&s,&inverted).is_none());
    let mut different_color=s.clone();different_color.colors=[255;48];assert!(visual_match(&s,&different_color).is_none());
    let mut wide=s.clone();wide.w=256;assert!(visual_match(&s,&wide).is_none());
    assert!(analyze_pixels(&vec![50;64*64*3],64,64,3).visual.is_none());
 }
 #[test]fn visual_index_is_bounded_and_groups_only_against_representative(){
    let mut a=visual_signature(&pattern(128,128,0),128,128,3).unwrap();
    a.hash=0x123456789abcdef0fedcba9876543210;
    let mut b=a.clone();b.hash^=0x7f;
    let mut c=b.clone();c.hash^=0x7f00;
    assert!(visual_match(&a,&b).is_some());assert!(visual_match(&b,&c).is_some());assert!(visual_match(&a,&c).is_none());
    let mut idx=VisualIndex::default();
    assert!(idx.add(1,a.clone(),None).is_none());assert_eq!(idx.add(2,b,None),Some((1,true,7)));assert!(idx.add(3,c,None).is_none());
    idx.comparisons=MAX_SIMILAR_CHECKS;assert!(idx.add(4,a.clone(),None).is_none());assert!(idx.limited);
    // All representatives collide in all bins but fail the color guard;
    // per-item cap keeps a degenerate library bounded.
    let mut idx=VisualIndex::default();
    for n in 0..MAX_SIMILAR_PER_ITEM+10{let mut s=a.clone();s.colors=[n as u8;48];idx.reps.push(VisualRepresentative{input:n,signature:s,sha:None,shown:false});}
    for key in VisualIndex::keys(a.hash){idx.bins.insert(key,(0..idx.reps.len()).collect());}
    idx.add(1000,a,None);assert_eq!(idx.comparisons,MAX_SIMILAR_PER_ITEM);assert!(idx.limited);
 }
 #[cfg(windows)]
 #[test]fn scan_visual_groups_are_review_hints_and_exact_sha_remains_separate(){
    fn png_bytes(v:&[u8])->Vec<u8>{let mut out=Vec::new();{let mut e=png::Encoder::new(&mut out,128,128);e.set_color(png::ColorType::Rgb);e.set_depth(png::BitDepth::Eight);e.write_header().unwrap().write_image_data(v).unwrap();}out}
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().canonicalize().unwrap();
    let a=pattern(128,128,0);let b=pattern(128,128,4);let encoded=png_bytes(&a);
    let inputs=vec![test_input(&root,"a.png",&encoded,-1),test_input(&root,"copy.png",&encoded,-2),test_input(&root,"edit.png",&png_bytes(&b),-3),test_input(&root,"unrelated.png",&png_bytes(&a.iter().map(|v|255-v).collect::<Vec<_>>()),-4)];
    let out=Arc::new(Mutex::new(Snapshot::default()));run(root,inputs,None,Arc::new(AtomicBool::new(false)),Arc::new(AtomicBool::new(false)),out.clone(),false);
    let out=out.lock().unwrap();assert_eq!(out.progress.similar_checked,4);
    let exact=out.results.iter().filter(|r|r.reason=="duplicate").collect::<Vec<_>>();assert_eq!(exact.len(),2);
    let similar=out.results.iter().filter(|r|r.reason=="similar_hint").collect::<Vec<_>>();assert_eq!(similar.len(),2);assert!(similar.iter().any(|r|r.rel_path=="edit.png"));assert!(similar.iter().all(|r|r.rel_path!="unrelated.png"));
 }
 #[test]fn exact_group_requires_separate_retained_proof_even_across_other_reasons(){
    let sha="1".repeat(64);let mut snap=Snapshot::default();snap.progress.done=true;
    let mut refs=Vec::new();
    for (id,rel,identity) in [(1,"imported/original.jpg",(1,1)),(-2,"copy.jpg",(1,2)),(-3,"other.jpg",(1,3))]{
        let input=Input{id,session:(id<0).then_some(4),rel:rel.into(),size:3,mtime:SystemTime::UNIX_EPOCH,identity:Some(identity),is_video:false,screenshot_metadata:true,expected_sha:Some(sha.clone())};
        let r=CleanupRef{asset_id:id,rel_path:rel.into(),browse_session:input.session};
        snap.results.push(input.candidate("duplicate",Some(sha.clone()),None));snap.results.push(input.candidate("screenshot_metadata",None,None));
        snap.proofs.insert((id,rel.into(),input.session),CleanupProof{asset_id:id,rel_path:rel.into(),browse_session:input.session,size:3,modified:input.mtime,expected_sha:Some(sha.clone()),file_identity:input.identity});
        refs.push(r);
    }
    let scan=Scan{token:1,session:4,root:"synthetic".into(),stop:Arc::new(AtomicBool::new(false)),snapshot:Arc::new(Mutex::new(snap))};
    assert!(retained_duplicate_proofs(&scan,&refs).is_err());
    let keep=retained_duplicate_proofs(&scan,&refs[1..]).unwrap();assert_eq!(keep.len(),1);assert_eq!(keep[0].asset_id,1);
    // Even one unselected row without a matching proof or representing the
    // same physical identity is not a valid replacement for the keeper.
    {let mut s=scan.snapshot.lock().unwrap();s.proofs.get_mut(&(1,"imported/original.jpg".into(),None)).unwrap().expected_sha=Some("2".repeat(64));}
    assert!(retained_duplicate_proofs(&scan,&refs[1..]).is_err());
    {let mut s=scan.snapshot.lock().unwrap();let p=s.proofs.get_mut(&(1,"imported/original.jpg".into(),None)).unwrap();p.expected_sha=Some(sha);p.file_identity=Some((1,2));}
    assert!(retained_duplicate_proofs(&scan,&refs[1..]).is_err());
 }
 #[test]fn similar_only_result_does_not_authorize_cleanup_removal(){
    let input=Input{id:5,session:None,rel:"a.png".into(),size:3,mtime:SystemTime::UNIX_EPOCH,identity:Some((1,2)),is_video:false,screenshot_metadata:false,expected_sha:None};
    let r=CleanupRef{asset_id:5,rel_path:input.rel.clone(),browse_session:None};
    let proof=CleanupProof{asset_id:5,rel_path:input.rel.clone(),browse_session:None,size:3,modified:input.mtime,expected_sha:None,file_identity:input.identity};
    let mut snap=Snapshot::default();snap.progress.done=true;snap.results.push(input.candidate("similar_hint",Some("similar-1".into()),None));snap.proofs.insert((5,input.rel.clone(),None),proof);
    let scan=Scan{token:1,session:1,root:"synthetic".into(),stop:Arc::new(AtomicBool::new(false)),snapshot:Arc::new(Mutex::new(snap))};
    assert!(resolve_candidate_proofs(&scan,std::slice::from_ref(&r)).is_err());
    scan.snapshot.lock().unwrap().results.push(input.candidate("small_file",None,None));assert!(resolve_candidate_proofs(&scan,&[r]).is_ok());
 }
 #[test]fn exact_hash_is_actual_bytes_and_cancelled_or_changed_refused(){let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("synthetic.jpg");std::fs::write(&path,b"abc").unwrap();let m=std::fs::metadata(&path).unwrap();let input=Input{id:-1,session:Some(1),rel:"synthetic.jpg".into(),size:3,mtime:m.modified().unwrap(),identity:cleanup_file_identity(&File::open(&path).unwrap()),is_video:false,screenshot_metadata:false,expected_sha:None};let stop=AtomicBool::new(false);let browse=AtomicBool::new(false);let mut remaining=4;assert_eq!(hash_file(&mut File::open(&path).unwrap(),&input,&stop,&browse,Instant::now()+Duration::from_secs(1),&mut remaining).as_deref(),Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));assert_eq!(remaining,1);stop.store(true,Ordering::Release);assert!(hash_file(&mut File::open(&path).unwrap(),&input,&stop,&browse,Instant::now()+Duration::from_secs(1),&mut 10).is_none());assert_eq!(std::fs::read(&path).unwrap(),b"abc");}
}