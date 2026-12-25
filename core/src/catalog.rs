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
pub use albums::{Album,AppleCollectionKind,AppleCollectionTag};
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

pub const SCHEMA_VERSION: i64 = 7;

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
        tx.commit()?;
        Ok(Self { db })
    }

    /// A pre-existing archive of another Apple device must never be opted in
    /// for automatic import. Manual browsing and imports remain unchanged.
    pub fn has_foreign_apple_device(&self, device_id: &str) -> Result<bool, CatalogError> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM devices WHERE source IN ('apple_usb','apple_wifi') AND source_device_id<>?1)",params![device_id],|r|r.get(0)).map_err(CatalogError::from)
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
            "SELECT r.rel_path FROM resources r JOIN assets a ON a.id=r.asset_id
             WHERE a.hidden=0
             ORDER BY a.taken_at_utc IS NULL, a.taken_at_utc DESC, a.id DESC,
                      CASE WHEN r.kind='original' THEN 0 ELSE 1 END, r.id DESC
             LIMIT ?1")?;
        let rows=stmt.query_map([limit.min(512) as i64],|r|r.get::<_,String>(0))?;
        Ok(rows.collect::<Result<Vec<_>,_>>()?)
    }
    pub fn library(&self) -> Result<Vec<LibraryItem>, CatalogError> {
        let mut sql = self.db.prepare(
            "SELECT a.id, a.asset_uuid, a.kind, a.favorite, a.hidden, a.deleted_in_source,
                    a.taken_at_utc, r.kind, r.rel_path, r.size, r.sha256, a.date_source, a.tz_offset_minutes, r.imported_at
             FROM resources r JOIN assets a ON a.id = r.asset_id ORDER BY r.id",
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
                    a.taken_at_utc, r.kind, r.rel_path, r.size, r.sha256, a.date_source, a.tz_offset_minutes, r.imported_at
             FROM resources r JOIN assets a ON a.id = r.asset_id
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
