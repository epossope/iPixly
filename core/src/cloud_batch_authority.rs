//! Concrete feature-off native V4 session -> durable native archive adapter.
//! Wire claims become authority only inside the pinned native factory
//! callback, under native selected root/owner/session and held file proof.
use super::*;
use crate::{
    cloud_owner_dialog::{ArchiveConnectIntent,Mode,OperationScope,OwnerInput},
    cloud_owner_wire::{self,v4 as wire},
    cloud_session_envelope::{
        identity::{InstallationGrant,InstallationKey,storage::{InstallationKeyStore,StorageError}},
        provider_material::{ProviderSessionCiphertext,local_candidate},
    },
    apple_metadata::{CloudCommitmentContext,CloudIdentityRoster,CloudSourceRole,cloud_archive_history_for_scope},
    cloud_worker_factory::{self as factory,V4Decision,V4NativeArchive},
};
use std::time::{Instant,SystemTime,UNIX_EPOCH};
use wire::remembered::{RememberScope,InspectedCiphertext,SessionStatus,SaveResult};

/// Trusted native importer-owned gate and OS lock, lent per operation.
/// The implementation waits cancellably on the actual app worker gate,
/// never on UI state, never opens a second writer as a fallback.
pub trait NativeWriterLender{
    /// Exact content tombstone check while actual native gate is already
    /// held. The app must not reacquire its gate here. Unsupported proof
    /// fails closed; callback sees digest/size only, never cloud name/path.
    fn known_removed_content(&self,_size:u64,_sha:&str)->Result<bool,IngestError>{Err(IngestError::Unresolved)}
    fn with_writer(&self,cancelled:&mut dyn FnMut()->bool,
        action:&mut dyn for<'loan> FnMut(&metadata::BorrowedArchiveLease<'loan>)->Result<(),IngestError>)
        ->Result<(),IngestError>;
}
/// Native-only complete coherent PhotoDB observation returned by actual
/// verified bound acquisition. No raw GUID, password or renderer DTO.
pub struct TrustedCloudRoster{roster:CloudIdentityRoster,revision:Key,native_scope:Key,wire_epoch:u64}
impl TrustedCloudRoster{
    /// Caller is trusted native bound AFC acquisition only. Adapter always
    /// rechecks exact source/session/registry/physical scope before use.
    pub fn from_bound_acquisition(roster:CloudIdentityRoster,revision:Key,native_scope:Key,wire_epoch:u64)
        ->Result<Self,IngestError>{
        if revision==[0;32]||native_scope==[0;32]||wire_epoch==0{return Err(IngestError::Authority)}
        Ok(Self{roster,revision,native_scope,wire_epoch})
    }
}
enum Target {Linked{binding:String},Standalone{selection:Option<StandaloneSelection>}}
enum Pending {Mapped(PreparedTransport),CloudOnly(PreparedCloudOnly)}
/// Public native application entry; no Serialize, raw account/credential
/// setter, arbitrary file/path commit or public caller-controlled proof.
/// The selected guard and current registry/metadata handles come from the
/// actual native app state, not a renderer-supplied path.
pub struct BatchAuthority<'a>{
    registry:&'a Registry,active:ArchiveGuard,catalog:&'a Catalog,jobs:&'a JobManager,install:PathBuf,
    operation:Key,native_scope:Key,wire_epoch:u64,binding_id:Key,target:Target,
    intent:Option<ArchiveConnectIntent>,source:Option<wire::SourceScope>,
    owned:Option<OwnedCloudArchive>,mapped:Option<ApprovedSource>,
    last_cloud_still:Option<(TransportCandidate,Key)>,
    snapshot:Option<PhoneSnapshot>,pending:Option<(wire::Ticket,Pending)>,
    collection_tags:std::collections::BTreeMap<String,Vec<crate::catalog::AppleCollectionTag>>,
    lender:Option<&'a dyn NativeWriterLender>,published_originals:u32,content_aliases:u32,recovered_receipts:u32,
    remember_save:wire::RememberSaveOutcome,
    save_stage:u8,
}
fn stable_binding_id(physical:&Key,phone:Option<&str>)->Key{
    let mut h=Sha256::new();h.update(b"iPixly native cloud enrollment binding v1\0");
    h.update(physical);
    if let Some(phone)=phone{h.update(b"phone\0");h.update(phone.as_bytes())}
    else{h.update(b"standalone\0")}
    h.finalize().into()
}
fn unix_now()->Result<u64,factory::Error>{
    SystemTime::now().duration_since(UNIX_EPOCH).map(|v|v.as_secs()).map_err(|_|factory::Error::Native)
}
fn remember_scope(g:&crate::cloud_session_envelope::Grant)->Result<RememberScope,factory::Error>{
    let(a,l,z)=local_candidate::scope(g).map_err(|_|factory::Error::Stale)?;
    let entropy=local_candidate::entropy(g).map_err(|_|factory::Error::Stale)?;
    RememberScope::from_native_scope([a,l,z],entropy).map_err(|_|factory::Error::Stale)
}
fn native_error(e:IngestError)->factory::Error{
    match e{
        IngestError::Authority|IngestError::Stale|IngestError::Cancelled=>factory::Error::Stale,
        IngestError::Integrity=>factory::Error::Identity,
        IngestError::Archive|IngestError::Journal=>factory::Error::Native,
        _=>factory::Error::Refused,
    }
}
impl<'a> BatchAuthority<'a>{
    pub fn provider_available(root:&Path)->bool{factory::reviewed_v4_provider_available(root)}
    pub fn for_linked_archive(registry:&'a Registry,binding:&str,selected:&ArchiveGuard,
        catalog:&'a Catalog,jobs:&'a JobManager,install:&Path,operation:Key,snapshot:Option<PhoneSnapshot>)
        ->Result<Self,IngestError>{
        if operation==[0;32]{return Err(IngestError::Authority)}
        let rec=enrolled(registry,binding)?;
        let active=ArchiveGuard::open(&rec.archive).map_err(|_|IngestError::Archive)?;
        if !active.same_physical_root(selected){return Err(IngestError::Authority)}
        let (native_scope,_)=registry.cloud_linked_scope(&rec.device,&active,catalog,jobs).map_err(|_|IngestError::Authority)?;
        let (physical,wire_epoch)=registry.cloud_ingest_scope(&rec.device,&active,catalog,jobs).map_err(|_|IngestError::Authority)?;
        let binding_id=stable_binding_id(&physical,Some(binding));
        Self::check_handles(&active,catalog,jobs,install)?;
        Ok(Self{registry,active,catalog,jobs,install:install.to_owned(),operation,native_scope,wire_epoch,
            binding_id,target:Target::Linked{binding:binding.into()},intent:None,source:None,owned:None,mapped:None,last_cloud_still:None,snapshot,pending:None,lender:None,published_originals:0,content_aliases:0,recovered_receipts:0,save_stage:0,remember_save:wire::RememberSaveOutcome::NotAttempted,collection_tags:Default::default()})
    }
    pub fn for_standalone_archive(registry:&'a Registry,selected:&ArchiveGuard,catalog:&'a Catalog,
        jobs:&'a JobManager,install:&Path,operation:Key)->Result<Self,IngestError>{
        let selection=StandaloneSelection::review(registry,selected,operation)?;
        let active=ArchiveGuard::open(selected.root()).map_err(|_|IngestError::Archive)?;
        if !active.same_physical_root(selected){return Err(IngestError::Authority)}
        let binding_id=stable_binding_id(&selection.identity,None);
        let native_scope=selection.wire_scope;let wire_epoch=selection.epoch;
        Self::check_handles(&active,catalog,jobs,install)?;
        Ok(Self{registry,active,catalog,jobs,install:install.to_owned(),operation,native_scope,wire_epoch,
            binding_id,target:Target::Standalone{selection:Some(selection)},intent:None,source:None,
            owned:None,mapped:None,last_cloud_still:None,snapshot:None,pending:None,lender:None,published_originals:0,content_aliases:0,recovered_receipts:0,save_stage:0,remember_save:wire::RememberSaveOutcome::NotAttempted,collection_tags:Default::default()})
    }
    /// Supply the actual active ImporterHandle lender. Without one, only
    /// the normal exclusive lease is possible (inactive/synthetic archive).
    /// A busy/invalid lender never falls back to another writer.
    pub fn with_writer_lender(mut self,lender:&'a dyn NativeWriterLender)->Self{
        self.lender=Some(lender);self
    }
    fn with_native_writer<T>(&self,cancelled:&mut dyn FnMut()->bool,
        body:impl for<'loan> FnOnce(Option<&metadata::BorrowedArchiveLease<'loan>>,
            &mut dyn FnMut()->bool)->Result<T,IngestError>)->Result<T,IngestError>{
        if cancelled(){return Err(IngestError::Cancelled)}
        let Some(lender)=self.lender else{return body(None,cancelled)};
        let cancel=RefCell::new(cancelled);let mut body=Some(body);let mut result=None;
        let mut waiting=|| (cancel.borrow_mut())();
        lender.with_writer(&mut waiting,&mut |lease|{
            let run=body.take().ok_or(IngestError::Authority)?;
            let mut check=|| (cancel.borrow_mut())();
            result=Some(run(Some(lease),&mut check));
            Ok(())
        })?;
        result.ok_or(IngestError::Archive)?
    }
    fn native_progress(&self,mut p:wire::Progress)->wire::Progress{
        p.published_originals=self.published_originals;p.content_aliases=self.content_aliases;
        p.recovered_receipts=self.recovered_receipts;p.remember_save=self.remember_save;if self.save_stage!=0{p.save_reason=self.save_stage}p
    }
    fn known_removed(&self,size:u64,sha:&str)->Result<bool,IngestError>{
        if let Some(lender)=self.lender{lender.known_removed_content(size,sha)}
        else{cloud_only_writer::unknown_trash_refusal(self.active.root(),size,sha)}
    }
    fn check_handles(active:&ArchiveGuard,catalog:&Catalog,jobs:&JobManager,install:&Path)->Result<(),IngestError>{
        let meta=metadata::existing_install_metadata(active.root(),install).map_err(|_|IngestError::Archive)?;
        if !catalog.cloud_metadata_matches(&meta.join("catalog.db"))||!jobs.cloud_metadata_matches(&meta.join("queue.db")){
            return Err(IngestError::Authority)
        }
        Ok(())
    }
    /// Exact operation context for trusted native dialog creation. No raw
    /// account/credential data, source identity or path returned to UI.
    pub fn operation_scope(&self)->OperationScope{
        OperationScope::new(self.operation,self.wire_epoch).expect("validated native operation")
    }
    /// Bounded real native V4 session. Package pin remains hard-disabled;
    /// no test, alternate provider or weaker sandbox fallback. The
    /// actual importer must relinquish/lend its existing OS writer lease
    /// before this operation; otherwise native writer refuses safely.
    /// The installation key is native DPAPI authority, never UI data;
    /// derive a scoped, stable key here, not from a transient scan epoch.
    #[cfg(test)]
    pub fn run(self,provider:&Path,scratch:&Path,key:&InstallationKey,grant:&InstallationGrant,
        authorized:impl FnMut()->bool,collect:impl FnMut(Mode,OperationScope)->Result<OwnerInput,cloud_owner_wire::Error>,
        progress:impl FnMut(wire::Progress))->Result<wire::Progress,factory::Error>{
        self.run_with_checkpoint(provider,scratch,key,grant,None,|_|Ok(()),authorized,collect,progress)
    }
    /// Persist only validated fully settled page checkpoints; they remain
    /// scoped to exact account/archive key and must be revalidated on resume.
    /// No checkpoint or an already-complete checkpoint starts a fresh audit.
    #[cfg(test)]
    pub fn run_with_checkpoint(self,provider:&Path,scratch:&Path,key:&InstallationKey,grant:&InstallationGrant,
        checkpoint:Option<&wire::Checkpoint>,persist:impl FnMut(&wire::Checkpoint)->Result<(),factory::Error>,
        mut authorized:impl FnMut()->bool,collect:impl FnMut(Mode,OperationScope)->Result<OwnerInput,cloud_owner_wire::Error>,
        progress:impl FnMut(wire::Progress))->Result<wire::Progress,factory::Error>{
        if !authorized(){return Err(factory::Error::Stale)}
        let binding_key=key.derive_archive_binding(grant,self.binding_id,1).map_err(|_|factory::Error::Stale)?;
        let worker_grant=binding_key.with_key(|k|wire::Grant::from_native_binding(self.operation,self.wire_epoch,*k))
            .map_err(|_|factory::Error::Stale)?;
        drop(binding_key);
        let worker=factory::launch_reviewed_v4_provider(provider,scratch,worker_grant)?;
        self.drive_worker(worker,checkpoint,persist,authorized,collect,progress)
    }
    /// Internal factory-only bridge, also used by isolated zero-network
    /// fixture. There is no public API that accepts an arbitrary worker.
    #[cfg(test)]
    pub(crate) fn drive_worker(mut self,mut worker:factory::V4Operation,checkpoint:Option<&wire::Checkpoint>,
        mut persist:impl FnMut(&wire::Checkpoint)->Result<(),factory::Error>,
        mut authorized:impl FnMut()->bool,mut collect:impl FnMut(Mode,OperationScope)->Result<OwnerInput,cloud_owner_wire::Error>,
        mut progress:impl FnMut(wire::Progress))->Result<wire::Progress,factory::Error>{
        let result=(||{
            worker.authenticate(&mut authorized,|mode,scope|{
                let mut input=collect(mode,scope)?;
                if mode==Mode::AppleAccount{self.intent=input.take_archive_connect_intent();}
                Ok(input)
            })?;
            worker.source(&mut self,&mut authorized)?;progress(self.native_progress(worker.progress()));
            if let Some(c)=checkpoint{worker.resume(c,&mut authorized)?;progress(self.native_progress(worker.progress()));}
            loop{
                if !authorized(){return Err(factory::Error::Stale)}
                let page=worker.page(&mut authorized)?;progress(self.native_progress(worker.progress()));
                for _ in 0..page.planned_resources{
                    let mut active=self.native_progress(worker.progress());
                    active.fetching=true;
                    let p=worker.settle_next(&mut self,&mut authorized,||progress(active))?;
                    progress(self.native_progress(p));
                }
                if !authorized(){return Err(factory::Error::Stale)}
                if let Some(cp)=worker.checkpoint(){persist(&cp)?;}
                if page.finality!=wire::Finality::More{break}
            }
            let p=worker.close(&mut authorized)?;progress(self.native_progress(p));Ok(self.native_progress(p))
        })();
        if result.is_err(){progress(self.native_progress(worker.progress()))}
        result
    }
    /// Production-intended native local session runner. Provider launch pin
    /// remains separately disabled. Automatic runs never invoke collect:
    /// missing/invalid/offline restore is a typed status, no password fallback.
    /// Explicit initial/re-auth interaction may present native dialog only
    /// when no stored candidate is used; one attempt per operation.
    pub fn run_local_session(self,provider:&Path,scratch:&Path,key:&InstallationKey,grant:&InstallationGrant,
        store:&InstallationKeyStore,interactive:bool,lightweight:bool,authorized:impl FnMut()->bool,
        collect:impl FnMut(Mode,OperationScope)->Result<OwnerInput,cloud_owner_wire::Error>,
        load_roster:impl FnMut(CloudCommitmentContext)->Result<Option<TrustedCloudRoster>,IngestError>,
        progress:impl FnMut(wire::Progress))->Result<wire::Progress,factory::Error>{
        self.drive_local_session_worker(key,grant,store,interactive,lightweight,authorized,collect,load_roster,progress,
            |worker_grant|factory::launch_reviewed_v4_provider(provider,scratch,worker_grant))
    }
    /// Same reviewed native flow; explicit owner cancel also interrupts a
    /// blocked private worker read instead of waiting on the bulk deadline.
    pub fn run_local_session_with_cancel(self,provider:&Path,scratch:&Path,key:&InstallationKey,grant:&InstallationGrant,
        store:&InstallationKeyStore,interactive:bool,lightweight:bool,cancel:std::sync::Arc<std::sync::atomic::AtomicBool>,authorized:impl FnMut()->bool,
        collect:impl FnMut(Mode,OperationScope)->Result<OwnerInput,cloud_owner_wire::Error>,
        load_roster:impl FnMut(CloudCommitmentContext)->Result<Option<TrustedCloudRoster>,IngestError>,
        progress:impl FnMut(wire::Progress))->Result<wire::Progress,factory::Error>{
        self.drive_local_session_worker(key,grant,store,interactive,lightweight,authorized,collect,load_roster,progress,
            |worker_grant|factory::launch_reviewed_v4_provider_cancel(provider,scratch,worker_grant,cancel))
    }
    /// Shared exact native session/ledger/store drive. Production launcher is
    /// fixed above; only this module's synthetic tests supply a different
    /// exact pinned zero-capability launcher. No public arbitrary worker API.
    fn drive_local_session_worker(mut self,key:&InstallationKey,grant:&InstallationGrant,
        store:&InstallationKeyStore,interactive:bool,lightweight:bool,mut authorized:impl FnMut()->bool,
        mut collect:impl FnMut(Mode,OperationScope)->Result<OwnerInput,cloud_owner_wire::Error>,
        mut load_roster:impl FnMut(CloudCommitmentContext)->Result<Option<TrustedCloudRoster>,IngestError>,
        mut progress:impl FnMut(wire::Progress),
        launch:impl FnOnce(wire::Grant)->Result<factory::V4Operation,factory::Error>)
        ->Result<wire::Progress,factory::Error>{
        if !authorized(){return Err(factory::Error::Stale)}
        let now=unix_now()?;
        let prior_grant=self.registry.cloud_session_grant(&self.active).map_err(|_|factory::Error::Stale)?;
        let prior=match prior_grant.as_ref(){
            Some(g)=>match store.load_local_candidate(g,now){
                Ok(Some(v))=>Some(v),
                missing @ (Ok(None)|Err(StorageError::Expired)|Err(StorageError::RecoveryRequired))=>{
                    // Explicit reauth may retire the old remembered-session
                    // epoch, even if missing or corrupt. Do not touch an
                    // unverified record. Automatic continuation never prompts.
                    if !interactive{return Err(if matches!(missing,Err(StorageError::Expired)){
                        factory::Error::SessionRequired
                    }else{factory::Error::SessionUnavailable})}
                    if !authorized(){return Err(factory::Error::Stale)}
                    let owner_epoch=self.registry.cloud_ui_scope(&self.active).map_err(|_|factory::Error::Stale)?.1;
                    if owner_epoch!=self.wire_epoch{return Err(factory::Error::Stale)}
                    let expected=local_candidate::entropy(g).map_err(|_|factory::Error::Stale)?;
                    let current=||self.registry.cloud_session_grant(&self.active).ok().flatten()
                        .and_then(|v|local_candidate::entropy(&v).ok())==Some(expected);
                    if !current(){return Err(factory::Error::Stale)}
                    if matches!(missing,Err(StorageError::Expired)){
                        match store.revoke_local_candidate(g,||authorized()&&current()){
                            Ok(())|Err(StorageError::RecoveryRequired)=>{},
                            Err(_)=>return Err(factory::Error::SessionUnavailable),
                        }
                    }
                    if !authorized()||!current(){return Err(factory::Error::Stale)}
                    self.registry.revoke_cloud_session_at(&self.active,owner_epoch).map_err(|_|factory::Error::Stale)?;
                    None
                },
                Err(_)=>return Err(factory::Error::SessionUnavailable),
            },
            None=>None,
        };
        if prior.is_none()&&!interactive{return Err(factory::Error::SessionUnavailable)}
        let had_prior=prior.is_some();
        let binding_key=key.derive_archive_binding(grant,self.binding_id,1).map_err(|_|factory::Error::Stale)?;
        let worker_grant=binding_key.with_key(|k|wire::Grant::from_native_binding(self.operation,self.wire_epoch,*k))
            .map_err(|_|factory::Error::Stale)?;
        let mut worker=launch(worker_grant)?;
        let result=(||{
            if let Some(prior)=prior{
                let g=prior_grant.as_ref().ok_or(factory::Error::Stale)?;
                if !prior.matches_grant(g).map_err(|_|factory::Error::SessionUnavailable)?{return Err(factory::Error::SessionUnavailable)}
                let now=unix_now()?;
                let fresh=local_candidate::inspect_stored(g,ProviderSessionCiphertext::from_ciphertext(prior.ciphertext().to_vec())
                    .map_err(|_|factory::Error::SessionUnavailable)?,now).map_err(|_|factory::Error::SessionUnavailable)?;
                let scope=remember_scope(g)?;
                let cipher=InspectedCiphertext::from_native_inspected(fresh.ciphertext(),fresh.expires(),fresh.ciphertext_sha256(),now)
                    .map_err(|_|factory::Error::SessionUnavailable)?;
                match worker.restore_inspected(&scope,cipher,now,&mut authorized)?{
                    SessionStatus::Ready=>{},
                    SessionStatus::Unavailable|SessionStatus::Refused=>return Err(factory::Error::SessionUnavailable),
                    SessionStatus::ReauthRequired=>{
                        // Never collect password after a failed RESTORE.
                        let expected=local_candidate::entropy(g).map_err(|_|factory::Error::Stale)?;
                        let current=||self.registry.cloud_session_grant(&self.active).ok().flatten()
                            .and_then(|v|local_candidate::entropy(&v).ok())==Some(expected);
                        if authorized()&&current(){
                            let owner_epoch=self.registry.cloud_ui_scope(&self.active).map_err(|_|factory::Error::Stale)?.1;
                    if owner_epoch!=self.wire_epoch{return Err(factory::Error::Stale)}
                            match store.revoke_local_candidate(g,||authorized()&&current()){
                                Ok(())|Err(StorageError::RecoveryRequired)=>{},
                                Err(_)=>return Err(factory::Error::SessionUnavailable),
                            }
                            if !authorized()||!current(){return Err(factory::Error::Stale)}
                            self.registry.revoke_cloud_session_at(&self.active,owner_epoch).map_err(|_|factory::Error::Stale)?;
                        }
                        return Err(factory::Error::SessionRequired)
                    },
                }
            }else{
                if !interactive{return Err(factory::Error::SessionRequired)}
                worker.authenticate(&mut authorized,|mode,scope|{
                    let mut input=collect(mode,scope)?;
                    if mode==Mode::AppleAccount{self.intent=input.take_archive_connect_intent();}
                    Ok(input)
                })?;
            }
            worker.source(&mut self,&mut authorized)?;progress(self.native_progress(worker.progress()));
            // Save/renew before media work, after exact SOURCE authorization. A
            // later transport failure must not discard a validated remembered session.
            let g=self.registry.cloud_session_grant(&self.active).map_err(|_|factory::Error::Stale)?.ok_or(factory::Error::SessionUnavailable)?;
            let expected=local_candidate::entropy(&g).map_err(|_|factory::Error::Stale)?;
            let current=||self.registry.cloud_session_grant(&self.active).ok().flatten()
                .and_then(|v|local_candidate::entropy(&v).ok())==Some(expected);
            let scope=remember_scope(&g)?;
            let now=unix_now()?;
            if !authorized()||!current(){return Err(factory::Error::Stale)}
            self.remember_save=wire::RememberSaveOutcome::Unavailable;
            let saved=match worker.save_reported(&scope,now,&mut authorized)?{
                SaveResult::Reported(report)=>{
                    self.save_stage=16;
                    let expiry=report.expires();let sha=report.sha256();let inspected_now=unix_now()?;
                    let candidate=local_candidate::inspect(&g,ProviderSessionCiphertext::from_ciphertext(report.into_bytes())
                        .map_err(|_|factory::Error::SessionUnavailable)?,inspected_now,expiry).map_err(|_|factory::Error::SessionUnavailable)?;
                    if candidate.ciphertext_sha256()!=sha{return Err(factory::Error::Identity)}
                    self.save_stage=17;
                    store.persist_local_candidate(&g,&candidate,inspected_now,||authorized()&&current())
                        .map_err(|_|factory::Error::SessionUnavailable)?;
                    self.save_stage=18;
                    if !authorized()||!current(){return Err(factory::Error::Stale)}
                    if !store.load_local_candidate(&g,unix_now()?).map_err(|_|factory::Error::SessionUnavailable)?
                        .is_some_and(|v|v.expires()==expiry&&v.ciphertext_sha256()==sha){return Err(factory::Error::SessionUnavailable)}
                    self.save_stage=0;
                    self.remember_save=wire::RememberSaveOutcome::Persisted;
                    true
                },
                SaveResult::NotSaved(status)=>{
                    // A failed fresh reduction is not evidence the prior
                    // already-restored session is invalid. Keep only the
                    // currently valid exact candidate; no new ciphertext.
                    // A later provider RESTORE rejection is the revocation
                    // signal. A fresh session without durable proof must never start media.
                    let retained=had_prior&&authorized()&&current()&&store.load_local_candidate(&g,unix_now()?).map_err(|_|factory::Error::SessionUnavailable)?.is_some();
                    self.remember_save=if retained{wire::RememberSaveOutcome::RetainedPrior}else if status==SessionStatus::Unavailable{wire::RememberSaveOutcome::Unavailable}else{wire::RememberSaveOutcome::Declined};
                    retained
                },
            };
            progress(self.native_progress(worker.progress()));
            if !saved{return Err(factory::Error::SessionUnavailable)}
            // A fresh explicit authentication after a lost/expired session also
            // audits rank zero (including old receipt metadata migrations).
            // Do not delete the previous checkpoint; only replace it after
            // a newly settled page. Exact verified receipts skip bytes.
            let checkpoint=if lightweight||!had_prior{None}else{store.load_checkpoint(self.binding_id).map_err(|_|factory::Error::Native)?};
            if let Some(cp)=checkpoint.as_ref(){worker.resume(cp,&mut authorized)?;progress(self.native_progress(worker.progress()));}
            // Fresh full-rank-zero runs may acquire a coherent phone roster.
            // Light and validated continuation windows retain source provenance
            // independently without rereading the entire iPhone PhotoDB. A
            // previously mapped receipt lacking fresh scope may be deferred,
            // never fabricated or fetched again as a different role.
            if self.mapped.is_some()&&!lightweight&&worker.progress().resumed_from==0{
                let s=self.source.as_ref().ok_or(factory::Error::Stale)?;
                let context=binding_key.with_key(|k|CloudCommitmentContext::new(k,s.account(),s.zone()))
                    .ok_or(factory::Error::Stale)?;
                if let Some(roster)=load_roster(context).map_err(native_error)?{
                    self.install_roster(roster).map_err(native_error)?;
                    // A full source roster can resolve a cover from any prior
                    // window, without downloading the entire phone DB per page.
                    self.reconcile_key_photos(||!authorized())?;
                }
            }
            drop(binding_key);
            // Current reviewed provider enumeration is ASCENDING, not a
            // proven newest/delta lookup. Light takes bounded first window,
            // does not overwrite full continuation; no global completion claim.
            loop{
                if !authorized(){return Err(factory::Error::Stale)}
                let page=worker.page(&mut authorized)?;progress(self.native_progress(worker.progress()));
                for _ in 0..page.planned_resources{
                    let mut active=self.native_progress(worker.progress());
                    active.fetching=true;
                    let p=worker.settle_next(&mut self,&mut authorized,||progress(active))?;
                    progress(self.native_progress(p));
                }
                if !authorized(){return Err(factory::Error::Stale)}
                if !lightweight{if let Some(cp)=worker.checkpoint(){store.persist_checkpoint(self.binding_id,&cp).map_err(|_|factory::Error::Native)?;}}
                if page.finality!=wire::Finality::More{break}
            }
            let p=worker.close(&mut authorized)?;progress(self.native_progress(p));
            Ok(self.native_progress(p))
        })();
        if result.is_err(){progress(self.native_progress(worker.progress()))}
        result
    }
    fn install_roster(&mut self,trusted:TrustedCloudRoster)->Result<(),IngestError>{
        let mapped=self.mapped.as_ref().ok_or(IngestError::Authority)?;
        let s=&mapped.offer.scope;
        if trusted.native_scope!=self.native_scope||trusted.wire_epoch!=self.wire_epoch
            ||trusted.roster.account()!=mapped.offer.context.account||trusted.roster.zone()!=mapped.offer.context.zone
            ||self.registry.cloud_linked_scope(&mapped.offer.device,&self.active,self.catalog,self.jobs).ok()
                !=Some((self.native_scope,self.wire_epoch)){
            return Err(IngestError::Stale)
        }
        let history=cloud_archive_history_for_scope(self.registry,&mapped.offer.device,&self.active,self.catalog,self.jobs,&scope_key(s));
        let mut rows=Vec::new();let mut blocked_guids=Vec::new();
        for r in trusted.roster.rows(){
            let Some(guid)=r.logical_guid.as_ref().map(hex) else{continue}; // no logical assertion from NULL
            if !r.visible{blocked_guids.push(guid);continue}
            // Exact mapped ordinary role only. Unproven local history or
            // visible unsupported role is not a fake phone match. Preserve
            // independent provider provenance unless precise known history
            // requires a mapped/deferred receipt or tombstone.
            let known=history.as_ref().is_some_and(|h|h.has_native_history(&r.local_uuid));
            let state=history.as_ref().map(|h|h.state(r)).unwrap_or(LocalState::RemovedOrUnknown);
            if r.mapping_proven&&r.role==CloudSourceRole::Still&&(known||state==LocalState::NeverSavedCloud){
                if let Some(tags)=r.people.as_deref(){
                    if !tags.is_empty(){self.collection_tags.insert(r.local_uuid.clone(),tags.to_vec());}
                }
                rows.push(PhoneRole{scope:s.clone(),uuid:r.local_uuid.clone(),logical_guid:Some(guid),role:Role::Still,
                    mapping_proven:true,state});
            }else if known{blocked_guids.push(guid)}
        }
        let snapshot=PhoneSnapshot{revision:hex(&trusted.revision),rows,blocked_guids};
        mapped.check_snapshot(&snapshot)?;
        self.snapshot=Some(snapshot);Ok(())
    }
    fn reconcile_key_photos(&self,mut cancelled:impl FnMut()->bool)->Result<(),factory::Error>{
        let (Some(mapped),Some(current),Some(owner))=(&self.mapped,&self.snapshot,&self.owned)else{return Ok(())};
        let scope=&mapped.offer.scope;
        let key=scope_key(scope);
        let device=mapped.offer.device.device_id();
        // No cached phone roster. Only today's exact, visible ordinary still
        // identities with complete history and an Apple-authored key qualify.
        for row in &current.rows{
            if cancelled(){return Err(factory::Error::Stale)}
            if row.state!=LocalState::NeverSavedCloud||row.role!=Role::Still||!row.mapping_proven||row.scope!=*scope{continue}
            let Some(tags)=self.collection_tags.get(&row.uuid)else{continue};
            if !tags.iter().any(|t|t.key_photo.as_ref().is_some_and(|k|k.is_this_photo&&k.source_asset_uuid.eq_ignore_ascii_case(&row.uuid))){continue}
            let Some(guid)=row.logical_guid.as_deref()else{continue};
            if current.blocked_guids.iter().any(|g|g==guid){continue}
            let role=digest(b"iPixly cloud role v1",&[key.as_bytes(),guid.as_bytes(),role_code(Role::Still).as_bytes()]);
            if !matches!(self.jobs.cloud_prior_transport_sha(&role,&key),Ok(Some(_))){continue}
            let repair=self.with_native_writer(&mut cancelled,|loan,mut stop|{
                let grant=ApprovedCloudScope{scope:scope.clone()};
                let w=CloudWriter::open_with_lease(self.active.root(),&self.install,self.registry,&mapped.offer.device,&grant,loan)?;
                let Some(r)=w.catalog.cloud_still_receipt(&key,&role,scope.epoch).map_err(|_|IngestError::Archive)? else{return Ok(())};
                if !w.current()||!owner.current(self.registry,self.catalog,self.jobs)||stop(){return Err(IngestError::Cancelled)}
                if !committed_id(&r.evidence)||!committed_id(&r.source_version)||!committed_id(&r.sha)
                    ||w.jobs.cloud_native_history(device,&row.uuid).map_err(|_|IngestError::Journal)?
                    ||w.jobs.cloud_completed_prior(&r).map_err(|_|IngestError::Journal)?!=Some(true)
                    ||w.catalog.cloud_alias_prior(&r).map_err(|_|IngestError::Archive)?!=Some(true)
                    ||!verify_retained(&w.store,&w.catalog,&r,&mut stop)?{return Ok(())}
                if stop()||!w.current()||!owner.current(self.registry,self.catalog,self.jobs){return Err(IngestError::Cancelled)}
                w.catalog.link_exact_cloud_people(device,&row.uuid,&r,tags).map_err(|_|IngestError::Archive)?;
                Ok(())
            });
            // A missing optional cover must not stop a media transfer. Recheck
            // with the next fresh snapshot. Lost authority still stops the job.
            if matches!(repair,Err(IngestError::Authority|IngestError::Cancelled)){return Err(factory::Error::Stale)}
        }
        Ok(())
    }
    fn candidate(&self,t:&wire::Ticket)->Result<TransportCandidate,factory::Error>{
        let source=self.source.as_ref().ok_or(factory::Error::Stale)?;
        if source!=t.source()||!t.supported_stage(){return Err(factory::Error::Identity)}
        let owned=self.owned.as_ref().ok_or(factory::Error::Stale)?;
        let role=match t.role(){wire::Role::Still=>Role::Still,wire::Role::Video=>Role::Video,
            wire::Role::LiveMotion=>Role::LiveMotion};
        let format=match t.uti(){wire::Uti::Jpeg=>OriginalFormat::Jpeg,wire::Uti::Png=>OriginalFormat::Png,
            wire::Uti::Heic=>OriginalFormat::Heic,wire::Uti::Heif=>OriginalFormat::Heif,wire::Uti::QuickTime=>OriginalFormat::Mov,wire::Uti::Mpeg4=>OriginalFormat::Mp4};
        let c=&owned.context;
        let remote=RemoteRole{account:hex(&c.account),library:hex(&c.library),zone:hex(&c.zone),
            logical_guid:hex(&t.asset()),master:hex(&t.master()),generation:hex(&t.generation()),
            role,original:true,size:t.size(),stream_sha:[0;32]};
        Ok(TransportCandidate{context:c.clone(),remote,format,resource_token:t.token(),resource_grant:t.signed_url_grant(),capture_utc_ms:t.capture_utc_ms()})
    }
    fn choose(&mut self,t:&wire::Ticket,mut cancelled:impl FnMut()->bool)->Result<V4Decision,factory::Error>{
        if cancelled(){return Err(factory::Error::Stale)}
        if self.pending.is_some(){return Err(factory::Error::WorkerProtocol)}
        let candidate=self.candidate(t)?;
        let owned=self.owned.as_ref().ok_or(factory::Error::Stale)?;
        if !owned.current(self.registry,self.catalog,self.jobs){return Err(factory::Error::Stale)}
        let previous=self.last_cloud_still.take();
        let motion=candidate.remote.role==Role::LiveMotion;
        if (motion&&previous.is_none())||(!motion&&candidate.format.extension(candidate.remote.role).is_none()){
            return Ok(V4Decision::Defer(wire::DeferReason::UnsupportedTransport))
        }
        // ALL cloud originals explicitly authorized to separate cloud
        // namespace even when native phone roster unavailable. This is not
        // evidence of absence/match on phone. Known excluded GUIDs defer.
        if self.snapshot.as_ref().is_some_and(|s|s.blocked_guids.contains(&candidate.remote.logical_guid)){
            return Ok(V4Decision::Defer(wire::DeferReason::NotExactPhoneScope))
        }
        let matching=self.snapshot.as_ref().is_some_and(|s|s.rows.iter().any(|r|
            r.logical_guid.as_deref()==Some(candidate.remote.logical_guid.as_str())));
        let prepared=if matching{
            let mapped=self.mapped.as_ref().ok_or(factory::Error::Stale)?;
            let current=self.snapshot.as_ref().ok_or(factory::Error::Stale)?;
            match self.with_native_writer(&mut cancelled,|loan,cancel|
                mapped.classify_mapped_transport(owned,&candidate,current,self.registry,&self.active,self.catalog,
                    self.jobs,&self.install,loan,Some(&self.collection_tags),cancel)){
                Ok(Some(sha))=>return Ok(V4Decision::Saved(sha)),
                Ok(None)=>{},
                Err(IngestError::Cancelled|IngestError::Authority)=>return Err(factory::Error::Stale),
                Err(_)=>return Ok(V4Decision::Defer(wire::DeferReason::Unavailable)),
            }
            match mapped.prepare_transport(candidate,current.clone()){
                Ok(p)=>Pending::Mapped(p),Err(_)=>return Ok(V4Decision::Defer(wire::DeferReason::NotExactPhoneScope))
            }
        }else{
            let plan=if motion{
                let (still,sha)=previous.ok_or(factory::Error::Identity)?;
                owned.prepare_motion(candidate.clone(),self.snapshot.clone(),&still,sha)
            }else{owned.prepare_cloud_only(candidate.clone(),self.snapshot.clone())};
            let p=match plan{
                Ok(p)=>p,Err(_)=>return Ok(V4Decision::Defer(wire::DeferReason::NotExactPhoneScope))
            };
            match self.with_native_writer(&mut cancelled,|loan,cancel|
                owned.classify_cloud_only_with_lease(&p,self.snapshot.as_ref(),self.registry,&self.install,loan,cancel)){
                Ok(Some(sha))=>{
                    if candidate.remote.role==Role::Still{self.last_cloud_still=Some((candidate,sha));}
                    return Ok(V4Decision::Saved(sha))
                },
                Ok(None)=>{},
                Err(IngestError::Cancelled|IngestError::Authority)=>return Err(factory::Error::Stale),
                Err(_)=>return Ok(V4Decision::Defer(wire::DeferReason::Unavailable)),
            }
            Pending::CloudOnly(p)
        };
        if cancelled(){return Err(factory::Error::Stale)}
        let needed=t.size().checked_add(64*1024*1024).ok_or(factory::Error::Identity)?;
        if fs4::available_space(self.active.root()).map_or(true,|free|free<needed){
            return Ok(V4Decision::Defer(wire::DeferReason::Unavailable))
        }
        self.pending=Some((t.clone(),prepared));
        Ok(V4Decision::Fetch)
    }
}
impl V4NativeArchive for BatchAuthority<'_>{
    fn authorize_source(&mut self,source:&wire::SourceScope)->Result<(),factory::Error>{
        if self.source.is_some()||source.operation()!=self.operation||source.epoch()!=self.wire_epoch{
            return Err(factory::Error::Stale)
        }
        Self::check_handles(&self.active,self.catalog,self.jobs,&self.install).map_err(native_error)?;
        let context=AuthenticatedSource{operation:self.operation,native_scope:self.native_scope,epoch:self.wire_epoch,
            account:source.account(),library:source.library(),zone:source.zone()};
        let initial=match self.intent.take(){
            Some(i) if i.matches(self.operation,self.wire_epoch)=>true,
            Some(_)=>return Err(factory::Error::Stale),None=>false,
        };
        let owned=match &mut self.target{
            Target::Linked{binding}=>{
                let offer=SourceOffer::review(self.registry,binding,&self.active,self.catalog,self.jobs,context).map_err(native_error)?;
                let mapped=if initial{
                    let consent=NativeSourceConsent{challenge:offer.challenge.clone()};
                    offer.approve(consent,self.registry,&self.active,self.catalog,self.jobs)
                }else{offer.reuse_owner(self.registry,&self.active,self.catalog,self.jobs)}.map_err(native_error)?;
                let owned=mapped.claim_ownership(self.registry,&self.active,self.catalog,self.jobs,&self.install).map_err(native_error)?;
                // An existing sealed roster must match the exact authenticated
                // scope; never silently attach another source/device.
                if let Some(s)=&self.snapshot{mapped.check_snapshot(s).map_err(native_error)?;}
                self.mapped=Some(mapped);owned
            },
            Target::Standalone{selection}=>{
                let offer=selection.take().ok_or(factory::Error::Stale)?
                    .authorize_source(context,self.registry,&self.active).map_err(native_error)?;
                let approved=if initial{
                    let consent=NativeSourceConsent{challenge:offer.challenge.clone()};
                    offer.approve(consent,self.registry,&self.active)
                }else{offer.reuse_owner(self.registry,&self.active)}.map_err(native_error)?;
                approved.claim_ownership(self.registry,&self.active,self.catalog,self.jobs,&self.install).map_err(native_error)?
            },
        };
        self.source=Some(source.clone());self.owned=Some(owned);Ok(())
    }
    fn release_unavailable(&mut self,ticket:&wire::Ticket)->Result<(),factory::Error>{
        if !self.pending.as_ref().is_some_and(|(expected,_)|expected==ticket){return Err(factory::Error::WorkerProtocol)}
        self.pending=None;
        Ok(())
    }
    fn decide(&mut self,ticket:&wire::Ticket,deadline:Instant,authorized:&mut dyn FnMut()->bool)->Result<V4Decision,factory::Error>{
        self.choose(ticket,||!authorized()||Instant::now()>=deadline)
    }
    fn publish_verified(&mut self,ticket:&wire::Ticket,file:&mut File,sha:Key,deadline:Instant,
        authorized:&mut dyn FnMut()->bool)->Result<Key,factory::Error>{
        if !authorized()||Instant::now()>=deadline{return Err(factory::Error::Stale)}
        let (expected,pending)=self.pending.take().ok_or(factory::Error::WorkerProtocol)?;
        if &expected!=ticket||sha==[0;32]{return Err(factory::Error::Identity)}
        let candidate=self.candidate(ticket)?;
        // Duplicate the factory-owned held handle (no path reopen). It has
        // already independently verified exact private child output identity
        // and full SHA. Native writer performs held rehash and no-clobber.
        let photo=if matches!(&pending,Pending::CloudOnly(_))&&candidate.remote.role==Role::Still{
            Some((candidate.clone(),sha))
        }else{None};
        let stage=TransportStage{candidate,file:file.try_clone().map_err(|_|factory::Error::Identity)?,
            received_size:ticket.size(),parent_sha:sha};
        let mut cancelled=||!authorized()||Instant::now()>=deadline;
        let result=self.with_native_writer(&mut cancelled,|loan,cancel|match pending{
            Pending::Mapped(p)=>{
                let digest=hex(&sha);let size=ticket.size();
                if self.jobs.cloud_refused_content(&digest,size).map_err(|_|IngestError::Journal)?{
                    return Err(IngestError::Unresolved)
                }
                let current=self.catalog.cloud_existing_content(&digest,size).ok().flatten();
                let history=self.jobs.cloud_historical_content(&digest,size).map_err(|_|IngestError::Journal)?;
                if (current.is_none()||history)&&self.known_removed(size,&digest)?{return Err(IngestError::Unresolved)}
                self.mapped.as_ref().ok_or(IngestError::Authority)?
                    .commit_transport_with_lease(p,stage,self.snapshot.as_ref().ok_or(IngestError::Authority)?,self.registry,
                        &self.active,self.catalog,self.jobs,&self.install,loan,Some(&self.collection_tags),cancel)
            },
            Pending::CloudOnly(p)=>self.owned.as_ref().ok_or(IngestError::Authority)?
                .commit_cloud_only_with_lease(p,stage,self.snapshot.as_ref(),self.registry,&self.install,loan,cancel,
                    |size,sha|self.known_removed(size,sha)),
        }).map_err(native_error)?;
        if result!=IngestOutcome::ContentAlreadySaved{self.last_cloud_still=photo;}
        // Both publication and exact durable receipt recovery are ACK-able;
        // factory progress calls this committed, not necessarily new bytes.
        match result{
            IngestOutcome::Published=>self.published_originals=self.published_originals.saturating_add(1),
            IngestOutcome::ContentAlreadySaved=>self.content_aliases=self.content_aliases.saturating_add(1),
            IngestOutcome::AlreadyPresent=>self.recovered_receipts=self.recovered_receipts.saturating_add(1),
        }
        Ok(sha)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use std::{io::Write,time::Duration};
    use crate::cloud_session_envelope::identity::InstallationScope;
    const MEDIA:&[u8]=b"native V4 synthetic stage";
    struct Lab{
        _tmp:tempfile::TempDir,root:PathBuf,install:PathBuf,registry:Registry,active:ArchiveGuard,
        catalog:Catalog,jobs:JobManager,
    }
    impl Lab{
        fn new()->Self{
            let tmp=tempfile::tempdir().unwrap();let root=tmp.path().join("archive");std::fs::create_dir(&root).unwrap();
            let install=tmp.path().join("install");let meta=metadata::prepare_local_metadata(&root,&install).unwrap();
            let catalog=Catalog::open(&meta.join("catalog.db")).unwrap();let jobs=JobManager::open(&meta.join("queue.db")).unwrap();
            let registry=Registry::open(&tmp.path().join("apple-archive-bindings.db")).unwrap();
            let active=ArchiveGuard::open(&root).unwrap();
            Self{_tmp:tmp,root,install,registry,active,catalog,jobs}
        }
        fn standalone(&self,op:u8)->BatchAuthority<'_>{
            BatchAuthority::for_standalone_archive(&self.registry,&self.active,&self.catalog,&self.jobs,
                &self.install,[op;32]).unwrap()
        }
    }
    fn source(op:u8,epoch:u64,account:u8)->wire::SourceScope{
        wire::fixture_source([op;32],epoch,[account;32],[4;32],[5;32],2)
    }
    fn ticket(s:wire::SourceScope,id:u8,role:wire::Role,uti:wire::Uti)->wire::Ticket{
        wire::fixture_ticket(s,[8;32],[id;32],[6;32],[7;32],[9;32],MEDIA.len() as u64,role,uti)
    }
    fn held(bytes:&[u8])->File{
        let mut f=tempfile::tempfile().unwrap();f.write_all(bytes).unwrap();f.seek(SeekFrom::Start(0)).unwrap();f
    }
    fn due()->Instant{Instant::now()+Duration::from_secs(30)}
    #[test]
    fn cloud_batch_authority_owner_consent_receipt_skip_changed_account(){
        let lab=Lab::new();let s=source(1,1,2);
        let mut unauthorized=lab.standalone(1);
        assert!(unauthorized.authorize_source(&s).is_err());assert!(!lab.root.join("imported").exists());
        let mut b=lab.standalone(1);
        b.intent=Some(OwnerInput::fixture_archive_intent([1;32],1));
        b.authorize_source(&s).unwrap();
        let t=ticket(s,12,wire::Role::Still,wire::Uti::Heic);
        assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Fetch));
        let sha:Key=Sha256::digest(MEDIA).into();
        assert_eq!(b.publish_verified(&t,&mut held(MEDIA),sha,due(),&mut||true).unwrap(),sha);
        assert_eq!(lab.catalog.all_resources().unwrap().len(),1);
        let mut reopened=lab.standalone(2);let s=source(2,1,2);
        reopened.authorize_source(&s).unwrap();
        let t=ticket(s,12,wire::Role::Still,wire::Uti::Heic);
        assert!(matches!(reopened.decide(&t,due(),&mut||true).unwrap(),V4Decision::Saved(k) if k==sha));
        let mut wrong=lab.standalone(3);wrong.intent=Some(OwnerInput::fixture_archive_intent([3;32],1));
        assert!(wrong.authorize_source(&source(3,1,99)).is_err());
        assert_eq!(lab.catalog.all_resources().unwrap().len(),1);
    }
    #[test]
    fn cloud_batch_authority_refuses_invalid_scope_ticket_cancel_and_live(){
        let lab=Lab::new();let mut b=lab.standalone(1);
        b.intent=Some(OwnerInput::fixture_archive_intent([1;32],1));let s=source(1,1,2);
        b.authorize_source(&s).unwrap();
        let live=ticket(s.clone(),12,wire::Role::LiveMotion,wire::Uti::QuickTime);
        assert!(matches!(b.decide(&live,due(),&mut||true).unwrap(),V4Decision::Defer(wire::DeferReason::UnsupportedTransport)));
        let t=ticket(s.clone(),13,wire::Role::Still,wire::Uti::Heic);
        assert!(b.decide(&t,Instant::now(),&mut||true).is_err());
        assert!(b.decide(&t,due(),&mut||false).is_err());
        assert!(b.decide(&ticket(source(2,1,2),13,wire::Role::Still,wire::Uti::Heic),due(),&mut||true).is_err());
        assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Fetch));
        let wrong=ticket(s.clone(),14,wire::Role::Still,wire::Uti::Heic);
        assert!(b.publish_verified(&wrong,&mut held(MEDIA),Sha256::digest(MEDIA).into(),due(),&mut||true).is_err());
        assert!(lab.catalog.all_resources().unwrap().is_empty());
        assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Fetch));
        assert!(b.publish_verified(&t,&mut held(&vec![0;MEDIA.len()]),Sha256::digest(MEDIA).into(),due(),&mut||true).is_err());
        assert!(lab.catalog.all_resources().unwrap().is_empty());
    }
    #[test]
    fn live_requires_the_same_master_and_a_retained_visible_still(){
        let lab=Lab::new();let mut b=lab.standalone(1);
        b.intent=Some(OwnerInput::fixture_archive_intent([1;32],1));let s=source(1,1,2);
        b.authorize_source(&s).unwrap();
        let still=ticket(s.clone(),12,wire::Role::Still,wire::Uti::Heic);
        let motion=|master|wire::fixture_ticket(s.clone(),[10;32],[12;32],[master;32],[11;32],[13;32],
            MEDIA.len() as u64,wire::Role::LiveMotion,wire::Uti::QuickTime);
        assert!(matches!(b.decide(&still,due(),&mut||true).unwrap(),V4Decision::Fetch));
        let sha:Key=Sha256::digest(MEDIA).into();
        b.publish_verified(&still,&mut held(MEDIA),sha,due(),&mut||true).unwrap();
        assert!(matches!(b.decide(&motion(16),due(),&mut||true).unwrap(),V4Decision::Defer(_)));
        assert!(matches!(b.decide(&still,due(),&mut||true).unwrap(),V4Decision::Saved(_)));
        assert!(matches!(b.decide(&motion(6),due(),&mut||true).unwrap(),V4Decision::Fetch));
        lab.catalog.set_hidden(lab.catalog.all_resources().unwrap()[0].asset_id,true).unwrap();
        let data=vec![2;MEDIA.len()];
        assert!(b.publish_verified(&motion(6),&mut held(&data),Sha256::digest(&data).into(),due(),&mut||true).is_err());
        assert_eq!(lab.catalog.all_resources().unwrap().len(),1);
    }
    #[test]
    fn cloud_queue_identity_v4_publish_live_pair_and_standalone(){
        let lab=Lab::new();let mut b=lab.standalone(1);
        b.intent=Some(OwnerInput::fixture_archive_intent([1;32],1));let s=source(1,1,2);
        b.authorize_source(&s).unwrap();
        let still=ticket(s.clone(),12,wire::Role::Still,wire::Uti::Heic);
        assert!(matches!(b.decide(&still,due(),&mut||true).unwrap(),V4Decision::Fetch));
        b.publish_verified(&still,&mut held(MEDIA),Sha256::digest(MEDIA).into(),due(),&mut||true).unwrap();
        let motion=wire::fixture_ticket(s.clone(),[10;32],[12;32],[6;32],[11;32],[13;32],
            MEDIA.len() as u64,wire::Role::LiveMotion,wire::Uti::QuickTime);
        let data=vec![2;MEDIA.len()];
        assert!(matches!(b.decide(&motion,due(),&mut||true).unwrap(),V4Decision::Fetch));
        b.publish_verified(&motion,&mut held(&data),Sha256::digest(&data).into(),due(),&mut||true).unwrap();
        let q=lab.jobs.queue_summary().unwrap();
        assert_eq!((q.total,q.done,q.known_media_objects,q.known_media_done,q.known_media_files),(2,2,1,1,2));
        let video=ticket(s,14,wire::Role::Video,wire::Uti::QuickTime);
        let data=vec![3;MEDIA.len()];
        assert!(matches!(b.decide(&video,due(),&mut||true).unwrap(),V4Decision::Fetch));
        b.publish_verified(&video,&mut held(&data),Sha256::digest(&data).into(),due(),&mut||true).unwrap();
        let q=lab.jobs.queue_summary().unwrap();
        assert_eq!((q.total,q.done,q.known_media_objects,q.known_media_done,q.known_media_files),(3,3,2,2,3));
        let resources=lab.catalog.all_resources().unwrap();assert_eq!(resources.len(),3);
        assert_eq!(resources.iter().map(|r|r.asset_id).collect::<std::collections::BTreeSet<_>>().len(),2);
    }
    #[test]
    fn cloud_batch_authority_linked_defers_without_complete_roster_and_mapped_receipt(){
        let mut lab=Lab::new();
        let d=Enrollment::from_verified_usb("aabbcc",[8;32],"fixture._apple-mobdev2._tcp.local").unwrap();
        lab.registry.bind_named(&d,&lab.active,&lab.catalog,&lab.jobs,"Fixture",[3;32]).unwrap();
        let token=lab.registry.records().unwrap().pop().unwrap().token;
        let mut b=BatchAuthority::for_linked_archive(&lab.registry,&token,&lab.active,&lab.catalog,&lab.jobs,&lab.install,[1;32],None).unwrap();
        let epoch=b.wire_epoch;b.intent=Some(OwnerInput::fixture_archive_intent([1;32],epoch));
        let s=source(1,epoch,2);
        b.authorize_source(&s).unwrap();let t=ticket(s,12,wire::Role::Still,wire::Uti::Heic);
        assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Fetch));
        // Fixture discards unexecuted plan before later trusted mapping.
        assert!(matches!(b.pending.take(),Some((_,Pending::CloudOnly(_)))));
        let scope=b.mapped.as_ref().unwrap().offer.scope.clone();
        let roster=PhoneSnapshot{revision:hex(&[11;32]),blocked_guids:vec![],rows:vec![PhoneRole{scope,uuid:"11111111-1111-1111-1111-111111111111".into(),
            logical_guid:Some(hex(&[12;32])),role:Role::Still,mapping_proven:true,state:LocalState::NeverSavedCloud}]};
        b.snapshot=Some(roster.clone());
        assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Fetch));
        let sha:Key=Sha256::digest(MEDIA).into();
        assert_eq!(b.publish_verified(&t,&mut held(MEDIA),sha,due(),&mut||true).unwrap(),sha);
        assert_eq!(lab.catalog.all_resources().unwrap().len(),1);
        let mut new=BatchAuthority::for_linked_archive(&lab.registry,&token,&lab.active,&lab.catalog,&lab.jobs,&lab.install,[2;32],Some(roster)).unwrap();
        let s=source(2,epoch,2);new.authorize_source(&s).unwrap();
        let t=ticket(s,12,wire::Role::Still,wire::Uti::Heic);
        assert!(matches!(new.decide(&t,due(),&mut||true).unwrap(),V4Decision::Saved(k) if k==sha));
    }
    #[test]
    fn exact_later_roster_adds_apple_cover_without_republishing_cloud_original(){
        use crate::catalog::{AppleCollectionKind,AppleCollectionTag,ApplePersonKeyPhoto};
        let mut lab=Lab::new();
        let d=Enrollment::from_verified_usb("aabbcc",[8;32],"fixture._apple-mobdev2._tcp.local").unwrap();
        lab.registry.bind_named(&d,&lab.active,&lab.catalog,&lab.jobs,"Fixture",[3;32]).unwrap();
        let token=lab.registry.records().unwrap().pop().unwrap().token;
        let mut b=BatchAuthority::for_linked_archive(&lab.registry,&token,&lab.active,&lab.catalog,&lab.jobs,&lab.install,[1;32],None).unwrap();
        let epoch=b.wire_epoch;b.intent=Some(OwnerInput::fixture_archive_intent([1;32],epoch));
        let s=source(1,epoch,2);b.authorize_source(&s).unwrap();
        let t=ticket(s,12,wire::Role::Still,wire::Uti::Heic);
        assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Fetch));
        let sha:Key=Sha256::digest(MEDIA).into();
        assert_eq!(b.publish_verified(&t,&mut held(MEDIA),sha,due(),&mut||true).unwrap(),sha);
        assert!(lab.catalog.apple_person_key_photo_ids().unwrap().is_empty());
        let scope=b.mapped.as_ref().unwrap().offer.scope.clone();drop(b);
        let uid="11111111-1111-1111-1111-111111111111".to_owned();
        let row=PhoneRole{scope,uuid:uid.clone(),logical_guid:Some(hex(&[12;32])),role:Role::Still,mapping_proven:true,state:LocalState::NeverSavedCloud};
        let mut roster=PhoneSnapshot{revision:hex(&[11;32]),blocked_guids:vec![],rows:vec![row]};
        let mut b=BatchAuthority::for_linked_archive(&lab.registry,&token,&lab.active,&lab.catalog,&lab.jobs,&lab.install,[2;32],Some(roster.clone())).unwrap();
        let s=source(2,epoch,2);b.authorize_source(&s).unwrap();
        let t=ticket(s,12,wire::Role::Still,wire::Uti::Heic);
        let tag=AppleCollectionTag{kind:AppleCollectionKind::Person,uuid:"22222222-2222-2222-2222-222222222222".into(),
            title:"Fixture".into(),key_photo:Some(ApplePersonKeyPhoto{source_asset_uuid:uid.clone(),is_this_photo:true,apple_crop:None})};
        b.collection_tags.insert(uid,vec![tag]);
        roster.rows[0].state=LocalState::RemovedOrUnknown;b.snapshot=Some(roster.clone());
        assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Defer(_)));
        assert!(lab.catalog.apple_person_key_photo_ids().unwrap().is_empty());
        b.reconcile_key_photos(||false).unwrap();
        assert!(lab.catalog.apple_person_key_photo_ids().unwrap().is_empty());
        roster.rows[0].state=LocalState::NeverSavedCloud;b.snapshot=Some(roster);
        assert!(b.reconcile_key_photos(||true).is_err());
        // This original could be many windows beyond the first live page.
        // The current phone key and both exact durable records suffice.
        b.reconcile_key_photos(||false).unwrap();
        assert_eq!(lab.catalog.apple_person_key_photo_ids().unwrap().len(),1);
        for _ in 0..2{assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Saved(k) if k==sha));}
        assert_eq!(lab.catalog.apple_person_key_photo_ids().unwrap().len(),1);
        assert_eq!(lab.catalog.all_resources().unwrap().len(),1);
    }
    struct Loaner<'a>{
        archive:&'a ArchiveGuard,install:&'a Path,gate:std::sync::Mutex<()>,lock:File,calls:std::cell::Cell<u32>,
    }
    impl NativeWriterLender for Loaner<'_>{
        fn known_removed_content(&self,size:u64,sha:&str)->Result<bool,IngestError>{
            cloud_only_writer::unknown_trash_refusal(self.archive.root(),size,sha)
        }
        fn with_writer(&self,cancelled:&mut dyn FnMut()->bool,
            action:&mut dyn for<'loan> FnMut(&metadata::BorrowedArchiveLease<'loan>)->Result<(),IngestError>)
            ->Result<(),IngestError>{
            if cancelled(){return Err(IngestError::Cancelled)}
            let gate=self.gate.try_lock().map_err(|_|IngestError::Archive)?;
            let loan=metadata::BorrowedArchiveLease::from_importer_guard(self.archive,self.install,&gate,&self.lock)
                .map_err(|_|IngestError::Archive)?;
            self.calls.set(self.calls.get()+1);
            action(&loan)
        }
    }
    #[test]
    fn cloud_batch_authority_borrowed_real_lock_per_callback_never_parallel(){
        let lab=Lab::new();
        let (_,lock)=metadata::cloud_existing_writer(&lab.root,&lab.install).unwrap();
        let lender=Loaner{archive:&lab.active,install:&lab.install,gate:std::sync::Mutex::new(()),lock,calls:std::cell::Cell::new(0)};
        assert!(metadata::cloud_existing_writer(&lab.root,&lab.install).is_err());
        let mut b=lab.standalone(1).with_writer_lender(&lender);
        b.intent=Some(OwnerInput::fixture_archive_intent([1;32],1));let s=source(1,1,2);
        b.authorize_source(&s).unwrap();let t=ticket(s,12,wire::Role::Still,wire::Uti::Heic);
        let busy=lender.gate.lock().unwrap();
        assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Defer(wire::DeferReason::Unavailable)));
        drop(busy);assert!(matches!(b.decide(&t,due(),&mut||true).unwrap(),V4Decision::Fetch));
        assert_eq!(lender.calls.get(),1);assert!(lender.gate.try_lock().is_ok());
        let sha:Key=Sha256::digest(MEDIA).into();
        assert_eq!(b.publish_verified(&t,&mut held(MEDIA),sha,due(),&mut||true).unwrap(),sha);
        assert_eq!(lender.calls.get(),2);assert!(lender.gate.try_lock().is_ok());
        assert_eq!(lab.catalog.all_resources().unwrap().len(),1);
        assert!(metadata::cloud_existing_writer(&lab.root,&lab.install).is_err());
        let wrong=held(MEDIA);let gate=lender.gate.lock().unwrap();
        assert!(metadata::BorrowedArchiveLease::from_importer_guard(&lab.active,&lab.install,&gate,&wrong).is_err());
        drop(gate);drop(b);drop(lender);
        let expected=metadata::existing_install_metadata(&lab.root,&lab.install).unwrap().join("import-worker.lock");
        let unlocked=std::fs::OpenOptions::new().read(true).write(true).open(expected).unwrap();
        let gate=std::sync::Mutex::new(());let g=gate.lock().unwrap();
        assert!(metadata::BorrowedArchiveLease::from_importer_guard(&lab.active,&lab.install,&g,&unlocked).is_err());
    }
    #[cfg(all(feature="experimental-cloud-v4-session-wire",feature="experimental-cloud-session-local-candidate",feature="experimental-cloud-v4-factory"))]
    #[test]
    #[ignore="exact separate zero-network remembered-session package; ephemeral archive/install only"]
    fn cloud_batch_authority_actual_native_remembered_session_roundtrip(){
        use std::{sync::atomic::Ordering,cell::{Cell,RefCell}};
        use crate::cloud_session_envelope::identity::storage::{InstallationKeyStore,OwnershipState};
        let source=PathBuf::from(std::env::var_os("IPIXLY_FACTORY_V4_REMEMBER_SYNTHETIC_SOURCE").unwrap());
        let scratch_base=tempfile::tempdir_in(std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE").unwrap()).unwrap();
        let scratch=scratch_base.path().join("iPixly data").join("cloud-owner-scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        let lab=Lab::new();
        std::fs::create_dir(lab.install.join("config")).unwrap();
        let store=InstallationKeyStore::open_install_data(&lab.install).unwrap();
        let key=store.create_initial(||{
            if lab.registry.has_any_cloud_ownership().unwrap(){Ok(OwnershipState::PriorCloudOwnership)}
            else{Ok(OwnershipState::NoPriorCloudOwnership)}
        }).unwrap();
        let (_,lock)=metadata::cloud_existing_writer(&lab.root,&lab.install).unwrap();
        let lender=Loaner{archive:&lab.active,install:&lab.install,gate:std::sync::Mutex::new(()),lock,calls:Cell::new(0)};
        let prompts=Cell::new(0usize);let launches=Cell::new(0usize);
        let work=|op:u8,interactive:bool,lightweight:bool|{
            let b=lab.standalone(op).with_writer_lender(&lender);
            let cleanup=RefCell::new(None);
            let result=b.drive_local_session_worker(&key,store.grant(),&store,interactive,lightweight,||true,
                |mode,scope|{
                    // Automatic continuation must never invoke this callback.
                    assert!(interactive,"unexpected native password prompt during restore");
                    prompts.set(prompts.get()+1);
                    Ok(OwnerInput::fixture_v4_worker_input(mode,scope))
                },|_|Ok(None),|_|{},|wire_grant|{
                    launches.set(launches.get()+1);
                    let(worker,done)=factory::launch_synthetic_v4_remember(&source,&scratch,wire_grant)?;
                    *cleanup.borrow_mut()=Some(done);
                    Ok(worker)
                });
            if let Some(done)=cleanup.into_inner(){assert!(done.load(Ordering::Acquire),"synthetic process/scratch cleanup")}
            assert!(lender.gate.try_lock().is_ok());
            result
        };
        let first=work(1,true,false).unwrap();
        assert!(prompts.get()>0);
        let prompt_count=prompts.get();
        assert_eq!(launches.get(),1);
        assert_eq!(first.library_count,Some(65));assert_eq!(first.next_rank,64);
        assert_eq!(first.committed,65);assert_eq!(first.deferred_unsupported,0);
        let grant=lab.registry.cloud_session_grant(&lab.active).unwrap().unwrap();
        let saved=store.load_local_candidate(&grant,unix_now().unwrap()).unwrap().unwrap();
        assert!(saved.matches_grant(&grant).unwrap());
        let resources=lab.catalog.all_resources().unwrap();
        assert_eq!(resources.len(),65);
        let motion=resources.iter().find(|r|r.kind=="live_video").unwrap();
        assert_eq!(resources.iter().filter(|r|r.asset_id==motion.asset_id&&r.kind=="original").count(),1);
        assert!(lab.catalog.live_protected_assets().unwrap().contains(&motion.asset_id));
        let second=work(2,false,false).unwrap();
        assert_eq!(prompts.get(),prompt_count);assert_eq!(launches.get(),2);
        assert_eq!(second.resumed_from,64);assert_eq!(second.committed,1);assert!(second.reached_provider_end);
        assert_eq!(lab.catalog.all_resources().unwrap().len(),66);
        let saved2=store.load_local_candidate(&grant,unix_now().unwrap()).unwrap().unwrap();
        let hash2=saved2.ciphertext_sha256();
        // The fixture deliberately refuses re-saving for op3. A valid previous
        // restored candidate remains intact; lightweight audit stages nothing.
        let third=work(3,false,true).unwrap();
        assert_eq!(prompts.get(),prompt_count);assert_eq!(third.committed,0);assert_eq!(third.staged,0);
        assert_eq!(store.load_local_candidate(&grant,unix_now().unwrap()).unwrap().unwrap().ciphertext_sha256(),hash2);
        assert_eq!(lab.catalog.all_resources().unwrap().len(),66);
        // Corrupt exact own fixture ciphertext only. Automatic mode returns
        // unavailable without launch or prompt; explicit action retires
        // the old session epoch, preserves corrupt record, logs in once.
        let old_entropy=local_candidate::entropy(&grant).unwrap();
        let bad_path=lab.install.join("config").join(format!("cloud-session-{}.dpapi",hex(&old_entropy)));
        std::fs::write(&bad_path,b"synthetic-corrupt-ciphertext").unwrap();
        let before_launch=launches.get();
        assert!(matches!(work(4,false,true),Err(factory::Error::SessionUnavailable)));
        assert_eq!(launches.get(),before_launch);assert_eq!(prompts.get(),prompt_count);
        // CryptUnprotectData cannot distinguish a temporarily unusable key
        // from damaged bytes here. Even interactive connect must not rotate
        // a potentially recoverable session or silently open another login.
        assert!(matches!(work(4,true,true),Err(factory::Error::SessionUnavailable)));
        assert_eq!(launches.get(),before_launch);assert_eq!(prompts.get(),prompt_count);
        assert_eq!(local_candidate::entropy(&lab.registry.cloud_session_grant(&lab.active).unwrap().unwrap()).unwrap(),old_entropy);
        // Simulate the owner's explicit session revocation. The old ciphertext
        // remains inaccessible, then a new deliberate connect can proceed.
        let owner_epoch=lab.registry.cloud_ui_scope(&lab.active).unwrap().1;
        lab.registry.revoke_cloud_session_at(&lab.active,owner_epoch).unwrap();
        let explicit=work(4,true,true).unwrap();
        assert_eq!(explicit.committed,0);assert_eq!(prompts.get(),prompt_count*2);
        assert_eq!(std::fs::read(bad_path).unwrap(),b"synthetic-corrupt-ciphertext");
        let renewed=lab.registry.cloud_session_grant(&lab.active).unwrap().unwrap();
        assert_ne!(local_candidate::entropy(&renewed).unwrap(),old_entropy);
        assert!(store.load_local_candidate(&renewed,unix_now().unwrap()).unwrap().is_some());
        // Explicit disconnect revokes only exact ciphertext and session epoch.
        // Archive ownership and files remain; next auto mode requires login.
        store.revoke_local_candidate(&renewed,||true).unwrap();
        let owner_epoch=lab.registry.cloud_ui_scope(&lab.active).unwrap().1;
        lab.registry.revoke_cloud_session_at(&lab.active,owner_epoch).unwrap();
        let before_launch=launches.get();
        assert!(matches!(work(5,false,true),Err(factory::Error::SessionUnavailable)));
        assert_eq!(launches.get(),before_launch);
        // Same fixture refuses save on 3. This time there is NO prior.
        // SOURCE may succeed, but no page, download or writer is permitted.
        let writes=lender.calls.get();
        assert!(matches!(work(3,true,false),Err(factory::Error::SessionUnavailable)));
        assert_eq!(lender.calls.get(),writes);
        assert_eq!(lab.catalog.all_resources().unwrap().len(),66);
        for r in lab.catalog.all_resources().unwrap(){
            let data=std::fs::read(lab.root.join(&r.rel_path)).unwrap();
            assert_eq!(hex(&Sha256::digest(&data).into()),r.sha256);
            assert_eq!(data.len() as u64,r.size);
        }
        assert!(store.load().is_ok());
    }
    #[test]
    #[ignore="exact zero-network early-save fixture; ephemeral archive/install only"]
    fn cloud_batch_authority_interrupted_24_receipts_continue_without_new_login(){
        use std::{sync::atomic::Ordering,cell::{Cell,RefCell}};
        use crate::cloud_session_envelope::identity::storage::{InstallationKeyStore,OwnershipState};
        let source=PathBuf::from(std::env::var_os("IPIXLY_FACTORY_V4_REMEMBER_SYNTHETIC_SOURCE").unwrap());
        let scratch_base=tempfile::tempdir_in(std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE").unwrap()).unwrap();
        let scratch=scratch_base.path().join("iPixly data").join("cloud-owner-scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        let lab=Lab::new();std::fs::create_dir(lab.install.join("config")).unwrap();
        let store=InstallationKeyStore::open_install_data(&lab.install).unwrap();
        let key=store.create_initial(||Ok(OwnershipState::NoPriorCloudOwnership)).unwrap();
        let (_,lock)=metadata::cloud_existing_writer(&lab.root,&lab.install).unwrap();
        let lender=Loaner{archive:&lab.active,install:&lab.install,gate:std::sync::Mutex::new(()),lock,calls:Cell::new(0)};
        let prompts=Cell::new(0usize);
        let run=|op:u8,interactive:bool,interrupt:bool|{
            let b=lab.standalone(op).with_writer_lender(&lender);
            let allowed=Cell::new(true);let cleanup=RefCell::new(None);
            let result=b.drive_local_session_worker(&key,store.grant(),&store,interactive,false,||allowed.get(),
                |mode,scope|{assert!(interactive,"restore must not prompt");prompts.set(prompts.get()+1);Ok(OwnerInput::fixture_v4_worker_input(mode,scope))},
                |_|Ok(None),|p|if interrupt&&p.committed>=24{allowed.set(false)},|wire_grant|{
                    let(worker,done)=factory::launch_synthetic_v4_remember(&source,&scratch,wire_grant)?;
                    *cleanup.borrow_mut()=Some(done);Ok(worker)
                });
            if let Some(done)=cleanup.into_inner(){assert!(done.load(Ordering::Acquire))}
            assert!(lender.gate.try_lock().is_ok());result
        };
        assert!(matches!(run(6,true,true),Err(factory::Error::Stale)));
        assert_eq!(lab.catalog.all_resources().unwrap().len(),24);
        let grant=lab.registry.cloud_session_grant(&lab.active).unwrap().unwrap();
        assert!(store.load_local_candidate(&grant,unix_now().unwrap()).unwrap().is_some());
        let previous=lab.catalog.all_resources().unwrap();
        let prompt_count=prompts.get();assert!(prompt_count>0);
        let mut completed=false;
        for op in 7..10{
            let p=run(op,false,false).unwrap();
            assert_eq!(prompts.get(),prompt_count);
            if p.reached_provider_end{completed=true;break}
        }
        // Same exact held-native store as production; only numeric aggregate
        // journal entries, no scope, filename, credentials or raw exceptions.
        let entry=crate::cloud_journal::Entry::terminal(unix_now().unwrap(),&Err(factory::Error::WorkerTransport),None);
        for _ in 0..50{store.append_cloud_journal(entry).unwrap();}
        let journal=std::fs::read_to_string(lab.install.join("config/cloud-sync-journal.tsv")).unwrap();
        assert_eq!(journal.lines().count(),49);assert!(journal.lines().skip(1).all(|r|r.split('\t').count()==23));
        assert!(completed);let all=lab.catalog.all_resources().unwrap();assert_eq!(all.len(),66);
        for r in previous{assert!(all.iter().any(|v|v.rel_path==r.rel_path&&v.sha256==r.sha256&&v.size==r.size));}
        let mut received=Vec::new();
        for r in all{
            let data=std::fs::read(lab.root.join(&r.rel_path)).unwrap();
            assert_eq!(hex(&Sha256::digest(&data).into()),r.sha256);
            assert_eq!(data.len() as u64,r.size);received.push((r.size,r.sha256));
        }
        let manifest=include_str!("../../tools/icloud-direct-lab/audit/synthetic-v4-media.json");
        let mut expected=Vec::new();let mut sha=String::new();
        for line in manifest.lines().map(str::trim){
            if let Some(s)=line.strip_prefix(r#""sha256": ""#){sha=s.trim_end_matches(',').trim_end_matches('"').to_owned();}
            if let Some(s)=line.strip_prefix(r#""size": "#){expected.push((s.trim_end_matches(',').parse::<u64>().unwrap(),sha.clone()));}
        }
        received.sort();expected.sort();assert_eq!(received,expected);
        // Simulate an old-version partial archive with a lost remembered
        // session and a prior completed checkpoint. Explicit reauth starts
        // rank zero but never deletes the old checkpoint before new settlement.
        store.revoke_local_candidate(&grant,||true).unwrap();
        let before=prompts.get();let replay=run(10,true,false).unwrap();
        assert!(prompts.get()>before);assert_eq!(replay.resumed_from,0);
        assert_eq!(replay.committed,0);assert_eq!(replay.remember_save,wire::RememberSaveOutcome::Persisted);
        assert_eq!(lab.catalog.all_resources().unwrap().len(),66);
    }
    #[test]
    #[ignore="exact distinct zero-network synthetic package and ephemeral archive only"]
    fn cloud_batch_authority_actual_zero_network_job_to_writer_continuation(){
        use std::sync::atomic::Ordering;
        let source=PathBuf::from(std::env::var_os("IPIXLY_FACTORY_V4_SYNTHETIC_SOURCE").unwrap());
        let scratch_base=tempfile::tempdir_in(std::env::var_os("IPIXLY_FACTORY_OWNER_TEST_BASE").unwrap()).unwrap();
        let scratch=scratch_base.path().join("iPixly data").join("cloud-owner-scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        let lab=Lab::new();
        let (_,lock)=metadata::cloud_existing_writer(&lab.root,&lab.install).unwrap();
        let lender=Loaner{archive:&lab.active,install:&lab.install,gate:std::sync::Mutex::new(()),lock,calls:std::cell::Cell::new(0)};
        let grant=InstallationGrant::reviewed(InstallationScope::new([3;32],1).unwrap(),true);
        let key=InstallationKey::generate(&grant).unwrap();
        let work=|op:u8,from:Option<&wire::Checkpoint>|{
            let b=lab.standalone(op).with_writer_lender(&lender);
            let derived=key.derive_archive_binding(&grant,b.binding_id,1).unwrap();
            let wire_grant=derived.with_key(|k|wire::Grant::from_native_binding([op;32],1,*k)).unwrap();
            drop(derived);
            let(worker,cleanup)=factory::launch_synthetic_v4(&source,&scratch,wire_grant).unwrap();
            let mut checkpoint=None;
            let p=b.drive_worker(worker,from,|cp|{checkpoint=Some(cp.clone());Ok(())},||true,
                |mode,scope|Ok(OwnerInput::fixture_v4_worker_input(mode,scope)),|_|{}).unwrap();
            assert!(cleanup.load(Ordering::Acquire));
            assert!(lender.gate.try_lock().is_ok());
            (p,checkpoint)
        };
        let(a,cp)=work(1,None);
        assert_eq!(a.library_count,Some(65));assert_eq!(a.next_rank,64);
        assert_eq!(a.committed,65);assert_eq!(a.deferred_unsupported,0);assert!(!a.reached_provider_end);
        let cp=cp.unwrap();assert_eq!(cp.rank(),64);
        let(b,end)=work(2,Some(&cp));
        assert_eq!(b.resumed_from,64);assert_eq!(b.committed,1);assert!(b.reached_provider_end);
        assert!(end.unwrap().at_end());assert_eq!(lab.catalog.all_resources().unwrap().len(),66);
        // Exact reviewed fixture manifest: expected 65 original photos/video,
        // plus one exact motion companion. Compare actual archive bytes and catalog.
        let manifest=std::fs::read_to_string(source.join("fixture").join("expected-media.json")).unwrap();
        let mut expected=Vec::new();let mut role=0u64;let mut sha=String::new();
        for line in manifest.lines(){
            let line=line.trim();
            if let Some(s)=line.strip_prefix(r#""role": "#){role=s.trim_end_matches(',').parse().unwrap();}
            if let Some(s)=line.strip_prefix(r#""sha256": ""#){sha=s.trim_end_matches(',').trim_end_matches('"').to_owned();}
            if let Some(s)=line.strip_prefix(r#""size": "#){
                let size=s.trim_end_matches(',').parse::<u64>().unwrap();
                if matches!(role,1..=3){assert_eq!(sha.len(),64);expected.push((size,sha.clone()));}
            }
        }
        expected.sort();assert_eq!(expected.len(),66);
        let mut actual=Vec::new();
        for r in lab.catalog.all_resources().unwrap(){
            let bytes=std::fs::read(lab.root.join(&r.rel_path)).unwrap();
            let hash=hex(&Sha256::digest(&bytes).into());assert_eq!(hash,r.sha256);
            assert_eq!(bytes.len() as u64,r.size);actual.push((r.size,hash));
        }
        actual.sort();assert_eq!(actual,expected);
        // Next bounded audit performs no staged GETs for existing originals.
        let(c,cp)=work(3,None);
        assert_eq!(c.skipped_saved,65);assert_eq!(c.committed,0);assert_eq!(c.staged,0);assert_eq!(c.deferred_unsupported,0);
        let(d,end)=work(4,Some(&cp.unwrap()));
        assert_eq!(d.skipped_saved,1);assert_eq!(d.committed,0);assert_eq!(d.staged,0);assert!(end.unwrap().at_end());
        assert_eq!(lab.catalog.all_resources().unwrap().len(),66);
        assert!(lender.calls.get()>65);
        assert!(metadata::cloud_existing_writer(&lab.root,&lab.install).is_err());
    }
    #[test]
    fn cloud_batch_authority_no_unpinned_launch_with_or_without_local_feature(){
        let lab=Lab::new();let b=lab.standalone(1);
        let grant=InstallationGrant::reviewed(InstallationScope::new([3;32],1).unwrap(),true);
        let key=InstallationKey::generate(&grant).unwrap();
        let absent=lab._tmp.path().join("not-used");
        let result=b.run(&absent,&absent,&key,&grant,||true,|_,_|panic!("no actual prompt"),|_|{});
        assert_eq!(result,Err(if cfg!(feature="experimental-cloud-v4-provider-local"){factory::Error::PackagePin}else{factory::Error::Disabled}));
        assert!(!absent.exists());assert!(lab.catalog.all_resources().unwrap().is_empty());
    }
}
