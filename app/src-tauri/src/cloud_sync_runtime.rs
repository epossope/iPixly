//! Native-only runtime state/DTO for the production iCloud lane. It cannot
//! initiate an account connection, build a grant, or write a file. Only a
//! trusted native owner driver can begin/finish an operation. The renderer
//! receives aggregate counters and a validated opaque selected scope.
use ipixly_core::cloud_owner_wire::v4::{FailureClass,Progress,RememberSaveOutcome};
use serde::Serialize;
use std::{collections::HashMap,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}}};

#[derive(Clone,Debug,Eq,PartialEq,Serialize,serde::Deserialize)]
pub(crate) struct Scope{pub binding_token:String,pub epoch:u64}
impl Scope{
    pub(crate) fn valid(&self)->bool{
        self.epoch>0&&self.epoch<=9_007_199_254_740_991&&self.binding_token.len()==64&&
        self.binding_token.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))&&self.binding_token.bytes().any(|b|b!=b'0')
    }
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize)]
pub(crate) struct Target{pub scope:Scope,pub archive:String,pub device_label:String,pub linked_to_phone:bool}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum Phase{
    Unavailable,Disconnected,Connecting,Authenticating,Checking,Syncing,Saving,Waiting,Disabled,Paused,Pausing,Retry,NetworkUnavailable,ArchiveUnavailable,
    Reauthenticate,SessionNotSaved,Completed,Partial,Error,Disconnecting
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum Session{None,Authenticated,Expired,Unknown,Unstored}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum ScanKind{Full,Lightweight}
#[derive(Clone,Debug,Serialize)]
pub(crate) struct Counts{
    unavailable_assets:u32,library_count:Option<u64>,scanned_assets:u32,scanned_this_batch:u32,resumed_from:u32,next_rank:u32,reached_provider_end:bool,restarted:bool,planned_resources:u32,
    skipped_saved:u32,deferred:u32,deferred_unsupported:u32,deferred_scope:u32,deferred_unavailable:u32,staged:u32,committed:u32,published_originals:u32,content_aliases:u32,recovered_receipts:u32,failed:u32,
    staged_bytes:u64,committed_bytes:u64,closed:bool,enumeration_complete:bool,failure:Option<&'static str>
}
impl From<Progress> for Counts{
    fn from(p:Progress)->Self{Self{
        unavailable_assets:p.unavailable_assets,library_count:p.library_count,scanned_assets:p.resumed_from.saturating_add(p.scanned_assets),scanned_this_batch:p.scanned_assets,resumed_from:p.resumed_from,next_rank:p.next_rank,reached_provider_end:p.reached_provider_end,restarted:p.restarted,planned_resources:p.planned_resources,
        skipped_saved:p.skipped_saved,deferred:p.deferred,deferred_unsupported:p.deferred_unsupported,deferred_scope:p.deferred_scope,deferred_unavailable:p.deferred_unavailable,
        staged:p.staged,committed:p.committed,published_originals:p.published_originals,content_aliases:p.content_aliases,recovered_receipts:p.recovered_receipts,failed:p.failed,staged_bytes:p.staged_bytes,committed_bytes:p.committed_bytes,closed:p.closed,enumeration_complete:p.enumeration_complete,
        failure:p.failure.map(|f|match f{
            FailureClass::Protocol=>"protocol",FailureClass::RetryableTransport=>"retryable_transport",FailureClass::StaleOrCancelled=>"stale_or_cancelled",
            FailureClass::ProviderCount=>"provider_count",FailureClass::ProviderPage=>"provider_page",FailureClass::ProviderFetch=>"provider_fetch",FailureClass::ProviderRefused=>"provider_refused",
            FailureClass::Authentication=>"authentication",FailureClass::LocalDisk=>"local_disk",FailureClass::NativeVerification=>"native_verification",
        }),
    }}
}
#[derive(Clone,Debug,Serialize)]
pub(crate) struct Status{
    pub transfer_summary:TransferSummary,
    pub scope:Scope,pub phase:Phase,pub session:Session,pub enabled:bool,pub paused:bool,pub active:bool,pub pause_pending:bool,pub progress:Option<Counts>,pub progress_current:bool,pub scan_kind:Option<ScanKind>,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum StartKind{Connect,Sync}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum RuntimeError{BadScope,Busy,Disabled,NeedsLogin,Stale,Untrusted}
// Count only actual physical publications once per native operation. The
// coverage totals describe nonoverlapping closed windows, not a guessed archive
// size; a retry, changed count or rank-zero audit can never add overlap.
#[derive(Clone,Debug,Default,Serialize)]
pub(crate) struct TransferSummary{
    published_since_connect:u64,coverage:Option<SettledCoverage>,
}
#[derive(Clone,Debug,Serialize)]
struct SettledCoverage{
    library_count:u64,from_rank:u32,to_rank:u32,covered_objects:u32,already_saved:u64,
    deferred_unsupported:u64,deferred_scope:u64,deferred_unavailable:u64,unavailable_objects:u64,gap_reason_counts:[u64;5],
}
#[derive(Default)]
struct TransferTally{
    published:u64,active_published:u32,coverage:Option<SettledCoverage>,active_range_seen:bool,
}
impl TransferTally{
    fn observe(&mut self,v:Progress){
        self.active_published=self.active_published.max(v.published_originals.min(v.committed));
        // SOURCE alone has no verified cursor; keep previous totals during
        // authentication. Once a new range is proven, retire stale coverage.
        if !self.active_range_seen&&v.library_count.is_some()&&(v.resumed_from>0||v.scanned_assets>0||v.restarted){
            self.active_range_seen=true;
            if self.coverage.as_ref().is_some_and(|x|Some(x.library_count)!=v.library_count||x.to_rank>v.resumed_from){
                self.coverage=None;
            }
        }
    }
    fn finish(&mut self,v:Option<Progress>){
        if let Some(p)=v{
            self.observe(p);
            let end=p.resumed_from.checked_add(p.scanned_assets);
            let settled=p.skipped_saved.checked_add(p.committed).and_then(|x|x.checked_add(p.deferred));
            if let Some(count)=p.library_count.filter(|&c|u64::from(p.next_rank)<=c){
                if p.closed&&p.failure.is_none()&&p.failed==0&&p.scanned_assets>0&&end==Some(p.next_rank)&&settled==Some(p.planned_resources)
                    &&p.deferred_unsupported.checked_add(p.deferred_scope).and_then(|x|x.checked_add(p.deferred_unavailable))==Some(p.deferred)
                    &&p.unavailable_assets<=p.scanned_assets&&p.unavailable_by_reason.iter().try_fold(0u32,|a,&v|a.checked_add(v))==Some(p.unavailable_assets){
                    if !self.coverage.as_ref().is_some_and(|x|x.library_count==count&&x.to_rank<=p.resumed_from)&&p.resumed_from>0{
                        self.coverage=None;
                    }
                    if p.resumed_from==0||self.coverage.is_none(){
                        self.coverage=Some(SettledCoverage{library_count:count,from_rank:p.resumed_from,to_rank:p.resumed_from,covered_objects:0,
                            already_saved:0,deferred_unsupported:0,deferred_scope:0,deferred_unavailable:0,unavailable_objects:0,gap_reason_counts:[0;5]});
                    }
                    if let Some(x)=self.coverage.as_mut(){
                        x.to_rank=p.next_rank;
                        x.covered_objects=x.covered_objects.saturating_add(p.scanned_assets);
                        x.already_saved=x.already_saved.saturating_add(u64::from(p.skipped_saved));
                        x.deferred_unsupported=x.deferred_unsupported.saturating_add(u64::from(p.deferred_unsupported));
                        x.deferred_scope=x.deferred_scope.saturating_add(u64::from(p.deferred_scope));
                        x.deferred_unavailable=x.deferred_unavailable.saturating_add(u64::from(p.deferred_unavailable));
                        x.unavailable_objects=x.unavailable_objects.saturating_add(u64::from(p.unavailable_assets));
                        for (total,reason) in x.gap_reason_counts.iter_mut().zip(p.unavailable_by_reason){*total=total.saturating_add(u64::from(reason));}
                    }
                }
            }
        }
        self.published=self.published.saturating_add(u64::from(self.active_published));
        self.active_published=0;self.active_range_seen=false;
    }
    fn dto(&self)->TransferSummary{
        TransferSummary{published_since_connect:self.published.saturating_add(u64::from(self.active_published)),coverage:self.coverage.clone()}
    }
}
struct Operation{serial:u64,abort:Arc<AtomicBool>}
struct Entry{target:Target,session:Session,enabled:bool,paused:bool,phase:Phase,progress:Option<Counts>,progress_current:bool,scan_kind:Option<ScanKind>,running:Option<Operation>,serial:u64,tally:TransferTally}
impl Entry{
    fn dto(&self)->Status{Status{transfer_summary:self.tally.dto(),scope:self.target.scope.clone(),phase:self.phase,session:self.session,enabled:self.enabled,paused:self.paused,active:self.running.is_some(),pause_pending:self.paused&&self.running.is_some(),progress:self.progress.clone(),progress_current:self.progress_current,scan_kind:self.scan_kind}}
    fn matches(&self,s:&Scope)->bool{self.target.scope==*s}
    fn update_progress(&mut self,v:Progress){
        // SOURCE first reports a factual count with rank zero before durable
        // continuation is validated. Do not flicker a prior checkpoint down to
        // zero or claim a previous resource batch is the new batch.
        let has_cursor=v.resumed_from>0||v.next_rank>0||v.scanned_assets>0||v.restarted||v.reached_provider_end;
        if let Some(old)=self.progress.as_ref(){
            if v.library_count.is_none()||(!has_cursor&&v.library_count==old.library_count){return}
        }
        if v.library_count.is_some(){self.progress=Some(v.into());self.progress_current=true;}
    }
}
pub(crate) struct Permit{scope:Scope,serial:u64,abort:Arc<AtomicBool>,previous_count:Option<u64>}
impl Permit{pub(crate) fn current(&self)->bool{!self.abort.load(Ordering::Acquire)} pub(crate) fn cancellation(&self)->Arc<AtomicBool>{self.abort.clone()} pub(crate) fn previous_count(&self)->Option<u64>{self.previous_count}}
#[derive(Default)]
pub(crate) struct CloudSyncRuntime{entries:Mutex<HashMap<String,Entry>>,inhibited:AtomicBool}
static OWNER_MODAL:AtomicBool=AtomicBool::new(false);
pub(crate) struct ModalGuard;
impl Drop for ModalGuard{fn drop(&mut self){OWNER_MODAL.store(false,Ordering::Release)}}
pub(crate) fn reserve_modal()->Option<ModalGuard>{OWNER_MODAL.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).ok().map(|_|ModalGuard)}
pub(crate) struct Inhibit<'a>(&'a AtomicBool);
impl Drop for Inhibit<'_>{fn drop(&mut self){self.0.store(false,Ordering::Release)}}
impl CloudSyncRuntime{
    pub(crate) fn busy(&self)->bool{OWNER_MODAL.load(Ordering::Acquire)||self.entries.lock().map_or(true,|m|m.values().any(|e|e.running.is_some()))}
    /// Non-blocking observation for the tray. Credentials, account details,
    /// file paths and transient worker failures stay out of the tooltip.
    pub(crate) fn tray_active(&self) -> Option<bool> {
        let entries = self.entries.try_lock().ok()?;
        Some(entries.values().any(|entry| entry.running.is_some() && matches!(entry.phase,
            Phase::Checking | Phase::Syncing | Phase::Saving | Phase::Pausing)))
    }

    pub(crate) fn known_target(&self, scope: &Scope) -> Option<Target> {
        let entries = self.entries.lock().ok()?;
        entries.get(&scope.binding_token).filter(|entry| entry.matches(scope))
            .map(|entry| entry.target.clone())
    }

    pub(crate) fn queue_status(&self) -> Vec<(Target, Status)> {
        let Ok(entries) = self.entries.lock() else { return Vec::new() };
        let mut rows: Vec<_> = entries.values()
            .filter(|entry| entry.session != Session::None || entry.running.is_some())
            .map(|entry| (entry.target.clone(), entry.dto()))
            .collect();
        rows.sort_by(|a, b| a.0.archive.cmp(&b.0.archive));
        rows
    }

    pub(crate) fn inhibit(&self,cancel:bool)->Result<Inhibit<'_>,String>{
        let m=self.entries.lock().map_err(|_|"iCloud state unavailable")?;
        if self.inhibited.load(Ordering::Acquire)||(!cancel&&(OWNER_MODAL.load(Ordering::Acquire)||m.values().any(|e|e.running.is_some()))){return Err("Дождитесь завершения синхронизации iCloud".into())}
        self.inhibited.store(true,Ordering::Release);
        if cancel{for e in m.values(){if let Some(op)=&e.running{op.abort.store(true,Ordering::Release)}}}
        Ok(Inhibit(&self.inhibited))
    }
    /// Target must be supplied by native held archive/registry, never by renderer.
    /// On changed binding epoch abort old work and refuse to replace until it exits.
    pub(crate) fn register(&self,target:Target,session:Session,enabled:bool)->Result<Status,RuntimeError>{
        if !target.scope.valid()||target.archive.is_empty()||target.archive.len()>4096||target.device_label.len()>160{return Err(RuntimeError::BadScope)}
        let mut m=self.entries.lock().map_err(|_|RuntimeError::Untrusted)?;
        let key=target.scope.binding_token.clone();
        if let Some(e)=m.get_mut(&key){
            if e.matches(&target.scope){e.target=target;return Ok(e.dto())}
            if let Some(op)=&e.running{op.abort.store(true,Ordering::Release);return Err(RuntimeError::Busy)}
        }else if m.len()>=64{return Err(RuntimeError::Untrusted)}
        let state=Entry{target,session,enabled,paused:false,phase:match session{Session::None=>Phase::Disconnected,Session::Unstored=>Phase::SessionNotSaved,Session::Expired=>Phase::Reauthenticate,Session::Unknown=>Phase::Retry,Session::Authenticated=>Phase::Waiting},progress:None,progress_current:false,scan_kind:None,running:None,serial:0,tally:TransferTally::default()};
        let dto=state.dto();m.insert(key,state);Ok(dto)
    }
    /// Reconcile persisted preferences/session only when no native operation is active.
    /// A transient renderer poll cannot overwrite actual worker progress or cancel it.
    pub(crate) fn reconcile(&self,s:&Scope,session:Session,enabled:bool,paused:bool)->Option<Status>{
        let mut m=self.entries.lock().ok()?;
        let e=m.get_mut(&s.binding_token).filter(|e|e.matches(s))?;
        if e.running.is_none(){
            let changed=e.session!=session||e.enabled!=enabled||e.paused!=paused;
            e.session=session;e.enabled=enabled;e.paused=paused;
            if changed{e.phase=match (session,enabled,paused){
                (Session::None,_,_)=>Phase::Disconnected,
                (Session::Expired,_,_)=>Phase::Reauthenticate,
                (Session::Unstored,_,_)=>Phase::SessionNotSaved,
                (Session::Unknown,_,_)=>Phase::Retry,
                (_,false,_)=>Phase::Disabled,(_,_,true)=>Phase::Paused,_=>Phase::Waiting};}
        }
        Some(e.dto())
    }
    pub(crate) fn status(&self,s:&Scope)->Option<Status>{let m=self.entries.lock().ok()?;m.get(&s.binding_token).filter(|e|e.matches(s)).map(Entry::dto)}
    pub(crate) fn begin(&self,s:&Scope,kind:StartKind,explicit_owner:bool)->Result<Permit,RuntimeError>{
        if kind==StartKind::Connect&&!explicit_owner{return Err(RuntimeError::Untrusted)}
        let mut m=self.entries.lock().map_err(|_|RuntimeError::Untrusted)?;
        if self.inhibited.load(Ordering::Acquire)||OWNER_MODAL.load(Ordering::Acquire)||m.values().any(|e|e.running.is_some()){return Err(RuntimeError::Busy)}
        let e=m.get_mut(&s.binding_token).filter(|e|e.matches(s)).ok_or(RuntimeError::Stale)?;
        if kind==StartKind::Sync{
            if !e.enabled||e.paused{return Err(RuntimeError::Disabled)}
            if e.session!=Session::Authenticated{return Err(RuntimeError::NeedsLogin)}
        }
        let serial=e.serial.checked_add(1).ok_or(RuntimeError::Untrusted)?;e.serial=serial;
        let abort=Arc::new(AtomicBool::new(false));e.running=Some(Operation{serial,abort:abort.clone()});e.paused=false;
        let previous_count=e.progress.as_ref().and_then(|p|p.library_count);
        e.phase=if kind==StartKind::Connect{Phase::Connecting}else{Phase::Checking};if kind==StartKind::Connect{e.session=Session::None;e.progress=None;e.tally=TransferTally::default();}e.progress_current=false;e.scan_kind=Some(ScanKind::Full);
        Ok(Permit{scope:s.clone(),serial,abort,previous_count})
    }
    fn with_current<T>(&self,p:&Permit,f:impl FnOnce(&mut Entry)->T)->Option<T>{
        let mut m=self.entries.lock().ok()?;
        let e=m.get_mut(&p.scope.binding_token).filter(|e|e.matches(&p.scope)&&e.running.as_ref().is_some_and(|x|x.serial==p.serial&&Arc::ptr_eq(&x.abort,&p.abort)))?;
        Some(f(e))
    }
    pub(crate) fn phase(&self,p:&Permit,phase:Phase)->bool{
        self.with_current(p,|e|{if !e.paused&&p.current(){e.phase=phase;true}else{false}}).unwrap_or(false)
    }
    pub(crate) fn set_scan_kind(&self,p:&Permit,kind:ScanKind)->bool{self.with_current(p,|e|{if p.current(){e.scan_kind=Some(kind);true}else{false}}).unwrap_or(false)}
    pub(crate) fn progress(&self,p:&Permit,v:Progress)->bool{
        self.with_current(p,|e|{
            if !p.current(){return false}
            // SOURCE alone is not persistence. The native authority overlays
            // this evidence only after checked DPAPI storage (or exact reuse).
            if matches!(v.remember_save,RememberSaveOutcome::Persisted|RememberSaveOutcome::RetainedPrior){
                e.session=Session::Authenticated;
            }
            if !e.paused{
                e.phase=if v.fetching{Phase::Saving}else if v.planned_resources>0{Phase::Syncing}else{Phase::Checking};
            }
            e.tally.observe(v);e.update_progress(v);true
        }).unwrap_or(false)
    }
    /// Session status comes from actual retained, validated DPAPI session,
    /// never from seeing the login prompt or a numeric provider count.
    pub(crate) fn finish(&self,p:Permit,session:Session,phase:Phase,progress:Option<Progress>)->bool{
        self.with_current(&p,|e|{
            e.running=None;e.session=session;e.tally.finish(progress);if let Some(v)=progress{e.update_progress(v)}
            e.phase=if e.paused{Phase::Paused}else if !p.current(){Phase::Partial}else if session==Session::Unstored{Phase::SessionNotSaved}else if session==Session::Expired{Phase::Reauthenticate}else if session==Session::Unknown{Phase::Retry}else if !e.enabled&&session==Session::Authenticated{Phase::Disabled}else{
                // No false completion: require actual native end/close and no unsettled resources. A resumed sweep end is reported partial until durable audit receipt.
                if phase==Phase::Completed&&!progress.is_some_and(|v|v.closed&&v.enumeration_complete&&v.unavailable_assets==0&&v.deferred==0&&v.failed==0&&v.skipped_saved.checked_add(v.committed)==Some(v.planned_resources)){Phase::Partial}else{phase}
            };true
        }).unwrap_or(false)
    }
    pub(crate) fn pause(&self,s:&Scope)->Result<Status,RuntimeError>{
        let mut m=self.entries.lock().map_err(|_|RuntimeError::Untrusted)?;let e=m.get_mut(&s.binding_token).filter(|e|e.matches(s)).ok_or(RuntimeError::Stale)?;
        e.paused=true;if let Some(op)=&e.running{op.abort.store(true,Ordering::Release);e.phase=Phase::Pausing}else{e.phase=Phase::Paused}Ok(e.dto())
    }
    pub(crate) fn resume(&self,s:&Scope)->Result<Status,RuntimeError>{
        let mut m=self.entries.lock().map_err(|_|RuntimeError::Untrusted)?;let e=m.get_mut(&s.binding_token).filter(|e|e.matches(s)).ok_or(RuntimeError::Stale)?;
        if e.running.is_some(){return Err(RuntimeError::Busy)}e.paused=false;e.phase=if e.enabled&&e.session==Session::Authenticated{Phase::Waiting}else if e.session==Session::Unstored{Phase::SessionNotSaved}else if e.session==Session::Unknown{Phase::Retry}else if e.session!=Session::Authenticated{Phase::Reauthenticate}else{Phase::Disabled};Ok(e.dto())
    }
    /// Called only after native registry persisted the enabled flag.
    pub(crate) fn set_enabled(&self,s:&Scope,enabled:bool)->Result<Status,RuntimeError>{
        let mut m=self.entries.lock().map_err(|_|RuntimeError::Untrusted)?;let e=m.get_mut(&s.binding_token).filter(|e|e.matches(s)).ok_or(RuntimeError::Stale)?;
        e.enabled=enabled;if !enabled{if let Some(op)=&e.running{op.abort.store(true,Ordering::Release);e.phase=Phase::Pausing}else{e.phase=Phase::Disabled}}
        else if e.running.is_none(){e.phase=if e.session==Session::Authenticated{Phase::Waiting}else if e.session==Session::Unstored{Phase::SessionNotSaved}else if e.session==Session::Unknown{Phase::Retry}else{Phase::Reauthenticate}}Ok(e.dto())
    }
    /// Caller has verified actual durable revoke. Does not touch archive data.
    pub(crate) fn disconnected(&self,s:&Scope)->Result<Status,RuntimeError>{
        let mut m=self.entries.lock().map_err(|_|RuntimeError::Untrusted)?;let e=m.get_mut(&s.binding_token).filter(|e|e.matches(s)).ok_or(RuntimeError::Stale)?;
        if e.running.is_some(){return Err(RuntimeError::Busy)}e.session=Session::None;e.enabled=false;e.paused=false;e.progress=None;e.tally=TransferTally::default();e.progress_current=false;e.scan_kind=None;e.phase=Phase::Disconnected;Ok(e.dto())
    }
}
#[cfg(test)]mod tests{
    use super::*;
    fn target(epoch:u64)->Target{Target{scope:Scope{binding_token:"a".repeat(64),epoch},archive:"synthetic".into(),device_label:"iCloud".into(),linked_to_phone:false}}
    #[test]fn publications_and_settled_coverage_accumulate_without_overlap(){
        let mut t=TransferTally::default();
        let window=|start,published,skipped,deferred|Progress{library_count:Some(96),resumed_from:start,next_rank:start+32,scanned_assets:32,
            planned_resources:32,committed:32-skipped-deferred,published_originals:published,skipped_saved:skipped,
            deferred,deferred_scope:deferred,closed:true,..Default::default()};
        let a=window(0,20,10,2);
        t.observe(a);t.observe(a);assert_eq!(t.dto().published_since_connect,20);
        t.finish(Some(a));assert_eq!(t.dto().published_since_connect,20);
        let b=window(32,25,5,2);t.observe(b);assert_eq!(t.dto().published_since_connect,45);
        t.finish(Some(b));
        let s=t.dto();assert_eq!(s.published_since_connect,45);let c=s.coverage.unwrap();
        assert_eq!((c.from_rank,c.to_rank,c.already_saved,c.deferred_scope),(0,64,15,4));
        // A repeated/overlapping scan never doubles coverage. A failed,
        // partially committed operation counts only actual publications.
        t.finish(Some(Progress{library_count:Some(96),resumed_from:64,scanned_assets:16,committed:3,published_originals:3,..Default::default()}));
        assert_eq!(t.dto().published_since_connect,48);assert_eq!(t.dto().coverage.unwrap().to_rank,64);
        // Resume beyond a partially settled window preserves earlier actual
        // totals but reports fewer covered objects than the cursor span.
        let mut gap=window(80,8,6,2);gap.library_count=Some(96);gap.scanned_assets=16;gap.next_rank=96;gap.planned_resources=16;gap.committed=8;
        t.finish(Some(gap));let c=t.dto().coverage.unwrap();
        assert_eq!((c.from_rank,c.to_rank,c.covered_objects,c.deferred_scope),(0,96,80,6));
        t.finish(Some(window(32,0,30,2)));
        let c=t.dto().coverage.unwrap();assert_eq!((c.from_rank,c.to_rank,c.already_saved,c.deferred_scope),(32,64,30,2));
        t.finish(Some(window(0,0,32,0)));
        let c=t.dto().coverage.unwrap();assert_eq!((c.from_rank,c.to_rank,c.deferred_scope),(0,32,0));
    }
    #[test]fn settled_gap_reasons_are_exact_and_nonoverlapping(){
        let mut t=TransferTally::default();
        let a=Progress{library_count:Some(8),resumed_from:0,next_rank:4,scanned_assets:4,planned_resources:2,skipped_saved:2,unavailable_assets:2,unavailable_by_reason:[1,0,1,0,0],closed:true,..Default::default()};
        let b=Progress{resumed_from:4,next_rank:8,unavailable_by_reason:[0,0,1,1,0],..a};
        t.finish(Some(a));t.finish(Some(b));let c=t.dto().coverage.unwrap();
        assert_eq!(c.unavailable_objects,4);assert_eq!(c.gap_reason_counts,[1,0,2,1,0]);
        t.finish(Some(a));let c=t.dto().coverage.unwrap();assert_eq!(c.gap_reason_counts,[1,0,1,0,0]);
        let invalid=Progress{unavailable_by_reason:[0;5],..b};t.finish(Some(invalid));
        assert_eq!(t.dto().coverage.unwrap().gap_reason_counts,[1,0,1,0,0]);
    }
    #[test]fn lifecycle_inhibits_new_work_and_waits_for_existing(){let r=CloudSyncRuntime::default();let a=target(1);r.register(a.clone(),Session::Authenticated,true).unwrap();let p=r.begin(&a.scope,StartKind::Sync,false).unwrap();assert!(r.busy());assert!(r.inhibit(false).is_err());let guard=r.inhibit(true).unwrap();assert!(!p.current());assert!(r.finish(p,Session::Authenticated,Phase::Partial,None));assert!(!r.busy());assert!(matches!(r.begin(&a.scope,StartKind::Sync,false),Err(RuntimeError::Busy)));drop(guard);assert!(r.begin(&a.scope,StartKind::Sync,false).is_ok());}
    #[test]fn no_implicit_login_and_no_duplicate_operation(){let r=CloudSyncRuntime::default();let t=target(1);r.register(t.clone(),Session::None,true).unwrap();assert!(matches!(r.begin(&t.scope,StartKind::Connect,false),Err(RuntimeError::Untrusted)));assert!(matches!(r.begin(&t.scope,StartKind::Sync,true),Err(RuntimeError::NeedsLogin)));let p=r.begin(&t.scope,StartKind::Connect,true).unwrap();assert!(matches!(r.begin(&t.scope,StartKind::Connect,true),Err(RuntimeError::Busy)));assert!(r.finish(p,Session::None,Phase::Partial,None));}
    #[test]fn pause_then_stale_epoch(){let r=CloudSyncRuntime::default();let a=target(1);r.register(a.clone(),Session::Authenticated,true).unwrap();let p=r.begin(&a.scope,StartKind::Sync,false).unwrap();assert!(r.pause(&a.scope).unwrap().pause_pending);assert!(!p.current());let b=target(2);assert!(matches!(r.register(b.clone(),Session::None,true),Err(RuntimeError::Busy)));assert!(r.finish(p,Session::Authenticated,Phase::Completed,None));assert_eq!(r.status(&a.scope).unwrap().phase,Phase::Paused);r.register(b.clone(),Session::None,true).unwrap();assert!(r.status(&a.scope).is_none());}
    #[test]fn fresh_source_and_native_save_are_distinct_before_first_asset(){
        let r=CloudSyncRuntime::default();let t=target(1);
        r.register(t.clone(),Session::Expired,true).unwrap();
        let p=r.begin(&t.scope,StartKind::Connect,true).unwrap();
        let mut v=Progress{library_count:Some(9),..Default::default()};
        r.phase(&p,Phase::Checking);r.progress(&p,v);
        assert_eq!(r.status(&t.scope).unwrap().session,Session::None);
        v.remember_save=RememberSaveOutcome::Persisted;r.progress(&p,v);
        let s=r.status(&t.scope).unwrap();
        assert_eq!(s.session,Session::Authenticated);assert!(s.active);
        v.fetching=true;v.planned_resources=2;r.progress(&p,v);
        assert_eq!(r.status(&t.scope).unwrap().phase,Phase::Saving);
        v.fetching=false;r.progress(&p,v);
        assert_eq!(r.status(&t.scope).unwrap().phase,Phase::Syncing);
        assert!(r.finish(p,Session::Authenticated,Phase::Retry,Some(v)));
        let p=r.begin(&t.scope,StartKind::Connect,true).unwrap();
        v.remember_save=RememberSaveOutcome::Declined;
        assert!(r.finish(p,Session::Unstored,Phase::Retry,Some(v)));
        assert_eq!(r.status(&t.scope).unwrap().phase,Phase::SessionNotSaved);
        assert!(matches!(r.begin(&t.scope,StartKind::Sync,false),Err(RuntimeError::NeedsLogin)));
    }
    #[test]fn verified_count_is_not_completion(){let r=CloudSyncRuntime::default();let t=target(1);r.register(t.clone(),Session::None,true).unwrap();let p=r.begin(&t.scope,StartKind::Connect,true).unwrap();let v=Progress{library_count:Some(1682),closed:true,planned_resources:1,staged:1,..Default::default()};assert!(r.finish(p,Session::None,Phase::Completed,Some(v)));let s=r.status(&t.scope).unwrap();assert_eq!(s.phase,Phase::Partial);assert_eq!(s.progress.unwrap().committed,0);assert_eq!(s.session,Session::None);}
    #[test]fn progress_normalizes_absolute_rank_and_retains_previous_checkpoint_during_source_bootstrap(){
        let r=CloudSyncRuntime::default();let t=target(1);r.register(t.clone(),Session::Authenticated,true).unwrap();
        let p=r.begin(&t.scope,StartKind::Sync,false).unwrap();let first=Progress{library_count:Some(1682),scanned_assets:64,next_rank:64,planned_resources:64,skipped_saved:64,closed:true,..Default::default()};
        assert!(r.finish(p,Session::Authenticated,Phase::Partial,Some(first)));
        let p=r.begin(&t.scope,StartKind::Sync,false).unwrap();let v=r.status(&t.scope).unwrap();assert_eq!(v.progress.unwrap().next_rank,64);assert!(!v.progress_current);
        assert!(r.progress(&p,Progress{library_count:Some(1682),..Default::default()}));let v=r.status(&t.scope).unwrap();assert_eq!(v.progress.unwrap().next_rank,64);assert!(!v.progress_current);
        assert!(r.progress(&p,Progress{library_count:Some(1682),resumed_from:64,next_rank:64,..Default::default()}));let v=r.status(&t.scope).unwrap();assert_eq!(v.progress.unwrap().scanned_assets,64);assert!(v.progress_current);
        assert!(r.progress(&p,Progress{library_count:Some(1682),resumed_from:128,scanned_assets:64,next_rank:192,planned_resources:64,..Default::default()}));let v=r.status(&t.scope).unwrap().progress.unwrap();assert_eq!((v.scanned_assets,v.scanned_this_batch,v.next_rank),(192,64,192));assert_eq!(v.planned_resources,64);
    }
    #[test]fn temporary_session_failure_is_retry_not_logout(){let r=CloudSyncRuntime::default();let t=target(1);r.register(t.clone(),Session::Unknown,true).unwrap();let s=r.status(&t.scope).unwrap();assert_eq!(s.phase,Phase::Retry);assert_eq!(s.session,Session::Unknown);assert!(matches!(r.begin(&t.scope,StartKind::Sync,false),Err(RuntimeError::NeedsLogin)));r.reconcile(&t.scope,Session::Authenticated,true,false);assert!(r.begin(&t.scope,StartKind::Sync,false).is_ok());}
    #[test]fn only_durable_settled_receipt_finishes(){let r=CloudSyncRuntime::default();let t=target(1);r.register(t.clone(),Session::Authenticated,true).unwrap();let p=r.begin(&t.scope,StartKind::Sync,false).unwrap();let v=Progress{library_count:Some(2),closed:true,enumeration_complete:true,planned_resources:2,skipped_saved:1,committed:1,..Default::default()};assert!(r.finish(p,Session::Authenticated,Phase::Completed,Some(v)));assert_eq!(r.status(&t.scope).unwrap().phase,Phase::Completed);assert!(r.disconnected(&t.scope).is_ok());assert_eq!(r.status(&t.scope).unwrap().session,Session::None);}
}
