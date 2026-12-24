//! Ephemeral, read-only browse index of the explicitly selected archive root.
//! There are no content hashes, catalog writes, or source file mutations here.
use std::{collections::{HashMap,HashSet},fs,path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::{Instant,Duration,SystemTime}};
use serde::Serialize;

static NEXT_SESSION:AtomicU64=AtomicU64::new(1);
const MAX_ROWS:usize=100_000;
const MAX_ENTRIES:usize=250_000;
const MAX_DEPTH:usize=32;
const MAX_SCAN:Duration=Duration::from_secs(120);

#[derive(Clone,Debug)]
pub struct BrowseRow {
    pub id:i64,
    pub rel:String,
    pub size:u64,
    pub modified:Option<SystemTime>,
    pub file_identity:Option<(u32,u64)>,
    pub is_video:bool,
}
#[derive(Clone,Default,Serialize)]
pub struct BrowseStatus {
    pub found:usize,
    pub examined:usize,
    pub skipped:usize,
    pub done:bool,
    pub limited:bool,
    pub revision:u64,
}
#[derive(Default)]
struct Snapshot {
    rows:Vec<BrowseRow>,
    ids:HashMap<i64,usize>,
    status:BrowseStatus,
}
pub struct FolderBrowse {
    root:PathBuf,
    pub session:u64,
    snapshot:Arc<Mutex<Snapshot>>,
    stop:Arc<AtomicBool>,
}
impl FolderBrowse {
    pub fn start(root:PathBuf)->Self{Self::start_prioritized(root,Vec::new())}
    pub fn start_prioritized(root:PathBuf,priority:Vec<String>)->Self{
        let snapshot=Arc::new(Mutex::new(Snapshot::default()));
        let stop=Arc::new(AtomicBool::new(false));
        let (r,s,c)=(root.clone(),snapshot.clone(),stop.clone());
        let spawned=std::thread::Builder::new().name("ifoto-folder-browse".into()).spawn(move||scan_prioritized(&r,&s,&c,&priority));
        if spawned.is_err(){if let Ok(mut g)=snapshot.lock(){g.status.done=true;g.status.limited=true;g.status.revision+=1}}
        Self{root,session:NEXT_SESSION.fetch_add(1,Ordering::Relaxed),snapshot,stop}
    }
    pub fn status(&self)->BrowseStatus{self.snapshot.lock().map(|s|s.status.clone()).unwrap_or_default()}
    pub fn rows(&self)->Vec<BrowseRow>{self.snapshot.lock().map(|s|s.rows.clone()).unwrap_or_default()}
    pub fn lookup_id(&self,id:i64)->Option<BrowseRow>{
        let s=self.snapshot.lock().ok()?;s.rows.get(*s.ids.get(&id)?).cloned()
    }
    pub fn lookup(&self,id:i64,rel:&str)->Option<BrowseRow>{
        let s=self.snapshot.lock().ok()?;
        let row=s.rows.get(*s.ids.get(&id)?)?;
        (row.rel==rel).then(||row.clone())
    }
    pub fn root(&self)->&Path{&self.root}
    pub fn cancel_flag(&self)->Arc<AtomicBool>{self.stop.clone()}
}
impl Drop for FolderBrowse{fn drop(&mut self){self.stop.store(true,Ordering::Release)}}

pub(crate) fn allowed_name(name:&str,dir:bool)->bool{
    if name.is_empty()||name.starts_with('.')||name.starts_with('$')||name.ends_with(['.',' '])||name.chars().any(|c|c.is_control()||matches!(c,':'|'/'|'\\')){return false}
    if !dir{return true}
    !matches!(name.to_ascii_lowercase().as_str(),"windows"|"program files"|"program files (x86)"|"programdata"|"users"|"appdata"|"system volume information"|"recovery"|"boot"|"efi"|"node_modules"|"target"|"private")
}
fn ordinary(meta:&fs::Metadata,dir:bool)->bool{
    if meta.file_type().is_symlink()||(if dir{!meta.is_dir()}else{!meta.is_file()}){return false}
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()&(0x2|0x4|0x400)!=0{return false}
    }
    true
}
fn relative(root:&Path,path:&Path)->Option<String>{
    let rel=path.strip_prefix(root).ok()?;
    let parts=rel.iter().map(|x|x.to_str()).collect::<Option<Vec<_>>>()?;
    if parts.is_empty()||parts.len()>MAX_DEPTH+1||parts.iter().enumerate().any(|(i,p)|!allowed_name(p,i+1<parts.len())){return None}
    Some(parts.join("/"))
}
/// Hold every ancestor without share-delete and validate the final ordinary
/// handle. The returned file is never read or hashed by the browse index.
pub(crate) fn checked_browse_path(root:&Path,rel:&str)->Option<(PathBuf,Vec<fs::File>)>{
    let parts=rel.split('/').collect::<Vec<_>>();
    if parts.is_empty()||parts.len()>MAX_DEPTH+1||parts.iter().enumerate().any(|(i,p)|!allowed_name(p,i+1<parts.len())){return None}
    let mut path=root.to_path_buf();let mut holds=Vec::new();
    holds.push(crate::recovery_commands::checked_handle(root,true).ok()?);
    for (i,part) in parts.iter().enumerate(){
        path.push(part);let dir=i+1<parts.len();
        if !ordinary(&fs::symlink_metadata(&path).ok()?,dir){return None}
        holds.push(crate::recovery_commands::checked_handle(&path,dir).ok()?);
    }
    if relative(root,&path).as_deref()!=Some(rel)||!crate::state::is_media(&path){return None}
    Some((path,holds))
}
struct Walk<'a>{root:&'a Path,snapshot:&'a Mutex<Snapshot>,stop:&'a AtomicBool,start:Instant,last_flush:Instant,status:BrowseStatus,batch:Vec<BrowseRow>,seen:HashSet<String>}
impl Walk<'_>{
    fn stop_or_full(&mut self)->bool{
        if self.stop.load(Ordering::Acquire){return true}
        if self.status.found>=MAX_ROWS||self.start.elapsed()>=MAX_SCAN{self.status.limited=true;return true}
        false
    }
    fn halted(&mut self)->bool{
        if self.stop_or_full(){return true}
        if self.status.examined>=MAX_ENTRIES{self.status.limited=true;return true}
        false
    }
    fn flush(&mut self){
        self.last_flush=Instant::now();
        if let Ok(mut g)=self.snapshot.lock(){
            for row in self.batch.drain(..){let index=g.rows.len();g.ids.insert(row.id,index);g.rows.push(row)}
            self.status.revision=g.status.revision+1;g.status=self.status.clone();
        }
    }
    fn add(&mut self,rel:String,path:&Path,meta:fs::Metadata,identity:Option<(u32,u64)>){
        if self.stop_or_full()||!ordinary(&meta,false)||meta.len()==0||!self.seen.insert(rel.clone()){return}
        self.status.found+=1;
        self.batch.push(BrowseRow{id:-(self.status.found as i64),rel,size:meta.len(),modified:meta.modified().ok(),file_identity:identity,is_video:crate::state::is_video(path)});
        if self.status.found==1||self.batch.len()>=64||self.last_flush.elapsed()>=Duration::from_millis(250){self.flush()}
    }
    fn priority(&mut self,paths:&[String]){
        for rel in paths.iter().take(512){
            if self.halted(){break}
            if self.seen.contains(rel){continue}
            self.status.examined+=1;
            // Reuse the exact ordinary-path and ancestor-handle verification.
            // Never hash or read media, nor mark a missing path as available.
            let Some((path,holds))=checked_browse_path(self.root,rel) else{continue};
            let Some(meta)=holds.last().and_then(|f|f.metadata().ok()) else{continue};
            self.add(rel.clone(),&path,meta,holds.last().and_then(crate::cleanup::cleanup_file_identity));
        }
        if !self.batch.is_empty(){self.flush()}
    }
    fn walk(&mut self,dir:&Path,depth:usize){
        if self.halted(){return}
        if depth>MAX_DEPTH{self.status.skipped+=1;return}
        let Ok(_hold)=crate::recovery_commands::checked_handle(dir,true) else{self.status.skipped+=1;return};
        let Ok(entries)=fs::read_dir(dir) else{self.status.skipped+=1;return};
        // Windows DirEntry metadata is enumeration data and need not open every
        // file. Sort one directory's lightweight descriptors, then verify the
        // most recent actual file handles first. A date-named folder is only a
        // traversal hint, never a fabricated photo capture date.
        let mut candidates=Vec::new();
        for entry in entries{
            if self.halted(){break}
            self.status.examined+=1;
            let Ok(entry)=entry else{self.status.skipped+=1;continue};
            let Some(name)=entry.file_name().to_str().map(str::to_owned) else{self.status.skipped+=1;continue};
            let path=entry.path();
            let Ok(meta)=entry.metadata() else{self.status.skipped+=1;continue};
            let is_dir=meta.is_dir();
            if !allowed_name(&name,is_dir)||!ordinary(&meta,is_dir){self.status.skipped+=1;continue}
            if !is_dir&&!crate::state::is_media(&path){continue}
            let modified=meta.modified().ok();
            let date=(if is_dir{folder_date_hint(&name)}else{None})
                .or_else(||modified.map(|m|crate::state::date_of(m).1.chars().take(10).collect::<String>()));
            candidates.push((date,modified,path,is_dir));
        }
        candidates.sort_unstable_by(|a,b|b.0.cmp(&a.0).then_with(||b.1.cmp(&a.1)).then_with(||a.2.cmp(&b.2)));
        for (_,_,path,is_dir) in candidates{
            if self.stop_or_full(){break}
            if is_dir{self.walk(&path,depth+1);continue}
            let Some(rel)=relative(self.root,&path) else{self.status.skipped+=1;continue};
            if self.seen.contains(&rel){continue}
            let Ok(file)=crate::recovery_commands::checked_handle(&path,false) else{self.status.skipped+=1;continue};
            let Ok(meta)=file.metadata() else{self.status.skipped+=1;continue};
            if !ordinary(&meta,false)||meta.len()==0{self.status.skipped+=1;continue}
            self.add(rel,&path,meta,crate::cleanup::cleanup_file_identity(&file));
        }
    }
}
/// Only strict YYYY-MM or YYYY-MM-DD directory names are priority hints.
fn folder_date_hint(name:&str)->Option<String>{
    let b=name.as_bytes();
    if !matches!(b.len(),7|10)||b[4]!=b'-'||!b[..4].iter().all(u8::is_ascii_digit)||!b[5..7].iter().all(u8::is_ascii_digit){return None}
    let year=name[..4].parse::<u16>().ok()?;let month=name[5..7].parse::<u8>().ok()?;
    if !(1900..=2200).contains(&year)||!(1..=12).contains(&month){return None}
    if b.len()==7{return Some(format!("{name}-31"))}
    if b[7]!=b'-'||!b[8..10].iter().all(u8::is_ascii_digit){return None}
    let day=name[8..].parse::<u8>().ok()?;
    (1..=31).contains(&day).then(||name.to_owned())
}
fn scan_prioritized(root:&Path,snapshot:&Mutex<Snapshot>,stop:&AtomicBool,priority:&[String]){
    let mut walk=Walk{root,snapshot,stop,start:Instant::now(),last_flush:Instant::now(),status:BrowseStatus::default(),batch:Vec::with_capacity(64),seen:HashSet::new()};
    walk.priority(priority);walk.walk(root,0);walk.status.done=true;walk.flush();
}
#[cfg(test)]
fn scan(root:&Path,snapshot:&Mutex<Snapshot>,stop:&AtomicBool){scan_prioritized(root,snapshot,stop,&[])}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn existing_media_is_visible_without_catalog_or_hash(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("camera")).unwrap();fs::create_dir(root.join(".ifoto")).unwrap();fs::create_dir(root.join("Users")).unwrap();
        fs::write(root.join("direct.jpg"),b"synthetic").unwrap();fs::write(root.join("camera").join("a.mov"),b"fake video").unwrap();
        fs::write(root.join(".ifoto").join("secret.jpg"),b"x").unwrap();fs::write(root.join("Users").join("private.jpg"),b"x").unwrap();
        let snap=Mutex::new(Snapshot::default());scan(&root,&snap,&AtomicBool::new(false));
        let g=snap.lock().unwrap();assert_eq!(g.status.found,2);assert!(g.status.done);
        assert!(g.rows.iter().any(|r|r.rel=="direct.jpg"&&r.id<0));assert!(g.rows.iter().any(|r|r.rel=="camera/a.mov"&&r.is_video));
        assert!(checked_browse_path(&root,"direct.jpg").is_some());assert!(checked_browse_path(&root,".ifoto/secret.jpg").is_none());assert!(checked_browse_path(&root,"../direct.jpg").is_none());
        assert!(!root.join("catalog.db").exists());assert_eq!(fs::read(root.join("direct.jpg")).unwrap(),b"synthetic");
    }
    #[test]fn flat_scan_emits_newest_before_oldest_and_priority_does_not_duplicate(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
        for (name,seconds) in [("aaa-old.jpg",1_600_000_000),("zzz-new.jpg",1_750_000_000),("bbb-mid.jpg",1_700_000_000)]{
            let path=root.join(name);fs::write(&path,b"synthetic").unwrap();
            let f=fs::OpenOptions::new().write(true).open(path).unwrap();
            f.set_times(fs::FileTimes::new().set_modified(SystemTime::UNIX_EPOCH+Duration::from_secs(seconds))).unwrap();
        }
        let snap=Mutex::new(Snapshot::default());scan(&root,&snap,&AtomicBool::new(false));
        let g=snap.lock().unwrap();assert_eq!(g.rows.iter().map(|r|r.rel.as_str()).collect::<Vec<_>>(),vec!["zzz-new.jpg","bbb-mid.jpg","aaa-old.jpg"]);drop(g);
        let prioritized=Mutex::new(Snapshot::default());scan_prioritized(&root,&prioritized,&AtomicBool::new(false),&["bbb-mid.jpg".into(),"../escape.jpg".into(),"missing.jpg".into()]);
        let g=prioritized.lock().unwrap();assert_eq!(g.rows.len(),3);assert_eq!(g.rows[0].rel,"bbb-mid.jpg");assert_eq!(g.rows[1].rel,"zzz-new.jpg");
        assert_eq!(folder_date_hint("2026-12").as_deref(),Some("2026-12-31"));assert!(folder_date_hint("2026-99").is_none());
    }
    #[test]fn cancellation_stops_before_read(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();fs::write(root.join("a.jpg"),b"x").unwrap();
        let snap=Mutex::new(Snapshot::default());scan(&root,&snap,&AtomicBool::new(true));assert_eq!(snap.lock().unwrap().status.found,0);
    }
}