//! Narrow read-only adapter for existing iPhone collection metadata only.
//! Sources: iLEAPP photosMetadata.py blob 60e87038fd715d95e9efe2c900fc1a180be97d6c
//! and Ph016AssetPeopleandDetFaces.py blob 2b191530d4ef936b51e7f14e03e04f7ee98e4fb6.
//! No vision, geocoding, contact blobs, memory predicates or photo-library writes.
use crate::catalog::{AppleCollectionKind,AppleCollectionTag};
use rusqlite::Connection;
use std::collections::{BTreeMap,BTreeSet};

const MAX_ROWS:usize=500_000;
const MAX_PER_ASSET:usize=1000;
#[derive(Clone,Copy,PartialEq)]
pub struct AppleLocation{pub latitude:f64,pub longitude:f64}
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct AppleCollectionCapabilities{pub persons:bool,pub coordinates:bool,pub memories:bool}
#[derive(Default)]
pub(super) struct ExistingCollections{
    persons:Option<BTreeMap<i64,Vec<AppleCollectionTag>>>,
    locations:Option<BTreeMap<i64,AppleLocation>>,
}
impl std::fmt::Debug for AppleLocation {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str("AppleLocation(<local coordinates>)")}}
impl std::fmt::Debug for ExistingCollections {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.debug_struct("ExistingCollections").field("person_rows",&self.persons.as_ref().map(|m|m.len())).field("location_rows",&self.locations.as_ref().map(|m|m.len())).finish()}}
impl ExistingCollections{
    pub(super) fn capabilities(&self)->AppleCollectionCapabilities{AppleCollectionCapabilities{persons:self.persons.is_some(),coordinates:self.locations.is_some(),memories:false}}
    pub(super) fn memberships(&self,id:i64)->Option<&[AppleCollectionTag]>{self.persons.as_ref()?.get(&id).map(Vec::as_slice)}
    pub(super) fn location(&self,id:i64)->Option<AppleLocation>{self.locations.as_ref()?.get(&id).copied()}
}
fn columns(db:&Connection,table:&str)->rusqlite::Result<Option<BTreeSet<String>>>{
    let real:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",[table],|r|r.get(0))?;
    if !real{return Ok(None)}
    let mut stmt=db.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
    let mut cols=BTreeSet::new();let mut single_pk=false;let mut pk=0;
    let mut rows=stmt.query([])?;while let Some(row)=rows.next()?{let name:String=row.get(1)?;let kind:String=row.get(2)?;let key:i64=row.get(5)?;if key>0{pk+=1;if name=="Z_PK"&&kind.eq_ignore_ascii_case("INTEGER")&&key==1{single_pk=true}}cols.insert(name);}
    if !single_pk||pk!=1{return Ok(None)}Ok(Some(cols))
}
fn includes(cols:&BTreeSet<String>,keys:&[&str])->bool{keys.iter().all(|c|cols.contains(*c))}
fn valid_uuid(s:&str)->bool{s.len()==36&&s.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i){b==b'-'}else{b.is_ascii_hexdigit()})}
fn valid_title(s:&str)->bool{!s.trim().is_empty()&&s.chars().count()<=100&&!s.chars().any(char::is_control)}
fn asset_table<'a>(table:&'a str,db:&Connection)->rusqlite::Result<Option<(&'a str,BTreeSet<String>)>>{
    if !matches!(table,"ZASSET"|"ZGENERICASSET"){return Ok(None)}
    Ok(columns(db,table)?.filter(|c|includes(c,&["Z_PK","ZHIDDEN","ZTRASHEDSTATE","ZVISIBILITYSTATE"])).map(|c|(table,c)))
}
fn visible_ids(db:&Connection,table:&str,visible:&BTreeSet<i64>)->rusqlite::Result<Option<BTreeSet<i64>>>{
    let Some((table,_))=asset_table(table,db)?else{return Ok(None)};
    let mut stmt=db.prepare(&format!("SELECT Z_PK FROM {table} WHERE ZHIDDEN=0 AND ZTRASHEDSTATE=0 AND ZVISIBILITYSTATE=0 LIMIT {}",MAX_ROWS+1))?;
    let mut rows=stmt.query([])?;let mut ids=BTreeSet::new();let mut count=0;
    while let Some(row)=rows.next()?{count+=1;if count>MAX_ROWS{return Ok(None)}let id:i64=row.get(0)?;if id>0&&visible.contains(&id){ids.insert(id);}}
    Ok(Some(ids))
}
fn coordinates(db:&Connection,table:&str,visible:&BTreeSet<i64>)->rusqlite::Result<Option<BTreeMap<i64,AppleLocation>>>{
    let Some((table,cols))=asset_table(table,db)?else{return Ok(None)};
    if !includes(&cols,&["ZLATITUDE","ZLONGITUDE"]){return Ok(None)}
    let mut stmt=db.prepare(&format!("SELECT Z_PK,ZLATITUDE,ZLONGITUDE FROM {table} WHERE ZHIDDEN=0 AND ZTRASHEDSTATE=0 AND ZVISIBILITYSTATE=0 AND typeof(ZLATITUDE) IN ('real','integer') AND typeof(ZLONGITUDE) IN ('real','integer') LIMIT {}",MAX_ROWS+1))?;
    let mut rows=stmt.query([])?;let mut result=BTreeMap::new();let mut count=0;
    while let Some(row)=rows.next()?{count+=1;if count>MAX_ROWS{return Ok(None)}let id:i64=row.get(0)?;if !visible.contains(&id){continue}let lat:f64=row.get(1)?;let lon:f64=row.get(2)?;
        // iLEAPP reports -180 as Apple missing-location sentinel in both columns.
        // Keep mathematically valid 0/0, and +180; never infer a place name.
        if lat.is_finite()&&lon.is_finite()&&(-90.0..=90.0).contains(&lat)&&(-180.0..=180.0).contains(&lon)&&lon!=-180.0{result.insert(id,AppleLocation{latitude:lat,longitude:lon});}
    }Ok(Some(result))
}
fn people(db:&Connection,table:&str,visible:&BTreeSet<i64>)->rusqlite::Result<Option<BTreeMap<i64,Vec<AppleCollectionTag>>>>{
    // Only modern ZASSET schemas with the exact tested relation pair; never mix
    // columns across schema versions or use torso/temporal observations.
    if table!="ZASSET"{return Ok(None)}
    let Some(visible)=visible_ids(db,table,visible)?else{return Ok(None)};
    let Some(face)=columns(db,"ZDETECTEDFACE")?else{return Ok(None)};
    let Some(person)=columns(db,"ZPERSON")?else{return Ok(None)};
    if !includes(&face,&["ZHIDDEN","ZISINTRASH","ZASSETVISIBLE"])||!includes(&person,&["ZPERSONUUID","ZDISPLAYNAME","ZFULLNAME","ZVERIFIEDTYPE","ZCLOUDDELETESTATE","ZMERGETARGETPERSON"]){return Ok(None)}
    let old=includes(&face,&["ZASSET","ZPERSON"]);let new=includes(&face,&["ZASSETFORFACE","ZPERSONFORFACE"]);
    let (asset_fk,person_fk)=match(old,new){(true,false) if !face.contains("ZASSETFORFACE")&&!face.contains("ZPERSONFORFACE")=>("ZASSET","ZPERSON"),(false,true) if !face.contains("ZASSET")&&!face.contains("ZPERSON")=>("ZASSETFORFACE","ZPERSONFORFACE"),_=>return Ok(None)};
    // Ph016: verified type 1 means a contact-matched name, 0 means not verified.
    // We never read the contact dictionary, phone/email, face crops or prints.
    // Independently require camera-roll visibility and known nondeleted states.
    let sql=format!("SELECT f.{asset_fk},p.Z_PK,p.ZPERSONUUID,p.ZDISPLAYNAME,p.ZFULLNAME FROM ZDETECTEDFACE f JOIN ZPERSON p ON p.Z_PK=f.{person_fk} JOIN ZASSET a ON a.Z_PK=f.{asset_fk} WHERE a.ZHIDDEN=0 AND a.ZTRASHEDSTATE=0 AND a.ZVISIBILITYSTATE=0 AND f.ZHIDDEN=0 AND f.ZISINTRASH=0 AND f.ZASSETVISIBLE=1 AND p.ZVERIFIEDTYPE=1 AND p.ZCLOUDDELETESTATE=0 AND (p.ZMERGETARGETPERSON IS NULL OR p.ZMERGETARGETPERSON=0) LIMIT {}",MAX_ROWS+1);
    let mut stmt=db.prepare(&sql)?;let mut rows=stmt.query([])?;let mut count=0;
    let mut result:BTreeMap<_,Vec<AppleCollectionTag>>=visible.iter().map(|id|(*id,Vec::new())).collect();let mut uuid_owner=BTreeMap::<String,i64>::new();let mut dedup=BTreeSet::new();
    while let Some(row)=rows.next()?{count+=1;if count>MAX_ROWS{return Ok(None)}let asset:i64=row.get(0)?;if !visible.contains(&asset){continue}let person:i64=row.get(1)?;if person<=0{continue}
        let Some(uuid)=row.get::<_,Option<String>>(2)?.filter(|u|valid_uuid(u)).map(|u|u.to_ascii_lowercase())else{continue};
        if uuid_owner.insert(uuid.clone(),person).is_some_and(|prior|prior!=person){return Ok(None)}
        let display:Option<String>=row.get(3)?;let full:Option<String>=row.get(4)?;
        let Some(title)=display.filter(|s|valid_title(s)).or_else(||full.filter(|s|valid_title(s)))else{continue};
        if !dedup.insert((asset,uuid.clone())){continue}
        let list=result.get_mut(&asset).expect("known visible ID");if list.len()>=MAX_PER_ASSET{return Ok(None)}
        list.push(AppleCollectionTag{kind:AppleCollectionKind::Person,uuid,title});
    }
    Ok(Some(result))
}
pub(super) fn read_existing(db:&Connection,table:&str,visible:&BTreeSet<i64>)->ExistingCollections{
    // Features fail separately: an unknown/ambiguous people schema doesn't
    // suppress verified coordinates, ordinary albums, or photo transfer.
    ExistingCollections{persons:people(db,table,visible).ok().flatten(),locations:coordinates(db,table,visible).ok().flatten()}
}

#[cfg(test)]
mod tests{
    use super::*;
    fn db(pair:(&str,&str))->Connection{
        let db=Connection::open_in_memory().unwrap();db.execute_batch(&format!("CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZLATITUDE REAL,ZLONGITUDE REAL); INSERT INTO ZASSET VALUES(1,0,0,0,0,0),(2,1,0,0,1,2),(3,0,1,0,1,2),(4,0,0,2,1,2),(5,0,0,0,45,-180),(6,0,0,0,91,2),(7,0,0,0,10,180),(8,NULL,0,0,1,2),(9,0,0,0,1,2); CREATE TABLE ZDETECTEDFACE(Z_PK INTEGER PRIMARY KEY,{} INTEGER,{} INTEGER,ZHIDDEN INTEGER,ZISINTRASH INTEGER,ZASSETVISIBLE INTEGER); CREATE TABLE ZPERSON(Z_PK INTEGER PRIMARY KEY,ZPERSONUUID TEXT,ZDISPLAYNAME TEXT,ZFULLNAME TEXT,ZVERIFIEDTYPE INTEGER,ZCLOUDDELETESTATE INTEGER,ZMERGETARGETPERSON INTEGER); INSERT INTO ZPERSON VALUES(1,'00000000-0000-0000-0000-000000000001','Synthetic A','Synthetic Full A',1,0,NULL),(2,'00000000-0000-0000-0000-000000000002','Unverified',NULL,0,0,NULL),(3,'00000000-0000-0000-0000-000000000003','Deleted',NULL,1,1,NULL),(4,'00000000-0000-0000-0000-000000000004','Merged',NULL,1,0,1),(5,'00000000-0000-0000-0000-000000000005',NULL,NULL,1,0,NULL); INSERT INTO ZDETECTEDFACE VALUES(1,1,1,0,0,1),(2,1,1,0,0,1),(3,2,1,0,0,1),(4,3,1,0,0,1),(5,4,1,0,0,1),(6,1,2,0,0,1),(7,1,3,0,0,1),(8,1,4,0,0,1),(9,1,5,0,0,1),(10,7,1,1,0,1),(11,7,1,0,1,1),(12,7,1,0,0,0),(13,8,1,0,0,1),(14,9,1,0,0,1);",pair.0,pair.1)).unwrap();db
    }
    #[test]fn exact_legacy_and_modern_people_and_locations(){for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{let db=db(pair);let visible=(1..=8).collect();let x=read_existing(&db,"ZASSET",&visible);assert_eq!(x.capabilities(),AppleCollectionCapabilities{persons:true,coordinates:true,memories:false});assert_eq!(x.memberships(1).unwrap().len(),1);assert_eq!(x.memberships(1).unwrap()[0].title,"Synthetic A");for id in [2,3,4,8,9]{assert!(x.memberships(id).is_none());assert!(x.location(id).is_none())}assert!(x.memberships(7).unwrap().is_empty());assert_eq!(x.location(1),Some(AppleLocation{latitude:0.,longitude:0.}));assert_eq!(x.location(7),Some(AppleLocation{latitude:10.,longitude:180.}));assert_eq!(x.location(5),None);assert_eq!(x.location(6),None);}}
    #[test]fn mixed_or_ambiguous_face_schema_fails_independently(){let mixed=db(("ZASSET","ZPERSONFORFACE"));let x=read_existing(&mixed,"ZASSET",&[1].into_iter().collect());assert!(!x.capabilities().persons);assert!(x.capabilities().coordinates);let db=db(("ZASSET","ZPERSON"));db.execute_batch("ALTER TABLE ZDETECTEDFACE ADD COLUMN ZASSETFORFACE INTEGER").unwrap();assert!(!read_existing(&db,"ZASSET",&[1].into_iter().collect()).capabilities().persons);}
    #[test]fn duplicate_person_uuid_is_not_guessed(){let db=db(("ZASSET","ZPERSON"));db.execute_batch("INSERT INTO ZPERSON VALUES(6,'00000000-0000-0000-0000-000000000001','Ambiguous',NULL,1,0,NULL);INSERT INTO ZDETECTEDFACE VALUES(15,1,6,0,0,1);").unwrap();let x=read_existing(&db,"ZASSET",&[1].into_iter().collect());assert!(!x.capabilities().persons);assert!(x.capabilities().coordinates);}
}