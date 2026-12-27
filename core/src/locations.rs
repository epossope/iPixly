//! Verified GPS metadata from Apple originals. No geocoding, grouping, or
//! inference. Only exact existing catalog resources can receive a source grant.
use super::{Catalog,CatalogError};
use rusqlite::{params,OptionalExtension};
use sha2::{Digest,Sha256};

pub(super) const SCHEMA_V5:&str=r#"
CREATE TABLE apple_locations (
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    resource_sha TEXT NOT NULL CHECK(length(resource_sha)=64),
    resource_size INTEGER NOT NULL CHECK(resource_size>0),
    source_device_hash TEXT NOT NULL CHECK(length(source_device_hash)=64),
    latitude REAL NOT NULL CHECK(latitude>=-90 AND latitude<=90),
    longitude REAL NOT NULL CHECK(longitude>-180 AND longitude<=180),
    PRIMARY KEY(asset_id,resource_sha,source_device_hash)
);
"#;

/// Coordinates only, with local asset identity. Deliberately no Debug impl
/// so accidental tracing does not print sensitive coordinates.
#[derive(Clone,Copy,PartialEq)]
pub struct AppleLocationItem {pub asset_id:i64,pub latitude:f64,pub longitude:f64}
fn invalid()->CatalogError{CatalogError::Sql(rusqlite::Error::InvalidParameterName("Invalid Apple location grant".into()))}

impl Catalog {
    /// Caller must validate numeric coordinates in a coherent source Apple DB
    /// and prove the selected original bytes (the import SHA and exact size).
    /// Per-device, per-original, first verified value is retained; same-value
    /// retries and contradictory later coordinates never overwrite it. A new
    /// original hash, or a distinct device, can have its own source statement.
    /// Coordinates are not attached by generic file import or path/name alone.
    pub fn link_apple_location(&self,device:&str,sha:&str,size:u64,latitude:f64,longitude:f64)->Result<bool,CatalogError>{
        if device.is_empty()||device.len()>128||device.chars().any(char::is_control)||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))||size==0||size>i64::MAX as u64||!latitude.is_finite()||!longitude.is_finite()||!(-90.0..=90.0).contains(&latitude)||longitude<=-180.0||longitude>180.0{return Err(invalid())}
        // Apple uses -180 as an absent coordinate sentinel; positive 180 is
        // retained, and legitimate 0/0 is not confused with missing values.
        let provenance=Sha256::digest(device.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>();
        let tx=self.db.unchecked_transaction()?;
        let asset:Option<i64>=tx.query_row("SELECT a.id FROM assets a JOIN resources r ON r.asset_id=a.id WHERE a.hidden=0 AND r.kind='original' AND r.sha256=?1 AND r.size=?2",params![sha,size as i64],|r|r.get(0)).optional()?;
        let Some(asset_id)=asset else{return Ok(false)};
        let inserted=tx.execute("INSERT INTO apple_locations(asset_id,resource_sha,resource_size,source_device_hash,latitude,longitude) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(asset_id,resource_sha,source_device_hash) DO NOTHING",params![asset_id,sha,size as i64,provenance,latitude,longitude])?;
        tx.commit()?;Ok(inserted==1)
    }
    /// Visible current originals only. Different source devices reporting an
    /// identical point are deduplicated; distinct source points remain distinct,
    /// not arbitrarily averaged or renamed into a fabricated Place.
    pub fn list_apple_locations(&self)->Result<Vec<AppleLocationItem>,CatalogError>{
        let mut stmt=self.db.prepare("SELECT DISTINCT l.asset_id,l.latitude,l.longitude FROM apple_locations l JOIN assets a ON a.id=l.asset_id JOIN resources r ON r.asset_id=l.asset_id AND r.kind='original' AND r.sha256=l.resource_sha AND r.size=l.resource_size WHERE a.hidden=0 ORDER BY l.asset_id,l.latitude,l.longitude")?;
        let rows=stmt.query_map([],|row|Ok(AppleLocationItem{asset_id:row.get(0)?,latitude:row.get(1)?,longitude:row.get(2)?}))?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::catalog::{ResourceKind,SCHEMA_VERSION};
    #[test]
    fn location_migration_preserves_existing_album_original_and_flags(){
        let d=tempfile::tempdir().unwrap();let path=d.path().join("catalog.db");
        // Construct a v4-equivalent catalog by removing the new empty table
        // from a synthetic initial catalog only, before migration under test.
        let cat=Catalog::open(&path).unwrap();
        let dev=cat.device("apple_usb","synthetic",None).unwrap();
        let asset=cat.upsert_asset(dev,"synthetic-photo","photo",None,None,true,false,false).unwrap();
        let sha="a".repeat(64);cat.record_resource(asset,ResourceKind::Original,"imported/synthetic.jpg",42,&sha).unwrap();
        let album=cat.create_album("Local album").unwrap();cat.add_album_assets(album,&[asset]).unwrap();
        cat.db.execute_batch("DROP TABLE cloud_capture_dates;DROP TABLE apple_person_face_crops;DROP TABLE embedded_capture_dates;DROP TABLE apple_album_source_fields; DROP TABLE apple_person_key_photos; DROP TABLE apple_album_folders; DROP TABLE apple_album_hierarchy; DROP TABLE apple_media_subtypes; DROP TABLE apple_locations; PRAGMA user_version=4;").unwrap();drop(cat);
        let cat=Catalog::open(&path).unwrap();assert_eq!(cat.db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION);
        assert_eq!(cat.album_items(album).unwrap()[0].asset_id,asset);assert!(cat.library().unwrap()[0].favorite);
        assert!(!cat.link_apple_location("phone-1",&sha,43,0.0,0.0).unwrap());
        assert!(cat.link_apple_location("phone-1",&sha,42,0.0,0.0).unwrap());
        assert!(!cat.link_apple_location("phone-1",&sha,42,1.0,2.0).unwrap());
        assert!(cat.link_apple_location("phone-2",&sha,42,0.0,0.0).unwrap());
        assert!(cat.link_apple_location("phone-3",&sha,42,12.0,180.0).unwrap());
        for (lat,lon) in [(f64::NAN,0.0),(0.0,f64::INFINITY),(91.0,0.0),(0.0,-180.0),(0.0,181.0)]{assert!(cat.link_apple_location("bad",&sha,42,lat,lon).is_err());}
        let points=cat.list_apple_locations().unwrap();assert_eq!(points.len(),2);assert!(points.iter().all(|v|v.asset_id==asset));assert!(points.iter().any(|v|v.latitude==0.0&&v.longitude==0.0));assert!(points.iter().any(|v|v.latitude==12.0&&v.longitude==180.0));
        cat.set_hidden(asset,true).unwrap();assert!(cat.list_apple_locations().unwrap().is_empty());assert!(!cat.link_apple_location("phone-4",&sha,42,4.0,3.0).unwrap());
        drop(cat);let cat=Catalog::open(&path).unwrap();cat.set_hidden(asset,false).unwrap();assert_eq!(cat.list_apple_locations().unwrap().len(),2);assert!(cat.library().unwrap()[0].favorite);
    }
}
