//! Opt-in source-side cloud identity availability. Never authenticates, reads
//! media, downloads, persists identifiers, or maps a device asset to cloud.
//! The only returned values are bounded aggregate counts.
use super::apple_memory_probe::{ordinary_columns,integer,exact_pk};
use rusqlite::Connection;
use std::{collections::{BTreeMap,BTreeSet},time::{Duration,Instant}};
const MAX_ROWS:usize=500_000;
type Uuid=[u8;16];
#[derive(Clone,Copy)]
enum Guid { Absent,Malformed,Opaque(&'static str),Nil,Valid(Uuid) }
pub(super) fn text_column(cols:&BTreeMap<String,(String,i64)>,name:&str)->bool{
    cols.get(name).is_some_and(|(ty,_)|matches!(ty.to_ascii_uppercase().as_str(),"TEXT"|"VARCHAR"|"VARCHAR(36)"|"CHAR(36)"))
}
pub(super) fn decode_uuid(s:&str)->Option<Uuid>{
    if s.len()!=36{return None}
    let mut out=[0;16];let mut n=0usize;
    for (i,b) in s.bytes().enumerate(){
        if matches!(i,8|13|18|23){if b!=b'-'{return None}continue}
        let v=match b{b'0'..=b'9'=>b-b'0',b'a'..=b'f'=>b-b'a'+10,b'A'..=b'F'=>b-b'A'+10,_=>return None};
        out[n/2]|=if n%2==0{v<<4}else{v};n+=1;
    }
    if n!=32{None}else{Some(out)}
}
fn guid(row:&rusqlite::Row<'_>,status:usize,value:usize)->Option<Guid>{
    match row.get::<_,i64>(status).ok()?{
        0=>Some(Guid::Absent),
        1=>Some(Guid::Malformed),
        2=>Some(match row.get::<_,String>(value).ok().and_then(|s|decode_uuid(&s)){Some(id) if id==[0;16]=>Guid::Nil,Some(id)=>Guid::Valid(id),None=>Guid::Opaque("len36_non_uuid")}),
        3=>Some(Guid::Opaque("len1_35")),4=>Some(Guid::Opaque("len37_128")),5=>Some(Guid::Opaque("len129_plus")),
        _=>None,
    }
}
struct VisibleRow { cloud:Guid,local:Guid,class:i64,year:Option<i32>,candidate:bool }
fn fields(column:&str)->String{
    // Only source text exactly 36 UTF-8 bytes reaches the bounded parser.
    format!("CASE WHEN {column} IS NULL OR (typeof({column})='text' AND {column}='') THEN 0 WHEN typeof({column})!='text' THEN 1 WHEN length(CAST({column} AS BLOB))=36 THEN 2 WHEN length(CAST({column} AS BLOB))<36 THEN 3 WHEN length(CAST({column} AS BLOB))<=128 THEN 4 ELSE 5 END,CASE WHEN typeof({column})='text' AND length(CAST({column} AS BLOB))=36 THEN {column} ELSE NULL END")
}
fn add(report:&mut BTreeMap<String,u64>,key:String){*report.entry(key).or_default()+=1}
fn inc(map:&mut BTreeMap<Uuid,u64>,guid:Guid){if let Guid::Valid(id)=guid{*map.entry(id).or_default()+=1}}
fn bucket(map:&BTreeMap<Uuid,u64>,guid:Guid)->&'static str{
    match guid{Guid::Absent=>"absent",Guid::Malformed=>"malformed",Guid::Opaque(_)=>"opaque",Guid::Nil=>"nil_uuid",Guid::Valid(id)=>if map.get(&id)==Some(&1){"unique"}else{"duplicate"}}
}
pub(super) fn cloud_identity_diagnostic(db:&Connection,table:&str,candidates:&BTreeSet<i64>)->Option<BTreeMap<String,u64>>{
    let deadline=Instant::now()+Duration::from_secs(2);
    if !matches!(table,"ZASSET"|"ZGENERICASSET"){return None}
    let c=ordinary_columns(db,table)?;
    if !exact_pk(&c)||!["ZHIDDEN","ZTRASHEDSTATE","ZVISIBILITYSTATE"].iter().all(|k|integer(&c,k))||!text_column(&c,"ZCLOUDASSETGUID")||!c.contains_key("ZDIRECTORY"){return None}
    let local_available=text_column(&c,"ZUUID");
    let local_fields=if local_available{fields("ZUUID")}else{"0,NULL".into()};
    let date_available=c.contains_key("ZDATECREATED");
    let year=if date_available{"CASE WHEN typeof(ZDATECREATED) IN ('integer','real') AND ZDATECREATED BETWEEN -62000000000.0 AND 252000000000.0 THEN CAST(strftime('%Y',(CASE WHEN ZDATECREATED<CAST(ZDATECREATED AS INTEGER) THEN CAST(ZDATECREATED AS INTEGER)-1 ELSE CAST(ZDATECREATED AS INTEGER) END)+978307200,'unixepoch') AS INTEGER) ELSE NULL END"}else{"NULL"};
    let sql=format!("SELECT Z_PK,CASE WHEN typeof(ZHIDDEN)='integer' AND ZHIDDEN=0 AND typeof(ZTRASHEDSTATE)='integer' AND ZTRASHEDSTATE=0 AND typeof(ZVISIBILITYSTATE)='integer' AND ZVISIBILITYSTATE=0 THEN 1 ELSE 0 END,{},{} ,CASE WHEN ZDIRECTORY IS NULL OR (typeof(ZDIRECTORY)='text' AND ZDIRECTORY='') THEN 0 WHEN typeof(ZDIRECTORY)='text' AND lower(substr(ZDIRECTORY,1,5))='dcim/' THEN 1 WHEN typeof(ZDIRECTORY)='text' AND (lower(ZDIRECTORY)='photodata/cplassets' OR lower(substr(ZDIRECTORY,1,20))='photodata/cplassets/') THEN 2 WHEN typeof(ZDIRECTORY)='text' AND (lower(ZDIRECTORY)='photodata/sync' OR lower(substr(ZDIRECTORY,1,15))='photodata/sync/') THEN 3 ELSE 4 END,{} FROM {} LIMIT {}",fields("ZCLOUDASSETGUID"),local_fields,year,table,MAX_ROWS+1);
    let mut q=db.prepare(&sql).ok()?;let mut rows=q.query([]).ok()?;
    let mut cloud_counts=BTreeMap::new();let mut local_counts=BTreeMap::new();let mut visible=Vec::new();let mut total=0u64;
    while let Some(r)=rows.next().ok()?{
        total+=1;if total>MAX_ROWS as u64||Instant::now()>=deadline{return None}
        let pk:i64=r.get(0).ok()?;if pk<=0{return None}
        let cloud=guid(r,2,3)?;let local=guid(r,4,5)?;
        // Include excluded rows in uniqueness checks: a hidden duplicate must
        // never make a visible GUID look uniquely linked.
        inc(&mut cloud_counts,cloud);if local_available{inc(&mut local_counts,local)}
        if r.get::<_,i64>(1).ok()?==1{visible.push(VisibleRow{cloud,local,class:r.get(6).ok()?,year:r.get(7).ok()?,candidate:candidates.contains(&pk)});}
    }
    let mut report=BTreeMap::new();
    for k in ["visible_rows","unique","duplicate","absent","malformed","visible_candidate_rows","visible_source_only_rows","candidate_unique","source_only_unique","source_only_duplicate","source_only_absent","source_only_malformed","candidate_duplicate","candidate_absent","candidate_malformed","local_unique","local_duplicate","local_absent","local_malformed","unique_local_cloud_pair_equal","unique_local_cloud_pair_different"]{report.insert(format!("cloud_identity.{k}"),0);}
    for b in ["opaque","nil_uuid"]{for prefix in ["","candidate_","source_only_","local_"]{report.insert(format!("cloud_identity.{prefix}{b}"),0);}}
    for kind in ["cloud","local"]{for category in ["len1_35","len36_non_uuid","len37_128","len129_plus"]{report.insert(format!("cloud_identity.{kind}_opaque.{category}"),0);}}
    report.insert("cloud_identity.source_rows".into(),total);
    report.insert("cloud_identity.local_uuid_available".into(),u64::from(local_available));report.insert("cloud_identity.capture_year_available".into(),u64::from(date_available));
    for v in visible{
        if Instant::now()>=deadline{return None}
        add(&mut report,"cloud_identity.visible_rows".into());
        let scope=if v.candidate{"candidate"}else{"source_only"};
        add(&mut report,format!("cloud_identity.visible_{scope}_rows"));
        if let Guid::Opaque(kind)=v.cloud{add(&mut report,format!("cloud_identity.cloud_opaque.{kind}"));}
        let b=bucket(&cloud_counts,v.cloud);add(&mut report,format!("cloud_identity.{b}"));add(&mut report,format!("cloud_identity.{scope}_{b}"));
        let class=match v.class{0=>"unset",1=>"dcim",2=>"cpl",3=>"sync",4=>"other",_=>return None};
        let year=match v.year{Some(n) if(1900..=2100).contains(&n)=>n.to_string(),Some(_)=>"outside".into(),None=>"unknown".into()};
        add(&mut report,format!("cloud_identity.class.{class}.{b}"));
        add(&mut report,format!("cloud_identity.year.{year}.{class}.{b}"));
        if local_available{
            if let Guid::Opaque(kind)=v.local{add(&mut report,format!("cloud_identity.local_opaque.{kind}"));}
            let l=bucket(&local_counts,v.local);add(&mut report,format!("cloud_identity.local_{l}"));
            if b=="unique"&&l=="unique"{
                if let (Guid::Valid(a),Guid::Valid(b))=(v.cloud,v.local){add(&mut report,format!("cloud_identity.unique_local_cloud_pair_{}",if a==b{"equal"}else{"different"}));}
            }
        }
    }
    Some(report)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn source_only_unique_and_duplicates_across_visibility_have_fixed_counts(){
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZDIRECTORY TEXT,ZCLOUDASSETGUID VARCHAR,ZUUID VARCHAR,ZDATECREATED REAL,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER);
         INSERT INTO ZASSET VALUES(1,'DCIM/100APPLE','aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa','AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA',0,0,0,0),
         (2,'PhotoData/CPLAssets/group3','bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb','cccccccc-cccc-cccc-cccc-cccccccccccc',-31536000,0,0,0),
         (3,'PhotoData/Sync','dddddddd-dddd-dddd-dddd-dddddddddddd','eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee',0,0,0,0),
         (4,'Private','DDDDDDDD-DDDD-DDDD-DDDD-DDDDDDDDDDDD',NULL,NULL,1,0,0),
         (5,'DCIM/100APPLE',NULL,'ffffffff-ffff-ffff-ffff-ffffffffffff',NULL,0,0,0),
         (6,'Private',X'ABCD','garbage',NULL,0,0,0),
         (7,NULL,'not-an-id',NULL,NULL,0,0,0),
         (8,'DCIM/100APPLE','00000000-0000-0000-0000-000000000000','ffffffff-ffff-ffff-ffff-ffffffffffff',0,0,0,0);").unwrap();
        let r=cloud_identity_diagnostic(&db,"ZASSET",&BTreeSet::from([1,5,8])).unwrap();
        assert_eq!(r["cloud_identity.source_rows"],8);assert_eq!(r["cloud_identity.visible_rows"],7);
        assert_eq!(r["cloud_identity.unique"],2);assert_eq!(r["cloud_identity.duplicate"],1);assert_eq!(r["cloud_identity.absent"],1);assert_eq!(r["cloud_identity.malformed"],1);assert_eq!(r["cloud_identity.opaque"],1);assert_eq!(r["cloud_identity.nil_uuid"],1);assert_eq!(r["cloud_identity.cloud_opaque.len1_35"],1);
        assert_eq!(r["cloud_identity.candidate_unique"],1);assert_eq!(r["cloud_identity.source_only_unique"],1);
        assert_eq!(r["cloud_identity.class.cpl.unique"],1);assert_eq!(r["cloud_identity.class.sync.duplicate"],1);assert_eq!(r["cloud_identity.year.2000.cpl.unique"],1);
        assert_eq!(r["cloud_identity.unique_local_cloud_pair_equal"],1);assert_eq!(r["cloud_identity.unique_local_cloud_pair_different"],1);
        assert_eq!(r["cloud_identity.local_duplicate"],2);assert!(!format!("{r:?}").contains("aaaaaaaa"));assert!(!format!("{r:?}").contains("Private"));
        db.execute_batch("ALTER TABLE ZASSET RENAME TO OLD;CREATE VIEW ZASSET AS SELECT * FROM OLD;").unwrap();
        assert!(cloud_identity_diagnostic(&db,"ZASSET",&BTreeSet::new()).is_none());
    }
    #[test]fn strict_shape_and_optional_fields_do_not_make_guesses(){
        assert!(decode_uuid("ZZZZZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZZZZZZZZZ").is_none());
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE ZGENERICASSET(Z_PK INTEGER PRIMARY KEY,ZDIRECTORY VARCHAR,ZCLOUDASSETGUID TEXT,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER);INSERT INTO ZGENERICASSET VALUES(1,'PhotoData/CPLAssets','12345678-1234-1234-1234-123456789012',0,0,0),(2,'PhotoData/CPLAssets','ZZZZZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZZZZZZZZZ',0,0,0),(3,'PhotoData/CPLAssets','1234567890123456789012345678901234567',0,0,0),(4,'PhotoData/CPLAssets',printf('%0130d',0),0,0,0);").unwrap();
        let r=cloud_identity_diagnostic(&db,"ZGENERICASSET",&BTreeSet::new()).unwrap();
        assert_eq!(r["cloud_identity.local_uuid_available"],0);
        assert_eq!(r["cloud_identity.capture_year_available"],0);
        assert_eq!(r["cloud_identity.year.unknown.cpl.unique"],1);assert_eq!(r["cloud_identity.opaque"],3);assert_eq!(r["cloud_identity.cloud_opaque.len36_non_uuid"],1);assert_eq!(r["cloud_identity.cloud_opaque.len37_128"],1);assert_eq!(r["cloud_identity.cloud_opaque.len129_plus"],1);
        assert_eq!(r["cloud_identity.unique_local_cloud_pair_equal"],0);
    }
}
