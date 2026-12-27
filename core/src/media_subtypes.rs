//! Durable source-authored Apple media-type tags. No filename, dimensions,
//! frame-rate or model inference. Only verified original import grants enter.
use super::{Catalog,CatalogError};
use rusqlite::{params,OptionalExtension};
use sha2::{Digest,Sha256};
use std::collections::BTreeSet;

pub(super) const SCHEMA_V6:&str=r#"
CREATE TABLE apple_media_subtypes (
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    resource_sha TEXT NOT NULL CHECK(length(resource_sha)=64),
    resource_size INTEGER NOT NULL CHECK(resource_size>0),
    source_device_hash TEXT NOT NULL CHECK(length(source_device_hash)=64),
    kind TEXT NOT NULL CHECK(kind IN ('panorama','screenshot','front_camera','portrait_depth','slow_motion','time_lapse','screen_recording','live_photo','raw')),
    PRIMARY KEY(asset_id,resource_sha,source_device_hash,kind)
);
"#;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AppleMediaSubtypeItem{pub asset_id:i64,pub kind:String}
fn valid_kind(kind:&str)->bool{matches!(kind,"panorama"|"screenshot"|"front_camera"|"portrait_depth"|"slow_motion"|"time_lapse"|"screen_recording"|"live_photo"|"raw")}
fn invalid()->CatalogError{CatalogError::Sql(rusqlite::Error::InvalidParameterName("Invalid Apple media subtype grant".into()))}

impl Catalog {
    /// Caller must decode these tags from a coherent, supported Apple DB and
    /// verify exact primary original bytes (SHA and size). Locally inferred
    /// types never use this API. Additive per device and original; repeated
    /// grants do not mutate source statements or local album/favorite flags.
    pub fn link_apple_media_subtypes(&self,device:&str,sha:&str,size:u64,tags:&[&str])->Result<usize,CatalogError>{
        if tags.is_empty(){return Ok(0)}
        if tags.len()>32||device.is_empty()||device.len()>128||device.chars().any(char::is_control)||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))||size==0||size>i64::MAX as u64||!tags.iter().all(|t|valid_kind(t)){return Err(invalid())}
        let tags=tags.iter().copied().collect::<BTreeSet<_>>();
        let provenance=Sha256::digest(device.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let tx=self.db.unchecked_transaction()?;
        let asset:Option<i64>=tx.query_row("SELECT a.id FROM assets a JOIN resources r ON r.asset_id=a.id WHERE a.hidden=0 AND r.kind='original' AND r.sha256=?1 AND r.size=?2",params![sha,size as i64],|r|r.get(0)).optional()?;
        let Some(asset_id)=asset else{return Ok(0)};
        let mut added=0;
        for kind in tags{
            added+=tx.execute("INSERT INTO apple_media_subtypes(asset_id,resource_sha,resource_size,source_device_hash,kind) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(asset_id,resource_sha,source_device_hash,kind) DO NOTHING",params![asset_id,sha,size as i64,provenance,kind])?;
        }
        tx.commit()?;Ok(added)
    }
    /// Visible matching current originals only. Distinct tags from different
    /// devices are reported once per local asset; no source identifiers in DTO.
    pub fn list_apple_media_subtypes(&self)->Result<Vec<AppleMediaSubtypeItem>,CatalogError>{
        let mut stmt=self.db.prepare("SELECT DISTINCT s.asset_id,s.kind FROM apple_media_subtypes s JOIN assets a ON a.id=s.asset_id JOIN resources r ON r.asset_id=s.asset_id AND r.kind='original' AND r.sha256=s.resource_sha AND r.size=s.resource_size WHERE a.hidden=0 ORDER BY s.asset_id,s.kind")?;
        let rows=stmt.query_map([],|row|Ok(AppleMediaSubtypeItem{asset_id:row.get(0)?,kind:row.get(1)?}))?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::catalog::{ResourceKind,SCHEMA_VERSION};
    #[test]
    fn subtype_migration_is_exact_additive_and_preserves_prior_metadata(){
        let d=tempfile::tempdir().unwrap();let path=d.path().join("catalog.db");let cat=Catalog::open(&path).unwrap();
        let device=cat.device("apple_usb","synthetic",None).unwrap();let id=cat.upsert_asset(device,"source","photo",None,None,true,false,false).unwrap();
        let sha="a".repeat(64);cat.record_resource(id,ResourceKind::Original,"imported/source.jpg",42,&sha).unwrap();
        let album=cat.create_album("Existing").unwrap();cat.add_album_assets(album,&[id]).unwrap();
        assert!(cat.link_apple_location("phone",&sha,42,0.0,0.0).unwrap());
        // Synthetic v5 equivalent, not an existing user archive.
        cat.db.execute_batch("DROP TABLE cloud_capture_dates;DROP TABLE apple_person_face_crops;DROP TABLE embedded_capture_dates;DROP TABLE apple_album_source_fields; DROP TABLE apple_person_key_photos; DROP TABLE apple_album_folders; DROP TABLE apple_album_hierarchy; DROP TABLE apple_media_subtypes; PRAGMA user_version=5;").unwrap();drop(cat);
        let cat=Catalog::open(&path).unwrap();assert_eq!(cat.db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION);
        assert_eq!(cat.list_apple_locations().unwrap().len(),1);assert!(cat.album_items(album).unwrap()[0].favorite);
        assert_eq!(cat.link_apple_media_subtypes("phone",&sha,43,&["panorama"]).unwrap(),0);
        assert_eq!(cat.link_apple_media_subtypes("phone",&"b".repeat(64),42,&["panorama"]).unwrap(),0);
        assert_eq!(cat.link_apple_media_subtypes("phone",&sha,42,&["panorama","raw","raw"]).unwrap(),2);
        assert_eq!(cat.link_apple_media_subtypes("phone",&sha,42,&["raw"]).unwrap(),0);
        assert_eq!(cat.link_apple_media_subtypes("another",&sha,42,&["raw","front_camera"]).unwrap(),2);
        assert!(cat.link_apple_media_subtypes("another",&sha,42,&["portrait_depth","unknown"]).is_err());
        let rows=cat.list_apple_media_subtypes().unwrap();assert_eq!(rows.len(),3);assert!(rows.iter().all(|r|r.asset_id==id));assert!(!rows.iter().any(|r|r.kind=="portrait_depth"));
        cat.set_hidden(id,true).unwrap();assert!(cat.list_apple_media_subtypes().unwrap().is_empty());assert_eq!(cat.link_apple_media_subtypes("third",&sha,42,&["screenshot"]).unwrap(),0);
        drop(cat);let cat=Catalog::open(&path).unwrap();cat.set_hidden(id,false).unwrap();assert_eq!(cat.list_apple_media_subtypes().unwrap().len(),3);assert!(cat.album_items(album).unwrap()[0].favorite);assert_eq!(cat.all_resources().unwrap().len(),1);
    }
}
