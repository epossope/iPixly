//! Read only existing iOS media attributes. These enum values are derived from
//! iLEAPP Ph098iOS18REFforAssetAnalysis.py (blob 45ca15ceb8e36d653f84e3dffa69efc90ec1e274),
//! not the public PhotoKit bitmask or macOS guesses. No filenames, image analysis
//! or Apple private predicate evaluation.
use rusqlite::Connection;
use std::collections::{BTreeMap,BTreeSet};

const MAX_ROWS:usize=500_000;
#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub enum AppleMediaSubtype{Panorama,Screenshot,FrontCamera,PortraitDepth,SlowMotion,TimeLapse,ScreenRecording,LivePhoto,Raw}
impl AppleMediaSubtype{
    pub const fn as_str(self)->&'static str{match self{Self::Panorama=>"panorama",Self::Screenshot=>"screenshot",Self::FrontCamera=>"front_camera",Self::PortraitDepth=>"portrait_depth",Self::SlowMotion=>"slow_motion",Self::TimeLapse=>"time_lapse",Self::ScreenRecording=>"screen_recording",Self::LivePhoto=>"live_photo",Self::Raw=>"raw"}}
}
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct AppleMediaCapabilities{pub kind_subtype:bool,pub front_camera:bool,pub portrait_depth:bool,pub raw:bool}
#[derive(Debug,Default)]
pub(super) struct SmartMedia{caps:AppleMediaCapabilities,rows:BTreeMap<i64,Vec<AppleMediaSubtype>>}
impl SmartMedia{
    pub(super) fn capabilities(&self)->AppleMediaCapabilities{self.caps}
    pub(super) fn subtypes(&self,row:i64)->Option<&[AppleMediaSubtype]>{self.rows.get(&row).map(Vec::as_slice)}
}
fn columns(db:&Connection)->rusqlite::Result<Option<BTreeSet<String>>>{
    let real:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='ZASSET')",[],|r|r.get(0))?;if !real{return Ok(None)}
    let mut stmt=db.prepare("PRAGMA table_info(ZASSET)")?;let mut rows=stmt.query([])?;let mut cols=BTreeSet::new();let(mut pk,mut exact)=(0,false);
    while let Some(row)=rows.next()?{let name:String=row.get(1)?;let kind:String=row.get(2)?;let key:i64=row.get(5)?;if key>0{pk+=1;exact|=name=="Z_PK"&&kind.eq_ignore_ascii_case("INTEGER")&&key==1}cols.insert(name);}
    if pk!=1||!exact||!["Z_PK","ZHIDDEN","ZTRASHEDSTATE","ZVISIBILITYSTATE","ZKIND"].iter().all(|k|cols.contains(*k)){return Ok(None)}Ok(Some(cols))
}
fn parse(kind:i64,sub:Option<i64>,front:Option<i64>,depth:Option<i64>,uti:Option<&str>)->Vec<AppleMediaSubtype>{
    use AppleMediaSubtype::*;let mut tags=Vec::new();
    match (kind,sub){(0,Some(1))=>tags.push(Panorama),(0,Some(2))=>tags.push(LivePhoto),(0,Some(10))=>tags.push(Screenshot),(1,Some(101))=>tags.push(SlowMotion),(1,Some(102))=>tags.push(TimeLapse),(1,Some(103))=>tags.push(ScreenRecording),_=>{}}
    if kind==0{
        // Front-camera photos are a source-backed subset of Selfies, not proof
        // of the exact Apple smart album. DepthType nonzero is labelled Portrait
        // by the iOS18 source; only positive integer evidence is accepted.
        if front==Some(1){tags.push(FrontCamera)}
        if depth.is_some_and(|value|value>0){tags.push(PortraitDepth)}
        // Apple's UTI docs define these exact RAW/DNG identifiers. Never infer
        // from filename or from a derived JPEG's preview resource.
        if matches!(uti,Some("public.camera-raw-image"|"com.adobe.raw-image")){tags.push(Raw)}
    }
    tags.sort();tags.dedup();tags
}
fn read_impl(db:&Connection,table:&str,visible:&BTreeSet<i64>)->rusqlite::Result<SmartMedia>{
    // Keep this new classifier on the verified modern iOS ZASSET schema.
    if table!="ZASSET"{return Ok(SmartMedia::default())}
    let Some(cols)=columns(db)?else{return Ok(SmartMedia::default())};
    let caps=AppleMediaCapabilities{kind_subtype:cols.contains("ZKINDSUBTYPE"),front_camera:cols.contains("ZDERIVEDCAMERACAPTUREDEVICE"),portrait_depth:cols.contains("ZDEPTHTYPE"),raw:cols.contains("ZUNIFORMTYPEIDENTIFIER")};
    if caps==AppleMediaCapabilities::default(){return Ok(SmartMedia::default())}
    // Only these literal identifiers, never SQL supplied by a phone or frontend.
    let c=|name:&str|if cols.contains(name){format!("CASE WHEN typeof({name})='integer' THEN {name} ELSE NULL END")}else{"NULL".to_owned()};
    let uti=if caps.raw{"CASE WHEN typeof(ZUNIFORMTYPEIDENTIFIER)='text' AND length(ZUNIFORMTYPEIDENTIFIER)<=128 THEN ZUNIFORMTYPEIDENTIFIER ELSE NULL END"}else{"NULL"};
    let sql=format!("SELECT Z_PK,ZKIND,{},{},{},{uti} FROM ZASSET WHERE ZHIDDEN=0 AND ZTRASHEDSTATE=0 AND ZVISIBILITYSTATE=0 AND typeof(ZKIND)='integer' AND ZKIND IN (0,1) LIMIT {}",c("ZKINDSUBTYPE"),c("ZDERIVEDCAMERACAPTUREDEVICE"),c("ZDEPTHTYPE"),MAX_ROWS+1);
    let mut stmt=db.prepare(&sql)?;let mut rows=stmt.query([])?;let mut result=SmartMedia{caps,rows:BTreeMap::new()};let mut count=0;
    while let Some(row)=rows.next()?{count+=1;if count>MAX_ROWS{return Ok(SmartMedia::default())}let id:i64=row.get(0)?;if id<=0||!visible.contains(&id){continue}let kind:i64=row.get(1)?;let sub=row.get::<_,Option<i64>>(2)?;let front=row.get::<_,Option<i64>>(3)?;let depth=row.get::<_,Option<i64>>(4)?;let uti=row.get::<_,Option<String>>(5)?;
        if result.rows.insert(id,parse(kind,sub,front,depth,uti.as_deref())).is_some(){return Ok(SmartMedia::default())}
    }
    Ok(result)
}
pub(super) fn read_smart_media(db:&Connection,table:&str,visible:&BTreeSet<i64>)->SmartMedia{read_impl(db,table,visible).unwrap_or_default()}

#[cfg(test)]
mod tests{
    use super::*;use AppleMediaSubtype::*;
    #[test]fn exact_codes_not_bitmask(){assert_eq!(parse(0,Some(1),None,None,None),vec![Panorama]);assert_eq!(parse(0,Some(2),None,None,None),vec![LivePhoto]);assert_eq!(parse(0,Some(10),None,None,None),vec![Screenshot]);assert_eq!(parse(1,Some(101),None,None,None),vec![SlowMotion]);assert_eq!(parse(1,Some(102),None,None,None),vec![TimeLapse]);assert_eq!(parse(1,Some(103),None,None,None),vec![ScreenRecording]);assert!(parse(0,Some(101),None,None,None).is_empty());assert!(parse(1,Some(2),Some(1),Some(1),Some("public.camera-raw-image")).is_empty());assert!(parse(0,Some(3),Some(9),Some(-1),Some("public.jpeg")).is_empty());assert_eq!(parse(0,Some(0),Some(1),Some(2),Some("com.adobe.raw-image")),vec![FrontCamera,PortraitDepth,Raw]);}
    #[test]fn exact_visible_rows_and_optional_fields(){let d=Connection::open_in_memory().unwrap();d.execute_batch("CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZKIND INTEGER,ZKINDSUBTYPE INTEGER,ZDERIVEDCAMERACAPTUREDEVICE INTEGER,ZDEPTHTYPE INTEGER,ZUNIFORMTYPEIDENTIFIER TEXT);INSERT INTO ZASSET VALUES(1,0,0,0,0,1,0,0,'public.jpeg'),(2,0,0,0,1,103,1,1,'public.movie'),(3,1,0,0,0,10,1,1,'com.adobe.raw-image'),(4,0,1,0,0,10,1,1,'com.adobe.raw-image'),(5,0,0,2,0,10,1,1,'com.adobe.raw-image'),(6,0,0,NULL,0,10,1,1,'com.adobe.raw-image'),(7,0,0,0,0,2,1,1,'public.camera-raw-image'),(8,0,0,0,0,'bad','bad','bad','public.jpeg'),(9,0,0,0,0,10,1,1,'com.adobe.raw-image');").unwrap();let i=read_smart_media(&d,"ZASSET",&(1..=8).collect());assert_eq!(i.capabilities(),AppleMediaCapabilities{kind_subtype:true,front_camera:true,portrait_depth:true,raw:true});assert_eq!(i.subtypes(1),Some([Panorama].as_slice()));assert_eq!(i.subtypes(2),Some([ScreenRecording].as_slice()));for id in [3,4,5,6,9]{assert!(i.subtypes(id).is_none())}assert_eq!(i.subtypes(7),Some([FrontCamera,PortraitDepth,LivePhoto,Raw].as_slice()));assert!(i.subtypes(8).unwrap().is_empty());}
    #[test]fn unknown_schema_and_independent_supported_fields(){let d=Connection::open_in_memory().unwrap();d.execute_batch("CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZKIND INTEGER,ZUNIFORMTYPEIDENTIFIER TEXT);INSERT INTO ZASSET VALUES(1,0,0,0,0,'com.adobe.raw-image');").unwrap();let ids=[1].into_iter().collect();let i=read_smart_media(&d,"ZASSET",&ids);assert_eq!(i.capabilities(),AppleMediaCapabilities{raw:true,..Default::default()});assert_eq!(i.subtypes(1),Some([Raw].as_slice()));assert_eq!(read_smart_media(&d,"ZGENERICASSET",&ids).capabilities(),Default::default());let d=Connection::open_in_memory().unwrap();d.execute_batch("CREATE TABLE ZASSET(Z_PK INTEGER,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZKIND INTEGER,ZKINDSUBTYPE INTEGER);INSERT INTO ZASSET VALUES(1,0,0,0,0,10);").unwrap();assert_eq!(read_smart_media(&d,"ZASSET",&ids).capabilities(),Default::default());}
}