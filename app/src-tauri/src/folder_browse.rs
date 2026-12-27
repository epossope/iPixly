//! Ephemeral, read-only browse index of the explicitly selected archive root.
//! There are no content hashes, catalog writes, or source file mutations here.
use std::{collections::{HashMap,HashSet},fs,path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::{Instant,Duration,SystemTime}};
use serde::Serialize;

static NEXT_SESSION:AtomicU64=AtomicU64::new(1);
// Full-snapshot IPC/renderer still retain rows. Until that is paged, bound
// the resident index; neither elapsed time nor non-media entry counts limit
// traversal. Directory sorting buffers are independently bounded by chunk.
const MAX_ROWS:usize=100_000;
const DIRECTORY_BATCH:usize=2048;
const MAX_DEPTH:usize=32;
#[derive(Clone,Copy)]
struct WalkLimits{rows:usize,directory_batch:usize}
const PRODUCTION_LIMITS:WalkLimits=WalkLimits{rows:MAX_ROWS,directory_batch:DIRECTORY_BATCH};
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum BrowseLimit{ResidentRows,WorkerUnavailable}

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
    /// Real filesystem/metadata failures or empty media; not intentional skips.
    pub unavailable:usize,
    /// Hidden, system, reparse, invalid paths and the safety depth limit.
    pub excluded:usize,
    pub done:bool,
    pub limited:bool,
    pub limit_reason:Option<BrowseLimit>,
    pub revision:u64,
}
#[derive(Default)]
struct Snapshot {
    rows:Vec<BrowseRow>,
    ids:HashMap<i64,usize>,
    paths:HashSet<String>,
    status:BrowseStatus,
}
pub struct FolderBrowse {
    root:PathBuf,
    managed_at_start:bool,
    pub session:u64,
    snapshot:Arc<Mutex<Snapshot>>,
    stop:Arc<AtomicBool>,
}
impl FolderBrowse {
    pub(crate) fn deferred(root: PathBuf) -> Self {
        let managed_at_start = managed_layout(&root);
        Self { root, managed_at_start, session: 0, snapshot: Default::default(), stop: Default::default() }
    }
    pub fn start(root:PathBuf)->Self{Self::start_prioritized(root,Vec::new())}
    pub fn start_prioritized(root:PathBuf,priority:Vec<String>)->Self{
        let managed_at_start=managed_layout(&root);
        let snapshot=Arc::new(Mutex::new(Snapshot::default()));
        let stop=Arc::new(AtomicBool::new(false));
        let (r,s,c)=(root.clone(),snapshot.clone(),stop.clone());
        let spawned=std::thread::Builder::new().name("ipixly-folder-browse".into()).spawn(move||scan_prioritized(&r,&s,&c,&priority));
        if spawned.is_err(){if let Ok(mut g)=snapshot.lock(){g.status.done=true;g.status.limited=true;g.status.limit_reason=Some(BrowseLimit::WorkerUnavailable);g.status.revision+=1}}
        Self{root,managed_at_start,session:NEXT_SESSION.fetch_add(1,Ordering::Relaxed),snapshot,stop}
    }
    /// A newly created Imported tree narrows the previously plain folder.
    /// Never expand a managed session automatically if its tree disappears.
    pub(crate) fn scope_narrowed(&self)->bool{ !self.managed_at_start&&managed_layout(&self.root) }
    pub fn status(&self)->BrowseStatus{self.snapshot.lock().map(|s|s.status.clone()).unwrap_or_default()}
    pub fn rows(&self)->Vec<BrowseRow>{self.snapshot.lock().map(|s|if s.rows.len()==s.ids.len(){s.rows.clone()}else{s.rows.iter().filter(|r|s.ids.contains_key(&r.id)).cloned().collect()}).unwrap_or_default()}
    /// Revoke just the exact successfully moved paths in a completed session.
    /// Keep tombstoned row slots, so no negative browse ID can ever alias a
    /// later publication in this session. Worker must already have finished.
    pub(crate) fn forget_moved_paths(&self,paths:&HashSet<String>)->bool{
        let Ok(mut s)=self.snapshot.lock()else{return false};
        if !s.status.done||self.stop.load(Ordering::Acquire)||self.scope_narrowed(){return false}
        let ids=s.rows.iter().filter(|r|paths.contains(&r.rel)).map(|r|r.id).collect::<Vec<_>>();
        for id in ids{s.ids.remove(&id);}
        for p in paths{s.paths.remove(p);}
        s.status.found=s.ids.len();s.status.revision=s.status.revision.saturating_add(1);
        true
    }
    pub fn lookup_id(&self,id:i64)->Option<BrowseRow>{
        let s=self.snapshot.lock().ok()?;s.rows.get(*s.ids.get(&id)?).cloned()
    }
    pub fn lookup(&self,id:i64,rel:&str)->Option<BrowseRow>{
        let s=self.snapshot.lock().ok()?;
        let row=s.rows.get(*s.ids.get(&id)?)?;
        (row.rel==rel).then(||row.clone())
    }
    /// Remember a just-published, exact checked catalog resource after the scan
    /// is complete. This adds a row without revoking any existing browse grant.
    /// No media bytes are read, and the worker remains the only writer while scanning.
    pub(crate) fn remember_catalog_row(&self,rel:&str,path:&Path,meta:&fs::Metadata,identity:Option<(u32,u64)>) {
        if self.stop.load(Ordering::Acquire)||self.scope_narrowed()||!ordinary(meta,false)||meta.len()==0||relative(&self.root,path).as_deref()!=Some(rel){return}
        let Ok(mut g)=self.snapshot.lock() else{return};
        if !g.status.done||g.paths.contains(rel){return}
        if g.rows.len()>=MAX_ROWS{if !g.status.limited {g.status.limited=true;g.status.limit_reason=Some(BrowseLimit::ResidentRows);g.status.revision+=1;}return}
        let index=g.rows.len();let id=-((index+1) as i64);
        let row=BrowseRow{id,rel:rel.to_owned(),size:meta.len(),modified:meta.modified().ok(),file_identity:identity,is_video:crate::state::is_video(path)};
        g.paths.insert(row.rel.clone());g.ids.insert(id,index);g.rows.push(row);
        g.status.found=g.ids.len();g.status.examined=g.status.examined.saturating_add(1);g.status.revision+=1;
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

/// A folder that contains its own Imported tree is a managed archive boundary.
/// The existence check is metadata-only. Unsafe/reparse/denied Imported paths
/// fail closed, rather than accidentally expanding a managed archive to a drive.
fn managed_layout(root:&Path)->bool{
    match fs::symlink_metadata(root.join("imported")){
        Ok(m)=>m.is_dir()||m.file_type().is_symlink(),
        Err(e)=>e.kind()!=std::io::ErrorKind::NotFound,
    }
}
fn nested_archive(dir:&Path)->bool{
    managed_layout(dir)||match fs::symlink_metadata(dir.join(".ifoto")){
        Ok(m)=>m.is_dir()||m.file_type().is_symlink(),
        Err(e)=>e.kind()!=std::io::ErrorKind::NotFound,
    }
}
/// The managed root owns only its direct Imported tree. Plain explicit folder
/// browsing remains recursive, but never enters another archive layout or
/// service directory. The immediate Imported directory is special even if an
/// earlier version accidentally created a separate catalog for that directory.
pub(crate) fn within_archive_scope(root:&Path,rel:&str)->bool{
    let parts=rel.split('/').collect::<Vec<_>>();
    if parts.is_empty()||parts.len()>MAX_DEPTH+1||parts.iter().enumerate().any(|(i,p)|!allowed_name(p,i+1<parts.len())){return false}
    let managed=managed_layout(root);
    if managed&&(parts.len()<2||!parts[0].eq_ignore_ascii_case("imported")){return false}
    let mut path=root.to_path_buf();
    for (i,part) in parts.iter().take(parts.len()-1).enumerate(){
        path.push(part);
        match fs::symlink_metadata(&path){Ok(m) if ordinary(&m,true)=>{},Ok(_)=>return false,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>break,Err(_)=>return false}
        if managed&&i==0{continue}
        if part.eq_ignore_ascii_case("imported") {return false}
        if nested_archive(&path){return false}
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
    if !within_archive_scope(root,rel){return None}
    let parts=rel.split('/').collect::<Vec<_>>();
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
struct Walk<'a>{root:&'a Path,snapshot:&'a Mutex<Snapshot>,stop:&'a AtomicBool,limits:WalkLimits,last_flush:Instant,status:BrowseStatus,batch:Vec<BrowseRow>,seen:HashSet<String>}
type Candidate=(Option<String>,Option<SystemTime>,PathBuf,bool);
impl Walk<'_>{
    fn stop_or_full(&mut self)->bool{
        if self.stop.load(Ordering::Acquire){return true}
        if self.status.found>=self.limits.rows{self.status.limited=true;self.status.limit_reason=Some(BrowseLimit::ResidentRows);return true}
        false
    }
    fn count_entry(&mut self){self.status.examined=self.status.examined.saturating_add(1);self.progress()}
    fn unavailable(&mut self){self.status.skipped=self.status.skipped.saturating_add(1);self.status.unavailable=self.status.unavailable.saturating_add(1);self.progress()}
    fn excluded(&mut self){self.status.skipped=self.status.skipped.saturating_add(1);self.status.excluded=self.status.excluded.saturating_add(1);self.progress()}
    fn progress(&mut self){if self.last_flush.elapsed()>=Duration::from_millis(250){self.flush()}}
    fn flush(&mut self){
        self.last_flush=Instant::now();
        if let Ok(mut g)=self.snapshot.lock(){
            let changed=!self.batch.is_empty()||self.status.done!=g.status.done||self.status.limited!=g.status.limited;
            for row in self.batch.drain(..){let index=g.rows.len();g.paths.insert(row.rel.clone());g.ids.insert(row.id,index);g.rows.push(row)}
            // Counters can update during non-media enumeration without causing
            // a redundant full snapshot IPC response or resetting scroll.
            self.status.revision=g.status.revision+u64::from(changed);g.status=self.status.clone();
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
            if self.stop_or_full(){break}
            if self.seen.contains(rel){continue}
            self.count_entry();
            // Reuse the exact ordinary-path and ancestor-handle verification.
            // Never hash or read media, nor mark a missing path as available.
            let Some((path,holds))=checked_browse_path(self.root,rel) else{continue};
            let Some(meta)=holds.last().and_then(|f|f.metadata().ok()) else{continue};
            self.add(rel.clone(),&path,meta,holds.last().and_then(crate::cleanup::cleanup_file_identity));
        }
        if !self.batch.is_empty(){self.flush()}
    }
    fn walk(&mut self,dir:&Path,depth:usize){
        if self.stop_or_full(){return}
        if depth>MAX_DEPTH{self.excluded();return}
        let Ok(_hold)=crate::recovery_commands::checked_handle(dir,true) else{self.unavailable();return};
        let Ok(entries)=fs::read_dir(dir) else{self.unavailable();return};
        // Keep a bounded descriptor chunk per active recursion level. Small
        // directories retain newest-first traversal; large directories publish
        // each sorted chunk promptly. The merged gallery globally sorts by
        // actual capture/modified date regardless of discovery order.
        let mut candidates=Vec::with_capacity(self.limits.directory_batch);
        for entry in entries{
            if self.stop_or_full(){break}
            self.count_entry();
            let Ok(entry)=entry else{self.unavailable();continue};
            let Some(name)=entry.file_name().to_str().map(str::to_owned) else{self.excluded();continue};
            let path=entry.path();
            let Ok(meta)=entry.metadata() else{self.unavailable();continue};
            let is_dir=meta.is_dir();
            if !allowed_name(&name,is_dir)||!ordinary(&meta,is_dir){self.excluded();continue}
            if is_dir&&(name.eq_ignore_ascii_case("imported")||nested_archive(&path)){self.excluded();continue}
            if !is_dir&&!crate::state::is_media(&path){continue}
            let modified=meta.modified().ok();
            let date=(if is_dir{folder_date_hint(&name)}else{None})
                .or_else(||modified.map(|m|crate::state::date_of(m).1.chars().take(10).collect::<String>()));
            candidates.push((date,modified,path,is_dir));
            if candidates.len()>=self.limits.directory_batch{self.consume_chunk(&mut candidates,depth);self.progress()}
        }
        self.consume_chunk(&mut candidates,depth);
    }
    fn consume_chunk(&mut self,candidates:&mut Vec<Candidate>,depth:usize){
        candidates.sort_unstable_by(|a,b|b.0.cmp(&a.0).then_with(||b.1.cmp(&a.1)).then_with(||a.2.cmp(&b.2)));
        for (_,_,path,is_dir) in candidates.drain(..){
            if self.stop_or_full(){break}
            if is_dir{self.walk(&path,depth+1);continue}
            let Some(rel)=relative(self.root,&path) else{self.excluded();continue};
            if self.seen.contains(&rel){continue}
            let Ok(file)=crate::recovery_commands::checked_handle(&path,false) else{self.unavailable();continue};
            let Ok(meta)=file.metadata() else{self.unavailable();continue};
            if !ordinary(&meta,false){self.excluded();continue}
            if meta.len()==0{self.unavailable();continue}
            self.add(rel,&path,meta,crate::cleanup::cleanup_file_identity(&file));
        }
        // Do not wait for another directory or wall-clock threshold to publish
        // a sparse/slow batch of discoveries.
        if !self.batch.is_empty(){self.flush()}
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
    scan_with_limits(root,snapshot,stop,priority,PRODUCTION_LIMITS)
}
fn scan_with_limits(root:&Path,snapshot:&Mutex<Snapshot>,stop:&AtomicBool,priority:&[String],limits:WalkLimits){
    let mut walk=Walk{root,snapshot,stop,limits,last_flush:Instant::now(),status:BrowseStatus::default(),batch:Vec::with_capacity(64),seen:HashSet::new()};
    walk.priority(priority);
    if managed_layout(root){
        let candidate=root.join("imported");
        match fs::symlink_metadata(&candidate){
            Ok(m) if ordinary(&m,true)=>match candidate.canonicalize(){
                Ok(path) if path.parent()==Some(root)&&path.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case("imported"))=>{
                    if let Ok(_root_hold)=crate::recovery_commands::checked_handle(root,true){walk.walk(&path,1)}else{walk.unavailable()}
                },_=>walk.excluded()
            },_=>walk.excluded()
        }
    }else{walk.walk(root,0)}
    walk.status.done=true;walk.flush();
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
    #[test]fn managed_drive_isolated_from_siblings_and_nested_archives(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
        for p in ["imported/2026-12","Data iPhone/imported","Games/screenshots","imported/imported","imported/nested/imported","imported/.ifoto-trash","imported/private/.ifoto"]{fs::create_dir_all(root.join(p)).unwrap();}
        for p in ["imported/2026-12/own.jpg","Data iPhone/imported/second.jpg","Games/screenshots/game.jpg","imported/imported/accidental.jpg","imported/nested/imported/nested.jpg","imported/.ifoto-trash/removed.jpg","imported/private/x.jpg","direct.jpg"]{fs::write(root.join(p),b"synthetic").unwrap()}
        let snap=Mutex::new(Snapshot::default());
        scan_prioritized(&root,&snap,&AtomicBool::new(false),&["Data iPhone/imported/second.jpg".into(),"Games/screenshots/game.jpg".into(),"imported/imported/accidental.jpg".into()]);
        let g=snap.lock().unwrap();assert!(g.status.done);assert_eq!(g.rows.iter().map(|r|r.rel.as_str()).collect::<Vec<_>>(),vec!["imported/2026-12/own.jpg"]);drop(g);
        assert!(checked_browse_path(&root,"imported/2026-12/own.jpg").is_some());
        for p in ["Data iPhone/imported/second.jpg","Games/screenshots/game.jpg","direct.jpg","imported/imported/accidental.jpg","imported/nested/imported/nested.jpg","imported/.ifoto-trash/removed.jpg","imported/private/x.jpg"]{assert!(checked_browse_path(&root,p).is_none(),"{p}")}
        let second=root.join("Data iPhone").canonicalize().unwrap();let s=Mutex::new(Snapshot::default());scan(&second,&s,&AtomicBool::new(false));assert_eq!(s.lock().unwrap().rows[0].rel,"imported/second.jpg");
        assert_eq!(fs::read(root.join("Games/screenshots/game.jpg")).unwrap(),b"synthetic");
    }
    #[test]fn plain_folder_browse_skips_nested_managed_trees_but_keeps_loose_media(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("photo-folder")).unwrap();fs::create_dir_all(root.join("different archive/imported")).unwrap();
        fs::write(root.join("photo-folder/own.jpg"),b"x").unwrap();fs::write(root.join("different archive/imported/other.jpg"),b"x").unwrap();
        let snap=Mutex::new(Snapshot::default());scan(&root,&snap,&AtomicBool::new(false));
        assert_eq!(snap.lock().unwrap().rows.iter().map(|r|r.rel.as_str()).collect::<Vec<_>>(),vec!["photo-folder/own.jpg"]);
        assert!(checked_browse_path(&root,"different archive/imported/other.jpg").is_none());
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
    #[test]fn bounded_chunks_continue_across_sparse_entries_and_report_reason_only_at_resident_guard(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
        for i in 0..15{fs::write(root.join(format!("media-{i}.jpg")),b"x").unwrap();fs::write(root.join(format!("ignore-{i}.txt")),b"x").unwrap();}
        fs::write(root.join("empty.jpg"),b"").unwrap();fs::create_dir(root.join(".hidden")).unwrap();fs::write(root.join(".hidden/a.jpg"),b"x").unwrap();
        let snap=Mutex::new(Snapshot::default());scan_with_limits(&root,&snap,&AtomicBool::new(false),&["media-1.jpg".into()],WalkLimits{rows:20,directory_batch:3});
        let g=snap.lock().unwrap();assert_eq!(g.status.found,15);assert!(g.status.done&&!g.status.limited);assert_eq!(g.status.limit_reason,None);assert!(g.status.examined>30);assert_eq!(g.status.unavailable,1);assert_eq!(g.status.excluded,1);assert_eq!(g.status.skipped,2);assert_eq!(g.rows[0].rel,"media-1.jpg");assert_eq!(g.ids.len(),15);assert!(g.status.revision>3);drop(g);
        let limited=Mutex::new(Snapshot::default());scan_with_limits(&root,&limited,&AtomicBool::new(false),&[],WalkLimits{rows:4,directory_batch:3});let g=limited.lock().unwrap();assert_eq!(g.rows.len(),4);assert!(g.status.done&&g.status.limited);assert_eq!(g.status.limit_reason,Some(BrowseLimit::ResidentRows));
    }
    #[test]fn progress_without_rows_does_not_change_revision(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();let snap=Mutex::new(Snapshot::default());let stop=AtomicBool::new(false);
        let mut w=Walk{root:&root,snapshot:&snap,stop:&stop,limits:PRODUCTION_LIMITS,last_flush:Instant::now()-Duration::from_secs(1),status:BrowseStatus::default(),batch:Vec::new(),seen:HashSet::new()};
        w.count_entry();let g=snap.lock().unwrap();assert_eq!(g.status.examined,1);assert_eq!(g.status.revision,0);assert!(!g.status.done);
    }
    #[test]fn separate_session_and_cancelled_worker_do_not_leak_rows(){
        let a=tempfile::tempdir().unwrap();let b=tempfile::tempdir().unwrap();let ra=a.path().canonicalize().unwrap();let rb=b.path().canonicalize().unwrap();fs::write(ra.join("old.jpg"),b"old").unwrap();fs::write(rb.join("new.jpg"),b"new").unwrap();
        let old=FolderBrowse::start(ra);let session=old.session;let flag=old.cancel_flag();drop(old);assert!(flag.load(Ordering::Acquire));
        let new=FolderBrowse::start(rb);assert_ne!(new.session,session);for _ in 0..200{if new.status().done{break}std::thread::sleep(Duration::from_millis(10));}
        assert!(new.status().done);assert_eq!(new.rows().len(),1);assert_eq!(new.rows()[0].rel,"new.jpg");assert!(new.lookup(-1,"old.jpg").is_none());
    }
    #[test]fn cancellation_stops_before_read(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();fs::write(root.join("a.jpg"),b"x").unwrap();
        let snap=Mutex::new(Snapshot::default());scan(&root,&snap,&AtomicBool::new(true));assert_eq!(snap.lock().unwrap().status.found,0);
    }
}