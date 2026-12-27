//! Explicit aggregate-only diagnostic for separate stored Memory membership roles.
//! Source relationship names: iLEAPP entity-renumbering tests, Koenig iOS14/15
//! extended curated join, and iOS runtime model headers. No predicate/title/media
//! decoding or native UI/ordering claims; no import/catalog mutation.
use rusqlite::Connection;
use std::{collections::{BTreeMap,BTreeSet},time::{Duration,Instant}};
const MAX_ROWS:usize=500_000;
const MAX_MEMORIES:usize=10_000;

pub(super) fn ordinary_columns(db:&Connection,table:&str)->Option<BTreeMap<String,(String,i64)>>{
    if table.len()>100||!table.bytes().all(|b|b.is_ascii_uppercase()||b.is_ascii_digit()||b==b'_'){return None}
    let ordinary:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND name=?1 AND type='table')",[table],|r|r.get(0)).ok()?;
    if !ordinary{return None}
    let mut stmt=db.prepare(&format!("PRAGMA main.table_info(\"{table}\")")).ok()?;
    let cols=stmt.query_map([],|r|Ok((r.get::<_,String>(1)?,(r.get::<_,String>(2)?,r.get::<_,i64>(5)?)))).ok()?.collect::<rusqlite::Result<BTreeMap<_,_>>>().ok()?;
    Some(cols)
}
pub(super) fn integer(cols:&BTreeMap<String,(String,i64)>,name:&str)->bool{cols.get(name).is_some_and(|(ty,_)|ty.eq_ignore_ascii_case("INTEGER"))}
pub(super) fn exact_pk(cols:&BTreeMap<String,(String,i64)>)->bool{
    integer(cols,"Z_PK")&&cols.get("Z_PK").is_some_and(|(_,pk)|*pk==1)&&cols.values().filter(|(_,pk)|*pk>0).count()==1
}
fn entities(db:&Connection,deadline:Instant)->Option<(Vec<i64>,i64)>{
    let c=ordinary_columns(db,"Z_PRIMARYKEY")?;if !integer(&c,"Z_ENT")||!c.contains_key("Z_NAME"){return None}
    let mut stmt=db.prepare("SELECT Z_ENT,CASE WHEN Z_NAME='Asset' THEN 'asset' WHEN Z_NAME='GenericAsset' THEN 'asset' WHEN Z_NAME='Memory' THEN 'memory' ELSE 'other' END FROM Z_PRIMARYKEY LIMIT 10001").ok()?;
    let mut rows=stmt.query([]).ok()?;let mut seen=BTreeSet::new();let mut assets=Vec::new();let mut memory=None;
    while let Some(row)=rows.next().ok()?{if Instant::now()>=deadline||seen.len()>=10_000{return None}let n:i64=row.get(0).ok()?;if !(1..=99999).contains(&n)||!seen.insert(n){return None}let ty:String=row.get(1).ok()?;match ty.as_str(){"asset"=>assets.push(n),"memory"=>{if memory.replace(n).is_some(){return None}},_=>{}}}
    if assets.is_empty(){return None}Some((assets,memory?))
}
struct MemberState{key:Option<i64>,active:bool}
fn role(db:&Connection,entities:&[i64],memory_id:i64,tail:&str,asset_tail:&str,visible:&BTreeSet<i64>,all_assets:&BTreeSet<i64>,candidate:&BTreeSet<i64>,memories:&BTreeMap<i64,MemberState>,deadline:Instant)->Option<BTreeMap<String,u64>>{
    let mut found=None;
    for n in entities{
        let name=format!("Z_{n}{tail}");let a=format!("Z_{n}{asset_tail}");let m=format!("Z_{memory_id}{tail}");
        let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=?1)",[&name],|r|r.get(0)).ok()?;
        if !exists{continue}
        let cols=ordinary_columns(db,&name)?;
        if !integer(&cols,&a)||!integer(&cols,&m)||found.replace((name,a,m)).is_some(){return None}
    }
    let (name,a,m)=found?;
    // No SQL joins, grouping, sorting or count over unbounded rows. The only
    // dynamic identifiers are positive entity indices and fixed role suffixes.
    let sql=format!("SELECT \"{m}\",\"{a}\" FROM \"{name}\" LIMIT {}",MAX_ROWS+1);
    let mut stmt=db.prepare(&sql).ok()?;let mut rows=stmt.query([]).ok()?;let mut n=0usize;let mut unique=BTreeSet::new();let mut candidate_links=0u64;let mut rejected=0u64;let mut hidden=0u64;let mut missing=0u64;let mut duplicate=0u64;
    let mut source_groups=BTreeSet::new();let mut candidate_groups=BTreeSet::new();let mut source_key=0u64;let mut candidate_key=0u64;
    while let Some(r)=rows.next().ok()?{
        n+=1;if n>MAX_ROWS||Instant::now()>=deadline{return None}
        let (Some(mid),Some(aid))=(r.get::<_,Option<i64>>(0).ok()?,r.get::<_,Option<i64>>(1).ok()?)else{missing+=1;continue};
        let Some(memory)=memories.get(&mid)else{missing+=1;continue};
        if !memory.active{rejected+=1;continue}
        if !all_assets.contains(&aid){missing+=1;continue}
        if !visible.contains(&aid){hidden+=1;continue}
        if !unique.insert((mid,aid)){duplicate+=1;continue}
        source_groups.insert(mid);if memory.key==Some(aid){source_key+=1}
        if candidate.contains(&aid){candidate_links+=1;candidate_groups.insert(mid);if memory.key==Some(aid){candidate_key+=1}}
    }
    Some(BTreeMap::from([
        ("link_rows".into(),n as u64),("unique_visible_source_links".into(),unique.len() as u64),("unique_candidate_links".into(),candidate_links),
        ("source_records_with_members".into(),source_groups.len() as u64),("records_with_candidate_members".into(),candidate_groups.len() as u64),
        ("key_in_visible_source_members".into(),source_key),("key_in_candidate_members".into(),candidate_key),
        ("duplicate_visible_link_rows".into(),duplicate),("inactive_memory_links".into(),rejected),("not_visible_source_links".into(),hidden),("missing_relationship_endpoints".into(),missing),
    ]))
}
/// Independent from the People schema. Explicit probe only. Counts describe
/// exact stored source relations, not Apple-visible presentation or order.
pub(super) fn memory_diagnostic(db:&Connection,table:&str,candidate:&BTreeSet<i64>)->Option<BTreeMap<String,u64>>{
    let deadline=Instant::now()+Duration::from_secs(2);
    if !matches!(table,"ZASSET"|"ZGENERICASSET"){return None}
    let ac=ordinary_columns(db,table)?;let mc=ordinary_columns(db,"ZMEMORY")?;
    if !exact_pk(&ac)||!exact_pk(&mc)||!["ZHIDDEN","ZTRASHEDSTATE","ZVISIBILITYSTATE"].iter().all(|c|integer(&ac,c))||!["ZREJECTED","ZCLOUDDELETESTATE","Z_ENT"].iter().all(|c|integer(&mc,c)){return None}
    let (entity_ids,memory_id)=entities(db,deadline)?;
    let mut all_assets=BTreeSet::new();let mut visible=BTreeSet::new();
    let sql=format!("SELECT Z_PK,CASE WHEN typeof(ZHIDDEN)='integer' AND ZHIDDEN=0 AND typeof(ZTRASHEDSTATE)='integer' AND ZTRASHEDSTATE=0 AND typeof(ZVISIBILITYSTATE)='integer' AND ZVISIBILITYSTATE=0 THEN 1 ELSE 0 END FROM {table} LIMIT {}",MAX_ROWS+1);
    let mut stmt=db.prepare(&sql).ok()?;let mut rows=stmt.query([]).ok()?;
    while let Some(r)=rows.next().ok()?{if all_assets.len()>=MAX_ROWS||Instant::now()>=deadline{return None}let id:i64=r.get(0).ok()?;if id<=0||!all_assets.insert(id){return None}if r.get::<_,i64>(1).ok()?==1{visible.insert(id);}}
    drop(rows);drop(stmt);
    let key_column=if integer(&mc,"ZKEYASSET"){"CASE WHEN typeof(ZKEYASSET)='integer' AND ZKEYASSET>0 THEN ZKEYASSET ELSE NULL END"}else{"NULL"};
    let sql=format!("SELECT Z_PK,Z_ENT,CASE WHEN typeof(ZREJECTED)='integer' AND ZREJECTED=0 THEN 1 ELSE 0 END,CASE WHEN typeof(ZCLOUDDELETESTATE)='integer' AND ZCLOUDDELETESTATE=0 THEN 1 ELSE 0 END,{key_column} FROM ZMEMORY LIMIT {}",MAX_MEMORIES+1);
    let mut stmt=db.prepare(&sql).ok()?;let mut rows=stmt.query([]).ok()?;let mut memories=BTreeMap::new();let mut nonrejected=0u64;let mut active=0u64;let mut active_visible_key=0u64;let mut active_candidate_key=0u64;
    while let Some(r)=rows.next().ok()?{
        if memories.len()>=MAX_MEMORIES||Instant::now()>=deadline{return None}let id:i64=r.get(0).ok()?;if id<=0||r.get::<_,i64>(1).ok()?!=memory_id{return None}
        let nr=r.get::<_,i64>(2).ok()?==1;let is_active=nr&&r.get::<_,i64>(3).ok()?==1;let key:Option<i64>=r.get(4).ok()?;
        if nr{nonrejected+=1}if is_active{active+=1;if let Some(k)=key{if visible.contains(&k){active_visible_key+=1;if candidate.contains(&k){active_candidate_key+=1}}}}
        if memories.insert(id,MemberState{key,active:is_active}).is_some(){return None}
    }
    let mut report=BTreeMap::from([("memory.source_rows".into(),memories.len() as u64),("memory.nonrejected_rows".into(),nonrejected),("memory.active_nonrejected_rows".into(),active),("memory.active_visible_source_keys".into(),active_visible_key),("memory.active_candidate_keys".into(),active_candidate_key),("memory.key_column_available".into(),u64::from(integer(&mc,"ZKEYASSET")))]);
    let mut successful=0;
    for (label,tail,asset_tail) in [("curated","MEMORIESBEINGCURATEDASSETS","CURATEDASSETS"),("extended","MEMORIESBEINGEXTENDEDCURATEDASSETS","EXTENDEDCURATEDASSETS")]{
        if let Some(r)=role(db,&entity_ids,memory_id,tail,asset_tail,&visible,&all_assets,candidate,&memories,deadline){successful+=1;for (key,value) in r{report.insert(format!("memory.{label}.{key}"),value);}}
        else{report.insert(format!("memory.{label}.unavailable"),1);}
    }
    if successful==0{report.insert("memory.unavailable".into(),1);}
    Some(report)
}

/// Separate bounded raw-state observations, not a native featured/feed filter.
pub(super) fn memory_presentation_diagnostic(db:&Connection)->Option<BTreeMap<String,u64>>{
    let deadline=Instant::now()+Duration::from_secs(2);
    let mc=ordinary_columns(db,"ZMEMORY")?;
    if !exact_pk(&mc)||!["ZREJECTED","ZCLOUDDELETESTATE","Z_ENT"].iter().all(|c|integer(&mc,c)){return None}
    let (_,memory_id)=entities(db,deadline)?;
    let fields=[("pending","ZPENDINGSTATE"),("featured","ZFEATUREDSTATE"),("favorite","ZFAVORITE")];
    let mut report=BTreeMap::new();let mut projections=Vec::new();
    for (key,column) in fields {
        let present=integer(&mc,column);
        report.insert(format!("memory.presentation.{key}.available"),u64::from(present));
        projections.push(if present{format!("CASE WHEN {column} IS NULL THEN 4 WHEN typeof({column})!='integer' THEN 5 WHEN {column} BETWEEN 0 AND 2 THEN {column} ELSE 3 END")}else{"NULL".into()});
        if present{for bucket in ["zero","one","two","other_integer","null","malformed"]{report.insert(format!("memory.presentation.{key}.{bucket}"),0);}}
    }
    let has_blacklist=mc.contains_key("ZBLACKLISTEDFEATURE");
    let has_uuid=mc.contains_key("ZUUID");
    let has_title=mc.contains_key("ZTITLE");
    for (key,present,expr) in [("blacklist_present",has_blacklist,"CASE WHEN ZBLACKLISTEDFEATURE IS NOT NULL THEN 1 ELSE 0 END"),("uuid_present",has_uuid,"CASE WHEN typeof(ZUUID)='text' AND ZUUID!='' THEN 1 ELSE 0 END"),("title_present",has_title,"CASE WHEN typeof(ZTITLE)='text' AND ZTITLE!='' THEN 1 ELSE 0 END")]{
        report.insert(format!("memory.presentation.{key}.available"),u64::from(present));projections.push(if present{expr.into()}else{"NULL".into()});if present{report.insert(format!("memory.presentation.{key}.count"),0);}
    }
    let paired=integer(&mc,"ZPENDINGSTATE")&&integer(&mc,"ZFEATUREDSTATE");
    if paired{for p in ["zero","one","two","other_integer","null","malformed"]{for f in ["zero","one","two","other_integer","null","malformed"]{report.insert(format!("memory.presentation.pending_{p}.featured_{f}"),0);}}}
    let sql=format!("SELECT Z_ENT,CASE WHEN typeof(ZREJECTED)='integer' AND ZREJECTED=0 AND typeof(ZCLOUDDELETESTATE)='integer' AND ZCLOUDDELETESTATE=0 THEN 1 ELSE 0 END,{} FROM ZMEMORY LIMIT {}",projections.join(","),MAX_MEMORIES+1);
    let mut stmt=db.prepare(&sql).ok()?;let mut rows=stmt.query([]).ok()?;let mut n=0;let mut active=0;
    let buckets=["zero","one","two","other_integer","null","malformed"];
    while let Some(r)=rows.next().ok()?{
        n+=1;if n>MAX_MEMORIES||Instant::now()>=deadline||r.get::<_,i64>(0).ok()?!=memory_id{return None}
        if r.get::<_,i64>(1).ok()?!=1{continue}active+=1;
        let mut pairs=[None;2];
        for (i,(key,_)) in fields.iter().enumerate(){
            if let Some(v)=r.get::<_,Option<i64>>(i+2).ok()?{let bucket=*buckets.get(usize::try_from(v).ok()?)?;*report.get_mut(&format!("memory.presentation.{key}.{bucket}"))?+=1;if i<2{pairs[i]=Some(bucket)}}
        }
        if let [Some(p),Some(f)]=pairs{*report.get_mut(&format!("memory.presentation.pending_{p}.featured_{f}"))?+=1;}
        for (i,key) in ["blacklist_present","uuid_present","title_present"].iter().enumerate(){if r.get::<_,Option<i64>>(i+5).ok()?==Some(1){*report.get_mut(&format!("memory.presentation.{key}.count"))?+=1}}
    }
    report.insert("memory.presentation.active_rows".into(),active);
    Some(report)
}

#[cfg(test)]
mod tests{
    use super::*;
    fn fixture(asset_ent:i64,mem_ent:i64)->Connection{
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch(&format!("CREATE TABLE Z_PRIMARYKEY(Z_ENT INTEGER PRIMARY KEY,Z_NAME TEXT); INSERT INTO Z_PRIMARYKEY VALUES({asset_ent},'Asset'),({mem_ent},'Memory');
            CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER); INSERT INTO ZASSET VALUES(1,0,0,0),(2,0,0,0),(3,1,0,0),(4,0,1,0),(5,0,0,2);
            CREATE TABLE ZMEMORY(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZREJECTED INTEGER,ZCLOUDDELETESTATE INTEGER,ZKEYASSET INTEGER,ZTITLE TEXT,ZASSETLISTPREDICATE BLOB); INSERT INTO ZMEMORY VALUES(77,{mem_ent},0,0,1,'PRIVATE TITLE',X'123456'),(78,{mem_ent},0,0,2,NULL,NULL),(79,{mem_ent},1,0,1,NULL,NULL),(80,{mem_ent},0,1,1,NULL,NULL),(81,{mem_ent},0,0,NULL,NULL,NULL);
            CREATE TABLE Z_{asset_ent}MEMORIESBEINGCURATEDASSETS(Z_{asset_ent}CURATEDASSETS INTEGER,Z_{mem_ent}MEMORIESBEINGCURATEDASSETS INTEGER);
            INSERT INTO Z_{asset_ent}MEMORIESBEINGCURATEDASSETS VALUES(1,77),(1,77),(2,77),(3,77),(4,77),(5,77),(1,79),(1,80),(1,999),(999,77),(1,78);
            CREATE TABLE Z_{asset_ent}MEMORIESBEINGEXTENDEDCURATEDASSETS(Z_{asset_ent}EXTENDEDCURATEDASSETS INTEGER,Z_{mem_ent}MEMORIESBEINGEXTENDEDCURATEDASSETS INTEGER);
            INSERT INTO Z_{asset_ent}MEMORIESBEINGEXTENDEDCURATEDASSETS VALUES(2,78),(2,78),(1,81);")).unwrap();db
    }
    #[test]
    fn exact_roles_remain_separate_and_dynamic_entity_numbers_are_checked(){
        for (a,m) in [(3,42),(7,59)]{
            let db=fixture(a,m);let r=memory_diagnostic(&db,"ZASSET",&BTreeSet::from([1])).unwrap();
            assert_eq!(r["memory.source_rows"],5);assert_eq!(r["memory.nonrejected_rows"],4);assert_eq!(r["memory.active_nonrejected_rows"],3);
            assert_eq!(r["memory.active_visible_source_keys"],2);assert_eq!(r["memory.active_candidate_keys"],1);
            assert_eq!(r["memory.curated.unique_visible_source_links"],3);assert_eq!(r["memory.curated.unique_candidate_links"],2);assert_eq!(r["memory.curated.key_in_visible_source_members"],1);assert_eq!(r["memory.curated.key_in_candidate_members"],1);assert_eq!(r["memory.curated.duplicate_visible_link_rows"],1);assert_eq!(r["memory.curated.not_visible_source_links"],3);assert_eq!(r["memory.curated.inactive_memory_links"],2);assert_eq!(r["memory.curated.missing_relationship_endpoints"],2);
            assert_eq!(r["memory.extended.unique_visible_source_links"],2);assert_eq!(r["memory.extended.unique_candidate_links"],1);assert_eq!(r["memory.extended.key_in_visible_source_members"],1);assert_eq!(r["memory.extended.key_in_candidate_members"],0);
            let output=format!("{r:?}");assert!(!output.contains("PRIVATE TITLE"));assert!(!output.contains("123456"));
        }
    }
    #[test]
    fn raw_memory_state_buckets_not_visibility_and_no_strings(){
        let db=fixture(3,42);
        db.execute_batch("ALTER TABLE ZMEMORY ADD ZPENDINGSTATE INTEGER; ALTER TABLE ZMEMORY ADD ZFEATUREDSTATE INTEGER; ALTER TABLE ZMEMORY ADD ZFAVORITE INTEGER; ALTER TABLE ZMEMORY ADD ZBLACKLISTEDFEATURE BLOB; ALTER TABLE ZMEMORY ADD ZUUID TEXT; UPDATE ZMEMORY SET ZPENDINGSTATE=1,ZFEATUREDSTATE=1,ZFAVORITE=1,ZUUID='PRIVATE UUID' WHERE Z_PK=77; UPDATE ZMEMORY SET ZPENDINGSTATE=2,ZFEATUREDSTATE='malformed',ZBLACKLISTEDFEATURE=X'ABCD' WHERE Z_PK=78; UPDATE ZMEMORY SET ZPENDINGSTATE=1,ZFEATUREDSTATE=1 WHERE Z_PK=79;").unwrap();
        let r=memory_presentation_diagnostic(&db).unwrap();
        assert_eq!(r["memory.presentation.active_rows"],3);
        assert_eq!(r["memory.presentation.pending_one.featured_one"],1);
        assert_eq!(r["memory.presentation.pending_two.featured_malformed"],1);
        assert_eq!(r["memory.presentation.pending_null.featured_null"],1);
        assert_eq!(r["memory.presentation.blacklist_present.count"],1);
        assert_eq!(r["memory.presentation.uuid_present.count"],1);
        assert_eq!(r["memory.presentation.title_present.count"],1);
        assert!(!format!("{r:?}").contains("PRIVATE"));assert!(!format!("{r:?}").contains("ABCD"));
    }
    #[test]
    fn wrong_entity_or_nonordinary_relation_fails_closed_independently(){
        let db=fixture(3,42);db.execute_batch("ALTER TABLE Z_3MEMORIESBEINGCURATEDASSETS RENAME TO OLD; CREATE VIEW Z_3MEMORIESBEINGCURATEDASSETS AS SELECT * FROM OLD;").unwrap();
        let r=memory_diagnostic(&db,"ZASSET",&BTreeSet::from([1])).unwrap();assert_eq!(r["memory.curated.unavailable"],1);assert_eq!(r["memory.extended.unique_visible_source_links"],2);assert!(!r.contains_key("memory.curated.unique_visible_source_links"));
        db.execute_batch("UPDATE Z_PRIMARYKEY SET Z_NAME='Album' WHERE Z_ENT=42").unwrap();assert!(memory_diagnostic(&db,"ZASSET",&BTreeSet::from([1])).is_none());
    }
}
