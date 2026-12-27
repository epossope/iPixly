//! Disabled native local ingestion boundary. Only synthetic constructors are
//! currently available: provider account/zone/role/checksum authority is not
//! established. No login, network, photo deletion or automatic restoration.
use super::{authorize,revalidate,verify_stream,LocalState,PhoneRole,RemoteRole,Role,Scope,Ticket};
use crate::{apple_archive_bindings::{ArchiveGuard,Enrollment,Registry},catalog::Catalog,jobs::JobManager,metadata,store::Store};
use sha2::{Digest,Sha256};
use std::{cell::RefCell,fs::File,io::{Read,Seek,SeekFrom},path::{Path,PathBuf}};

#[path="cloud_source_binding.rs"]
pub mod source_binding;

/// Explicit authenticated-account/device/archive grant. Future trusted owner
/// flow must construct only after actual scope validation, never from UI IDs.
pub struct ApprovedCloudScope {scope:Scope}
/// Held, read-only original with independently proven provider-stream SHA and
/// exact original MIME/role/visibility. No real factory constructs this yet.
pub struct VerifiedOriginal {
    file:File,
    remote:RemoteRole,
    format:OriginalFormat,
    visible:bool,
}
#[derive(Clone,Copy,PartialEq,Eq)]
pub enum OriginalFormat {Jpeg,Heic,Heif,Png,Mov,Mp4}
impl OriginalFormat {
    fn extension(self,role:Role)->Option<&'static str>{
        match (self,role){
            (Self::Jpeg,Role::Still)=>Some("jpg"),(Self::Heic,Role::Still)=>Some("heic"),(Self::Heif,Role::Still)=>Some("heif"),(Self::Png,Role::Still)=>Some("png"),
            (Self::Mov,Role::Video)=>Some("mov"),(Self::Mp4,Role::Video)=>Some("mp4"),
            // A motion-only import cannot be advertised as a complete Live Photo.
            // Pair-byte/association proof is a separate disabled integration.
            _=>None
        }
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum IngestError {Authority,Stale,UnsupportedRole,Cancelled,Integrity,Conflict,Journal,Archive,Unresolved}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum IngestOutcome {Published,AlreadyPresent,ContentAlreadySaved}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) enum ProofTier { IndependentDigest,AuthenticatedTransport }
impl ProofTier {pub(crate) fn code(self)->&'static str {match self{
    Self::IndependentDigest=>"independent_sha256",Self::AuthenticatedTransport=>"authenticated_transport"
}}}
#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(crate) enum ReceiptDisposition{PublishedOriginal,ContentAlias}
impl ReceiptDisposition{pub(crate) fn code(self)->&'static str{match self{
    Self::PublishedOriginal=>"published_original",Self::ContentAlias=>"content_alias"
}}}
#[derive(Clone)]
pub(crate) struct Record {
    /// Only a native, exact same-page Live pair can set the parent role.
    pub(crate) live_still:Option<String>,
    pub(crate) scope_key:String,pub(crate) role_key:String,pub(crate) evidence:String,pub(crate) source_version:String,
    pub(crate) uuid:Option<String>,pub(crate) rel:String,pub(crate) size:u64,pub(crate) sha:String,pub(crate) epoch:u64,pub(crate) tier:ProofTier,pub(crate) disposition:ReceiptDisposition,
}
fn digest(domain:&[u8],parts:&[&[u8]])->String {
    let mut h=Sha256::new();h.update(domain);
    for p in parts{h.update((p.len() as u64).to_le_bytes());h.update(p);}
    h.finalize().iter().map(|v|format!("{v:02x}")).collect()
}
fn scope_key(scope:&Scope)->String{
    digest(b"iPixly cloud archive grant v1", &[scope.device.as_bytes(),&scope.archive,scope.account.as_bytes(),scope.library.as_bytes(),scope.zone.as_bytes()])
}
fn role_code(role:Role)->&'static str{match role{Role::Still=>"still",Role::Video=>"video",Role::LiveMotion=>"motion"}}
fn record(ticket:&Ticket,format:OriginalFormat)->Result<Record,IngestError>{
    record_with_tier(ticket,format,ProofTier::IndependentDigest)
}
fn record_with_tier(ticket:&Ticket,format:OriginalFormat,tier:ProofTier)->Result<Record,IngestError>{
    let role=ticket.remote.role;
    let ext=format.extension(role).ok_or(IngestError::UnsupportedRole)?;
    let scope_key=scope_key(&ticket.scope);
    let role_key=digest(b"iPixly cloud role v1",&[scope_key.as_bytes(),ticket.remote.logical_guid.as_bytes(),role_code(role).as_bytes()]);
    let sha=ticket.remote.stream_sha.iter().map(|v|format!("{v:02x}")).collect::<String>();
    // Stable independently proven source version, separate from one
    // authorization epoch and whole-library snapshot revision.
    let source_version=digest(b"iPixly cloud source version v1",&[role_key.as_bytes(),
        ticket.remote.logical_guid.as_bytes(),ticket.remote.master.as_bytes(),ticket.remote.generation.as_bytes(),
        &ticket.remote.size.to_le_bytes(),&ticket.remote.stream_sha,ext.as_bytes(),tier.code().as_bytes(),ticket.uuid.as_bytes()]);
    let evidence=digest(b"iPixly cloud role evidence v1",&[source_version.as_bytes(),ticket.revision.as_bytes(),&ticket.scope.epoch.to_le_bytes()]);
    // Stable generated destination, never a remote name or manufactured AFC path.
    let rel=format!("imported/icloud/{role_key}.{ext}");
    Ok(Record{live_still:None,scope_key,role_key,evidence,source_version,uuid:Some(ticket.uuid.clone()),rel,size:ticket.remote.size,sha,epoch:ticket.scope.epoch,tier,disposition:ReceiptDisposition::PublishedOriginal})
}

struct CancelRead<'a,R,F>{reader:R,cancelled:&'a RefCell<&'a mut F>}
impl<R:Read,F:FnMut()->bool> Read for CancelRead<'_,R,F>{
    fn read(&mut self,buf:&mut [u8])->std::io::Result<usize>{
        if (self.cancelled.borrow_mut())(){return Err(std::io::Error::new(std::io::ErrorKind::Interrupted,"cancelled"))}
        self.reader.read(buf)
    }
}

/// Offline writer owns the exact same OS lease as the ordinary importer.
/// Until the app lends its already-held typed lease under ImporterHandle.gate,
/// this cannot run concurrently with the app worker on that archive.
pub struct CloudWriter<'a>{
    registry:&'a Registry,device:&'a Enrollment,archive:ArchiveGuard,
    store:Store,catalog:Catalog,jobs:JobManager,scope:Scope,
    meta:PathBuf,install:PathBuf,_writer:metadata::CloudWriterLease<'a>,
}
impl<'a> CloudWriter<'a>{
    pub fn open(root:&Path,install:&Path,registry:&'a Registry,device:&'a Enrollment,grant:&ApprovedCloudScope)->Result<Self,IngestError>{
        Self::open_with_lease(root,install,registry,device,grant,None)
    }
    fn open_with_lease(root:&Path,install:&Path,registry:&'a Registry,device:&'a Enrollment,grant:&ApprovedCloudScope,
        loan:Option<&'a metadata::BorrowedArchiveLease<'a>>)->Result<Self,IngestError>{
        let archive=ArchiveGuard::open(root).map_err(|_|IngestError::Archive)?;
        let (meta,writer)=metadata::cloud_writer_lease(archive.root(),install,loan).map_err(|_|IngestError::Archive)?;
        let catalog=Catalog::open(&meta.join("catalog.db")).map_err(|_|IngestError::Archive)?;
        let jobs=JobManager::open(&meta.join("queue.db")).map_err(|_|IngestError::Archive)?;
        let (identity,epoch)=registry.cloud_ingest_scope(device,&archive,&catalog,&jobs).map_err(|_|IngestError::Authority)?;
        if grant.scope.device!=device.device_id()||grant.scope.archive!=identity||grant.scope.epoch!=epoch{return Err(IngestError::Authority)}
        if registry.cloud_writer_owner(&archive,&scope_key(&grant.scope),Some(device)).ok()!=Some(epoch){return Err(IngestError::Authority)}
        // Scope registration precedes any role reservation. Changing the
        // account/library/zone or moving this grant is refused durably.
        jobs.cloud_init(&scope_key(&grant.scope),epoch).map_err(|_|IngestError::Authority)?;
        catalog.cloud_init().map_err(|_|IngestError::Archive)?;
        Ok(Self{registry,device,store:Store::new(archive.root().to_owned()).map_err(|_|IngestError::Archive)?,
            archive,catalog,jobs,scope:grant.scope.clone(),meta,install:install.to_owned(),_writer:writer})
    }
    fn current(&self)->bool{
        metadata::existing_install_metadata(self.archive.root(),&self.install).ok().as_ref()==Some(&self.meta)
            &&self._writer.current(&self.meta)
            && self.registry.cloud_ingest_scope(self.device,&self.archive,&self.catalog,&self.jobs).ok()==Some((self.scope.archive,self.scope.epoch))
            && self.registry.cloud_writer_owner(&self.archive,&scope_key(&self.scope),Some(self.device)).ok()==Some(self.scope.epoch)
            && self.jobs.cloud_scope_current(&scope_key(&self.scope),self.scope.epoch).unwrap_or(false)
    }
    /// Classify a current exact original before staging it. A previously
    /// committed role with the same independently proven source generation,
    /// checksum and size is historical coverage; no download or new hash scan.
    /// A missing source object is simply not enumerated; it is never a delete.
    pub fn classify_prior(&mut self,revision:&str,rows:&[PhoneRole],remote:&RemoteRole,format:OriginalFormat,mut cancelled:impl FnMut()->bool)->Result<Option<IngestOutcome>,IngestError>{
        if cancelled(){return Err(IngestError::Cancelled)}
        if !self.current(){return Err(IngestError::Authority)}
        let mut checked=rows.to_vec();
        for row in &mut checked{
            if row.scope==self.scope&&row.logical_guid.as_deref()==Some(remote.logical_guid.as_str())&&row.role==remote.role&&row.state==LocalState::PresentVerified{
                row.state=LocalState::NeverSavedCloud;
            }
        }
        let ticket=authorize(&self.scope,revision,&checked,remote).map_err(|_|IngestError::Stale)?;
        self.recover_receipt(&ticket,revision,&checked,remote,format,&mut cancelled)
    }
    /// Recover solely the durable native catalog+journal receipt. No second
    /// provider download or stage is necessary. The caller still supplies the
    /// exact trusted ticket, current scope/revision/role and coherent roster;
    /// changed or removed evidence never earns a fresh publication.
    pub fn recover_receipt(&mut self,ticket:&Ticket,revision:&str,rows:&[PhoneRole],remote:&RemoteRole,format:OriginalFormat,mut cancelled:impl FnMut()->bool)->Result<Option<IngestOutcome>,IngestError>{
        self.recover_receipt_with_tier(ticket,revision,rows,remote,format,ProofTier::IndependentDigest,&mut cancelled)
    }
    fn recover_receipt_with_tier(&mut self,ticket:&Ticket,revision:&str,rows:&[PhoneRole],remote:&RemoteRole,format:OriginalFormat,tier:ProofTier,mut cancelled:impl FnMut()->bool)->Result<Option<IngestOutcome>,IngestError>{
        if cancelled(){return Err(IngestError::Cancelled)}
        if !self.current()||ticket.scope!=self.scope||ticket.revision!=revision||&ticket.remote!=remote{return Err(IngestError::Authority)}
        let r=record_with_tier(ticket,format,tier)?;
        // A completed immutable logical role survives a new source revision
        // or newly approved native epoch. Only an exact stable source-version
        // receipt from the same persistent scope is eligible.
        if let Some(exact)=self.jobs.cloud_completed_prior(&r).map_err(|_|IngestError::Journal)?{
            if !exact{return Err(IngestError::Stale)}
            let mut checked=rows.to_vec();
            for row in &mut checked{
                if row.scope==self.scope&&super::uuid(&row.uuid).as_deref()==Some(ticket.uuid.as_str())&&row.role==ticket.remote.role&&row.state==LocalState::PresentVerified{
                    row.state=LocalState::NeverSavedCloud;
                }
            }
            revalidate(ticket,&self.scope,revision,&checked,remote,cancelled()).map_err(|_|IngestError::Stale)?;
            if self.catalog.cloud_alias_prior(&r).map_err(|_|IngestError::Archive)?!=Some(true)
                || match tier {
                    ProofTier::IndependentDigest => self.store.present_with_size(&r.rel,r.size).ok()!=Some(true),
                    ProofTier::AuthenticatedTransport => !verify_retained(&self.store,&self.catalog,&r,&mut cancelled)?,
                }{return Err(IngestError::Unresolved)}
            if cancelled()||!self.current(){return Err(IngestError::Cancelled)}
            return Ok(Some(IngestOutcome::AlreadyPresent))
        }
        let old=self.jobs.cloud_journal_state(&r).map_err(|_|IngestError::Stale)?;
        let alias=self.catalog.cloud_alias(&r).map_err(|_|IngestError::Archive)?;
        if old.as_deref()==Some("published")&&alias==Some(true){
            let mut checked=rows.to_vec();
            for row in &mut checked{
                if row.scope==self.scope&&super::uuid(&row.uuid).as_deref()==Some(ticket.uuid.as_str())&&row.role==ticket.remote.role&&row.state==LocalState::PresentVerified{
                    row.state=LocalState::NeverSavedCloud;
                }
            }
            revalidate(ticket,&self.scope,revision,&checked,remote,cancelled()).map_err(|_|IngestError::Stale)?;
            if !verify_retained(&self.store,&self.catalog,&r,&mut cancelled)?{return Err(IngestError::Unresolved)}
            if cancelled()||!self.current(){return Err(IngestError::Cancelled)}
            self.jobs.cloud_settle(&r).map_err(|_|IngestError::Journal)?;
            return Ok(Some(IngestOutcome::AlreadyPresent))
        }
        if alias.is_some()||matches!(old.as_deref(),Some("published"|"done")){return Err(IngestError::Unresolved)}
        Ok(None)
    }
    /// Read an already-held provider-original stage and publish under the exact
    /// current scope. No provider calls are made here. All identity conflicts
    /// and every historically known native UUID are refused conservatively.
    pub fn ingest(&mut self,ticket:&Ticket,revision:&str,rows:&[PhoneRole],mut original:VerifiedOriginal,mut cancelled:impl FnMut()->bool)->Result<IngestOutcome,IngestError>{
        self.ingest_inner(ticket,revision,rows,&mut original,&mut cancelled,false)
    }
    fn ingest_inner(&mut self,ticket:&Ticket,revision:&str,rows:&[PhoneRole],original:&mut VerifiedOriginal,cancelled:&mut impl FnMut()->bool,fixture_leave_catalog_committed:bool)->Result<IngestOutcome,IngestError>{
        self.ingest_with_tier(ticket,revision,rows,original,cancelled,fixture_leave_catalog_committed,ProofTier::IndependentDigest)
    }
    fn ingest_with_tier(&mut self,ticket:&Ticket,revision:&str,rows:&[PhoneRole],original:&mut VerifiedOriginal,cancelled:&mut impl FnMut()->bool,fixture_leave_catalog_committed:bool,tier:ProofTier)->Result<IngestOutcome,IngestError>{
        if cancelled(){return Err(IngestError::Cancelled)}
        if !self.current()||ticket.scope!=self.scope||ticket.revision!=revision||ticket.remote!=original.remote||!original.visible{return Err(IngestError::Authority)}
        let r=record_with_tier(ticket,original.format,tier)?;
        if let Some(done)=self.recover_receipt_with_tier(ticket,revision,rows,&original.remote,original.format,tier,&mut *cancelled)?{return Ok(done)}
        let old=self.jobs.cloud_journal_state(&r).map_err(|_|IngestError::Stale)?;
        revalidate(ticket,&self.scope,revision,rows,&original.remote,cancelled()).map_err(|_|IngestError::Stale)?;
        if self.jobs.cloud_native_history(self.device.device_id(),r.uuid.as_deref().ok_or(IngestError::Authority)?).map_err(|_|IngestError::Journal)?||self.catalog.cloud_destination_known(&r).map_err(|_|IngestError::Archive)?{
            return Err(IngestError::Conflict)
        }
        // A reserved path surviving without a durable successful publication
        // receipt may be foreign or a crash window. Never adopt it by hash alone.
        if self.store.cloud_target_exists(&r.rel).map_err(|_|IngestError::Archive)?{return Err(IngestError::Unresolved)}
        let meta=original.file.metadata().map_err(|_|IngestError::Integrity)?;
        if !meta.is_file()||meta.len()!=r.size{return Err(IngestError::Integrity)}
        original.file.seek(SeekFrom::Start(0)).map_err(|_|IngestError::Integrity)?;
        verify_stream(ticket,&mut original.file,&mut *cancelled).map_err(|_|if cancelled(){IngestError::Cancelled}else{IngestError::Integrity})?;
        let date=cloud_stage_date(&mut original.file,&r.rel);
        if cancelled()||!self.current(){return Err(IngestError::Cancelled)}
        if old.is_none(){self.jobs.cloud_reserve(self.device.device_id(),&r).map_err(|_|IngestError::Journal)?;}
        original.file.seek(SeekFrom::Start(0)).map_err(|_|IngestError::Integrity)?;
        // Store independently repeats size/SHA over a bounded read, fsyncs,
        // then requires another exact live registry/queue/cancel check before
        // the no-replace operation. Equal target is not a successful adoption.
        let mut revoked=false;
        let result={
            let cancel=RefCell::new(&mut *cancelled);
            self.store.publish_new_cloud(CancelRead{reader:(&mut original.file).take(r.size+1),cancelled:&cancel},&r.rel,r.size,&r.sha,||{
                let ok=!(cancel.borrow_mut())()&&self.current()&&self.jobs.cloud_journal_state(&r).ok().flatten().as_deref()==Some("reserved")
                    && r.uuid.as_deref().is_some_and(|uid|!self.jobs.cloud_native_history(self.device.device_id(),uid).unwrap_or(true))
                    && !self.catalog.cloud_destination_known(&r).unwrap_or(true);
                revoked=!ok;ok
            })
        };
        if result.is_err(){return Err(if revoked||cancelled(){IngestError::Cancelled}else{IngestError::Unresolved})}
        self.jobs.cloud_published(&r).map_err(|_|IngestError::Journal)?;
        if cancelled()||!self.current(){return Err(IngestError::Unresolved)}
        if self.store.cloud_verify(&r.rel,r.size,&r.sha,&mut *cancelled).ok()!=Some(Some(true)){return Err(IngestError::Integrity)}
        let kind=if ticket.remote.role==Role::Still{"photo"}else{"video"};
        self.catalog.cloud_register_dated(self.device.device_id(),kind,&r,Some(date.as_ref())).map_err(|_|IngestError::Unresolved)?;
        // Explicit synthetic crash point; production entry always false.
        if fixture_leave_catalog_committed{return Err(IngestError::Unresolved)}
        self.jobs.cloud_settle(&r).map_err(|_|IngestError::Journal)?;
        Ok(IngestOutcome::Published)
    }
}

/// Parse capture metadata from the verified bounded original, not its file time.
pub(super) fn cloud_stage_date(file:&mut File,rel:&str)->Option<crate::embedded_date::EmbeddedCaptureDate>{
    let ext=Path::new(rel).extension()?.to_str()?.to_ascii_lowercase();
    let result=crate::embedded_date::extract_embedded_capture_date(file,&ext);
    let _=file.seek(SeekFrom::Start(0));result
}
/// Called only after exact catalog+journal receipt agreement. A matching
/// held NTFS metadata fingerprint avoids redundant full content reads; a
/// mismatch rehashes the held file and refreshes or invalidates the cache.
pub(super) fn verify_retained(store:&crate::store::Store,catalog:&crate::catalog::Catalog,r:&Record,cancelled:&mut impl FnMut()->bool)->Result<bool,IngestError>{
    let prior=catalog.cloud_retained_fingerprint(r).map_err(|_|IngestError::Archive)?;
    let parse_date=catalog.cloud_needs_date(r).map_err(|_|IngestError::Archive)?;
    let (exact,fingerprint,date)=store.cloud_verify_capture(&r.rel,r.size,&r.sha,prior,parse_date,cancelled).map_err(|_|IngestError::Unresolved)?;
    if exact==Some(true)&&parse_date{catalog.cloud_record_date(r,date.as_ref()).map_err(|_|IngestError::Archive)?;}
    if prior!=fingerprint{catalog.cloud_save_fingerprint(r,fingerprint).map_err(|_|IngestError::Archive)?;}
    Ok(exact==Some(true))
}
#[cfg(all(test,windows))]
mod tests {
    use super::*;
    const UUID:&str="11111111-1111-1111-1111-111111111111";
    const BYTES:&[u8]=b"Synthetic immutable original bytes";
    struct Fixture{_temp:tempfile::TempDir,root:PathBuf,install:PathBuf,registry:Registry,device:Enrollment,grant:ApprovedCloudScope,rows:Vec<PhoneRole>,remote:RemoteRole}
    impl Fixture{
        fn new()->Self{
            let temp=tempfile::tempdir().unwrap();let root=temp.path().join("archive");std::fs::create_dir(&root).unwrap();
            let install=temp.path().join("install");let meta=metadata::prepare_local_metadata(&root,&install).unwrap();
            let cat=Catalog::open(&meta.join("catalog.db")).unwrap();let jobs=JobManager::open(&meta.join("queue.db")).unwrap();
            let device=Enrollment::from_verified_usb("aabbcc",[7;32],"fixture._apple-mobdev2._tcp.local").unwrap();
            let archive=ArchiveGuard::open(&root).unwrap();let mut registry=Registry::open(&temp.path().join("apple-archive-bindings.db")).unwrap();
            registry.bind(&device,&archive,&cat,&jobs).unwrap();
            let (id,epoch)=registry.cloud_ingest_scope(&device,&archive,&cat,&jobs).unwrap();
            let scope=Scope::from_evidence(device.device_id(),id,"fixture-account","fixture-personal","PrimarySync",epoch).unwrap();
            registry.claim_cloud_owner(&archive,&scope_key(&scope),Some(&device),&cat,&jobs,&install).unwrap();
            let rows=vec![PhoneRole{scope:scope.clone(),uuid:UUID.into(),logical_guid:Some("logical-a".into()),role:Role::Still,mapping_proven:true,state:LocalState::NeverSavedCloud}];
            let remote=RemoteRole{account:"fixture-account".into(),library:"fixture-personal".into(),zone:"PrimarySync".into(),logical_guid:"logical-a".into(),master:"master-a".into(),generation:"v1".into(),role:Role::Still,original:true,size:BYTES.len() as u64,stream_sha:Sha256::digest(BYTES).into()};
            Self{_temp:temp,root,install,registry,device,grant:ApprovedCloudScope{scope},rows,remote}
        }
        fn writer(&self)->CloudWriter<'_>{CloudWriter::open(&self.root,&self.install,&self.registry,&self.device,&self.grant).unwrap()}
        fn original(&self,bytes:&[u8],remote:RemoteRole,format:OriginalFormat)->VerifiedOriginal{
            use std::io::Write;
            let mut f=tempfile::tempfile().unwrap();f.write_all(bytes).unwrap();f.seek(SeekFrom::Start(0)).unwrap();
            VerifiedOriginal{file:f,remote,format,visible:true}
        }
        fn ticket(&self)->Ticket{authorize(&self.grant.scope,"r1",&self.rows,&self.remote).unwrap()}
    }
    #[test]
    fn cloud_ingestion_shared_lease_verified_publication_replay_and_trash(){
        let f=Fixture::new();let ticket=f.ticket();let r=record(&ticket,OriginalFormat::Heic).unwrap();
        let mut w=f.writer();
        assert!(CloudWriter::open(&f.root,&f.install,&f.registry,&f.device,&f.grant).is_err());
        let bad=vec![0;BYTES.len()];
        assert_eq!(w.ingest(&ticket,"r1",&f.rows,f.original(&bad,f.remote.clone(),OriginalFormat::Heic),||false),Err(IngestError::Integrity));
        assert!(w.catalog.all_resources().unwrap().is_empty());
        assert_eq!(w.ingest(&ticket,"r1",&f.rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false),Ok(IngestOutcome::Published));
        assert_eq!(w.catalog.all_resources().unwrap().len(),1);
        assert_eq!(w.jobs.cloud_journal_state(&r).unwrap().as_deref(),Some("done"));
        drop(w);let mut w=f.writer();
        // Source absent after sync is not a local deletion signal. A source
        // reappearance only acknowledges the exact existing archive receipt.
        assert_eq!(w.recover_receipt(&ticket,"r1",&[],&f.remote,OriginalFormat::Heic,||false),Err(IngestError::Stale));
        assert_eq!(std::fs::read(w.store.root().join(&r.rel)).unwrap(),BYTES);
        assert_eq!(w.jobs.cloud_journal_state(&r).unwrap().as_deref(),Some("done"));
        let mut rows=f.rows.clone();rows[0].state=LocalState::PresentVerified;
        assert_eq!(w.ingest(&ticket,"r1",&rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false),Ok(IngestOutcome::AlreadyPresent));
        std::fs::remove_file(w.store.root().join(&r.rel)).unwrap();
        assert_eq!(w.ingest(&ticket,"r1",&rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false),Err(IngestError::Unresolved));
        assert!(!w.store.root().join(&r.rel).exists());
    }
    #[test]
    fn cloud_ingestion_prior_receipt_survives_new_revision_and_explicit_same_scope_epoch(){
        let mut f=Fixture::new();let original_ticket=f.ticket();let r=record(&original_ticket,OriginalFormat::Heic).unwrap();
        let mut w=f.writer();
        assert_eq!(w.classify_prior("r1",&f.rows,&f.remote,OriginalFormat::Heic,||false),Ok(None));
        w.ingest(&original_ticket,"r1",&f.rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false).unwrap();
        let mut rows=f.rows.clone();rows[0].state=LocalState::PresentVerified;
        assert_eq!(w.classify_prior("new-revision",&rows,&f.remote,OriginalFormat::Heic,||false),Ok(Some(IngestOutcome::AlreadyPresent)));
        let mut changed=f.remote.clone();changed.generation="new-generation".into();
        assert_eq!(w.classify_prior("new-revision",&rows,&changed,OriginalFormat::Heic,||false),Err(IngestError::Stale));
        assert_eq!(w.catalog.all_resources().unwrap().len(),1);
        assert_eq!(std::fs::read(w.store.root().join(&r.rel)).unwrap(),BYTES);
        drop(w);
        let token=f.registry.records().unwrap().pop().unwrap().token;
        // Legacy USB-only enrollment has no verified network. Mere toggling
        // must not grant new trust; use the explicit named enrollment fixture.
        f.registry.set_enabled_token(&token,false).unwrap();
        assert!(f.registry.set_enabled_token(&token,true).is_err());
        // Wi-Fi autoimport lane disable is not cloud ownership revocation.
        assert!(CloudWriter::open(&f.root,&f.install,&f.registry,&f.device,&f.grant).is_ok());
        let archive=ArchiveGuard::open(&f.root).unwrap();
        let meta=metadata::existing_install_metadata(&f.root,&f.install).unwrap();
        let cat=Catalog::open(&meta.join("catalog.db")).unwrap();let jobs=JobManager::open(&meta.join("queue.db")).unwrap();
        f.registry.bind_named(&f.device,&archive,&cat,&jobs,"Fixture phone",[3;32]).unwrap();
        assert_eq!(f.registry.records().unwrap().pop().unwrap().token,token);
        assert_eq!(f.registry.cloud_ingest_scope(&f.device,&archive,&cat,&jobs).unwrap().1,f.grant.scope.epoch);
        f.registry.deactivate_cloud_owner_at(&archive,f.grant.scope.epoch).unwrap();
        let inactive=f.registry.cloud_reactivation_epoch(&archive,&scope_key(&f.grant.scope),Some(&f.device)).unwrap();
        f.registry.claim_cloud_owner_with_consent(&archive,&scope_key(&f.grant.scope),Some(&f.device),&cat,&jobs,&f.install,inactive,None).unwrap();
        assert_eq!(std::fs::read(f.root.join(&r.rel)).unwrap(),BYTES);
        let (_,epoch)=f.registry.cloud_ingest_scope(&f.device,&archive,&cat,&jobs).unwrap();
        assert!(epoch>f.grant.scope.epoch);
        assert!(CloudWriter::open(&f.root,&f.install,&f.registry,&f.device,&f.grant).is_err());
        let mut scope=f.grant.scope.clone();scope.epoch=epoch;
        rows[0].scope=scope.clone();
        let mut w=CloudWriter::open(&f.root,&f.install,&f.registry,&f.device,&ApprovedCloudScope{scope}).unwrap();
        assert_eq!(w.classify_prior("epoch-revision",&rows,&f.remote,OriginalFormat::Heic,||false),Ok(Some(IngestOutcome::AlreadyPresent)));
        assert_eq!(w.catalog.all_resources().unwrap().len(),1);
        std::fs::remove_file(w.store.root().join(&r.rel)).unwrap();
        assert_eq!(w.classify_prior("epoch-revision",&rows,&f.remote,OriginalFormat::Heic,||false),Err(IngestError::Unresolved));
        assert!(!w.store.root().join(&r.rel).exists());
    }
    #[test]
    fn cloud_ingestion_catalog_committed_receipt_recovery_and_foreign_account(){
        let f=Fixture::new();let t=f.ticket();let r=record(&t,OriginalFormat::Heic).unwrap();
        let mut w=f.writer();let mut original=f.original(BYTES,f.remote.clone(),OriginalFormat::Heic);
        assert_eq!(w.ingest_inner(&t,"r1",&f.rows,&mut original,&mut ||false,true),Err(IngestError::Unresolved));
        assert_eq!(w.catalog.cloud_alias(&r).unwrap(),Some(true));assert_eq!(w.jobs.cloud_journal_state(&r).unwrap().as_deref(),Some("published"));
        drop(w);
        let mut wrong=f.grant.scope.clone();wrong.account="other".into();
        assert!(CloudWriter::open(&f.root,&f.install,&f.registry,&f.device,&ApprovedCloudScope{scope:wrong}).is_err());
        let mut w=f.writer();assert_eq!(w.recover_receipt(&t,"r1",&f.rows,&f.remote,OriginalFormat::Heic,||false),Ok(Some(IngestOutcome::AlreadyPresent)));
        assert_eq!(w.jobs.cloud_journal_state(&r).unwrap().as_deref(),Some("done"));
        assert_eq!(w.catalog.all_resources().unwrap().len(),1);
    }
    #[test]
    fn cloud_ingestion_unowned_equal_path_and_distinct_same_bytes_are_refused(){
        let f=Fixture::new();let t=f.ticket();let r=record(&t,OriginalFormat::Heic).unwrap();
        let mut w=f.writer();let p=w.store.root().join(&r.rel);std::fs::create_dir_all(p.parent().unwrap()).unwrap();std::fs::write(&p,BYTES).unwrap();
        assert_eq!(w.ingest(&t,"r1",&f.rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false),Err(IngestError::Unresolved));
        assert!(w.catalog.all_resources().unwrap().is_empty());assert_eq!(std::fs::read(&p).unwrap(),BYTES);
        std::fs::remove_file(&p).unwrap();
        w.ingest(&t,"r1",&f.rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false).unwrap();
        let mut rows=f.rows.clone();rows.push(PhoneRole{scope:f.grant.scope.clone(),uuid:"22222222-2222-2222-2222-222222222222".into(),logical_guid:Some("logical-b".into()),role:Role::Still,mapping_proven:true,state:LocalState::NeverSavedCloud});
        let mut b=f.remote.clone();b.logical_guid="logical-b".into();
        let t2=authorize(&f.grant.scope,"r1",&rows,&b).unwrap();
        assert_eq!(w.ingest(&t2,"r1",&rows,f.original(BYTES,b,OriginalFormat::Heic),||false),Err(IngestError::Conflict));
        assert_eq!(w.catalog.all_resources().unwrap().len(),1);
    }
    #[test]
    fn cloud_ingestion_two_bound_archives_equal_ids_and_bytes_stay_separate(){
        let mut f=Fixture::new();
        let second=f._temp.path().join("second");std::fs::create_dir(&second).unwrap();
        let meta=metadata::prepare_local_metadata(&second,&f.install).unwrap();
        let cat=Catalog::open(&meta.join("catalog.db")).unwrap();let jobs=JobManager::open(&meta.join("queue.db")).unwrap();
        let device=Enrollment::from_verified_usb("ddeeff",[8;32],"other._apple-mobdev2._tcp.local").unwrap();
        let held=ArchiveGuard::open(&second).unwrap();f.registry.bind(&device,&held,&cat,&jobs).unwrap();
        let (physical,epoch)=f.registry.cloud_ingest_scope(&device,&held,&cat,&jobs).unwrap();
        let scope=Scope::from_evidence(device.device_id(),physical,"fixture-account","fixture-personal","PrimarySync",epoch).unwrap();
        f.registry.claim_cloud_owner(&held,&scope_key(&scope),Some(&device),&cat,&jobs,&f.install).unwrap();
        let approval=ApprovedCloudScope{scope:scope.clone()};
        let mut rows=f.rows.clone();rows[0].scope=scope.clone();
        let first_ticket=f.ticket();let second_ticket=authorize(&scope,"r1",&rows,&f.remote).unwrap();
        assert!(CloudWriter::open(&second,&f.install,&f.registry,&device,&f.grant).is_err());
        let mut a=f.writer();let mut b=CloudWriter::open(&second,&f.install,&f.registry,&device,&approval).unwrap();
        let first_r=record(&first_ticket,OriginalFormat::Heic).unwrap();let second_r=record(&second_ticket,OriginalFormat::Heic).unwrap();
        assert_ne!(first_r.role_key,second_r.role_key);
        a.ingest(&first_ticket,"r1",&f.rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false).unwrap();
        assert!(b.catalog.all_resources().unwrap().is_empty());
        b.ingest(&second_ticket,"r1",&rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false).unwrap();
        assert_eq!(a.catalog.all_resources().unwrap().len(),1);assert_eq!(b.catalog.all_resources().unwrap().len(),1);
        assert!(a.store.root().join(&first_r.rel).exists());assert!(!a.store.root().join(&second_r.rel).exists());
        assert!(b.store.root().join(&second_r.rel).exists());assert!(!b.store.root().join(&first_r.rel).exists());
    }
    #[test]
    fn cloud_ingestion_strict_store_checks_guard_and_identical_target(){
        let f=Fixture::new();let w=f.writer();let r=record(&f.ticket(),OriginalFormat::Heic).unwrap();
        assert!(w.store.publish_new_cloud(&BYTES[..],&r.rel,r.size,&r.sha,||false).is_err());
        assert!(!w.store.root().join(&r.rel).exists());
        w.store.publish_new_cloud(&BYTES[..],&r.rel,r.size,&r.sha,||true).unwrap();
        assert!(matches!(w.store.publish_new_cloud(&BYTES[..],&r.rel,r.size,&r.sha,||true),
            Err(crate::store::StoreError::OverwriteForbidden(_))));
        assert_eq!(w.store.verify(&r.rel,r.size,&r.sha).unwrap(),Some(true));
    }
    #[test]
    fn cloud_ingestion_rejects_native_history_motion_wrong_role_and_cancel(){
        let f=Fixture::new();let t=f.ticket();let mut w=f.writer();
        assert_eq!(w.ingest(&t,"r1",&f.rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Mov),||false),Err(IngestError::UnsupportedRole));
        assert_eq!(w.ingest(&t,"r1",&f.rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||true),Err(IngestError::Cancelled));
        let mut rows=f.rows.clone();rows[0].role=Role::LiveMotion;let mut remote=f.remote.clone();remote.role=Role::LiveMotion;
        let motion=authorize(&f.grant.scope,"r1",&rows,&remote).unwrap();
        assert_eq!(w.ingest(&motion,"r1",&rows,f.original(BYTES,remote,OriginalFormat::Mov),||false),Err(IngestError::UnsupportedRole));
        let job=w.jobs.claim_independent_wifi(f.device.device_id(),"/DCIM/100APPLE/SYNTH.JPG","imported/synth.jpg",BYTES.len() as u64).unwrap().unwrap();
        let sha=f.remote.stream_sha.iter().map(|v|format!("{v:02x}")).collect::<String>();
        w.jobs.refuse_wifi_restore_observed(job.id,BYTES.len() as u64,&sha,1,Some(UUID)).unwrap();
        assert_eq!(w.ingest(&t,"r1",&f.rows,f.original(BYTES,f.remote.clone(),OriginalFormat::Heic),||false),Err(IngestError::Conflict));
        assert!(w.catalog.all_resources().unwrap().is_empty());
    }
}
