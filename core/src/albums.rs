//! Local virtual albums: membership refers to catalog asset IDs, never paths.
//! Local changes do not touch originals or the source device.
use super::{Catalog, CatalogError, LibraryItem};
use rusqlite::{params, OptionalExtension};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album {
    pub id: i64,
    pub uuid: String,
    pub name: String,
    pub visible_members: u64,
}

/// Source-authored collections only; this type does not infer people,
/// geographic groupings or memories from media bytes.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum AppleCollectionKind { Person, Place, Memory }
impl AppleCollectionKind {
    pub fn as_str(self)->&'static str {match self{Self::Person=>"person",Self::Place=>"place",Self::Memory=>"memory"}}
    fn parse(value:&str)->Option<Self>{match value{"person"=>Some(Self::Person),"place"=>Some(Self::Place),"memory"=>Some(Self::Memory),_=>None}}
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AppleCollectionTag {pub kind:AppleCollectionKind,pub uuid:String,pub title:String}
fn valid_uuid(uuid:&str)->bool{uuid.len()==36&&uuid.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i){b==b'-'}else{b.is_ascii_hexdigit()})}
/// Reserved label emitted by our source adapter for a key-face-backed group
/// whose Apple display name is absent. A stored cluster is not evidence of
/// native People-screen visibility. Legacy catalogs preserve only this label.
pub const UNVERIFIED_PERSON_LABEL:&str="Группа без имени";
fn collection_collision_name(name:&str,uuid:&str)->String{
    use sha2::{Digest,Sha256};
    let digest=Sha256::digest(uuid.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
    let suffix=format!(" · iPhone {}",&digest[..12]);
    let prefix:String=name.chars().take(100-suffix.chars().count()).collect();
    format!("{prefix}{suffix}")
}
fn unverified_person_name(uuid:&str,name:&str)->bool{
    name==UNVERIFIED_PERSON_LABEL||name==collection_collision_name(UNVERIFIED_PERSON_LABEL,uuid)
}
impl Album {
    /// Default People view excludes unverified source clusters, but the album
    /// and exact membership remain available separately for review. An older
    /// catalog has no separate provenance column; a literal name equal to the
    /// reserved placeholder is indistinguishable and remains reviewable.
    pub fn unverified_apple_person(&self)->bool{
        self.apple_collection_kind()==Some(AppleCollectionKind::Person)&&unverified_person_name(&self.uuid,&self.name)
    }
    /// Typed collections are stored using a reserved namespace in the existing
    /// album UUID column. Local user albums and ordinary Apple albums remain
    /// unchanged. The title is never used as identity or category inference.
    pub fn apple_collection_kind(&self)->Option<AppleCollectionKind>{
        let parts=self.uuid.split(':').collect::<Vec<_>>();
        if parts.len()!=4||parts[0]!="apple-collection"||parts[2].len()!=64||!parts[2].bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))||!valid_uuid(parts[3]){return None}
        AppleCollectionKind::parse(parts[1])
    }
}
pub(super) const SCHEMA_V2: &str = r#"
CREATE TABLE albums (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
    name TEXT NOT NULL COLLATE NOCASE UNIQUE,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CHECK(length(trim(name)) BETWEEN 1 AND 100)
);
CREATE TABLE album_members (
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    asset_id INTEGER NOT NULL REFERENCES assets(id),
    added_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY(album_id, asset_id)
);
CREATE INDEX album_members_asset ON album_members(asset_id);
CREATE INDEX assets_taken ON assets(taken_at_utc);
"#;

fn invalid(message: &str) -> CatalogError {
    CatalogError::Sql(rusqlite::Error::InvalidParameterName(message.into()))
}

fn name_checked(name: &str) -> Result<&str, CatalogError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(invalid("Название альбома должно содержать от 1 до 100 символов без управляющих знаков"));
    }
    Ok(name)
}

impl Catalog {
    /// Additive copy of verified source user-album membership. Original bytes
    /// are referenced once by the already verified SHA-256 and matching size.
    /// A source album UUID is scoped to the exact USB device, not the title.
    /// A local same-title album is not merged, and local renames are retained.
    pub fn link_apple_user_albums(&self, device:&str, sha:&str, size:u64, tags:&[crate::apple_metadata::AppleAlbumTag])->Result<usize,CatalogError>{
        use sha2::{Digest,Sha256};
        if tags.is_empty(){return Ok(0)}
        if tags.len()>1000 || device.is_empty() || device.len()>128 || sha.len()!=64 || !sha.bytes().all(|b|b.is_ascii_hexdigit()) || size>i64::MAX as u64{return Err(invalid("Invalid source album grant"));}
        let device_hash=Sha256::digest(device.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let tx=self.db.unchecked_transaction()?;
        let asset:Option<i64>=tx.query_row("SELECT a.id FROM assets a JOIN resources r ON r.asset_id=a.id WHERE a.hidden=0 AND r.sha256=?1 AND r.size=?2 AND r.kind='original'",params![sha,size as i64],|r|r.get(0)).optional()?;
        let Some(asset)=asset else{return Ok(0)};
        let mut added=0;
        for tag in tags{
            let name=name_checked(&tag.title)?;
            if tag.uuid.len()!=36 || !tag.uuid.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i){b==b'-'}else{b.is_ascii_hexdigit()}){return Err(invalid("Invalid source album UUID"));}
            let uuid=format!("apple-usb:{device_hash}:{}",tag.uuid.to_ascii_lowercase());
            let existing:Option<i64>=tx.query_row("SELECT id FROM albums WHERE uuid=?1",[&uuid],|r|r.get(0)).optional()?;
            let album=match existing{Some(id)=>id,None=>{
                let name_exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM albums WHERE name=?1 COLLATE NOCASE)",[name],|r|r.get(0))?;
                let chosen=if name_exists{
                    let short=Sha256::digest(uuid.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
                    let suffix=format!(" · iPhone {}",&short[..12]);
                    let prefix:String=name.chars().take(100-suffix.chars().count()).collect();
                    format!("{prefix}{suffix}")
                }else{name.to_owned()};
                // If even the deterministic spaced name collides, fail the album
                // transaction rather than merge distinct user collections.
                tx.query_row("INSERT INTO albums(uuid,name) VALUES(?1,?2) RETURNING id",params![uuid,chosen],|r|r.get(0))?
            }};
            added+=tx.execute("INSERT INTO album_members(album_id,asset_id) VALUES(?1,?2) ON CONFLICT(album_id,asset_id) DO NOTHING",params![album,asset])?;
            super::hierarchy::link(&tx,album,&device_hash,tag)?;
        }
        tx.commit()?;Ok(added)
    }

    /// Copy verified source membership additively, scoped by device, kind and
    /// stable source UUID. No names or membership are inferred by iPixly. The
    /// caller must supply tags from a visible, verified Apple original only.
    /// Existing local names, favorites, hidden flags and old albums are intact.
    pub fn link_apple_collections(&self,device:&str,sha:&str,size:u64,tags:&[AppleCollectionTag])->Result<usize,CatalogError>{
        use sha2::{Digest,Sha256};
        if tags.is_empty(){return Ok(0)}
        if tags.len()>1000||device.is_empty()||device.len()>128||device.chars().any(char::is_control)||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_hexdigit())||size==0||size>i64::MAX as u64{return Err(invalid("Invalid source collection grant"))}
        // Validate all input before any transaction, including unknown titles.
        for tag in tags {name_checked(&tag.title)?;if !valid_uuid(&tag.uuid){return Err(invalid("Invalid source collection UUID"))}}
        let device_hash=Sha256::digest(device.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let tx=self.db.unchecked_transaction()?;
        let asset:Option<i64>=tx.query_row("SELECT a.id FROM assets a JOIN resources r ON r.asset_id=a.id WHERE a.hidden=0 AND r.sha256=?1 AND r.size=?2 AND r.kind='original'",params![sha,size as i64],|r|r.get(0)).optional()?;
        let Some(asset)=asset else{return Ok(0)};
        let mut added=0;
        for tag in tags{
            let name=name_checked(&tag.title)?;
            let uuid=format!("apple-collection:{}:{device_hash}:{}",tag.kind.as_str(),tag.uuid.to_ascii_lowercase());
            let existing:Option<(i64,String)>=tx.query_row("SELECT id,name FROM albums WHERE uuid=?1",[&uuid],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let album=match existing{Some((id,old_name))=>{
                // The same verified source UUID now has a real name: promote a
                // previous placeholder, without dropping/recreating members or
                // overriding any already named/locally renamed collection.
                if tag.kind==AppleCollectionKind::Person&&unverified_person_name(&uuid,&old_name)&&name!=UNVERIFIED_PERSON_LABEL{
                    let name_exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM albums WHERE name=?1 COLLATE NOCASE AND id<>?2)",params![name,id],|r|r.get(0))?;
                    let chosen=if name_exists{collection_collision_name(name,&uuid)}else{name.to_owned()};
                    tx.execute("UPDATE albums SET name=?1 WHERE id=?2",params![chosen,id])?;
                }id
            },None=>{
                let name_exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM albums WHERE name=?1 COLLATE NOCASE)",[name],|r|r.get(0))?;
                let chosen=if name_exists{collection_collision_name(name,&uuid)}else{name.to_owned()};
                tx.query_row("INSERT INTO albums(uuid,name) VALUES(?1,?2) RETURNING id",params![uuid,chosen],|r|r.get(0))?
            }};
            added+=tx.execute("INSERT INTO album_members(album_id,asset_id) VALUES(?1,?2) ON CONFLICT(album_id,asset_id) DO NOTHING",params![album,asset])?;
        }
        tx.commit()?;Ok(added)
    }
    pub fn apple_collections(&self,kind:AppleCollectionKind)->Result<Vec<Album>,CatalogError>{
        Ok(self.albums()?.into_iter().filter(|a|a.apple_collection_kind()==Some(kind)).collect())
    }
    pub fn albums(&self) -> Result<Vec<Album>, CatalogError> {
        let mut stmt = self.db.prepare(
            "SELECT al.id, al.uuid, al.name, COUNT(a.id)
             FROM albums al LEFT JOIN album_members m ON m.album_id = al.id
             LEFT JOIN assets a ON a.id=m.asset_id AND a.hidden=0
                  AND EXISTS (SELECT 1 FROM resources r WHERE r.asset_id=a.id)
             GROUP BY al.id ORDER BY al.name COLLATE NOCASE, al.id"
        )?;
        let albums=stmt.query_map([], |r| Ok(Album {
            id:r.get(0)?, uuid:r.get(1)?, name:r.get(2)?, visible_members:r.get::<_,i64>(3)? as u64,
        }))?.collect::<Result<Vec<_>,_>>()?;
        Ok(albums)
    }
    /// Preserve virtual membership while excluding explicit quarantine IDs from visible counts.
    pub fn albums_excluding(&self, excluded:&std::collections::HashSet<i64>)->Result<Vec<Album>,CatalogError>{
        let mut albums=self.albums()?;
        if excluded.is_empty(){return Ok(albums)}
        let mut stmt=self.db.prepare("SELECT m.album_id,m.asset_id FROM album_members m JOIN assets a ON m.asset_id=a.id WHERE a.hidden=0 AND EXISTS(SELECT 1 FROM resources r WHERE r.asset_id=a.id)")?;
        let mut removals=std::collections::HashMap::<i64,u64>::new();
        let rows=stmt.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?;
        for row in rows{let (album,id)=row?;if excluded.contains(&id){*removals.entry(album).or_default()+=1}}
        for album in &mut albums{album.visible_members=album.visible_members.saturating_sub(removals.get(&album.id).copied().unwrap_or(0));}
        Ok(albums)
    }
    pub fn create_album(&self, name: &str) -> Result<i64, CatalogError> {
        let name = name_checked(name)?;
        Ok(self.db.query_row(
            "INSERT INTO albums(name) VALUES (?1) RETURNING id",
            [name], |r|r.get(0)
        )?)
    }
    pub fn rename_album(&self, id:i64, name:&str) -> Result<(),CatalogError>{
        let name=name_checked(name)?;
        if self.db.execute("UPDATE albums SET name=?2 WHERE id=?1",params![id,name])?!=1 {
            return Err(invalid("Альбом не найден"));
        }
        Ok(())
    }
    /// Remove the virtual album and its links only. No resource/file operation.
    pub fn delete_album(&self, id:i64)->Result<(),CatalogError>{
        if self.db.execute("DELETE FROM albums WHERE id=?1",[id])?!=1 {
            return Err(invalid("Альбом не найден"));
        }
        Ok(())
    }
    /// A batch is all-or-nothing; do not create links for hidden assets or
    /// assets whose original/resource has not yet been catalogued.
    pub fn add_album_assets(&self, album_id:i64, asset_ids:&[i64])->Result<usize,CatalogError> {
        if asset_ids.len()>5000 {return Err(invalid("Не более 5000 элементов за одно действие"));}
        let tx=self.db.unchecked_transaction()?;
        if tx.query_row("SELECT id FROM albums WHERE id=?1",[album_id],|r|r.get::<_,i64>(0)).optional()?.is_none(){
            return Err(invalid("Альбом не найден"));
        }
        let mut added=0;
        {
            let mut exists=tx.prepare(
                "SELECT 1 FROM assets a WHERE a.id=?1 AND a.hidden=0 AND EXISTS(SELECT 1 FROM resources r WHERE r.asset_id=a.id)"
            )?;
            let mut insert=tx.prepare(
                "INSERT INTO album_members(album_id,asset_id) VALUES(?1,?2) ON CONFLICT(album_id,asset_id) DO NOTHING"
            )?;
            for id in asset_ids {
                if exists.query_row([id],|r|r.get::<_,i64>(0)).optional()?.is_none(){
                    return Err(invalid("Элемент не найден, скрыт или не импортирован"));
                }
                added += insert.execute(params![album_id,id])?;
            }
        }
        tx.commit()?;
        Ok(added)
    }
    pub fn remove_album_assets(&self, album_id:i64, asset_ids:&[i64])->Result<usize,CatalogError>{
        if asset_ids.len()>5000 {return Err(invalid("Не более 5000 элементов за одно действие"));}
        let tx=self.db.unchecked_transaction()?;
        if tx.query_row("SELECT id FROM albums WHERE id=?1",[album_id],|r|r.get::<_,i64>(0)).optional()?.is_none(){
            return Err(invalid("Альбом не найден"));
        }
        let mut removed=0;
        {
            let mut stmt=tx.prepare("DELETE FROM album_members WHERE album_id=?1 AND asset_id=?2")?;
            for id in asset_ids {removed+=stmt.execute(params![album_id,id])?;}
        }
        tx.commit()?;
        Ok(removed)
    }
    /// Real catalogue rows, but hidden assets remain hidden in local albums.
    pub fn album_items(&self, album_id:i64)->Result<Vec<LibraryItem>,CatalogError>{
        if self.db.query_row("SELECT id FROM albums WHERE id=?1",[album_id],|r|r.get::<_,i64>(0)).optional()?.is_none(){
            return Err(invalid("Альбом не найден"));
        }
        let mut stmt=self.db.prepare(
            "SELECT a.id,a.asset_uuid,a.kind,a.favorite,a.hidden,a.deleted_in_source,
             a.taken_at_utc,r.kind,r.rel_path,r.size,r.sha256,a.date_source,a.tz_offset_minutes,r.imported_at
             FROM album_members m JOIN assets a ON m.asset_id=a.id
             JOIN resources r ON r.asset_id=a.id
             WHERE m.album_id=?1 AND a.hidden=0
             ORDER BY a.taken_at_utc DESC,a.id DESC,r.id"
        )?;
        let rows=stmt.query_map([album_id],|r| Ok(LibraryItem{
            asset_id:r.get(0)?,asset_uuid:r.get(1)?,kind:r.get(2)?,
            favorite:r.get::<_,i64>(3)?!=0,hidden:r.get::<_,i64>(4)?!=0,
            deleted_in_source:r.get::<_,i64>(5)?!=0,taken_at_utc:r.get(6)?,
            resource_kind:r.get(7)?,rel_path:r.get(8)?,size:r.get::<_,i64>(9)? as u64,sha256:r.get(10)?,date_source:r.get(11)?,tz_offset_minutes:r.get(12)?,imported_at:r.get(13)?,
        }))?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ResourceKind, SCHEMA_V1, SCHEMA_VERSION};
    use rusqlite::Connection;
    fn asset(cat:&Catalog, id:&str)->i64 {
        let device=cat.device("folder","synthetic",None).unwrap();
        let asset=cat.upsert_asset(device,id,"photo",Some("2026-12-20T01:02:03Z"),None,false,false,false).unwrap();
        cat.record_resource(asset,ResourceKind::Original,&format!("{id}.jpg"),1,&format!("hash-{id}")).unwrap();
        asset
    }
    #[test]
    fn v1_catalog_migrates_atomically_and_preserves_asset_ids() {
        let dir=tempfile::tempdir().unwrap();
        let p=dir.path().join("catalog.db");
        {
            let db=Connection::open(&p).unwrap();
            db.execute_batch(SCHEMA_V1).unwrap();
            db.pragma_update(None,"user_version",1).unwrap();
            db.execute("INSERT INTO devices(id,source,source_device_id) VALUES (7,'folder','x')",[]).unwrap();
            db.execute("INSERT INTO assets(id,device_id,asset_uuid,kind) VALUES (42,7,'x','photo')",[]).unwrap();
            db.execute("INSERT INTO resources(id,asset_id,kind,rel_path,size,sha256) VALUES (35,42,'original','x.jpg',1,'h')",[]).unwrap();
        }
        let cat=Catalog::open(&p).unwrap();
        assert_eq!(cat.library().unwrap()[0].asset_id,42);
        assert_eq!(cat.all_resources().unwrap()[0].id,35);
        let album=cat.create_album("Семья").unwrap();
        cat.add_album_assets(album,&[42]).unwrap();
        let uuid=cat.albums().unwrap()[0].uuid.clone();
        drop(cat);
        let reopened=Catalog::open(&p).unwrap();
        assert_eq!(reopened.albums().unwrap()[0].uuid,uuid);
        assert_eq!(reopened.album_items(album).unwrap()[0].asset_id,42);
        assert_eq!(reopened.db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION);
    }
    #[test]
    fn virtual_albums_do_not_duplicate_or_delete_originals() {
        let dir=tempfile::tempdir().unwrap();
        let p=dir.path().join("catalog.db");
        let cat=Catalog::open(&p).unwrap();
        let a=asset(&cat,"a");
        let original=dir.path().join("a.jpg");
        std::fs::write(&original,b"synthetic").unwrap();
        let first=cat.create_album("Семья").unwrap();
        let second=cat.create_album("Путешествие").unwrap();
        assert_eq!(cat.add_album_assets(first,&[a,a]).unwrap(),1);
        assert_eq!(cat.add_album_assets(second,&[a]).unwrap(),1);
        assert_eq!(cat.all_resources().unwrap().len(),1);
        cat.rename_album(first,"Новый альбом").unwrap();
        assert_eq!(cat.remove_album_assets(first,&[a]).unwrap(),1);
        assert!(cat.album_items(first).unwrap().is_empty());
        cat.delete_album(second).unwrap();
        assert_eq!(cat.all_resources().unwrap().len(),1);
        assert_eq!(std::fs::read(original).unwrap(),b"synthetic");
        assert!(cat.album_items(second).is_err());
    }
    #[test]
    fn hidden_and_missing_ids_cannot_enter_album_and_batch_rolls_back() {
        let dir=tempfile::tempdir().unwrap();
        let cat=Catalog::open(&dir.path().join("catalog.db")).unwrap();
        let a=asset(&cat,"a");
        let b=asset(&cat,"b");
        cat.set_hidden(b,true).unwrap();
        let album=cat.create_album("Тест").unwrap();
        assert!(cat.add_album_assets(album,&[a,b]).is_err());
        assert!(cat.album_items(album).unwrap().is_empty());
        assert!(cat.add_album_assets(album,&[a,9999]).is_err());
        assert!(cat.album_items(album).unwrap().is_empty());
        cat.add_album_assets(album,&[a]).unwrap();
        cat.set_hidden(a,true).unwrap();
        assert_eq!(cat.albums().unwrap()[0].visible_members,0);
        assert!(cat.album_items(album).unwrap().is_empty());
        cat.set_hidden(a,false).unwrap();
        assert_eq!(cat.albums().unwrap()[0].visible_members,1);
    }
    #[test]
    fn live_photo_counts_once_and_keeps_both_resources(){
        let dir=tempfile::tempdir().unwrap();
        let cat=Catalog::open(&dir.path().join("catalog.db")).unwrap();
        let d=cat.device("apple_usb","synthetic",None).unwrap();
        let a=cat.upsert_asset(d,"lp","live_photo",None,None,false,false,false).unwrap();
        cat.record_resource(a,ResourceKind::Original,"lp.heic",1,"one").unwrap();
        cat.record_resource(a,ResourceKind::LiveVideo,"lp.mov",2,"two").unwrap();
        let album=cat.create_album("Live").unwrap();
        cat.add_album_assets(album,&[a]).unwrap();
        assert_eq!(cat.albums().unwrap()[0].visible_members,1);
        assert_eq!(cat.album_items(album).unwrap().len(),2);
    }
    #[test]
    fn imported_apple_memberships_are_additive_and_never_duplicate_originals() {
        use crate::apple_metadata::AppleAlbumTag;
        let dir=tempfile::tempdir().unwrap();let cat=Catalog::open(&dir.path().join("catalog.db")).unwrap();
        let d=cat.device("apple_usb","synthetic",None).unwrap();let a=cat.upsert_asset(d,"source","photo",None,None,false,false,false).unwrap();
        let sha="a".repeat(64);cat.record_resource(a,ResourceKind::Original,"imported/source.jpg",42,&sha).unwrap();
        let local=cat.create_album("Family").unwrap();
        let tags=vec![AppleAlbumTag{uuid:"11111111-1111-1111-1111-111111111111".into(),title:"Family".into(),folders:None},AppleAlbumTag{uuid:"22222222-2222-2222-2222-222222222222".into(),title:"Travel".into(),folders:None}];
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,43,&tags).unwrap(),0);
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,42,&tags).unwrap(),2);
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,42,&tags).unwrap(),0);
        let albums=cat.albums().unwrap();assert_eq!(albums.len(),3);assert!(cat.album_items(local).unwrap().is_empty());
        let copied=albums.iter().find(|x|x.name=="Travel").unwrap();assert_eq!(cat.album_items(copied.id).unwrap()[0].asset_id,a);
        cat.rename_album(copied.id,"My trip").unwrap();assert_eq!(cat.link_apple_user_albums("phone-1",&sha,42,&tags).unwrap(),0);
        assert!(cat.albums().unwrap().iter().any(|x|x.name=="My trip"));assert_eq!(cat.all_resources().unwrap().len(),1);
        cat.set_hidden(a,true).unwrap();assert_eq!(cat.link_apple_user_albums("phone-2",&sha,42,&tags).unwrap(),0);
        assert_eq!(cat.albums().unwrap().len(),3);
    }

    #[test]
    fn names_are_validated_and_duplicates_rejected() {
        let dir=tempfile::tempdir().unwrap();
        let cat=Catalog::open(&dir.path().join("catalog.db")).unwrap();
        let id=cat.create_album(" Vacation ").unwrap();
        assert_eq!(cat.albums().unwrap()[0].name,"Vacation");
        assert!(cat.create_album("vacation").is_err());
        assert!(cat.create_album("").is_err());
        assert!(cat.create_album("a\nb").is_err());
        assert!(cat.rename_album(id,&"x".repeat(101)).is_err());
        assert_eq!(cat.albums().unwrap()[0].name,"Vacation");
    }
    #[test]
    fn typed_apple_collections_preserve_existing_identities_and_flags(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("catalog.db");let cat=Catalog::open(&path).unwrap();
        let d=cat.device("apple_usb","synthetic",None).unwrap();let a=cat.upsert_asset(d,"source","photo",None,None,true,false,false).unwrap();
        let sha="a".repeat(64);cat.record_resource(a,ResourceKind::Original,"imported/source.jpg",42,&sha).unwrap();
        let local=cat.create_album("Same name").unwrap();
        let tags=[AppleCollectionKind::Person,AppleCollectionKind::Place,AppleCollectionKind::Memory].map(|kind|AppleCollectionTag{kind,uuid:"11111111-1111-1111-1111-111111111111".into(),title:"Same name".into()});
        assert_eq!(cat.link_apple_collections("phone-1",&sha,43,&tags).unwrap(),0);
        assert_eq!(cat.link_apple_collections("phone-1",&sha,42,&tags).unwrap(),3);
        assert_eq!(cat.link_apple_collections("phone-1",&sha,42,&tags).unwrap(),0);
        assert_eq!(cat.link_apple_collections("phone-2",&sha,42,&tags[..1]).unwrap(),1);
        let people=cat.apple_collections(AppleCollectionKind::Person).unwrap();assert_eq!(people.len(),2);
        assert_eq!(cat.apple_collections(AppleCollectionKind::Place).unwrap().len(),1);
        assert_eq!(cat.apple_collections(AppleCollectionKind::Memory).unwrap().len(),1);
        assert_eq!(cat.albums().unwrap().len(),5);assert!(cat.album_items(local).unwrap().is_empty());
        let person=people[0].id;cat.rename_album(person,"Locally renamed").unwrap();
        assert_eq!(cat.link_apple_collections("phone-1",&sha,42,&tags).unwrap(),0);
        assert!(cat.apple_collections(AppleCollectionKind::Person).unwrap().iter().any(|a|a.name=="Locally renamed"));
        assert!(cat.album_items(person).unwrap()[0].favorite);
        let bad=AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"unsafe".into(),title:"Bad".into()};
        assert!(cat.link_apple_collections("phone-3",&sha,42,&[tags[0].clone(),bad]).is_err());assert_eq!(cat.albums().unwrap().len(),5);
        cat.set_hidden(a,true).unwrap();assert!(cat.album_items(person).unwrap().is_empty());assert_eq!(cat.link_apple_collections("phone-3",&sha,42,&tags).unwrap(),0);
        drop(cat);let cat=Catalog::open(&path).unwrap();assert_eq!(cat.albums().unwrap().len(),5);assert_eq!(cat.all_resources().unwrap().len(),1);
        cat.set_hidden(a,false).unwrap();assert_eq!(cat.album_items(person).unwrap()[0].asset_id,a);
    }
    #[test]
    fn unnamed_person_placeholders_are_review_only_and_can_gain_a_verified_name(){
        let dir=tempfile::tempdir().unwrap();let cat=Catalog::open(&dir.path().join("catalog.db")).unwrap();
        let d=cat.device("apple_usb","synthetic",None).unwrap();let a=cat.upsert_asset(d,"source","photo",None,None,true,false,false).unwrap();let sha="a".repeat(64);cat.record_resource(a,ResourceKind::Original,"imported/source.jpg",42,&sha).unwrap();
        let local=cat.create_album(UNVERIFIED_PERSON_LABEL).unwrap();
        let mut tags=[AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"11111111-1111-1111-1111-111111111111".into(),title:UNVERIFIED_PERSON_LABEL.into()},AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"22222222-2222-2222-2222-222222222222".into(),title:"Группа без имени (настоящее название)".into()}];
        assert_eq!(cat.link_apple_collections("phone",&sha,42,&tags).unwrap(),2);let albums=cat.albums().unwrap();let review=albums.iter().find(|x|x.unverified_apple_person()).unwrap();let review_id=review.id;
        assert!(review.name.contains(" · iPhone "));assert_eq!(albums.iter().filter(|x|x.unverified_apple_person()).count(),1);assert!(!albums.iter().find(|x|x.id==local).unwrap().unverified_apple_person());assert!(cat.album_items(review_id).unwrap()[0].favorite);
        tags[0].title="Synthetic named".into();assert_eq!(cat.link_apple_collections("phone",&sha,42,&tags).unwrap(),0);
        let renamed=cat.albums().unwrap().into_iter().find(|x|x.id==review_id).unwrap();assert_eq!(renamed.name,"Synthetic named");assert!(!renamed.unverified_apple_person());assert_eq!(cat.album_items(review_id).unwrap()[0].asset_id,a);
        tags[0].title=UNVERIFIED_PERSON_LABEL.into();cat.link_apple_collections("phone",&sha,42,&tags).unwrap();assert_eq!(cat.albums().unwrap().into_iter().find(|x|x.id==review_id).unwrap().name,"Synthetic named");
        // A plain placeholder with no name collision is also review-only.
        let plain=Album{id:99,uuid:renamed.uuid.clone(),name:UNVERIFIED_PERSON_LABEL.into(),visible_members:1};assert!(plain.unverified_apple_person());
    }
    #[test]
    fn apple_album_folder_snapshot_is_virtual_scoped_and_preserves_flags(){
        use crate::apple_metadata::{AppleAlbumTag,AppleFolderTag};
        let d=tempfile::tempdir().unwrap();let path=d.path().join("catalog.db");let cat=Catalog::open(&path).unwrap();
        let dev=cat.device("apple_usb","synthetic",None).unwrap();let a=cat.upsert_asset(dev,"source","photo",None,None,true,false,false).unwrap();let sha="a".repeat(64);cat.record_resource(a,ResourceKind::Original,"imported/source.jpg",42,&sha).unwrap();
        let local=cat.create_album("Local").unwrap();cat.add_album_assets(local,&[a]).unwrap();
        cat.db.execute_batch("DROP TABLE apple_album_folders;DROP TABLE apple_album_hierarchy;PRAGMA user_version=6;").unwrap();drop(cat);let cat=Catalog::open(&path).unwrap();
        let mut tag=AppleAlbumTag{uuid:"11111111-1111-1111-1111-111111111111".into(),title:"Trip".into(),folders:Some(vec![AppleFolderTag{uuid:"22222222-2222-2222-2222-222222222222".into(),title:"Travel".into()}])};
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,43,&[tag.clone()]).unwrap(),0);assert!(cat.list_apple_album_hierarchy().unwrap().is_empty());
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap(),1);assert_eq!(cat.link_apple_user_albums("phone-2",&sha,42,&[tag.clone()]).unwrap(),1);
        let trees=cat.list_apple_album_hierarchy().unwrap();assert_eq!(trees.len(),2);assert_ne!(trees[0].source_scope,trees[1].source_scope);assert_eq!(trees[0].folders[0].title,"Travel");
        let first=trees[0].album_id;cat.rename_album(first,"Local name").unwrap();tag.folders=Some(vec![]);assert_eq!(cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap(),0);assert_eq!(cat.list_apple_album_hierarchy().unwrap()[0].folders[0].title,"Travel");
        assert!(cat.album_items(first).unwrap()[0].favorite);assert_eq!(cat.album_items(local).unwrap()[0].asset_id,a);cat.set_hidden(a,true).unwrap();assert!(cat.list_apple_album_hierarchy().unwrap().is_empty());
        drop(cat);let cat=Catalog::open(&path).unwrap();cat.set_hidden(a,false).unwrap();assert_eq!(cat.list_apple_album_hierarchy().unwrap().len(),2);assert_eq!(cat.all_resources().unwrap().len(),1);
    }
}
