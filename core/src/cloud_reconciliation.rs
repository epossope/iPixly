//! Offline-only, feature-disabled reconciliation boundary. No provider, catalog
//! mutation, queue integration, filesystem publication API or account access.
//! Inputs represent evidence from a future *trusted* native adapter, not UI data.
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
};

#[cfg(feature="experimental-cloud-ingestion")]
#[path="cloud_ingestion.rs"]
pub mod ingestion;

const LIMIT: usize = 100_000;
const MAX_SIZE: u64 = 32 * 1024 * 1024 * 1024;
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
    Still,
    Video,
    LiveMotion,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LocalState {
    NeverSavedCloud,
    PresentVerified,
    RemovedOrUnknown,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Scope {
    device: String,
    archive: [u8; 32],
    account: String,
    library: String,
    zone: String,
    epoch: u64,
}
#[derive(Clone, PartialEq, Eq)]
pub struct PhoneRole {
    pub scope: Scope,
    pub uuid: String,
    pub logical_guid: Option<String>,
    pub role: Role,
    pub mapping_proven: bool,
    pub state: LocalState,
}
#[derive(Clone, PartialEq, Eq)]
pub struct RemoteRole {
    pub account: String,
    pub library: String,
    pub zone: String,
    pub logical_guid: String,
    pub master: String,
    pub generation: String,
    pub role: Role,
    pub original: bool,
    pub size: u64,
    pub stream_sha: [u8; 32],
}
#[derive(Clone, PartialEq, Eq)]
pub struct Ticket {
    scope: Scope,
    revision: String,
    uuid: String,
    remote: RemoteRole,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    InvalidEvidence,
    ScopeMismatch,
    Ambiguous,
    Unmapped,
    AlreadySavedOrRemoved,
    Stale,
    Cancelled,
    ReadFailed,
    Integrity,
}

fn opaque(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}
fn uuid(s: &str) -> Option<String> {
    if s.len() != 36
        || !s.is_ascii()
        || !s.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
        || s.bytes().all(|b| b == b'0' || b == b'-')
    {
        return None;
    }
    Some(s.to_ascii_lowercase())
}
impl Scope {
    /// Synthetic fixture constructor; native release must derive device/physical
    /// archive identity from Registry + held ArchiveGuard, and account identity
    /// from authenticated principal and an explicit user-approved grant.
    pub fn from_evidence(
        device: &str,
        archive: [u8; 32],
        account: &str,
        library: &str,
        zone: &str,
        epoch: u64,
    ) -> Result<Self, Refusal> {
        if [device, account, library, zone]
            .into_iter()
            .any(|x| !opaque(x))
            || archive == [0; 32]
            || epoch == 0
        {
            return Err(Refusal::InvalidEvidence);
        }
        Ok(Self {
            device: device.into(),
            archive,
            account: account.into(),
            library: library.into(),
            zone: zone.into(),
            epoch,
        })
    }
}
/// One coherent per-binding snapshot; `rows` must be its complete eligible
/// source-role roster, not a per-page fragment. Validate all identity conflicts
/// across roles, including unproven competing observations. Remote scope is
/// exact, case-sensitive. No local/cloud matching by names, size, media bytes,
/// timestamps, master ID or count. No cloud-only assignment.
pub fn authorize(
    scope: &Scope,
    revision: &str,
    rows: &[PhoneRole],
    remote: &RemoteRole,
) -> Result<Ticket, Refusal> {
    if remote.stream_sha==[0;32] {return Err(Refusal::InvalidEvidence)}
    let uid=authorize_identity(scope,revision,rows,remote)?;
    Ok(Ticket{scope:scope.clone(),revision:revision.into(),uuid:uid,remote:remote.clone()})
}
/// Metadata-only preflight: returns exact mapped UUID, not a publication
/// ticket or byte proof. Used before an authenticated transport fetch.
fn authorize_identity(scope:&Scope,revision:&str,rows:&[PhoneRole],remote:&RemoteRole)->Result<String,Refusal>{
    if !opaque(revision)
        || rows.len() > LIMIT
        || ![&remote.logical_guid, &remote.master, &remote.generation]
            .into_iter()
            .all(|x| opaque(x))
        || !remote.original
        || remote.size == 0
        || remote.size > MAX_SIZE
    {
        return Err(Refusal::InvalidEvidence);
    }
    if (
        remote.account.as_str(),
        remote.library.as_str(),
        remote.zone.as_str(),
    ) != (
        scope.account.as_str(),
        scope.library.as_str(),
        scope.zone.as_str(),
    ) {
        return Err(Refusal::ScopeMismatch);
    }
    let mut by_uuid: HashMap<String, HashSet<&str>> = HashMap::new();
    let mut by_guid: HashMap<&str, HashSet<String>> = HashMap::new();
    let mut roles = HashSet::new();
    let mut ambiguous = HashSet::new();
    let mut candidate = None;
    for row in rows {
        if &row.scope != scope {
            return Err(Refusal::ScopeMismatch);
        }
        let uid = uuid(&row.uuid).ok_or(Refusal::InvalidEvidence)?;
        if !roles.insert((uid.clone(), row.role)) {
            ambiguous.insert(uid.clone());
        }
        if let Some(guid) = row.logical_guid.as_deref() {
            if !opaque(guid) {
                return Err(Refusal::InvalidEvidence);
            }
            by_uuid.entry(uid.clone()).or_default().insert(guid);
            by_guid.entry(guid).or_default().insert(uid.clone());
            if guid == remote.logical_guid && row.role == remote.role && row.mapping_proven {
                candidate = Some((uid, row.state));
            }
        } else if row.mapping_proven {
            return Err(Refusal::InvalidEvidence);
        }
    }
    for (uid, guids) in by_uuid {
        if guids.len() > 1 {
            ambiguous.insert(uid);
        }
    }
    for uids in by_guid.values() {
        if uids.len() > 1 {
            ambiguous.extend(uids.iter().cloned());
        }
    }
    let (uid, state) = candidate.ok_or(Refusal::Unmapped)?;
    if ambiguous.contains(&uid) {
        return Err(Refusal::Ambiguous);
    }
    if state != LocalState::NeverSavedCloud {
        return Err(Refusal::AlreadySavedOrRemoved);
    }
    Ok(uid)
}
/// Call under the *real* native writer gate and physical archive lease before
/// final publication. This pure check does not acquire either; no native
/// integration exists yet. `current_rows` must reflect tombstones and current
/// verified local history, not stale cached scan state.
pub fn revalidate(
    ticket: &Ticket,
    scope: &Scope,
    revision: &str,
    current_rows: &[PhoneRole],
    remote: &RemoteRole,
    cancelled: bool,
) -> Result<(), Refusal> {
    if cancelled {
        return Err(Refusal::Cancelled);
    }
    if &ticket.scope != scope || ticket.revision != revision {
        return Err(Refusal::Stale);
    }
    if &authorize(scope, revision, current_rows, remote)? != ticket {
        return Err(Refusal::Stale);
    }
    Ok(())
}
/// A full independent read of already downloaded synthetic stage bytes. Hash
/// must be independently provided by a trusted original stream observation;
/// never an ETag, opaque generation, size or a caller UI-supplied digest.
/// This function does not prove remote provenance, physical file identity or
/// settle history. Native Store must repeat size/hash on its held stage.
pub fn verify_stream(
    ticket: &Ticket,
    mut reader: impl Read,
    mut cancelled: impl FnMut() -> bool,
) -> Result<(), Refusal> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    let mut got = 0u64;
    loop {
        if cancelled() {
            return Err(Refusal::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|_| Refusal::ReadFailed)?;
        if n == 0 {
            break;
        }
        got = got.checked_add(n as u64).ok_or(Refusal::Integrity)?;
        if got > ticket.remote.size {
            return Err(Refusal::Integrity);
        }
        hasher.update(&buf[..n]);
    }
    if cancelled() {
        return Err(Refusal::Cancelled);
    }
    let sha: [u8; 32] = hasher.finalize().into();
    if got != ticket.remote.size || sha != ticket.remote.stream_sha {
        return Err(Refusal::Integrity);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Store, StoreError};
    use std::io::Cursor;
    const U1: &str = "11111111-1111-1111-1111-111111111111";
    const U2: &str = "22222222-2222-2222-2222-222222222222";
    const BYTES: &[u8] = b"synthetic original fixture";
    fn scope() -> Scope {
        Scope::from_evidence("phone-a", [1; 32], "account", "personal", "zone", 1).unwrap()
    }
    fn row(uid: &str, guid: &str, role: Role) -> PhoneRole {
        PhoneRole {
            scope: scope(),
            uuid: uid.into(),
            logical_guid: Some(guid.into()),
            role,
            mapping_proven: true,
            state: LocalState::NeverSavedCloud,
        }
    }
    fn remote(role: Role) -> RemoteRole {
        RemoteRole {
            account: "account".into(),
            library: "personal".into(),
            zone: "zone".into(),
            logical_guid: "logical-a".into(),
            master: "master".into(),
            generation: "v1".into(),
            role,
            original: true,
            size: BYTES.len() as u64,
            stream_sha: Sha256::digest(BYTES).into(),
        }
    }
    #[test]
    fn exact_scope_and_role() {
        let s = scope();
        let rows = [row(U1, "logical-a", Role::Still)];
        let mut r = remote(Role::Still);
        assert!(authorize(&s, "revision", &rows, &r).is_ok());
        r.logical_guid = "master".into();
        assert!(matches!(
            authorize(&s, "revision", &rows, &r),
            Err(Refusal::Unmapped)
        ));
        r.logical_guid = "LOGICAL-A".into();
        assert!(matches!(
            authorize(&s, "revision", &rows, &r),
            Err(Refusal::Unmapped)
        ));
        r.logical_guid = "logical-a".into();
        r.role = Role::LiveMotion;
        assert!(matches!(
            authorize(&s, "revision", &rows, &r),
            Err(Refusal::Unmapped)
        ));
        r.role = Role::Still;
        r.account = "other".into();
        assert!(matches!(
            authorize(&s, "revision", &rows, &r),
            Err(Refusal::ScopeMismatch)
        ));
        r.account = "account".into();
        r.library = "shared".into();
        assert!(matches!(
            authorize(&s, "revision", &rows, &r),
            Err(Refusal::ScopeMismatch)
        ));
        r.library = "personal".into();
        let mut wrong_rows = rows.clone();
        wrong_rows[0].scope.archive = [2; 32];
        assert!(matches!(
            authorize(&s, "revision", &wrong_rows, &r),
            Err(Refusal::ScopeMismatch)
        ));
    }
    #[test]
    fn cross_role_conflicts() {
        let s = scope();
        let r = remote(Role::Still);
        let a = row(U1, "logical-a", Role::Still);
        let mut uncertain = row(U2, "logical-a", Role::LiveMotion);
        uncertain.mapping_proven = false;
        for other in [
            row(U1, "different", Role::LiveMotion),
            row(U2, "logical-a", Role::LiveMotion),
            uncertain,
            a.clone(),
        ] {
            assert!(matches!(
                authorize(&s, "rev", &[a.clone(), other], &r),
                Err(Refusal::Ambiguous)
            ));
        }
        assert!(authorize(&s, "rev", &[a, row(U1, "logical-a", Role::LiveMotion)], &r).is_ok());
    }
    #[test]
    fn stale_cancel_and_shared_history() {
        let s = scope();
        let r = remote(Role::Still);
        let rows = [row(U1, "logical-a", Role::Still)];
        let t = authorize(&s, "rev", &rows, &r).unwrap();
        assert!(revalidate(&t, &s, "rev", &rows, &r, false).is_ok());
        let mut other = s.clone();
        other.archive = [2; 32];
        assert_eq!(
            revalidate(&t, &other, "rev", &rows, &r, false),
            Err(Refusal::Stale)
        );
        let mut other = s.clone();
        other.epoch += 1;
        assert_eq!(
            revalidate(&t, &other, "rev", &rows, &r, false),
            Err(Refusal::Stale)
        );
        assert_eq!(
            revalidate(&t, &s, "other", &rows, &r, false),
            Err(Refusal::Stale)
        );
        assert_eq!(
            revalidate(&t, &s, "rev", &rows, &r, true),
            Err(Refusal::Cancelled)
        );
        let mut changed = rows.clone();
        changed[0].state = LocalState::PresentVerified;
        assert_eq!(
            revalidate(&t, &s, "rev", &changed, &r, false),
            Err(Refusal::AlreadySavedOrRemoved)
        );
        changed[0].state = LocalState::RemovedOrUnknown;
        assert_eq!(
            revalidate(&t, &s, "rev", &changed, &r, false),
            Err(Refusal::AlreadySavedOrRemoved)
        );
        let mut r2 = r.clone();
        r2.generation = "v2".into();
        assert_eq!(
            revalidate(&t, &s, "rev", &rows, &r2, false),
            Err(Refusal::Stale)
        );
    }
    #[test]
    fn competing_native_fixture_history_prevents_publication() {
        let s = scope();
        let r = remote(Role::Still);
        let rows = [row(U1, "logical-a", Role::Still)];
        let ticket = authorize(&s, "rev", &rows, &r).unwrap();
        let gate = std::sync::Mutex::new(rows);
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        verify_stream(&ticket, Cursor::new(BYTES), || false).unwrap();
        // Synthetic stand-in for USB finishing while cloud downloaded. Real
        // importer must use its actual gate and native durable catalog proof.
        {
            let mut state = gate.lock().unwrap();
            state[0].state = LocalState::PresentVerified;
        }
        let state = gate.lock().unwrap();
        let denied = revalidate(&ticket, &s, "rev", &*state, &r, false);
        assert_eq!(denied, Err(Refusal::AlreadySavedOrRemoved));
        assert!(!store.root().join("imported/fixture.bin").exists());
    }
    #[test]
    fn checked_bytes_and_native_store_fixture_no_overwrite() {
        let s = scope();
        let r = remote(Role::Still);
        let rows = [row(U1, "logical-a", Role::Still)];
        let t = authorize(&s, "rev", &rows, &r).unwrap();
        assert_eq!(verify_stream(&t, Cursor::new(BYTES), || false), Ok(()));
        assert_eq!(
            verify_stream(&t, Cursor::new(&BYTES[..3]), || false),
            Err(Refusal::Integrity)
        );
        assert_eq!(
            verify_stream(&t, Cursor::new(vec![0; BYTES.len()]), || false),
            Err(Refusal::Integrity)
        );
        assert_eq!(
            verify_stream(&t, Cursor::new(BYTES), || true),
            Err(Refusal::Cancelled)
        );
        // Test-only existing Store usage, no production path generation or
        // catalog mutation. The same derived fixture digest is verified again.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let digest = r
            .stream_sha
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect::<String>();
        let path = "imported/fixture.bin";
        assert!(matches!(
            store.publish_checked(Cursor::new(vec![0; BYTES.len()]), path, r.size, &digest),
            Err(StoreError::HashMismatch { .. })
        ));
        assert!(!dir.path().join(path).exists());
        let first = store
            .publish_checked(Cursor::new(BYTES), path, r.size, &digest)
            .unwrap();
        let replay = store
            .publish_checked(Cursor::new(BYTES), path, r.size, &digest)
            .unwrap();
        assert_eq!(first, replay);
        let diff = vec![9; BYTES.len()];
        let diff_sha: [u8; 32] = Sha256::digest(&diff).into();
        let diff_digest = diff_sha
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect::<String>();
        assert!(matches!(
            store.publish_checked(Cursor::new(diff), path, r.size, &diff_digest),
            Err(StoreError::OverwriteForbidden(_))
        ));
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), BYTES);
    }
}
