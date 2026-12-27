//! Narrow read-only adapter for user albums in a coherent Apple Photos.sqlite snapshot.
//! Entity-number joins are resolved from Z_PRIMARYKEY; no guessed table number.
//! Sources: iLEAPP photosMetadata.py (entity join), ios-backup-album-export (iOS 17/18 user album kind 2).
//! Unknown / ambiguous schema returns None; this module never touches media or writes to the snapshot.
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleAlbumTag {
    pub uuid: String,
    pub title: String,
    /// Root-to-leaf source folders, excluding the hidden library root.
    /// None means unsupported or ambiguous, not a confirmed top-level album.
    pub folders: Option<Vec<AppleFolderTag>>,
    /// Raw, typed source album observations. Not a UI ordering contract.
    pub source_fields:AppleAlbumSourceFields,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AppleFolderTag {pub uuid:String,pub title:String}

/// An explicitly stored SQLite INTEGER or NULL, not a guessed default.
/// None at field level means this column was absent, unsupported or malformed.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum AppleAlbumRawValue{Integer(i64),Null}
impl AppleAlbumRawValue{
    pub(crate) fn value(self)->Option<i64>{match self{Self::Integer(n)=>Some(n),Self::Null=>None}}
}
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct AppleAlbumSourceFields{
    pub custom_sort_key:Option<AppleAlbumRawValue>,
    pub custom_sort_ascending:Option<AppleAlbumRawValue>,
    pub is_pinned:Option<AppleAlbumRawValue>,
}
const SOURCE_COLUMNS:[&str;3]=["ZCUSTOMSORTKEY","ZCUSTOMSORTASCENDING","ZISPINNED"];
impl AppleAlbumSourceFields{
    pub(crate) fn observations(self)->[(&'static str,Option<AppleAlbumRawValue>);3]{
        [(SOURCE_COLUMNS[0],self.custom_sort_key),(SOURCE_COLUMNS[1],self.custom_sort_ascending),(SOURCE_COLUMNS[2],self.is_pinned)]
    }
}
/// iOS Ph21 records these source columns. Preserve only observations from
/// actual INTEGER-declared columns and INTEGER/NULL SQLite storage classes.
/// Do not coerce text/real/blob or assign native UI semantics to integer codes.
fn source_columns(db:&Connection)->rusqlite::Result<[bool;3]>{
    // Existing membership adapter supports legacy shapes, but source-order
    // metadata needs an ordinary Core Data album table with its exact PK.
    let ordinary:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND name='ZGENERICALBUM' AND type='table')",[],|r|r.get(0))?;
    if !ordinary{return Ok([false;3])}
    let mut q=db.prepare("PRAGMA table_info(ZGENERICALBUM)")?;
    let mut rows=q.query([])?;let mut present=[false;3];let mut pk_count=0;let mut exact_pk=false;
    while let Some(r)=rows.next()?{
        let name:String=r.get(1)?;let ty:String=r.get(2)?;let pk:i64=r.get(5)?;
        if pk>0{pk_count+=1;exact_pk|=name=="Z_PK"&&ty.eq_ignore_ascii_case("INTEGER")&&pk==1;}
        if let Some(i)=SOURCE_COLUMNS.iter().position(|c|*c==name){present[i]=ty.eq_ignore_ascii_case("INTEGER");}
    }
    Ok(if exact_pk&&pk_count==1{present}else{[false;3]})
}
fn source_fields(row:&rusqlite::Row<'_>,present:[bool;3])->rusqlite::Result<AppleAlbumSourceFields>{
    use rusqlite::types::ValueRef;
    let raw=|i:usize|->rusqlite::Result<Option<AppleAlbumRawValue>>{
        if !present[i]{return Ok(None)}
        Ok(match row.get_ref(3+i)?{
            ValueRef::Integer(n)=>Some(AppleAlbumRawValue::Integer(n)),
            ValueRef::Null=>Some(AppleAlbumRawValue::Null),
            _=>None,
        })
    };
    Ok(AppleAlbumSourceFields{custom_sort_key:raw(0)?,custom_sort_ascending:raw(1)?,is_pinned:raw(2)?})
}
const MAX_ALBUMS: usize = 10_000;
const MAX_LINKS: usize = 500_000;
fn columns(db: &Connection, table: &str) -> rusqlite::Result<BTreeSet<String>> {
    // Internal callers only use constants or identifiers validated as ASCII digits/suffix.
    db.prepare(&format!("PRAGMA table_info(\"{table}\")"))?
        .query_map([], |row| row.get(1))?
        .collect()
}
fn entity_number(s: &str, tail: &str) -> Option<i64> {
    let n = s.strip_prefix("Z_")?.strip_suffix(tail)?;
    if n.is_empty() || n.len() > 5 || !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    n.parse::<i64>().ok().filter(|v| *v > 0)
}
fn valid_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn title(s: String) -> Option<String> {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > 100 || t.chars().any(char::is_control) {
        None
    } else {
        Some(t.to_owned())
    }
}
// iOS 11-18 Ph21AlbumsNonSharedNAD (Scott Koenig, primary forensic parser)
// establishes ZPARENTFOLDER -> ZGENERICALBUM.Z_PK, user folder kind 4000,
// generic library root kind 3999. No rank or on-device UI sort is inferred.
// https://github.com/ScottKjr3347/Current_Photos.sqlite_Queries_and_Parsers/blob/main/Ph21AlbumsNonSharedNAD.py
#[derive(Clone)]
struct ParentRow { uuid:Option<String>, name:Option<String>, kind:i64, trashed:Option<i64>, parent:Option<i64>, cloud_deleted:Option<i64> }
fn read_folder_chains(db:&Connection,cols:&BTreeSet<String>)->Option<BTreeMap<i64,Vec<AppleFolderTag>>>{
    if !["ZPARENTFOLDER","ZCLOUDDELETESTATE"].iter().all(|c|cols.contains(*c)){return None}
    let mut stmt=db.prepare("SELECT Z_PK,ZUUID,ZTITLE,ZKIND,ZTRASHEDSTATE,ZPARENTFOLDER,ZCLOUDDELETESTATE FROM ZGENERICALBUM LIMIT 10001").ok()?;
    let mut rows=stmt.query([]).ok()?;let mut by_pk=BTreeMap::new();let mut uuids=BTreeSet::new();
    while let Some(r)=rows.next().ok()?{
        let pk:i64=r.get(0).ok()?;
        let row=ParentRow{uuid:r.get(1).ok()?,name:r.get(2).ok()?,kind:r.get(3).ok()?,trashed:r.get(4).ok()?,parent:r.get(5).ok()?,cloud_deleted:r.get(6).ok()?};
        // Reject duplicate identities instead of collapsing different source
        // containers, even when their visible names happen to match.
        if matches!(row.kind,2|3999|4000)&&row.trashed==Some(0)&&row.cloud_deleted==Some(0){
            if let Some(uuid)=&row.uuid{if valid_uuid(uuid)&&!uuids.insert(uuid.to_ascii_lowercase()){return None}}
        }
        if pk<=0||by_pk.insert(pk,row).is_some()||by_pk.len()>MAX_ALBUMS{return None}
    }
    let mut chains=BTreeMap::new();
    for (&album_pk,album) in &by_pk{
        if album.kind!=2||album.trashed!=Some(0)||album.cloud_deleted!=Some(0){continue}
        let Some(mut next)=album.parent else{continue};
        let mut seen=BTreeSet::from([album_pk]);let mut folders=Vec::new();let mut proven=false;
        for _ in 0..=32{
            if next<=0||!seen.insert(next){break}
            let Some(parent)=by_pk.get(&next) else{break};
            if parent.trashed!=Some(0)||parent.cloud_deleted!=Some(0){break}
            let Some(uuid)=parent.uuid.as_ref().filter(|u|valid_uuid(u)) else{break};
            match parent.kind{
                3999=>{proven=parent.parent.is_none_or(|p|p==0);break},
                4000=>{
                    let Some(name)=parent.name.clone().and_then(title) else{break};
                    folders.push(AppleFolderTag{uuid:uuid.to_ascii_lowercase(),title:name});
                    let Some(p)=parent.parent else{break};next=p;
                },
                _=>break,
            }
        }
        if proven&&folders.len()<=32{folders.reverse();chains.insert(album_pk,folders);}
    }
    Some(chains)
}
/// Map only visible primary asset row IDs already verified by the existing PhotoIndex.
/// Source names remain purely display metadata, not filesystem path components.
pub(crate) fn read_memberships(
    db: &Connection,
    visible: &BTreeSet<i64>,
) -> Option<BTreeMap<i64, Vec<AppleAlbumTag>>> {
    read_impl(db, visible).ok().flatten()
}
fn read_impl(
    db: &Connection,
    visible: &BTreeSet<i64>,
) -> rusqlite::Result<Option<BTreeMap<i64, Vec<AppleAlbumTag>>>> {
    let album_cols = columns(db, "ZGENERICALBUM")?;
    let entities_cols = columns(db, "Z_PRIMARYKEY")?;
    if !["Z_PK", "ZUUID", "ZTITLE", "ZKIND", "ZTRASHEDSTATE"]
        .iter()
        .all(|c| album_cols.contains(*c))
        || !["Z_ENT", "Z_NAME"]
            .iter()
            .all(|c| entities_cols.contains(*c))
    {
        return Ok(None);
    }
    let mut entities = BTreeMap::new();
    let mut q = db.prepare("SELECT Z_ENT, Z_NAME FROM Z_PRIMARYKEY LIMIT 10001")?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let name: String = row.get(1)?;
        if entities.insert(id, name).is_some() || entities.len() > 10000 {
            return Ok(None);
        }
    }
    let mut candidates = Vec::new();
    let mut q=db.prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name GLOB 'Z_[0-9]*ASSETS' LIMIT 1001")?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        let Some(n) = entity_number(&table, "ASSETS") else {
            continue;
        };
        if !entities
            .get(&n)
            .is_some_and(|s| matches!(s.as_str(), "Album" | "GenericAlbum"))
        {
            continue;
        }
        let cols = columns(db, &table)?;
        let album_col = format!("Z_{n}ALBUMS");
        if !cols.contains(&album_col) {
            continue;
        }
        let source_cols: Vec<_> = cols
            .iter()
            .filter(|c| {
                entity_number(c, "ASSETS")
                    .and_then(|v| entities.get(&v))
                    .is_some_and(|s| matches!(s.as_str(), "Asset" | "GenericAsset"))
            })
            .cloned()
            .collect();
        if source_cols.len() != 1 {
            return Ok(None);
        }
        candidates.push((table, album_col, source_cols[0].clone()));
    }
    if candidates.len() != 1 {
        return Ok(None);
    }
    let (table, album_col, asset_col) = &candidates[0];
    let folders=read_folder_chains(db,&album_cols).unwrap_or_default();
    let mut tags = BTreeMap::new();
    let mut uuids = BTreeSet::new();
    // The verified folder adapter already treats cloud-deleted containers
    // as inactive; apply the same guard to the user album itself. Old schemas
    // lacking this column retain the existing legacy trash-state guard.
    let cloud_guard=if album_cols.contains("ZCLOUDDELETESTATE"){" AND ZCLOUDDELETESTATE=0"}else{""};
    // Fixed allowlisted identifiers only; missing fields select NULL but are
    // distinguished from actually observed SQL NULL by the presence flags.
    let source_present=source_columns(db)?;
    let raw_cols=SOURCE_COLUMNS.iter().zip(source_present).map(|(name,present)|if present{*name}else{"NULL"}).collect::<Vec<_>>().join(",");
    let album_sql=format!("SELECT Z_PK,ZUUID,ZTITLE,{raw_cols} FROM ZGENERICALBUM WHERE ZKIND=2 AND ZTRASHEDSTATE=0{cloud_guard} LIMIT 10001");
    let mut q = db.prepare(&album_sql)?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let uuid: Option<String> = row.get(1)?;
        let name: Option<String> = row.get(2)?;
        let (Some(uuid), Some(name)) = (uuid, name) else {
            continue;
        };
        let Some(title) = title(name) else { continue };
        if !valid_uuid(&uuid) {
            continue;
        }
        let uuid = uuid.to_ascii_lowercase();
        if tags
            .insert(
                id,
                AppleAlbumTag {
                    uuid: uuid.clone(),
                    title,
                    folders: folders.get(&id).cloned(),
                    source_fields:source_fields(row,source_present)?,
                },
            )
            .is_some()
            || !uuids.insert(uuid)
            || tags.len() > MAX_ALBUMS
        {
            return Ok(None);
        }
    }
    let sql = format!(
        "SELECT \"{album_col}\",\"{asset_col}\" FROM \"{table}\" LIMIT {}",
        MAX_LINKS + 1
    );
    let mut q = db.prepare(&sql)?;
    let mut rows = q.query([])?;
    let mut result: BTreeMap<i64, Vec<AppleAlbumTag>> = BTreeMap::new();
    let mut n = 0;
    while let Some(row) = rows.next()? {
        n += 1;
        if n > MAX_LINKS {
            return Ok(None);
        }
        let (album, asset): (i64, i64) = (row.get(0)?, row.get(1)?);
        if visible.contains(&asset) {
            if let Some(tag) = tags.get(&album) {
                result.entry(asset).or_default().push(tag.clone());
            }
        }
    }
    for groups in result.values_mut() {
        groups.sort_by(|a, b| a.uuid.cmp(&b.uuid));
        groups.dedup_by(|a, b| a.uuid == b.uuid);
    }
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE Z_PRIMARYKEY(Z_ENT INTEGER,Z_NAME TEXT); INSERT INTO Z_PRIMARYKEY VALUES(27,'Album'),(3,'Asset'),(26,'GenericAlbum'); CREATE TABLE ZGENERICALBUM(Z_PK INTEGER PRIMARY KEY,ZUUID TEXT,ZTITLE TEXT,ZKIND INTEGER,ZTRASHEDSTATE INTEGER); CREATE TABLE Z_27ASSETS(Z_27ALBUMS INTEGER,Z_3ASSETS INTEGER); INSERT INTO ZGENERICALBUM VALUES(1,'11111111-1111-1111-1111-111111111111','Family',2,0),(2,'22222222-2222-2222-2222-222222222222','Travel',2,0),(3,'33333333-3333-3333-3333-333333333333','Hidden',2,1),(4,'44444444-4444-4444-4444-444444444444','Smart',1000,0); INSERT INTO Z_27ASSETS VALUES (1,100),(1,100),(2,100),(1,101),(3,100),(4,100);").unwrap();
        db
    }
    #[test]
    fn valid_entity_join_and_visible_memberships() {
        let db = fixture();
        let visible = BTreeSet::from([100]);
        let res = read_memberships(&db, &visible).unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(
            res[&100]
                .iter()
                .map(|x| x.title.as_str())
                .collect::<Vec<_>>(),
            vec!["Family", "Travel"]
        );
    }
    #[test]
    fn unknown_or_ambiguous_schema_fails_closed() {
        let db = fixture();
        let visible = BTreeSet::from([100]);
        db.execute_batch("CREATE TABLE Z_26ASSETS(Z_26ALBUMS INTEGER,Z_3ASSETS INTEGER)")
            .unwrap();
        assert!(read_memberships(&db, &visible).is_none());
        let empty = Connection::open_in_memory().unwrap();
        assert!(read_memberships(&empty, &visible).is_none());
    }
    #[test]
    fn raw_source_states_distinguish_absent_null_invalid_and_unknown(){
        use AppleAlbumRawValue::{Integer,Null};
        let db=fixture();let visible=BTreeSet::from([100]);
        let baseline=read_memberships(&db,&visible).unwrap();
        assert!(baseline[&100].iter().all(|t|t.source_fields==AppleAlbumSourceFields::default()));
        db.execute_batch("ALTER TABLE ZGENERICALBUM ADD COLUMN ZCUSTOMSORTKEY INTEGER;
            ALTER TABLE ZGENERICALBUM ADD COLUMN ZCUSTOMSORTASCENDING INTEGER;
            ALTER TABLE ZGENERICALBUM ADD COLUMN ZISPINNED TEXT;
            UPDATE ZGENERICALBUM SET ZCUSTOMSORTKEY=5,ZCUSTOMSORTASCENDING=NULL,ZISPINNED='1' WHERE Z_PK=1;
            UPDATE ZGENERICALBUM SET ZCUSTOMSORTKEY=93,ZCUSTOMSORTASCENDING='bad',ZISPINNED='0' WHERE Z_PK=2;").unwrap();
        let tags=read_memberships(&db,&visible).unwrap();
        assert_eq!(tags[&100][0].source_fields,AppleAlbumSourceFields{custom_sort_key:Some(Integer(5)),custom_sort_ascending:Some(Null),is_pinned:None});
        assert_eq!(tags[&100][1].source_fields,AppleAlbumSourceFields{custom_sort_key:Some(Integer(93)),custom_sort_ascending:None,is_pinned:None});
        db.execute_batch("ALTER TABLE ZGENERICALBUM DROP COLUMN ZISPINNED;
            ALTER TABLE ZGENERICALBUM ADD COLUMN ZISPINNED INTEGER;
            UPDATE ZGENERICALBUM SET ZISPINNED=1 WHERE Z_PK=1;
            UPDATE ZGENERICALBUM SET ZISPINNED=0,ZCUSTOMSORTASCENDING=0.5 WHERE Z_PK=2;").unwrap();
        let tags=read_memberships(&db,&visible).unwrap();
        assert_eq!(tags[&100][0].source_fields.is_pinned,Some(Integer(1)));
        assert_eq!(tags[&100][1].source_fields.is_pinned,Some(Integer(0)));
        assert_eq!(tags[&100][1].source_fields.custom_sort_ascending,None);
        assert_eq!(tags.len(),1);assert_eq!(tags[&100].len(),2); // no hidden/deleted or smart album
        // Do not trust an aliased view as an ordinary source album table.
        db.execute_batch("ALTER TABLE ZGENERICALBUM RENAME TO old_album;
            CREATE VIEW ZGENERICALBUM AS SELECT * FROM old_album;").unwrap();
        let no_new_claims=read_memberships(&db,&visible).unwrap();
        assert!(no_new_claims[&100].iter().all(|t|t.source_fields==AppleAlbumSourceFields::default()));
    }
    #[test]
    fn cloud_deleted_or_unknown_album_is_not_membership(){
        let db=fixture();
        db.execute_batch("ALTER TABLE ZGENERICALBUM ADD COLUMN ZCLOUDDELETESTATE INTEGER DEFAULT 0; UPDATE ZGENERICALBUM SET ZCLOUDDELETESTATE=1 WHERE Z_PK=2;").unwrap();
        let visible=BTreeSet::from([100]);
        let res=read_memberships(&db,&visible).unwrap();assert_eq!(res[&100].len(),1);assert_eq!(res[&100][0].title,"Family");
        db.execute_batch("UPDATE ZGENERICALBUM SET ZCLOUDDELETESTATE=NULL WHERE Z_PK=1").unwrap();
        assert!(read_memberships(&db,&visible).unwrap().is_empty());
    }
    #[test]
    fn duplicate_album_uuid_fails_closed() {
        let db = fixture();
        db.execute_batch(
            "UPDATE ZGENERICALBUM SET ZUUID='11111111-1111-1111-1111-111111111111' WHERE Z_PK=2",
        )
        .unwrap();
        assert!(read_memberships(&db, &BTreeSet::from([100])).is_none());
    }
    #[test]
    fn hierarchy_requires_complete_active_typed_parent_chain(){
        let db=fixture();db.execute_batch("ALTER TABLE ZGENERICALBUM ADD COLUMN ZPARENTFOLDER INTEGER; ALTER TABLE ZGENERICALBUM ADD COLUMN ZCLOUDDELETESTATE INTEGER DEFAULT 0; INSERT INTO ZGENERICALBUM VALUES(9,'99999999-9999-9999-9999-999999999999','Root',3999,0,NULL,0),(8,'88888888-8888-8888-8888-888888888888','Outer',4000,0,9,0),(7,'77777777-7777-7777-7777-777777777777','Inner',4000,0,8,0); UPDATE ZGENERICALBUM SET ZPARENTFOLDER=7 WHERE Z_PK=1; UPDATE ZGENERICALBUM SET ZPARENTFOLDER=9 WHERE Z_PK=2;").unwrap();
        let visible=BTreeSet::from([100]);let res=read_memberships(&db,&visible).unwrap();
        let inner=res[&100][0].folders.as_ref().unwrap();assert_eq!(inner.iter().map(|x|x.title.as_str()).collect::<Vec<_>>(),vec!["Outer","Inner"]);assert!(res[&100][1].folders.as_ref().unwrap().is_empty());
        for mutation in ["UPDATE ZGENERICALBUM SET ZPARENTFOLDER=7 WHERE Z_PK=8","UPDATE ZGENERICALBUM SET ZPARENTFOLDER=99 WHERE Z_PK=8","UPDATE ZGENERICALBUM SET ZTRASHEDSTATE=1 WHERE Z_PK=8","UPDATE ZGENERICALBUM SET ZKIND=2 WHERE Z_PK=8","UPDATE ZGENERICALBUM SET ZCLOUDDELETESTATE=1 WHERE Z_PK=8"]{
            db.execute_batch("SAVEPOINT bad").unwrap();db.execute_batch(mutation).unwrap();let res=read_memberships(&db,&visible).unwrap();assert!(res[&100][0].folders.is_none());db.execute_batch("ROLLBACK TO bad; RELEASE bad").unwrap();
        }
    }
}
