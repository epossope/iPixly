//! Native-only identity observations acquired on the same coherent read-only
//! Photos.sqlite transaction. No raw cloud GUID retained, no renderer DTO,
//! no filename/date/size matching, no publication authority in this module.
use super::apple_cloud_identity_probe::{decode_uuid, text_column};
use super::apple_memory_probe::{exact_pk, integer, ordinary_columns};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::atomic::{Ordering, compiler_fence},
    time::{Duration, Instant},
};
const LIMIT: usize = 100_000;
fn wipe(v: &mut [u8]) {
    for x in v {
        unsafe { std::ptr::write_volatile(x, 0) }
    }
    compiler_fence(Ordering::SeqCst);
}
fn hex(v: &[u8; 32]) -> String {
    v.iter().map(|b| format!("{b:02x}")).collect()
}
/// Trusted native owner supplies exact stable binding key and authenticated
/// account/zone commitments. Cosmetic/rendered values must never reach it.
/// The protected key is not exposed or serialized and is wiped on drop.
pub struct CloudCommitmentContext {
    key: [u8; 32],
    account: [u8; 32],
    zone: [u8; 32],
}
impl CloudCommitmentContext {
    pub fn new(key: &[u8; 32], account: [u8; 32], zone: [u8; 32]) -> Option<Self> {
        if *key == [0; 32] || account == [0; 32] || zone == [0; 32] {
            return None;
        }
        Some(Self {
            key: *key,
            account,
            zone,
        })
    }
    fn asset(&self, raw: &str) -> [u8; 32] {
        // Exact provider V4 compact JSON UTF-8, no normalization. Shape has already
        // been validated as ASCII UUID text, so no escaping is necessary.
        let mut message = format!(
            "[\"asset-v1\",\"{}\",\"{}\",\"{}\"]",
            hex(&self.account),
            hex(&self.zone),
            raw
        )
        .into_bytes();
        let mut ipad = [0x36u8; 64];
        let mut opad = [0x5cu8; 64];
        for i in 0..32 {
            ipad[i] ^= self.key[i];
            opad[i] ^= self.key[i];
        }
        let mut inner = Sha256::new();
        inner.update(&ipad);
        inner.update(&message);
        let mut digest = inner.finalize();
        let mut outer = Sha256::new();
        outer.update(&opad);
        outer.update(&digest);
        let result = outer.finalize().into();
        wipe(&mut message);
        wipe(&mut ipad);
        wipe(&mut opad);
        wipe(&mut digest);
        result
    }
}
impl Drop for CloudCommitmentContext {
    fn drop(&mut self) {
        wipe(&mut self.key)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloudSourceRole {
    Still,
    Video,
    LivePhoto,
    Unknown,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloudSourceDirectory {
    Dcim,
    Cpl,
    Sync,
    Other,
    Unset,
}
/// Includes excluded and unsupported source rows. No automatic role for Live
/// motion: a Photos asset subtype is not an exact resource-role proof.
pub(crate) struct CloudIdentityRow {
    // SQLite PK scoped to this exact coherent snapshot, not a local catalog ID.
    pub(crate) row_id: i64,
    pub(crate) local_uuid: String,
    pub(crate) logical_guid: Option<[u8; 32]>,
    pub(crate) role: CloudSourceRole,
    pub(crate) visible: bool,
    pub(crate) directory: CloudSourceDirectory,
    pub(crate) mapping_proven: bool,
    // Native-only exact source memberships; None is unknown, not empty.
    pub(crate) people: Option<Vec<crate::catalog::AppleCollectionTag>>,
}
/// Unforgeable outside this module, in-memory-only. The archive adapter must
/// additionally bind exact current scan scope/epoch, DB+WAL fingerprint,
/// authenticated principal and complete local archive history before minting
/// any PhoneSnapshot. This type alone is NOT acquisition/authorization proof.
pub struct CloudIdentityRoster {
    account: [u8; 32],
    zone: [u8; 32],
    rows: Vec<CloudIdentityRow>,
}
impl CloudIdentityRoster {
    pub(crate) fn account(&self) -> [u8; 32] {
        self.account
    }
    pub(crate) fn zone(&self) -> [u8; 32] {
        self.zone
    }
    pub(crate) fn rows(&self) -> &[CloudIdentityRow] {
        &self.rows
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}
pub(crate) fn canonical_cloud_local_uuid(raw: &str) -> Option<String> {
    let id = decode_uuid(raw)?;
    if id == [0; 16] {
        None
    } else {
        Some(raw.to_ascii_lowercase())
    }
}
#[derive(Default)]
pub(crate) struct CloudJobHistory {
    pub(crate) seen: BTreeSet<String>,
    pub(crate) receipts: BTreeSet<(String, u64, String)>,
    pub(crate) unknown: bool,
}
/// Exact durable cloud role identity as observed independently in both DBs.
/// Does not reveal a source UUID, infer one or establish current byte proof.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ScopedCloudReceipt {
    pub(crate) role: String,
    pub(crate) scope: String,
    pub(crate) evidence: String,
    pub(crate) version: String,
    pub(crate) tier: String,
    pub(crate) disposition: String,
    pub(crate) rel: String,
    pub(crate) size: u64,
    pub(crate) sha: String,
}
impl ScopedCloudReceipt {
    pub(crate) fn valid(&self, scope: &str) -> bool {
        let hex = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && s.bytes().any(|b| b != b'0')
        };
        self.scope == scope
            && [
                &self.role,
                &self.scope,
                &self.evidence,
                &self.version,
                &self.sha,
            ]
            .iter()
            .all(|v| hex(v))
            && matches!(
                self.tier.as_str(),
                "independent_sha256" | "authenticated_transport"
            )
            && self.size > 0
            && (self.disposition == "published_original"
                && self.rel.starts_with("imported/icloud/")
                || self.disposition == "content_alias" && self.rel.starts_with("imported/"))
            && self.rel.len() <= 512
    }
    fn resource(&self) -> (String, u64, String) {
        (self.rel.clone(), self.size, self.sha.clone())
    }
}
/// Sealed, native-only history result. Conservative classification: historical
/// bytes/same path and hash metadata do not prove current bytes. A previously
/// observed role therefore remains blocked (RemovedOrUnknown), rather than
/// falsely present or eligible for downloading again. No blanket rehash.
pub(crate) struct CloudArchiveHistory {
    seen: BTreeSet<String>,
    absence_complete: bool,
}
impl CloudArchiveHistory {
    pub(crate) fn state(&self, row: &CloudIdentityRow) -> crate::cloud_reconciliation::LocalState {
        use crate::cloud_reconciliation::LocalState;
        if self.absence_complete && row.mapping_proven && !self.seen.contains(&row.local_uuid) {
            LocalState::NeverSavedCloud
        } else {
            LocalState::RemovedOrUnknown
        }
    }
    pub(crate) fn absence_complete(&self) -> bool {
        self.absence_complete
    }
    pub(crate) fn has_native_history(&self, uuid: &str) -> bool {
        self.seen.contains(uuid)
    }
}
/// Caller holds the exact active archive/registry and writer coordination. All
/// existing catalog resources must carry an exact retained native job receipt;
/// orphan/unattributable/legacy UUID-null history blocks absence globally.
pub(crate) fn cloud_archive_history(
    registry: &crate::apple_archive_bindings::Registry,
    device: &crate::apple_archive_bindings::Enrollment,
    archive: &crate::apple_archive_bindings::ArchiveGuard,
    catalog: &crate::catalog::Catalog,
    jobs: &crate::jobs::JobManager,
) -> Option<CloudArchiveHistory> {
    cloud_archive_history_impl(registry, device, archive, catalog, jobs, None)
}
/// Authenticated stable scope is supplied by source_binding after SOURCE +
/// explicit owner approval; exact same-scope completed cloud aliases are
/// attributed, not guessed as a native phone UUID or freshly verified bytes.
pub(crate) fn cloud_archive_history_for_scope(
    registry: &crate::apple_archive_bindings::Registry,
    device: &crate::apple_archive_bindings::Enrollment,
    archive: &crate::apple_archive_bindings::ArchiveGuard,
    catalog: &crate::catalog::Catalog,
    jobs: &crate::jobs::JobManager,
    scope_key: &str,
) -> Option<CloudArchiveHistory> {
    cloud_archive_history_impl(registry, device, archive, catalog, jobs, Some(scope_key))
}
fn cloud_archive_history_impl(
    registry: &crate::apple_archive_bindings::Registry,
    device: &crate::apple_archive_bindings::Enrollment,
    archive: &crate::apple_archive_bindings::ArchiveGuard,
    catalog: &crate::catalog::Catalog,
    jobs: &crate::jobs::JobManager,
    cloud_scope: Option<&str>,
) -> Option<CloudArchiveHistory> {
    let scope = registry
        .cloud_linked_scope(device, archive, catalog, jobs)
        .ok()?;
    let mut history = jobs.cloud_native_history_audit(device.device_id()).ok()?;
    if let Some(key) = cloud_scope {
        match (
            jobs.cloud_scope_completed_history(device.device_id(), key)
                .ok()?,
            catalog
                .cloud_scope_alias_history(device.device_id(), key)
                .ok()?,
        ) {
            (Some(j), Some((aliases, present))) if j == aliases => {
                if !j.is_empty()
                    && registry
                        .current_cloud_owner(archive, key, Some(device))
                        .is_err()
                {
                    return None;
                }
                // Only existing exact alias resources can satisfy current physical census.
                history
                    .receipts
                    .extend(present.into_iter().map(|r| r.resource()));
            }
            _ => history.unknown = true,
        }
    }
    let resources = catalog.cloud_history_resources().ok()?;
    let absence_complete = !history.unknown
        && resources.is_some_and(|r| {
            let expected: BTreeSet<_> = r
                .iter()
                .map(|(rel, size, _)| (rel.clone(), *size))
                .collect();
            expected.len() == r.len()
                && r.iter().all(|item| history.receipts.contains(item))
                && archive.cloud_inventory_matches(&expected)
        });
    if registry
        .cloud_linked_scope(device, archive, catalog, jobs)
        .ok()
        != Some(scope)
    {
        return None;
    }
    Some(CloudArchiveHistory {
        seen: history.seen,
        absence_complete,
    })
}
fn directory(n: i64) -> Option<CloudSourceDirectory> {
    Some(match n {
        0 => CloudSourceDirectory::Unset,
        1 => CloudSourceDirectory::Dcim,
        2 => CloudSourceDirectory::Cpl,
        3 => CloudSourceDirectory::Sync,
        4 => CloudSourceDirectory::Other,
        _ => return None,
    })
}
/// Strict all-row census. NULL/empty cloud GUID is explicit absence; malformed,
/// opaque, duplicate/case-ambiguous or missing local identity invalidates the
/// entire census. We cannot use a truncated roster to establish absence.
pub(super) fn read(
    db: &Connection,
    table: &str,
    ctx: &CloudCommitmentContext,
) -> Option<CloudIdentityRoster> {
    let deadline = Instant::now() + Duration::from_secs(3);
    if !matches!(table, "ZASSET" | "ZGENERICASSET") {
        return None;
    }
    let c = ordinary_columns(db, table)?;
    if !exact_pk(&c)
        || ![
            "ZHIDDEN",
            "ZTRASHEDSTATE",
            "ZVISIBILITYSTATE",
            "ZKIND",
            "ZKINDSUBTYPE",
        ]
        .iter()
        .all(|k| integer(&c, k))
        || !["ZCLOUDASSETGUID", "ZUUID", "ZDIRECTORY", "ZAVALANCHEUUID"]
            .iter()
            .all(|k| text_column(&c, k))
    {
        return None;
    }
    // Pull only exact bounded identity data. No paths/filenames, no other fields.
    let sql = format!(
        "SELECT Z_PK,CASE WHEN typeof(ZUUID)='text' AND length(CAST(ZUUID AS BLOB))=36 THEN ZUUID END,\
  CASE WHEN ZCLOUDASSETGUID IS NULL OR (typeof(ZCLOUDASSETGUID)='text' AND ZCLOUDASSETGUID='') THEN 0 WHEN typeof(ZCLOUDASSETGUID)='text' AND length(CAST(ZCLOUDASSETGUID AS BLOB))=36 THEN 1 ELSE 2 END,\
  CASE WHEN typeof(ZCLOUDASSETGUID)='text' AND length(CAST(ZCLOUDASSETGUID AS BLOB))=36 THEN ZCLOUDASSETGUID END,\
  ZHIDDEN,ZTRASHEDSTATE,ZVISIBILITYSTATE,ZKIND,ZKINDSUBTYPE,\
  CASE WHEN ZAVALANCHEUUID IS NULL OR (typeof(ZAVALANCHEUUID)='text' AND ZAVALANCHEUUID='') THEN 0 WHEN typeof(ZAVALANCHEUUID)='text' THEN 1 ELSE 2 END,\
  CASE WHEN ZDIRECTORY IS NULL OR (typeof(ZDIRECTORY)='text' AND ZDIRECTORY='') THEN 0 WHEN typeof(ZDIRECTORY)='text' AND lower(substr(ZDIRECTORY,1,5))='dcim/' THEN 1 WHEN typeof(ZDIRECTORY)='text' AND (lower(ZDIRECTORY)='photodata/cplassets' OR lower(substr(ZDIRECTORY,1,20))='photodata/cplassets/') THEN 2 WHEN typeof(ZDIRECTORY)='text' AND (lower(ZDIRECTORY)='photodata/sync' OR lower(substr(ZDIRECTORY,1,15))='photodata/sync/') THEN 3 WHEN typeof(ZDIRECTORY)='text' THEN 4 ELSE 5 END FROM {table} ORDER BY Z_PK LIMIT {}",
        LIMIT + 1
    );
    let mut q = db.prepare(&sql).ok()?;
    let mut rs = q.query([]).ok()?;
    let mut rows = Vec::new();
    let mut locals = BTreeSet::new();
    let mut clouds = BTreeSet::new();
    let mut pks = BTreeSet::new();
    while let Some(r) = rs.next().ok()? {
        if rows.len() == LIMIT || Instant::now() >= deadline {
            return None;
        }
        let pk: i64 = r.get(0).ok()?;
        if pk <= 0 || !pks.insert(pk) {
            return None;
        }
        let local: String = r.get(1).ok()?;
        let uid = decode_uuid(&local)?;
        if uid == [0; 16] || !locals.insert(uid) {
            return None;
        }
        let logical_guid = match r.get::<_, i64>(2).ok()? {
            0 => None,
            1 => {
                let mut raw: String = r.get(3).ok()?;
                let id = decode_uuid(&raw);
                let result = if id.is_some_and(|id| id != [0; 16] && clouds.insert(id)) {
                    Some(ctx.asset(&raw))
                } else {
                    None
                };
                unsafe { wipe(raw.as_bytes_mut()) };
                Some(result?)
            }
            _ => return None,
        };
        let hidden: i64 = r.get(4).ok()?;
        let trashed: i64 = r.get(5).ok()?;
        let visibility: i64 = r.get(6).ok()?;
        if hidden < 0 || trashed < 0 || visibility < 0 {
            return None;
        }
        let kind: i64 = r.get(7).ok()?;
        let subtype: i64 = r.get(8).ok()?;
        let burst: i64 = r.get(9).ok()?;
        if burst == 2 {
            return None;
        }
        let role = match (kind, subtype) {
            (0, 2) => CloudSourceRole::LivePhoto,
            (0, 0 | 1 | 10) => CloudSourceRole::Still,
            (1, 0 | 101 | 102 | 103) => CloudSourceRole::Video,
            _ => CloudSourceRole::Unknown,
        };
        let visible = hidden == 0 && trashed == 0 && visibility == 0;
        // Proven ordinary still only. Keep all other GUIDs as observed blockers.
        // Cpl directory is not proof that bytes were never saved; local adapter must decide.
        let mapping_proven =
            visible && burst == 0 && kind == 0 && subtype == 0 && logical_guid.is_some();
        rows.push(CloudIdentityRow {
            row_id: pk,
            local_uuid: local.to_ascii_lowercase(),
            logical_guid,
            role,
            visible,
            directory: directory(r.get(10).ok()?)?,
            mapping_proven,
            people: None,
        });
    }
    if Instant::now() >= deadline {
        return None;
    }
    // The same read-only SQLite transaction and exact validated source rows.
    // No filename/size/date/face inference and no additional phone call.
    drop(rs);
    drop(q);
    let eligible: BTreeSet<_> = rows
        .iter()
        .filter(|r| {
            r.mapping_proven
                && matches!(
                    r.directory,
                    CloudSourceDirectory::Cpl | CloudSourceDirectory::Dcim
                )
        })
        .map(|r| r.row_id)
        .collect();
    if !eligible.is_empty() {
        // Unsupported/ambiguous People schema never invalidates identity census
        // or erases previous catalog associations. Existing parser bounds face
        // rows and unique Apple-authored crop bytes (Arc shared per person).
        if let Some(mut tags) = super::apple_collections::read_people_only(db, table, &eligible) {
            for row in &mut rows {
                if eligible.contains(&row.row_id) {
                    row.people = tags.remove(&row.row_id);
                }
            }
        }
    }
    Some(CloudIdentityRoster {
        account: ctx.account,
        zone: ctx.zone,
        rows,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let d = Connection::open_in_memory().unwrap();
        d.execute_batch("CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZUUID VARCHAR,ZCLOUDASSETGUID VARCHAR,ZDIRECTORY VARCHAR,ZAVALANCHEUUID VARCHAR,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZKIND INTEGER,ZKINDSUBTYPE INTEGER);INSERT INTO ZASSET VALUES(1,'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa','BBBBBBBB-BBBB-BBBB-BBBB-BBBBBBBBBBBB','PhotoData/CPLAssets',NULL,0,0,0,0,0),(2,'cccccccc-cccc-cccc-cccc-cccccccccccc','dddddddd-dddd-dddd-dddd-dddddddddddd','DCIM/100APPLE',NULL,1,0,0,0,0),(3,'eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee','ffffffff-ffff-ffff-ffff-ffffffffffff','PhotoData/CPLAssets',NULL,0,0,0,0,2),(4,'11111111-1111-1111-1111-111111111111',NULL,NULL,NULL,0,0,0,0,0);").unwrap();
        d
    }
    fn ctx() -> CloudCommitmentContext {
        CloudCommitmentContext::new(&[1; 32], [2; 32], [3; 32]).unwrap()
    }
    #[test]
    fn source_only_people_membership_and_key_are_exact_visible_still_only() {
        let d = fixture();
        d.execute_batch("INSERT INTO ZASSET VALUES(5,'22222222-2222-2222-2222-222222222222','33333333-3333-3333-3333-333333333333','DCIM/100APPLE',NULL,0,0,0,0,0);
        CREATE TABLE ZPERSON(Z_PK INTEGER PRIMARY KEY,ZPERSONUUID TEXT,ZDISPLAYNAME TEXT,ZFULLNAME TEXT,ZVERIFIEDTYPE INTEGER,ZCLOUDDELETESTATE INTEGER,ZMERGETARGETPERSON INTEGER,ZKEYFACE INTEGER);INSERT INTO ZPERSON VALUES(1,'44444444-4444-4444-4444-444444444444','Synthetic person',NULL,1,0,NULL,1);
        CREATE TABLE ZDETECTEDFACE(Z_PK INTEGER PRIMARY KEY,ZASSETFORFACE INTEGER,ZPERSONFORFACE INTEGER,ZHIDDEN INTEGER,ZISINTRASH INTEGER,ZASSETVISIBLE INTEGER);INSERT INTO ZDETECTEDFACE VALUES(1,1,1,0,0,1),(2,2,1,0,0,1),(3,3,1,0,0,1),(4,4,1,0,0,1),(5,5,1,0,0,1);").unwrap();
        let r = read(&d, "ZASSET", &ctx()).unwrap();
        let cpl = &r.rows[0];
        assert_eq!(cpl.row_id, 1);
        let tags = cpl.people.as_ref().unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].title, "Synthetic person");
        let key = tags[0].key_photo.as_ref().unwrap();
        assert_eq!(key.source_asset_uuid, cpl.local_uuid);
        assert!(key.is_this_photo);
        assert!(
            r.rows[1].people.is_none() && r.rows[2].people.is_none() && r.rows[3].people.is_none()
        );
        let other = r.rows[4].people.as_ref().unwrap()[0]
            .key_photo
            .as_ref()
            .unwrap();
        assert_eq!(other.source_asset_uuid, cpl.local_uuid);
        assert!(!other.is_this_photo);
        d.execute_batch("INSERT INTO ZPERSON VALUES(2,'44444444-4444-4444-4444-444444444444','Ambiguous',NULL,1,0,NULL,6);INSERT INTO ZDETECTEDFACE VALUES(6,5,2,0,0,1);").unwrap();
        let ambiguous = read(&d, "ZASSET", &ctx()).unwrap();
        assert!(ambiguous.rows.iter().all(|r| r.people.is_none()));
    }
    #[test]
    fn exact_case_sensitive_provider_vectors_and_all_rows() {
        let d = fixture();
        let c = ctx();
        let r = read(&d, "ZASSET", &c).unwrap();
        assert_eq!(r.len(), 4);
        assert_eq!(
            r.rows[0].logical_guid,
            Some(c.asset("BBBBBBBB-BBBB-BBBB-BBBB-BBBBBBBBBBBB"))
        );
        assert_ne!(
            r.rows[0].logical_guid,
            Some(c.asset("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"))
        );
        assert_eq!(
            hex(&r.rows[0].logical_guid.unwrap()),
            "df47ed36c2d22a62e176cc3bea413b0ee82ab42e7e4480be80332a94e37dcad7"
        );
        assert!(r.rows[0].mapping_proven);
        assert!(!r.rows[1].visible && !r.rows[1].mapping_proven);
        assert!(r.rows[2].role == CloudSourceRole::LivePhoto && !r.rows[2].mapping_proven);
        assert!(r.rows[3].logical_guid.is_none() && !r.rows[3].mapping_proven);
    }
    #[test]
    fn completed_cloud_scope_receipts_require_exact_both_databases() {
        use crate::cloud_reconciliation::ingestion::{ProofTier, ReceiptDisposition, Record};
        let d = tempfile::tempdir().unwrap();
        let jobs = crate::jobs::JobManager::open(&d.path().join("jobs.db")).unwrap();
        let catalog = crate::catalog::Catalog::open(&d.path().join("catalog.db")).unwrap();
        let scope = "a".repeat(64);
        let role = "b".repeat(64);
        let record = Record {
            live_still: None,
            scope_key: scope.clone(),
            role_key: role.clone(),
            evidence: "c".repeat(64),
            source_version: "d".repeat(64),
            uuid: Some("11111111-1111-1111-1111-111111111111".into()),
            rel: format!("imported/icloud/{role}.jpg"),
            size: 3,
            sha: "e".repeat(64),
            epoch: 1,
            tier: ProofTier::AuthenticatedTransport,
            disposition: ReceiptDisposition::PublishedOriginal,
        };
        jobs.cloud_init(&scope, 1).unwrap();
        catalog.cloud_init().unwrap();
        jobs.cloud_reserve("fixture", &record).unwrap();
        assert!(
            jobs.cloud_scope_completed_history("fixture", &scope)
                .unwrap()
                .is_none()
        );
        jobs.cloud_published(&record).unwrap();
        catalog.cloud_register("fixture", "photo", &record).unwrap();
        jobs.cloud_settle(&record).unwrap();
        let j = jobs
            .cloud_scope_completed_history("fixture", &scope)
            .unwrap()
            .unwrap();
        let (aliases, present) = catalog
            .cloud_scope_alias_history("fixture", &scope)
            .unwrap()
            .unwrap();
        assert!(j == aliases);
        assert_eq!(present.len(), 1);
        assert_eq!(
            present[0].resource(),
            (record.rel.clone(), 3, record.sha.clone())
        );
        assert!(
            jobs.cloud_scope_completed_history("fixture", &"f".repeat(64))
                .unwrap()
                .is_none()
        );
        assert!(
            catalog
                .cloud_scope_alias_history("other", &scope)
                .unwrap()
                .is_none()
        );
        let db = Connection::open(d.path().join("catalog.db")).unwrap();
        db.execute(
            "UPDATE cloud_ingested_role SET evidence=?1",
            ["f".repeat(64)],
        )
        .unwrap();
        let (different, _) = catalog
            .cloud_scope_alias_history("fixture", &scope)
            .unwrap()
            .unwrap();
        assert!(j != different);
    }
    #[test]
    fn physical_inventory_refuses_unregistered_originals_without_reading_bytes() {
        let d = tempfile::tempdir().unwrap();
        let guard = crate::apple_archive_bindings::ArchiveGuard::open(d.path()).unwrap();
        assert!(guard.cloud_inventory_matches(&BTreeSet::new()));
        let dest = d.path().join("imported");
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(dest.join("fixture.jpg"), b"abc").unwrap();
        assert!(!guard.cloud_inventory_matches(&BTreeSet::new()));
        assert!(
            guard.cloud_inventory_matches(&BTreeSet::from([("imported/fixture.jpg".into(), 3)]))
        );
        assert!(
            !guard.cloud_inventory_matches(&BTreeSet::from([("imported/fixture.jpg".into(), 2)]))
        );
        std::fs::write(dest.join("unknown.bin"), b"x").unwrap();
        assert!(
            !guard.cloud_inventory_matches(&BTreeSet::from([("imported/fixture.jpg".into(), 3)]))
        );
    }
    #[test]
    fn historical_state_refuses_unknown_or_already_observed() {
        let d = fixture();
        let roster = read(&d, "ZASSET", &ctx()).unwrap();
        let known = CloudArchiveHistory {
            seen: BTreeSet::new(),
            absence_complete: true,
        };
        use crate::cloud_reconciliation::LocalState;
        assert!(known.state(&roster.rows[0]) == LocalState::NeverSavedCloud);
        assert!(known.state(&roster.rows[1]) == LocalState::RemovedOrUnknown);
        assert!(known.state(&roster.rows[2]) == LocalState::RemovedOrUnknown);
        let observed = CloudArchiveHistory {
            seen: BTreeSet::from([roster.rows[0].local_uuid.clone()]),
            absence_complete: true,
        };
        assert!(observed.state(&roster.rows[0]) == LocalState::RemovedOrUnknown);
        let incomplete = CloudArchiveHistory {
            seen: BTreeSet::new(),
            absence_complete: false,
        };
        assert!(incomplete.state(&roster.rows[0]) == LocalState::RemovedOrUnknown);
    }
    #[test]
    fn native_job_history_observes_legacy_and_exact_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("jobs.db");
        let jobs = crate::jobs::JobManager::open(&p).unwrap();
        let db = Connection::open(&p).unwrap();
        let sha = "a".repeat(64);
        db.execute("INSERT INTO jobs(id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,bytes_done,verified_sha256,state) VALUES(1,'apple_usb','fixture','path1','original','imported/fixture.jpg',3,3,?1,'done')",[&sha]).unwrap();
        assert!(jobs.cloud_native_history_audit("fixture").unwrap().unknown);
        db.execute("INSERT INTO apple_source_observation(job_id,modified,size,sha,source_uuid) VALUES(1,0,3,?1,'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa')",[&sha]).unwrap();
        let exact = jobs.cloud_native_history_audit("fixture").unwrap();
        assert!(!exact.unknown);
        assert!(exact.seen.contains("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"));
        assert!(
            exact
                .receipts
                .contains(&("imported/fixture.jpg".into(), 3, sha))
        );
        db.execute("INSERT INTO jobs(id,source,source_device_id,asset_uuid,resource_kind,rel_path,expected_size,bytes_done,state) VALUES(2,'apple_usb','fixture','path2','original','imported/other.jpg',3,0,'queued')",[]).unwrap();
        assert!(jobs.cloud_native_history_audit("fixture").unwrap().unknown);
    }
    #[test]
    fn duplicates_hidden_unknown_guid_missing_uuid_and_opaque_values_fail_closed() {
        for sql in [
            "UPDATE ZASSET SET ZCLOUDASSETGUID='bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb' WHERE Z_PK=2",
            "UPDATE ZASSET SET ZUUID='AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA' WHERE Z_PK=2",
            "UPDATE ZASSET SET ZUUID=NULL WHERE Z_PK=4",
            "UPDATE ZASSET SET ZCLOUDASSETGUID='opaque' WHERE Z_PK=4",
            "UPDATE ZASSET SET ZVISIBILITYSTATE=NULL WHERE Z_PK=2",
        ] {
            let d = fixture();
            d.execute_batch(sql).unwrap();
            assert!(read(&d, "ZASSET", &ctx()).is_none());
        }
    }
}
