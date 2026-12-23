//! Source-confirmed *virtual* album folder chains. Existing files, local album
//! names/order and memberships are not moved or overwritten by this metadata.
use super::{Catalog,CatalogError};
use rusqlite::{params,OptionalExtension,Transaction};
use std::collections::{BTreeMap,BTreeSet};

pub(super) const SCHEMA_V7:&str=r#"
CREATE TABLE apple_album_hierarchy (
    album_id INTEGER PRIMARY KEY REFERENCES albums(id) ON DELETE CASCADE,
    source_scope TEXT NOT NULL CHECK(length(source_scope)=64),
    folder_count INTEGER NOT NULL CHECK(folder_count BETWEEN 0 AND 32)
);
CREATE TABLE apple_album_folders (
    album_id INTEGER NOT NULL REFERENCES apple_album_hierarchy(album_id) ON DELETE CASCADE,
    depth INTEGER NOT NULL CHECK(depth BETWEEN 0 AND 31),
    folder_uuid TEXT NOT NULL CHECK(length(folder_uuid)=36),
    title TEXT NOT NULL CHECK(length(trim(title)) BETWEEN 1 AND 100),
    PRIMARY KEY(album_id,depth), UNIQUE(album_id,folder_uuid)
);
"#;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AppleAlbumFolder {pub uuid:String,pub title:String}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AppleAlbumHierarchy {pub album_id:i64,pub source_scope:String,pub folders:Vec<AppleAlbumFolder>}
fn uuid_valid(s:&str)->bool{s.len()==36&&s.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i){b==b'-'}else{b.is_ascii_hexdigit()})}
fn title_valid(s:&str)->bool{!s.trim().is_empty()&&s.chars().count()<=100&&!s.chars().any(char::is_control)}
fn invalid()->CatalogError{CatalogError::Sql(rusqlite::Error::InvalidParameterName("Invalid Apple album folder grant".into()))}

/// Invoked only inside the same transaction that links the exact visible
/// verified original to its source-scoped user album. None means unsupported.
/// First complete source snapshot wins; later local rename or uncertain source
/// changes do not move anything or overwrite the previously accepted chain.
pub(super) fn link(tx:&Transaction<'_>,album_id:i64,scope:&str,tag:&crate::apple_metadata::AppleAlbumTag)->Result<(),CatalogError>{
    let Some(folders)=&tag.folders else{return Ok(())};
    if folders.len()>32||scope.len()!=64||!scope.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err(invalid())}
    let mut seen=BTreeSet::from([tag.uuid.to_ascii_lowercase()]);
    for f in folders{if !uuid_valid(&f.uuid)||!title_valid(&f.title)||!seen.insert(f.uuid.to_ascii_lowercase()){return Err(invalid())}}
    if tx.query_row("SELECT album_id FROM apple_album_hierarchy WHERE album_id=?1",[album_id],|r|r.get::<_,i64>(0)).optional()?.is_some(){return Ok(())}
    tx.execute("INSERT INTO apple_album_hierarchy(album_id,source_scope,folder_count) VALUES(?1,?2,?3)",params![album_id,scope,folders.len() as i64])?;
    for (depth,f) in folders.iter().enumerate(){tx.execute("INSERT INTO apple_album_folders(album_id,depth,folder_uuid,title) VALUES(?1,?2,?3,?4)",params![album_id,depth as i64,f.uuid.to_ascii_lowercase(),f.title])?;}
    Ok(())
}
impl Catalog{
    /// Only source user albums with currently visible original members. Known
    /// top-level albums have an empty folder list; no row means unknown.
    /// Group by (source_scope,folder UUID), never by folder title. If two stored
    /// snapshots contradict a folder's title/parent chain, both are withheld
    /// from hierarchy presentation and remain ordinary usable albums.
    pub fn list_apple_album_hierarchy(&self)->Result<Vec<AppleAlbumHierarchy>,CatalogError>{
        let mut q=self.db.prepare("SELECT h.album_id,h.source_scope,h.folder_count FROM apple_album_hierarchy h JOIN albums al ON al.id=h.album_id WHERE al.uuid LIKE 'apple-usb:%' AND EXISTS(SELECT 1 FROM album_members m JOIN assets a ON a.id=m.asset_id JOIN resources r ON r.asset_id=a.id AND r.kind='original' WHERE m.album_id=h.album_id AND a.hidden=0) ORDER BY h.album_id")?;
        let heads=q.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))?.collect::<Result<Vec<_>,_>>()?;
        let mut stmt=self.db.prepare("SELECT depth,folder_uuid,title FROM apple_album_folders WHERE album_id=?1 ORDER BY depth")?;
        let mut out=Vec::new();let mut identities=BTreeMap::<(String,String),(Vec<String>,String)>::new();let mut conflicts=BTreeSet::new();
        for (album_id,source_scope,count) in heads{
            let rows=stmt.query_map([album_id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?.collect::<Result<Vec<_>,_>>()?;
            if count<0||count>32||rows.len()!=count as usize||!rows.iter().enumerate().all(|(i,(d,u,t))|*d==i as i64&&uuid_valid(u)&&title_valid(t)){continue}
            let mut folders=Vec::new();let mut parents=Vec::new();let mut seen=BTreeSet::new();
            if rows.iter().any(|(_,uuid,_)|!seen.insert(uuid.clone())){continue}
            for (_,uuid,title) in rows{
                let key=(source_scope.clone(),uuid.clone());let identity=(parents.clone(),title.clone());
                if let Some(old)=identities.get(&key){if old!=&identity{conflicts.insert(key);}}else{identities.insert(key,identity);}
                parents.push(uuid.clone());folders.push(AppleAlbumFolder{uuid,title});
            }
            out.push(AppleAlbumHierarchy{album_id,source_scope,folders});
        }
        out.retain(|h|!h.folders.iter().any(|f|conflicts.contains(&(h.source_scope.clone(),f.uuid.clone()))));
        Ok(out)
    }
}
