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
pub use apple_albums::{AppleAlbumTag,AppleFolderTag,AppleAlbumRawValue,AppleAlbumSourceFields};
#[path = "apple_collections.rs"]
mod apple_collections;
#[path = "apple_memory_probe.rs"]
mod apple_memory_probe;
#[path = "apple_graph_probe.rs"]
mod apple_graph_probe;
#[path = "apple_cloud_identity_probe.rs"]
mod apple_cloud_identity_probe;
#[cfg(feature="experimental-cloud-ingestion")]
#[path="apple_cloud_identity_roster.rs"] mod apple_cloud_identity_roster;
#[cfg(feature="experimental-cloud-ingestion")]
pub use apple_cloud_identity_roster::{CloudCommitmentContext,CloudIdentityRoster};
#[cfg(feature="experimental-cloud-ingestion")]
pub(crate) use apple_cloud_identity_roster::{CloudIdentityRow,CloudSourceRole,CloudSourceDirectory,CloudArchiveHistory,CloudJobHistory,ScopedCloudReceipt,canonical_cloud_local_uuid,cloud_archive_history,cloud_archive_history_for_scope};
#[path = "apple_cpl_readiness_probe.rs"]
mod apple_cpl_readiness_probe;
#[cfg(feature = "experimental-cpl-read-plan")]
#[path = "apple_cpl_read_plan.rs"]
pub mod apple_cpl_read_plan;
#[cfg(feature = "experimental-apple-preview-only")]
#[path = "apple_preview_only.rs"]
pub mod apple_preview_only;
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
    non_dcim_years:BTreeMap<Option<i32>,usize>,
    non_dcim_classes:BTreeMap<Option<i32>,NonDcimClasses>,
    other_source_detail:OtherSourceDetail,
    cloud_hints:BTreeMap<i64,CloudHint>,
}
/// Fixed directory categories, never raw paths and never an inference about
/// iCloud/local original availability. Sync/CPL are exact segment prefixes.
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct NonDcimClasses{pub sync:usize,pub cpl:usize,pub other:usize,pub unset:usize}
/// Disjoint partition of the existing outside_other bucket; prefix only,
/// never evidence that a directory contains downloadable originals.
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct OtherSourceDetail{pub missing_filename:usize,pub mutations:usize,pub thumbnails:usize,pub metadata:usize,pub other_photodata:usize,pub other_root:usize}
/// Metadata hints only; presence is not proof of cloud-only/local bytes.
#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub struct CloudHint{pub linked:Option<bool>,pub local_state:Option<i64>}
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
    /// Aggregate UTC capture years only; no paths or IDs outside DCIM.
    pub fn non_dcim_years(&self)->&BTreeMap<Option<i32>,usize>{&self.non_dcim_years}
    pub fn non_dcim_classes(&self)->&BTreeMap<Option<i32>,NonDcimClasses>{&self.non_dcim_classes}
    pub fn other_source_detail(&self)->OtherSourceDetail{self.other_source_detail}
    pub fn cloud_hint(&self,id:i64)->CloudHint{self.cloud_hints.get(&id).copied().unwrap_or_default()}
    /// Known user album membership for a visible primary Apple DB asset only.
    /// None means schema unsupported, not "no albums".
    pub fn user_albums(&self, row_id: i64) -> Option<&[AppleAlbumTag]> {
        self.user_album_memberships.as_ref().map(|m|m.get(&row_id).map(Vec::as_slice).unwrap_or_default())
    }
    /// Only preexisting, contact-confirmed Apple person groups; unsupported is None.
    pub fn collections(&self,row_id:i64)->Option<&[AppleCollectionTag]>{self.existing_collections.memberships(row_id)}
    pub fn has_user_album_metadata(&self)->bool{self.user_album_memberships.is_some()}
    /// Native local source-only crop observations, never serialized to USB DTOs.
    pub fn face_crop_observations(&self)->Option<Vec<(String,String,crate::apple_face_crop::AppleFaceCrop)>>{self.existing_collections.face_crops()}
    /// Native-only source key observations for recognized current groups.
    /// Missing entry is unknown; explicit None comes from known source schema.
    pub fn person_key_observations(&self)->Option<Vec<(String,Option<String>)>>{self.existing_collections.person_keys()}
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
    read_photo_db_impl(path,false,#[cfg(feature="experimental-cloud-ingestion")] None).map(|v|v.0)
}
/// Explicit local probe on the same read-only coherent source snapshot.
/// The aggregate is never a collection-visibility decision.
pub fn read_photo_db_with_people_diagnostics(path:&Path)->Result<(PhotoIndex,Option<BTreeMap<String,u64>>),MetadataError>{
    read_photo_db_impl(path,true,#[cfg(feature="experimental-cloud-ingestion")] None).map(|v|(v.0,v.1))
}
// Feature-off native adapter entry point. Caller must supply only a coherent
// bounded scratch copy obtained from the exact current trusted iPhone session.
#[cfg(feature="experimental-cloud-ingestion")]
pub fn read_photo_db_with_cloud_roster(path:&Path,ctx:&CloudCommitmentContext)->Result<(PhotoIndex,CloudIdentityRoster),MetadataError>{
    let v=read_photo_db_impl(path,false,Some(ctx))?;Ok((v.0,v.2.ok_or(MetadataError::UnsupportedSchema)?))
}
#[cfg(feature="experimental-cloud-ingestion")]
type PhotoParseResult=(PhotoIndex,Option<BTreeMap<String,u64>>,Option<CloudIdentityRoster>);
#[cfg(not(feature="experimental-cloud-ingestion"))]
type PhotoParseResult=(PhotoIndex,Option<BTreeMap<String,u64>>);
fn read_photo_db_impl(path:&Path,people_probe:bool,#[cfg(feature="experimental-cloud-ingestion")] cloud_context:Option<&CloudCommitmentContext>)->Result<PhotoParseResult,MetadataError>{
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
    // Return only presence and raw bounded integer state; never select the
    // actual Cloud GUID or infer iOS-local availability from a private field.
    let cloud=if asset.contains("ZCLOUDASSETGUID"){"CASE WHEN a.ZCLOUDASSETGUID IS NULL THEN 0 WHEN typeof(a.ZCLOUDASSETGUID)='text' AND length(a.ZCLOUDASSETGUID) BETWEEN 1 AND 512 THEN 1 ELSE NULL END"}else{"NULL"};
    let state=if asset.contains("ZCLOUDLOCALSTATE"){"CASE WHEN typeof(a.ZCLOUDLOCALSTATE)='integer' THEN a.ZCLOUDLOCALSTATE ELSE NULL END"}else{"NULL"};
    let sql = format!("SELECT a.Z_PK,a.ZDIRECTORY,a.ZFILENAME,a.ZHIDDEN,a.ZTRASHEDSTATE,{}, {}, {}, {zone}, {burst}, {}, {cloud}, {state}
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
    // No extra source reads or filename enumeration. All year buckets come
    // from the same coherent snapshot; unknown/invalid timestamps remain unknown.
    let date_col=a("ZDATECREATED");
    let year_sql=format!("SELECT CASE WHEN typeof({date_col}) IN ('integer','real') AND {date_col} BETWEEN -62000000000.0 AND 252000000000.0 THEN CAST(strftime('%Y',(CASE WHEN {date_col}<CAST({date_col} AS INTEGER) THEN CAST({date_col} AS INTEGER)-1 ELSE CAST({date_col} AS INTEGER) END)+978307200,'unixepoch') AS INTEGER) ELSE NULL END AS capture_year,CASE WHEN a.ZDIRECTORY IS NULL OR a.ZDIRECTORY='' THEN 0 WHEN lower(a.ZDIRECTORY)='photodata/sync' OR lower(a.ZDIRECTORY) LIKE 'photodata/sync/%' THEN 1 WHEN lower(a.ZDIRECTORY)='photodata/cplassets' OR lower(a.ZDIRECTORY) LIKE 'photodata/cplassets/%' THEN 2 ELSE 3 END AS source_class,COUNT(*) FROM {table} a WHERE ((a.ZDIRECTORY IS NULL OR a.ZDIRECTORY NOT LIKE 'DCIM/%') OR a.ZFILENAME IS NULL) AND COALESCE(a.ZHIDDEN,0)=0 AND COALESCE(a.ZTRASHEDSTATE,0)=0 AND ({burst})=0 GROUP BY capture_year,source_class");
    let mut year_stmt=db.prepare(&year_sql)?;
    let mut year_rows=year_stmt.query([])?;
    while let Some(r)=year_rows.next()?{
        let year:Option<i32>=r.get(0)?;let class:i64=r.get(1)?;let n:i64=r.get(2)?;
        let n=usize::try_from(n).map_err(|_|MetadataError::UnsupportedSchema)?;
        *result.non_dcim_years.entry(year).or_default()+=n;
        let c=result.non_dcim_classes.entry(year).or_default();
        match class{0=>c.unset+=n,1=>c.sync+=n,2=>c.cpl+=n,3=>c.other+=n,_=>return Err(MetadataError::UnsupportedSchema)}

    }

    // Same visible and outside filters as the main classification. Only the
    // previously unclassified directory bucket is divided into fixed prefixes.
    let other_sql=format!("SELECT CASE WHEN a.ZFILENAME IS NULL OR a.ZFILENAME='' THEN 0 WHEN lower(a.ZDIRECTORY)='photodata/mutations' OR lower(a.ZDIRECTORY) LIKE 'photodata/mutations/%' THEN 1 WHEN lower(a.ZDIRECTORY)='photodata/thumbnails' OR lower(a.ZDIRECTORY) LIKE 'photodata/thumbnails/%' THEN 2 WHEN lower(a.ZDIRECTORY)='photodata/metadata' OR lower(a.ZDIRECTORY) LIKE 'photodata/metadata/%' THEN 3 WHEN lower(a.ZDIRECTORY)='photodata' OR lower(a.ZDIRECTORY) LIKE 'photodata/%' THEN 4 ELSE 5 END AS category,COUNT(*) FROM {table} a WHERE ((a.ZDIRECTORY IS NULL OR a.ZDIRECTORY NOT LIKE 'DCIM/%') OR a.ZFILENAME IS NULL) AND COALESCE(a.ZHIDDEN,0)=0 AND COALESCE(a.ZTRASHEDSTATE,0)=0 AND ({burst})=0 AND a.ZDIRECTORY IS NOT NULL AND a.ZDIRECTORY<>'' AND NOT (lower(a.ZDIRECTORY)='photodata/sync' OR lower(a.ZDIRECTORY) LIKE 'photodata/sync/%' OR lower(a.ZDIRECTORY)='photodata/cplassets' OR lower(a.ZDIRECTORY) LIKE 'photodata/cplassets/%') GROUP BY category");
    let mut detail_stmt=db.prepare(&other_sql)?;
    let mut details=detail_stmt.query([])?;
    while let Some(v)=details.next()?{
        let n=usize::try_from(v.get::<_,i64>(1)?).map_err(|_|MetadataError::UnsupportedSchema)?;
        let d=&mut result.other_source_detail;
        match v.get::<_,i64>(0)?{0=>d.missing_filename=n,1=>d.mutations=n,2=>d.thumbnails=n,3=>d.metadata=n,4=>d.other_photodata=n,5=>d.other_root=n,_=>return Err(MetadataError::UnsupportedSchema)}
    }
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
        if !entry.excluded{
            result.cloud_hints.insert(id,CloudHint{linked:bit(row.get::<_,Option<i64>>(11)?),local_state:row.get::<_,Option<i64>>(12)?});
        }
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
    let diagnostic=if people_probe{
        let mut report=apple_collections::people_diagnostic(&db,&result.existing_collections).unwrap_or_else(||BTreeMap::from([("people.unavailable".into(),1)]));
        report.extend(apple_memory_probe::memory_diagnostic(&db,table,&visible).unwrap_or_else(||BTreeMap::from([("memory.unavailable".into(),1)])));
        report.extend(apple_memory_probe::memory_presentation_diagnostic(&db).unwrap_or_else(||BTreeMap::from([("memory.presentation.unavailable".into(),1)])));
        report.extend(apple_graph_probe::social_graph_diagnostic(&db).unwrap_or_else(||BTreeMap::from([("social_graph.unavailable".into(),1)])));
        report.extend(apple_cloud_identity_probe::cloud_identity_diagnostic(&db,table,&visible).unwrap_or_else(||BTreeMap::from([("cloud_identity.unavailable".into(),1)])));
        report.extend(apple_cpl_readiness_probe::cpl_original_readiness(&db,table).unwrap_or_else(||BTreeMap::from([("cpl_readiness.unavailable".into(),1)])));
        Some(report)
    }else{None};
    #[cfg(feature="experimental-cloud-ingestion")]
    {let roster=match cloud_context{Some(ctx)=>Some(apple_cloud_identity_roster::read(&db,table,ctx).ok_or(MetadataError::UnsupportedSchema)?),None=>None};Ok((result,diagnostic,roster))}
    #[cfg(not(feature="experimental-cloud-ingestion"))]
    Ok((result,diagnostic))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature="experimental-cloud-ingestion")]
    #[test]
    fn coherent_cloud_roster_and_index_share_read_only_snapshot(){
        let (dir,p)=fixture("ZASSET");let db=Connection::open(&p).unwrap();
        db.execute_batch("ALTER TABLE ZASSET ADD COLUMN ZUUID VARCHAR;ALTER TABLE ZASSET ADD COLUMN ZCLOUDASSETGUID VARCHAR;ALTER TABLE ZASSET ADD COLUMN ZKIND INTEGER;UPDATE ZASSET SET ZUUID=printf('aaaaaaaa-aaaa-aaaa-aaaa-%012d',Z_PK),ZCLOUDASSETGUID=printf('bbbbbbbb-bbbb-bbbb-bbbb-%012d',Z_PK),ZKIND=0,ZVISIBILITYSTATE=COALESCE(ZVISIBILITYSTATE,0);").unwrap();drop(db);
        let before=std::fs::read(&p).unwrap();let context=CloudCommitmentContext::new(&[1;32],[2;32],[3;32]).unwrap();
        let (index,roster)=read_photo_db_with_cloud_roster(&p,&context).unwrap();assert_eq!(roster.len(),index.counts().dcim_db_rows);assert_eq!(roster.account(),[2;32]);assert_eq!(roster.zone(),[3;32]);assert_eq!(std::fs::read(&p).unwrap(),before);drop(dir);
    }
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
        db.execute_batch("CREATE TABLE Z_PRIMARYKEY(Z_ENT INTEGER,Z_NAME TEXT); INSERT INTO Z_PRIMARYKEY VALUES(29,'Album'),(3,'Asset'); CREATE TABLE ZGENERICALBUM(Z_PK INTEGER PRIMARY KEY,ZUUID TEXT,ZTITLE TEXT,ZKIND INTEGER,ZTRASHEDSTATE INTEGER,ZCUSTOMSORTKEY INTEGER,ZCUSTOMSORTASCENDING INTEGER,ZISPINNED INTEGER); INSERT INTO ZGENERICALBUM VALUES(7,'12345678-1234-1234-1234-123456789012','Synthetic album',2,0,1,NULL,0); CREATE TABLE Z_29ASSETS(Z_29ALBUMS INTEGER,Z_3ASSETS INTEGER); INSERT INTO Z_29ASSETS VALUES(7,1),(7,2),(7,3),(7,4),(7,5);").unwrap();
        drop(db);let before=std::fs::read(&p).unwrap();let index=read_photo_db(&p).unwrap();
        assert_eq!(index.user_albums(1).unwrap()[0].title,"Synthetic album");
        assert_eq!(index.user_albums(1).unwrap()[0].source_fields,AppleAlbumSourceFields{
            custom_sort_key:Some(AppleAlbumRawValue::Integer(1)), custom_sort_ascending:Some(AppleAlbumRawValue::Null), is_pinned:Some(AppleAlbumRawValue::Integer(0))
        });
        // Exercise the same verified-grant API used by USB/Wi-Fi publication,
        // on a disposable catalog only. Snapshot bytes never change.
        let cat=crate::catalog::Catalog::open(&_dir.path().join("catalog.db")).unwrap();
        let device=cat.device("apple_usb","synthetic",None).unwrap();
        let asset=cat.upsert_asset(device,"synthetic-original","photo",None,None,true,false,false).unwrap();
        let sha="a".repeat(64);
        cat.record_resource(asset,crate::catalog::ResourceKind::Original,"imported/test.jpg",42,&sha).unwrap();
        cat.link_apple_user_albums("synthetic",&sha,42,index.user_albums(1).unwrap()).unwrap();
        let album=cat.albums().unwrap()[0].id;
        let values=cat.apple_album_source_fields(album).unwrap().into_iter().map(|v|(v.source_column,v.raw_value)).collect::<BTreeMap<_,_>>();
        assert_eq!(values["ZCUSTOMSORTKEY"],Some(1));assert_eq!(values["ZCUSTOMSORTASCENDING"],None);assert_eq!(values["ZISPINNED"],Some(0));
        assert_eq!(index.user_albums(5).unwrap().len(),1);
        for row in [2,3,4]{assert!(index.user_albums(row).unwrap().is_empty());}
        assert_eq!(std::fs::read(&p).unwrap(),before);
    }
    #[test]
    fn non_dcim_years_preserve_old_dates_unknown_and_privacy(){
        let (_dir,p)=fixture("ZASSET");
        let db=Connection::open(&p).unwrap();
        db.execute_batch("INSERT INTO ZASSET VALUES (7,'PhotoData/CPLAssets','synthetic-a.jpg',0,0,442763200,0,0,NULL,NULL),(8,'Outside','synthetic-b.jpg',0,0,505920800,0,0,NULL,NULL),(9,'Outside','synthetic-c.jpg',0,0,569993000,0,0,NULL,NULL),(10,'Outside','synthetic-hidden.jpg',1,0,442763200,0,0,NULL,NULL),(11,'Outside','synthetic-unknown.jpg',0,0,NULL,0,0,NULL,NULL);").unwrap();
        drop(db);
        let index=read_photo_db(&p).unwrap();
        assert_eq!(index.non_dcim_years().get(&Some(2015)),Some(&1));
        assert_eq!(index.non_dcim_years().get(&Some(2017)),Some(&1));
        assert_eq!(index.non_dcim_years().get(&Some(2019)),Some(&1));
        assert_eq!(index.non_dcim_years().get(&None),Some(&1));
        assert_eq!(index.non_dcim_years().values().sum::<usize>(),index.counts().non_dcim_visible_rows);
    }
    #[test]
    fn aggregate_other_source_and_cloud_presence_do_not_expose_ids_or_assert_availability(){
        let (_dir,p)=fixture("ZASSET");let db=Connection::open(&p).unwrap();
        db.execute_batch("ALTER TABLE ZASSET ADD COLUMN ZCLOUDASSETGUID TEXT;ALTER TABLE ZASSET ADD COLUMN ZCLOUDLOCALSTATE INTEGER;
            UPDATE ZASSET SET ZCLOUDASSETGUID='synthetic-guid',ZCLOUDLOCALSTATE=7 WHERE Z_PK=1;
            INSERT INTO ZASSET(Z_PK,ZDIRECTORY,ZFILENAME,ZHIDDEN,ZTRASHEDSTATE) VALUES(7,'PhotoData/Mutations/sub','s.jpg',0,0),(8,'PhotoData/Thumbnails','s.jpg',0,0),(9,'PhotoData/Metadata','s.jpg',0,0),(10,'PhotoData/MutationsBackup','s.jpg',0,0),(11,'Other','s.jpg',0,0),(12,'DCIM/100APPLE',NULL,0,0),(13,'PhotoData/Mutations','hidden.jpg',1,0),(14,'PhotoData/CPLAssets','cloud.jpg',0,0);").unwrap();
        drop(db);let index=read_photo_db(&p).unwrap();
        assert_eq!(index.other_source_detail(),OtherSourceDetail{missing_filename:1,mutations:1,thumbnails:1,metadata:1,other_photodata:1,other_root:1});
        assert_eq!(index.non_dcim_classes().values().map(|c|c.other).sum::<usize>(),6);
        assert_eq!(index.cloud_hint(1),CloudHint{linked:Some(true),local_state:Some(7)});
        assert_eq!(index.cloud_hint(7),CloudHint::default());
        assert!(!format!("{:?}",index.cloud_hint(1)).contains("synthetic-guid"));
    }
    #[test]
    fn outside_source_classes_match_exact_segments_and_sum_without_names(){
        let (_dir,p)=fixture("ZASSET");let db=Connection::open(&p).unwrap();
        db.execute_batch("INSERT INTO ZASSET VALUES (7,'PhotoData/Sync','synthetic.jpg',0,0,442763200,0,0,NULL,NULL),(8,'photodata/SYNC/sub','synthetic.jpg',0,0,442763200,0,0,NULL,NULL),(9,'PhotoData/CPLAssets/sub','synthetic.jpg',0,0,442763200,0,0,NULL,NULL),(10,'PhotoData/SyncBackup','synthetic.jpg',0,0,442763200,0,0,NULL,NULL),(11,NULL,'synthetic.jpg',0,0,442763200,0,0,NULL,NULL),(12,'','synthetic.jpg',0,0,442763200,0,0,NULL,NULL),(13,'PhotoData/Sync','hidden.jpg',1,0,442763200,0,0,NULL,NULL);").unwrap();
        drop(db);let index=read_photo_db(&p).unwrap();
        assert_eq!(index.non_dcim_classes()[&Some(2015)],NonDcimClasses{sync:2,cpl:1,other:1,unset:2});
        assert_eq!(index.non_dcim_years()[&Some(2015)],6);
        assert_eq!(index.counts().non_dcim_visible_rows,6);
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
