//! Read-only adapter for a *coherent local scratch copy* of Apple Photos.sqlite.
//! Schema and semantics independently implemented from Rollport v0.5.0
//! (363673bbb07d6ab72e97d7cd5efe55ddec7e1cd6), phone.rs read_photos/settle.
//! Apple private schema is not guaranteed. Unknown schema must not supply flags.
//! This adapter doesn't open the phone or modify its media/database.
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::Path,
};

#[path = "apple_albums.rs"]
mod apple_albums;
pub use apple_albums::{AppleAlbumTag,AppleFolderTag};
#[path = "apple_collections.rs"]
mod apple_collections;
pub use apple_collections::{AppleCollectionCapabilities,AppleLocation};
#[path = "apple_smart_collections.rs"]
mod apple_smart_collections;
pub use apple_smart_collections::{AppleMediaSubtype,AppleMediaCapabilities};
pub use crate::catalog::{AppleCollectionKind,AppleCollectionTag};

const APPLE_EPOCH: i64 = 978_307_200;

#[derive(Debug)]
pub enum MetadataError {
    Database(rusqlite::Error),
    UnsupportedSchema,
    AmbiguousRows,
    InvalidPath,
}
impl From<rusqlite::Error> for MetadataError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Database(e)
    }
}
impl fmt::Display for MetadataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // No filenames, SQL values or phone paths in error messages.
        f.write_str(match self {
            Self::Database(_) => "cannot read Apple metadata snapshot",
            Self::UnsupportedSchema => "unsupported Apple metadata schema",
            Self::AmbiguousRows => "ambiguous Apple metadata rows",
            Self::InvalidPath => "invalid Apple metadata path",
        })
    }
}
impl std::error::Error for MetadataError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleAsset {
    /// SQLite row identifier, scoped to this snapshot; not an import ID.
    pub row_id: i64,
    /// Stable Apple UUID when the private schema supplies a valid UUID.
    pub source_uuid: Option<String>,
    pub path: String,
    /// Apple epoch converted to Unix UTC; no guessed timezone.
    pub captured_unix_seconds: Option<i64>,
    pub timezone_offset_seconds: Option<i32>,
    pub favorite: Option<bool>,
    pub live_photo: bool,
    /// Hidden, trashed, unpicked burst, or ambiguous visibility.
    pub excluded: bool,
}

#[derive(Debug, Default)]
pub struct PhotoIndex {
    assets: BTreeMap<String, AppleAsset>,
    excluded_stems: BTreeSet<String>,
    stem_counts: BTreeMap<String, usize>,
    user_album_memberships: Option<BTreeMap<i64, Vec<AppleAlbumTag>>>,
    existing_collections: apple_collections::ExistingCollections,
    smart_media: apple_smart_collections::SmartMedia,
    non_dcim_db_rows:usize,
    non_dcim_visible_rows:usize,
}
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct PhotoCounts{
    pub dcim_db_rows:usize,pub excluded_db_rows:usize,pub visible_db_rows:usize,pub visible_live_rows:usize,
    pub non_dcim_db_rows:usize,pub non_dcim_visible_rows:usize,
}impl PhotoIndex {
    pub fn counts(&self)->PhotoCounts{
        let visible=self.assets.values().filter(|a|!a.excluded).count();
        PhotoCounts{dcim_db_rows:self.assets.len(),excluded_db_rows:self.assets.len()-visible,visible_db_rows:visible,
            visible_live_rows:self.assets.values().filter(|a|!a.excluded&&a.live_photo).count(),
            non_dcim_db_rows:self.non_dcim_db_rows,non_dcim_visible_rows:self.non_dcim_visible_rows}
    }
    /// Known user album membership for a visible primary Apple DB asset only.
    /// None means schema unsupported, not "no albums".
    pub fn user_albums(&self, row_id: i64) -> Option<&[AppleAlbumTag]> {
        self.user_album_memberships.as_ref().map(|m|m.get(&row_id).map(Vec::as_slice).unwrap_or_default())
    }
    /// Only preexisting, contact-confirmed Apple person groups; unsupported is None.
    pub fn collections(&self,row_id:i64)->Option<&[AppleCollectionTag]>{self.existing_collections.memberships(row_id)}
    pub fn has_user_album_metadata(&self)->bool{self.user_album_memberships.is_some()}
    pub fn collection_capabilities(&self)->AppleCollectionCapabilities{self.existing_collections.capabilities()}
    pub fn media_subtypes(&self,row_id:i64)->Option<&[AppleMediaSubtype]>{self.smart_media.subtypes(row_id)}
    pub fn media_subtype_capabilities(&self)->AppleMediaCapabilities{self.smart_media.capabilities()}
    /// Exact per-asset coordinates, never a reconstructed Apple Places album.
    pub fn location(&self,row_id:i64)->Option<AppleLocation>{self.existing_collections.location(row_id)}
    pub fn classify(&self, path: &str) -> Option<&AppleAsset> {
        self.assets.get(&canonical_dcim(path)?.to_ascii_lowercase())
    }
    pub fn assets(&self) -> impl Iterator<Item = &AppleAsset> {
        self.assets.values()
    }
    /// A Photos DB Live still (subtype=2) may have an unindexed MOV beside it.
    /// Rollport's same-path stem rule, *not* resource-ID verification: no clip
    /// with its own row, no ambiguous still or multiple candidates. Do not
    /// infer a pair merely from matching names without Apple subtype.
    pub fn paired_clip(&self, still: &str, listed_paths: &[String]) -> Option<String> {
        let asset = self.classify(still)?;
        if asset.excluded || !asset.live_photo || !is_still(&asset.path) {
            return None;
        }
        let key = stem(&asset.path)?;
        if self.stem_counts.get(&key).copied() != Some(1) {
            return None;
        }
        let mut candidates = BTreeSet::new();
        for listed in listed_paths {
            let Some(path) = canonical_dcim(listed) else {
                continue;
            };
            if stem(&path).as_deref() != Some(&key) || path == asset.path {
                continue;
            }
            if !path.to_ascii_lowercase().ends_with(".mov") || self.classify(&path).is_some() {
                return None;
            }
            candidates.insert(path);
        }
        if candidates.len() == 1 {
            candidates.into_iter().next()
        } else {
            None
        }
    }
    /// Hide the unindexed companion of a hidden/trashed/unpicked still too.
    /// For unmatched general media the caller must surface metadata unknown.
    pub fn excluded(&self, path: &str) -> bool {
        let Some(path) = canonical_dcim(path) else {
            return true;
        };
        if let Some(asset) = self.classify(&path) {
            return asset.excluded;
        }
        let Some(key) = stem(&path) else { return false };
        self.excluded_stems.contains(&key)
    }
}

fn canonical_dcim(path: &str) -> Option<String> {
    let rel = path.strip_prefix('/').unwrap_or(path);
    let parts: Vec<_> = rel.split('/').collect();
    if parts.len() < 3
        || parts[0] != "DCIM"
        || parts.iter().any(|p| {
            p.is_empty()
                || *p == "."
                || *p == ".."
                || p.contains(['\\', ':', '\0'])
                || p.chars().any(char::is_control)
        })
    {
        return None;
    }
    Some(format!("/{rel}"))
}
fn stem(path: &str) -> Option<String> {
    let (folder, name) = path.rsplit_once('/')?;
    let (base, _) = name.rsplit_once('.')?;
    Some(format!("{folder}/{base}").to_ascii_lowercase())
}
fn is_still(path: &str) -> bool {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("heic" | "heif" | "jpeg" | "jpg" | "png" | "dng")
    )
}
fn columns(db: &Connection, table: &str) -> rusqlite::Result<BTreeSet<String>> {
    db.prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |row| row.get(1))?
        .collect()
}
fn bit(v: Option<i64>) -> Option<bool> {
    match v {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    }
}
fn unix_seconds(value: Option<f64>) -> Option<i64> {
    // Avoid float cast saturation and absurd/unsafe display years.
    let secs = value?.floor();
    if !secs.is_finite() || !(-62_000_000_000.0..=252_000_000_000.0).contains(&secs) {
        return None;
    }
    (secs as i64).checked_add(APPLE_EPOCH)
}
pub fn read_photo_db(path: &Path) -> Result<PhotoIndex, MetadataError> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; BEGIN;")?;
    let mut table = "ZASSET";
    let mut asset = columns(&db, table)?;
    if asset.is_empty() {
        table = "ZGENERICASSET";
        asset = columns(&db, table)?;
    }
    // Do not silently import hidden/Recently Deleted assets on unfamiliar iOS.
    for required in [
        "Z_PK",
        "ZDIRECTORY",
        "ZFILENAME",
        "ZHIDDEN",
        "ZTRASHEDSTATE",
    ] {
        if !asset.contains(required) {
            return Err(MetadataError::UnsupportedSchema);
        }
    }
    let extra = columns(&db, "ZADDITIONALASSETATTRIBUTES")?;
    let has_zone = extra.contains("ZASSET") && extra.contains("ZTIMEZONEOFFSET");
    let a = |name: &str| {
        if asset.contains(name) {
            format!("a.{name}")
        } else {
            "NULL".into()
        }
    };
    let zone = if has_zone {
        "x.ZTIMEZONEOFFSET"
    } else {
        "NULL"
    };
    let join = if has_zone {
        "LEFT JOIN ZADDITIONALASSETATTRIBUTES x ON x.ZASSET=a.Z_PK"
    } else {
        ""
    };
    let burst = if asset.contains("ZAVALANCHEUUID") && asset.contains("ZVISIBILITYSTATE") {
        "CASE WHEN a.ZAVALANCHEUUID IS NULL THEN 0 WHEN a.ZVISIBILITYSTATE=0 THEN 0 ELSE 1 END"
    } else if asset.contains("ZAVALANCHEUUID") {
        "CASE WHEN a.ZAVALANCHEUUID IS NULL THEN 0 ELSE 1 END"
    } else {
        "0"
    };
    let sql = format!("SELECT a.Z_PK,a.ZDIRECTORY,a.ZFILENAME,a.ZHIDDEN,a.ZTRASHEDSTATE,{}, {}, {}, {zone}, {burst}, {}
        FROM {table} a {join} WHERE a.ZDIRECTORY LIKE 'DCIM/%' AND a.ZFILENAME IS NOT NULL",
        a("ZDATECREATED"), a("ZFAVORITE"), a("ZKINDSUBTYPE"), a("ZUUID"));
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut result = PhotoIndex::default();
    // Aggregate only, never enumerate non-DCIM filenames. Outside DCIM is not
    // synonymous with iCloud; it can contain other Apple database resources.
    let count_sql=format!("SELECT COUNT(*),COALESCE(SUM(CASE WHEN COALESCE(a.ZHIDDEN,0)=0 AND COALESCE(a.ZTRASHEDSTATE,0)=0 AND ({burst})=0 THEN 1 ELSE 0 END),0) FROM {table} a WHERE (a.ZDIRECTORY IS NULL OR a.ZDIRECTORY NOT LIKE 'DCIM/%') OR a.ZFILENAME IS NULL");
    let (all,visible):(i64,i64)=db.query_row(&count_sql,[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    result.non_dcim_db_rows=usize::try_from(all).map_err(|_|MetadataError::UnsupportedSchema)?;
    result.non_dcim_visible_rows=usize::try_from(visible).map_err(|_|MetadataError::UnsupportedSchema)?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let folder: String = row.get(1)?;
        let file: String = row.get(2)?;
        if file.contains('/') {
            return Err(MetadataError::InvalidPath);
        }
        let path = canonical_dcim(&format!("{folder}/{file}")).ok_or(MetadataError::InvalidPath)?;
        // Rollport treats NULL flags as unset when a known field exists;
        // any non-zero value excludes. Wrong type fails entire snapshot.
        let hidden = row.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0;
        let trashed = row.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0;
        let date = unix_seconds(row.get::<_, Option<f64>>(5).ok().flatten());
        let favorite = bit(row.get::<_, Option<i64>>(6).ok().flatten());
        let live_photo = row.get::<_, Option<i64>>(7).ok().flatten() == Some(2);
        let timezone_offset_seconds = row
            .get::<_, Option<i64>>(8)
            .ok()
            .flatten()
            .and_then(|v| i32::try_from(v).ok())
            .filter(|v| (-86_400..86_400).contains(v));
        let unpicked = row.get::<_, i64>(9)? != 0;
        let entry = AppleAsset {
            row_id: id,
            source_uuid: row.get::<_,Option<String>>(10).ok().flatten().filter(|s|s.len()==36&&s.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_hexdigit()})).map(|s|s.to_ascii_lowercase()),
            path: path.clone(),
            captured_unix_seconds: date,
            timezone_offset_seconds,
            favorite,
            live_photo,
            excluded: hidden || trashed || unpicked,
        };
        if let Some(key) = stem(&path) {
            *result.stem_counts.entry(key.clone()).or_default() += 1;
            if entry.excluded {
                result.excluded_stems.insert(key);
            }
        }
        if result
            .assets
            .insert(path.to_ascii_lowercase(), entry)
            .is_some()
        {
            return Err(MetadataError::AmbiguousRows);
        }
    }
    let visible: BTreeSet<i64> = result.assets.values().filter(|a|!a.excluded).map(|a|a.row_id).collect();
    result.user_album_memberships = apple_albums::read_memberships(&db, &visible);
    result.existing_collections = apple_collections::read_existing(&db,table,&visible);
    result.smart_media = apple_smart_collections::read_smart_media(&db,table,&visible);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coherent_database_snapshot_reads_collection_subset_and_coordinates(){
        let (dir,p)=fixture("ZASSET");let db=Connection::open(&p).unwrap();
        db.execute_batch("ALTER TABLE ZASSET ADD COLUMN ZLATITUDE REAL;ALTER TABLE ZASSET ADD COLUMN ZLONGITUDE REAL;UPDATE ZASSET SET ZLATITUDE=42,ZLONGITUDE=17,ZVISIBILITYSTATE=0 WHERE Z_PK=1;CREATE TABLE ZPERSON(Z_PK INTEGER PRIMARY KEY,ZPERSONUUID TEXT,ZDISPLAYNAME TEXT,ZFULLNAME TEXT,ZVERIFIEDTYPE INTEGER,ZCLOUDDELETESTATE INTEGER,ZMERGETARGETPERSON INTEGER);INSERT INTO ZPERSON VALUES(1,'00000000-0000-0000-0000-000000000001','Synthetic person',NULL,1,0,NULL);CREATE TABLE ZDETECTEDFACE(Z_PK INTEGER PRIMARY KEY,ZASSETFORFACE INTEGER,ZPERSONFORFACE INTEGER,ZHIDDEN INTEGER,ZISINTRASH INTEGER,ZASSETVISIBLE INTEGER);INSERT INTO ZDETECTEDFACE VALUES(1,1,1,0,0,1);").unwrap();drop(db);
        let before=std::fs::read(&p).unwrap();let index=read_photo_db(&p).unwrap();assert_eq!(index.collection_capabilities(),AppleCollectionCapabilities{persons:true,coordinates:true,memories:false});assert_eq!(index.collections(1).unwrap()[0].title,"Synthetic person");assert_eq!(index.location(1),Some(AppleLocation{latitude:42.0,longitude:17.0}));assert_eq!(std::fs::read(&p).unwrap(),before);drop(dir);
    }
    #[test]
    fn coherent_snapshot_unnamed_group_survives_cloud_only_visible_key_face(){
        let (_dir,p)=fixture("ZASSET");let db=Connection::open(&p).unwrap();
        db.execute_batch("UPDATE ZASSET SET ZVISIBILITYSTATE=0 WHERE Z_PK=1;
            INSERT INTO ZASSET VALUES(7,'PhotoData/CPLAssets','synthetic.jpg',0,0,0,0,0,NULL,0);
            CREATE TABLE ZPERSON(Z_PK INTEGER PRIMARY KEY,ZPERSONUUID TEXT,ZDISPLAYNAME TEXT,ZFULLNAME TEXT,ZVERIFIEDTYPE INTEGER,ZCLOUDDELETESTATE INTEGER,ZMERGETARGETPERSON INTEGER,ZKEYFACE INTEGER);
            INSERT INTO ZPERSON VALUES(1,'00000000-0000-0000-0000-000000000001',NULL,NULL,0,0,NULL,2);
            CREATE TABLE ZDETECTEDFACE(Z_PK INTEGER PRIMARY KEY,ZASSETFORFACE INTEGER,ZPERSONFORFACE INTEGER,ZHIDDEN INTEGER,ZISINTRASH INTEGER,ZASSETVISIBLE INTEGER);
            INSERT INTO ZDETECTEDFACE VALUES(1,1,1,0,0,1),(2,7,1,0,0,1);").unwrap();drop(db);
        let before=std::fs::read(&p).unwrap();let index=read_photo_db(&p).unwrap();
        assert_eq!(index.collections(1).unwrap()[0].uuid,"00000000-0000-0000-0000-000000000001");assert!(index.collections(7).is_none());
        assert_eq!(std::fs::read(&p).unwrap(),before);
        let db=Connection::open(&p).unwrap();db.execute_batch("UPDATE ZASSET SET ZHIDDEN=1 WHERE Z_PK=7").unwrap();drop(db);
        let index=read_photo_db(&p).unwrap();assert!(index.collections(1).unwrap().is_empty());
    }
    #[test]
    fn coherent_snapshot_exposes_exact_smart_media_metadata_without_mutation(){
        let (_dir,p)=fixture("ZASSET");let db=Connection::open(&p).unwrap();
        db.execute_batch("ALTER TABLE ZASSET ADD COLUMN ZKIND INTEGER;ALTER TABLE ZASSET ADD COLUMN ZDERIVEDCAMERACAPTUREDEVICE INTEGER;ALTER TABLE ZASSET ADD COLUMN ZDEPTHTYPE INTEGER;ALTER TABLE ZASSET ADD COLUMN ZUNIFORMTYPEIDENTIFIER TEXT;UPDATE ZASSET SET ZKIND=0,ZVISIBILITYSTATE=0,ZDERIVEDCAMERACAPTUREDEVICE=1,ZDEPTHTYPE=1,ZUNIFORMTYPEIDENTIFIER='com.adobe.raw-image' WHERE Z_PK IN (1,2,3);UPDATE ZASSET SET ZKIND=1,ZVISIBILITYSTATE=0,ZKINDSUBTYPE=103 WHERE Z_PK=6;").unwrap();drop(db);
        let before=std::fs::read(&p).unwrap();let index=read_photo_db(&p).unwrap();assert_eq!(index.media_subtype_capabilities(),AppleMediaCapabilities{kind_subtype:true,front_camera:true,portrait_depth:true,raw:true});use AppleMediaSubtype::*;assert_eq!(index.media_subtypes(1),Some([FrontCamera,PortraitDepth,LivePhoto,Raw].as_slice()));assert_eq!(index.media_subtypes(6),Some([ScreenRecording].as_slice()));assert_eq!(index.media_subtypes(2),None);assert_eq!(index.media_subtypes(3),None);assert_eq!(std::fs::read(&p).unwrap(),before);
    }
    fn fixture(table: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Photos.sqlite");
        let db = Connection::open(&p).unwrap();
        db.execute_batch(&format!("CREATE TABLE {table} (Z_PK INTEGER PRIMARY KEY,ZDIRECTORY TEXT,ZFILENAME TEXT,
            ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZDATECREATED REAL,ZFAVORITE INTEGER,ZKINDSUBTYPE INTEGER,
            ZAVALANCHEUUID TEXT,ZVISIBILITYSTATE INTEGER);
            CREATE TABLE ZADDITIONALASSETATTRIBUTES (ZASSET INTEGER,ZTIMEZONEOFFSET INTEGER);
            INSERT INTO {table} VALUES
            (1,'DCIM/100APPLE','IMG_1.HEIC',0,0,1.8,1,2,NULL,NULL),
            (2,'DCIM/100APPLE','IMG_2.HEIC',1,0,0,0,2,NULL,NULL),
            (3,'DCIM/100APPLE','IMG_3.JPG',0,1,0,0,2,NULL,NULL),
            (4,'DCIM/100APPLE','IMG_4.JPG',0,0,0,0,0,'burst',2),
            (5,'DCIM/100APPLE','IMG_5.JPG',0,0,0,7,0,NULL,NULL),
            (6,'DCIM/200APPLE','IMG_1.MOV',0,0,0,0,0,NULL,NULL);
            INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES (1,10800);")).unwrap();
        drop(db);
        (dir, p)
    }
    #[test]
    fn coherent_photo_snapshot_exposes_membership_only_for_visible_rows(){
        let (_dir,p)=fixture("ZASSET");
        assert!(read_photo_db(&p).unwrap().user_albums(1).is_none());
        let db=Connection::open(&p).unwrap();
        db.execute_batch("CREATE TABLE Z_PRIMARYKEY(Z_ENT INTEGER,Z_NAME TEXT); INSERT INTO Z_PRIMARYKEY VALUES(29,'Album'),(3,'Asset'); CREATE TABLE ZGENERICALBUM(Z_PK INTEGER,ZUUID TEXT,ZTITLE TEXT,ZKIND INTEGER,ZTRASHEDSTATE INTEGER); INSERT INTO ZGENERICALBUM VALUES(7,'12345678-1234-1234-1234-123456789012','Synthetic album',2,0); CREATE TABLE Z_29ASSETS(Z_29ALBUMS INTEGER,Z_3ASSETS INTEGER); INSERT INTO Z_29ASSETS VALUES(7,1),(7,2),(7,3),(7,4),(7,5);").unwrap();
        drop(db);let before=std::fs::read(&p).unwrap();let index=read_photo_db(&p).unwrap();
        assert_eq!(index.user_albums(1).unwrap()[0].title,"Synthetic album");
        assert_eq!(index.user_albums(5).unwrap().len(),1);
        for row in [2,3,4]{assert!(index.user_albums(row).unwrap().is_empty());}
        assert_eq!(std::fs::read(&p).unwrap(),before);
    }
    #[test]
    fn counts_separate_visible_resources_from_excluded_and_external_rows(){
        let (_dir,p)=fixture("ZASSET");
        let db=Connection::open(&p).unwrap();
        db.execute_batch("INSERT INTO ZASSET VALUES (7,'PhotoData/CPLAssets','cloud.jpg',0,0,0,0,0,NULL,NULL); INSERT INTO ZASSET VALUES (8,'Other','hidden.jpg',1,0,0,0,0,NULL,NULL);").unwrap();
        drop(db);
        let c=read_photo_db(&p).unwrap().counts();
        assert_eq!((c.dcim_db_rows,c.excluded_db_rows,c.visible_db_rows,c.visible_live_rows),(6,3,3,1));
        assert_eq!((c.non_dcim_db_rows,c.non_dcim_visible_rows),(2,1));
    }    #[test]
    fn snapshot_flags_timezone_and_pairs() {
        let (_dir, p) = fixture("ZASSET");
        let before = std::fs::read(&p).unwrap();
        let index = read_photo_db(&p).unwrap();
        let a = index.classify("DCIM/100APPLE/IMG_1.HEIC").unwrap();
        assert_eq!(
            (
                a.captured_unix_seconds,
                a.timezone_offset_seconds,
                a.favorite
            ),
            (Some(APPLE_EPOCH + 1), Some(10800), Some(true))
        );
        assert!(!a.excluded);
        assert!(index.excluded("/DCIM/100APPLE/img_2.heic"));
        let list = vec![
            "/DCIM/100APPLE/IMG_1.MOV".into(),
            "/DCIM/200APPLE/IMG_1.MOV".into(),
        ];
        assert_eq!(index.paired_clip(&a.path, &list), Some(list[0].clone()));
        for n in 2..=4 {
            assert!(index.excluded(&format!("/DCIM/100APPLE/IMG_{n}.MOV")));
        }
        assert_eq!(
            index.classify("/DCIM/100APPLE/IMG_5.JPG").unwrap().favorite,
            None
        );
        assert_eq!(
            index.paired_clip(
                "/DCIM/100APPLE/IMG_5.JPG",
                &["/DCIM/100APPLE/IMG_5.MOV".into()]
            ),
            None
        );
        assert_eq!(before, std::fs::read(&p).unwrap());
    }
    #[test]
    fn legacy_schema_and_ambiguous_clip() {
        let (_dir, p) = fixture("ZGENERICASSET");
        let index = read_photo_db(&p).unwrap();
        assert!(index.classify("/DCIM/100APPLE/IMG_1.HEIC").is_some());
        assert_eq!(
            index.paired_clip(
                "/DCIM/100APPLE/IMG_1.HEIC",
                &[
                    "/DCIM/100APPLE/IMG_1.MOV".into(),
                    "/DCIM/100APPLE/IMG_1.mov".into()
                ]
            ),
            None
        );
    }
    #[test]
    fn schema_without_privacy_flags_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Photos.sqlite");
        Connection::open(&p)
            .unwrap()
            .execute_batch(
                "CREATE TABLE ZASSET (Z_PK INTEGER,ZDIRECTORY TEXT,ZFILENAME TEXT,ZHIDDEN INTEGER)",
            )
            .unwrap();
        assert!(matches!(
            read_photo_db(&p),
            Err(MetadataError::UnsupportedSchema)
        ));
    }
    #[test]
    fn duplicate_join_rows_and_indexed_mov_not_paired() {
        let (_dir, p) = fixture("ZASSET");
        let db = Connection::open(&p).unwrap();
        db.execute_batch(
            "INSERT INTO ZASSET VALUES (7,'DCIM/100APPLE','IMG_1.MOV',0,0,0,0,0,NULL,NULL);",
        )
        .unwrap();
        let index = read_photo_db(&p).unwrap();
        assert_eq!(
            index.paired_clip(
                "/DCIM/100APPLE/IMG_1.HEIC",
                &["/DCIM/100APPLE/IMG_1.MOV".into()]
            ),
            None
        );
        db.execute_batch("INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES (1,0)")
            .unwrap();
        assert!(matches!(
            read_photo_db(&p),
            Err(MetadataError::AmbiguousRows)
        ));
    }
    #[test]
    fn coherent_wal_snapshot_is_read_without_mutating_db_or_wal() {
        let (_dir, p) = fixture("ZASSET");
        let source = Connection::open(&p).unwrap();
        source
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
            UPDATE ZASSET SET ZHIDDEN=1 WHERE Z_PK=1;",
            )
            .unwrap();
        let copied = tempfile::tempdir().unwrap();
        let snapshot = copied.path().join("Photos.sqlite");
        let wal_path = p.with_file_name("Photos.sqlite-wal");
        let snapshot_wal = copied.path().join("Photos.sqlite-wal");
        std::fs::copy(&p, &snapshot).unwrap();
        std::fs::copy(wal_path, &snapshot_wal).unwrap();
        let db_before = std::fs::read(&snapshot).unwrap();
        let wal_before = std::fs::read(&snapshot_wal).unwrap();
        let index = read_photo_db(&snapshot).unwrap();
        assert!(index.excluded("/DCIM/100APPLE/IMG_1.HEIC"));
        assert_eq!(db_before, std::fs::read(&snapshot).unwrap());
        assert_eq!(wal_before, std::fs::read(&snapshot_wal).unwrap());
    }
    #[test]
    fn rejects_traversal_and_ads() {
        let (_dir, p) = fixture("ZASSET");
        Connection::open(&p)
            .unwrap()
            .execute_batch("UPDATE ZASSET SET ZFILENAME='IMG.JPG:stream' WHERE Z_PK=1")
            .unwrap();
        assert!(matches!(read_photo_db(&p), Err(MetadataError::InvalidPath)));
    }
}
