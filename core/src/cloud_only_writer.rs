//! Native cloud-only writer. No fabricated phone UUID, no renderer authority.
//! All real provider constructors remain outside this module and disabled.
use super::*;

struct PhoneOwner {device:Enrollment,scope:Scope}
/// Sealed durable source ownership from exact approved/reused native grant.
/// An operation/session nonce remains separate from the stable ledger key.
pub struct OwnedCloudArchive {
    archive:ArchiveGuard,pub(super) context:AuthenticatedSource,owner:String,owner_epoch:u64,
    phone:Option<PhoneOwner>,
}
pub struct PreparedCloudOnly {still:Option<Record>,candidate:TransportCandidate,snapshot:Option<PhoneSnapshot>,owner:String}
impl ApprovedSource {
    /// Same exact already-bound phone archive explicitly authorized for this
    /// cloud account. One durable grant also covers proven unmatched cloud IDs.
    pub fn claim_ownership(&self,registry:&Registry,active:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager,install:&Path)
        ->Result<OwnedCloudArchive,IngestError>{
        if !self.offer.current(registry,active,catalog,jobs){return Err(IngestError::Authority)}
        let archive=ArchiveGuard::open(self.offer.archive.root()).map_err(|_|IngestError::Archive)?;
        let owner=scope_key(&self.offer.scope);
        let epoch=registry.claim_cloud_owner_with_consent(&archive,&owner,Some(&self.offer.device),catalog,jobs,install,self.offer.reactivation_epoch,Some((self.offer.context.account,self.offer.context.library,self.offer.context.zone)))
            .map_err(|_|IngestError::Authority)?;
        Ok(OwnedCloudArchive{archive,context:self.offer.context.clone(),owner,owner_epoch:epoch,
            phone:Some(PhoneOwner{device:self.offer.device.clone(),scope:self.offer.scope.clone()})})
    }
}
impl SourceOffer {
    /// An existing exact durable owner needs no new consent on every login.
    /// Reauthorization of a changed account/physical binding is refused.
    pub fn reuse_owner(self,registry:&Registry,active:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager)
        ->Result<ApprovedSource,IngestError>{
        if !self.current(registry,active,catalog,jobs) || registry.current_cloud_owner(
            &self.archive,&scope_key(&self.scope),Some(&self.device)).is_err(){return Err(IngestError::Authority)}
        Ok(ApprovedSource{offer:self})
    }
}
impl ApprovedStandalone {
    pub fn claim_ownership(&self,registry:&Registry,selected:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager,install:&Path)
        ->Result<OwnedCloudArchive,IngestError>{
        if !self.offer.selection.archive.same_physical_root(selected){return Err(IngestError::Authority)}
        let archive=ArchiveGuard::open(selected.root()).map_err(|_|IngestError::Archive)?;
        let owner=self.offer.durable.clone();
        let epoch=registry.claim_cloud_owner_with_consent(&archive,&owner,None,catalog,jobs,install,self.offer.reactivation_epoch,Some((self.offer.context.account,self.offer.context.library,self.offer.context.zone))).map_err(|_|IngestError::Authority)?;
        Ok(OwnedCloudArchive{archive,context:self.offer.context.clone(),owner,owner_epoch:epoch,phone:None})
    }
}
impl StandaloneOffer {
    pub fn reuse_owner(self,registry:&Registry,selected:&ArchiveGuard)->Result<ApprovedStandalone,IngestError>{
        if !self.selection.archive.same_physical_root(selected)
            ||registry.current_cloud_owner(&self.selection.archive,&self.durable,None).is_err(){
            return Err(IngestError::Authority)
        }
        Ok(ApprovedStandalone{offer:self})
    }
}

impl OwnedCloudArchive {
    fn phone_device(&self)->Option<&Enrollment>{self.phone.as_ref().map(|p|&p.device)}
    fn writer_epoch(&self)->u64{self.phone.as_ref().map(|p|p.scope.epoch).unwrap_or(self.owner_epoch)}
    pub(super) fn current(&self,registry:&Registry,catalog:&Catalog,jobs:&JobManager)->bool{
        if registry.cloud_writer_owner(&self.archive,&self.owner,self.phone_device()).ok()!=Some(self.owner_epoch)
            ||catalog.has_foreign_cloud_owner(&self.owner).unwrap_or(true)
            ||jobs.has_foreign_cloud_owner(&self.owner,self.phone_device().map(Enrollment::device_id)).unwrap_or(true){
            return false
        }
        if let Some(p)=&self.phone{
            registry.cloud_linked_scope(&p.device,&self.archive,catalog,jobs).ok()==Some((self.context.native_scope,self.context.epoch))
                &&registry.cloud_ingest_scope(&p.device,&self.archive,catalog,jobs).ok()==Some((p.scope.archive,p.scope.epoch))
        }else{
            !catalog.has_foreign_apple_device("").unwrap_or(true)&&!jobs.has_foreign_apple_device("").unwrap_or(true)
        }
    }
    fn extension(c:&TransportCandidate)->Option<&'static str>{
        if c.remote.role==Role::LiveMotion&&c.format==OriginalFormat::Mov{Some("mov")}
        else{c.format.extension(c.remote.role)}
    }
    fn validate_candidate(&self,c:&TransportCandidate)->Result<(),IngestError>{
        if c.context!=self.context||c.remote.stream_sha!=[0;32]||c.resource_token==[0;32]||c.resource_grant==[0;32]
            ||!c.remote.original||c.remote.size==0||c.remote.size>super::super::super::MAX_SIZE
            ||Self::extension(c).is_none()
            ||c.remote.account!=hex(&self.context.account)||c.remote.library!=hex(&self.context.library)
            ||c.remote.zone!=hex(&self.context.zone)
            ||[&c.remote.logical_guid,&c.remote.master,&c.remote.generation].iter().any(|id|!committed_id(id)){
            return Err(IngestError::Authority)
        }
        Ok(())
    }
    fn validate_unmatched(&self,c:&TransportCandidate,source:Option<&PhoneSnapshot>)->Result<(),IngestError>{
        match (&self.phone,source){
            (None,None)=>Ok(()),
            // Explicit source ALL authorization: preserve unknown cloud
            // originals under separate cloud namespace, not claimed phone
            // match. Exact known GUID/tombstone still blocks or routes.
            (Some(_),None)=>Ok(()),
            (Some(phone),Some(s))=>{
                if !committed_id(&s.revision)||s.rows.len()+s.blocked_guids.len()>super::super::super::LIMIT
                    ||s.blocked_guids.iter().any(|g|!committed_id(g))
                    ||s.rows.iter().any(|r|r.scope!=phone.scope||super::super::super::uuid(&r.uuid).is_none()
                        ||r.logical_guid.as_deref().is_some_and(|g|!committed_id(g))||r.mapping_proven&&r.logical_guid.is_none()){
                    return Err(IngestError::Stale)
                }
                // Any exact logical GUID observation, including ambiguous,
                // removed/hidden or wrong-role observations, is routed to the
                // mapped engine or deferred. Never infer absence from a page.
                if s.blocked_guids.contains(&c.remote.logical_guid)||s.rows.iter().any(|r|r.logical_guid.as_deref()==Some(c.remote.logical_guid.as_str())){
                    return Err(IngestError::Conflict)
                }
                Ok(())
            },
            _=>Err(IngestError::Authority)
        }
    }
    /// Complete coherent phone roster is required for linked cloud-only role
    /// absence. A standalone archive has no phone roster; no fake UUID.
    pub fn prepare_cloud_only(&self,candidate:TransportCandidate,snapshot:Option<PhoneSnapshot>)
        ->Result<PreparedCloudOnly,IngestError>{
        if candidate.remote.role==Role::LiveMotion{return Err(IngestError::UnsupportedRole)}
        self.validate_candidate(&candidate)?;
        self.validate_unmatched(&candidate,snapshot.as_ref())?;
        Ok(PreparedCloudOnly{still:None,candidate,snapshot,owner:self.owner.clone()})
    }
    /// Never authorize a standalone MOV as the motion half. The V4 page
    /// verifier also requires adjacent roles with identical asset and master.
    pub(super) fn prepare_motion(&self,candidate:TransportCandidate,snapshot:Option<PhoneSnapshot>,
        photo:&TransportCandidate,sha:Key)->Result<PreparedCloudOnly,IngestError>{
        if candidate.remote.role!=Role::LiveMotion||photo.remote.role!=Role::Still||
            candidate.remote.logical_guid!=photo.remote.logical_guid||candidate.remote.master!=photo.remote.master||
            candidate.capture_utc_ms!=photo.capture_utc_ms||candidate.resource_token==photo.resource_token{
            return Err(IngestError::UnsupportedRole)
        }
        self.validate_candidate(&candidate)?;
        self.validate_unmatched(&candidate,snapshot.as_ref())?;
        let still=self.record(photo,sha)?;
        Ok(PreparedCloudOnly{still:Some(still),candidate,snapshot,owner:self.owner.clone()})
    }
    fn check_plan(&self,p:&PreparedCloudOnly,current:Option<&PhoneSnapshot>)->Result<(),IngestError>{
        if p.owner!=self.owner||p.still.is_some()!=(p.candidate.remote.role==Role::LiveMotion){return Err(IngestError::Authority)}
        self.validate_candidate(&p.candidate)?;
        self.validate_unmatched(&p.candidate,current)?;
        match (&p.snapshot,current){
            (None,None)=>Ok(()),
            (Some(saved),Some(live)) if saved.revision==live.revision&&saved.rows==live.rows&&saved.blocked_guids==live.blocked_guids=>Ok(()),
            _=>Err(IngestError::Stale)
        }
    }
    fn role_key(&self,c:&TransportCandidate)->String{
        digest(b"iPixly cloud role v1",&[self.owner.as_bytes(),c.remote.logical_guid.as_bytes(),role_code(c.remote.role).as_bytes()])
    }
    pub(super) fn record(&self,c:&TransportCandidate,sha:Key)->Result<Record,IngestError>{
        self.role_record(c,sha,None)
    }
    fn role_record(&self,c:&TransportCandidate,sha:Key,still:Option<&Record>)->Result<Record,IngestError>{
        if (c.remote.role==Role::LiveMotion)!=still.is_some(){return Err(IngestError::UnsupportedRole)}
        self.validate_candidate(c)?;
        if sha==[0;32]{return Err(IngestError::Integrity)}
        let tier=ProofTier::AuthenticatedTransport;
        let ext=Self::extension(c).ok_or(IngestError::UnsupportedRole)?;
        let role_key=self.role_key(c);
        // Exact same role key as mapped route, different mapping provenance.
        // A previously mapped role cannot be imported again as cloud-only.
        let source_version=digest(b"iPixly cloud source version v1",&[role_key.as_bytes(),
            c.remote.logical_guid.as_bytes(),c.remote.master.as_bytes(),c.remote.generation.as_bytes(),
            &c.remote.size.to_le_bytes(),&sha,ext.as_bytes(),tier.code().as_bytes(),b"cloud_only"]);
        let source_version=if let Some(photo)=still{
            digest(b"iPixly Live motion and exact still v1",&[source_version.as_bytes(),photo.source_version.as_bytes()])
        }else{source_version};
        let epoch=self.writer_epoch();
        // Standalone ownership epoch is independent of operation; linked
        // phone scan epoch invalidates pending jobs, completed source stable.
        let evidence=digest(b"iPixly cloud role evidence v1",&[source_version.as_bytes(),b"cloud_only",&epoch.to_le_bytes()]);
        let rel=format!("imported/icloud/{role_key}.{ext}");
        Ok(Record{live_still:still.map(|r|r.role_key.clone()),scope_key:self.owner.clone(),role_key,evidence,source_version,uuid:None,rel,
            size:c.remote.size,sha:hex(&sha),epoch,tier,disposition:ReceiptDisposition::PublishedOriginal})
    }
    /// Metadata-only receipt decision. It reads exact durable role history and
    /// independently hashes existing local bytes before returning Saved.
    /// No repeat provider download. Unknown/foreign/tombstoned role errors
    /// defer rather than authorizing new fetch or resurrecting media.
    pub fn classify_cloud_only(&self,p:&PreparedCloudOnly,current:Option<&PhoneSnapshot>,
        registry:&Registry,install:&Path,cancelled:impl FnMut()->bool)->Result<Option<Key>,IngestError>{
        self.classify_cloud_only_with_lease(p,current,registry,install,None,cancelled)
    }
    pub(super) fn classify_cloud_only_with_lease(&self,p:&PreparedCloudOnly,current:Option<&PhoneSnapshot>,
        registry:&Registry,install:&Path,loan:Option<&metadata::BorrowedArchiveLease<'_>>,
        mut cancelled:impl FnMut()->bool)->Result<Option<Key>,IngestError>{
        self.check_plan(p,current)?;
        if cancelled(){return Err(IngestError::Cancelled)}
        let mut w=CloudOnlyWriter::open_with_lease(self,registry,install,loan)?;
        if let Some(photo)=&p.still{w.recover(photo,&mut cancelled)?;}
        let prior=w.jobs.cloud_prior_transport_record(&self.role_key(&p.candidate),&self.owner)
            .map_err(|_|IngestError::Unresolved)?;
        let Some((sha,rel,alias))=prior else{
            if let Some(photo)=&p.still{
                if !w.catalog.cloud_can_attach_motion(photo).map_err(|_|IngestError::Archive)?{return Err(IngestError::Conflict)}
            }
            return Ok(None)
        };
        if alias&&p.still.is_some(){return Err(IngestError::Conflict)}
        let mut bytes=[0;32];
        for(i,pair)in sha.as_bytes().chunks_exact(2).enumerate(){
            let n=std::str::from_utf8(pair).ok().and_then(|s|u8::from_str_radix(s,16).ok()).ok_or(IngestError::Journal)?;
            bytes[i]=n;
        }
        let mut r=self.role_record(&p.candidate,bytes,p.still.as_ref())?;
        if alias{r.disposition=ReceiptDisposition::ContentAlias;r.rel=rel}
        else if r.rel!=rel{return Err(IngestError::Unresolved)}
        w.recover(&r,&mut cancelled)?;
        if p.still.is_none(){w.catalog.cloud_record_provider_date(&r,p.candidate.capture_utc_ms).map_err(|_|IngestError::Archive)?;}
        #[cfg(all(windows,feature="experimental-cloud-rendition-persistence"))]
        w.reconcile_rendition(&p.candidate,&r,&mut cancelled);
        Ok(Some(bytes))
    }
    /// Commit authenticated retained raw bytes to an explicitly authorized
    /// archive. Stage proof is minted only by reviewed native factory.
    pub fn commit_cloud_only(&self,p:PreparedCloudOnly,stage:TransportStage,current:Option<&PhoneSnapshot>,
        registry:&Registry,install:&Path,cancelled:impl FnMut()->bool)->Result<IngestOutcome,IngestError>{
        self.commit_cloud_only_with_lease(p,stage,current,registry,install,None,cancelled,
            |size,sha|unknown_trash_refusal(self.archive.root(),size,sha))
    }
    pub(super) fn commit_cloud_only_with_lease(&self,p:PreparedCloudOnly,mut stage:TransportStage,
        current:Option<&PhoneSnapshot>,registry:&Registry,install:&Path,loan:Option<&metadata::BorrowedArchiveLease<'_>>,
        mut cancelled:impl FnMut()->bool,mut removed:impl FnMut(u64,&str)->Result<bool,IngestError>)
        ->Result<IngestOutcome,IngestError>{
        self.check_plan(&p,current)?;
        if stage.candidate!=p.candidate{return Err(IngestError::Stale)}
        if cancelled(){return Err(IngestError::Cancelled)}
        let r=self.role_record(&p.candidate,stage.parent_sha,p.still.as_ref())?;
        if stage.received_size!=r.size{return Err(IngestError::Integrity)}
        // Writer verifies exact held bytes independently before publication.
        let mut w=CloudOnlyWriter::open_with_lease(self,registry,install,loan)?;
        if let Some(photo)=&p.still{
            w.recover(photo,&mut cancelled)?;
            if !w.catalog.cloud_can_attach_motion(photo).map_err(|_|IngestError::Archive)?{return Err(IngestError::Conflict)}
        }
        let outcome=w.publish(&r,&mut stage.file,&mut cancelled,&mut removed,false)?;
        if p.still.is_none(){w.catalog.cloud_record_provider_date(&r,p.candidate.capture_utc_ms).map_err(|_|IngestError::Archive)?;}
        #[cfg(all(windows,feature="experimental-cloud-rendition-persistence"))]
        w.reconcile_rendition(&p.candidate,&r,&mut cancelled);
        Ok(outcome)
    }
}
pub(super) fn unknown_trash_refusal(root:&Path,_size:u64,_sha:&str)->Result<bool,IngestError>{
    let trash=crate::service_paths::trash(root).map_err(|_|IngestError::Unresolved)?;
    match std::fs::symlink_metadata(&trash){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),
        Ok(m) if m.is_dir()&&!m.file_type().is_symlink()=>{
            // Managed verified manifest parser lives in native app. Without
            // its trusted callback, nonempty trash is unresolved.
            if std::fs::read_dir(&trash).map_err(|_|IngestError::Archive)?.next().is_none(){Ok(false)}
            else{Err(IngestError::Unresolved)}
        },
        _=>Err(IngestError::Unresolved)
    }
}
fn verify_file(file:&mut File,size:u64,sha:&str,cancelled:&mut impl FnMut()->bool)->Result<(),IngestError>{
    let m=file.metadata().map_err(|_|IngestError::Integrity)?;
    if !m.is_file()||m.len()!=size{return Err(IngestError::Integrity)}
    file.seek(SeekFrom::Start(0)).map_err(|_|IngestError::Integrity)?;
    let mut hasher=Sha256::new();let mut buffer=[0;128*1024];let mut got=0u64;
    loop{
        if cancelled(){return Err(IngestError::Cancelled)}
        let n=file.read(&mut buffer).map_err(|_|IngestError::Integrity)?;
        if n==0{break}
        got=got.checked_add(n as u64).ok_or(IngestError::Integrity)?;
        if got>size{return Err(IngestError::Integrity)}
        hasher.update(&buffer[..n]);
    }
    if got!=size||hex(&hasher.finalize().into())!=sha{return Err(IngestError::Integrity)}
    file.seek(SeekFrom::Start(0)).map_err(|_|IngestError::Integrity)?;
    Ok(())
}
struct CloudOnlyWriter<'a>{
    ownership:&'a OwnedCloudArchive,registry:&'a Registry,store:Store,catalog:Catalog,jobs:JobManager,
    meta:PathBuf,install:PathBuf,_lease:metadata::CloudWriterLease<'a>,
}
impl<'a> CloudOnlyWriter<'a>{
    fn open(ownership:&'a OwnedCloudArchive,registry:&'a Registry,install:&Path)->Result<Self,IngestError>{
        Self::open_with_lease(ownership,registry,install,None)
    }
    fn open_with_lease(ownership:&'a OwnedCloudArchive,registry:&'a Registry,install:&Path,
        loan:Option<&'a metadata::BorrowedArchiveLease<'a>>)->Result<Self,IngestError>{
        let (meta,lease)=metadata::cloud_writer_lease(ownership.archive.root(),install,loan).map_err(|_|IngestError::Archive)?;
        let catalog=Catalog::open(&meta.join("catalog.db")).map_err(|_|IngestError::Archive)?;
        let jobs=JobManager::open(&meta.join("queue.db")).map_err(|_|IngestError::Archive)?;
        if !ownership.current(registry,&catalog,&jobs){return Err(IngestError::Authority)}
        jobs.cloud_init(&ownership.owner,ownership.writer_epoch()).map_err(|_|IngestError::Authority)?;
        catalog.cloud_init().map_err(|_|IngestError::Archive)?;
        let store=Store::new(ownership.archive.root().to_owned()).map_err(|_|IngestError::Archive)?;
        Ok(Self{ownership,registry,store,catalog,jobs,meta,install:install.to_owned(),_lease:lease})
    }
    fn current(&self)->bool{
        metadata::existing_install_metadata(self.ownership.archive.root(),&self.install).ok().as_ref()==Some(&self.meta)
            &&self._lease.current(&self.meta)
            &&self.ownership.current(self.registry,&self.catalog,&self.jobs)
            &&self.jobs.cloud_scope_current(&self.ownership.owner,self.ownership.writer_epoch()).unwrap_or(false)
    }
    #[cfg(all(windows,feature="experimental-cloud-rendition-persistence"))]
    fn reconcile_rendition(&self, candidate: &TransportCandidate, record: &Record, cancelled: &mut impl FnMut() -> bool) {
        if candidate.remote.role != Role::Still || record.disposition != ReceiptDisposition::PublishedOriginal {
            return;
        }
        // Original publication is already durable. A failed optional link
        // leaves the copy ledger untouched and will be checked on exact replay.
        let _ = crate::catalog::cloud_rendition_persist::promote_retained_copy(
            &self.catalog, &self.store, &self.jobs, record, &candidate.remote.master,
            || !cancelled() && self.current(),
        );
    }

    fn recover(&mut self,r:&Record,cancelled:&mut impl FnMut()->bool)->Result<(),IngestError>{
        if cancelled(){return Err(IngestError::Cancelled)}
        if !self.current(){return Err(IngestError::Authority)}
        let settled=self.jobs.cloud_completed_prior(r).map_err(|_|IngestError::Journal)?;
        if settled==Some(false){return Err(IngestError::Stale)}
        if self.catalog.cloud_alias_prior(r).map_err(|_|IngestError::Archive)?!=Some(true)
            ||!super::verify_retained(&self.store,&self.catalog,r,cancelled)?{return Err(IngestError::Unresolved)}
        if cancelled()||!self.current(){return Err(IngestError::Cancelled)}
        if settled==Some(true){return Ok(())}
        if self.jobs.cloud_journal_state(r).map_err(|_|IngestError::Stale)?.as_deref()==Some("published"){
            self.jobs.cloud_settle(r).map_err(|_|IngestError::Journal)?;
            return Ok(())
        }
        Err(IngestError::Unresolved)
    }
    fn publish(&mut self,r:&Record,file:&mut File,cancelled:&mut impl FnMut()->bool,
        removed:&mut impl FnMut(u64,&str)->Result<bool,IngestError>,fixture_leave_catalog_committed:bool)
        ->Result<IngestOutcome,IngestError>{
        if cancelled(){return Err(IngestError::Cancelled)}
        if !self.current(){return Err(IngestError::Authority)}
        verify_file(file,r.size,&r.sha,cancelled)?;
        match self.jobs.cloud_prior_transport_record(&r.role_key,&r.scope_key){
            Ok(Some((sha,rel,alias)))=>{
                if sha!=r.sha{return Err(IngestError::Stale)}
                let mut prior=r.clone();
                if alias{prior.disposition=ReceiptDisposition::ContentAlias;prior.rel=rel}
                else if prior.rel!=rel{return Err(IngestError::Stale)}
                self.recover(&prior,cancelled)?;return Ok(IngestOutcome::AlreadyPresent)
            },
            Ok(None)=>{},
            Err(_)=>{
                // A known own reserved normal publication may retry exact
                // same role/bytes, never adopt a foreign existing path.
                if self.jobs.cloud_journal_state(r).ok().flatten().as_deref()!=Some("reserved"){
                    return Err(IngestError::Unresolved)
                }
            }
        }
        let old=self.jobs.cloud_journal_state(r).map_err(|_|IngestError::Stale)?;
        if self.jobs.cloud_refused_content(&r.sha,r.size).map_err(|_|IngestError::Journal)?{
            return Err(IngestError::Unresolved)
        }
        let existing=self.catalog.cloud_existing_content(&r.sha,r.size).map_err(|_|IngestError::Unresolved)?;
        let history=self.jobs.cloud_historical_content(&r.sha,r.size).map_err(|_|IngestError::Journal)?;
        if (existing.is_none()||history)&&removed(r.size,&r.sha)?{return Err(IngestError::Unresolved)}
        if let Some(resource)=existing{
            if r.live_still.is_some(){return Err(IngestError::Conflict)}
            // Distinct source identity: reuse exact held local bytes, not
            // Apple logical identity or metadata; no additional physical file.
            if old.is_some()||self.catalog.cloud_alias(r).map_err(|_|IngestError::Archive)?.is_some()
                ||self.store.cloud_verify(&resource.rel_path,r.size,&r.sha,&mut *cancelled).ok()!=Some(Some(true)){
                return Err(IngestError::Unresolved)
            }
            let mut alias=r.clone();alias.rel=resource.rel_path;alias.disposition=ReceiptDisposition::ContentAlias;
            if cancelled()||!self.current(){return Err(IngestError::Cancelled)}
            self.jobs.cloud_reserve(&self.ownership.owner,&alias).map_err(|_|IngestError::Journal)?;
            self.jobs.cloud_published(&alias).map_err(|_|IngestError::Journal)?;
            if cancelled()||!self.current(){return Err(IngestError::Unresolved)}
            self.catalog.cloud_register_content_alias(&alias,resource.id).map_err(|_|IngestError::Unresolved)?;
            if fixture_leave_catalog_committed{return Err(IngestError::Unresolved)}
            self.jobs.cloud_settle(&alias).map_err(|_|IngestError::Journal)?;
            return Ok(IngestOutcome::ContentAlreadySaved)
        }
        // Verified historical content with no current exact original is
        // unresolved (may have been intentionally removed), never restored.
        if history{return Err(IngestError::Unresolved)}
        if self.catalog.cloud_alias(r).map_err(|_|IngestError::Archive)?.is_some()
            ||self.catalog.cloud_destination_known(r).map_err(|_|IngestError::Archive)?{
            return Err(IngestError::Conflict)
        }
        if self.store.cloud_target_exists(&r.rel).map_err(|_|IngestError::Archive)?{return Err(IngestError::Unresolved)}
        if cancelled()||!self.current(){return Err(IngestError::Cancelled)}
        let date=super::cloud_stage_date(file,&r.rel);
        if cancelled()||!self.current(){return Err(IngestError::Cancelled)}
        if old.is_none(){self.jobs.cloud_reserve(&self.ownership.owner,r).map_err(|_|IngestError::Journal)?;}
        let mut revoked=false;
        let published={
            let cancel=RefCell::new(&mut *cancelled);
            self.store.publish_new_cloud(CancelRead{reader:file.take(r.size+1),cancelled:&cancel},&r.rel,r.size,&r.sha,||{
                let ok=!(cancel.borrow_mut())()&&self.current()
                    &&self.jobs.cloud_journal_state(r).ok().flatten().as_deref()==Some("reserved")
                    &&!self.catalog.cloud_destination_known(r).unwrap_or(true);revoked=!ok;ok
            })
        };
        if published.is_err(){return Err(if revoked||cancelled(){IngestError::Cancelled}else{IngestError::Unresolved})}
        self.jobs.cloud_published(r).map_err(|_|IngestError::Journal)?;
        if cancelled()||!self.current(){return Err(IngestError::Unresolved)}
        if self.store.cloud_verify(&r.rel,r.size,&r.sha,&mut *cancelled).ok()!=Some(Some(true)){return Err(IngestError::Integrity)}
        let kind=if r.rel.ends_with(".mov")||r.rel.ends_with(".mp4"){"video"}else{"photo"};
        self.catalog.cloud_register_dated(&self.ownership.owner,kind,r,Some(date.as_ref())).map_err(|_|IngestError::Unresolved)?;
        if fixture_leave_catalog_committed{return Err(IngestError::Unresolved)}
        self.jobs.cloud_settle(r).map_err(|_|IngestError::Journal)?;
        Ok(IngestOutcome::Published)
    }
}
#[cfg(all(test,windows))]
mod tests{
    use super::*;
    use std::io::Write;
    const DATA:&[u8]=b"synthetic cloud-only original";
    struct Lab{
        _temp:tempfile::TempDir,root:PathBuf,install:PathBuf,meta:PathBuf,registry:Registry,
        hold:ArchiveGuard,catalog:Catalog,jobs:JobManager,
    }
    impl Lab{
        fn new()->Self{
            let temp=tempfile::tempdir().unwrap();let root=temp.path().join("archive");std::fs::create_dir(&root).unwrap();
            let install=temp.path().join("install");let meta=metadata::prepare_local_metadata(&root,&install).unwrap();
            let catalog=Catalog::open(&meta.join("catalog.db")).unwrap();let jobs=JobManager::open(&meta.join("queue.db")).unwrap();
            let registry=Registry::open(&temp.path().join("apple-archive-bindings.db")).unwrap();
            let hold=ArchiveGuard::open(&root).unwrap();Self{_temp:temp,root,install,meta,registry,hold,catalog,jobs}
        }
        fn standalone(&self,op:u8,account:u8)->StandaloneOffer{
            let s=StandaloneSelection::review(&self.registry,&self.hold,[op;32]).unwrap();
            let c=AuthenticatedSource{operation:s.operation,native_scope:s.wire_scope,epoch:s.epoch,
                account:[account;32],library:[4;32],zone:[5;32]};
            s.authorize_source(c,&self.registry,&self.hold).unwrap()
        }
        fn claim(&self,op:u8,account:u8)->Result<OwnedCloudArchive,IngestError>{
            let offer=self.standalone(op,account);let c=NativeSourceConsent{challenge:offer.challenge.clone()};
            offer.approve(c,&self.registry,&self.hold)?.claim_ownership(&self.registry,&self.hold,&self.catalog,&self.jobs,&self.install)
        }
        fn reopen(&self,op:u8,account:u8)->Result<OwnedCloudArchive,IngestError>{
            self.standalone(op,account).reuse_owner(&self.registry,&self.hold)?
                .claim_ownership(&self.registry,&self.hold,&self.catalog,&self.jobs,&self.install)
        }
        fn phone(&mut self)->(Enrollment,ApprovedSource){
            let d=Enrollment::from_verified_usb("aabbcc",[8;32],"fixture._apple-mobdev2._tcp.local").unwrap();
            self.registry.bind_named(&d,&self.hold,&self.catalog,&self.jobs,"Fixture",[3;32]).unwrap();
            let token=self.registry.records().unwrap().pop().unwrap().token;
            let (scope,_)=self.registry.cloud_linked_scope(&d,&self.hold,&self.catalog,&self.jobs).unwrap();
            let (_,epoch)=self.registry.cloud_ingest_scope(&d,&self.hold,&self.catalog,&self.jobs).unwrap();
            let context=AuthenticatedSource{operation:[1;32],native_scope:scope,epoch,account:[2;32],library:[4;32],zone:[5;32]};
            let offer=SourceOffer::review(&self.registry,&token,&self.hold,&self.catalog,&self.jobs,context).unwrap();
            let consent=NativeSourceConsent{challenge:offer.challenge.clone()};
            (d,offer.approve(consent,&self.registry,&self.hold,&self.catalog,&self.jobs).unwrap())
        }
        fn candidate(o:&OwnedCloudArchive,id:u8)->TransportCandidate{
            let c=&o.context;
            let remote=RemoteRole{account:hex(&c.account),library:hex(&c.library),zone:hex(&c.zone),
                logical_guid:hex(&[id;32]),master:hex(&[6;32]),generation:hex(&[7;32]),original:true,
                role:Role::Still,size:DATA.len() as u64,stream_sha:[0;32]};
            TransportCandidate{context:c.clone(),remote,format:OriginalFormat::Heic,resource_token:[9;32],resource_grant:[10;32],capture_utc_ms:None}
        }
        fn stage(candidate:TransportCandidate,data:&[u8])->TransportStage{
            let mut f=tempfile::tempfile().unwrap();f.write_all(data).unwrap();f.seek(SeekFrom::Start(0)).unwrap();
            TransportStage{candidate,file:f,received_size:data.len() as u64,parent_sha:Sha256::digest(DATA).into()}
        }
        fn write(&self,o:&OwnedCloudArchive,c:TransportCandidate,data:&[u8])->Result<IngestOutcome,IngestError>{
            let p=o.prepare_cloud_only(c.clone(),None)?;
            o.commit_cloud_only(p,Self::stage(c,data),None,&self.registry,&self.install,||false)
        }
    }
    #[test]
    fn cloud_only_owner_v5_migration_preserves_phone_settings_and_default_enroll(){
        let mut lab=Lab::new();let(d,_)=lab.phone();
        let token=lab.registry.records().unwrap().pop().unwrap().token;
        lab.registry.set_queue_control(&token,"paused").unwrap();
        let path=lab._temp.path().join("apple-archive-bindings.db");
        // Exact synthetic V5 state: discard only new, empty fixture table.
        // The existing real migration is tested with a pre-existing phone row.
        let old=rusqlite::Connection::open(&path).unwrap();
        old.execute_batch("DROP TABLE cloud_archive_ownership;PRAGMA user_version=5;").unwrap();drop(old);
        #[cfg(feature="experimental-cloud-owner-dialog")]
        {
            let readonly=Registry::open_owner_readonly(&path).unwrap();
            assert_eq!(readonly.cloud_ownership_status(&lab.hold),Ok(crate::apple_archive_bindings::CloudOwnershipStatus::Unbound));
        }
        let mut next=Registry::open(&path).unwrap();
        let saved=next.records().unwrap().pop().unwrap();
        assert_eq!(saved.token,token);assert_eq!(saved.queue_control,"paused");
        assert_eq!(saved.label,"Fixture");assert_eq!(saved.network_key,Some([3;32]));
        assert_eq!(saved.device.device_id(),d.device_id());
        let other=lab._temp.path().join("other");std::fs::create_dir(&other).unwrap();
        let m=metadata::prepare_local_metadata(&other,&lab.install).unwrap();
        let c=Catalog::open(&m.join("catalog.db")).unwrap();let j=JobManager::open(&m.join("queue.db")).unwrap();
        let second=ArchiveGuard::open(&other).unwrap();
        let phone=Enrollment::from_verified_usb("ddeeff",[2;32],"second._apple-mobdev2._tcp.local").unwrap();
        next.bind_named(&phone,&second,&c,&j,"Second",[4;32]).unwrap();
        assert_eq!(next.records().unwrap().len(),2);
        let conn=rusqlite::Connection::open(&path).unwrap();
        let version:i64=conn.query_row("PRAGMA user_version",[],|r|r.get(0)).unwrap();
        assert_eq!(version,7);
    }
    #[test]
    fn cloud_only_v7_preferences_disconnect_same_owner_reactivate_and_keep_media(){
        use crate::apple_archive_bindings::{CloudOwnershipStatus,CloudPreferences};
        let l=Lab::new();
        let token=l.hold.cloud_selection_token().unwrap();
        assert_eq!(l.registry.cloud_ui_scope(&l.hold),Ok((token,1)));
        assert_eq!(l.registry.cloud_ownership_status(&l.hold),Ok(CloudOwnershipStatus::Unbound));
        assert_eq!(l.registry.cloud_preferences(&l.hold),Ok(None));
        assert_eq!(l.registry.has_any_cloud_ownership(),Ok(false));
        assert_eq!(l.registry.with_empty_cloud_ownership(||Ok(7u32)),Ok(7));
        let o=l.claim(1,2).unwrap();let c=Lab::candidate(&o,12);
        assert_eq!(l.write(&o,c.clone(),DATA),Ok(IngestOutcome::Published));
        let r=o.record(&c,Sha256::digest(DATA).into()).unwrap();
        assert_eq!(l.registry.cloud_ownership_status(&l.hold),Ok(CloudOwnershipStatus::Active));
        assert_eq!(l.registry.cloud_preferences(&l.hold),Ok(Some(CloudPreferences{auto_enabled:true,paused:false})));
        assert!(l.registry.with_empty_cloud_ownership(||Ok(0u32)).is_err());
        l.registry.set_cloud_auto_enabled(&l.hold,1,false).unwrap();
        // Auto off still permits explicit transfer/reconciliation.
        let p=o.prepare_cloud_only(c.clone(),None).unwrap();
        assert!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false).unwrap().is_some());
        l.registry.set_cloud_paused(&l.hold,1,true).unwrap();
        let p=o.prepare_cloud_only(c.clone(),None).unwrap();
        assert!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false).is_err());
        #[cfg(feature="experimental-cloud-session-local-candidate")]
        assert!(l.registry.cloud_session_grant(&l.hold).unwrap().is_some());
        assert_eq!(l.registry.revoke_cloud_session_at(&l.hold,1).unwrap(),2);
        assert_eq!(l.registry.cloud_ui_scope(&l.hold),Ok((token,1)));
        l.registry.set_cloud_paused(&l.hold,1,false).unwrap();
        assert_eq!(l.registry.deactivate_cloud_owner_at(&l.hold,1),Ok(true));
        assert_eq!(l.registry.cloud_ui_scope(&l.hold),Ok((token,2)));
        assert_eq!(l.registry.cloud_ownership_status(&l.hold),Ok(CloudOwnershipStatus::Disconnected));
        #[cfg(feature="experimental-cloud-session-local-candidate")]
        assert!(l.registry.cloud_session_grant(&l.hold).unwrap().is_none());
        assert!(l.registry.set_cloud_auto_enabled(&l.hold,1,true).is_err());
        assert!(l.reopen(2,2).is_err());assert!(l.claim(2,99).is_err());
        let p=o.prepare_cloud_only(c.clone(),None).unwrap();
        assert!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false).is_err());
        assert_eq!(std::fs::read(l.root.join(&r.rel)).unwrap(),DATA);
        let reactivated=l.claim(3,2).unwrap();
        assert_eq!(reactivated.owner_epoch,2);
        assert_eq!(l.registry.cloud_preferences(&l.hold),Ok(Some(CloudPreferences{auto_enabled:false,paused:false})));
        let c=Lab::candidate(&reactivated,12);let p=reactivated.prepare_cloud_only(c,None).unwrap();
        assert!(reactivated.classify_cloud_only(&p,None,&l.registry,&l.install,||false).unwrap().is_some());
        assert_eq!(l.registry.cloud_ownership_status(&l.hold),Ok(CloudOwnershipStatus::Active));
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);
        #[cfg(feature="experimental-cloud-session-local-candidate")]
        assert!(l.registry.cloud_session_grant(&l.hold).unwrap().is_some());
        assert_eq!(l.registry.revoke_cloud_session_at(&l.hold,2).unwrap(),4);
    }
    #[test]
    fn cloud_only_owner_standalone_account_and_alias_never_mixes_phone(){
        let mut l=Lab::new();let a=l.claim(1,2).unwrap();
        assert!(l.claim(2,99).is_err());assert!(l.reopen(3,99).is_err());
        let same=l.reopen(4,2).unwrap();assert_eq!(a.owner,same.owner);assert_eq!(a.owner_epoch,same.owner_epoch);
        let alias=ArchiveGuard::open(&l.root.join(".")).unwrap();assert!(alias.same_physical_root(&l.hold));
        let d=Enrollment::from_verified_usb("aabbcc",[8;32],"fixture._apple-mobdev2._tcp.local").unwrap();
        assert_eq!(l.registry.bind_named(&d,&alias,&l.catalog,&l.jobs,"No merge",[3;32]),Err("archive_reserved_for_cloud_owner"));
        let separate=Lab::new();let b=separate.claim(1,99).unwrap();
        assert_ne!(a.owner,b.owner);
        let c=Lab::candidate(&a,12);let p=a.prepare_cloud_only(c.clone(),None).unwrap();
        assert!(b.commit_cloud_only(p,Lab::stage(c,DATA),None,&separate.registry,&separate.install,||false).is_err());
        assert!(l.catalog.all_resources().unwrap().is_empty());
        assert_eq!(l.write(&a,Lab::candidate(&a,12),DATA),Ok(IngestOutcome::Published));
        assert_eq!(separate.write(&b,Lab::candidate(&b,12),DATA),Ok(IngestOutcome::Published));
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);assert_eq!(separate.catalog.all_resources().unwrap().len(),1);
    }
    #[test]
    fn cloud_only_provider_utc_repairs_prior_without_download_or_alias_metadata(){
        let l=Lab::new();let o=l.claim(1,2).unwrap();let c=Lab::candidate(&o,12);
        assert_eq!(l.write(&o,c.clone(),DATA),Ok(IngestOutcome::Published));
        assert_eq!(l.catalog.library().unwrap()[0].taken_at_utc,None);
        let mut dated=c.clone();dated.capture_utc_ms=Some(-1);let p=o.prepare_cloud_only(dated,None).unwrap();
        assert_eq!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false),Ok(Some(Sha256::digest(DATA).into())));
        let row=l.catalog.library().unwrap().pop().unwrap();assert_eq!(row.taken_at_utc.as_deref(),Some("1969-12-31T23:59:59.999Z"));assert_eq!(row.date_source.as_deref(),Some("icloud_asset_date"));assert_eq!(row.tz_offset_minutes,None);
        let mut alias=Lab::candidate(&o,13);alias.capture_utc_ms=Some(946684800000);
        assert_eq!(l.write(&o,alias,DATA),Ok(IngestOutcome::ContentAlreadySaved));
        assert_eq!(l.catalog.library().unwrap(),vec![row]);
    }
    #[test]
    fn cloud_only_verified_original_embedded_date_uses_source_not_download_time(){
        let l=Lab::new();let o=l.claim(1,2).unwrap();let mut c=Lab::candidate(&o,12);
        // Minimal synthetic EXIF APP1: little endian TIFF, exact DateTimeOriginal.
        let mut t=b"II\x2a\0\x08\0\0\0".to_vec();t.extend([1,0,0x69,0x87,4,0,1,0,0,0,26,0,0,0,0,0,0,0]);
        t.extend([1,0,3,0x90,2,0,20,0,0,0,44,0,0,0,0,0,0,0]);t.extend(b"2015:02:03 04:05:06\0");
        let mut bytes=vec![0xff,0xd8,0xff,0xe1];bytes.extend(((t.len()+8)as u16).to_be_bytes());bytes.extend(b"Exif\0\0");bytes.extend(t);bytes.extend([0xff,0xd9]);
        c.format=OriginalFormat::Jpeg;c.remote.size=bytes.len() as u64;let hash:[u8;32]=Sha256::digest(&bytes).into();
        let mut stage=Lab::stage(c.clone(),&bytes);stage.parent_sha=hash;
        let p=o.prepare_cloud_only(c.clone(),None).unwrap();assert_eq!(o.commit_cloud_only(p,stage,None,&l.registry,&l.install,||false),Ok(IngestOutcome::Published));
        let row=l.catalog.library().unwrap().pop().unwrap();assert_eq!(row.taken_at_utc,None);assert_eq!(row.embedded_original_local.as_deref(),Some("2015-02-03T04:05:06"));assert_eq!(row.embedded_original_offset_minutes,None);
        // Simulate an old catalog with no capture evidence; replay repairs on exact local bytes.
        let db=rusqlite::Connection::open(l.meta.join("catalog.db")).unwrap();db.execute_batch("DELETE FROM embedded_capture_dates;DELETE FROM cloud_date_examined;").unwrap();drop(db);
        let p=o.prepare_cloud_only(c.clone(),None).unwrap();assert_eq!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false),Ok(Some(hash)));
        let row=l.catalog.library().unwrap().pop().unwrap();assert_eq!(row.embedded_original_local.as_deref(),Some("2015-02-03T04:05:06"));
        let r=o.record(&c,hash).unwrap();assert!(!l.catalog.cloud_needs_date(&r).unwrap());
    }
    #[test]
    fn cloud_only_legacy_content_alias_reuses_bytes_without_merging_identity(){
        let l=Lab::new();let o=l.claim(1,2).unwrap();let c=Lab::candidate(&o,12);
        let rel="imported/legacy.jpg";let path=l.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();std::fs::write(&path,DATA).unwrap();
        let hash:[u8;32]=Sha256::digest(DATA).into();let sha=hex(&hash);
        l.catalog.register_verified_original("folder","fixture-local",None,"photo",rel,DATA.len() as u64,&sha,
            crate::catalog::ImportMetadata{taken_at_utc:None,date_source:None,tz_offset_minutes:None,favorite:None}).unwrap();
        assert_eq!(l.write(&o,c.clone(),DATA),Ok(IngestOutcome::ContentAlreadySaved));
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);
        assert!(!l.root.join(o.record(&c,Sha256::digest(DATA).into()).unwrap().rel).exists());
        let p=o.prepare_cloud_only(c.clone(),None).unwrap();
        assert_eq!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false),Ok(Some(Sha256::digest(DATA).into())));
        std::fs::write(&path,vec![0;DATA.len()]).unwrap();
        let p=o.prepare_cloud_only(c.clone(),None).unwrap();
        assert_eq!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false),Err(IngestError::Unresolved));
        assert_eq!(l.write(&o,Lab::candidate(&o,13),DATA),Err(IngestError::Unresolved));
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);
    }
    #[test]
    fn cloud_only_prior_receipt_no_download_source_absence_and_no_resurrection(){
        let l=Lab::new();let o=l.claim(1,2).unwrap();let c=Lab::candidate(&o,12);
        let p=o.prepare_cloud_only(c.clone(),None).unwrap();
        assert_eq!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false),Ok(None));
        assert_eq!(l.write(&o,c.clone(),&vec![0;DATA.len()]),Err(IngestError::Integrity));
        assert_eq!(l.write(&o,c.clone(),DATA),Ok(IngestOutcome::Published));
        let r=o.record(&c,Sha256::digest(DATA).into()).unwrap();assert!(r.uuid.is_none());
        let db=rusqlite::Connection::open(l.meta.join("catalog.db")).unwrap();
        let source:String=db.query_row("SELECT d.source FROM devices d JOIN assets a ON a.device_id=d.id",[],|r|r.get(0)).unwrap();
        assert_eq!(source,"icloud_native");drop(db);
        // Source disappearance performs no operation or deletion; next
        // authenticated operation matches metadata without a provider stage.
        let revived=l.reopen(2,2).unwrap();let c2=Lab::candidate(&revived,12);
        let p=revived.prepare_cloud_only(c2.clone(),None).unwrap();
        assert_eq!(revived.classify_cloud_only(&p,None,&l.registry,&l.install,||false),Ok(Some(Sha256::digest(DATA).into())));
        assert_eq!(std::fs::read(l.root.join(&r.rel)).unwrap(),DATA);
        let mut changed=c2.clone();changed.remote.generation=hex(&[99;32]);
        let p=revived.prepare_cloud_only(changed,None).unwrap();
        assert!(revived.classify_cloud_only(&p,None,&l.registry,&l.install,||false).is_err());
        assert_eq!(l.write(&revived,Lab::candidate(&revived,13),DATA),Ok(IngestOutcome::ContentAlreadySaved));
        std::fs::remove_file(l.root.join(&r.rel)).unwrap(); // synthetic local intentional absence
        let p=revived.prepare_cloud_only(c2.clone(),None).unwrap();
        assert_eq!(revived.classify_cloud_only(&p,None,&l.registry,&l.install,||false),Err(IngestError::Unresolved));
        assert_eq!(l.write(&revived,c2,DATA),Err(IngestError::Unresolved));
        assert!(!l.root.join(&r.rel).exists());
    }
    #[test]
    fn cloud_only_crash_after_catalog_recovers_without_download_and_unowned_path_refuses(){
        let l=Lab::new();let o=l.claim(1,2).unwrap();let c=Lab::candidate(&o,12);
        let r=o.record(&c,Sha256::digest(DATA).into()).unwrap();
        let mut w=CloudOnlyWriter::open(&o,&l.registry,&l.install).unwrap();
        let mut stage=Lab::stage(c.clone(),DATA);
        let destination=l.root.join(&r.rel);std::fs::create_dir_all(destination.parent().unwrap()).unwrap();std::fs::write(&destination,DATA).unwrap();
        assert_eq!(w.publish(&r,&mut stage.file,&mut ||false,&mut |_,_|Ok(false),false),Err(IngestError::Unresolved));
        assert_eq!(std::fs::read(&destination).unwrap(),DATA);std::fs::remove_file(&destination).unwrap();
        assert_eq!(w.publish(&r,&mut stage.file,&mut ||false,&mut |_,_|Ok(false),true),Err(IngestError::Unresolved));
        assert_eq!(w.jobs.cloud_journal_state(&r).unwrap().as_deref(),Some("published"));drop(w);
        let p=o.prepare_cloud_only(c,None).unwrap();
        assert_eq!(o.classify_cloud_only(&p,None,&l.registry,&l.install,||false),Ok(Some(Sha256::digest(DATA).into())));
        assert_eq!(l.jobs.cloud_journal_state(&r).unwrap().as_deref(),Some("done"));
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);
    }
    #[test]
    fn cloud_only_linked_archive_exact_mapped_role_cannot_duplicate(){
        let mut l=Lab::new();let (_d,s)=l.phone();let o=s.claim_ownership(&l.registry,&l.hold,&l.catalog,&l.jobs,&l.install).unwrap();
        let c=Lab::candidate(&o,12);
        let snapshot=||PhoneSnapshot{revision:hex(&[11;32]),blocked_guids:vec![],rows:vec![PhoneRole{
            scope:s.offer.scope.clone(),uuid:"11111111-1111-1111-1111-111111111111".into(),
            logical_guid:Some(hex(&[13;32])),role:Role::Still,mapping_proven:true,state:LocalState::NeverSavedCloud}]};
        let matching=Lab::candidate(&o,13);
        assert!(o.prepare_cloud_only(matching,Some(snapshot())).is_err());
        assert!(o.prepare_cloud_only(c.clone(),None).is_ok());
        let p=o.prepare_cloud_only(c.clone(),Some(snapshot())).unwrap();
        assert_eq!(o.commit_cloud_only(p,Lab::stage(c.clone(),DATA),Some(&snapshot()),&l.registry,&l.install,||false),Ok(IngestOutcome::Published));
        // A later coherent phone mapping for the same logical cloud asset
        // must not publish another row through the mapped writer.
        let mut now=snapshot();now.rows[0].logical_guid=Some(hex(&[12;32]));
        let p=s.prepare_transport(c.clone(),PhoneSnapshot{revision:now.revision.clone(),rows:now.rows.clone(),blocked_guids:now.blocked_guids.clone()}).unwrap();
        assert!(s.commit_transport(p,Lab::stage(c.clone(),DATA),&now,&l.registry,&l.hold,&l.catalog,&l.jobs,&l.install,||false).is_err());
        assert_eq!(l.catalog.all_resources().unwrap().len(),1);
        let token=l.registry.records().unwrap().pop().unwrap().token;
        l.registry.set_queue_control(&token,"paused").unwrap();
        let p=o.prepare_cloud_only(c.clone(),Some(snapshot())).unwrap();
        assert!(o.classify_cloud_only(&p,Some(&snapshot()),&l.registry,&l.install,||false).unwrap().is_some());
        // Cloud-specific pause, unlike Wi-Fi lane control, blocks publication.
        let (_,epoch)=l.registry.cloud_ui_scope(&l.hold).unwrap();
        l.registry.set_cloud_paused(&l.hold,epoch,true).unwrap();
        let p=o.prepare_cloud_only(c,Some(snapshot())).unwrap();
        assert_eq!(o.classify_cloud_only(&p,Some(&snapshot()),&l.registry,&l.install,||false),Err(IngestError::Authority));
    }
}
