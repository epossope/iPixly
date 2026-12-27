//! `Catalog` is the SQLite index of the archive (ТЗ §4, §5.1): it ties a
//! source device, a logical asset and a concrete resource (original bytes) to
//! a relative path and a SHA-256. The database file lives beside the archive
//! (`.ifoto/catalog.db`); originals never depend on it, so losing it loses
//! album/grouping metadata, not photos.
//!
//! Unlike Rollport's `media(afc_path, st_size, st_mtime)` journal, this
//! schema knows the device, the Apple asset UUID, the resource kind, the final
//! path and the hash, so a moved archive can be rescanned and re-verified.
//!
//! Matching by hash is only an answer within the allowed library:
//! filename/size/time is a candidate, never proof (ТЗ §5.1).

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

#[path = "albums.rs"]
mod albums;
pub use albums::{Album,AppleCollectionKind,AppleCollectionTag,ApplePersonKeyPhoto,AppleAlbumFieldObservation};
pub(crate) use albums::GRAPH_VERIFIED_UNNAMED_LABEL;
#[path = "recovery.rs"]
mod recovery;
pub use recovery::{RecoveredOriginal, RecoveryCounts};

#[path = "locations.rs"]
mod locations;
pub use locations::AppleLocationItem;

#[path = "media_subtypes.rs"]
mod media_subtypes;
pub use media_subtypes::AppleMediaSubtypeItem;

#[path = "hierarchy.rs"]
mod hierarchy;
pub use hierarchy::{AppleAlbumFolder,AppleAlbumHierarchy};

#[path = "embedded_evidence.rs"] mod embedded_evidence;
pub const SCHEMA_VERSION: i64 = 12;

#[derive(Debug)]
pub enum CatalogError {
    Io(std::io::Error),
    Sql(rusqlite::Error),
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Sql(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CatalogError {}

impl From<std::io::Error> for CatalogError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<rusqlite::Error> for CatalogError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}

/// A concrete set of bytes: the original, the video half of a Live Photo, an
/// edited render or a sidecar (ТЗ §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Original,
    LiveVideo,
    Edited,
    Sidecar,
}

impl ResourceKind {
    fn stored(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::LiveVideo => "live_video",
            Self::Edited => "edited",
            Self::Sidecar => "sidecar",
        }
    }
}

/// What the catalog says about a stored resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub id: i64,
    pub asset_id: i64,
    pub kind: String,
    pub rel_path: String,
    pub size: u64,
    pub sha256: String,
}

/// A row of the library view: one asset×resource pair, with UI flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryItem {
    pub asset_id: i64,
    pub asset_uuid: String,
    pub kind: String,
    pub favorite: bool,
    pub hidden: bool,
    pub deleted_in_source: bool,
    pub taken_at_utc: Option<String>,
    /// None for legacy/uncertain values; do not treat file mtime as a capture date.
    pub date_source: Option<String>,
    pub tz_offset_minutes: Option<i64>,
    pub embedded_original_local: Option<String>,
    pub embedded_original_offset_minutes: Option<i64>,
    pub embedded_original_source: Option<String>,
    /// UTC catalog insertion time, not when the media was captured.
    pub imported_at: String,
    pub resource_kind: String,
    pub rel_path: String,
    pub size: u64,
    pub sha256: String,
}

/// A non-destructive relationship between existing catalog resources.
/// Neither asset/resource identity nor original bytes are changed.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct LiveLink {
    pub sha256:String,
    pub companion_asset_id:i64,
    pub companion_rel_path:String,
    pub is_motion:bool,
}
const SCHEMA_V3:&str=r#"
CREATE TABLE live_identity(
    resource_id INTEGER PRIMARY KEY REFERENCES resources(id) ON DELETE CASCADE,
    source_sha TEXT NOT NULL,
    role TEXT CHECK(role IN ('still','motion')),
    content_key TEXT,
    CHECK((role IS NULL AND content_key IS NULL) OR (role IS NOT NULL AND content_key IS NOT NULL))
);
CREATE INDEX live_identity_key ON live_identity(content_key,role);
"#;
// No backfill: schema v1-v3 dates mixed capture and file modification.
// Exact authenticated CPLAsset.assetDate claim, distinct from EXIF and
// direct phone metadata. No fabricated local timezone or filesystem time.
const SCHEMA_V12: &str = "CREATE TABLE cloud_capture_dates(resource_id INTEGER PRIMARY KEY REFERENCES resources(id) ON DELETE CASCADE,asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,source_sha TEXT NOT NULL,source_size INTEGER NOT NULL,source_version TEXT NOT NULL,capture_utc_ms INTEGER NOT NULL CHECK(capture_utc_ms>=-62135596800000 AND capture_utc_ms<253402300800000),capture_utc TEXT NOT NULL CHECK(length(capture_utc)=24));";
const SCHEMA_V4: &str = "ALTER TABLE assets ADD COLUMN date_source TEXT CHECK(date_source IN ('apple_capture','file_modified'));";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateSource { AppleCapture, FileModified }
impl DateSource {
    fn stored(self) -> &'static str {match self{Self::AppleCapture=>"apple_capture",Self::FileModified=>"file_modified"}}
}
/// Known provenance only, supplied by the verified import path. Favorite is
/// an initial value, never a subsequent override of a local user's choice.
#[derive(Debug, Clone, Copy)]
pub struct ImportMetadata<'a> {
    pub taken_at_utc: Option<&'a str>,
    pub date_source: Option<DateSource>,
    pub tz_offset_minutes: Option<i64>,
    pub favorite: Option<bool>,
}
impl<'a> ImportMetadata<'a> {
    pub fn file_modified(iso: &'a str)->Self{Self{taken_at_utc:Some(iso),date_source:Some(DateSource::FileModified),tz_offset_minutes:None,favorite:None}}
}
pub struct Catalog {
    db: Connection,
}

impl Catalog {
    /// Open (or create) the catalog at `path`, e.g. `<archive>/.ifoto/catalog.db`.
    /// Migration is forward-only: a newer tool's stamp is never lowered,
    /// in the same spirit as Rollport's `Library::connect`.
    pub fn open(path: &Path) -> Result<Self, CatalogError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        Self::migrate(db)
    }

    fn migrate(mut db: Connection) -> Result<Self, CatalogError> {
        // Lock migration and version check together; another app/worker may
        // open the very same portable archive concurrently.
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(CatalogError::Sql(rusqlite::Error::InvalidParameterName(
                format!("catalog schema {version} is newer than this build's {SCHEMA_VERSION}"),
            )));
        }
        if version < 1 {
            tx.execute_batch(SCHEMA_V1)?;
            tx.pragma_update(None, "user_version", 1)?;
        }
        if version < 2 {
            tx.execute_batch(albums::SCHEMA_V2)?;
            tx.pragma_update(None, "user_version", 2)?;
        }
        if version < 3 {
            tx.execute_batch(SCHEMA_V3)?;
            tx.pragma_update(None, "user_version", 3)?;
        }
        if version < 4 {
            tx.execute_batch(SCHEMA_V4)?;
            tx.pragma_update(None, "user_version", 4)?;
        }
        if version < 5 {
            tx.execute_batch(locations::SCHEMA_V5)?;
            tx.pragma_update(None, "user_version", 5)?;
        }
        if version < 6 {
            tx.execute_batch(media_subtypes::SCHEMA_V6)?;
            tx.pragma_update(None, "user_version", 6)?;
        }
        if version < 7 {
            tx.execute_batch(hierarchy::SCHEMA_V7)?;
            tx.pragma_update(None, "user_version", 7)?;
        }
        if version < 8 {
            tx.execute_batch(albums::SCHEMA_V8)?;
            tx.pragma_update(None, "user_version", 8)?;
        }
        if version < 9 {
            tx.execute_batch(albums::SCHEMA_V9)?;
            tx.pragma_update(None,"user_version",9)?;
        }
        if version < 10 { tx.execute_batch(embedded_evidence::SCHEMA_V10)?; tx.pragma_update(None,"user_version",10)?; }
        if version < 11 { tx.execute_batch(albums::SCHEMA_V11)?; tx.pragma_update(None,"user_version",11)?; }
        if version < 12 { tx.execute_batch(SCHEMA_V12)?; tx.pragma_update(None,"user_version",12)?; }
        tx.commit()?;
        Ok(Self { db })
    }

    /// A pre-existing archive of another Apple device must never be opted in
    /// for automatic import. Manual browsing and imports remain unchanged.
    pub fn has_foreign_apple_device(&self, device_id: &str) -> Result<bool, CatalogError> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM devices WHERE source IN ('apple_usb','apple_wifi') AND source_device_id<>?1)",params![device_id],|r|r.get(0)).map_err(CatalogError::from)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_metadata_matches(&self,expected:&Path)->bool{
        expected.is_file()&&expected.canonicalize().ok().is_some_and(|want|
            self.db.path().and_then(|s|Path::new(s).canonicalize().ok())==Some(want))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn has_foreign_cloud_owner(&self,owner:&str)->Result<bool,CatalogError>{
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM devices WHERE source='icloud_native' AND source_device_id<>?1)",
            [owner],|r|r.get(0)).map_err(CatalogError::from)
    }
    /// Register or find a source device. `source` is the transport
    /// (`apple_usb`, `apple_wifi`, `localsend`, `safari`); `source_device_id`
    /// is the stable device identity on that transport. LocalSend devices
    /// are only linked to an Apple device through explicit pairing (ТЗ §5.1).
    pub fn device(
        &self,
        source: &str,
        source_device_id: &str,
        alias: Option<&str>,
    ) -> Result<i64, CatalogError> {
        self.db
            .query_row(
                "INSERT INTO devices (source, source_device_id, alias)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(source, source_device_id) DO UPDATE SET alias = COALESCE(?3, alias)
                 RETURNING id",
                params![source, source_device_id, alias],
                |row| row.get(0),
            )
            .map_err(CatalogError::from)
    }

    /// Register or find a logical asset. The pair (device, asset_uuid) is the
    /// identity, so the same iPhone on USB and on Wi-Fi is one asset, and a
    /// reimport never makes a duplicate asset (ТЗ §5.1).
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_asset(
        &self,
        device_id: i64,
        asset_uuid: &str,
        kind: &str,
        taken_at_utc: Option<&str>,
        tz_offset_minutes: Option<i64>,
        favorite: bool,
        hidden: bool,
        deleted_in_source: bool,
    ) -> Result<i64, CatalogError> {
        self.db
            .query_row(
                "INSERT INTO assets (device_id, asset_uuid, kind, taken_at_utc, tz_offset_minutes,
                                     favorite, hidden, deleted_in_source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(device_id, asset_uuid) DO UPDATE SET
                     kind = excluded.kind,
                     taken_at_utc = COALESCE(excluded.taken_at_utc, assets.taken_at_utc),
                     tz_offset_minutes = COALESCE(excluded.tz_offset_minutes, assets.tz_offset_minutes),
                     favorite = excluded.favorite,
                     hidden = excluded.hidden,
                     deleted_in_source = excluded.deleted_in_source
                 RETURNING id",
                params![
                    device_id,
                    asset_uuid,
                    kind,
                    taken_at_utc,
                    tz_offset_minutes,
                    favorite,
                    hidden,
                    deleted_in_source
                ],
                |row| row.get(0),
            )
            .map_err(CatalogError::from)
    }

    /// Insert a new imported asset with explicit provenance. If a partial import
    /// or reimport already created the logical asset, use its ID as-is; never
    /// overwrite its date, favorite or visibility flags.
    pub fn insert_imported_asset(&self,device_id:i64,asset_uuid:&str,kind:&str,metadata:ImportMetadata<'_>)->Result<i64,CatalogError>{
        let source=metadata.taken_at_utc.and(metadata.date_source).map(DateSource::stored);
        let timezone=if source==Some("apple_capture"){metadata.tz_offset_minutes.filter(|v|(-1439..=1439).contains(v))}else{None};
        let inserted=self.db.query_row(
            "INSERT INTO assets(device_id,asset_uuid,kind,taken_at_utc,tz_offset_minutes,favorite,hidden,deleted_in_source,date_source)
             VALUES(?1,?2,?3,?4,?5,?6,0,0,?7)
             ON CONFLICT(device_id,asset_uuid) DO NOTHING RETURNING id",
            params![device_id,asset_uuid,kind,metadata.taken_at_utc,timezone,metadata.favorite.unwrap_or(false),source],|r|r.get::<_,i64>(0)).optional()?;
        match inserted {Some(id)=>Ok(id),None=>Ok(self.db.query_row("SELECT id FROM assets WHERE device_id=?1 AND asset_uuid=?2",params![device_id,asset_uuid],|r|r.get(0))?)}
    }
    /// Register an already published and independently verified original.
    /// A single durable commit records the device, asset and resource, without
    /// holding a writer lock across filesystem operations or AFC reads.
    #[allow(clippy::too_many_arguments)]
    pub fn register_verified_original(&self,source:&str,source_device_id:&str,alias:Option<&str>,kind:&str,rel_path:&str,size:u64,sha:&str,metadata:ImportMetadata<'_>)->Result<i64,CatalogError>{
        let tx=self.db.unchecked_transaction()?;
        let device=self.device(source,source_device_id,alias)?;
        let asset=self.insert_imported_asset(device,&format!("sha256-{sha}"),kind,metadata)?;
        let resource=self.record_resource(asset,ResourceKind::Original,rel_path,size,sha)?;
        tx.commit()?;
        Ok(resource)
    }

    /// Record a published resource. Identical bytes under one hash are one
    /// blob: the call returns the existing row instead of a second copy
    /// (ТЗ §5.1: не дублировать данные без необходимости).
    pub fn record_resource(
        &self,
        asset_id: i64,
        kind: ResourceKind,
        rel_path: &str,
        size: u64,
        sha256: &str,
    ) -> Result<i64, CatalogError> {
        if let Some(id) = self
            .db
            .query_row(
                "SELECT id FROM resources WHERE sha256 = ?1",
                params![sha256],
                |row| row.get(0),
            )
            .optional()?
        {
            return Ok(id);
        }
        self.db
            .query_row(
                "INSERT INTO resources (asset_id, kind, rel_path, size, sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(asset_id, kind) DO UPDATE SET
                     rel_path = excluded.rel_path,
                     size = excluded.size,
                     sha256 = excluded.sha256,
                     imported_at = CURRENT_TIMESTAMP
                 RETURNING id",
                params![asset_id, kind.stored(), rel_path, size as i64, sha256],
                |row| row.get(0),
            )
            .map_err(CatalogError::from)
    }

    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_init(&self)->Result<(),CatalogError>{
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS cloud_ingested_role(
            role_key TEXT PRIMARY KEY,scope_key TEXT NOT NULL,evidence TEXT NOT NULL,source_version TEXT NOT NULL,
            proof_tier TEXT NOT NULL CHECK(proof_tier IN ('independent_sha256','authenticated_transport')),
            disposition TEXT NOT NULL CHECK(disposition IN ('published_original','content_alias')),
            resource_id INTEGER REFERENCES resources(id) ON DELETE SET NULL,
            rel_path TEXT NOT NULL,size INTEGER NOT NULL,sha TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS cloud_retained_fingerprint(role_key TEXT PRIMARY KEY REFERENCES cloud_ingested_role(role_key) ON DELETE CASCADE,source_version TEXT NOT NULL,sha TEXT NOT NULL,fingerprint BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS cloud_date_examined(role_key TEXT PRIMARY KEY REFERENCES cloud_ingested_role(role_key) ON DELETE CASCADE,source_version TEXT NOT NULL,sha TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS cloud_resource_sha_lower ON resources(lower(sha256));
            CREATE INDEX IF NOT EXISTS cloud_resource_rel ON resources(rel_path)")?;
        Ok(())
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_still_receipt(&self,scope:&str,role:&str,epoch:u64)->Result<Option<crate::cloud_reconciliation::ingestion::Record>,CatalogError>{
        use crate::cloud_reconciliation::ingestion::{Record,ProofTier,ReceiptDisposition};
        if self.cloud_still_asset(scope,role)?.is_none(){return Ok(None)}
        Ok(Some(self.db.query_row("SELECT evidence,source_version,rel_path,size,sha FROM cloud_ingested_role
            WHERE scope_key=?1 AND role_key=?2 AND proof_tier='authenticated_transport' AND disposition='published_original'",
            params![scope,role],|r|Ok(Record{scope_key:scope.to_owned(),role_key:role.to_owned(),epoch,
                evidence:r.get(0)?,source_version:r.get(1)?,rel:r.get(2)?,size:u64::try_from(r.get::<_,i64>(3)?).map_err(|_|rusqlite::Error::InvalidQuery)?,sha:r.get(4)?,
                live_still:None,uuid:None,tier:ProofTier::AuthenticatedTransport,disposition:ReceiptDisposition::PublishedOriginal}))?))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    fn cloud_still_asset(&self,scope:&str,role:&str)->Result<Option<i64>,CatalogError>{
        use rusqlite::OptionalExtension;
        Ok(self.db.query_row("SELECT a.id FROM cloud_ingested_role c JOIN resources x ON x.id=c.resource_id
            JOIN assets a ON a.id=x.asset_id JOIN devices d ON d.id=a.device_id
            WHERE c.role_key=?1 AND c.scope_key=?2 AND c.disposition='published_original'
            AND c.proof_tier='authenticated_transport' AND x.kind='original' AND x.size=c.size AND x.sha256=c.sha
            AND x.rel_path=c.rel_path AND a.hidden=0 AND a.deleted_in_source=0 AND a.kind='photo'
            AND a.asset_uuid='cloud-role-'||c.role_key AND d.source='icloud_native' AND d.source_device_id=c.scope_key",
            params![role,scope],|row|row.get(0)).optional()?)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_can_attach_motion(&self,photo:&crate::cloud_reconciliation::ingestion::Record)->Result<bool,CatalogError>{
        if photo.live_still.is_some()||self.cloud_alias_prior(photo)?!=Some(true){return Ok(false)}
        let Some(id)=self.cloud_still_asset(&photo.scope_key,&photo.role_key)? else{return Ok(false)};
        Ok(!self.db.query_row("SELECT EXISTS(SELECT 1 FROM resources WHERE asset_id=?1 AND kind!='original')",[id],|row|row.get::<_,bool>(0))?)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_alias(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<Option<bool>,CatalogError>{
        use rusqlite::OptionalExtension;
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM resources x JOIN assets a ON a.id=x.asset_id
            WHERE x.id=c.resource_id AND a.hidden=0 AND a.deleted_in_source=0 AND x.rel_path=c.rel_path AND x.size=c.size AND x.sha256=c.sha
            AND ((?10 IS NULL AND x.kind='original') OR (?10 IS NOT NULL AND x.kind='live_video' AND a.asset_uuid='cloud-role-'||?10)))
            AND c.scope_key=?2 AND c.evidence=?3 AND c.rel_path=?4 AND c.size=?5 AND c.sha=?6 AND c.source_version=?7 AND c.proof_tier=?8 AND c.disposition=?9
            FROM cloud_ingested_role c WHERE role_key=?1",
            params![r.role_key,r.scope_key,r.evidence,r.rel,r.size as i64,r.sha,r.source_version,r.tier.code(),r.disposition.code(),r.live_still],|row|row.get(0)).optional()?)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_alias_prior(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<Option<bool>,CatalogError>{
        use rusqlite::OptionalExtension;
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM resources x JOIN assets a ON a.id=x.asset_id
            WHERE x.id=c.resource_id AND a.hidden=0 AND a.deleted_in_source=0 AND x.rel_path=c.rel_path AND x.size=c.size AND x.sha256=c.sha
            AND ((?9 IS NULL AND x.kind='original') OR (?9 IS NOT NULL AND x.kind='live_video' AND a.asset_uuid='cloud-role-'||?9)))
            AND c.scope_key=?2 AND c.source_version=?3 AND c.rel_path=?4 AND c.size=?5 AND c.sha=?6 AND c.proof_tier=?7 AND c.disposition=?8
            FROM cloud_ingested_role c WHERE role_key=?1",
            params![r.role_key,r.scope_key,r.source_version,r.rel,r.size as i64,r.sha,r.tier.code(),r.disposition.code(),r.live_still],|row|row.get(0)).optional()?)
    }
    /// A fingerprint is solely a local optimization of an exact durable
    /// receipt, never evidence of an independent provider digest.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_retained_fingerprint(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<Option<[u8;32]>,CatalogError>{
        use rusqlite::OptionalExtension;
        let raw:Option<Vec<u8>>=self.db.query_row("SELECT fingerprint FROM cloud_retained_fingerprint WHERE role_key=?1 AND source_version=?2 AND sha=?3",
            params![r.role_key,r.source_version,r.sha],|row|row.get(0)).optional()?;
        Ok(raw.and_then(|v|v.try_into().ok()))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_save_fingerprint(&self,r:&crate::cloud_reconciliation::ingestion::Record,fingerprint:Option<[u8;32]>)->Result<(),CatalogError>{
        if self.cloud_alias_prior(r)?!=Some(true){return Err(rusqlite::Error::InvalidQuery.into())}
        if let Some(fingerprint)=fingerprint{
            self.db.execute("INSERT INTO cloud_retained_fingerprint VALUES(?1,?2,?3,?4) ON CONFLICT(role_key) DO UPDATE SET source_version=excluded.source_version,sha=excluded.sha,fingerprint=excluded.fingerprint",
                params![r.role_key,r.source_version,r.sha,&fingerprint[..]])?;
        }else{self.db.execute("DELETE FROM cloud_retained_fingerprint WHERE role_key=?1",[&r.role_key])?;}
        Ok(())
    }
    /// Bounded metadata-only census. An orphan logical asset can represent
    /// historical removal and must not create a false never-saved conclusion.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_history_resources(&self)->Result<Option<Vec<(String,u64,String)>>,CatalogError>{
        if self.db.query_row("SELECT EXISTS(SELECT 1 FROM assets a WHERE NOT EXISTS(SELECT 1 FROM resources r WHERE r.asset_id=a.id))",[],|r|r.get::<_,bool>(0))?{return Ok(None)}
        let mut q=self.db.prepare("SELECT rel_path,size,sha256 FROM resources LIMIT 100001")?;let mut rs=q.query([])?;let mut out=Vec::new();
        while let Some(r)=rs.next()?{if out.len()==100000{return Ok(None)}let rel:String=r.get(0)?;let size:i64=r.get(1)?;let sha:String=r.get(2)?;if size<=0||sha.len()!=64||!sha.bytes().all(|b|b.is_ascii_hexdigit()){return Ok(None)}out.push((rel,size as u64,sha.to_ascii_lowercase()));}
        Ok(Some(out))
    }
    /// Exact durable alias metadata and subset whose physical resource still
    /// exists in the catalog. Tombstoned alias is retained in history but not
    /// counted as a current file; inconsistent live aliases fail closed.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_scope_alias_history(&self,device:&str,scope:&str)->Result<Option<(std::collections::BTreeSet<crate::apple_metadata::ScopedCloudReceipt>,Vec<crate::apple_metadata::ScopedCloudReceipt>)>,CatalogError>{
        use crate::apple_metadata::ScopedCloudReceipt;
        let mut all=std::collections::BTreeSet::new();let mut present=Vec::new();
        if !self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cloud_ingested_role')",[],|r|r.get::<_,bool>(0))?{return Ok(Some((all,present)))}
        let mut q=self.db.prepare("SELECT c.role_key,c.scope_key,c.evidence,c.source_version,c.proof_tier,c.rel_path,c.size,c.sha,c.resource_id,EXISTS(SELECT 1 FROM resources r JOIN assets a ON a.id=r.asset_id JOIN devices d ON d.id=a.device_id WHERE r.id=c.resource_id AND r.rel_path=c.rel_path AND r.size=c.size AND r.sha256=c.sha AND (
            (r.kind='original' AND (c.disposition='content_alias' OR (c.disposition='published_original' AND a.asset_uuid='cloud-role-'||c.role_key AND ((d.source=?1 AND d.source_device_id=?2) OR (d.source='icloud_native' AND d.source_device_id=c.scope_key)))))
            OR (r.kind='live_video' AND c.disposition='published_original' AND a.kind='photo' AND d.source='icloud_native' AND d.source_device_id=c.scope_key AND EXISTS(
                SELECT 1 FROM resources x JOIN cloud_ingested_role p ON p.resource_id=x.id WHERE x.kind='original' AND x.asset_id=a.id
                AND p.scope_key=c.scope_key AND p.disposition='published_original' AND a.asset_uuid='cloud-role-'||p.role_key
                AND x.rel_path=p.rel_path AND x.sha256=p.sha AND x.size=p.size)))),c.disposition FROM cloud_ingested_role c LIMIT 100001")?;
        let mut rs=q.query(params![crate::apple_archive_bindings::APPLE_SOURCE,device])?;
        while let Some(r)=rs.next()?{
            if all.len()==100000{return Ok(None)}let size:i64=r.get(6)?;if size<=0{return Ok(None)}
            let receipt=ScopedCloudReceipt{role:r.get(0)?,scope:r.get(1)?,evidence:r.get(2)?,version:r.get(3)?,tier:r.get(4)?,rel:r.get(5)?,size:size as u64,sha:r.get(7)?,disposition:r.get(10)?};
            if !receipt.valid(scope){return Ok(None)}
            if r.get::<_,Option<i64>>(8)?.is_some(){if !r.get::<_,bool>(9)?{return Ok(None)}present.push(ScopedCloudReceipt{role:receipt.role.clone(),scope:receipt.scope.clone(),evidence:receipt.evidence.clone(),version:receipt.version.clone(),tier:receipt.tier.clone(),rel:receipt.rel.clone(),size:receipt.size,sha:receipt.sha.clone(),disposition:receipt.disposition.clone()});}
            if !all.insert(receipt){return Ok(None)}
        }
        Ok(Some((all,present)))
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_destination_known(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<bool,CatalogError>{
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM resources WHERE lower(sha256)=?1 OR rel_path=?2)",params![r.sha,r.rel],|row|row.get(0))?)
    }
    /// Exact one existing visible original content candidate. Ambiguity,
    /// hidden/trash/non-original or incompatible size is not an alias.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_existing_content(&self,sha:&str,size:u64)->Result<Option<Resource>,CatalogError>{
        let mut q=self.db.prepare("SELECT r.id,r.asset_id,r.kind,r.rel_path,r.size,r.sha256,a.hidden
            FROM resources r JOIN assets a ON a.id=r.asset_id WHERE lower(r.sha256)=?1 LIMIT 2")?;
        let mut rows=q.query([sha])?;
        let Some(row)=rows.next()? else{return Ok(None)};
        let resource=row_resource(row)?;
        if row.get::<_,bool>(6)?||resource.kind!="original"||resource.size!=size||resource.sha256!=sha
            ||!resource.rel_path.starts_with("imported/")||rows.next()?.is_some(){
            return Err(rusqlite::Error::InvalidQuery.into())
        }
        Ok(Some(resource))
    }
    /// Independent cloud identity receipt for content equality only: do not
    /// create/edit an Apple asset, merge logical metadata or create bytes.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_register_content_alias(&self,r:&crate::cloud_reconciliation::ingestion::Record,id:i64)->Result<(),CatalogError>{
        use crate::cloud_reconciliation::ingestion::ReceiptDisposition;
        if r.disposition!=ReceiptDisposition::ContentAlias||r.uuid.is_some(){return Err(rusqlite::Error::InvalidQuery.into())}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let existing=self.cloud_existing_content(&r.sha,r.size)?.ok_or(rusqlite::Error::InvalidQuery)?;
        if existing.id!=id||existing.rel_path!=r.rel||self.cloud_alias(r)?.is_some(){return Err(rusqlite::Error::InvalidQuery.into())}
        tx.execute("INSERT INTO cloud_ingested_role VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![r.role_key,r.scope_key,r.evidence,r.source_version,r.tier.code(),r.disposition.code(),id,r.rel,r.size as i64,r.sha])?;
        tx.commit()?;Ok(())
    }
    /// New exact role alias, logical original and physical resource commit in
    /// one catalog transaction. Hash collisions with another logical identity
    /// are refused until native alias semantics are independently proven.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_register(&self,device:&str,kind:&str,r:&crate::cloud_reconciliation::ingestion::Record)->Result<(),CatalogError>{
        self.cloud_register_dated(device,kind,r,None)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_register_dated(&self,device:&str,kind:&str,r:&crate::cloud_reconciliation::ingestion::Record,examined:Option<Option<&crate::embedded_date::EmbeddedCaptureDate>>)->Result<(),CatalogError>{
        if r.disposition!=crate::cloud_reconciliation::ingestion::ReceiptDisposition::PublishedOriginal{return Err(rusqlite::Error::InvalidQuery.into())}
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        if self.cloud_alias(r)?.is_some()||self.cloud_destination_known(r)?{return Err(rusqlite::Error::InvalidQuery.into())}
        let (asset,resource_kind)=if let Some(parent)=&r.live_still{
            if kind!="video"||r.uuid.is_some()||device!=r.scope_key||parent==&r.role_key||!r.rel.ends_with(".mov"){
                return Err(rusqlite::Error::InvalidQuery.into())
            }
            let id=self.cloud_still_asset(&r.scope_key,parent)?.ok_or(rusqlite::Error::InvalidQuery)?;
            if tx.query_row("SELECT EXISTS(SELECT 1 FROM resources WHERE asset_id=?1 AND kind!='original')",[id],|row|row.get::<_,bool>(0))?{
                return Err(rusqlite::Error::InvalidQuery.into())
            }
            (id,"live_video")
        }else{
            let source=if r.uuid.is_some(){crate::apple_archive_bindings::APPLE_SOURCE}else{"icloud_native"};
            let dev=self.device(source,device,None)?;
            let logical=format!("cloud-role-{}",r.role_key);
            let asset=tx.query_row("INSERT INTO assets(device_id,asset_uuid,kind,favorite,hidden,deleted_in_source)
                VALUES(?1,?2,?3,0,0,0) RETURNING id",params![dev,logical,kind],|row|row.get::<_,i64>(0))?;
            (asset,"original")
        };
        let resource=tx.query_row("INSERT INTO resources(asset_id,kind,rel_path,size,sha256)
            VALUES(?1,?2,?3,?4,?5) RETURNING id",params![asset,resource_kind,r.rel,r.size as i64,r.sha],|row|row.get::<_,i64>(0))?;
        tx.execute("INSERT INTO cloud_ingested_role VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",params![r.role_key,r.scope_key,r.evidence,r.source_version,r.tier.code(),r.disposition.code(),resource,r.rel,r.size as i64,r.sha])?;
        if r.live_still.is_none(){if let Some(date)=examined{self.cloud_record_date(r,date)?;}}
        tx.commit()?;Ok(())
    }

    /// Only exact independent original receipt may record date evidence.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_needs_date(&self,r:&crate::cloud_reconciliation::ingestion::Record)->Result<bool,CatalogError>{
        use crate::cloud_reconciliation::ingestion::ReceiptDisposition;
        if r.disposition!=ReceiptDisposition::PublishedOriginal{return Ok(false)}
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM cloud_ingested_role c JOIN resources x ON x.id=c.resource_id JOIN assets a ON a.id=x.asset_id
            WHERE c.role_key=?1 AND c.source_version=?2 AND c.sha=?3 AND c.disposition='published_original' AND x.sha256=c.sha AND x.size=c.size AND x.rel_path=c.rel_path
            AND a.hidden=0 AND a.deleted_in_source=0 AND a.taken_at_utc IS NULL AND NOT EXISTS(SELECT 1 FROM embedded_capture_dates e WHERE e.resource_id=x.id AND e.asset_id=x.asset_id AND e.source_sha=x.sha256 AND e.source_size=x.size)
            AND NOT EXISTS(SELECT 1 FROM cloud_date_examined d WHERE d.role_key=c.role_key AND d.source_version=c.source_version AND d.sha=c.sha))",params![r.role_key,r.source_version,r.sha],|row|row.get(0))?)
    }
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_record_date(&self,r:&crate::cloud_reconciliation::ingestion::Record,date:Option<&crate::embedded_date::EmbeddedCaptureDate>)->Result<(),CatalogError>{
        use crate::embedded_date::{valid_evidence,EmbeddedDateSource};
        if !self.cloud_needs_date(r)?||self.cloud_alias_prior(r)?!=Some(true){return Ok(())}
        if let Some(date)=date.filter(|d|valid_evidence(d)){
            let (kind,source)=match date.source{EmbeddedDateSource::ExifOriginal=>("photo","exif_original"),EmbeddedDateSource::QuickTimeCreationDate=>("video","quicktime_creation")};
            self.db.execute("INSERT OR IGNORE INTO embedded_capture_dates(resource_id,asset_id,source_sha,source_size,local_iso,utc_offset_minutes,source)
                SELECT x.id,x.asset_id,x.sha256,x.size,?4,?5,?6 FROM cloud_ingested_role c JOIN resources x ON x.id=c.resource_id JOIN assets a ON a.id=x.asset_id
                WHERE c.role_key=?1 AND c.source_version=?2 AND c.sha=?3 AND c.disposition='published_original' AND x.sha256=c.sha AND x.size=c.size AND x.rel_path=c.rel_path
                AND a.hidden=0 AND a.deleted_in_source=0 AND a.taken_at_utc IS NULL AND a.kind=?7 AND x.kind='original'",
                params![r.role_key,r.source_version,r.sha,date.local_iso,date.utc_offset_minutes,source,kind])?;
        }
        self.db.execute("INSERT OR REPLACE INTO cloud_date_examined VALUES(?1,?2,?3)",params![r.role_key,r.source_version,r.sha])?;
        Ok(())
    }

    /// Source timestamp repair is metadata-only after current exact verified
    /// journal/catalog role and retained physical resource agreement.
    #[cfg(feature="experimental-cloud-ingestion")]
    pub(crate) fn cloud_record_provider_date(&self,r:&crate::cloud_reconciliation::ingestion::Record,ms:Option<i64>)->Result<(),CatalogError>{
        use crate::cloud_reconciliation::ingestion::ReceiptDisposition;
        let Some(ms)=ms.filter(|v|(-62135596800000..253402300800000).contains(v))else{return Ok(())};
        if r.disposition!=ReceiptDisposition::PublishedOriginal||self.cloud_alias_prior(r)?!=Some(true){return Ok(())}
        let seconds=ms.div_euclid(1000);let millis=ms.rem_euclid(1000);
        let utc:Option<String>=self.db.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%S',?1,'unixepoch')||printf('.%03dZ',?2)",params![seconds,millis],|row|row.get(0))?;
        let Some(utc)=utc.filter(|s|s.len()==24)else{return Ok(())};
        self.db.execute("INSERT OR IGNORE INTO cloud_capture_dates(resource_id,asset_id,source_sha,source_size,source_version,capture_utc_ms,capture_utc)
            SELECT x.id,x.asset_id,x.sha256,x.size,c.source_version,?4,?5 FROM cloud_ingested_role c JOIN resources x ON x.id=c.resource_id JOIN assets a ON a.id=x.asset_id
            WHERE c.role_key=?1 AND c.source_version=?2 AND c.sha=?3 AND c.disposition='published_original' AND x.sha256=c.sha AND x.size=c.size AND x.rel_path=c.rel_path
            AND a.hidden=0 AND a.deleted_in_source=0 AND a.taken_at_utc IS NULL AND x.kind='original'",
            params![r.role_key,r.source_version,r.sha,ms,utc])?;Ok(())
    }

    /// Index only an identity read from verified original bytes. A None
    /// records that the current SHA has been inspected, not a relationship.
    pub fn record_live_identity(&self,sha:&str,identity:Option<(&str,&str)>)->Result<(),CatalogError>{
        let (role,key)=match identity{
            Some((r,k)) if matches!(r,"still"|"motion")&&k.len()==64&&k.bytes().all(|b|b.is_ascii_hexdigit())=>(Some(r),Some(k)),
            None=>(None,None),
            _=>return Err(CatalogError::Sql(rusqlite::Error::InvalidParameterName("invalid Live identity".into())))
        };
        self.db.execute("INSERT INTO live_identity(resource_id,source_sha,role,content_key)
            SELECT id,sha256,?2,?3 FROM resources WHERE sha256=?1
            ON CONFLICT(resource_id) DO UPDATE SET source_sha=excluded.source_sha,role=excluded.role,content_key=excluded.content_key",
            params![sha,role,key])?;
        Ok(())
    }
    /// Exact unique resource identities from one source device. Stale SHA,
    /// ambiguous or hidden-state mismatched resources do not create links.
    pub fn live_links(&self)->Result<Vec<LiveLink>,CatalogError>{
        let mut stmt=self.db.prepare("WITH valid AS (
            SELECT r.id,r.asset_id,r.rel_path,r.sha256,a.device_id,a.hidden,l.role,l.content_key
            FROM live_identity l JOIN resources r ON r.id=l.resource_id
            JOIN assets a ON a.id=r.asset_id
            WHERE l.source_sha=r.sha256 AND l.content_key IS NOT NULL
        ), unique_keys AS (
            SELECT device_id,content_key FROM valid GROUP BY device_id,content_key
            HAVING SUM(role='still')=1 AND SUM(role='motion')=1
        )
        SELECT v.sha256,m.asset_id,m.rel_path,v.role='motion'
        FROM valid v JOIN unique_keys k ON v.device_id=k.device_id AND v.content_key=k.content_key
        JOIN valid m ON m.device_id=v.device_id AND m.content_key=v.content_key AND m.role<>v.role AND m.hidden=v.hidden")?;
        let rows=stmt.query_map([],|r|Ok(LiveLink{sha256:r.get(0)?,companion_asset_id:r.get(1)?,companion_rel_path:r.get(2)?,is_motion:r.get::<_,i64>(3)?!=0}))?
            .collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
    /// Cleanup protects ambiguous/incomplete Live resources even without a unique link.
    pub fn live_protected_assets(&self)->Result<std::collections::HashSet<i64>,CatalogError>{
        let mut stmt=self.db.prepare("SELECT DISTINCT r.asset_id FROM resources r JOIN live_identity l ON l.resource_id=r.id WHERE l.source_sha=r.sha256 AND l.role IS NOT NULL
            UNION SELECT DISTINCT asset_id FROM resources WHERE kind='live_video'
            UNION SELECT DISTINCT m.asset_id FROM apple_media_subtypes m WHERE m.kind='live_photo'")?;
        let ids=stmt.query_map([],|r|r.get::<_,i64>(0))?.collect::<Result<std::collections::HashSet<_>,_>>()?;
        Ok(ids)
    }
    /// Bounded cursor over known catalog media which has not been inspected
    /// for the current SHA. Only metadata/index operations touch this table.
    pub fn unindexed_live_resources(&self,after_id:i64,limit:u32)->Result<Vec<Resource>,CatalogError>{
        let mut stmt=self.db.prepare("SELECT r.id,r.asset_id,r.kind,r.rel_path,r.size,r.sha256
          FROM resources r LEFT JOIN live_identity l ON l.resource_id=r.id AND l.source_sha=r.sha256
          WHERE r.id>?1 AND l.resource_id IS NULL AND
          (lower(r.rel_path) LIKE '%.jpg' OR lower(r.rel_path) LIKE '%.jpeg' OR lower(r.rel_path) LIKE '%.heic' OR lower(r.rel_path) LIKE '%.heif' OR lower(r.rel_path) LIKE '%.mov' OR lower(r.rel_path) LIKE '%.mp4' OR lower(r.rel_path) LIKE '%.m4v')
          ORDER BY r.id LIMIT ?2")?;
        let rows=stmt.query_map(params![after_id,limit.min(32)],row_resource)?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }
    /// Find a resource by hash — an exact duplicate, only meaningful within
    /// the allowed library (ТЗ §5.1).
    /// Corroborate a legacy completed USB job with exact known Apple capture
    /// time, never file-modified or guessed dates from a folder import.
    pub fn matches_verified_apple_capture(&self,device:&str,sha:&str,size:u64,captured:&str)->Result<bool,CatalogError>{
        if size>i64::MAX as u64||captured.is_empty(){return Ok(false)}
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM resources r JOIN assets a ON a.id=r.asset_id JOIN devices d ON d.id=a.device_id WHERE r.sha256=?1 AND r.size=?2 AND d.source IN ('apple_usb','apple_wifi') AND d.source_device_id=?3 AND a.date_source='apple_capture' AND a.taken_at_utc=?4)",params![sha,size as i64,device,captured],|row|row.get(0)).map_err(CatalogError::from)
    }
    pub fn find_resource_by_hash(&self, sha256: &str) -> Result<Option<Resource>, CatalogError> {
        self.db
            .query_row(
                "SELECT id, asset_id, kind, rel_path, size, sha256
                 FROM resources WHERE sha256 = ?1",
                params![sha256],
                |row| {
                    Ok(Resource {
                        id: row.get(0)?,
                        asset_id: row.get(1)?,
                        kind: row.get(2)?,
                        rel_path: row.get(3)?,
                        size: row.get::<_, i64>(4)? as u64,
                        sha256: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(CatalogError::from)
    }

    /// Every resource of an asset, e.g. the original and the Live Photo video.
    pub fn resources_of_asset(&self, asset_id: i64) -> Result<Vec<Resource>, CatalogError> {
        let mut sql = self.db.prepare(
            "SELECT id, asset_id, kind, rel_path, size, sha256
             FROM resources WHERE asset_id = ?1 ORDER BY id",
        )?;
        let rows = sql
            .query_map(params![asset_id], row_resource)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The whole index, path and hash only, for a rescan of a moved archive
    /// (ТЗ §5.2). Order is stable (id) so the rescan is reproducible.
    pub fn all_resources(&self) -> Result<Vec<Resource>, CatalogError> {
        let mut sql = self.db.prepare(
            "SELECT id, asset_id, kind, rel_path, size, sha256 FROM resources ORDER BY id",
        )?;
        let rows = sql
            .query_map([], row_resource)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
    /// Every asset×resource pair, oldest import first. A Live Photo appears
    /// twice (original + live_video); callers group by asset_id when needed.
    /// Bounded newest visible catalog paths for rapid first browse. These are
    /// only traversal hints; the caller still validates exact ordinary files.
    pub fn latest_browse_paths(&self,limit:usize)->Result<Vec<String>,CatalogError>{
        let mut stmt=self.db.prepare(
            "SELECT r.rel_path FROM resources r JOIN assets a ON a.id=r.asset_id LEFT JOIN embedded_capture_dates e ON e.resource_id=r.id AND e.asset_id=r.asset_id AND e.source_sha=r.sha256 AND e.source_size=r.size
                 AND a.date_source IS NOT 'apple_capture' AND r.kind='original'
                 AND NOT EXISTS(SELECT 1 FROM resources z WHERE z.asset_id=r.asset_id AND z.kind='live_video')
                 AND NOT EXISTS(SELECT 1 FROM live_identity z WHERE z.resource_id=r.id AND z.source_sha=r.sha256 AND z.role IS NOT NULL)
                 LEFT JOIN cloud_capture_dates ccd ON ccd.resource_id=r.id AND ccd.asset_id=r.asset_id AND ccd.source_sha=r.sha256 AND ccd.source_size=r.size AND r.kind='original' AND a.taken_at_utc IS NULL
             WHERE a.hidden=0
             ORDER BY COALESCE(e.local_iso,a.taken_at_utc,ccd.capture_utc) IS NULL,COALESCE(e.local_iso,a.taken_at_utc,ccd.capture_utc) DESC,a.id DESC,
                      CASE WHEN r.kind='original' THEN 0 ELSE 1 END, r.id DESC
             LIMIT ?1")?;
        let rows=stmt.query_map([limit.min(512) as i64],|r|r.get::<_,String>(0))?;
        Ok(rows.collect::<Result<Vec<_>,_>>()?)
    }
    pub fn library(&self) -> Result<Vec<LibraryItem>, CatalogError> {
        let mut sql = self.db.prepare(
            "SELECT a.id, a.asset_uuid, a.kind, a.favorite, a.hidden, a.deleted_in_source,
                    COALESCE(a.taken_at_utc,ccd.capture_utc), r.kind, r.rel_path, r.size, r.sha256, CASE WHEN ccd.resource_id IS NOT NULL THEN 'icloud_asset_date' ELSE a.date_source END, a.tz_offset_minutes, r.imported_at, e.local_iso, e.utc_offset_minutes, e.source
             FROM resources r JOIN assets a ON a.id = r.asset_id LEFT JOIN embedded_capture_dates e ON e.resource_id=r.id AND e.asset_id=r.asset_id AND e.source_sha=r.sha256 AND e.source_size=r.size
                 AND a.date_source IS NOT 'apple_capture' AND r.kind='original'
                 AND NOT EXISTS(SELECT 1 FROM resources z WHERE z.asset_id=r.asset_id AND z.kind='live_video')
                 AND NOT EXISTS(SELECT 1 FROM live_identity z WHERE z.resource_id=r.id AND z.source_sha=r.sha256 AND z.role IS NOT NULL)
                 LEFT JOIN cloud_capture_dates ccd ON ccd.resource_id=r.id AND ccd.asset_id=r.asset_id AND ccd.source_sha=r.sha256 AND ccd.source_size=r.size AND r.kind='original' AND a.taken_at_utc IS NULL ORDER BY r.id",
        )?;
        let rows = sql
            .query_map([], |row| {
                Ok(LibraryItem {
                    asset_id: row.get(0)?,
                    asset_uuid: row.get(1)?,
                    kind: row.get(2)?,
                    favorite: row.get::<_, i64>(3)? != 0,
                    hidden: row.get::<_, i64>(4)? != 0,
                    deleted_in_source: row.get::<_, i64>(5)? != 0,
                    taken_at_utc: row.get(6)?,
                    resource_kind: row.get(7)?,
                    rel_path: row.get(8)?,
                    size: row.get::<_, i64>(9)? as u64,
                    sha256: row.get(10)?,
                    date_source: row.get(11)?,
                    tz_offset_minutes: row.get(12)?,
                    imported_at: row.get(13)?,
                    embedded_original_local: row.get(14)?, embedded_original_offset_minutes: row.get(15)?, embedded_original_source: row.get(16)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Case-insensitive search over asset identity, kind and stored path
    /// (ТЗ §6.1: поиск по имени; FTS5 later, LIKE now — no AI required).
    pub fn search(&self, q: &str) -> Result<Vec<LibraryItem>, CatalogError> {
        let pattern = format!("%{}%", q.trim());
        let mut sql = self.db.prepare(
            "SELECT a.id, a.asset_uuid, a.kind, a.favorite, a.hidden, a.deleted_in_source,
                    COALESCE(a.taken_at_utc,ccd.capture_utc), r.kind, r.rel_path, r.size, r.sha256, CASE WHEN ccd.resource_id IS NOT NULL THEN 'icloud_asset_date' ELSE a.date_source END, a.tz_offset_minutes, r.imported_at, e.local_iso, e.utc_offset_minutes, e.source
             FROM resources r JOIN assets a ON a.id = r.asset_id LEFT JOIN embedded_capture_dates e ON e.resource_id=r.id AND e.asset_id=r.asset_id AND e.source_sha=r.sha256 AND e.source_size=r.size
                 AND a.date_source IS NOT 'apple_capture' AND r.kind='original'
                 AND NOT EXISTS(SELECT 1 FROM resources z WHERE z.asset_id=r.asset_id AND z.kind='live_video')
                 AND NOT EXISTS(SELECT 1 FROM live_identity z WHERE z.resource_id=r.id AND z.source_sha=r.sha256 AND z.role IS NOT NULL)
                 LEFT JOIN cloud_capture_dates ccd ON ccd.resource_id=r.id AND ccd.asset_id=r.asset_id AND ccd.source_sha=r.sha256 AND ccd.source_size=r.size AND r.kind='original' AND a.taken_at_utc IS NULL
             WHERE r.rel_path LIKE ?1 OR a.asset_uuid LIKE ?1 OR a.kind LIKE ?1
             ORDER BY r.id",
        )?;
        let rows = sql
            .query_map(params![pattern], |row| {
                Ok(LibraryItem {
                    asset_id: row.get(0)?,
                    asset_uuid: row.get(1)?,
                    kind: row.get(2)?,
                    favorite: row.get::<_, i64>(3)? != 0,
                    hidden: row.get::<_, i64>(4)? != 0,
                    deleted_in_source: row.get::<_, i64>(5)? != 0,
                    taken_at_utc: row.get(6)?,
                    resource_kind: row.get(7)?,
                    rel_path: row.get(8)?,
                    size: row.get::<_, i64>(9)? as u64,
                    sha256: row.get(10)?,
                    date_source: row.get(11)?,
                    tz_offset_minutes: row.get(12)?,
                    imported_at: row.get(13)?,
                    embedded_original_local: row.get(14)?, embedded_original_offset_minutes: row.get(15)?, embedded_original_source: row.get(16)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The asset id behind (device, asset_uuid), if the catalog knows it.
    pub fn asset_id_by_uuid(
        &self,
        device_id: i64,
        asset_uuid: &str,
    ) -> Result<Option<i64>, CatalogError> {
        self.db
            .query_row(
                "SELECT id FROM assets WHERE device_id = ?1 AND asset_uuid = ?2",
                params![device_id, asset_uuid],
                |row| row.get(0),
            )
            .optional()
            .map_err(CatalogError::from)
    }

    /// Set the favorite flag of one asset (the UI star).
    pub fn set_favorite(&self,asset_id:i64,favorite:bool)->Result<(),CatalogError>{
        self.set_live_flag(asset_id,"favorite",favorite)
    }
    /// Hide/show both exactly linked resources in one atomic statement.
    /// Ambiguous, stale, invalid identities never propagate.
    pub fn set_hidden(&self,asset_id:i64,hidden:bool)->Result<(),CatalogError>{
        self.set_live_flag(asset_id,"hidden",hidden)
    }
    fn set_live_flag(&self,asset_id:i64,flag:&str,value:bool)->Result<(),CatalogError>{
        debug_assert!(matches!(flag,"favorite"|"hidden"));
        let sql=format!("WITH valid AS (
            SELECT r.asset_id,a.device_id,l.role,l.content_key
            FROM live_identity l JOIN resources r ON r.id=l.resource_id
            JOIN assets a ON a.id=r.asset_id
            WHERE l.source_sha=r.sha256 AND l.content_key IS NOT NULL
        ), unique_keys AS (
            SELECT device_id,content_key FROM valid GROUP BY device_id,content_key
            HAVING SUM(role='still')=1 AND SUM(role='motion')=1
        ), partners AS (
            SELECT m.asset_id FROM valid v JOIN unique_keys k ON v.device_id=k.device_id AND v.content_key=k.content_key
            JOIN valid m ON m.device_id=v.device_id AND m.content_key=v.content_key AND m.role<>v.role
            WHERE v.asset_id=?1
        )
        UPDATE assets SET {flag}=?2 WHERE id=?1 OR id IN (SELECT asset_id FROM partners)");
        self.db.execute(&sql,params![asset_id,value])?;
        Ok(())
    }
}

fn row_resource(row: &rusqlite::Row<'_>) -> rusqlite::Result<Resource> {
    Ok(Resource {
        id: row.get(0)?,
        asset_id: row.get(1)?,
        kind: row.get(2)?,
        rel_path: row.get(3)?,
        size: row.get::<_, i64>(4)? as u64,
        sha256: row.get(5)?,
    })
}

pub const SCHEMA_V1: &str = r#"
CREATE TABLE devices (
    id               INTEGER PRIMARY KEY,
    source           TEXT NOT NULL,
    source_device_id TEXT NOT NULL,
    alias            TEXT,
    created_at       TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(source, source_device_id)
);
CREATE TABLE assets (
    id                 INTEGER PRIMARY KEY,
    device_id          INTEGER NOT NULL REFERENCES devices(id),
    asset_uuid         TEXT NOT NULL,
    kind               TEXT NOT NULL,
    taken_at_utc       TEXT,
    tz_offset_minutes  INTEGER,
    favorite           INTEGER NOT NULL DEFAULT 0,
    hidden             INTEGER NOT NULL DEFAULT 0,
    deleted_in_source  INTEGER NOT NULL DEFAULT 0,
    created_at         TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(device_id, asset_uuid)
);
CREATE TABLE resources (
    id          INTEGER PRIMARY KEY,
    asset_id    INTEGER NOT NULL REFERENCES assets(id),
    kind        TEXT NOT NULL,
    rel_path    TEXT NOT NULL,
    size        INTEGER NOT NULL,
    sha256      TEXT NOT NULL,
    imported_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(asset_id, kind),
    UNIQUE(sha256)
);
"#;

#[cfg(test)]
mod tests {
    #[test]
    fn cloud_capture_v12_migrates_v11_without_rewriting_existing_assets(){
        let d=tempfile::tempdir().unwrap();let path=d.path().join("catalog.db");let c=Catalog::open(&path).unwrap();
        let dev=c.device("folder","fixture",None).unwrap();let id=c.insert_imported_asset(dev,"old","photo",ImportMetadata::file_modified("2021-01-01T00:00:00Z")).unwrap();
        c.db.execute_batch("DROP TABLE cloud_capture_dates;PRAGMA user_version=11;").unwrap();drop(c);
        let c=Catalog::open(&path).unwrap();assert_eq!(c.db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),12);
        assert_eq!(c.db.query_row("SELECT taken_at_utc FROM assets WHERE id=?1",[id],|r|r.get::<_,String>(0)).unwrap(),"2021-01-01T00:00:00Z");
        assert_eq!(c.db.query_row("SELECT COUNT(*) FROM cloud_capture_dates",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }

        #[test]
    fn verified_live_links_preserve_original_ids_and_reject_ambiguity(){
        let d=tempfile::tempdir().unwrap();let c=Catalog::open(&d.path().join("catalog.db")).unwrap();
        let device=c.device("apple_usb","test",None).unwrap();
        let a=c.upsert_asset(device,"still","photo",None,None,true,false,false).unwrap();
        let b=c.upsert_asset(device,"motion","video",None,None,false,false,false).unwrap();
        let sa="a".repeat(64);let sb="b".repeat(64);let key="c".repeat(64);
        let ra=c.record_resource(a,ResourceKind::Original,"imported/a.heic",5,&sa).unwrap();
        let rb=c.record_resource(b,ResourceKind::Original,"imported/a.mov",7,&sb).unwrap();
        assert_eq!(c.unindexed_live_resources(0,32).unwrap().len(),2);
        c.record_live_identity(&sa,Some(("still",&key))).unwrap();assert!(c.live_links().unwrap().is_empty());
        c.record_live_identity(&sb,Some(("motion",&key))).unwrap();
        let links=c.live_links().unwrap();assert_eq!(links.len(),2);
        assert!(links.iter().any(|l|l.sha256==sa&&l.companion_asset_id==b&&!l.is_motion));
        assert!(links.iter().any(|l|l.sha256==sb&&l.companion_asset_id==a&&l.is_motion));
        assert_eq!(c.find_resource_by_hash(&sa).unwrap().unwrap().id,ra);assert_eq!(c.find_resource_by_hash(&sb).unwrap().unwrap().id,rb);
        assert!(c.library().unwrap().iter().find(|i|i.asset_id==a).unwrap().favorite);
        c.set_favorite(b,true).unwrap();assert!(c.library().unwrap().iter().all(|i|i.favorite));
        c.set_hidden(a,true).unwrap();assert!(c.library().unwrap().iter().all(|i|i.hidden));
        c.set_hidden(b,false).unwrap();assert!(c.library().unwrap().iter().all(|i|!i.hidden));
        let extra=c.upsert_asset(device,"other","video",None,None,false,false,false).unwrap();let sc="d".repeat(64);
        c.record_resource(extra,ResourceKind::Original,"imported/extra.mov",9,&sc).unwrap();
        c.record_live_identity(&sc,Some(("motion",&key))).unwrap();assert!(c.live_links().unwrap().is_empty());
        c.record_live_identity(&sc,None).unwrap();assert_eq!(c.live_links().unwrap().len(),2);
        assert!(c.unindexed_live_resources(0,32).unwrap().is_empty());
    }

    use super::*;

    fn catalog() -> (tempfile::TempDir, Catalog) {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join(".ifoto/catalog.db")).unwrap();
        (dir, catalog)
    }

    #[test]
    fn verified_registration_rolls_back_and_recheck_keeps_existing_metadata(){
        let (_dir,c)=catalog();
        let sha="a".repeat(64);
        let metadata=ImportMetadata{taken_at_utc:Some("2026-12-22T10:00:00Z"),date_source:Some(DateSource::AppleCapture),tz_offset_minutes:Some(180),favorite:Some(true)};
        c.db.execute_batch("CREATE TRIGGER synthetic_resource_failure BEFORE INSERT ON resources BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;").unwrap();
        assert!(c.register_verified_original("apple_usb","synthetic",Some("iPhone"),"photo","imported/a.jpg",42,&sha,metadata).is_err());
        for table in ["devices","assets","resources"]{
            assert_eq!(c.db.query_row(&format!("SELECT COUNT(*) FROM {table}"),[],|r|r.get::<_,i64>(0)).unwrap(),0);
        }
        c.db.execute_batch("DROP TRIGGER synthetic_resource_failure").unwrap();
        let first=c.register_verified_original("apple_usb","synthetic",Some("iPhone"),"photo","imported/a.jpg",42,&sha,metadata).unwrap();
        let original=c.library().unwrap().remove(0);
        c.set_hidden(original.asset_id,true).unwrap();
        c.set_favorite(original.asset_id,false).unwrap();
        let repeat=c.register_verified_original("apple_usb","synthetic",Some("iPhone"),"photo","imported/a.jpg",42,&sha,ImportMetadata::file_modified("2026-12-24T11:00:00Z")).unwrap();
        assert_eq!(first,repeat);
        let rows=c.library().unwrap();assert_eq!(rows.len(),1);
        assert_eq!(rows[0].asset_id,original.asset_id);
        assert_eq!(rows[0].taken_at_utc,original.taken_at_utc);
        assert_eq!(rows[0].date_source,original.date_source);
        assert_eq!(rows[0].tz_offset_minutes,Some(180));
        assert!(rows[0].hidden);assert!(!rows[0].favorite);
        assert_eq!(rows[0].sha256,sha);
        assert_eq!(rows[0].size,42);
    }

    #[test]
    fn a_device_is_found_again_not_duplicated() {
        let (_dir, catalog) = catalog();
        let first = catalog.device("apple_usb", "UDID-123", Some("Мой iPhone")).unwrap();
        let second = catalog.device("apple_usb", "UDID-123", None).unwrap();
        let alias: String = {
            let db = &catalog.db;
            db.query_row(
                "SELECT alias FROM devices WHERE id = ?1",
                params![first],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(first, second);
        assert_eq!(alias, "Мой iPhone");
    }

    #[test]
    fn one_device_two_transports_is_two_rows_one_identity_each() {
        let (_dir, catalog) = catalog();
        let usb = catalog.device("apple_usb", "UDID-123", None).unwrap();
        let wifi = catalog.device("apple_wifi", "UDID-123", None).unwrap();
        assert_ne!(usb, wifi);
    }

    #[test]
    fn an_asset_is_upserted_not_duplicated() {
        let (_dir, catalog) = catalog();
        let device = catalog.device("apple_usb", "UDID-123", None).unwrap();
        let first =
            catalog.upsert_asset(device, "UUID-A", "live_photo", Some("2026-12-22T10:00:00Z"), Some(180), true, false, false)
                .unwrap();
        // The metadata only got better on the second sighting; the row is one.
        let second =
            catalog.upsert_asset(device, "UUID-A", "live_photo", Some("2026-12-22T10:00:05Z"), None, false, false, false)
                .unwrap();
        assert_eq!(first, second);
        // COALESCE kept the earlier timezone that the second sighting lacked.
        let (taken, tz, favorite): (Option<String>, Option<i64>, bool) = {
            let db = &catalog.db;
            db.query_row(
                "SELECT taken_at_utc, tz_offset_minutes, favorite FROM assets WHERE id = ?1",
                params![first],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? != 0)),
            )
            .unwrap()
        };
        assert_eq!(taken.as_deref(), Some("2026-12-22T10:00:05Z"));
        assert_eq!(tz, Some(180));
        assert!(!favorite);
    }

    #[test]
    fn identical_bytes_are_one_resource_not_two() {
        let (_dir, catalog) = catalog();
        let device = catalog.device("apple_usb", "UDID-123", None).unwrap();
        let a = catalog.upsert_asset(device, "UUID-A", "photo", None, None, false, false, false).unwrap();
        let b = catalog.upsert_asset(device, "UUID-B", "photo", None, None, false, false, false).unwrap();

        let first = catalog
            .record_resource(a, ResourceKind::Original, "2026/12/a.heic", 3, "hash-1")
            .unwrap();
        // Same bytes under a different name: the same row, no second copy.
        let dupe = catalog
            .record_resource(b, ResourceKind::Original, "2026/12/b.heic", 3, "hash-1")
            .unwrap();
        assert_eq!(first, dupe);
        assert_eq!(catalog.all_resources().unwrap().len(), 1);
    }

    #[test]
    fn a_live_photo_keeps_its_two_resources() {
        let (_dir, catalog) = catalog();
        let device = catalog.device("apple_usb", "UDID-123", None).unwrap();
        let asset = catalog
            .upsert_asset(device, "UUID-LP", "live_photo", None, None, false, false, false)
            .unwrap();
        catalog
            .record_resource(asset, ResourceKind::Original, "2026/12/lp.heic", 4, "hash-img")
            .unwrap();
        catalog
            .record_resource(asset, ResourceKind::LiveVideo, "2026/12/lp.mov", 6, "hash-vid")
            .unwrap();

        let resources = catalog.resources_of_asset(asset).unwrap();
        assert_eq!(resources.len(), 2);
        assert_eq!(resources[0].kind, "original");
        assert_eq!(resources[1].kind, "live_video");
    }

    #[test]
    fn v4_does_not_invent_capture_provenance_and_new_insert_never_overwrites(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("catalog.db");
        {let db=Connection::open(&path).unwrap();db.execute_batch(SCHEMA_V1).unwrap();db.execute_batch(albums::SCHEMA_V2).unwrap();db.execute_batch(SCHEMA_V3).unwrap();db.pragma_update(None,"user_version",3).unwrap();db.execute("INSERT INTO devices(id,source,source_device_id) VALUES(1,'apple_usb','fixture')",[]).unwrap();db.execute("INSERT INTO assets(id,device_id,asset_uuid,kind,taken_at_utc,favorite) VALUES(41,1,'old','photo','2020-01-01T00:00:00Z',1)",[]).unwrap();db.execute("INSERT INTO resources(id,asset_id,kind,rel_path,size,sha256,imported_at) VALUES(4,41,'original','old.jpg',5,'oldhash','2021-01-01 12:00:00')",[]).unwrap();}
        let c=Catalog::open(&path).unwrap();let old=c.library().unwrap().remove(0);assert_eq!(old.asset_id,41);assert_eq!(old.date_source,None);assert_eq!(old.taken_at_utc.as_deref(),Some("2020-01-01T00:00:00Z"));assert_eq!(old.imported_at,"2021-01-01 12:00:00");assert!(old.favorite);
        let metadata=ImportMetadata{taken_at_utc:Some("2026-12-23T01:02:03Z"),date_source:Some(DateSource::AppleCapture),tz_offset_minutes:Some(180),favorite:Some(true)};
        assert_eq!(c.insert_imported_asset(1,"old","photo",metadata).unwrap(),41);assert_eq!(c.library().unwrap().remove(0),old);
        let id=c.insert_imported_asset(1,"new","photo",metadata).unwrap();c.record_resource(id,ResourceKind::Original,"new.jpg",3,"newhash").unwrap();
        let new=c.library().unwrap().into_iter().find(|i|i.asset_id==id).unwrap();assert_eq!(new.date_source.as_deref(),Some("apple_capture"));assert_eq!(new.tz_offset_minutes,Some(180));assert!(new.favorite);
        c.set_favorite(id,false).unwrap();assert_eq!(c.insert_imported_asset(1,"new","photo",ImportMetadata::file_modified("2027-01-01T00:00:00Z")).unwrap(),id);let now=c.search("new").unwrap().remove(0);assert_eq!(now.date_source,new.date_source);assert_eq!(now.taken_at_utc,new.taken_at_utc);assert!(!now.favorite);
        let album=c.create_album("Provenance").unwrap();c.add_album_assets(album,&[id]).unwrap();let row=c.album_items(album).unwrap().remove(0);assert_eq!(row.date_source.as_deref(),Some("apple_capture"));assert_eq!(row.imported_at,new.imported_at);
    }
    #[test]
    fn a_newer_schema_is_not_ours_to_touch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.db");
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "user_version", 99).unwrap();
        drop(db);

        assert!(Catalog::open(&path).is_err());
    }

    #[test]
    fn reopening_keeps_the_stamp_and_the_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.db");
        let device = {
            let catalog = Catalog::open(&path).unwrap();
            let device = catalog.device("apple_usb", "UDID-1", None).unwrap();
            let asset = catalog.upsert_asset(device, "UUID-A", "photo", None, None, false, false, false).unwrap();
            catalog
                .record_resource(asset, ResourceKind::Original, "a.heic", 1, "h")
                .unwrap();
            device
        };
        // A second open neither migrates again nor duplicates rows.
        let catalog = Catalog::open(&path).unwrap();
        let again = catalog.device("apple_usb", "UDID-1", None).unwrap();
        assert_eq!(device, again);
        assert_eq!(catalog.all_resources().unwrap().len(), 1);
        let version: i64 = catalog.db.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }
}

#[cfg(all(windows,feature="experimental-cloud-rendition-persistence"))]
#[path="cloud_rendition_persist.rs"]
pub(crate) mod cloud_rendition_persist;

#[cfg(all(windows,feature="experimental-cloud-rendition-gallery"))]
pub use cloud_rendition_persist::{RenditionTile,RenditionPage};
