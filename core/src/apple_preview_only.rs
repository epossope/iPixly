//! Experimental one-preview planner. Never an original, never an import job.
//! A path-bound 5005.JPG is a cache candidate, not proof of the asset's pixels.
//! No real transport, persistence, decoder or app command is supplied here.
use super::PhotoIndex;
use sha2::{Digest,Sha256};
use std::time::{Duration,Instant};

const MAX_BYTES:usize=512*1024;
const MAX_SIDE:u16=2048;
const MAX_ROWS:usize=100_000;
#[derive(Clone, PartialEq, Eq)]
pub struct Scope { pub device:[u8;32],pub archive:[u8;32],pub revision:[u8;32] }
#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Disposition { MissingEligible, Saved, Trashed, Busy, Unknown }
/// The current exact native binding, full snapshot identity and disposition
/// must be established independently. No frontend paths or inferred absence.
pub trait Gate {
    fn scope(&self)->Option<Scope>;
    fn disposition(&self,uuid:&str)->Disposition;
    // Must prove unique UUID across the entire coherent source, not just DCIM,
    // and authoritatively check an unavailable local original for this row.
    fn unique_missing_primary(&self,uuid:&str,path:&str)->bool;
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error { Denied, Budget, Cancelled, Changed, Transport, InvalidJpeg }
pub struct PreviewPlan { scope:Scope,uuid:String,asset_path:String,cache_path:String }
impl PreviewPlan {
    /// Backend-only, fixed path from exact approved metadata. Never serialize.
    pub fn availability_path<'a>(&'a self, gate:&impl Gate)->Option<&'a str>{
        allowed(&self.scope,&self.uuid,&self.asset_path,gate).then_some(&self.cache_path)
    }
}
fn safe_component(s:&str)->bool {
    !s.is_empty()&&s.len()<=180&&!s.starts_with('.')&&!s.ends_with('.')&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'_'|b'-'|b'.'))
}
fn cache_path(path:&str)->Option<String>{
    let (folder,file)=path.strip_prefix("/DCIM/")?.split_once('/')?;
    if !safe_component(folder)||!safe_component(file){return None;}
    let (_,ext)=file.rsplit_once('.')?;
    if !matches!(ext.to_ascii_lowercase().as_str(),"heic"|"heif"|"jpg"|"jpeg"|"png"|"dng"|"mov"|"mp4"|"m4v"){return None;}
    Some(format!("/PhotoData/Thumbnails/V2{path}/5005.JPG"))
}
fn valid_uuid(s:&str)->bool{
    s.len()==36&&s!="00000000-0000-0000-0000-000000000000"&&s.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_hexdigit()})
}
fn allowed(scope:&Scope,uuid:&str,path:&str,gate:&impl Gate)->bool{
    scope.device!=[0;32]&&scope.archive!=[0;32]&&scope.revision!=[0;32]&&gate.scope().as_ref()==Some(scope)&&gate.disposition(uuid)==Disposition::MissingEligible&&gate.unique_missing_primary(uuid,path)
}
/// Explicit user-selected missing logical primary, from a trusted PhotoIndex.
/// A preview must never mark an original, video motion or Live pair complete.
pub fn plan(index:&PhotoIndex,scope:Scope,uuid:&str,gate:&impl Gate)->Result<PreviewPlan,Error>{
    if !valid_uuid(uuid){return Err(Error::Denied);}
    let uuid=uuid.to_ascii_lowercase();
    let mut matches=None;
    for (i,asset) in index.assets().enumerate(){
        if i>=MAX_ROWS{return Err(Error::Budget);}
        if asset.source_uuid.as_deref()==Some(uuid.as_str()){
            if matches.replace(asset).is_some(){return Err(Error::Denied);}
        }
    }
    let asset=matches.filter(|a|!a.excluded).ok_or(Error::Denied)?;
    let cache_path=cache_path(&asset.path).ok_or(Error::Denied)?;
    if !allowed(&scope,&uuid,&asset.path,gate){return Err(Error::Denied);}
    Ok(PreviewPlan{scope,uuid,asset_path:asset.path.clone(),cache_path})
}
/// Separate aggregate stat grant: a path was not observed in one fresh full
/// scan. This is neither original absence proof nor authority to open media.
pub struct AvailabilityPlan { scope: Scope, paths:Vec<String>, total:usize }
pub trait CoverageGate {
    fn scope(&self)->Option<Scope>;
    // The app must check its actual fresh bounded completed traversal,
    // not resumed/recent/partial traversal; renderer cannot supply row IDs.
    fn fresh_full_coverage(&self)->bool;
    fn unobserved_visible(&self,row_id:i64,path:&str)->bool;
}
impl AvailabilityPlan {
    pub fn total(&self)->usize{self.total}
    pub fn paths<'a>(&'a self, gate:&impl CoverageGate)->Option<&'a [String]>{
        (gate.scope().as_ref()==Some(&self.scope)&&gate.fresh_full_coverage()).then_some(&self.paths)
    }
}
/// One deterministic bounded sample of at most 16 currently unobserved
/// ordinary direct primary paths. Never selects outside-DCIM cache paths.
pub fn plan_availability(index:&PhotoIndex,scope:Scope,gate:&impl CoverageGate)->Result<AvailabilityPlan,Error>{
    if scope.device==[0;32]||scope.archive==[0;32]||scope.revision==[0;32]||gate.scope().as_ref()!=Some(&scope)||!gate.fresh_full_coverage(){return Err(Error::Denied);}
    let mut paths=Vec::new();let mut total=0;
    for (n,row) in index.assets().enumerate(){
        if n>=MAX_ROWS{return Err(Error::Budget);}
        if row.excluded||!gate.unobserved_visible(row.row_id,&row.path){continue;}
        total+=1;
        if paths.len()<16{if let Some(p)=cache_path(&row.path){paths.push(p)}}
    }
    if gate.scope().as_ref()!=Some(&scope)||!gate.fresh_full_coverage(){return Err(Error::Changed);}
    Ok(AvailabilityPlan{scope,paths,total})
}
#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Kind { Directory, Regular, Link, Unknown }
#[derive(Clone,Copy,PartialEq,Eq)]
pub struct Stat { pub kind:Kind,pub size:u64,pub mtime:Option<u64>,pub stable_id:Option<u64> }
/// This contract is deliberately stronger than known AFC path stat/open:
/// actual adapter must prove no-follow containment and authenticated exact
/// source; unless possible, do not wire it to production.
pub trait Transport {
    type Handle;
    fn stat_no_follow(&mut self,path:&str,deadline:Instant)->Result<Stat,Error>;
    fn open_exact_no_follow_read_only(&mut self,path:&str,deadline:Instant)->Result<Self::Handle,Error>;
    fn read(&mut self,handle:&mut Self::Handle,buf:&mut [u8],deadline:Instant)->Result<usize,Error>;
}
pub struct PreviewSample { scope:Scope,uuid:String,bytes:Vec<u8>,sha:[u8;32],dimensions:(u16,u16) }
impl PreviewSample {
    pub fn scope(&self)->&Scope{&self.scope}
    pub fn asset_uuid(&self)->&str{&self.uuid}
    pub fn bytes(&self)->&[u8]{&self.bytes}
    pub fn sha256(&self)->[u8;32]{self.sha}
    pub fn dimensions(&self)->(u16,u16){self.dimensions}
}
fn checkpoint(p:&PreviewPlan,gate:&impl Gate,deadline:Instant,cancel:&impl Fn()->bool)->Result<(),Error>{
    if cancel(){return Err(Error::Cancelled);}
    if Instant::now()>=deadline{return Err(Error::Budget);}
    if !allowed(&p.scope,&p.uuid,&p.asset_path,gate){return Err(Error::Changed);}
    Ok(())
}
fn stats(p:&PreviewPlan,gate:&impl Gate,io:&mut impl Transport,deadline:Instant,cancel:&impl Fn()->bool)->Result<Vec<Stat>,Error>{
    let mut prefix=String::new();let mut result=Vec::new();
    let parts:Vec<_>=p.cache_path.trim_start_matches('/').split('/').collect();
    for (i,part) in parts.iter().enumerate(){
        checkpoint(p,gate,deadline,cancel)?;
        prefix.push('/');prefix.push_str(part);
        let s=io.stat_no_follow(&prefix,deadline)?;
        if s.kind!=if i+1==parts.len(){Kind::Regular}else{Kind::Directory}{return Err(Error::Denied);}
        if s.stable_id.is_none()||s.mtime.is_none(){return Err(Error::Denied);}
        result.push(s);
    }
    Ok(result)
}
// Bounded header-only recognition, NOT full JPEG validation. The future
// viewer must use an isolated bounded image decoder before showing pixels.
fn dimensions(b:&[u8])->Option<(u16,u16)>{
    if !b.starts_with(&[255,216])||!b.ends_with(&[255,217]){return None;}
    let mut i=2;let mut dims=None;
    while i+4<=b.len(){
        if b[i]!=255{return None;}
        let marker=b[i+1];i+=2;
        if marker==0xda{return dims;}
        let n=u16::from_be_bytes([b[i],b[i+1]]) as usize;
        if n<2||i.checked_add(n)?>b.len(){return None;}
        if matches!(marker,0xc0|0xc1|0xc2){
            if n<8||dims.is_some()||b[i+2]!=8{return None;}
            let h=u16::from_be_bytes([b[i+3],b[i+4]]);
            let w=u16::from_be_bytes([b[i+5],b[i+6]]);
            if w==0||h==0||w>MAX_SIDE||h>MAX_SIDE{return None;}
            dims=Some((w,h));
        }
        i+=n;
    }
    None
}
/// Obtain one bounded opaque JPEG candidate, only if the exact path and source
/// scope stay unchanged. No saved original hash is minted, no DB/file writes.
pub fn read_one(p:&PreviewPlan,gate:&impl Gate,io:&mut impl Transport,cancel:impl Fn()->bool)->Result<PreviewSample,Error>{
    let deadline=Instant::now()+Duration::from_secs(10);
    let before=stats(p,gate,io,deadline,&cancel)?;
    let n=before.last().ok_or(Error::Denied)?.size;
    if n<4||n>MAX_BYTES as u64{return Err(Error::Budget);}
    checkpoint(p,gate,deadline,&cancel)?;
    let mut h=io.open_exact_no_follow_read_only(&p.cache_path,deadline)?;
    let mut bytes=vec![0;n as usize];let mut offset=0;
    while offset<bytes.len(){
        checkpoint(p,gate,deadline,&cancel)?;
        let end=(offset+64*1024).min(bytes.len());
        let read=io.read(&mut h,&mut bytes[offset..end],deadline)?;
        if read==0||read>end-offset{return Err(Error::Changed);}
        offset+=read;
    }
    checkpoint(p,gate,deadline,&cancel)?;
    if io.read(&mut h,&mut [0],deadline)?!=0{return Err(Error::Changed);}
    drop(h);
    if stats(p,gate,io,deadline,&cancel)?!=before{return Err(Error::Changed);}
    checkpoint(p,gate,deadline,&cancel)?;
    let dimensions=dimensions(&bytes).ok_or(Error::InvalidJpeg)?;
    let mut sha=[0;32];sha.copy_from_slice(&Sha256::digest(&bytes));
    Ok(PreviewSample{scope:p.scope.clone(),uuid:p.uuid.clone(),bytes,sha,dimensions})
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::cell::Cell;
    const ID:&str="12345678-1234-1234-1234-123456789012";
    fn scope()->Scope{Scope{device:[1;32],archive:[2;32],revision:[3;32]}}
    struct G{state:Cell<Disposition>,scope:Scope,unique:bool}
    impl Gate for G {
        fn scope(&self)->Option<Scope>{Some(self.scope.clone())}
        fn disposition(&self,_:&str)->Disposition{self.state.get()}
        fn unique_missing_primary(&self,_:&str,_:&str)->bool{self.unique}
    }
    fn gate()->G{G{state:Cell::new(Disposition::MissingEligible),scope:scope(),unique:true}}
    fn index(hidden:i64,dupe:bool)->PhotoIndex{
        let d=tempfile::tempdir().unwrap();let p=d.path().join("synthetic.db");
        let db=rusqlite::Connection::open(&p).unwrap();
        db.execute_batch("CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZDIRECTORY TEXT,ZFILENAME TEXT,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZUUID TEXT,ZKINDSUBTYPE INTEGER,ZAVALANCHEUUID TEXT,ZVISIBILITYSTATE INTEGER)").unwrap();
        db.execute("INSERT INTO ZASSET VALUES(1,'DCIM/100APPLE','IMG_1.HEIC',?1,0,?2,2,NULL,NULL)",rusqlite::params![hidden,ID]).unwrap();
        if dupe{db.execute("INSERT INTO ZASSET VALUES(2,'DCIM/100APPLE','IMG_2.JPG',0,0,?1,0,NULL,NULL)",[ID]).unwrap();}
        drop(db);super::super::read_photo_db(&p).unwrap()
    }
    struct Fake{bytes:Vec<u8>,opened:usize,stats:usize,link:bool,change:bool}
    impl Transport for Fake{
        type Handle=usize;
        fn stat_no_follow(&mut self,p:&str,_:Instant)->Result<Stat,Error>{
            self.stats+=1;let regular=p.ends_with("/5005.JPG");
            Ok(Stat{kind:if self.link&&p=="/PhotoData/Thumbnails"{Kind::Link}else if regular{Kind::Regular}else{Kind::Directory},size:if regular{self.bytes.len() as u64}else{0},mtime:Some(if self.change&&self.stats>7{2}else{1}),stable_id:Some(1)})
        }
        fn open_exact_no_follow_read_only(&mut self,p:&str,_:Instant)->Result<usize,Error>{assert_eq!(p,"/PhotoData/Thumbnails/V2/DCIM/100APPLE/IMG_1.HEIC/5005.JPG");self.opened+=1;Ok(0)}
        fn read(&mut self,h:&mut usize,b:&mut[u8],_:Instant)->Result<usize,Error>{let n=b.len().min(self.bytes.len()-*h).min(3);b[..n].copy_from_slice(&self.bytes[*h..*h+n]);*h+=n;Ok(n)}
    }
    fn fake()->Fake{Fake{bytes:vec![255,216,255,192,0,11,8,0,32,0,48,1,1,17,0,255,218,0,8,1,1,0,0,63,0,255,217],opened:0,stats:0,link:false,change:false}}
    #[test] fn stat_plan_only_fresh_visible_unobserved(){
        struct C{fresh:bool,observed:bool}
        impl CoverageGate for C{
            fn scope(&self)->Option<Scope>{Some(scope())}
            fn fresh_full_coverage(&self)->bool{self.fresh}
            fn unobserved_visible(&self,_:i64,_:&str)->bool{!self.observed}
        }
        let g=C{fresh:true,observed:false};let p=plan_availability(&index(0,false),scope(),&g).unwrap();
        assert_eq!(p.total(),1);assert_eq!(p.paths(&g).unwrap().len(),1);
        let stale=C{fresh:false,observed:false};assert!(p.paths(&stale).is_none());
        let observed=C{fresh:true,observed:true};assert_eq!(plan_availability(&index(0,false),scope(),&observed).unwrap().total(),0);
        assert_eq!(plan_availability(&index(1,false),scope(),&g).unwrap().total(),0);
    }
    #[test] fn exact_visible_uuid_only(){
        let g=gate();assert!(plan(&index(0,false),scope(),ID,&g).is_ok());
        assert!(plan(&index(1,false),scope(),ID,&g).is_err());
        assert!(plan(&index(0,true),scope(),ID,&g).is_err());
        for state in [Disposition::Saved,Disposition::Trashed,Disposition::Busy,Disposition::Unknown]{g.state.set(state);assert!(plan(&index(0,false),scope(),ID,&g).is_err());}
        assert!(cache_path("/DCIM/100APPLE/../x.jpg").is_none());assert!(cache_path("/PhotoData/x.jpg").is_none());
    }
    #[test] fn preview_read_never_reads_original_and_binds_revision(){
        let g=gate();let p=plan(&index(0,false),scope(),ID,&g).unwrap();let mut f=fake();
        let result=read_one(&p,&g,&mut f,||false).unwrap();
        assert_eq!(result.bytes(),f.bytes);assert_eq!(result.dimensions(),(48,32));assert_eq!(f.opened,1);
        let mut changed=gate();changed.scope.revision=[4;32];assert!(matches!(read_one(&p,&changed,&mut f,||false),Err(Error::Changed)));
        changed.scope=scope();changed.scope.device=[9;32];assert!(matches!(read_one(&p,&changed,&mut f,||false),Err(Error::Changed)));
        changed.scope=scope();changed.scope.archive=[9;32];assert!(matches!(read_one(&p,&changed,&mut f,||false),Err(Error::Changed)));
    }
    #[test] fn refuses_link_mutation_cancel_and_huge(){
        let g=gate();let p=plan(&index(0,false),scope(),ID,&g).unwrap();
        let mut f=fake();f.link=true;assert!(matches!(read_one(&p,&g,&mut f,||false),Err(Error::Denied)));assert_eq!(f.opened,0);
        let mut f=fake();f.change=true;assert!(matches!(read_one(&p,&g,&mut f,||false),Err(Error::Changed)));
        let mut f=fake();assert!(matches!(read_one(&p,&g,&mut f,||true),Err(Error::Cancelled)));assert_eq!(f.opened,0);
        let mut f=fake();f.bytes.resize(MAX_BYTES+1,0);assert!(matches!(read_one(&p,&g,&mut f,||false),Err(Error::Budget)));assert_eq!(f.opened,0);
    }
}
