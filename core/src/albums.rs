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
pub struct AppleCollectionTag {pub kind:AppleCollectionKind,pub uuid:String,pub title:String,pub key_photo:Option<ApplePersonKeyPhoto>}
/// The exact stored key asset and optional Apple-authored JPEG derivative; no faceprints.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ApplePersonKeyPhoto {pub source_asset_uuid:String,pub is_this_photo:bool,pub apple_crop:Option<crate::apple_face_crop::AppleFaceCrop>}
fn valid_uuid(uuid:&str)->bool{uuid.len()==36&&uuid.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i){b==b'-'}else{b.is_ascii_hexdigit()})}
/// Reserved label emitted by our source adapter for a key-face-backed group
/// whose Apple display name is absent. A stored cluster is not evidence of
/// native People-screen visibility. Legacy catalogs preserve only this label.
pub const UNVERIFIED_PERSON_LABEL:&str="Группа без имени";
/// Local experimental neutral title for an Apple graph-promoted unnamed person.
pub(crate) const GRAPH_VERIFIED_UNNAMED_LABEL:&str="Без имени";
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
fn graph_unnamed_person_name(uuid:&str,name:&str)->bool{
    cfg!(feature="experimental-apple-graph-verified-people")&&(name==GRAPH_VERIFIED_UNNAMED_LABEL||name==collection_collision_name(GRAPH_VERIFIED_UNNAMED_LABEL,uuid))
}
impl Album {
    /// Catalog names remain unique, but show the neutral source label without
    /// an internal collision suffix for this local candidate only.
    pub fn apple_graph_unnamed_display_name(&self)->Option<&'static str>{
        (self.apple_collection_kind()==Some(AppleCollectionKind::Person)&&graph_unnamed_person_name(&self.uuid,&self.name)).then_some(GRAPH_VERIFIED_UNNAMED_LABEL)
    }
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

pub(super) const SCHEMA_V8:&str=r#"
CREATE TABLE apple_person_key_photos (
    album_id INTEGER PRIMARY KEY REFERENCES albums(id) ON DELETE CASCADE,
    source_asset_uuid TEXT NOT NULL CHECK(length(source_asset_uuid)=36),
    asset_id INTEGER REFERENCES assets(id) ON DELETE SET NULL
);
"#;

pub(super) const SCHEMA_V11:&str=r#"
CREATE TABLE apple_person_face_crops(
    album_id INTEGER PRIMARY KEY REFERENCES albums(id) ON DELETE CASCADE,
    source_asset_uuid TEXT NOT NULL CHECK(length(source_asset_uuid)=36),
    crop_sha TEXT NOT NULL CHECK(length(crop_sha)=64),
    jpeg BLOB NOT NULL CHECK(typeof(jpeg)='blob' AND length(jpeg) BETWEEN 32 AND 131072)
);
"#;
pub(super) const SCHEMA_V9:&str=r#"
CREATE TABLE apple_album_source_fields (
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    source_scope TEXT NOT NULL CHECK(length(source_scope)=64 AND source_scope NOT GLOB '*[^0-9a-f]*'),
    source_column TEXT NOT NULL CHECK(source_column IN ('ZCUSTOMSORTKEY','ZCUSTOMSORTASCENDING','ZISPINNED')),
    raw_value INTEGER CHECK(raw_value IS NULL OR typeof(raw_value)='integer'),
    changed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY(album_id,source_column)
);
"#;

/// Last accepted typed raw value, not the meaning of an Apple UI setting.
/// A row with raw_value=None records an explicit source NULL; absent row is
/// never equated to false, manual sort, or any default.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AppleAlbumFieldObservation{
    pub source_column:String,
    pub raw_value:Option<i64>,
    pub changed_at:String,
}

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
            for (column,raw) in tag.source_fields.observations(){
                let Some(raw)=raw else{continue};
                // Same value does no update, even during thousands of member
                // imports. changed_at is local first/change time, not the
                // source timestamp or last scan. A different scope is refused.
                tx.execute("INSERT INTO apple_album_source_fields(album_id,source_scope,source_column,raw_value)
                    VALUES(?1,?2,?3,?4) ON CONFLICT(album_id,source_column) DO UPDATE
                    SET raw_value=excluded.raw_value,changed_at=CURRENT_TIMESTAMP
                    WHERE apple_album_source_fields.source_scope=excluded.source_scope
                    AND apple_album_source_fields.raw_value IS NOT excluded.raw_value",
                    params![album,device_hash,column,raw.value()])?;
            }
        }
        tx.commit()?;Ok(added)
    }

    /// Developer-facing source observations only. No runtime UI or ordering
    /// logic interprets these raw codes. Recheck source scope and album UUID.
    pub fn apple_album_source_fields(&self,album_id:i64)->Result<Vec<AppleAlbumFieldObservation>,CatalogError>{
        let mut q=self.db.prepare("SELECT s.source_column,s.raw_value,s.changed_at
            FROM apple_album_source_fields s JOIN albums a ON a.id=s.album_id
            WHERE s.album_id=?1 AND substr(a.uuid,1,75)='apple-usb:'||s.source_scope||':'
            ORDER BY s.source_column")?;
        let rows=q.query_map([album_id],|r|Ok(AppleAlbumFieldObservation{source_column:r.get(0)?,raw_value:r.get(1)?,changed_at:r.get(2)?}))?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }

    /// Copy verified source membership additively, scoped by device, kind and
    /// stable source UUID. No names or membership are inferred by iPixly. The
    /// caller must supply tags from a visible, verified Apple original only.
    /// Existing local names, favorites, hidden flags and old albums are intact.
    pub fn link_apple_collections(&self,device:&str,sha:&str,size:u64,tags:&[AppleCollectionTag])->Result<usize,CatalogError>{
        if tags.is_empty(){return Ok(0)}
        if tags.len()>1000||device.is_empty()||device.len()>128||device.chars().any(char::is_control)||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_hexdigit())||size==0||size>i64::MAX as u64{return Err(invalid("Invalid source collection grant"))}
        // Validate all input before any transaction, including unknown titles.
        for tag in tags {name_checked(&tag.title)?;if !valid_uuid(&tag.uuid){return Err(invalid("Invalid source collection UUID"))}if tag.key_photo.as_ref().is_some_and(|k|tag.kind!=AppleCollectionKind::Person||!valid_uuid(&k.source_asset_uuid)){return Err(invalid("Invalid Apple person key-photo grant"))}}
        let tx=self.db.unchecked_transaction()?;
        let asset:Option<(i64,String)>=tx.query_row("SELECT a.id,a.kind FROM assets a JOIN resources r ON r.asset_id=a.id WHERE a.hidden=0 AND r.sha256=?1 AND r.size=?2 AND r.kind='original'",params![sha,size as i64],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((asset,asset_kind))=asset else{return Ok(0)};
        self.link_apple_collections_to_asset(tx,device,asset,&asset_kind,tags)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn link_cloud_mapped_person_collections(&self,device:&str,r:&crate::cloud_reconciliation::ingestion::Record,tags:&[AppleCollectionTag])->Result<usize,CatalogError>{
        let Some(uid)=r.uuid.as_deref()else{return Ok(0)};
        self.link_exact_cloud_people(device,uid,r,tags)
    }
    /// A prior cloud-only receipt remains in its own provenance namespace.
    /// The caller validates the current phone roster, role, source generation,
    /// owner, completed queue receipt and retained original under writer lock.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn link_exact_cloud_people(&self,device:&str,uid:&str,r:&crate::cloud_reconciliation::ingestion::Record,tags:&[AppleCollectionTag])->Result<usize,CatalogError>{
        use crate::cloud_reconciliation::ingestion::ReceiptDisposition;
        let (source,origin)=match r.uuid.as_deref(){
            Some(id) if id==uid=>(crate::apple_archive_bindings::APPLE_SOURCE,device),
            None=>("icloud_native",r.scope_key.as_str()),
            _=>return Ok(0),
        };
        if r.disposition!=ReceiptDisposition::PublishedOriginal||!valid_uuid(uid)||self.cloud_alias_prior(r)?!=Some(true)
            ||tags.is_empty()||tags.len()>1000||device.is_empty()||device.len()>128||device.chars().any(char::is_control){return Ok(0)}
        for tag in tags{name_checked(&tag.title)?;if tag.kind!=AppleCollectionKind::Person||!valid_uuid(&tag.uuid)||tag.key_photo.as_ref().is_some_and(|k|!valid_uuid(&k.source_asset_uuid)||k.is_this_photo!=(k.source_asset_uuid.eq_ignore_ascii_case(uid))){return Err(invalid("Invalid exact cloud person grant"))}}
        let tx=self.db.unchecked_transaction()?;
        let asset:Option<i64>=tx.query_row("SELECT a.id FROM cloud_ingested_role c JOIN resources x ON x.id=c.resource_id JOIN assets a ON a.id=x.asset_id JOIN devices d ON d.id=a.device_id
            WHERE c.role_key=?1 AND c.scope_key=?2 AND c.source_version=?3 AND c.disposition='published_original' AND d.source=?4 AND d.source_device_id=?5
            AND a.asset_uuid='cloud-role-'||c.role_key AND a.kind='photo' AND a.hidden=0 AND a.deleted_in_source=0 AND x.kind='original' AND x.sha256=c.sha AND x.size=c.size AND x.rel_path=c.rel_path",
            params![r.role_key,r.scope_key,r.source_version,source,origin],|row|row.get(0)).optional()?;
        let Some(asset)=asset else{return Ok(0)};
        self.link_apple_collections_to_asset(tx,device,asset,"photo",tags)
    }
    fn link_apple_collections_to_asset(&self,tx:rusqlite::Transaction<'_>,device:&str,asset:i64,asset_kind:&str,tags:&[AppleCollectionTag])->Result<usize,CatalogError>{
        use sha2::{Digest,Sha256};
        let device_hash=Sha256::digest(device.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let mut added=0;
        for tag in tags{
            let name=name_checked(&tag.title)?;
            let uuid=format!("apple-collection:{}:{device_hash}:{}",tag.kind.as_str(),tag.uuid.to_ascii_lowercase());
            let existing:Option<(i64,String)>=tx.query_row("SELECT id,name FROM albums WHERE uuid=?1",[&uuid],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let album=match existing{Some((id,old_name))=>{
                // The same verified source UUID now has a real name: promote a
                // previous placeholder, without dropping/recreating members or
                // overriding any already named/locally renamed collection.
                if tag.kind==AppleCollectionKind::Person&&name!=UNVERIFIED_PERSON_LABEL&&(unverified_person_name(&uuid,&old_name)||(graph_unnamed_person_name(&uuid,&old_name)&&name!=GRAPH_VERIFIED_UNNAMED_LABEL)){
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
            if let Some(key)=&tag.key_photo{
                let key_uuid=key.source_asset_uuid.to_ascii_lowercase();
                let local_asset=(key.is_this_photo&&asset_kind=="photo").then_some(asset);
                // A newer proven different key invalidates the old local cover,
                // but cannot invent a new cover until that exact original arrives.
                tx.execute("INSERT INTO apple_person_key_photos(album_id,source_asset_uuid,asset_id) VALUES(?1,?2,?3)
                    ON CONFLICT(album_id) DO UPDATE SET asset_id=CASE
                    WHEN excluded.asset_id IS NOT NULL THEN excluded.asset_id
                    WHEN apple_person_key_photos.source_asset_uuid=excluded.source_asset_uuid THEN apple_person_key_photos.asset_id
                    ELSE NULL END, source_asset_uuid=excluded.source_asset_uuid",params![album,key_uuid,local_asset])?;
                if tag.kind==AppleCollectionKind::Person && name!=UNVERIFIED_PERSON_LABEL{
                    if let Some(c)=&key.apple_crop{
                        tx.execute("INSERT INTO apple_person_face_crops(album_id,source_asset_uuid,crop_sha,jpeg) VALUES(?1,?2,?3,?4)
                           ON CONFLICT(album_id) DO UPDATE SET source_asset_uuid=excluded.source_asset_uuid,crop_sha=excluded.crop_sha,jpeg=excluded.jpeg
                           WHERE apple_person_face_crops.source_asset_uuid!=excluded.source_asset_uuid OR apple_person_face_crops.crop_sha!=excluded.crop_sha",
                           params![album,key_uuid,c.sha(),c.jpeg()])?;
                    }else{tx.execute("DELETE FROM apple_person_face_crops WHERE album_id=?1",[album])?;}
                }
            }else if tag.kind==AppleCollectionKind::Person{
                tx.execute("DELETE FROM apple_person_face_crops WHERE album_id=?1",[album])?;
            }
        }
        tx.commit()?;Ok(added)
    }
    /// Albums with an Apple key-photo observation, even if the exact
    /// original is not currently available. Expose no source identifiers.
    pub fn apple_person_observed_keys(&self) -> Result<std::collections::HashSet<i64>, CatalogError> {
        let mut query = self.db.prepare("SELECT album_id FROM apple_person_key_photos")?;
        let keys = query.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
        Ok(keys)
    }

    /// Only locally catalogued visible original members with a proven key
    /// photo. Quarantine/missing-file checks remain at the active archive view.
    pub fn apple_person_key_photo_ids(&self)->Result<std::collections::HashMap<i64,i64>,CatalogError>{
        let mut q=self.db.prepare("SELECT k.album_id,k.asset_id FROM apple_person_key_photos k
            JOIN album_members m ON m.album_id=k.album_id AND m.asset_id=k.asset_id
            JOIN assets a ON a.id=k.asset_id AND a.hidden=0 AND a.kind='photo'
            WHERE EXISTS(SELECT 1 FROM resources r WHERE r.asset_id=a.id AND r.kind='original')")?;
        let rows=q.query_map([],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<Result<_,_>>()?;
        Ok(rows)
    }
    /// Current exact Apple-authored derivative for an already existing local
    /// group. Existing imports are not re-read or decoded.
    pub fn apple_face_crop_refs(&self)->Result<Vec<(i64,String,Option<i64>)>,CatalogError>{
        let mut q=self.db.prepare("SELECT c.album_id,c.crop_sha,k.asset_id FROM apple_person_face_crops c
            JOIN apple_person_key_photos k ON k.album_id=c.album_id AND k.source_asset_uuid=c.source_asset_uuid
            WHERE (k.asset_id IS NULL OR EXISTS(SELECT 1 FROM assets a WHERE a.id=k.asset_id AND a.hidden=0 AND a.kind='photo'
              AND EXISTS(SELECT 1 FROM resources r WHERE r.asset_id=a.id AND r.kind='original')))
            AND EXISTS(SELECT 1 FROM album_members m JOIN assets a ON a.id=m.asset_id WHERE m.album_id=c.album_id AND a.hidden=0)")?;
        let rows=q.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;Ok(rows)
    }
    pub fn apple_face_crop(&self,album:i64,sha:&str)->Result<Option<crate::apple_face_crop::AppleFaceCrop>,CatalogError>{
        let jpeg=self.db.query_row("SELECT jpeg FROM apple_person_face_crops WHERE album_id=?1 AND crop_sha=?2 AND length(jpeg)<=131072",params![album,sha],|r|r.get::<_,Vec<u8>>(0)).optional()?;
        Ok(jpeg.and_then(crate::apple_face_crop::AppleFaceCrop::new).filter(|v|v.sha()==sha))
    }
    /// Coherent source snapshot reconciles only this enrolled device's prior
    /// People, dropping stale derivatives no longer in the exact visible graph.
    /// No new group or original is created from the crop itself.
    pub fn reconcile_apple_face_crops(&self,device:&str,observed:&[(String,String,crate::apple_face_crop::AppleFaceCrop)])->Result<(),CatalogError>{
        let keys=observed.iter().map(|(person,key,_)|(person.clone(),Some(key.clone()))).collect::<Vec<_>>();
        self.reconcile_apple_person_representatives(device,&keys,observed)
    }
    /// Reconcile exact current source keys independently of JPEG availability.
    /// Missing key observation means unknown: preserve an existing verified key.
    /// A changed known UUID or explicit source-confirmed no-key invalidates the
    /// old cover without changing any member, favorite or original.
    pub fn reconcile_apple_person_representatives(&self,device:&str,keys:&[(String,Option<String>)],observed:&[(String,String,crate::apple_face_crop::AppleFaceCrop)])->Result<(),CatalogError>{
        use sha2::{Digest,Sha256};
        if device.is_empty()||device.len()>128||device.chars().any(char::is_control)||observed.len()>128||observed.iter().any(|(p,a,_)|!valid_uuid(p)||!valid_uuid(a)){return Err(invalid("Invalid face crop snapshot"))}
        if keys.len()>100_000{return Err(invalid("Too many source key observations"))}
        let mut key_map=std::collections::BTreeMap::new();
        for (person,key) in keys{
            if !valid_uuid(person)||person!=&person.to_ascii_lowercase()||key.as_ref().is_some_and(|k|!valid_uuid(k)||k!=&k.to_ascii_lowercase())||key_map.insert(person.as_str(),key.as_deref()).is_some(){return Err(invalid("Invalid person key snapshot"))}
        }
        let mut crop_map=std::collections::BTreeMap::new();
        for (person,key,crop) in observed{
            if key_map.get(person.as_str()).copied()!=Some(Some(key.as_str()))||crop_map.insert(person.as_str(),(key,crop)).is_some(){return Err(invalid("Conflicting face crop snapshot"))}
        }
        let scope=Sha256::digest(device.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let prefix=format!("apple-collection:person:{scope}:");
        let tx=self.db.unchecked_transaction()?;
        let known={
            let mut q=tx.prepare("SELECT a.id,a.uuid,a.name,EXISTS(SELECT 1 FROM album_members m JOIN assets b ON b.id=m.asset_id WHERE m.album_id=a.id AND b.hidden=0) FROM albums a WHERE substr(a.uuid,1,?1)=?2")?;
            let rows=q.query_map(params![prefix.len() as i64,prefix],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,bool>(3)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (album,uuid,name,visible) in known{
            if !visible||unverified_person_name(&uuid,&name){tx.execute("DELETE FROM apple_person_face_crops WHERE album_id=?1",[album])?;continue}
            let Some(person)=uuid.strip_prefix(&prefix)else{continue};
            match key_map.get(person).copied(){
                Some(None)=>{
                    tx.execute("DELETE FROM apple_person_face_crops WHERE album_id=?1",[album])?;
                    tx.execute("DELETE FROM apple_person_key_photos WHERE album_id=?1",[album])?;
                    continue
                },
                Some(Some(key))=>{
                    // Preserve a local key only when Apple's selected UUID is unchanged.
                    tx.execute("INSERT INTO apple_person_key_photos(album_id,source_asset_uuid,asset_id) VALUES(?1,?2,NULL)
                        ON CONFLICT(album_id) DO UPDATE SET asset_id=CASE WHEN source_asset_uuid=excluded.source_asset_uuid THEN asset_id ELSE NULL END,
                        source_asset_uuid=excluded.source_asset_uuid",params![album,key])?;
                },
                None=>{} // Unknown/unsupported/partial is not evidence of key removal.
            }
            let Some((key,crop))=crop_map.get(person).copied()else{
                tx.execute("DELETE FROM apple_person_face_crops WHERE album_id=?1",[album])?;continue
            };
            tx.execute("INSERT INTO apple_person_face_crops(album_id,source_asset_uuid,crop_sha,jpeg) VALUES(?1,?2,?3,?4)
                ON CONFLICT(album_id) DO UPDATE SET source_asset_uuid=excluded.source_asset_uuid,crop_sha=excluded.crop_sha,jpeg=excluded.jpeg
                WHERE apple_person_face_crops.source_asset_uuid!=excluded.source_asset_uuid OR apple_person_face_crops.crop_sha!=excluded.crop_sha",
                params![album,key,crop.sha(),crop.jpeg()])?;
        }
        tx.commit()?;Ok(())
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
             COALESCE(a.taken_at_utc,ccd.capture_utc),r.kind,r.rel_path,r.size,r.sha256,CASE WHEN ccd.resource_id IS NOT NULL THEN 'icloud_asset_date' ELSE a.date_source END,a.tz_offset_minutes,r.imported_at,e.local_iso,e.utc_offset_minutes,e.source
             FROM album_members m JOIN assets a ON m.asset_id=a.id
             JOIN resources r ON r.asset_id=a.id LEFT JOIN embedded_capture_dates e ON e.resource_id=r.id AND e.asset_id=r.asset_id AND e.source_sha=r.sha256 AND e.source_size=r.size
                 AND a.date_source IS NOT 'apple_capture' AND r.kind='original'
                 AND NOT EXISTS(SELECT 1 FROM resources z WHERE z.asset_id=r.asset_id AND z.kind='live_video')
                 AND NOT EXISTS(SELECT 1 FROM live_identity z WHERE z.resource_id=r.id AND z.source_sha=r.sha256 AND z.role IS NOT NULL)
                 LEFT JOIN cloud_capture_dates ccd ON ccd.resource_id=r.id AND ccd.asset_id=r.asset_id AND ccd.source_sha=r.sha256 AND ccd.source_size=r.size AND r.kind='original' AND a.taken_at_utc IS NULL
             WHERE m.album_id=?1 AND a.hidden=0
             ORDER BY COALESCE(e.local_iso,a.taken_at_utc,ccd.capture_utc) DESC,a.id DESC,r.id"
        )?;
        let rows=stmt.query_map([album_id],|r| Ok(LibraryItem{
            asset_id:r.get(0)?,asset_uuid:r.get(1)?,kind:r.get(2)?,
            favorite:r.get::<_,i64>(3)?!=0,hidden:r.get::<_,i64>(4)?!=0,
            deleted_in_source:r.get::<_,i64>(5)?!=0,taken_at_utc:r.get(6)?,
            resource_kind:r.get(7)?,rel_path:r.get(8)?,size:r.get::<_,i64>(9)? as u64,sha256:r.get(10)?,date_source:r.get(11)?,tz_offset_minutes:r.get(12)?,imported_at:r.get(13)?,embedded_original_local:r.get(14)?,embedded_original_offset_minutes:r.get(15)?,embedded_original_source:r.get(16)?,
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
        let tags=vec![AppleAlbumTag{uuid:"11111111-1111-1111-1111-111111111111".into(),title:"Family".into(),folders:None,source_fields:Default::default()},AppleAlbumTag{uuid:"22222222-2222-2222-2222-222222222222".into(),title:"Travel".into(),folders:None,source_fields:Default::default()}];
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
        let tags=[AppleCollectionKind::Person,AppleCollectionKind::Place,AppleCollectionKind::Memory].map(|kind|AppleCollectionTag{kind,uuid:"11111111-1111-1111-1111-111111111111".into(),title:"Same name".into(),key_photo:None});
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
        let bad=AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"unsafe".into(),title:"Bad".into(),key_photo:None};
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
        let mut tags=[AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"11111111-1111-1111-1111-111111111111".into(),title:UNVERIFIED_PERSON_LABEL.into(),key_photo:None},AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"22222222-2222-2222-2222-222222222222".into(),title:"Группа без имени (настоящее название)".into(),key_photo:None}];
        assert_eq!(cat.link_apple_collections("phone",&sha,42,&tags).unwrap(),2);let albums=cat.albums().unwrap();let review=albums.iter().find(|x|x.unverified_apple_person()).unwrap();let review_id=review.id;
        assert!(review.name.contains(" · iPhone "));assert_eq!(albums.iter().filter(|x|x.unverified_apple_person()).count(),1);assert!(!albums.iter().find(|x|x.id==local).unwrap().unverified_apple_person());assert!(cat.album_items(review_id).unwrap()[0].favorite);
        tags[0].title="Synthetic named".into();assert_eq!(cat.link_apple_collections("phone",&sha,42,&tags).unwrap(),0);
        let renamed=cat.albums().unwrap().into_iter().find(|x|x.id==review_id).unwrap();assert_eq!(renamed.name,"Synthetic named");assert!(!renamed.unverified_apple_person());assert_eq!(cat.album_items(review_id).unwrap()[0].asset_id,a);
        tags[0].title=UNVERIFIED_PERSON_LABEL.into();cat.link_apple_collections("phone",&sha,42,&tags).unwrap();assert_eq!(cat.albums().unwrap().into_iter().find(|x|x.id==review_id).unwrap().name,"Synthetic named");
        // A plain placeholder with no name collision is also review-only.
        let plain=Album{id:99,uuid:renamed.uuid.clone(),name:UNVERIFIED_PERSON_LABEL.into(),visible_members:1};assert!(plain.unverified_apple_person());
    }
    #[cfg(feature="experimental-apple-graph-verified-people")]
    #[test]
    fn graph_unnamed_candidate_preserves_source_scope_identity_and_neutral_label(){
        let dir=tempfile::tempdir().unwrap();let cat=Catalog::open(&dir.path().join("catalog.db")).unwrap();
        let device=cat.device("apple_usb","synthetic",None).unwrap();let a=cat.upsert_asset(device,"source","photo",None,None,false,false,false).unwrap();let sha="c".repeat(64);cat.record_resource(a,ResourceKind::Original,"imported/source.jpg",42,&sha).unwrap();
        let local=cat.create_album(GRAPH_VERIFIED_UNNAMED_LABEL).unwrap();
        let mut tag=AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"11111111-1111-1111-1111-111111111111".into(),title:UNVERIFIED_PERSON_LABEL.into(),key_photo:None};
        assert_eq!(cat.link_apple_collections("phone",&sha,42,&[tag.clone()]).unwrap(),1);
        let prior=cat.apple_collections(AppleCollectionKind::Person).unwrap().pop().unwrap();assert!(prior.unverified_apple_person());
        tag.title=GRAPH_VERIFIED_UNNAMED_LABEL.into();assert_eq!(cat.link_apple_collections("phone",&sha,42,&[tag.clone()]).unwrap(),0);
        let promoted=cat.apple_collections(AppleCollectionKind::Person).unwrap().pop().unwrap();assert_eq!(prior.id,promoted.id);assert_eq!(prior.uuid,promoted.uuid);assert!(!promoted.unverified_apple_person());assert_eq!(promoted.apple_graph_unnamed_display_name(),Some(GRAPH_VERIFIED_UNNAMED_LABEL));assert!(promoted.name.contains(" · iPhone "));assert!(cat.apple_person_key_photo_ids().unwrap().is_empty());
        assert_eq!(cat.albums().unwrap().iter().find(|x|x.id==local).unwrap().apple_graph_unnamed_display_name(),None);
        // Additive catalog does not claim source deletion or demotion reconciliation.
        tag.title=UNVERIFIED_PERSON_LABEL.into();assert_eq!(cat.link_apple_collections("phone",&sha,42,&[tag.clone()]).unwrap(),0);assert_eq!(cat.apple_collections(AppleCollectionKind::Person).unwrap().pop().unwrap().id,promoted.id);
        tag.title="Synthetic later name".into();assert_eq!(cat.link_apple_collections("phone",&sha,42,&[tag]).unwrap(),0);let named=cat.apple_collections(AppleCollectionKind::Person).unwrap().pop().unwrap();assert_eq!(named.id,prior.id);assert_eq!(named.name,"Synthetic later name");assert_eq!(named.apple_graph_unnamed_display_name(),None);assert_eq!(cat.album_items(named.id).unwrap()[0].asset_id,a);
    }
    #[test]
    fn apple_face_crop_exact_revision_scope_and_hidden_reconciliation(){
        let d=tempfile::tempdir().unwrap();let path=d.path().join("catalog.db");let c=Catalog::open(&path).unwrap();
        let dev=c.device("apple_usb","synthetic",None).unwrap();let a=c.upsert_asset(dev,"a","photo",None,None,false,false,false).unwrap();
        let sha="a".repeat(64);c.record_resource(a,ResourceKind::Original,"imported/a.jpg",12,&sha).unwrap();
        let person="11111111-1111-1111-1111-111111111111";let key="22222222-2222-2222-2222-222222222222";let next="33333333-3333-3333-3333-333333333333";
        let crop=crate::apple_face_crop::AppleFaceCrop::new(include_bytes!("../tests/synthetic_face_crop.jpg").to_vec()).unwrap();
        let mut tag=AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:person.into(),title:"Synthetic".into(),key_photo:Some(ApplePersonKeyPhoto{source_asset_uuid:key.into(),is_this_photo:true,apple_crop:None})};
        // Simulate a genuine V10 scratch catalog, preserving all album identity.
        c.link_apple_collections("phone",&sha,12,&[tag.clone()]).unwrap();let album=c.apple_collections(AppleCollectionKind::Person).unwrap()[0].id;
        c.db.execute_batch("DROP TABLE cloud_capture_dates;DROP TABLE apple_person_face_crops;PRAGMA user_version=10;").unwrap();drop(c);
        let c=Catalog::open(&path).unwrap();assert_eq!(c.album_items(album).unwrap()[0].asset_id,a);assert!(c.apple_face_crop_refs().unwrap().is_empty());
        tag.key_photo.as_mut().unwrap().apple_crop=Some(crop.clone());c.link_apple_collections("phone",&sha,12,&[tag.clone()]).unwrap();
        assert_eq!(c.apple_face_crop_refs().unwrap(),vec![(album,crop.sha().into(),Some(a))]);
        assert_eq!(c.apple_face_crop(album,crop.sha()).unwrap().unwrap(),crop);
        c.set_hidden(a,true).unwrap();assert!(c.apple_face_crop_refs().unwrap().is_empty());c.set_hidden(a,false).unwrap();
        c.reconcile_apple_face_crops("other",&[]).unwrap();assert_eq!(c.apple_face_crop_refs().unwrap().len(),1);
        c.reconcile_apple_face_crops("phone",&[(person.into(),next.into(),crop.clone())]).unwrap();
        assert_eq!(c.apple_face_crop_refs().unwrap(),vec![(album,crop.sha().into(),None)]);
        assert!(c.apple_person_key_photo_ids().unwrap().is_empty());
        c.reconcile_apple_face_crops("phone",&[]).unwrap();assert!(c.apple_face_crop_refs().unwrap().is_empty());
        assert_eq!(c.album_items(album).unwrap()[0].asset_id,a);
    }
    #[test]
    fn late_person_member_and_key_reconcile_independently_in_two_archives(){
        let root=tempfile::tempdir().unwrap();
        let a=Catalog::open(&root.path().join("first.db")).unwrap();
        let b=Catalog::open(&root.path().join("second.db")).unwrap();
        let phone_a="fixture-phone-alpha";let phone_b="fixture-phone-beta";
        let person="18c515be-9c80-4b11-a01a-df321e504f6d";
        let old_key="c16f9e2b-b1ca-4d5b-8f32-442b96b406a1";
        let new_key="4b197fe3-b116-4aac-9a4f-2ce31817742c";
        let sha="a".repeat(64);let key_sha="b".repeat(64);
        let source_keys=vec![(person.to_owned(),Some(old_key.to_owned()))];
        let crop=crate::apple_face_crop::AppleFaceCrop::new(include_bytes!("../tests/synthetic_face_crop.jpg").to_vec()).unwrap();
        let source_crops=vec![(person.to_owned(),old_key.to_owned(),crop.clone())];
        // No original from this exact group yet: source metadata alone cannot create a card.
        a.reconcile_apple_person_representatives(phone_a,&source_keys,&source_crops).unwrap();
        assert!(a.apple_collections(AppleCollectionKind::Person).unwrap().is_empty());
        let make=|cat:&Catalog,phone:&str,name:&str,hash:&str|{
            let dev=cat.device("apple_usb",phone,None).unwrap();
            let id=cat.upsert_asset(dev,name,"photo",None,None,false,false,false).unwrap();
            cat.record_resource(id,ResourceKind::Original,&format!("imported/{name}.jpg"),42,hash).unwrap();
            id
        };
        let mut tag=AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:person.into(),title:"Synthetic late".into(),key_photo:Some(ApplePersonKeyPhoto{source_asset_uuid:old_key.into(),is_this_photo:true,apple_crop:Some(crop.clone())})};
        // Other phone has identical source fixture UUID and original SHA in its
        // independent archive. It must not influence the first archive's state.
        let b_asset=make(&b,phone_b,"other",&sha);
        b.link_apple_collections(phone_b,&sha,42,&[tag.clone()]).unwrap();
        let b_album=b.apple_collections(AppleCollectionKind::Person).unwrap().pop().unwrap();
        assert_eq!(b.apple_person_key_photo_ids().unwrap().get(&b_album.id),Some(&b_asset));
        let a_member=make(&a,phone_a,"late-member",&sha);
        tag.key_photo.as_mut().unwrap().is_this_photo=false;
        tag.key_photo.as_mut().unwrap().apple_crop=None;
        a.link_apple_collections(phone_a,&sha,42,&[tag.clone()]).unwrap();
        let a_album=a.apple_collections(AppleCollectionKind::Person).unwrap().pop().unwrap();
        assert_ne!(a_album.uuid,b_album.uuid);
        assert_eq!(a.album_items(a_album.id).unwrap()[0].asset_id,a_member);
        assert!(a.apple_person_key_photo_ids().unwrap().is_empty());
        a.reconcile_apple_person_representatives(phone_a,&source_keys,&source_crops).unwrap();
        assert_eq!(a.apple_face_crop_refs().unwrap(),vec![(a_album.id,crop.sha().into(),None)]);
        let a_key=make(&a,phone_a,"late-key",&key_sha);
        tag.key_photo.as_mut().unwrap().is_this_photo=true;
        a.link_apple_collections(phone_a,&key_sha,42,&[tag.clone()]).unwrap();
        assert_eq!(a.apple_person_key_photo_ids().unwrap().get(&a_album.id),Some(&a_key));
        // Missing/unsupported observation does not invalidate the exact key.
        a.reconcile_apple_person_representatives(phone_a,&[],&[]).unwrap();
        assert_eq!(a.apple_person_key_photo_ids().unwrap().get(&a_album.id),Some(&a_key));
        a.reconcile_apple_person_representatives(phone_b,&[(person.into(),None)],&[]).unwrap();
        assert_eq!(a.apple_person_key_photo_ids().unwrap().get(&a_album.id),Some(&a_key));
        // A known changed key with no JPEG must invalidate the old displayed key.
        a.reconcile_apple_person_representatives(phone_a,&[(person.into(),Some(new_key.into()))],&[]).unwrap();
        assert!(a.apple_person_key_photo_ids().unwrap().is_empty());
        assert_eq!(a.album_items(a_album.id).unwrap().len(),2);
        // The exact previous selection can later return; explicit absence then clears.
        a.link_apple_collections(phone_a,&key_sha,42,&[tag.clone()]).unwrap();
        assert_eq!(a.apple_person_key_photo_ids().unwrap().get(&a_album.id),Some(&a_key));
        assert!(a.reconcile_apple_person_representatives(phone_a,&[(person.into(),None)],&source_crops).is_err());
        assert_eq!(a.apple_person_key_photo_ids().unwrap().get(&a_album.id),Some(&a_key));
        a.reconcile_apple_person_representatives(phone_a,&[(person.into(),None)],&[]).unwrap();
        assert!(a.apple_person_key_photo_ids().unwrap().is_empty());
        assert_eq!(a.album_items(a_album.id).unwrap().len(),2);
        assert_eq!(a.all_resources().unwrap().len(),2);
        assert_eq!(b.apple_person_key_photo_ids().unwrap().get(&b_album.id),Some(&b_asset));
        assert_eq!(b.apple_face_crop_refs().unwrap(),vec![(b_album.id,crop.sha().into(),Some(b_asset))]);
        assert_eq!(b.all_resources().unwrap().len(),1);
    }
    #[test]
    fn person_key_photo_survives_migration_and_exact_import_without_false_cover(){
        let d=tempfile::tempdir().unwrap();let path=d.path().join("catalog.db");let cat=Catalog::open(&path).unwrap();
        let dev=cat.device("apple_usb","synthetic",None).unwrap();
        let a=cat.upsert_asset(dev,"a","photo",None,None,true,false,false).unwrap();
        let b=cat.upsert_asset(dev,"b","photo",None,None,false,false,false).unwrap();
        let sha_a="a".repeat(64);let sha_b="b".repeat(64);
        cat.record_resource(a,ResourceKind::Original,"imported/a.jpg",42,&sha_a).unwrap();
        cat.record_resource(b,ResourceKind::Original,"imported/b.jpg",43,&sha_b).unwrap();
        let mut tag=AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"11111111-1111-1111-1111-111111111111".into(),title:"Synthetic person".into(),key_photo:None};
        cat.link_apple_collections("phone",&sha_a,42,&[tag.clone()]).unwrap();let album=cat.apple_collections(AppleCollectionKind::Person).unwrap()[0].id;
        cat.db.execute_batch("DROP TABLE cloud_capture_dates;DROP TABLE apple_person_face_crops;DROP TABLE embedded_capture_dates;DROP TABLE apple_album_source_fields;DROP TABLE apple_person_key_photos;PRAGMA user_version=7;").unwrap();drop(cat);
        let cat=Catalog::open(&path).unwrap();
        assert_eq!(cat.album_items(album).unwrap()[0].asset_id,a);assert!(cat.album_items(album).unwrap()[0].favorite);
        assert!(cat.apple_person_key_photo_ids().unwrap().is_empty());
        let key1="22222222-2222-2222-2222-222222222222";let key2="33333333-3333-3333-3333-333333333333";
        tag.key_photo=Some(ApplePersonKeyPhoto{source_asset_uuid:key1.into(),is_this_photo:false,apple_crop:None});
        cat.link_apple_collections("phone",&sha_b,43,&[tag.clone()]).unwrap();
        assert!(cat.apple_person_key_photo_ids().unwrap().is_empty());
        tag.key_photo.as_mut().unwrap().is_this_photo=true;
        assert_eq!(cat.link_apple_collections("phone",&sha_a,41,&[tag.clone()]).unwrap(),0);
        assert!(cat.apple_person_key_photo_ids().unwrap().is_empty());
        cat.link_apple_collections("phone",&sha_a,42,&[tag.clone()]).unwrap();
        assert_eq!(cat.apple_person_key_photo_ids().unwrap().get(&album),Some(&a));
        tag.key_photo.as_mut().unwrap().is_this_photo=false;cat.link_apple_collections("phone",&sha_b,43,&[tag.clone()]).unwrap();
        assert_eq!(cat.apple_person_key_photo_ids().unwrap().get(&album),Some(&a));
        tag.key_photo.as_mut().unwrap().source_asset_uuid=key2.into();cat.link_apple_collections("phone",&sha_a,42,&[tag.clone()]).unwrap();
        assert!(cat.apple_person_key_photo_ids().unwrap().is_empty()); // changed but not yet imported
        assert!(cat.apple_person_observed_keys().unwrap().contains(&album));
        tag.key_photo.as_mut().unwrap().is_this_photo=true;cat.link_apple_collections("phone",&sha_b,43,&[tag.clone()]).unwrap();
        assert_eq!(cat.apple_person_key_photo_ids().unwrap().get(&album),Some(&b));
        cat.link_apple_collections("other-phone",&sha_a,42,&[tag.clone()]).unwrap();assert_eq!(cat.apple_person_key_photo_ids().unwrap().len(),2);
        cat.set_hidden(b,true).unwrap();assert!(!cat.apple_person_key_photo_ids().unwrap().contains_key(&album));
        cat.set_hidden(b,false).unwrap();drop(cat);let cat=Catalog::open(&path).unwrap();
        assert_eq!(cat.apple_person_key_photo_ids().unwrap().get(&album),Some(&b));
        assert_eq!(cat.album_items(album).unwrap().len(),2);assert_eq!(cat.all_resources().unwrap().len(),2);
    }
    #[test]
    fn source_album_v9_migration_collision_leaves_v8_version_and_membership_untouched(){
        let d=tempfile::tempdir().unwrap();let p=d.path().join("catalog.db");let cat=Catalog::open(&p).unwrap();
        let a=asset(&cat,"known");let album=cat.create_album("Known").unwrap();cat.add_album_assets(album,&[a]).unwrap();
        // Simulate a malformed V8 scratch DB: V9 name already exists with a
        // contradictory schema. Migration must not overwrite or advance.
        cat.db.execute_batch("DROP TABLE cloud_capture_dates;DROP TABLE apple_person_face_crops;DROP TABLE embedded_capture_dates;DROP TABLE apple_album_source_fields;CREATE TABLE apple_album_source_fields(unexpected TEXT);PRAGMA user_version=8;").unwrap();drop(cat);
        assert!(Catalog::open(&p).is_err());
        let db=Connection::open(&p).unwrap();
        assert_eq!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),8);
        assert_eq!(db.query_row("SELECT asset_id FROM album_members WHERE album_id=?1",[album],|r|r.get::<_,i64>(0)).unwrap(),a);
        assert_eq!(db.query_row("SELECT name FROM pragma_table_info('apple_album_source_fields')",[],|r|r.get::<_,String>(0)).unwrap(),"unexpected");
    }
    #[test]
    fn source_album_fields_v8_to_v9_preserve_identity_and_exact_observations(){
        use crate::apple_metadata::{AppleAlbumTag,AppleFolderTag,AppleAlbumRawValue::{Integer,Null},AppleAlbumSourceFields};
        let d=tempfile::tempdir().unwrap();let path=d.path().join("catalog.db");let cat=Catalog::open(&path).unwrap();
        let dev=cat.device("apple_usb","synthetic",None).unwrap();let a=cat.upsert_asset(dev,"asset","photo",None,None,true,false,false).unwrap();
        let sha="a".repeat(64);cat.record_resource(a,ResourceKind::Original,"imported/a.jpg",42,&sha).unwrap();
        let local=cat.create_album("Local").unwrap();cat.add_album_assets(local,&[a]).unwrap();
        let mut tag=AppleAlbumTag{uuid:"11111111-1111-1111-1111-111111111111".into(),title:"Trip".into(),
            folders:Some(vec![AppleFolderTag{uuid:"22222222-2222-2222-2222-222222222222".into(),title:"Folder".into()}]),source_fields:Default::default()};
        cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap();
        let album=cat.albums().unwrap().into_iter().find(|v|v.name=="Trip").unwrap().id;
        cat.rename_album(album,"Locally renamed").unwrap();
        cat.db.execute_batch("DROP TABLE cloud_capture_dates;DROP TABLE apple_person_face_crops;DROP TABLE embedded_capture_dates;DROP TABLE apple_album_source_fields;PRAGMA user_version=8;").unwrap();
        drop(cat);
        let cat=Catalog::open(&path).unwrap();
        assert_eq!(cat.db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION);
        assert!(cat.apple_album_source_fields(album).unwrap().is_empty());
        assert_eq!(cat.album_items(album).unwrap()[0].asset_id,a);assert!(cat.album_items(album).unwrap()[0].favorite);
        assert_eq!(cat.list_apple_album_hierarchy().unwrap()[0].folders[0].title,"Folder");
        assert_eq!(cat.album_items(local).unwrap()[0].asset_id,a);
        tag.source_fields=AppleAlbumSourceFields{custom_sort_key:Some(Integer(93)),custom_sort_ascending:Some(Null),is_pinned:Some(Integer(1))};
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,43,&[tag.clone()]).unwrap(),0);
        assert!(cat.apple_album_source_fields(album).unwrap().is_empty()); // wrong size
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap(),0); // existing verified member
        let saved=|cat:&Catalog,id| cat.apple_album_source_fields(id).unwrap().into_iter().map(|r|(r.source_column,r.raw_value)).collect::<std::collections::BTreeMap<_,_>>();
        let first=saved(&cat,album);
        assert_eq!(first["ZCUSTOMSORTKEY"],Some(93));assert_eq!(first["ZCUSTOMSORTASCENDING"],None);assert_eq!(first["ZISPINNED"],Some(1));
        // Repeated identical member must not update the field's local change time.
        cat.db.execute("UPDATE apple_album_source_fields SET changed_at='2000-01-01' WHERE album_id=?1",[album]).unwrap();
        cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap();
        assert!(cat.apple_album_source_fields(album).unwrap().iter().all(|r|r.changed_at=="2000-01-01"));
        // Missing direction field is not an observation; explicit NULL is.
        tag.source_fields=AppleAlbumSourceFields{custom_sort_key:Some(Null),custom_sort_ascending:None,is_pinned:Some(Integer(0))};
        cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap();
        let update=saved(&cat,album);
        assert_eq!(update["ZCUSTOMSORTKEY"],None);assert_eq!(update["ZCUSTOMSORTASCENDING"],None);assert_eq!(update["ZISPINNED"],Some(0));
        assert_eq!(cat.apple_album_source_fields(album).unwrap().iter().find(|r|r.source_column=="ZCUSTOMSORTASCENDING").unwrap().changed_at,"2000-01-01");
        cat.link_apple_user_albums("phone-2",&sha,42,&[tag.clone()]).unwrap();
        let other=cat.albums().unwrap().into_iter().find(|v|v.id!=local&&v.id!=album).unwrap().id;
        assert!(!saved(&cat,other).contains_key("ZCUSTOMSORTASCENDING"));
        assert!(saved(&cat,local).is_empty());
        cat.set_hidden(a,true).unwrap();tag.source_fields.is_pinned=Some(Integer(1));
        cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap();
        assert_eq!(saved(&cat,album)["ZISPINNED"],Some(0));cat.set_hidden(a,false).unwrap();
        // Invalid folder grant must roll back any new membership/source fields.
        let mut bad=tag.clone();bad.uuid="33333333-3333-3333-3333-333333333333".into();bad.folders=Some(vec![AppleFolderTag{uuid:"bad".into(),title:"Bad".into()}]);
        assert!(cat.link_apple_user_albums("phone-1",&sha,42,&[bad]).is_err());assert_eq!(cat.albums().unwrap().len(),3);
        assert_eq!(cat.all_resources().unwrap().len(),1);
        drop(cat);let cat=Catalog::open(&path).unwrap();
        assert_eq!(saved(&cat,album),update);assert!(cat.albums().unwrap().iter().any(|v|v.id==album&&v.name=="Locally renamed"));
        cat.delete_album(other).unwrap();assert!(cat.apple_album_source_fields(other).unwrap().is_empty());
    }
    #[test]
    fn apple_album_folder_snapshot_is_virtual_scoped_and_preserves_flags(){
        use crate::apple_metadata::{AppleAlbumTag,AppleFolderTag};
        let d=tempfile::tempdir().unwrap();let path=d.path().join("catalog.db");let cat=Catalog::open(&path).unwrap();
        let dev=cat.device("apple_usb","synthetic",None).unwrap();let a=cat.upsert_asset(dev,"source","photo",None,None,true,false,false).unwrap();let sha="a".repeat(64);cat.record_resource(a,ResourceKind::Original,"imported/source.jpg",42,&sha).unwrap();
        let local=cat.create_album("Local").unwrap();cat.add_album_assets(local,&[a]).unwrap();
        cat.db.execute_batch("DROP TABLE cloud_capture_dates;DROP TABLE apple_person_face_crops;DROP TABLE embedded_capture_dates;DROP TABLE apple_album_source_fields;DROP TABLE apple_person_key_photos;DROP TABLE apple_album_folders;DROP TABLE apple_album_hierarchy;PRAGMA user_version=6;").unwrap();drop(cat);let cat=Catalog::open(&path).unwrap();
        let mut tag=AppleAlbumTag{uuid:"11111111-1111-1111-1111-111111111111".into(),title:"Trip".into(),folders:Some(vec![AppleFolderTag{uuid:"22222222-2222-2222-2222-222222222222".into(),title:"Travel".into()}]),source_fields:Default::default()};
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,43,&[tag.clone()]).unwrap(),0);assert!(cat.list_apple_album_hierarchy().unwrap().is_empty());
        assert_eq!(cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap(),1);assert_eq!(cat.link_apple_user_albums("phone-2",&sha,42,&[tag.clone()]).unwrap(),1);
        let trees=cat.list_apple_album_hierarchy().unwrap();assert_eq!(trees.len(),2);assert_ne!(trees[0].source_scope,trees[1].source_scope);assert_eq!(trees[0].folders[0].title,"Travel");
        let first=trees[0].album_id;cat.rename_album(first,"Local name").unwrap();tag.folders=Some(vec![]);assert_eq!(cat.link_apple_user_albums("phone-1",&sha,42,&[tag.clone()]).unwrap(),0);assert_eq!(cat.list_apple_album_hierarchy().unwrap()[0].folders[0].title,"Travel");
        assert!(cat.album_items(first).unwrap()[0].favorite);assert_eq!(cat.album_items(local).unwrap()[0].asset_id,a);cat.set_hidden(a,true).unwrap();assert!(cat.list_apple_album_hierarchy().unwrap().is_empty());
        drop(cat);let cat=Catalog::open(&path).unwrap();cat.set_hidden(a,false).unwrap();assert_eq!(cat.list_apple_album_hierarchy().unwrap().len(),2);assert_eq!(cat.all_resources().unwrap().len(),1);
    }
}
