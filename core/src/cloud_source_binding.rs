//! Disabled native-only source binding and commit seam.
//! No V3 count/stage proof can construct these authority-bearing values.
//! Future reviewed provider and native owner dialog must mint them internally.
use super::*;
use crate::apple_archive_bindings::BindingRecord;

#[path="cloud_only_writer.rs"]
mod cloud_only_writer;
pub use cloud_only_writer::{OwnedCloudArchive,PreparedCloudOnly};
#[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-v4-archive"))]
#[path="cloud_batch_authority.rs"]
mod batch_authority;
#[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-v4-archive"))]
pub use batch_authority::{BatchAuthority,NativeWriterLender,TrustedCloudRoster};
type Key = [u8; 32];
fn hex(key: &Key) -> String {
    key.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn decode_sha(s:&str)->Result<Key,IngestError>{
    if !committed_id(s){return Err(IngestError::Journal)}
    let mut bytes=[0;32];
    for(i,pair)in s.as_bytes().chunks_exact(2).enumerate(){
        bytes[i]=std::str::from_utf8(pair).ok().and_then(|x|u8::from_str_radix(x,16).ok()).ok_or(IngestError::Journal)?;
    }
    Ok(bytes)
}
fn committed_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && s.as_bytes().iter().any(|b| *b != b'0')
}

/// Exact authenticated private worker session and stable HMAC commitments.
/// Only a reviewed authenticated principal/zone verifier may construct this.
/// No email, renderer path, count, locally hashed stage or raw cloud ID.
#[derive(PartialEq, Eq, Clone)]
pub struct AuthenticatedSource {
    operation: Key,
    native_scope: Key,
    epoch: u64,
    // All stable per binding, no raw DSID/library/zone.
    account: Key,
    library: Key,
    zone: Key,
}
impl AuthenticatedSource {
    fn valid(&self) -> bool {
        self.epoch > 0 && [self.operation, self.native_scope, self.account, self.library, self.zone]
            .iter().all(|v| *v != [0; 32])
    }
}
/// Private owner confirmation from a trusted native dialog, not a renderer
/// boolean. Future constructor requires native owner action for exact offer.
pub struct NativeSourceConsent { challenge: String }

/// Native complete coherent roster only. GUID values in this roster must be
/// committed using the same exact keyed/domain-separated logical-ID rule as
/// the authenticated source. Missing or conflicting mapping is not repaired
/// by filenames, size, hashes or counts.
#[derive(Clone)]
pub struct PhoneSnapshot {
    revision: String,
    rows: Vec<PhoneRole>,
    blocked_guids:Vec<String>,
}
/// Immutable original description as returned by a reviewed provider with
/// independent expected byte checksum. No V3 opaque upload signature can
/// stand in for this. Initially ordinary stills only.
pub struct OriginalCandidate {
    context: AuthenticatedSource,
    remote: RemoteRole,
    format: OriginalFormat,
}
/// Held file from a separately authenticated verified original transfer.
/// In particular, a local stage SHA agreement alone cannot mint this type.
pub struct IndependentStage {
    context: AuthenticatedSource,
    original: VerifiedOriginal,
}

fn enrolled(registry: &Registry, token: &str) -> Result<BindingRecord, IngestError> {
    if !committed_id(token) { return Err(IngestError::Authority); }
    let mut records = registry.records().map_err(|_| IngestError::Authority)?.into_iter()
        .filter(|r| r.token == token);
    let record = records.next().ok_or(IngestError::Authority)?;
    if records.next().is_some() { return Err(IngestError::Authority); }
    Ok(record)
}
/// Read-only review, with the active native archive/correct existing catalog
/// and jobs references supplied by the trusted app state (not UI input).
/// No cloud journal creation or archive mutation occurs before approval.
pub struct SourceOffer {
    context: AuthenticatedSource,
    scope: Scope,
    binding: String,
    archive: ArchiveGuard,
    device: Enrollment,
    challenge: String,
    reactivation_epoch:Option<u64>,
}
impl SourceOffer {
    pub fn review(registry: &Registry, binding: &str, active: &ArchiveGuard,
        catalog: &Catalog, jobs: &JobManager, context: AuthenticatedSource)
        -> Result<Self, IngestError> {
        if !context.valid() { return Err(IngestError::Authority); }
        let registered = enrolled(registry, binding)?;
        let archive = ArchiveGuard::open(&registered.archive).map_err(|_| IngestError::Archive)?;
        if !archive.same_physical_root(active) { return Err(IngestError::Authority); }
        let (native,_) = registry.cloud_linked_scope(&registered.device, &archive, catalog, jobs)
            .map_err(|_| IngestError::Authority)?;
        let (identity, epoch) = registry.cloud_ingest_scope(&registered.device, &archive, catalog, jobs)
            .map_err(|_| IngestError::Authority)?;
        if native != context.native_scope || epoch != context.epoch {
            return Err(IngestError::Stale);
        }
        let scope = Scope::from_evidence(registered.device.device_id(), identity,
            &hex(&context.account), &hex(&context.library), &hex(&context.zone), epoch)
            .map_err(|_| IngestError::Authority)?;
        let stable = scope_key(&scope);
        let reactivation_epoch=registry.cloud_reactivation_epoch(&archive,&stable,Some(&registered.device)).ok().flatten();
        let challenge = digest(b"iPixly native source consent v1", &[
            binding.as_bytes(), stable.as_bytes(), &native, &epoch.to_le_bytes(), &context.operation,&reactivation_epoch.unwrap_or(0).to_le_bytes()]);
        Ok(Self {context,scope,binding:binding.into(),archive,device:registered.device,challenge,reactivation_epoch})
    }
    fn current(&self, registry: &Registry, active: &ArchiveGuard, catalog: &Catalog, jobs: &JobManager) -> bool {
        let Ok(r) = enrolled(registry, &self.binding) else {return false};
        let Ok(held) = ArchiveGuard::open(&r.archive) else {return false};
        self.archive.same_physical_root(&held) && self.archive.same_physical_root(active)
            && self.device.device_id() == r.device.device_id()
            && registry.cloud_linked_scope(&r.device, &held, catalog, jobs).ok() == Some((self.context.native_scope,self.context.epoch))
            && registry.cloud_ingest_scope(&r.device, &held, catalog, jobs).ok()
                == Some((self.scope.archive, self.scope.epoch))
    }
    pub fn approve(self, consent: NativeSourceConsent, registry: &Registry,
        active: &ArchiveGuard, catalog: &Catalog, jobs: &JobManager)
        -> Result<ApprovedSource, IngestError> {
        if consent.challenge != self.challenge || !self.current(registry, active, catalog, jobs)
            ||registry.cloud_reactivation_epoch(&self.archive,&scope_key(&self.scope),Some(&self.device)).ok().flatten()!=self.reactivation_epoch {
            return Err(IngestError::Authority);
        }
        Ok(ApprovedSource { offer: self })
    }
}
pub struct ApprovedSource { offer: SourceOffer }
/// Exact authenticated source metadata and operation-bound signed URL
/// resource grant commitment. Remote stream_sha is zero until staging;
/// metadata-only preflight never creates a publication ticket.
#[derive(PartialEq,Eq,Clone)]
pub struct TransportCandidate {
    context:AuthenticatedSource,remote:RemoteRole,format:OriginalFormat,resource_token:Key,resource_grant:Key,capture_utc_ms:Option<i64>,
}
pub struct PreparedTransport {
    candidate:TransportCandidate,snapshot:PhoneSnapshot,uid:String,
}
/// Private factory's completed, validated HTTPS response proof. The factory
/// must establish exact full-object range/length/identity coding and allowed
/// media MIME and original resource selection under the exact signed grant;
/// no renderer boolean, arbitrary file/path or V3 local SHA can mint it.
pub struct TransportStage {
    candidate:TransportCandidate,file:File,received_size:u64,parent_sha:Key,
}
pub struct PreparedOriginal {
    context: AuthenticatedSource,
    ticket: Ticket,
    snapshot: PhoneSnapshot,
    format: OriginalFormat,
}
impl ApprovedSource {
    fn check_snapshot(&self, snapshot: &PhoneSnapshot) -> Result<(), IngestError> {
        if !committed_id(&snapshot.revision) || snapshot.rows.len()+snapshot.blocked_guids.len() > super::super::LIMIT
            ||snapshot.blocked_guids.iter().any(|g|!committed_id(g))
            || snapshot.rows.iter().any(|r| r.scope != self.offer.scope ||
                r.logical_guid.as_deref().is_some_and(|g| !committed_id(g))) {
            return Err(IngestError::Stale);
        }
        Ok(())
    }
    pub fn prepare(&self, candidate: OriginalCandidate, snapshot: PhoneSnapshot) -> Result<PreparedOriginal, IngestError> {
        self.check_snapshot(&snapshot)?;
        if candidate.context != self.offer.context
            || candidate.remote.role != Role::Still
            || candidate.format.extension(Role::Still).is_none()
            || [&candidate.remote.logical_guid,&candidate.remote.master,&candidate.remote.generation]
                .iter().any(|s| !committed_id(s)) {
            return Err(IngestError::Authority);
        }
        let ticket = authorize(&self.offer.scope, &snapshot.revision, &snapshot.rows, &candidate.remote)
            .map_err(|_| IngestError::Stale)?;
        Ok(PreparedOriginal {context:candidate.context,ticket,snapshot,format:candidate.format})
    }
    /// Preflight only: exact provider metadata, signed URL grant commitment
    /// and mapped role before GET. No invented nonzero checksum.
    pub fn prepare_transport(&self,candidate:TransportCandidate,snapshot:PhoneSnapshot)
        -> Result<PreparedTransport,IngestError>{
        self.check_snapshot(&snapshot)?;
        if candidate.context!=self.offer.context||snapshot.blocked_guids.contains(&candidate.remote.logical_guid)||candidate.remote.role==Role::LiveMotion
            ||candidate.remote.stream_sha!=[0;32]||candidate.resource_token==[0;32]||candidate.resource_grant==[0;32]
            ||candidate.format.extension(candidate.remote.role).is_none()
            ||[&candidate.remote.logical_guid,&candidate.remote.master,&candidate.remote.generation]
                .iter().any(|s|!committed_id(s)){return Err(IngestError::Authority)}
        let uid=super::super::authorize_identity(&self.offer.scope,&snapshot.revision,&snapshot.rows,&candidate.remote)
            .map_err(|_|IngestError::Stale)?;
        Ok(PreparedTransport{candidate,snapshot,uid})
    }
    /// Metadata-only mapped prior receipt. Never download an already saved
    /// role whose exact scoped transport history and current local SHA agree.
    /// Native USB/Wi-Fi history can only defer, not fabricate a cloud receipt.
    fn classify_mapped_transport(&self,owner:&OwnedCloudArchive,candidate:&TransportCandidate,current:&PhoneSnapshot,
        registry:&Registry,active:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager,install:&Path,
        loan:Option<&metadata::BorrowedArchiveLease<'_>>,people:Option<&std::collections::BTreeMap<String,Vec<crate::catalog::AppleCollectionTag>>>,mut cancelled:impl FnMut()->bool)->Result<Option<Key>,IngestError>{
        if cancelled(){return Err(IngestError::Cancelled)}
        let mut checked=current.clone();
        for row in &mut checked.rows{
            if row.scope==self.offer.scope&&row.logical_guid.as_deref()==Some(candidate.remote.logical_guid.as_str())
                &&row.role==candidate.remote.role&&row.state==LocalState::PresentVerified{
                row.state=LocalState::NeverSavedCloud;
            }
        }
        let p=self.prepare_transport(candidate.clone(),checked)?;
        if !self.offer.current(registry,active,catalog,jobs){return Err(IngestError::Authority)}
        let scope=ApprovedCloudScope{scope:self.offer.scope.clone()};
        let mut w=CloudWriter::open_with_lease(self.offer.archive.root(),install,registry,&self.offer.device,&scope,loan)?;
        let key=digest(b"iPixly cloud role v1",&[scope_key(&self.offer.scope).as_bytes(),
            candidate.remote.logical_guid.as_bytes(),role_code(candidate.remote.role).as_bytes()]);
        let stored=w.jobs.cloud_prior_transport_sha(&key,&scope_key(&self.offer.scope)).map_err(|_|IngestError::Unresolved)?;
        let Some(stored)=stored else{
            // Exact prior native history is not a trusted cloud receipt.
            if w.jobs.cloud_native_history(self.offer.device.device_id(),&p.uid).map_err(|_|IngestError::Journal)?
                ||current.rows.iter().any(|r|r.logical_guid.as_deref()==Some(candidate.remote.logical_guid.as_str())
                    &&r.role==candidate.remote.role&&r.state!=LocalState::NeverSavedCloud){
                return Err(IngestError::Conflict)
            }
            return Ok(None)
        };
        let sha=decode_sha(&stored)?;
        // A previously published cloud-only original may gain an exact
        // iPhone mapping later. Its source-version commitment was built
        // without a phone UUID. Require that ORIGINAL commitment first.
        let prior=owner.record(candidate,sha)?;
        if prior.scope_key!=scope_key(&self.offer.scope)||prior.role_key!=key{return Err(IngestError::Authority)}
        if w.catalog.cloud_alias_prior(&prior).map_err(|_|IngestError::Archive)?==Some(true){
            let exact=self.prepare_transport(candidate.clone(),current.clone())?;
            let device=self.offer.device.device_id();
            if exact.uid!=p.uid||candidate.remote.role!=Role::Still
                ||w.jobs.cloud_native_history(device,&exact.uid).map_err(|_|IngestError::Journal)?
                ||w.jobs.cloud_completed_prior(&prior).map_err(|_|IngestError::Journal)?!=Some(true)
                ||!w.current()||!owner.current(registry,catalog,jobs)
                ||!verify_retained(&w.store,&w.catalog,&prior,&mut cancelled)?{
                return Err(IngestError::Unresolved)
            }
            if cancelled()||!w.current()||!owner.current(registry,catalog,jobs){return Err(IngestError::Cancelled)}
            w.catalog.cloud_record_provider_date(&prior,candidate.capture_utc_ms).map_err(|_|IngestError::Archive)?;
            if let Some(tags)=people.and_then(|m|m.get(&exact.uid)){
                w.catalog.link_exact_cloud_people(device,&exact.uid,&prior,tags).map_err(|_|IngestError::Archive)?;
            }
            return Ok(Some(sha))
        }
        let mut remote=candidate.remote.clone();remote.stream_sha=sha;
        let ticket=authorize(&self.offer.scope,&p.snapshot.revision,&p.snapshot.rows,&remote).map_err(|_|IngestError::Stale)?;
        if ticket.uuid!=p.uid{return Err(IngestError::Stale)}
        if w.recover_receipt_with_tier(&ticket,&p.snapshot.revision,&p.snapshot.rows,&remote,candidate.format,
            ProofTier::AuthenticatedTransport,&mut cancelled)?==Some(IngestOutcome::AlreadyPresent){
            let record=record_with_tier(&ticket,candidate.format,ProofTier::AuthenticatedTransport)?;
            w.catalog.cloud_record_provider_date(&record,candidate.capture_utc_ms).map_err(|_|IngestError::Archive)?;
            if !cancelled()&&w.current(){
                if let Some(tags)=people.and_then(|m|m.get(&ticket.uuid)){
                    let _=w.catalog.link_cloud_mapped_person_collections(self.offer.device.device_id(),&record,tags);
                }
            }
            Ok(Some(sha))
        }else{Err(IngestError::Unresolved)}
    }
    /// Authenticated full transport, not independent Apple content checksum.
    /// Factory must mint TransportStage only from exact authenticated resource
    /// selection, signed URL, reviewed complete HTTPS range/MIME/length,
    /// retained physical file and independent parent SHA. No V3 conversion.
    /// Rehash the held stage before writing and retain proof tier durably.
    pub fn commit_transport(&self,prepared:PreparedTransport,stage:TransportStage,
        current:&PhoneSnapshot,registry:&Registry,active:&ArchiveGuard,catalog:&Catalog,
        jobs:&JobManager,install:&Path,cancelled:impl FnMut()->bool)
        -> Result<IngestOutcome,IngestError>{
        self.commit_transport_with_lease(prepared,stage,current,registry,active,catalog,jobs,install,None,None,cancelled)
    }
    fn commit_transport_with_lease(&self,prepared:PreparedTransport,mut stage:TransportStage,
        current:&PhoneSnapshot,registry:&Registry,active:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager,
        install:&Path,loan:Option<&metadata::BorrowedArchiveLease<'_>>,people:Option<&std::collections::BTreeMap<String,Vec<crate::catalog::AppleCollectionTag>>>,mut cancelled:impl FnMut()->bool)
        -> Result<IngestOutcome,IngestError>{
        if cancelled(){return Err(IngestError::Cancelled)}
        self.check_snapshot(current)?;
        if prepared.snapshot.revision!=current.revision||prepared.snapshot.rows!=current.rows||prepared.snapshot.blocked_guids!=current.blocked_guids
            ||prepared.candidate!=stage.candidate||stage.candidate.context!=self.offer.context
            ||!self.offer.current(registry,active,catalog,jobs){
            return Err(IngestError::Stale)
        }
        if stage.received_size!=prepared.candidate.remote.size||stage.parent_sha==[0;32]{
            return Err(IngestError::Integrity)
        }
        let mut remote=prepared.candidate.remote.clone();
        // This SHA is local transport evidence, NOT an Apple expected digest.
        // Final ticket and durable journal distinguish this proof tier.
        remote.stream_sha=stage.parent_sha;
        let ticket=authorize(&self.offer.scope,&current.revision,&current.rows,&remote)
            .map_err(|_|IngestError::Stale)?;
        if ticket.uuid!=prepared.uid{return Err(IngestError::Stale)}
        let meta=stage.file.metadata().map_err(|_|IngestError::Integrity)?;
        if !meta.is_file()||meta.len()!=remote.size{return Err(IngestError::Integrity)}
        stage.file.seek(SeekFrom::Start(0)).map_err(|_|IngestError::Integrity)?;
        verify_stream(&ticket,&mut stage.file,&mut cancelled)
            .map_err(|_|if cancelled(){IngestError::Cancelled}else{IngestError::Integrity})?;
        if cancelled()||!self.offer.current(registry,active,catalog,jobs){return Err(IngestError::Cancelled)}
        registry.claim_cloud_owner_with_consent(&self.offer.archive,&scope_key(&self.offer.scope),Some(&self.offer.device),catalog,jobs,install,self.offer.reactivation_epoch,Some((self.offer.context.account,self.offer.context.library,self.offer.context.zone)))
            .map_err(|_|IngestError::Authority)?;
        let scope=ApprovedCloudScope{scope:self.offer.scope.clone()};
        let mut writer=CloudWriter::open_with_lease(self.offer.archive.root(),install,registry,&self.offer.device,&scope,loan)?;
        let mut original=VerifiedOriginal{file:stage.file,remote,format:stage.candidate.format,visible:true};
        let outcome=writer.ingest_with_tier(&ticket,&current.revision,&current.rows,&mut original,&mut cancelled,
            false,ProofTier::AuthenticatedTransport)?;
        let record=record_with_tier(&ticket,stage.candidate.format,ProofTier::AuthenticatedTransport)?;
        writer.catalog.cloud_record_provider_date(&record,stage.candidate.capture_utc_ms).map_err(|_|IngestError::Archive)?;
        if !cancelled()&&writer.current(){
            if let Some(tags)=people.and_then(|m|m.get(&ticket.uuid)){
                let _=writer.catalog.link_cloud_mapped_person_collections(self.offer.device.device_id(),&record,tags);
            }
        }
        Ok(outcome)
    }
    /// Uses the same OS lease as the ordinary importer. The existing app
    /// writer must release/lend its real lease in a future reviewed adapter;
    /// this function never starts a parallel writer and receives no path or
    /// principal from the renderer. No publication via V3 stage proof.
    pub fn commit(&self, prepared: PreparedOriginal, stage: IndependentStage,
        current: &PhoneSnapshot, registry: &Registry, active: &ArchiveGuard,
        catalog: &Catalog, jobs: &JobManager, install: &Path,
        mut cancelled: impl FnMut() -> bool) -> Result<IngestOutcome, IngestError> {
        if cancelled() {return Err(IngestError::Cancelled);}
        self.check_snapshot(current)?;
        if prepared.snapshot.revision != current.revision || prepared.snapshot.rows != current.rows || prepared.snapshot.blocked_guids!=current.blocked_guids
            || prepared.context != self.offer.context || stage.context != self.offer.context
            || prepared.ticket.remote != stage.original.remote || prepared.format != stage.original.format
            || !stage.original.visible || !self.offer.current(registry, active, catalog, jobs) {
            return Err(IngestError::Stale);
        }
        registry.claim_cloud_owner_with_consent(&self.offer.archive,&scope_key(&self.offer.scope),Some(&self.offer.device),catalog,jobs,install,self.offer.reactivation_epoch,Some((self.offer.context.account,self.offer.context.library,self.offer.context.zone)))
            .map_err(|_|IngestError::Authority)?;
        let scope = ApprovedCloudScope {scope:self.offer.scope.clone()};
        let mut writer = CloudWriter::open(self.offer.archive.root(), install, registry, &self.offer.device, &scope)?;
        writer.ingest(&prepared.ticket, &current.revision, &current.rows, stage.original, &mut cancelled)
    }
}

/// Independent iCloud archive selection, not a fake phone/device UUID.
/// The native owner has explicitly selected the already held archive and
/// created an operation nonce. This is a read-only offer; no archive
/// ownership or writer access until explicit consent/durable claim.
pub struct StandaloneSelection {
    archive: ArchiveGuard,
    identity: Key,
    operation: Key,
    wire_scope: Key,
    epoch:u64,
}
impl StandaloneSelection {
    pub fn review(registry:&Registry, selected:&ArchiveGuard, operation:Key)
        -> Result<Self,IngestError> {
        if operation==[0;32]{return Err(IngestError::Authority)}
        let archive=ArchiveGuard::open(selected.root()).map_err(|_|IngestError::Archive)?;
        if !archive.same_physical_root(selected){return Err(IngestError::Authority)}
        let identity=registry.cloud_standalone_identity(&archive).map_err(|_|IngestError::Authority)?;
        let (_,epoch)=registry.cloud_ui_scope(&archive).map_err(|_|IngestError::Authority)?;
        // Ephemeral wire scope, separate from stable owner/key identity.
        let mut h=Sha256::new();h.update(b"iPixly standalone review v1");h.update(identity);h.update(operation);h.update(epoch.to_le_bytes());
        let wire_scope=h.finalize().into();
        Ok(Self{archive,identity,operation,wire_scope,epoch})
    }
    pub fn authorize_source(self, context:AuthenticatedSource, registry:&Registry,
        selected:&ArchiveGuard) -> Result<StandaloneOffer,IngestError> {
        if !context.valid()||context.operation!=self.operation||context.native_scope!=self.wire_scope
            ||context.epoch!=self.epoch||!self.archive.same_physical_root(selected)
            ||registry.cloud_ui_scope(&self.archive).ok().map(|(_,e)|e)!=Some(self.epoch)
            ||registry.cloud_standalone_identity(&self.archive).ok()!=Some(self.identity){
            return Err(IngestError::Authority)
        }
        // Stable owner/account/physical scope fingerprint. No renderer email,
        // device ID, fake Apple UUID or operation nonce in durable identity.
        let durable=digest(b"iPixly standalone cloud binding v1",&[
            &self.identity,&context.account,&context.library,&context.zone]);
        let reactivation_epoch=registry.cloud_reactivation_epoch(&self.archive,&durable,None).ok().flatten();
        let challenge=digest(b"iPixly standalone source consent v1",&[
            durable.as_bytes(),&context.operation,&context.native_scope,&reactivation_epoch.unwrap_or(0).to_le_bytes()]);
        Ok(StandaloneOffer{selection:self,context,durable,challenge,reactivation_epoch})
    }
}
pub struct StandaloneOffer {
    selection:StandaloneSelection,
    context:AuthenticatedSource,
    durable:String,
    challenge:String,
    reactivation_epoch:Option<u64>,
}
/// Sealed standalone enrollment approval; only the separate transactional
/// claim_ownership can grant cloud-only writer authority.
pub struct ApprovedStandalone { offer:StandaloneOffer }
impl StandaloneOffer {
    pub fn approve(self,consent:NativeSourceConsent,registry:&Registry,selected:&ArchiveGuard)
        -> Result<ApprovedStandalone,IngestError> {
        if consent.challenge!=self.challenge||!self.selection.archive.same_physical_root(selected)
            ||registry.cloud_standalone_identity(&self.selection.archive).ok()!=Some(self.selection.identity)
            ||registry.cloud_ui_scope(&self.selection.archive).ok().map(|(_,e)|e)!=Some(self.selection.epoch)
            ||registry.cloud_reactivation_epoch(&self.selection.archive,&self.durable,None).ok().flatten()!=self.reactivation_epoch{
            return Err(IngestError::Authority)
        }
        Ok(ApprovedStandalone{offer:self})
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::Write;
    const UID: &str = "11111111-1111-1111-1111-111111111111";
    const BYTES: &[u8] = b"synthetic independently verified original";
    struct Lab {
        _temp: tempfile::TempDir, root: PathBuf, install: PathBuf, registry: Registry,
        catalog: Catalog, jobs: JobManager, device: Enrollment, held: ArchiveGuard, token: String,
        context: AuthenticatedSource,
    }
    impl Lab {
        fn new() -> Self {
            let temp=tempfile::tempdir().unwrap();
            let root=temp.path().join("archive");std::fs::create_dir(&root).unwrap();
            let install=temp.path().join("install");
            let meta=metadata::prepare_local_metadata(&root,&install).unwrap();
            let catalog=Catalog::open(&meta.join("catalog.db")).unwrap();
            let jobs=JobManager::open(&meta.join("queue.db")).unwrap();
            let device=Enrollment::from_verified_usb("aabbcc",[7;32],"source._apple-mobdev2._tcp.local").unwrap();
            let held=ArchiveGuard::open(&root).unwrap();
            let mut registry=Registry::open(&temp.path().join("apple-archive-bindings.db")).unwrap();
            registry.bind_named(&device,&held,&catalog,&jobs,"Fixture phone",[2;32]).unwrap();
            let token=registry.records().unwrap().pop().unwrap().token;
            let (native_scope,_)=registry.cloud_linked_scope(&device,&held,&catalog,&jobs).unwrap();
            let (_,epoch)=registry.cloud_ingest_scope(&device,&held,&catalog,&jobs).unwrap();
            let context=AuthenticatedSource {operation:[1;32],native_scope,epoch,account:[3;32],library:[4;32],zone:[5;32]};
            Self{_temp:temp,root,install,registry,catalog,jobs,device,held,token,context}
        }
        fn offer(&self)->SourceOffer {
            SourceOffer::review(&self.registry,&self.token,&self.held,&self.catalog,&self.jobs,self.context.clone()).unwrap()
        }
        fn approve(&self)->ApprovedSource {
            let offer=self.offer();let c=NativeSourceConsent{challenge:offer.challenge.clone()};
            offer.approve(c,&self.registry,&self.held,&self.catalog,&self.jobs).unwrap()
        }
        fn snapshot(&self,s:&ApprovedSource)->PhoneSnapshot {
            PhoneSnapshot{revision:hex(&[11;32]),blocked_guids:vec![],rows:vec![PhoneRole{
                scope:s.offer.scope.clone(),uuid:UID.into(),logical_guid:Some(hex(&[6;32])),
                role:Role::Still,mapping_proven:true,state:LocalState::NeverSavedCloud}]}
        }
        fn candidate(&self)->OriginalCandidate {
            let remote=RemoteRole { account:hex(&self.context.account),library:hex(&self.context.library),
                zone:hex(&self.context.zone),logical_guid:hex(&[6;32]),master:hex(&[7;32]),generation:hex(&[8;32]),
                role:Role::Still,original:true,size:BYTES.len() as u64,stream_sha:Sha256::digest(BYTES).into()};
            OriginalCandidate{context:self.context.clone(),remote,format:OriginalFormat::Heic}
        }
        fn stage(&self,bytes:&[u8])->IndependentStage {
            let c=self.candidate();let mut file=tempfile::tempfile().unwrap();
            file.write_all(bytes).unwrap();file.seek(SeekFrom::Start(0)).unwrap();
            IndependentStage{context:self.context.clone(), original:VerifiedOriginal{file,remote:c.remote,format:c.format,visible:true}}
        }
        fn commit(&self,s:&ApprovedSource,p:PreparedOriginal,o:IndependentStage,current:&PhoneSnapshot)->Result<IngestOutcome,IngestError> {
            s.commit(p,o,current,&self.registry,&self.held,&self.catalog,&self.jobs,&self.install,||false)
        }
    }
    fn transport(l:&Lab)->TransportCandidate{
        let c=l.candidate();let mut remote=c.remote;remote.stream_sha=[0;32];
        TransportCandidate{context:c.context,remote,format:c.format,resource_token:[20;32],resource_grant:[21;32],capture_utc_ms:None}
    }
    fn received(l:&Lab,bytes:&[u8])->TransportStage{
        let mut file=tempfile::tempfile().unwrap();file.write_all(bytes).unwrap();
        // Synthetic parent receipt for the expected fixture payload.
        TransportStage{candidate:transport(l),file,received_size:bytes.len() as u64,parent_sha:Sha256::digest(BYTES).into()}
    }
    #[test]
    fn cloud_source_binding_exact_mapped_people_key_only_in_correct_archive(){
        use crate::catalog::{AppleCollectionKind,AppleCollectionTag,ApplePersonKeyPhoto};
        let l=Lab::new();let s=l.approve();let snapshot=l.snapshot(&s);
        let p=s.prepare_transport(transport(&l),snapshot.clone()).unwrap();
        let uid=p.uid.clone();let person="22222222-2222-2222-2222-222222222222";
        let tag=AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:person.into(),title:"Synthetic person".into(),key_photo:Some(ApplePersonKeyPhoto{source_asset_uuid:uid.clone(),is_this_photo:true,apple_crop:None})};
        let mut tags=std::collections::BTreeMap::new();tags.insert(uid,vec![tag.clone()]);
        assert_eq!(s.commit_transport_with_lease(p,received(&l,BYTES),&snapshot,&l.registry,&l.held,&l.catalog,&l.jobs,&l.install,None,Some(&tags),||false),Ok(IngestOutcome::Published));
        let album=l.catalog.apple_collections(AppleCollectionKind::Person).unwrap().pop().unwrap();let key=l.catalog.apple_person_key_photo_ids().unwrap()[&album.id];
        assert_eq!(l.catalog.album_items(album.id).unwrap()[0].asset_id,key);
        let ticket=authorize(&s.offer.scope,&snapshot.revision,&snapshot.rows,&l.candidate().remote).unwrap();let r=record_with_tier(&ticket,OriginalFormat::Heic,ProofTier::AuthenticatedTransport).unwrap();
        assert_eq!(l.catalog.link_cloud_mapped_person_collections("other-device",&r,&[tag.clone()]).unwrap(),0);
        let mut fake=tag;fake.key_photo.as_mut().unwrap().source_asset_uuid="33333333-3333-3333-3333-333333333333".into();
        assert!(l.catalog.link_cloud_mapped_person_collections(l.device.device_id(),&r,&[fake]).is_err());
        l.catalog.set_hidden(key,true).unwrap();assert!(l.catalog.apple_person_key_photo_ids().unwrap().is_empty());
    }
    #[test]
    fn cloud_source_binding_transport_tier_cannot_promote_or_overwrite(){
        let l=Lab::new();let s=l.approve();
        let commit=|stage:TransportStage|{
            let p=s.prepare_transport(transport(&l),l.snapshot(&s)).unwrap();
            s.commit_transport(p,stage,&l.snapshot(&s),&l.registry,&l.held,&l.catalog,&l.jobs,&l.install,||false)
        };
        let mut wrong=received(&l,BYTES);wrong.candidate.resource_grant=[22;32];
        assert_eq!(commit(wrong),Err(IngestError::Stale));
        assert_eq!(commit(received(&l,&BYTES[..5])),Err(IngestError::Integrity));
        assert_eq!(commit(received(&l,&vec![0;BYTES.len()])),Err(IngestError::Integrity));
        assert!(l.catalog.all_resources().unwrap().is_empty());
        assert_eq!(commit(received(&l,BYTES)),Ok(IngestOutcome::Published));
        let ticket=authorize(&s.offer.scope,&hex(&[11;32]),&l.snapshot(&s).rows,&l.candidate().remote).unwrap();
        let r=record_with_tier(&ticket,OriginalFormat::Heic,ProofTier::AuthenticatedTransport).unwrap();
        assert_eq!(l.catalog.cloud_alias(&r).unwrap(),Some(true));
        assert_eq!(l.jobs.cloud_journal_state(&r).unwrap().as_deref(),Some("done"));
        assert_eq!(commit(received(&l,BYTES)),Ok(IngestOutcome::AlreadyPresent));
        // Stronger receipt cannot be synthesized just because local SHA agrees.
        let p=s.prepare(l.candidate(),l.snapshot(&s)).unwrap();
        assert_eq!(l.commit(&s,p,l.stage(BYTES),&l.snapshot(&s)),Err(IngestError::Stale));
        let target=l.root.join(&r.rel);
        std::fs::write(&target,vec![1;BYTES.len()]).unwrap();
        // Same-size corruption is not a valid historical transport receipt.
        assert_eq!(commit(received(&l,BYTES)),Err(IngestError::Unresolved));
        assert_eq!(std::fs::read(&target).unwrap(),vec![1;BYTES.len()]);
    }
    #[test]
    fn cloud_source_binding_standalone_never_invents_phone_and_rejects_reserved_archive(){
        let mut l=Lab::new();
        assert!(StandaloneSelection::review(&l.registry,&l.held,[17;32]).is_err());
        let free=l._temp.path().join("independent");std::fs::create_dir(&free).unwrap();
        let selected=ArchiveGuard::open(&free).unwrap();
        let review=StandaloneSelection::review(&l.registry,&selected,[17;32]).unwrap();
        let mut context=l.context.clone();context.operation=review.operation;context.native_scope=review.wire_scope;context.epoch=1;
        let offer=review.authorize_source(context.clone(),&l.registry,&selected).unwrap();
        let durable=offer.durable.clone();let challenge=offer.challenge.clone();
        let a=offer.approve(NativeSourceConsent{challenge},&l.registry,&selected).unwrap();
        assert!(a.offer.context==context);
        let review=StandaloneSelection::review(&l.registry,&selected,[18;32]).unwrap();
        context.operation=review.operation;context.native_scope=review.wire_scope;
        let offer=review.authorize_source(context,&l.registry,&selected).unwrap();
        assert_eq!(offer.durable,durable);
        let c=NativeSourceConsent{challenge:offer.challenge.clone()};
        assert!(!free.join("imported").exists());
        // Actual phone enrollment between offer/approval revokes the proposal.
        let meta=metadata::prepare_local_metadata(&free,&l.install).unwrap();
        let cat=Catalog::open(&meta.join("catalog.db")).unwrap();let jobs=JobManager::open(&meta.join("queue.db")).unwrap();
        let phone=Enrollment::from_verified_usb("ddeeff",[8;32],"other._apple-mobdev2._tcp.local").unwrap();
        l.registry.bind_named(&phone,&selected,&cat,&jobs,"Other fixture",[2;32]).unwrap();
        assert!(offer.approve(c,&l.registry,&selected).is_err());
        l.registry.disable(&phone).unwrap();
        assert!(StandaloneSelection::review(&l.registry,&selected,[19;32]).is_err());
    }
    #[test]
    fn cloud_source_binding_consent_exact_account_session_and_physical_root() {
        let l=Lab::new();
        let wrong=Lab::new();
        let offer=l.offer();
        assert!(l.catalog.all_resources().unwrap().is_empty());
        assert!(!l.root.join("imported").exists());
        assert!(SourceOffer::review(&l.registry,&l.token,&wrong.held,&l.catalog,&l.jobs,l.context.clone()).is_err());
        let mut swapped=l.context.clone();swapped.account=[99;32];
        let other=SourceOffer::review(&l.registry,&l.token,&l.held,&l.catalog,&l.jobs,swapped).unwrap();
        assert_ne!(offer.challenge,other.challenge);
        let approval=NativeSourceConsent{challenge:offer.challenge};
        assert!(other.approve(approval,&l.registry,&l.held,&l.catalog,&l.jobs).is_err());
        assert!(l.catalog.all_resources().unwrap().is_empty());
        assert!(!l.root.join("imported").exists());
    }
    #[test]
    fn cloud_source_binding_exact_stage_receipt_and_replay() {
        let l=Lab::new();let s=l.approve();
        let p=s.prepare(l.candidate(),l.snapshot(&s)).unwrap();
        assert_eq!(l.commit(&s,p,l.stage(BYTES),&l.snapshot(&s)),Ok(IngestOutcome::Published));
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);
        let p=s.prepare(l.candidate(),l.snapshot(&s)).unwrap();
        assert_eq!(l.commit(&s,p,l.stage(BYTES),&l.snapshot(&s)),Ok(IngestOutcome::AlreadyPresent));
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);
        let mut other=l.context.clone();other.account=[99;32];
        let offer=SourceOffer::review(&l.registry,&l.token,&l.held,&l.catalog,&l.jobs,other).unwrap();
        let c=NativeSourceConsent{challenge:offer.challenge.clone()};
        let other=offer.approve(c,&l.registry,&l.held,&l.catalog,&l.jobs).unwrap();
        let mut forged=l.candidate();forged.context=other.offer.context.clone();forged.remote.account=hex(&other.offer.context.account);
        let p=other.prepare(forged,l.snapshot(&other)).unwrap();
        let mut stage=l.stage(BYTES);stage.context=other.offer.context.clone();stage.original.remote.account=hex(&other.offer.context.account);
        assert_eq!(l.commit(&other,p,stage,&l.snapshot(&other)),Err(IngestError::Authority));
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);
    }
    #[test]
    fn cloud_source_binding_stale_snapshot_session_role_hold_and_integrity_refused() {
        let l=Lab::new();let s=l.approve();
        let mut c=l.candidate();c.context.operation=[9;32];
        assert!(s.prepare(c,l.snapshot(&s)).is_err());
        let mut c=l.candidate();c.remote.role=Role::LiveMotion;
        assert!(s.prepare(c,l.snapshot(&s)).is_err());
        let mut c=l.candidate();c.remote.master="raw-not-a-commitment".into();
        assert!(s.prepare(c,l.snapshot(&s)).is_err());
        let p=s.prepare(l.candidate(),l.snapshot(&s)).unwrap();
        let mut current=l.snapshot(&s);current.rows[0].mapping_proven=false;
        assert_eq!(l.commit(&s,p,l.stage(BYTES),&current),Err(IngestError::Stale));
        let p=s.prepare(l.candidate(),l.snapshot(&s)).unwrap();
        let mut stage=l.stage(BYTES);stage.context.operation=[9;32];
        assert_eq!(l.commit(&s,p,stage,&l.snapshot(&s)),Err(IngestError::Stale));
        let p=s.prepare(l.candidate(),l.snapshot(&s)).unwrap();
        let wrong=vec![0;BYTES.len()];
        assert_eq!(l.commit(&s,p,l.stage(&wrong),&l.snapshot(&s)),Err(IngestError::Integrity));
        // The independent cloud owner lane can be paused without changing
        // the Wi-Fi lane. Wi-Fi pause alone is not cloud revocation.
        s.claim_ownership(&l.registry,&l.held,&l.catalog,&l.jobs,&l.install).unwrap();
        let (_,epoch)=l.registry.cloud_ui_scope(&l.held).unwrap();
        l.registry.set_cloud_paused(&l.held,epoch,true).unwrap();
        let p=s.prepare(l.candidate(),l.snapshot(&s)).unwrap();
        assert!(l.commit(&s,p,l.stage(BYTES),&l.snapshot(&s)).is_err());
        assert!(l.catalog.all_resources().unwrap().is_empty());
        l.registry.deactivate_cloud_owner_at(&l.held,epoch).unwrap();
        assert!(SourceOffer::review(&l.registry,&l.token,&l.held,&l.catalog,&l.jobs,l.context.clone()).is_err());
    }
}
