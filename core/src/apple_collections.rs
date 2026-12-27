//! Narrow read-only adapter for existing iPhone collection metadata only.
//! Sources: iLEAPP photosMetadata.py blob 60e87038fd715d95e9efe2c900fc1a180be97d6c
//! and Ph016AssetPeopleandDetFaces.py blob 2b191530d4ef936b51e7f14e03e04f7ee98e4fb6.
//! No vision, geocoding, contact blobs, memory predicates or photo-library writes.
use crate::catalog::{AppleCollectionKind,AppleCollectionTag,ApplePersonKeyPhoto};
use rusqlite::{Connection,OptionalExtension};
use crate::apple_face_crop::{AppleFaceCrop,MAX_FACE_CROP};
use std::collections::{BTreeMap,BTreeSet};

#[path="apple_face_geometry_probe.rs"] mod apple_face_geometry_probe;
const MAX_ROWS:usize=500_000;
const MAX_PER_ASSET:usize=1000;
#[derive(Clone,Copy,PartialEq)]
pub struct AppleLocation{pub latitude:f64,pub longitude:f64}
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct AppleCollectionCapabilities{pub persons:bool,pub coordinates:bool,pub memories:bool}
#[derive(Default)]
pub(super) struct ExistingCollections{
    persons:Option<BTreeMap<i64,Vec<AppleCollectionTag>>>,
    person_keys:Option<BTreeMap<String,Option<String>>>,
    locations:Option<BTreeMap<i64,AppleLocation>>,
}
impl std::fmt::Debug for AppleLocation {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str("AppleLocation(<local coordinates>)")}}
impl std::fmt::Debug for ExistingCollections {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.debug_struct("ExistingCollections").field("person_rows",&self.persons.as_ref().map(|m|m.len())).field("location_rows",&self.locations.as_ref().map(|m|m.len())).finish()}}
impl ExistingCollections{
    pub(super) fn capabilities(&self)->AppleCollectionCapabilities{AppleCollectionCapabilities{persons:self.persons.is_some(),coordinates:self.locations.is_some(),memories:false}}
    pub(super) fn memberships(&self,id:i64)->Option<&[AppleCollectionTag]>{self.persons.as_ref()?.get(&id).map(Vec::as_slice)}
    // A missing map entry is unknown, never source-confirmed absence.
    // Explicit None is accepted only from a supported exact key schema.
    pub(super) fn person_keys(&self)->Option<Vec<(String,Option<String>)>>{
        Some(self.person_keys.as_ref()?.iter().map(|(p,k)|(p.clone(),k.clone())).collect())
    }
    pub(super) fn face_crops(&self)->Option<Vec<(String,String,AppleFaceCrop)>>{
        let rows=self.persons.as_ref()?;
        let mut unique=BTreeMap::new();
        for tag in rows.values().flatten(){
            if let Some(k)=&tag.key_photo{if let Some(c)=&k.apple_crop{
                unique.entry(tag.uuid.clone()).or_insert_with(||(k.source_asset_uuid.clone(),c.clone()));
            }}
        }
        Some(unique.into_iter().map(|(person,(key,crop))|(person,key,crop)).collect())
    }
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
/// Local-only, versioned graph verification experiment. The historical iOS
/// 18.2 and 26.1 People Home query requires verified type 1 or 2, nonhidden
/// person type and at least one face. Narrow this addition to exact integer
/// graph value 2 and known normal/favorite type 0/1; never interpret unknowns.
fn graph_people_gate(db:&Connection)->rusqlite::Result<&'static str>{
    if !cfg!(feature="experimental-apple-graph-verified-people"){return Ok("0")}
    let ordinary:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND name='ZPERSON' AND type='table')",[],|r|r.get(0))?;
    if !ordinary{return Ok("0")}
    let mut q=db.prepare("PRAGMA table_info(ZPERSON)")?;let mut rows=q.query([])?;let mut exact=BTreeSet::new();
    while let Some(r)=rows.next()?{let name:String=r.get(1)?;let ty:String=r.get(2)?;if ty.eq_ignore_ascii_case("INTEGER"){exact.insert(name);}}
    if !includes(&exact,&["ZVERIFIEDTYPE","ZTYPE","ZFACECOUNT"]){return Ok("0")}
    Ok("(typeof(p.ZVERIFIEDTYPE)='integer' AND p.ZVERIFIEDTYPE=2 AND typeof(p.ZTYPE)='integer' AND p.ZTYPE IN (0,1) AND typeof(p.ZFACECOUNT)='integer' AND p.ZFACECOUNT>=1)")
}
// Source-authored JPEG, not coordinates inferred from another Photos version.
// iLEAPP Ph016: key face -> ZFACECROP, with exact reciprocal face/person/asset.
// Validated (state 5), active (type 1), not cloud-deleted. No faceprint access.
fn exact_key_crop(db:&Connection,asset_fk:&str,person_fk:&str,person:i64)->Option<AppleFaceCrop>{
    // FK names are chosen only from the already checked legacy/modern pairs.
    let sql=format!("SELECT c.ZRESOURCEDATA FROM ZPERSON p JOIN ZDETECTEDFACE k ON k.Z_PK=p.ZKEYFACE AND k.{person_fk}=p.Z_PK
        JOIN ZASSET a ON a.Z_PK=k.{asset_fk} JOIN ZFACECROP c ON c.Z_PK=k.ZFACECROP AND c.ZFACE=k.Z_PK AND c.ZPERSON=p.Z_PK AND c.ZASSET=a.Z_PK
        WHERE p.Z_PK=?1 AND p.ZCLOUDDELETESTATE=0 AND (p.ZMERGETARGETPERSON IS NULL OR p.ZMERGETARGETPERSON=0)
          AND k.ZHIDDEN=0 AND k.ZISINTRASH=0 AND k.ZASSETVISIBLE=1 AND a.ZHIDDEN=0 AND a.ZTRASHEDSTATE=0 AND a.ZVISIBILITYSTATE=0
          AND a.ZKIND=0 AND c.ZSTATE=5 AND c.ZTYPE=1 AND c.ZCLOUDDELETESTATE=0
          AND typeof(c.ZRESOURCEDATA)='blob' AND length(c.ZRESOURCEDATA) BETWEEN 32 AND ?2");
    let jpeg:Option<Vec<u8>>=db.query_row(&sql,rusqlite::params![person,MAX_FACE_CROP as i64],|r|r.get(0)).optional().ok()?;
    AppleFaceCrop::new(jpeg?)
}
type PeopleRead=(BTreeMap<i64,Vec<AppleCollectionTag>>,BTreeMap<String,Option<String>>);
fn people(db:&Connection,table:&str,visible:&BTreeSet<i64>)->rusqlite::Result<Option<PeopleRead>>{
    // Only modern ZASSET schemas with the exact tested relation pair; never mix
    // columns across schema versions or use torso/temporal observations.
    if table!="ZASSET"{return Ok(None)}
    let Some(visible)=visible_ids(db,table,visible)?else{return Ok(None)};
    let Some(face)=columns(db,"ZDETECTEDFACE")?else{return Ok(None)};
    let Some(person)=columns(db,"ZPERSON")?else{return Ok(None)};
    if !includes(&face,&["ZHIDDEN","ZISINTRASH","ZASSETVISIBLE"])||!includes(&person,&["ZPERSONUUID","ZDISPLAYNAME","ZFULLNAME","ZVERIFIEDTYPE","ZCLOUDDELETESTATE","ZMERGETARGETPERSON"]){return Ok(None)}
    let old=includes(&face,&["ZASSET","ZPERSON"]);let new=includes(&face,&["ZASSETFORFACE","ZPERSONFORFACE"]);
    let (asset_fk,person_fk)=match(old,new){(true,false) if !face.contains("ZASSETFORFACE")&&!face.contains("ZPERSONFORFACE")=>("ZASSET","ZPERSON"),(false,true) if !face.contains("ZASSET")&&!face.contains("ZPERSON")=>("ZASSETFORFACE","ZPERSONFORFACE"),_=>return Ok(None)};
    // Ph016: type 1 means a contact matching dictionary, type 0 means not
    // contact-verified; neither value alone proves a name. Keep an existing
    // valid display/full name and exact UUID/face membership for both known
    // states. Unknown/null states, hidden/trashed assets, merged and deleted
    // people remain excluded. A blank name is eligible only with an exact
    // visible key-face relationship, not an arbitrary unassigned face cluster.
    // Never read contact blobs, face crops/prints, or infer identity from pixels.
    // Ph016 labels ZPERSON.ZKEYFACE as the ZDETECTEDFACE.Z_PK relationship
    // in both iOS FK generations. A key face must belong to the same person,
    // map to a currently visible asset and satisfy every existing face guard.
    // These are stored unnamed groups, not proof of Apple's UI visibility.
    // Missing key-face schema affects only unnamed groups; named paths work.
    let key_asset=if person.contains("ZKEYFACE"){
        format!("(SELECT ka.Z_PK FROM ZDETECTEDFACE k JOIN ZASSET ka ON ka.Z_PK=k.{asset_fk} WHERE typeof(p.ZKEYFACE)='integer' AND p.ZKEYFACE>0 AND k.Z_PK=p.ZKEYFACE AND k.{person_fk}=p.Z_PK AND k.ZHIDDEN=0 AND k.ZISINTRASH=0 AND k.ZASSETVISIBLE=1 AND ka.ZHIDDEN=0 AND ka.ZTRASHEDSTATE=0 AND ka.ZVISIBILITYSTATE=0)")
    }else{"NULL".to_owned()};
    let key_schema=person.contains("ZKEYFACE")&&columns(db,"ZASSET")?.is_some_and(|c|includes(&c,&["ZUUID","ZKIND"]));
    let typed_key:bool=if key_schema{db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('ZPERSON') WHERE name='ZKEYFACE' AND upper(type)='INTEGER')",[],|r|r.get(0))?}else{false};
    let absent_key=if typed_key{"CASE WHEN p.ZKEYFACE IS NULL OR (typeof(p.ZKEYFACE)='integer' AND p.ZKEYFACE=0) THEN 1 ELSE 0 END"}else{"0"};
    let cover=if key_schema{
        format!("(SELECT ka.ZUUID FROM ZDETECTEDFACE k JOIN ZASSET ka ON ka.Z_PK=k.{asset_fk} WHERE typeof(p.ZKEYFACE)='integer' AND p.ZKEYFACE>0 AND k.Z_PK=p.ZKEYFACE AND k.{person_fk}=p.Z_PK AND k.ZHIDDEN=0 AND k.ZISINTRASH=0 AND k.ZASSETVISIBLE=1 AND ka.ZHIDDEN=0 AND ka.ZTRASHEDSTATE=0 AND ka.ZVISIBILITYSTATE=0 AND typeof(ka.ZUUID)='text')")
    }else{"NULL".to_owned()};
    let kind=if columns(db,"ZASSET")?.is_some_and(|c|c.contains("ZKIND")){"a.ZKIND"}else{"NULL"};
    let graph_gate=graph_people_gate(db)?;
    let crop_schema=face.contains("ZFACECROP")&&columns(db,"ZFACECROP").ok().flatten().is_some_and(|c|includes(&c,&["ZFACE","ZPERSON","ZASSET","ZSTATE","ZTYPE","ZCLOUDDELETESTATE","ZRESOURCEDATA"]));
    let mut crops:BTreeMap<i64,Option<AppleFaceCrop>>=BTreeMap::new();
    let sql=format!("SELECT f.{asset_fk},p.Z_PK,p.ZPERSONUUID,p.ZDISPLAYNAME,p.ZFULLNAME,{key_asset},{cover},{kind},CASE WHEN {graph_gate} THEN 1 ELSE 0 END,{absent_key} FROM ZDETECTEDFACE f JOIN ZPERSON p ON p.Z_PK=f.{person_fk} JOIN ZASSET a ON a.Z_PK=f.{asset_fk} WHERE a.ZHIDDEN=0 AND a.ZTRASHEDSTATE=0 AND a.ZVISIBILITYSTATE=0 AND f.ZHIDDEN=0 AND f.ZISINTRASH=0 AND f.ZASSETVISIBLE=1 AND (p.ZVERIFIEDTYPE IN (0,1) OR {graph_gate}) AND p.ZCLOUDDELETESTATE=0 AND (p.ZMERGETARGETPERSON IS NULL OR p.ZMERGETARGETPERSON=0) LIMIT {}",MAX_ROWS+1);
    let mut stmt=db.prepare(&sql)?;let mut rows=stmt.query([])?;let mut count=0;
    let mut result:BTreeMap<_,Vec<AppleCollectionTag>>=visible.iter().map(|id|(*id,Vec::new())).collect();let mut uuid_owner=BTreeMap::<String,i64>::new();let mut dedup=BTreeSet::new();let mut keys=BTreeMap::new();
    while let Some(row)=rows.next()?{count+=1;if count>MAX_ROWS{return Ok(None)}let asset:i64=row.get(0)?;if !visible.contains(&asset){continue}let person:i64=row.get(1)?;if person<=0{continue}
        let Some(uuid)=row.get::<_,Option<String>>(2)?.filter(|u|valid_uuid(u)).map(|u|u.to_ascii_lowercase())else{continue};
        if uuid_owner.insert(uuid.clone(),person).is_some_and(|prior|prior!=person){return Ok(None)}
        let display:Option<String>=row.get(3)?;let full:Option<String>=row.get(4)?;
        let title=if let Some(title)=display.as_ref().filter(|s|valid_title(s)).or_else(||full.as_ref().filter(|s|valid_title(s))){
            title.clone()
        }else{
            // A malformed nonempty name must not be reinterpreted as unnamed.
            if !display.as_deref().is_none_or(|s|s.trim().is_empty())||!full.as_deref().is_none_or(|s|s.trim().is_empty()){continue}
            if row.get::<_,i64>(8)?==1{
                // A source graph-promoted card does not require a key face.
                // Membership is still an exact same-person visible face/asset link.
                crate::catalog::GRAPH_VERIFIED_UNNAMED_LABEL.to_owned()
            }else{
            let Some(id)=row.get::<_,Option<i64>>(5)?else{continue};
            // The SQL subquery already proves the exact same-person key face
            // belongs to a visible, non-hidden, non-trashed Apple asset. That
            // representative need not be an accessible DCIM original: iCloud
            // optimization can leave the key photo outside our transfer set.
            // Never add the key asset itself unless it is in `visible`.
            if id<=0{continue}
            "Группа без имени".to_owned()
            }
        };
        if !dedup.insert((asset,uuid.clone())){continue}
        let list=result.get_mut(&asset).expect("known visible ID");if list.len()>=MAX_PER_ASSET{return Ok(None)}
        let key_id=row.get::<_,Option<i64>>(5)?;
        let key_photo=row.get::<_,Option<String>>(6)?.filter(|u|valid_uuid(u)).map(|source_asset_uuid|{
            // One shared bounded derivative per observed person, at most 128
            // across this snapshot; membership clones share the immutable Arc.
            let apple_crop=if crop_schema&&(crops.len()<128||crops.contains_key(&person)){
                crops.entry(person).or_insert_with(||exact_key_crop(db,asset_fk,person_fk,person)).clone()
            }else{None};
            ApplePersonKeyPhoto{source_asset_uuid:source_asset_uuid.to_ascii_lowercase(),is_this_photo:key_id==Some(asset)&&row.get::<_,Option<i64>>(7).ok().flatten()==Some(0),apple_crop}
        });
        // Explicit no-key is distinct from an unsupported field, a malformed
        // key, a hidden/dangling relation, or no candidate member. Those remain
        // unknown and must not erase a prior verified local representative.
        let observed=if let Some(k)=&key_photo{Some(Some(k.source_asset_uuid.clone()))}else if row.get::<_,i64>(9)?==1{Some(None)}else{None};
        if let Some(key)=observed{
            if let Some(prior)=keys.get(&uuid){if prior!=&key{return Ok(None)}}else{keys.insert(uuid.clone(),key);}
        }
        list.push(AppleCollectionTag{kind:AppleCollectionKind::Person,uuid,title,key_photo});
    }
    Ok(Some((result,keys)))
}
/// A *diagnostic only* of the previously excluded raw verified-type 2 cohort.
/// Exact visible source face joins are the same as ordinary People, except for
/// the raw person type. Distinguish source links from DCIM-indexed originals.
/// No promotion and no identities in output. Unknown fields remain unknown.
fn type2_diagnostic(db:&Connection, person:&BTreeSet<String>, candidates:&BTreeMap<i64,Vec<AppleCollectionTag>>,deadline:std::time::Instant)->Option<BTreeMap<String,u64>>{
    let face=columns(db,"ZDETECTEDFACE").ok()??;
    if !includes(&face,&["ZHIDDEN","ZISINTRASH","ZASSETVISIBLE"])||!includes(person,&["ZKEYFACE"]){return None}
    let old=includes(&face,&["ZASSET","ZPERSON"]);let new=includes(&face,&["ZASSETFORFACE","ZPERSONFORFACE"]);
    let (afk,pfk)=match(old,new){(true,false) if !face.contains("ZASSETFORFACE")&&!face.contains("ZPERSONFORFACE")=>("ZASSET","ZPERSON"),(false,true) if !face.contains("ZASSET")&&!face.contains("ZPERSON")=>("ZASSETFORFACE","ZPERSONFORFACE"),_=>return None};
    let (_,assets)=asset_table("ZASSET",db).ok()??;
    if !includes(&assets,&["ZHIDDEN","ZTRASHEDSTATE","ZVISIBILITYSTATE"]){return None}
    let bucket=|f:&str|if !person.contains(f){"'absent'".to_owned()}else{format!("CASE WHEN {f} IS NULL THEN 'null' WHEN typeof({f})!='integer' THEN 'non_integer' WHEN {f}=0 THEN '0' WHEN {f}=1 THEN '1' WHEN {f}=2 THEN '2' WHEN {f}=3 THEN '3' WHEN {f}<0 THEN 'negative' ELSE '4_or_more' END")};
    let fields=["ZTYPE","ZSUGGESTEDFORCLIENTTYPE","ZMANUALORDER","ZCLOUDVERIFIEDTYPE","ZFACECOUNT","ZKEYFACEPICKSOURCE"];
    let pred="typeof(ZVERIFIEDTYPE)='integer' AND ZVERIFIEDTYPE=2 AND ZCLOUDDELETESTATE=0 AND (ZMERGETARGETPERSON IS NULL OR ZMERGETARGETPERSON=0)";
    struct MemberProbe{buckets:Vec<String>,key:Option<i64>,source:BTreeSet<i64>,dcim:BTreeSet<i64>,key_source:bool,key_dcim:bool}
    let sql=format!("SELECT Z_PK,CASE WHEN typeof(ZKEYFACE)='integer' AND ZKEYFACE>0 THEN ZKEYFACE ELSE NULL END,{} FROM ZPERSON WHERE {pred} LIMIT {}",fields.iter().map(|f|bucket(f)).collect::<Vec<_>>().join(","),MAX_ROWS+1);
    let mut stmt=db.prepare(&sql).ok()?;let mut rows=stmt.query([]).ok()?;let mut members=BTreeMap::<i64,MemberProbe>::new();
    while let Some(r)=rows.next().ok()?{
        if members.len()>=MAX_ROWS||std::time::Instant::now()>=deadline{return None}
        let id:i64=r.get(0).ok()?;if id<=0{return None}
        let key=r.get(1).ok()?;
        let buckets=(0..fields.len()).map(|i|r.get::<_,String>(i+2)).collect::<rusqlite::Result<Vec<_>>>().ok()?;
        members.insert(id,MemberProbe{buckets,key,source:BTreeSet::new(),dcim:BTreeSet::new(),key_source:false,key_dcim:false});
    }
    drop(rows);drop(stmt);
    // No face geometry, faceprint, name, or contact data is selected. The PKs
    // live only in this short-lived local set to deduplicate exact source links.
    let sql=format!("SELECT f.Z_PK,f.{afk},f.{pfk} FROM ZDETECTEDFACE f JOIN ZPERSON p ON p.Z_PK=f.{pfk} JOIN ZASSET a ON a.Z_PK=f.{afk} WHERE p.ZVERIFIEDTYPE=2 AND typeof(p.ZVERIFIEDTYPE)='integer' AND p.ZCLOUDDELETESTATE=0 AND (p.ZMERGETARGETPERSON IS NULL OR p.ZMERGETARGETPERSON=0) AND f.ZHIDDEN=0 AND f.ZISINTRASH=0 AND f.ZASSETVISIBLE=1 AND a.ZHIDDEN=0 AND a.ZTRASHEDSTATE=0 AND a.ZVISIBILITYSTATE=0 LIMIT {}",MAX_ROWS+1);
    let mut stmt=db.prepare(&sql).ok()?;let mut rows=stmt.query([]).ok()?;let mut n=0usize;
    while let Some(r)=rows.next().ok()?{
        n+=1;if n>MAX_ROWS||std::time::Instant::now()>=deadline{return None}
        let face:i64=r.get(0).ok()?;let asset:i64=r.get(1).ok()?;let person_id:i64=r.get(2).ok()?;
        let m=members.get_mut(&person_id)?;m.source.insert(asset);let dcim=candidates.contains_key(&asset);if dcim{m.dcim.insert(asset);}
        if m.key==Some(face){m.key_source=true;m.key_dcim|=dcim;}
    }
    let bucket_count=|n:usize|match n{0=>"none",1=>"one",2..=3=>"two_or_three",_=>"four_or_more"};
    let mut out=BTreeMap::from([("type2.source_rows".to_owned(),members.len() as u64)]);
    for m in members.into_values(){
        if std::time::Instant::now()>=deadline{return None}
        let source=bucket_count(m.source.len());let dcim=bucket_count(m.dcim.len());
        let key=if m.key.is_none(){"missing_or_invalid"}else if m.key_dcim{"visible_dcim"}else if m.key_source{"visible_source_only"}else{"not_same_person_visible"};
        *out.entry(format!("type2.links.source_{source}.dcim_{dcim}.key_{key}")).or_default()+=1;
        let mut combined=String::from("type2.cohort");for (field,value) in fields.iter().zip(m.buckets){combined.push_str(&format!(".{field}_{value}"));}
        combined.push_str(&format!(".source_{source}.dcim_{dcim}.key_{key}"));
        *out.entry(combined).or_default()+=1;
    }
    Some(out)
}

/// Opt-in aggregate of source rows and the *existing* importer's candidate groups.
/// It does not determine Apple's UI visibility, or retain/emit source identifiers.
/// Fixed buckets only; no face pixels, contacts or raw names are selected.
pub(super) fn people_diagnostic(db:&Connection, existing:&ExistingCollections)->Option<BTreeMap<String,u64>>{
    use std::time::{Duration,Instant};
    let deadline=Instant::now()+Duration::from_secs(2);
    let cols=columns(db,"ZPERSON").ok()??;
    if !includes(&cols,&["ZPERSONUUID","ZDISPLAYNAME","ZFULLNAME","ZVERIFIEDTYPE","ZCLOUDDELETESTATE","ZMERGETARGETPERSON"]){return None}
    let candidates=existing.persons.as_ref()?;
    let mut group_counts=BTreeMap::<&str,u64>::new();
    for tags in candidates.values(){for tag in tags{*group_counts.entry(&tag.uuid).or_default()+=1;}if Instant::now()>=deadline{return None}}
    let fields=["ZTYPE","ZMANUALORDER","ZSUGGESTEDFORCLIENTTYPE","ZINPERSONNAMINGMODEL","ZKEYFACEPICKSOURCE","ZFACECOUNT","ZVERIFIEDTYPE","ZCLOUDVERIFIEDTYPE","ZDETECTIONTYPE"];
    let bucket=|f:&str|{
        if !cols.contains(f){return "'absent'".to_owned()}
        format!("CASE WHEN {f} IS NULL THEN 'null' WHEN typeof({f})!='integer' THEN 'non_integer' WHEN {f}=0 THEN '0' WHEN {f}=1 THEN '1' WHEN {f}=2 THEN '2' WHEN {f}=3 THEN '3' WHEN {f}<0 THEN 'negative' ELSE '4_or_more' END")
    };
    let name_state="CASE WHEN (typeof(ZDISPLAYNAME)='text' AND length(trim(ZDISPLAYNAME))>0) OR (typeof(ZFULLNAME)='text' AND length(trim(ZFULLNAME))>0) THEN 'text_present' WHEN (ZDISPLAYNAME IS NULL OR (typeof(ZDISPLAYNAME)='text' AND length(trim(ZDISPLAYNAME))=0)) AND (ZFULLNAME IS NULL OR (typeof(ZFULLNAME)='text' AND length(trim(ZFULLNAME))=0)) THEN 'blank' ELSE 'other' END";
    let gate="CASE WHEN ZCLOUDDELETESTATE=0 AND (ZMERGETARGETPERSON IS NULL OR ZMERGETARGETPERSON=0) AND ZVERIFIEDTYPE IN (0,1) THEN 'eligible' WHEN ZCLOUDDELETESTATE IS NULL OR ZCLOUDDELETESTATE!=0 THEN 'cloud_state' WHEN ZMERGETARGETPERSON IS NOT NULL AND ZMERGETARGETPERSON!=0 THEN 'merge_target' ELSE 'verified_type' END";
    let sql=format!("SELECT CASE WHEN typeof(ZPERSONUUID)='text' AND length(ZPERSONUUID)=36 THEN ZPERSONUUID ELSE NULL END,{name_state},{gate},{} FROM ZPERSON LIMIT {}",fields.iter().map(|f|bucket(f)).collect::<Vec<_>>().join(","),MAX_ROWS+1);
    let mut stmt=db.prepare(&sql).ok()?;let mut rows=stmt.query([]).ok()?;
    let mut report=BTreeMap::<String,u64>::new();let mut count=0usize;let mut promoted=BTreeSet::new();
    let mut add=|key:String|*report.entry(key).or_default()+=1;
    while let Some(row)=rows.next().ok()?{
        count+=1;if count>MAX_ROWS||Instant::now()>=deadline{return None}
        let uuid=row.get::<_,Option<String>>(0).ok()?.filter(|s|valid_uuid(s)).map(|s|s.to_ascii_lowercase());
        let state:String=row.get(1).ok()?;let gate:String=row.get(2).ok()?;
        let n=uuid.as_deref().and_then(|u|group_counts.get(u)).copied().unwrap_or(0);
        let members=match n{0=>"none",1=>"one",_=>"multiple"};
        add(format!("rows.{state}.{gate}.{members}"));
        // Marginal per-cohort counts; never emit exact manual order or arbitrary
        // values. A missing field is distinguishable from SQL NULL.
        for (i,f) in fields.iter().enumerate(){let b:String=row.get(3+i).ok()?;add(format!("fields.{state}.{gate}.{members}.{f}.{b}"));if *f=="ZVERIFIEDTYPE"&&b=="2"&&n>0{if let Some(u)=&uuid{promoted.insert(u.clone());}}}
    }
    report.insert("source_person_rows".into(),count as u64);
    report.insert("candidate_group_count".into(),group_counts.len() as u64);
    let exact=existing.face_crops().map(|v|v.len()).unwrap_or(0);
    report.insert("people.face_crop.exact_valid".into(),exact as u64);
    report.insert("people.face_crop.unavailable".into(),group_counts.len().saturating_sub(exact) as u64);
    report.insert("type2.promoted_candidate_groups".into(),promoted.len() as u64);
    if let Some(extra)=type2_diagnostic(db,&cols,candidates,deadline){report.extend(extra);}else{report.insert("type2.unavailable".into(),1);}
    if let Some(geometry)=apple_face_geometry_probe::report(db,&group_counts,deadline){report.extend(geometry);}else{report.insert("people.face_geometry.unavailable".into(),1);}
    Some(report)
}

/// Native cloud roster uses only the existing proven People relation. Avoid
/// unrelated GPS queries and retain the same bounded Arc-backed Apple crops.
#[cfg(feature="experimental-cloud-ingestion")]
pub(super) fn read_people_only(db:&Connection,table:&str,visible:&BTreeSet<i64>)->Option<BTreeMap<i64,Vec<AppleCollectionTag>>>{
    people(db,table,visible).ok().flatten().map(|(members,_)|members)
}
pub(super) fn read_existing(db:&Connection,table:&str,visible:&BTreeSet<i64>)->ExistingCollections{
    // Features fail separately: an unknown/ambiguous people schema doesn't
    // suppress verified coordinates, ordinary albums, or photo transfer.
    let (persons,person_keys)=match people(db,table,visible).ok().flatten(){Some((m,k))=>(Some(m),Some(k)),None=>(None,None)};
    ExistingCollections{persons,person_keys,locations:coordinates(db,table,visible).ok().flatten()}
}

#[cfg(test)]
mod tests{
    use super::*;
    fn db(pair:(&str,&str))->Connection{
        let db=Connection::open_in_memory().unwrap();db.execute_batch(&format!("CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZLATITUDE REAL,ZLONGITUDE REAL); INSERT INTO ZASSET VALUES(1,0,0,0,0,0),(2,1,0,0,1,2),(3,0,1,0,1,2),(4,0,0,2,1,2),(5,0,0,0,45,-180),(6,0,0,0,91,2),(7,0,0,0,10,180),(8,NULL,0,0,1,2),(9,0,0,0,1,2); CREATE TABLE ZDETECTEDFACE(Z_PK INTEGER PRIMARY KEY,{} INTEGER,{} INTEGER,ZHIDDEN INTEGER,ZISINTRASH INTEGER,ZASSETVISIBLE INTEGER); CREATE TABLE ZPERSON(Z_PK INTEGER PRIMARY KEY,ZPERSONUUID TEXT,ZDISPLAYNAME TEXT,ZFULLNAME TEXT,ZVERIFIEDTYPE INTEGER,ZCLOUDDELETESTATE INTEGER,ZMERGETARGETPERSON INTEGER); INSERT INTO ZPERSON VALUES(1,'00000000-0000-0000-0000-000000000001','Synthetic A','Synthetic Full A',1,0,NULL),(2,'00000000-0000-0000-0000-000000000002','Synthetic Manual',NULL,0,0,NULL),(3,'00000000-0000-0000-0000-000000000003','Deleted',NULL,1,1,NULL),(4,'00000000-0000-0000-0000-000000000004','Merged',NULL,1,0,1),(5,'00000000-0000-0000-0000-000000000005',NULL,NULL,1,0,NULL); INSERT INTO ZDETECTEDFACE VALUES(1,1,1,0,0,1),(2,1,1,0,0,1),(3,2,1,0,0,1),(4,3,1,0,0,1),(5,4,1,0,0,1),(6,1,2,0,0,1),(7,1,3,0,0,1),(8,1,4,0,0,1),(9,1,5,0,0,1),(10,7,1,1,0,1),(11,7,1,0,1,1),(12,7,1,0,0,0),(13,8,1,0,0,1),(14,9,1,0,0,1);",pair.0,pair.1)).unwrap();db
    }
    #[test]
    fn person_source_key_observations_distinguish_unknown_absent_and_late_member(){
        for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{
            let db=db(pair);let visible=[1].into_iter().collect();
            let p1="00000000-0000-0000-0000-000000000001".to_owned();
            let p2="00000000-0000-0000-0000-000000000002".to_owned();
            let key="22222222-2222-2222-2222-222222222222".to_owned();
            let get=||read_existing(&db,"ZASSET",&visible).person_keys().unwrap().into_iter().collect::<BTreeMap<_,_>>();
            assert!(get().is_empty()); // unknown schema, not a no-key observation
            db.execute_batch("ALTER TABLE ZPERSON ADD COLUMN ZKEYFACE INTEGER;
                ALTER TABLE ZASSET ADD COLUMN ZUUID TEXT;ALTER TABLE ZASSET ADD COLUMN ZKIND INTEGER;
                UPDATE ZASSET SET ZUUID='22222222-2222-2222-2222-222222222222',ZKIND=0 WHERE Z_PK=1;
                UPDATE ZPERSON SET ZKEYFACE=1 WHERE Z_PK=1").unwrap();
            assert_eq!(get().get(&p1),Some(&Some(key.clone())));
            assert_eq!(get().get(&p2),Some(&None)); // explicit NULL, complete key schema
            // A malformed, dangling, or other person's key is unknown; no
            // destructive assertion from a partial/untrusted key relation.
            for value in ["'invalid'","-1","999999","6"]{
                db.execute_batch(&format!("UPDATE ZPERSON SET ZKEYFACE={value} WHERE Z_PK=1")).unwrap();
                assert!(!get().contains_key(&p1));
            }
            db.execute_batch("UPDATE ZPERSON SET ZKEYFACE=0 WHERE Z_PK=1").unwrap();
            assert_eq!(get().get(&p1),Some(&None));
            db.execute_batch("UPDATE ZPERSON SET ZKEYFACE=1 WHERE Z_PK=1").unwrap();
            assert!(read_existing(&db,"ZASSET",&BTreeSet::new()).person_keys().unwrap().is_empty());
            assert_eq!(get().get(&p1),Some(&Some(key)));
        }
    }
    #[test]
    fn exact_apple_key_face_crop_requires_all_reciprocal_links_and_visibility(){
        for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{
            let db=db(pair);
            db.execute_batch("ALTER TABLE ZPERSON ADD COLUMN ZKEYFACE INTEGER;
                ALTER TABLE ZDETECTEDFACE ADD COLUMN ZFACECROP INTEGER;
                ALTER TABLE ZASSET ADD COLUMN ZUUID TEXT;ALTER TABLE ZASSET ADD COLUMN ZKIND INTEGER;
                UPDATE ZASSET SET ZUUID='22222222-2222-2222-2222-222222222222',ZKIND=0 WHERE Z_PK=1;
                UPDATE ZPERSON SET ZKEYFACE=1 WHERE Z_PK=1;UPDATE ZDETECTEDFACE SET ZFACECROP=10 WHERE Z_PK=1;
                CREATE TABLE ZFACECROP(Z_PK INTEGER PRIMARY KEY,ZFACE INTEGER,ZPERSON INTEGER,ZASSET INTEGER,ZSTATE INTEGER,ZTYPE INTEGER,ZCLOUDDELETESTATE INTEGER,ZRESOURCEDATA BLOB);").unwrap();
            let jpeg=include_bytes!("../tests/synthetic_face_crop.jpg");db.execute("INSERT INTO ZFACECROP VALUES(10,1,1,1,5,1,0,?1)",[jpeg.as_slice()]).unwrap();
            let visible=[1].into_iter().collect();
            let x=read_existing(&db,"ZASSET",&visible);let obs=x.face_crops().unwrap();assert_eq!(obs.len(),1);assert_eq!(obs[0].2.jpeg(),jpeg);
            for (col,bad,good) in [("ZFACE",2,1),("ZPERSON",2,1),("ZASSET",2,1),("ZSTATE",0,5),("ZTYPE",0,1),("ZCLOUDDELETESTATE",1,0)]{
                db.execute(&format!("UPDATE ZFACECROP SET {col}=?1"),[bad]).unwrap();
                assert!(read_existing(&db,"ZASSET",&visible).face_crops().unwrap().is_empty(),"{col}");
                db.execute(&format!("UPDATE ZFACECROP SET {col}=?1"),[good]).unwrap();
            }
            db.execute_batch("UPDATE ZDETECTEDFACE SET ZHIDDEN=1 WHERE Z_PK=1").unwrap();
            assert!(read_existing(&db,"ZASSET",&visible).face_crops().unwrap().is_empty());
            db.execute_batch("UPDATE ZDETECTEDFACE SET ZHIDDEN=0 WHERE Z_PK=1;UPDATE ZFACECROP SET ZRESOURCEDATA=zeroblob(131073)").unwrap();
            assert!(read_existing(&db,"ZASSET",&visible).face_crops().unwrap().is_empty());
        }
    }
    #[test]fn exact_legacy_and_modern_people_and_locations(){for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{let db=db(pair);let visible=(1..=8).collect();let x=read_existing(&db,"ZASSET",&visible);assert_eq!(x.capabilities(),AppleCollectionCapabilities{persons:true,coordinates:true,memories:false});let names=x.memberships(1).unwrap().iter().map(|t|t.title.as_str()).collect::<BTreeSet<_>>();assert_eq!(names,BTreeSet::from(["Synthetic A","Synthetic Manual"]));for id in [2,3,4,8,9]{assert!(x.memberships(id).is_none());assert!(x.location(id).is_none())}assert!(x.memberships(7).unwrap().is_empty());assert_eq!(x.location(1),Some(AppleLocation{latitude:0.,longitude:0.}));assert_eq!(x.location(7),Some(AppleLocation{latitude:10.,longitude:180.}));assert_eq!(x.location(5),None);assert_eq!(x.location(6),None);}}
    #[test]
    fn stored_named_groups_do_not_require_contact_matching(){
        for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{
            let db=db(pair);
            db.execute_batch("INSERT INTO ZPERSON VALUES
                (6,'00000000-0000-0000-0000-000000000006',NULL,'Synthetic Full Only',0,0,NULL),
                (7,'00000000-0000-0000-0000-000000000007','Unknown type',NULL,2,0,NULL),
                (8,'00000000-0000-0000-0000-000000000008','Null type',NULL,NULL,0,NULL),
                (9,'00000000-0000-0000-0000-000000000009','  ',NULL,0,0,NULL),
                (10,'bad-uuid','Bad UUID',NULL,0,0,NULL),
                (11,'00000000-0000-0000-0000-000000000011','Deleted manual',NULL,0,1,NULL),
                (12,'00000000-0000-0000-0000-000000000012','Merged manual',NULL,0,0,2);
                INSERT INTO ZDETECTEDFACE VALUES
                (15,1,6,0,0,1),(16,1,7,0,0,1),(17,1,8,0,0,1),
                (18,1,9,0,0,1),(19,1,10,0,0,1),(20,1,11,0,0,1),
                (21,1,12,0,0,1),(22,7,2,1,0,1),(23,7,2,0,1,1),
                (24,7,2,0,0,0),(25,2,2,0,0,1),(26,3,2,0,0,1),
                (27,4,2,0,0,1),(28,8,2,0,0,1),(29,9,2,0,0,1),
                (30,1,2,0,0,1);").unwrap();
            let x=read_existing(&db,"ZASSET",&(1..=8).collect());
            let tags=x.memberships(1).unwrap();
            assert_eq!(tags.len(),3);
            let names=tags.iter().map(|t|t.title.as_str()).collect::<BTreeSet<_>>();
            assert_eq!(names,BTreeSet::from(["Synthetic A","Synthetic Manual","Synthetic Full Only"]));
            assert!(x.memberships(7).unwrap().is_empty());
            for id in [2,3,4,8,9]{assert!(x.memberships(id).is_none());}
            assert!(x.capabilities().persons);
            assert!(x.capabilities().coordinates);
            assert!(!x.capabilities().memories);
        }
    }
    #[test]
    fn unnamed_group_requires_same_person_visible_key_face(){
        for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{
            let db=db(pair);
            db.execute_batch("ALTER TABLE ZPERSON ADD COLUMN ZKEYFACE INTEGER;
                UPDATE ZPERSON SET ZKEYFACE=9 WHERE Z_PK=5;
                INSERT INTO ZPERSON VALUES
                (6,'00000000-0000-0000-0000-000000000006',NULL,NULL,0,0,NULL,15),
                (7,'00000000-0000-0000-0000-000000000007',NULL,NULL,0,0,NULL,NULL),
                (8,'00000000-0000-0000-0000-000000000008',NULL,NULL,0,0,NULL,15),
                (9,'00000000-0000-0000-0000-000000000009',NULL,NULL,0,0,NULL,19),
                (10,'00000000-0000-0000-0000-000000000010',NULL,NULL,0,0,NULL,21),
                (11,'00000000-0000-0000-0000-000000000011',char(1),NULL,0,0,NULL,23),
                (12,'00000000-0000-0000-0000-000000000012',NULL,NULL,2,0,NULL,24),
                (13,'00000000-0000-0000-0000-000000000013',NULL,NULL,0,0,6,25),
                (14,'00000000-0000-0000-0000-000000000014',NULL,NULL,0,1,NULL,26),
                (15,'00000000-0000-0000-0000-000000000015',NULL,NULL,0,0,NULL,27),
                (16,'00000000-0000-0000-0000-000000000016',NULL,NULL,0,0,NULL,29);
                INSERT INTO ZDETECTEDFACE VALUES
                (15,1,6,0,0,1),(16,7,6,0,0,1),(17,1,7,0,0,1),(18,1,8,0,0,1),
                (19,1,9,1,0,1),(20,1,9,0,0,1),(21,9,10,0,0,1),(22,1,10,0,0,1),
                (23,1,11,0,0,1),(24,1,12,0,0,1),(25,1,13,0,0,1),(26,1,14,0,0,1),
                (27,3,15,0,0,1),(28,1,15,0,0,1),(29,1,16,0,1,1),(30,1,16,0,0,1);").unwrap();
            let x=read_existing(&db,"ZASSET",&(1..=8).collect());
            let unnamed=x.memberships(1).unwrap().iter().filter(|t|t.title=="Группа без имени").map(|t|t.uuid.as_str()).collect::<BTreeSet<_>>();
            assert_eq!(unnamed,BTreeSet::from(["00000000-0000-0000-0000-000000000005","00000000-0000-0000-0000-000000000006","00000000-0000-0000-0000-000000000010"]));
            let seven=x.memberships(7).unwrap();assert_eq!(seven.len(),1);assert_eq!(seven[0].uuid,"00000000-0000-0000-0000-000000000006");
            assert!(x.memberships(1).unwrap().iter().any(|t|t.title=="Synthetic Manual"));
            assert!(x.capabilities().persons);
            assert!(!x.capabilities().memories);
        }
    }
    #[test]
    fn key_photo_is_exact_source_relation_and_never_generated(){
        for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{
            let db=db(pair);
            db.execute_batch("ALTER TABLE ZPERSON ADD COLUMN ZKEYFACE INTEGER;
                ALTER TABLE ZASSET ADD COLUMN ZUUID TEXT; ALTER TABLE ZASSET ADD COLUMN ZKIND INTEGER;
                UPDATE ZASSET SET ZUUID='22222222-2222-2222-2222-222222222222',ZKIND=0 WHERE Z_PK=1;
                UPDATE ZASSET SET ZUUID='33333333-3333-3333-3333-333333333333',ZKIND=0 WHERE Z_PK=7;
                UPDATE ZASSET SET ZUUID='44444444-4444-4444-4444-444444444444',ZKIND=0 WHERE Z_PK=9;
                UPDATE ZPERSON SET ZKEYFACE=1 WHERE Z_PK=1;
                UPDATE ZPERSON SET ZKEYFACE=1 WHERE Z_PK=2;").unwrap();
            let visible=(1..=8).collect();
            let x=read_existing(&db,"ZASSET",&visible);
            let tags=x.memberships(1).unwrap();let a=tags.iter().find(|t|t.title=="Synthetic A").unwrap();
            assert_eq!(a.key_photo.as_ref(),Some(&ApplePersonKeyPhoto{source_asset_uuid:"22222222-2222-2222-2222-222222222222".into(),is_this_photo:true,apple_crop:None}));
            assert!(tags.iter().find(|t|t.title=="Synthetic Manual").unwrap().key_photo.is_none()); // another person's face
            db.execute_batch("UPDATE ZPERSON SET ZKEYFACE=14 WHERE Z_PK=1").unwrap();
            let x=read_existing(&db,"ZASSET",&visible);
            let k=x.memberships(1).unwrap().iter().find(|t|t.title=="Synthetic A").unwrap().key_photo.as_ref().unwrap();
            assert_eq!(k.source_asset_uuid,"44444444-4444-4444-4444-444444444444");assert!(!k.is_this_photo); // key not transferable
            db.execute_batch("UPDATE ZPERSON SET ZKEYFACE=3 WHERE Z_PK=1").unwrap(); // hidden asset
            assert!(read_existing(&db,"ZASSET",&visible).memberships(1).unwrap().iter().find(|t|t.title=="Synthetic A").unwrap().key_photo.is_none());
            db.execute_batch("UPDATE ZPERSON SET ZKEYFACE=1 WHERE Z_PK=1; UPDATE ZASSET SET ZKIND=1 WHERE Z_PK=1").unwrap();
            assert!(!read_existing(&db,"ZASSET",&visible).memberships(1).unwrap().iter().find(|t|t.title=="Synthetic A").unwrap().key_photo.as_ref().unwrap().is_this_photo);
        }
    }
    #[test]
    fn probe_reports_only_bounded_aggregate_and_distinguishes_import_candidates(){
        let db=db(("ZASSETFORFACE","ZPERSONFORFACE"));
        db.execute_batch("ALTER TABLE ZPERSON ADD COLUMN ZTYPE INTEGER; ALTER TABLE ZPERSON ADD COLUMN ZMANUALORDER INTEGER; UPDATE ZPERSON SET ZTYPE=12345678 WHERE Z_PK=1; UPDATE ZPERSON SET ZMANUALORDER=0 WHERE Z_PK=2;").unwrap();
        let existing=read_existing(&db,"ZASSET",&[1].into_iter().collect());
        let report=people_diagnostic(&db,&existing).unwrap();
        assert_eq!(report["source_person_rows"],5);
        assert_eq!(report["candidate_group_count"],2);
        assert_eq!(report["rows.text_present.eligible.one"],2);
        assert_eq!(report["rows.blank.eligible.none"],1);
        assert_eq!(report["rows.text_present.cloud_state.none"],1);
        assert_eq!(report["rows.text_present.merge_target.none"],1);
        assert_eq!(report["fields.text_present.eligible.one.ZTYPE.4_or_more"],1);
        assert_eq!(report["fields.text_present.eligible.one.ZTYPE.null"],1);
        assert_eq!(report["fields.text_present.eligible.one.ZINPERSONNAMINGMODEL.absent"],2);
        let rendered=format!("{report:?}");
        for personal in ["Synthetic A","Synthetic Manual","00000000-0000","12345678"]{assert!(!rendered.contains(personal));}
    }
    #[test]
    fn type2_probe_counts_exact_source_dcim_links_and_keys_without_promotion(){
        for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{
            let db=db(pair);
            db.execute_batch("ALTER TABLE ZPERSON ADD COLUMN ZKEYFACE INTEGER; ALTER TABLE ZPERSON ADD COLUMN ZTYPE INTEGER; ALTER TABLE ZPERSON ADD COLUMN ZMANUALORDER INTEGER;
                INSERT INTO ZPERSON VALUES(6,'00000000-0000-0000-0000-000000000006',NULL,NULL,2,0,NULL,21,0,9),(7,'00000000-0000-0000-0000-000000000007',NULL,NULL,2,0,NULL,21,-1,11),(8,'00000000-0000-0000-0000-000000000008',NULL,NULL,2,1,NULL,25,0,12),(9,'00000000-0000-0000-0000-000000000009',NULL,NULL,2,0,6,26,0,13),(10,'00000000-0000-0000-0000-000000000010',NULL,NULL,2,0,NULL,NULL,0,14);
                INSERT INTO ZDETECTEDFACE VALUES(21,7,6,0,0,1),(22,1,6,0,0,1),(23,1,6,0,0,1),(24,2,6,0,0,1),(25,1,8,0,0,1),(26,1,9,0,0,1),(27,1,7,0,0,1),(28,1,7,1,0,1);").unwrap();
            let existing=read_existing(&db,"ZASSET",&[1].into_iter().collect());
            let report=people_diagnostic(&db,&existing).unwrap();
            assert_eq!(report["candidate_group_count"],2); // type 2 never enters ordinary index
            assert_eq!(report["type2.source_rows"],3); // cloud deletion and merge excluded
            assert_eq!(report["type2.links.source_two_or_three.dcim_one.key_visible_source_only"],1);
            assert_eq!(report["type2.links.source_one.dcim_one.key_not_same_person_visible"],1);
            assert_eq!(report["type2.links.source_none.dcim_none.key_missing_or_invalid"],1);
            let json=format!("{report:?}");assert!(!json.contains("00000000-0000"));assert!(!json.contains("Synthetic A"));
            assert!(report.keys().any(|key|key.starts_with("type2.cohort.ZTYPE_negative")&&key.ends_with("key_not_same_person_visible")));
        }
    }
    #[test]
    fn experimental_graph_verified_people_requires_typed_source_fields_and_visible_member(){
        for pair in [("ZASSET","ZPERSON"),("ZASSETFORFACE","ZPERSONFORFACE")]{
            let db=db(pair);
            db.execute_batch("ALTER TABLE ZPERSON ADD COLUMN ZTYPE INTEGER; ALTER TABLE ZPERSON ADD COLUMN ZFACECOUNT INTEGER; ALTER TABLE ZPERSON ADD COLUMN ZKEYFACE INTEGER;
                INSERT INTO ZPERSON VALUES(6,'00000000-0000-0000-0000-000000000006',NULL,NULL,2,0,NULL,0,4,NULL),(7,'00000000-0000-0000-0000-000000000007',NULL,NULL,2,0,NULL,-1,5,NULL),(8,'00000000-0000-0000-0000-000000000008',NULL,NULL,2,0,NULL,0,0,NULL),(9,'00000000-0000-0000-0000-000000000009',NULL,NULL,2,0,NULL,9,3,NULL),(10,'00000000-0000-0000-0000-000000000010',NULL,NULL,2,0,NULL,1,1,NULL),(11,'00000000-0000-0000-0000-000000000011',NULL,NULL,2,1,NULL,0,5,NULL),(12,'00000000-0000-0000-0000-000000000012',NULL,NULL,2,0,6,0,5,NULL),(13,'00000000-0000-0000-0000-000000000013',NULL,NULL,2,0,NULL,0,5,NULL),(14,'00000000-0000-0000-0000-000000000014',NULL,NULL,2,0,NULL,0,1.5,NULL),(15,'00000000-0000-0000-0000-000000000015','Named graph',NULL,2,0,NULL,0,2,NULL);
                INSERT INTO ZDETECTEDFACE VALUES(21,1,6,0,0,1),(22,1,7,0,0,1),(23,1,8,0,0,1),(24,1,9,0,0,1),(25,1,10,0,0,1),(26,1,11,0,0,1),(27,1,12,0,0,1),(28,2,13,0,0,1),(29,1,14,0,0,1),(30,1,15,0,0,1);").unwrap();
            let x=read_existing(&db,"ZASSET",&[1,2].into_iter().collect());let tags=x.memberships(1).unwrap();
            assert_eq!(tags.iter().filter(|t|t.title=="Synthetic A"||t.title=="Synthetic Manual").count(),2);
            let graph=tags.iter().filter(|t|t.title==crate::catalog::GRAPH_VERIFIED_UNNAMED_LABEL).collect::<Vec<_>>();
            let report=people_diagnostic(&db,&x).unwrap();
            if cfg!(feature="experimental-apple-graph-verified-people"){
                assert_eq!(graph.len(),2);assert!(graph.iter().all(|t|t.key_photo.is_none()));assert!(tags.iter().any(|t|t.title=="Named graph"));assert_eq!(tags.len(),5);assert_eq!(report["type2.promoted_candidate_groups"],3);
            }else{assert!(graph.is_empty());assert_eq!(tags.len(),2);assert_eq!(report["type2.promoted_candidate_groups"],0)}
        }
    }
    #[test]fn mixed_or_ambiguous_face_schema_fails_independently(){let mixed=db(("ZASSET","ZPERSONFORFACE"));let x=read_existing(&mixed,"ZASSET",&[1].into_iter().collect());assert!(!x.capabilities().persons);assert!(x.capabilities().coordinates);let db=db(("ZASSET","ZPERSON"));db.execute_batch("ALTER TABLE ZDETECTEDFACE ADD COLUMN ZASSETFORFACE INTEGER").unwrap();assert!(!read_existing(&db,"ZASSET",&[1].into_iter().collect()).capabilities().persons);}
    #[test]fn duplicate_person_uuid_is_not_guessed(){let db=db(("ZASSET","ZPERSON"));db.execute_batch("INSERT INTO ZPERSON VALUES(6,'00000000-0000-0000-0000-000000000001','Ambiguous',NULL,1,0,NULL);INSERT INTO ZDETECTEDFACE VALUES(15,1,6,0,0,1);").unwrap();let x=read_existing(&db,"ZASSET",&[1].into_iter().collect());assert!(!x.capabilities().persons);assert!(x.capabilities().coordinates);}
}