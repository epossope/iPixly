//! Explicit owner-initiated native iCloud connection and read-only library
//! check, feature-gated and fail-closed without the reviewed provider pin.
//! No file/date/credential renderer parameters, archive writes or auto login.
use crate::{commands, state::AppState};
use ipixly_core::{
    apple_archive_bindings::{ArchiveGuard, Registry},
    cloud_owner_dialog::{self, Mode, OperationScope, OwnerInput},
    cloud_owner_wire::{self, ConnectGrant},
};
use serde::Serialize;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration,Instant},
    path::PathBuf,
};
use tauri::{AppHandle, Manager, WebviewWindow};
#[path="cloud_native_owner.rs"] mod native_owner;

#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudStatus {
    Unavailable, Ready, WrongOwner, InvalidBinding, Busy,
    PreparingProvider, Authenticating, LoginPrompt, VerificationPrompt, CheckingLibrary,
    Cancelling, Checked, Cancelled, Stale, OwnerFocus, PromptFailed,
    ProviderPackage, ProviderScratch, ProviderIsolation, ProviderStart, ProviderTransport,
    ProviderTimeout, ProviderCleanup, AuthenticationFailed, LibraryFailed, Failed,
}
impl CloudStatus{
    fn active(self)->bool{matches!(self,Self::PreparingProvider|Self::Authenticating|Self::LoginPrompt|Self::VerificationPrompt|Self::CheckingLibrary|Self::Cancelling)}
}
#[derive(Serialize)]
pub struct CloudResult{state:CloudStatus,operation_id:Option<String>,library_count:Option<u64>,staged_bytes:Option<u64>}
fn result(state:CloudStatus)->CloudResult{CloudResult{state,operation_id:None,library_count:None,staged_bytes:None}}
struct Outcome{phase:CloudStatus,count:Option<u64>,staged:Option<u64>}
impl Outcome{
    fn status(phase:CloudStatus)->Self{Self{phase,count:None,staged:None}}
    fn checked(count:u64,staged:Option<u64>)->Self{
        let valid_stage=staged.is_none_or(|n|count>0&&n>0&&n<=16*1024*1024);
        if count<=9_007_199_254_740_991&&valid_stage{Self{phase:CloudStatus::Checked,count:Some(count),staged}}else{Self::status(CloudStatus::LibraryFailed)}
    }
}
struct OperationRecord{
    binding:String,id:String,scope:[u8;32],epoch:u64,cancelled:Arc<AtomicBool>,modal:Arc<AtomicBool>,phase:CloudStatus,count:Option<u64>,staged:Option<u64>,
}
impl OperationRecord{
    fn busy(&self)->bool{self.phase.active()||self.modal.load(Ordering::Acquire)}
    fn dto(&self)->CloudResult{
        let phase=if !self.phase.active()&&self.modal.load(Ordering::Acquire){CloudStatus::Cancelling}else{self.phase};
        CloudResult{state:phase,operation_id:Some(self.id.clone()),library_count:if phase==CloudStatus::Checked{self.count}else{None},staged_bytes:if phase==CloudStatus::Checked{self.staged}else{None}}
    }
}
struct ReadyProof{binding:String,scope:[u8;32],epoch:u64,checked:Instant}
impl ReadyProof{
    fn matches(&self,binding:&BindingSnapshot,now:Instant)->bool{
        self.binding==binding.token&&self.scope==binding.scope&&self.epoch==binding.wire_epoch&&now.saturating_duration_since(self.checked)<=Duration::from_secs(180)
    }
}
#[derive(Clone,Default)]
pub(crate) struct CloudOwnerState(Arc<Mutex<Option<OperationRecord>>>,Arc<Mutex<Option<ReadyProof>>>);
impl CloudOwnerState{
    fn ready(&self,binding:&BindingSnapshot)->bool{self.1.lock().ok().is_some_and(|r|r.as_ref().is_some_and(|p|p.matches(binding,Instant::now())))}
    fn remember_ready(&self,binding:&BindingSnapshot){if let Ok(mut r)=self.1.lock(){*r=Some(ReadyProof{binding:binding.token.clone(),scope:binding.scope,epoch:binding.wire_epoch,checked:Instant::now()})}}
    fn phase(&self,id:&str,phase:CloudStatus){
        if let Ok(mut slot)=self.0.lock(){if let Some(r)=slot.as_mut().filter(|r|r.id==id){
            // Keep cancellation visible until the actual worker has exited.
            if r.cancelled.load(Ordering::Acquire)&&phase.active(){r.phase=CloudStatus::Cancelling}else{r.phase=phase}r.count=None;r.staged=None;
        }}
    }
    fn finish(&self,id:&str,outcome:Outcome){
        if let Ok(mut slot)=self.0.lock(){if let Some(r)=slot.as_mut().filter(|r|r.id==id){
            if r.cancelled.load(Ordering::Acquire){r.phase=CloudStatus::Cancelled;r.count=None;r.staged=None}
            else{r.phase=outcome.phase;r.count=outcome.count;r.staged=outcome.staged}
        }}
    }
}
fn opaque_token(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn local_owner(window: &WebviewWindow) -> bool {
    if window.label() != "main" {
        return false;
    }
    let Ok(url) = window.url() else { return false };
    // Bundled local asset origin only. No localhost dev server or external URL.
    matches!(url.scheme(), "http" | "https")
        && url.host_str() == Some("tauri.localhost")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && matches!(url.path(), "/" | "/index.html")
}
fn random_operation()->Result<[u8;32],cloud_owner_wire::Error>{
    use windows::Win32::Security::Cryptography::{BCryptGenRandom,BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes=[0u8;32];
    if unsafe{BCryptGenRandom(None,&mut bytes,BCRYPT_USE_SYSTEM_PREFERRED_RNG)}.0!=0||bytes==[0;32]{return Err(cloud_owner_wire::Error::Grant)}
    Ok(bytes)
}
fn hex(bytes:&[u8])->String{bytes.iter().map(|b|format!("{b:02x}")).collect()}
fn provider_root(app:&AppHandle)->Option<PathBuf>{
    Some(app.path().resource_dir().ok()?.join("cloud-provider-local").join("runtime"))
}
#[cfg(feature="experimental-cloud-owner-provider")]
fn provider_available(app:&AppHandle)->bool{
    provider_root(app).is_some_and(|p|ipixly_core::cloud_worker_factory::reviewed_provider_available(&p))
}
#[cfg(not(feature="experimental-cloud-owner-provider"))]
fn provider_available(_: &AppHandle)->bool{false}
fn envelope(window:&WebviewWindow,binding_token:&str)->Option<CloudStatus>{
    if !local_owner(window){Some(CloudStatus::WrongOwner)}
    else if !opaque_token(binding_token){Some(CloudStatus::InvalidBinding)}
    else{None}
}
#[tauri::command]
pub async fn cloud_owner_status(window:WebviewWindow,app:AppHandle,binding_token:String)->CloudResult{
    if cfg!(feature="experimental-cloud-sync-app"){return result(CloudStatus::Unavailable)}
    let Some(operations)=app.try_state::<CloudOwnerState>().map(|s|s.inner().clone())else{return result(CloudStatus::Failed)};
    if let Some(e)=envelope(&window,&binding_token){return result(e)}
    let terminal={
        let Ok(slot)=operations.0.lock()else{return result(CloudStatus::Failed)};
        if let Some(record)=slot.as_ref(){
            if record.binding==binding_token{
                if record.busy(){return record.dto()}
                Some((record.id.clone(),record.scope,record.epoch,record.dto()))
            }else if record.busy(){return result(CloudStatus::Busy)}else{None}
        }else{None}
    };
    if let Some((id,scope,epoch,dto))=terminal{
        let current=app.clone();let token=binding_token.clone();
        let exact=tauri::async_runtime::spawn_blocking(move||BindingSnapshot::resolve(&current,&token).is_ok_and(|b|b.scope==scope&&b.wire_epoch==epoch)).await.unwrap_or(false);
        let Ok(slot)=operations.0.lock()else{return result(CloudStatus::Failed)};
        if !slot.as_ref().is_some_and(|r|r.id==id){return result(CloudStatus::Stale)}
        return if exact{dto}else{result(CloudStatus::Stale)}
    }
    // Full trusted runtime manifest/hash verification is intentionally off
    // the UI thread and happens only on explicit entry, not active polling.
    tauri::async_runtime::spawn_blocking(move||{
        if !provider_available(&app){return result(CloudStatus::Unavailable)}
        let Ok(binding)=BindingSnapshot::resolve(&app,&binding_token)else{return result(CloudStatus::InvalidBinding)};
        operations.remember_ready(&binding);result(CloudStatus::Ready)
    }).await.unwrap_or_else(|_|result(CloudStatus::Failed))
}
#[tauri::command]
pub async fn cloud_owner_begin(window:WebviewWindow,app:AppHandle,binding_token:String,dark:Option<bool>)->CloudResult{
    #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
    if cfg!(feature="experimental-cloud-sync-app"){return result(CloudStatus::Unavailable)}
    let Some(operations)=app.try_state::<CloudOwnerState>().map(|s|s.inner().clone())else{return result(CloudStatus::Failed)};
    if let Some(e)=envelope(&window,&binding_token){return result(e)}
    let app_check=app.clone();let token_check=binding_token.clone();let ready_check=operations.clone();
    let binding=match tauri::async_runtime::spawn_blocking(move||{
        let binding=BindingSnapshot::resolve(&app_check,&token_check).map_err(|_|CloudStatus::InvalidBinding)?;
        // Prior readiness is short-lived and only for this exact binding. The
        // factory still re-verifies the complete runtime before any login.
        if !ready_check.ready(&binding){
            if !provider_available(&app_check){return Err(CloudStatus::Unavailable)}
            ready_check.remember_ready(&binding);
        }
        Ok(binding)
    }).await{
        Ok(Ok(v))=>v,Ok(Err(e))=>return result(e),_=>return result(CloudStatus::Failed)
    };
    if !local_owner(&window){return result(CloudStatus::WrongOwner)}
    let Ok(operation)=random_operation()else{return result(CloudStatus::Failed)};
    let Ok(scope)=OperationScope::new(operation,binding.wire_epoch)else{return result(CloudStatus::Failed)};
    let id=hex(&operation);
    let cancelled=Arc::new(AtomicBool::new(false));let modal=Arc::new(AtomicBool::new(false));
    let binding_scope=binding.scope;let epoch=binding.wire_epoch;
    let attempt=Arc::new(NativeAttempt{binding,scope,dark:dark.unwrap_or(true),cancelled:cancelled.clone(),modal:modal.clone(),owner_focus_failed:AtomicBool::new(false),prompt_failed:AtomicBool::new(false)});
    let Ok(mut slot)=operations.0.lock()else{return result(CloudStatus::Failed)};
    if slot.as_ref().is_some_and(OperationRecord::busy){return result(CloudStatus::Busy)}
    *slot=Some(OperationRecord{binding:binding_token,id:id.clone(),scope:binding_scope,epoch,cancelled,modal,phase:CloudStatus::PreparingProvider,count:None,staged:None});
    let started=slot.as_ref().unwrap().dto();drop(slot);
    let state=operations.clone();let worker_id=id.clone();
    let spawned=std::thread::Builder::new().name("ipixly-cloud-owner-trial".into()).spawn(move||{
        let outcome=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||run_attempt(&app,&window,&state,&worker_id,operation,&attempt))).unwrap_or_else(|_|Outcome::status(CloudStatus::Failed));
        state.finish(&worker_id,outcome);
    });
    if spawned.is_err(){operations.phase(&id,CloudStatus::Failed);return result(CloudStatus::Failed)}
    started
}
#[tauri::command]
pub fn cloud_owner_cancel(window:WebviewWindow,operations:tauri::State<'_,CloudOwnerState>,binding_token:String,operation_id:String)->CloudResult{
    if let Some(e)=envelope(&window,&binding_token){return result(e)}
    if !opaque_token(&operation_id){return result(CloudStatus::InvalidBinding)}
    let Ok(mut slot)=operations.0.lock()else{return result(CloudStatus::Failed)};
    let Some(record)=slot.as_mut().filter(|r|r.binding==binding_token&&r.id==operation_id)else{return result(CloudStatus::InvalidBinding)};
    if record.busy(){record.cancelled.store(true,Ordering::Release);if record.phase.active(){record.phase=CloudStatus::Cancelling}}
    record.dto()
}

/// Internal native scope. No path from renderer; require explicitly
/// enrolled, currently enabled device and active archive exact held identity.
/// The existing opened catalog/queue and Registry authorization are reused;
/// no new catalog, mutation, source reads or fallback to an arbitrary archive.
struct BindingSnapshot {
    token: String,
    guard: ArchiveGuard,
    scope: [u8; 32],
    wire_epoch: u64,
}
impl BindingSnapshot {
    fn resolve(app: &AppHandle, token: &str) -> Result<Self, cloud_owner_wire::Error> {
        use cloud_owner_wire::Error;
        if !opaque_token(token) {
            return Err(Error::Grant);
        }
        let path = commands::installation_data(app)
            .map_err(|_| Error::Grant)?
            .join("apple-archive-bindings.db");
        if !path.is_file() {
            return Err(Error::Grant);
        }
        let registry = Registry::open_owner_readonly(&path).map_err(|_| Error::Grant)?;
        let mut records = registry
            .records()
            .map_err(|_| Error::Grant)?
            .into_iter()
            .filter(|r| r.token == token && r.enabled && r.queue_control == "running");
        let r = records.next().ok_or(Error::Grant)?;
        if records.next().is_some() {
            return Err(Error::Grant);
        }
        let guard = ArchiveGuard::open(&r.archive).map_err(|_| Error::Grant)?;
        let state = app.state::<Mutex<AppState>>();
        let state = state.lock().map_err(|_| Error::Grant)?;
        let archive = state
            .archive
            .as_ref()
            .filter(|a| a.root == guard.root())
            .ok_or(Error::Grant)?;
        let active = ArchiveGuard::open(&archive.root).map_err(|_| Error::Grant)?;
        if !guard.same_physical_root(&active) {
            return Err(Error::Grant);
        }
        let (scope, wire_epoch) = registry
            .owner_operation_scope(&r.device, &guard, &archive.catalog, &archive.jobs)
            .map_err(|_| Error::Grant)?;
        Ok(Self {
            token: token.into(),
            guard,
            scope,
            wire_epoch,
        })
    }
    fn current(&self, app: &AppHandle) -> bool {
        Self::resolve(app, &self.token).is_ok_and(|current| {
            self.scope == current.scope
                && self.wire_epoch == current.wire_epoch
                && self.guard.same_physical_root(&current.guard)
        })
    }
}

/// Actual owner-modal handoff, entered only through the reviewed provider.
/// Connect-only grant has no reference identity or archive write authority.
struct NativeAttempt {
    binding: BindingSnapshot,
    scope: OperationScope,
    dark: bool,
    cancelled: Arc<AtomicBool>,
    modal: Arc<AtomicBool>,
    owner_focus_failed: AtomicBool,
    prompt_failed: AtomicBool,
}
impl NativeAttempt {
    fn current(&self, app: &AppHandle) -> bool {
        !self.cancelled.load(Ordering::Acquire) && self.binding.current(app)
    }
}
fn collect_native(
    app: &AppHandle,
    window: &WebviewWindow,
    attempt: &Arc<NativeAttempt>,
    mode: Mode,
    scope: OperationScope,
) -> Result<OwnerInput, cloud_owner_wire::Error> {
    use cloud_owner_wire::Error;
    if scope != attempt.scope || !attempt.current(app) {
        return Err(Error::Stale);
    }
    let (tx, rx) = mpsc::sync_channel(1);
    if attempt.modal.swap(true,Ordering::AcqRel){return Err(Error::Grant)}
    let a = attempt.clone();
    let window = window.clone();
    let owner_app = app.clone();
    app.run_on_main_thread(move || {
        let result = (|| {
            if !local_owner(&window) || !a.current(&owner_app) {
                return Err(Error::Stale);
            }
            let hwnd = window.hwnd().map_err(|_| Error::Grant)?;
            if !native_owner::owner_foreground(windows::Win32::Foundation::HWND(hwnd.0),false){a.owner_focus_failed.store(true,Ordering::Release);return Err(Error::Refused)}
            let hwnd=hwnd.0 as isize;
            // Only called after verified private child ACK and expected prompt,
            // native user action, current grant and worker challenge. No raw
            // HWND/mode/credentials accepted over Tauri command parameters.
            let permit = unsafe {
                cloud_owner_dialog::OwnerPermit::from_reviewed_owner_action(hwnd, mode, scope)
            }
            .map_err(|_| Error::Grant)?;
            let input = cloud_owner_dialog::prompt_themed(permit,a.dark).map_err(|e| {
                if e == cloud_owner_dialog::Error::Cancelled {
                    a.cancelled.store(true,Ordering::Release);
                    Error::Cancelled
                } else {
                    if e==cloud_owner_dialog::Error::WrongOwner{a.owner_focus_failed.store(true,Ordering::Release)}else{a.prompt_failed.store(true,Ordering::Release)}
                    Error::Refused
                }
            })?;
            if !a.current(&owner_app) {
                return Err(Error::Stale);
            }
            Ok(input)
        })();
        a.modal.store(false,Ordering::Release);
        let _ = tx.send(result);
    })
    .map_err(|_| {attempt.modal.store(false,Ordering::Release);Error::Grant})?;
    // Bounded parent wait, no UI-thread blocking of a pipe reader. On timeout
    // cancel operation and drop receiver so late result drops/wipes input.
    // Real factory must provide an independent hard child Job deadline and
    // reviewed native owner-only modal close dispatch for external cancellation.
    match rx.recv_timeout(Duration::from_secs(120)) {
        Ok(result) => result,
        Err(_) => {
            attempt.cancelled.store(true, Ordering::Release);
            Err(Error::Cancelled)
        }
    }
}
/// Confirm actual native foreground on the owner UI thread immediately after
/// explicit Connect. No file chooser, date entry, clipboard or extra modal.
fn confirm_owner(app:&AppHandle,window:&WebviewWindow,attempt:&Arc<NativeAttempt>)->Result<(),CloudStatus>{
    if !attempt.current(app){return Err(CloudStatus::Stale)}
    let a=attempt.clone();let w=window.clone();let owner_app=app.clone();
    let abandoned=Arc::new(AtomicBool::new(false));let late=abandoned.clone();
    let (tx,rx)=mpsc::sync_channel(1);
    app.run_on_main_thread(move||{
        let value=(||{
            if late.load(Ordering::Acquire){return Err(CloudStatus::OwnerFocus)}
            if !local_owner(&w){return Err(CloudStatus::WrongOwner)}
            if !a.current(&owner_app){return Err(CloudStatus::Stale)}
            let hwnd=w.hwnd().map_err(|_|CloudStatus::OwnerFocus)?;
            if !native_owner::owner_foreground(windows::Win32::Foundation::HWND(hwnd.0),true){return Err(CloudStatus::OwnerFocus)}
            Ok(())
        })();
        let _=tx.send(value);
    }).map_err(|_|CloudStatus::OwnerFocus)?;
    rx.recv_timeout(Duration::from_secs(8)).map_err(|_|{abandoned.store(true,Ordering::Release);CloudStatus::OwnerFocus})?
}
fn run_attempt(app:&AppHandle,window:&WebviewWindow,state:&CloudOwnerState,id:&str,operation:[u8;32],attempt:&Arc<NativeAttempt>)->Outcome{
    if let Err(e)=confirm_owner(app,window,attempt){return Outcome::status(e)}
    let Ok(grant)=ConnectGrant::new(operation,attempt.binding.wire_epoch)else{return Outcome::status(CloudStatus::InvalidBinding)};
    if !attempt.current(app){return Outcome::status(CloudStatus::Stale)}
    state.phase(id,CloudStatus::PreparingProvider);
    run_provider(app,window,state,id,attempt,grant)
}
#[cfg(not(feature="experimental-cloud-owner-provider"))]
fn run_provider(_: &AppHandle,_:&WebviewWindow,_:&CloudOwnerState,_:&str,_:&Arc<NativeAttempt>,_:ConnectGrant)->Outcome{Outcome::status(CloudStatus::Unavailable)}
#[cfg(feature="experimental-cloud-owner-provider")]
fn factory_failure(e:ipixly_core::cloud_worker_factory::Error,stage:CloudStatus)->CloudStatus{
    use ipixly_core::cloud_worker_factory::Error::*;
    match e{
        Package|PackagePin|Disabled=>CloudStatus::ProviderPackage,
        ScratchBase|ScratchCopy=>CloudStatus::ProviderScratch,
        ScratchAcl|AppContainerProfile|Capability=>CloudStatus::ProviderIsolation,
        Native|Identity|ChildCreate|ChildIdentity|ChildJob|ChildResume=>CloudStatus::ProviderStart,
        PrivatePipe|WorkerTransport|WorkerProtocol=>CloudStatus::ProviderTransport,
        Deadline=>CloudStatus::ProviderTimeout,Cleanup=>CloudStatus::ProviderCleanup,Stale=>CloudStatus::Stale,
        // Fixed provider enum phases only; startup failures are not blamed on
        // a password the user has not yet entered.
        AuthenticationPhase(38)=>CloudStatus::ProviderPackage,
        AuthenticationPhase(27|39)=>CloudStatus::ProviderIsolation,
        AuthenticationPhase(13)=>CloudStatus::ProviderStart,
        AuthenticationPhase(15..=22|28..=35|58..=65)=>CloudStatus::PromptFailed,
        AuthenticationPhase(_)=>CloudStatus::AuthenticationFailed,
        SessionRequired=>CloudStatus::AuthenticationFailed,
        SessionUnavailable=>CloudStatus::ProviderTransport,
        Refused|WorkerRefused=>if stage==CloudStatus::CheckingLibrary{CloudStatus::LibraryFailed}else if stage==CloudStatus::Authenticating{CloudStatus::AuthenticationFailed}else{CloudStatus::ProviderStart},
    }
}
// Only the native app-data directory resolved by Tauri is passed here. Hold
// all existing ancestors before creating the two dedicated leaves. Never
// follow junctions/symlinks or permit a path to be renamed while in use.
#[cfg(feature="experimental-cloud-owner-provider")]
pub(crate) fn local_provider_scratch(data:&std::path::Path)->std::io::Result<(PathBuf,Vec<std::fs::File>)>{
    use std::{fs::{File,OpenOptions},os::windows::fs::{MetadataExt,OpenOptionsExt},path::Path};
    fn hold(p:&Path)->std::io::Result<File>{
        let f=OpenOptions::new().access_mode(0x80).share_mode(3).custom_flags(0x02200000).open(p)?;
        let m=f.metadata()?;
        if !m.is_dir()||m.file_attributes()&0x400!=0{return Err(std::io::Error::other("unsafe scratch directory"))}
        Ok(f)
    }
    fn create_leaf(p:&Path)->std::io::Result<File>{
        if let Err(e)=std::fs::create_dir(p){if e.kind()!=std::io::ErrorKind::AlreadyExists{return Err(e)}}
        hold(p)
    }
    if !data.is_absolute()||data.file_name().is_none(){return Err(std::io::Error::other("unsafe scratch base"))}
    let mut ancestors:Vec<_>=data.ancestors().skip(1).filter(|p|!p.as_os_str().is_empty()).collect();
    ancestors.reverse();
    let mut held=ancestors.into_iter().map(hold).collect::<std::io::Result<Vec<_>>>()?;
    held.push(create_leaf(data)?);
    let scratch=data.join("cloud-owner-scratch");
    held.push(create_leaf(&scratch)?);
    Ok((scratch,held))
}
#[cfg(feature="experimental-cloud-owner-provider")]
fn run_provider(app:&AppHandle,window:&WebviewWindow,state:&CloudOwnerState,id:&str,attempt:&Arc<NativeAttempt>,grant:ConnectGrant)->Outcome{
    use ipixly_core::cloud_worker_factory::launch_reviewed_connect_provider;
    let fail=Outcome::status;
    let Some(root)=provider_root(app)else{return fail(CloudStatus::ProviderPackage)};
    let Ok(data)=app.path().app_local_data_dir()else{return fail(CloudStatus::ProviderScratch)};
    let Ok((scratch,_scratch_holds))=local_provider_scratch(&data)else{return fail(CloudStatus::ProviderScratch)};
    if !attempt.current(app){return fail(CloudStatus::Stale)}
    let mut worker=match launch_reviewed_connect_provider(&root,&scratch,grant){
        Ok(w)=>w,Err(e)=>return fail(factory_failure(e,CloudStatus::PreparingProvider)),
    };
    state.phase(id,CloudStatus::Authenticating);
    if let Err(e)=worker.authenticate(||attempt.current(app),|mode,scope|{
        state.phase(id,match mode{Mode::AppleAccount=>CloudStatus::LoginPrompt,Mode::VerificationCode=>CloudStatus::VerificationPrompt});
        collect_native(app,window,attempt,mode,scope)
    }){
        return fail(if !attempt.current(app){CloudStatus::Stale}else if attempt.owner_focus_failed.load(Ordering::Acquire){CloudStatus::OwnerFocus}
            else if attempt.prompt_failed.load(Ordering::Acquire){CloudStatus::PromptFailed}else{factory_failure(e,CloudStatus::Authenticating)});
    }
    if !attempt.current(app){return fail(CloudStatus::Stale)}
    state.phase(id,CloudStatus::CheckingLibrary);
    let check=worker.stage_once(||attempt.current(app));drop(worker);
    if !attempt.current(app){return fail(CloudStatus::Stale)}
    match check{Ok(v)=>Outcome::checked(v.count(),v.bytes()),Err(e)=>fail(factory_failure(e,CloudStatus::CheckingLibrary))}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature="experimental-cloud-owner-provider")]
    #[test]
    fn provider_bootstrap_failure_is_not_password_failure(){
        use ipixly_core::cloud_worker_factory::Error::AuthenticationPhase;
        assert!(matches!(factory_failure(AuthenticationPhase(38),CloudStatus::Authenticating),CloudStatus::ProviderPackage));
        assert!(matches!(factory_failure(AuthenticationPhase(27),CloudStatus::Authenticating),CloudStatus::ProviderIsolation));
        assert!(matches!(factory_failure(AuthenticationPhase(22),CloudStatus::Authenticating),CloudStatus::PromptFailed));
        assert!(matches!(factory_failure(AuthenticationPhase(24),CloudStatus::Authenticating),CloudStatus::AuthenticationFailed));
    }
    #[test]
    fn tokens_are_exact_opaque_not_paths_or_accounts() {
        assert!(opaque_token(&"a".repeat(64)));
        for s in ["fixture@example.invalid", "../file", "", "AABB", "abc"] {
            assert!(!opaque_token(s))
        }
    }
    #[test]
    fn operation_remains_serial_until_native_dialog_really_ends(){
        let cancelled=Arc::new(AtomicBool::new(false));let modal=Arc::new(AtomicBool::new(true));
        let r=OperationRecord{binding:"a".repeat(64),id:"b".repeat(64),scope:[1;32],epoch:1,cancelled,modal:modal.clone(),phase:CloudStatus::Cancelled,count:None,staged:None};
        assert!(r.busy());assert_eq!(r.dto().state,CloudStatus::Cancelling);
        modal.store(false,Ordering::Release);assert!(!r.busy());assert_eq!(r.dto().state,CloudStatus::Cancelled);
    }
    #[test]
    fn ready_proof_is_short_lived_and_exact_binding_scope_epoch(){
        let root=tempfile::tempdir().unwrap();
        let mut binding=BindingSnapshot{token:"a".repeat(64),guard:ArchiveGuard::open(root.path()).unwrap(),scope:[1;32],wire_epoch:2};
        let t=Instant::now();let ready=ReadyProof{binding:binding.token.clone(),scope:binding.scope,epoch:2,checked:t};
        assert!(ready.matches(&binding,t+Duration::from_secs(180)));
        assert!(!ready.matches(&binding,t+Duration::from_secs(181)));
        binding.wire_epoch=3;assert!(!ready.matches(&binding,t));binding.wire_epoch=2;
        binding.scope=[2;32];assert!(!ready.matches(&binding,t));binding.scope=[1;32];
        binding.token="b".repeat(64);assert!(!ready.matches(&binding,t));
    }
    #[test]
    fn connect_count_is_factual_not_sync_or_durable_login(){
        let state=CloudOwnerState::default();let id="b".repeat(64);
        let cancel=Arc::new(AtomicBool::new(false));
        *state.0.lock().unwrap()=Some(OperationRecord{binding:"a".repeat(64),id:id.clone(),scope:[1;32],epoch:2,cancelled:cancel.clone(),modal:Arc::new(AtomicBool::new(false)),phase:CloudStatus::CheckingLibrary,count:None,staged:None});
        assert_eq!(state.0.lock().unwrap().as_ref().unwrap().dto().library_count,None);
        state.finish(&id,Outcome::checked(0,None));let dto=state.0.lock().unwrap().as_ref().unwrap().dto();
        assert_eq!(dto.state,CloudStatus::Checked);assert_eq!(dto.library_count,Some(0));assert_eq!(dto.staged_bytes,None);
        state.finish(&id,Outcome::checked(7,Some(1234)));let receipt=state.0.lock().unwrap().as_ref().unwrap().dto();
        assert_eq!(receipt.library_count,Some(7));assert_eq!(receipt.staged_bytes,Some(1234));
        assert_eq!(Outcome::checked(0,Some(1234)).phase,CloudStatus::LibraryFailed);
        state.phase(&id,CloudStatus::PreparingProvider);
        assert_eq!(state.0.lock().unwrap().as_ref().unwrap().dto().library_count,None);
        cancel.store(true,Ordering::Release);state.finish(&id,Outcome::checked(1682,Some(1234)));
        let dto=state.0.lock().unwrap().as_ref().unwrap().dto();assert_eq!(dto.state,CloudStatus::Cancelled);assert_eq!(dto.library_count,None);assert_eq!(dto.staged_bytes,None);
        assert_eq!(Outcome::checked(u64::MAX,None).phase,CloudStatus::LibraryFailed);
    }
    #[cfg(feature="experimental-cloud-owner-provider")]
    #[test]
    fn local_scratch_creates_only_two_leaves_and_refuses_non_directory(){
        let temp=tempfile::tempdir().unwrap();
        let data=temp.path().join("new-local-app");
        let (p,holds)=local_provider_scratch(&data).unwrap();
        assert_eq!(p,data.join("cloud-owner-scratch"));assert!(p.is_dir());
        let (_same,second_holds)=local_provider_scratch(&data).unwrap();
        drop(second_holds);drop(holds);
        std::fs::remove_dir(&p).unwrap();std::fs::write(&p,b"not a directory").unwrap();
        assert!(local_provider_scratch(&data).is_err());
        assert!(local_provider_scratch(&temp.path().join("missing-parent").join("app")).is_err());
    }
    #[test]
    fn no_real_factory_ready_status_is_explicit() {
        assert_eq!(
            serde_json::to_string(&CloudStatus::Unavailable).unwrap(),
            "\"unavailable\""
        );
    }
}
