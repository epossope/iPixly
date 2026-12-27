//! Production cloud app bridge (explicit local feature only). All renderer
//! actions carry an opaque current native scope; selected archive and writer
//! lease are re-resolved from actual AppState, never from a UI path.
use crate::{cloud_sync_runtime::{CloudSyncRuntime,Scope,Target,Status,Phase,Session,StartKind,Permit,ScanKind},commands,state::AppState};
use ipixly_core::{
    apple_archive_bindings::{ArchiveGuard,Registry,CloudOwnershipStatus},
    catalog::Catalog,jobs::JobManager,
    cloud_reconciliation::ingestion::{IngestError,source_binding::{BatchAuthority,NativeWriterLender,TrustedCloudRoster}},
    cloud_session_envelope::identity::storage::{InstallationKeyStore,OwnershipState,StorageError},
    cloud_owner_dialog::{self,Mode,OperationScope,OwnerInput},
    cloud_owner_wire::{self,v4::Progress},
    cloud_worker_factory,
};
use serde::Serialize;
use crate::cloud_sync_scheduler::{CloudScheduler,BindingPlan,RunLease,Readiness,Finish,Kind};
use std::{path::PathBuf,sync::{Arc,Mutex,mpsc,OnceLock},time::{Duration,Instant}};
use tauri::{AppHandle,Emitter,Manager,WebviewWindow};
#[path="cloud_native_owner.rs"] mod native_owner;
#[derive(Clone,Copy,Serialize)]#[serde(rename_all="snake_case")]
enum TargetReason{NoArchive,ArchiveUnavailable,BindingUnavailable}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]#[serde(rename_all="snake_case")]
enum AvailabilityReason{FeatureDisabled,ProviderMissing,ProviderInvalid,OwnerUnavailable,InternalError}
#[derive(Serialize)]
pub(crate) struct View { feature_enabled:bool,target:Option<Target>,status:Option<Status>,target_reason:Option<TargetReason>,availability_reason:Option<AvailabilityReason> }
// A registered V4 command is authoritative even when its package fails validation.
// Never represent a V4 failure as a feature-off legacy fallback.
fn unavailable(reason:AvailabilityReason)->View {View{feature_enabled:true,target:None,status:None,target_reason:None,availability_reason:Some(reason)}}
fn hex(b:&[u8])->String{b.iter().map(|x|format!("{x:02x}")).collect()}
fn provider(app:&AppHandle)->Option<PathBuf>{Some(app.path().resource_dir().ok()?.join("cloud-provider-v4-session-local").join("runtime"))}
fn check_provider(enabled:bool,path:Option<PathBuf>,verify:impl FnOnce(&std::path::Path)->bool)->Result<(),AvailabilityReason>{
    if !enabled{return Err(AvailabilityReason::FeatureDisabled)}
    let p=path.ok_or(AvailabilityReason::ProviderMissing)?;
    match std::fs::symlink_metadata(&p){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Err(AvailabilityReason::ProviderMissing),
        Ok(m) if m.is_dir()&&!m.file_type().is_symlink()&&verify(&p)=>Ok(()),
        _=>Err(AvailabilityReason::ProviderInvalid),
    }
}
fn availability(app:&AppHandle)->Result<(),AvailabilityReason>{
    // Immutable installation package; one bounded tree verification per process.
    // Repair/reinstall requires restart. Actual launch still repeats the pin check.
    static VERIFIED:OnceLock<Result<(),AvailabilityReason>>=OnceLock::new();
    *VERIFIED.get_or_init(||check_provider(cfg!(feature="experimental-cloud-sync-local-provider"),provider(app),BatchAuthority::provider_available))
}
fn available(app:&AppHandle)->bool{availability(app).is_ok()}
struct Selected{
    root:PathBuf,meta:PathBuf,install:PathBuf,guard:ArchiveGuard,linked:Option<String>,
    // Interactive grants are bound to the currently shown archive worker.
    // Background grants are independently checked against durable ownership.
    worker:Option<Arc<crate::importer::ImporterHandle>>,scope:Scope,owner:CloudOwnershipStatus,device_label:String,enabled:bool,paused:bool,
}
fn selected_has_native_history(app:&AppHandle,root:&std::path::Path,meta:&std::path::Path)->Result<bool,TargetReason>{
    let state=app.try_state::<Mutex<AppState>>().ok_or(TargetReason::ArchiveUnavailable)?;let s=state.lock().map_err(|_|TargetReason::ArchiveUnavailable)?;
    let a=s.archive.as_ref().filter(|a|a.root==root&&a.meta==meta).ok_or(TargetReason::ArchiveUnavailable)?;
    Ok(a.catalog.has_foreign_apple_device("").map_err(|_|TargetReason::BindingUnavailable)?||a.jobs.has_foreign_apple_device("").map_err(|_|TargetReason::BindingUnavailable)?)
}
impl Selected{
    fn resolve(app:&AppHandle)->Result<Self,TargetReason>{
        use TargetReason::*;
        let install=commands::installation_data(app).map_err(|_|ArchiveUnavailable)?;
        let (root,meta,worker)={
            let state=app.try_state::<Mutex<AppState>>().ok_or(ArchiveUnavailable)?;let s=state.lock().map_err(|_|ArchiveUnavailable)?;
            let a=s.archive.as_ref().ok_or(NoArchive)?;
            (a.root.clone(),a.meta.clone(),s.importer.as_ref().cloned().ok_or(ArchiveUnavailable)?)
        };
        Self::open(app, root, meta, install, Some(worker))
    }

    fn background(app: &AppHandle, root: PathBuf, install: &std::path::Path) -> Result<Self, TargetReason> {
        let meta = ipixly_core::metadata::existing_install_metadata(&root, install)
            .map_err(|_| TargetReason::ArchiveUnavailable)?;
        Self::open(app, root, meta, install.to_owned(), None)
    }

    fn open(
        app: &AppHandle, root: PathBuf, meta: PathBuf, install: PathBuf,
        worker: Option<Arc<crate::importer::ImporterHandle>>,
    ) -> Result<Self, TargetReason> {
        use TargetReason::*;
        let guard=ArchiveGuard::open(&root).map_err(|_|ArchiveUnavailable)?;
        let db=install.join("apple-archive-bindings.db");
        let exists=match std::fs::symlink_metadata(&db){
            Ok(m)=>{#[cfg(windows)]{use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return Err(BindingUnavailable)}}if !m.is_file()||m.file_type().is_symlink(){return Err(BindingUnavailable)}true},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>false,_=>return Err(BindingUnavailable),
        };
        let (id,epoch,owner,linked,device_label,enabled,paused)=if exists{
            let registry=Registry::open_owner_readonly(&db).map_err(|_|BindingUnavailable)?;
            let (id,epoch)=registry.cloud_ui_scope(&guard).map_err(|_|BindingUnavailable)?;
            let owner=registry.cloud_ownership_status(&guard).map_err(|_|BindingUnavailable)?;
            let record=registry.cloud_phone_binding(&guard).map_err(|_|BindingUnavailable)?;
            if worker.is_none() && owner != CloudOwnershipStatus::Active { return Err(BindingUnavailable) }
            if worker.is_some() && record.is_none() && selected_has_native_history(app,&root,&meta)? {
                return Err(BindingUnavailable)
            }
            let linked=record.as_ref().map(|r|r.token.clone());
            let device_label=record.as_ref().map(|r|r.label.clone()).filter(|v|!v.is_empty()).unwrap_or_else(||"Фото iCloud".into());
            let prefs=registry.cloud_preferences(&guard).map_err(|_|BindingUnavailable)?;
            (id,epoch,owner,linked,device_label,prefs.as_ref().is_some_and(|p|p.auto_enabled),prefs.as_ref().is_some_and(|p|p.paused))
        }else{
            // An existing native archive with missing registry is not a new
            // unbound destination. No standalone login on uncertain history.
            if worker.is_none() || selected_has_native_history(app,&root,&meta)?{return Err(BindingUnavailable)}
            (guard.cloud_selection_token().map_err(|_|ArchiveUnavailable)?,1,CloudOwnershipStatus::Unbound,None,"Фото iCloud".into(),false,false)
        };
        let scope=Scope{binding_token:hex(&id),epoch};
        if !scope.valid(){return Err(BindingUnavailable)}
        Ok(Self{root,meta,install,guard,linked,worker,scope,owner,device_label,enabled,paused})
    }
    fn target(&self)->Target{Target{scope:self.scope.clone(),archive:self.root.to_string_lossy().into_owned(),device_label:self.device_label.clone(),linked_to_phone:self.linked.is_some()}}
    fn current(&self,app:&AppHandle)->bool{
        // No app mutex is held across native dialog, network, or archive writer.
        if let Some(expected) = &self.worker {
            let state = app.state::<Mutex<AppState>>();
            let same = state.lock().is_ok_and(|current| {
                current.archive.as_ref().is_some_and(|a| a.root == self.root && a.meta == self.meta)
                    && current.importer.as_ref().is_some_and(|worker| Arc::ptr_eq(worker, expected))
            });
            if !same {
                return false;
            }
        }
        ArchiveGuard::open(&self.root).is_ok_and(|g|g.same_physical_root(&self.guard))
    }

    fn open_worker(&self, app: &AppHandle) -> Option<Arc<crate::importer::ImporterHandle>> {
        let state = app.state::<Mutex<AppState>>();
        let current = state.lock().ok()?;
        current.archive_worker(&self.root, &self.meta)
    }
}
struct AppLender<'a>{selected:&'a Selected,app:&'a AppHandle}
impl NativeWriterLender for AppLender<'_>{
    fn known_removed_content(&self,size:u64,sha:&str)->Result<bool,IngestError>{
        if !self.selected.current(self.app){return Err(IngestError::Stale)}
        crate::cleanup_delete::known_removed_content(&self.selected.root,size,sha).map_err(|_|IngestError::Unresolved)
    }
    fn with_writer(&self,cancelled:&mut dyn FnMut()->bool,
        action:&mut dyn for<'loan> FnMut(&ipixly_core::metadata::BorrowedArchiveLease<'loan>)->Result<(),IngestError>)->Result<(),IngestError>{
        // This timeout is for waiting for a shared writer gate, not for HTTP;
        // the factory independently enforces the full operation deadline.
        let deadline=Instant::now()+Duration::from_secs(30);
        let auto = self.app.state::<crate::apple_auto::AutoState>();
        let _yield = auto.yield_for_writer(&self.selected.root).map_err(|_| IngestError::Archive)?;
        let detached_gate = Mutex::new(());
        let mut loan = |gate: &std::sync::MutexGuard<'_, ()>, file: &std::fs::File| {
            let lease = ipixly_core::metadata::BorrowedArchiveLease::from_importer_guard(
                &self.selected.guard, &self.selected.install, gate, file
            ).map_err(|_| IngestError::Authority)?;
            action(&lease)
        };
        loop {
            if cancelled() || !self.selected.current(self.app) { return Err(IngestError::Cancelled) }
            if let Some(worker) = self.selected.open_worker(self.app) {
                if let Some(result) = worker.with_held_archive_lease(&mut loan) { return result }
            } else if self.selected.worker.is_none() {
                if let Ok(lock) = crate::apple_auto::inactive_lease(&self.selected.meta) {
                    let gate = detached_gate.lock().map_err(|_| IngestError::Archive)?;
                    return loan(&gate, &lock);
                }
            }
            if Instant::now()>=deadline{return Err(IngestError::Archive)}
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
/// Same native owner origin+HWND checks as the shipped V3 connection. The
/// prompt permits are minted only after explicit Connect and current scope.
fn collect_scoped(app:&AppHandle,window:&WebviewWindow,selected:Arc<Selected>,cancel:Arc<std::sync::atomic::AtomicBool>,
    dark:bool,mode:Mode,scope:OperationScope)->Result<OwnerInput,cloud_owner_wire::Error>{
    use cloud_owner_wire::Error;
    use std::sync::atomic::Ordering;
    if cancel.load(Ordering::Acquire)||!selected.current(app){return Err(Error::Stale)}
    let (tx,rx)=mpsc::sync_channel(1);let a=app.clone();let w=window.clone();let c=cancel.clone();
    let modal=crate::cloud_sync_runtime::reserve_modal().ok_or(Error::Grant)?;
    app.run_on_main_thread(move||{
        let _modal=modal;
        let result=(||{
            if c.load(Ordering::Acquire)||!selected.current(&a)||!crate::cloud_owner_commands::local_owner(&w){return Err(Error::Stale)}
            let hwnd=w.hwnd().map_err(|_|Error::Grant)?;
            if !native_owner::owner_foreground(windows::Win32::Foundation::HWND(hwnd.0),false){return Err(Error::Refused)}
            let permit=unsafe{cloud_owner_dialog::OwnerPermit::from_reviewed_owner_action(hwnd.0 as isize,mode,scope)}.map_err(|_|Error::Grant)?;
            let input=cloud_owner_dialog::prompt_themed(permit,dark).map_err(|e|if e==cloud_owner_dialog::Error::Cancelled{Error::Cancelled}else{Error::Refused})?;
            if c.load(Ordering::Acquire)||!selected.current(&a){return Err(Error::Stale)}
            Ok(input)
        })();let _=tx.send(result);
    }).map_err(|_|Error::Grant)?;
    match rx.recv_timeout(Duration::from_secs(120)){Ok(result)=>result,Err(_)=>{cancel.store(true,Ordering::Release);Err(Error::Cancelled)}}
}
fn terminal(error:cloud_worker_factory::Error)->Phase{
    use cloud_worker_factory::Error::*;
    match error{
        SessionRequired=>Phase::Reauthenticate,
        AuthenticationPhase(_)=>Phase::Error,
        SessionUnavailable=>Phase::Retry,
        Deadline|WorkerTransport|PrivatePipe=>Phase::Retry,
        ScratchBase|ScratchCopy|Cleanup=>Phase::ArchiveUnavailable,
        Stale=>Phase::Partial,
        _=>Phase::Error,
    }
}
#[tauri::command]
pub(crate) async fn cloud_sync_status(window:WebviewWindow,app:AppHandle)->View{
    if !crate::cloud_owner_commands::local_owner(&window){return unavailable(AvailabilityReason::OwnerUnavailable)}
    tauri::async_runtime::spawn_blocking(move||{
        if let Err(reason)=availability(&app){return unavailable(reason)}
        let s=match Selected::resolve(&app){Ok(s)=>s,Err(reason)=>return View{feature_enabled:true,target:None,status:None,target_reason:Some(reason),availability_reason:None}};
        let state=app.state::<CloudSyncRuntime>();let target=s.target();
        let cached=state.status(&s.scope);
        if let Some(status)=cached.as_ref().filter(|v|v.active){
            return View{feature_enabled:true,target:Some(target),status:Some(status.clone()),target_reason:None,availability_reason:None}
        }
        let session=if s.owner==CloudOwnershipStatus::Active{
            cached.as_ref().map(|v|v.session).filter(|v|matches!(v,Session::Authenticated|Session::Expired)).unwrap_or_else(||saved_session(&s))
        }else{Session::None};
        let status=state.register(target.clone(),session,s.enabled).ok().and_then(|_|state.reconcile(&s.scope,session,s.enabled,s.paused));
        View{feature_enabled:true,target:Some(target),status,target_reason:None,availability_reason:None}
    }).await.unwrap_or_else(|_|unavailable(AvailabilityReason::InternalError))
}

#[tauri::command]
pub(crate) fn cloud_sync_queue(window: WebviewWindow, app: AppHandle) -> Vec<(Target, crate::cloud_sync_runtime::Status)> {
    if !crate::cloud_owner_commands::local_owner(&window) { return Vec::new() }
    app.state::<CloudSyncRuntime>().queue_status()
}

// No renderer-supplied archive path or provider data. Interactive login and
// disconnect stay bound to the currently selected archive and native window.
#[derive(serde::Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub(crate) enum Action{
    Sync{scope:Scope},Pause{scope:Scope},Resume{scope:Scope},Disconnect{scope:Scope},SetEnabled{scope:Scope,enabled:bool},
}
impl Action{fn scope(&self)->&Scope{match self{Self::Sync{scope}|Self::Pause{scope}|Self::Resume{scope}|Self::Disconnect{scope}|Self::SetEnabled{scope,..}=>scope}}}
fn selected_scope(app:&AppHandle,scope:&Scope)->Result<Arc<Selected>,String>{
    if !scope.valid(){return Err("Архив изменился. Откройте настройки iCloud ещё раз.".into())}
    if !available(app){return Err("Подключение iCloud пока недоступно.".into())}
    let selected=Selected::resolve(app).map_err(|_|"Выберите доступный архив")?;
    if selected.scope!=*scope||!selected.current(app){return Err("Архив изменился. Повторите действие.".into())}
    Ok(Arc::new(selected))
}
fn action_scope(app: &AppHandle, scope: &Scope) -> Result<Arc<Selected>, String> {
    if let Ok(current) = selected_scope(app, scope) { return Ok(current) }
    if !scope.valid() || !available(app) { return Err("Архив недоступен".into()) }
    let target = app.state::<CloudSyncRuntime>().known_target(scope).ok_or("Архив изменился")?;
    let install = commands::installation_data(app)?;
    let selected = Selected::background(app, PathBuf::from(target.archive), &install)
        .map_err(|_| "Архив недоступен")?;
    if selected.scope != *scope || !selected.current(app) { return Err("Архив изменился".into()) }
    Ok(Arc::new(selected))
}

fn confirm_click(app:&AppHandle,window:&WebviewWindow,selected:Arc<Selected>,cancel:Arc<std::sync::atomic::AtomicBool>)->Result<(),String>{
    use std::sync::atomic::Ordering;
    let (tx,rx)=mpsc::sync_channel(1);let a=app.clone();let w=window.clone();let c=cancel.clone();
    app.run_on_main_thread(move||{
        let allowed=!c.load(Ordering::Acquire)&&selected.current(&a)&&crate::cloud_owner_commands::local_owner(&w)&&w.hwnd().ok().is_some_and(|hwnd|native_owner::owner_foreground(windows::Win32::Foundation::HWND(hwnd.0),true));
        let _=tx.send(allowed);
    }).map_err(|_|"Откройте окно iPixly и повторите действие.")?;
    if rx.recv_timeout(Duration::from_secs(8)).ok()==Some(true){Ok(())}else{cancel.store(true,Ordering::Release);Err("Откройте окно iPixly и повторите действие.".into())}
}
fn operation_id()->Result<[u8;32],cloud_worker_factory::Error>{
    use windows::Win32::Security::Cryptography::{BCryptGenRandom,BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut op=[0;32];
    if unsafe{BCryptGenRandom(None,&mut op,BCRYPT_USE_SYSTEM_PREFERRED_RNG)}.0!=0||op==[0;32]{return Err(cloud_worker_factory::Error::Native)}
    Ok(op)
}
fn prepare_key(registry:&Registry,store:&InstallationKeyStore,interactive:bool)->Result<ipixly_core::cloud_session_envelope::identity::InstallationKey,cloud_worker_factory::Error>{
    use cloud_worker_factory::Error;
    match store.load(){
        Ok(key)=>Ok(key),
        Err(StorageError::Missing) if interactive=>registry.with_empty_cloud_ownership(||store.create_initial(||Ok(OwnershipState::NoPriorCloudOwnership)).map_err(|_|"installation key unavailable")).map_err(|_|Error::Native),
        _=>Err(Error::Native),
    }
}
#[tauri::command]
pub(crate) async fn cloud_sync_connect(window:WebviewWindow,app:AppHandle,scope:Scope,dark:bool)->Result<(),String>{
    if !crate::cloud_owner_commands::local_owner(&window){return Err("Откройте iPixly.".into())}
    tauri::async_runtime::spawn_blocking(move||->Result<(),String>{
        let selected=selected_scope(&app,&scope)?;
        if selected.owner==CloudOwnershipStatus::Active&&saved_session(&selected)==Session::Unknown{return Err("Проверяем сохранённое подключение iCloud. Повторите позже.".into())}
        let state=app.state::<CloudSyncRuntime>();
        let _=state.register(selected.target(),Session::None,false).map_err(|_|"Синхронизация уже выполняется")?;
        let permit=state.begin(&scope,StartKind::Connect,true).map_err(|_|"Синхронизация уже выполняется")?;
        if let Err(e)=confirm_click(&app,&window,selected.clone(),permit.cancellation()){
            state.finish(permit,Session::None,Phase::Disconnected,None);return Err(e)
        }
        drop(state);
        let worker_app=app.clone();
        // Explicit click launches one owned native worker; no IPC call waits for downloads.
        tauri::async_runtime::spawn_blocking(move||run_owned(worker_app,Some(window),selected,permit,dark,None));
        Ok(())
    }).await.map_err(|_|"Не удалось начать подключение iCloud".to_owned())?
}

fn unix_now()->u64{std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0,|t|t.as_secs())}
fn storage_session_error(error:StorageError)->Session{
    match error{
        StorageError::Expired=>Session::Expired,
        StorageError::RecoveryRequired=>Session::Unstored,
        // Lock contention, transient I/O and ownership/provider availability
        // are not proof the saved account session is expired.
        _=>Session::Unknown,
    }
}
fn saved_session(selected:&Selected)->Session{
    if selected.owner!=CloudOwnershipStatus::Active{return Session::None}
    let registry=match Registry::open_owner_readonly(&selected.install.join("apple-archive-bindings.db")){Ok(v)=>v,Err(_)=>return Session::Unknown};
    let grant=match registry.cloud_session_grant(&selected.guard){Ok(Some(g))=>g,Ok(None)=>return Session::Unstored,Err(_)=>return Session::Unknown};
    let store=match InstallationKeyStore::open_install_data(&selected.install){Ok(v)=>v,Err(e)=>return storage_session_error(e)};
    match store.load_local_candidate(&grant,unix_now()){
        Ok(Some(_))=>Session::Authenticated,Ok(None)=>Session::Unstored,Err(e)=>storage_session_error(e),
    }
}

#[tauri::command]
pub(crate) async fn cloud_sync_action(window:WebviewWindow,app:AppHandle,action:Action)->Result<(),String>{
    if !crate::cloud_owner_commands::local_owner(&window){return Err("Откройте iPixly.".into())}
    tauri::async_runtime::spawn_blocking(move||->Result<(),String>{
        let scope = action.scope().clone();
        let selected = if matches!(action, Action::Disconnect { .. }) {
            selected_scope(&app, &scope)?
        } else {
            action_scope(&app, &scope)?
        };
        let state=app.state::<CloudSyncRuntime>();
        if selected.owner!=CloudOwnershipStatus::Active{return Err("Подключите iCloud для этого архива.".into())}
        let registry=Registry::open(&selected.install.join("apple-archive-bindings.db")).map_err(|_|"Настройки iCloud недоступны")?;
        let session=saved_session(&selected);
        state.register(selected.target(),session,selected.enabled).map_err(|_|"Архив занят")?;
        state.reconcile(&scope,session,selected.enabled,selected.paused);
        if !selected.current(&app){return Err("Архив изменился".into())}
        match action{
            Action::Pause{..}=>{
                registry.set_cloud_paused(&selected.guard,scope.epoch,true).map_err(|_|"Не удалось приостановить iCloud")?;
                state.pause(&scope).map_err(|_|"Архив изменился")?;
            },
            Action::Resume{..}=>{
                if state.status(&scope).is_some_and(|s|s.active){return Err("Дождитесь завершения текущего файла".into())}
                registry.set_cloud_paused(&selected.guard,scope.epoch,false).map_err(|_|"Не удалось продолжить iCloud")?;
                state.resume(&scope).map_err(|_|"Архив изменился")?;
                request_manual(&app,&selected)?;
            },
            Action::SetEnabled{enabled,..}=>{
                registry.set_cloud_auto_enabled(&selected.guard,scope.epoch,enabled).map_err(|_|"Не удалось изменить настройку iCloud")?;
                state.set_enabled(&scope,enabled).map_err(|_|"Архив изменился")?;
                if enabled&&!selected.paused&&session==Session::Authenticated{request_manual(&app,&selected)?;}
            },
            Action::Sync{..}=>{request_manual(&app,&selected)?;},
            Action::Disconnect{..}=>{
                let cancel=Arc::new(std::sync::atomic::AtomicBool::new(false));
                confirm_click(&app,&window,selected.clone(),cancel)?;
                if !selected.current(&app) { return Err("Архив изменился".into()) }
                registry.set_cloud_paused(&selected.guard, scope.epoch, true)
                    .map_err(|_| "Не удалось остановить iCloud")?;
                state.pause(&scope).map_err(|_| "Архив изменился")?;
                let deadline=Instant::now()+Duration::from_secs(30);
                while state.status(&scope).is_some_and(|s| s.active) {
                    if Instant::now()>=deadline{return Err("Дождитесь завершения синхронизации iCloud".into())}
                    std::thread::sleep(Duration::from_millis(100));
                }
                if !selected.current(&app){return Err("Архив изменился".into())}
                let grant=registry.cloud_session_grant(&selected.guard).map_err(|_|"Сессия iCloud недоступна")?;
                registry.deactivate_cloud_owner_at(&selected.guard,scope.epoch).map_err(|_|"Не удалось отключить iCloud")?;
                // The durable owner/session epoch has changed; even if removal of
                // a damaged ciphertext fails no future worker can restore it.
                if let Some(grant)=grant{if let Ok(store)=InstallationKeyStore::open_install_data(&selected.install){let _=store.revoke_local_candidate(&grant,||true);}}
                let _=state.disconnected(&scope);
            },
        }
        Ok(())
    }).await.map_err(|_|"Действие iCloud не выполнено".to_owned())?
}

fn schedule_now()->u64{static START:OnceLock<Instant>=OnceLock::new();START.get_or_init(Instant::now).elapsed().as_secs()}
fn scope_key(scope:&Scope)->Option<[u8;32]>{
    if !scope.valid(){return None}let mut key=[0;32];
    for (i,pair) in scope.binding_token.as_bytes().chunks_exact(2).enumerate(){key[i]=u8::from_str_radix(std::str::from_utf8(pair).ok()?,16).ok()?;}
    Some(key)
}
fn schedule_plan(selected:&Selected,session:Session)->Option<BindingPlan>{Some(BindingPlan{
    binding:selected.scope.binding_token.clone(),scope:scope_key(&selected.scope)?,epoch:selected.scope.epoch,
    enabled:selected.owner==CloudOwnershipStatus::Active&&selected.enabled,paused:selected.paused,
    // Avoid separate probe traffic: actual provider HTTPS is authoritative.
    readiness:Readiness{archive_exact:true,network_ready:true,session_available:session==Session::Authenticated},
    last_complete_age_seconds:None,
})}
fn request_manual(app:&AppHandle,previous:&Selected)->Result<(),String>{
    let selected = action_scope(app, &previous.scope)?;
    let session=saved_session(&selected);
    if session==Session::Unknown{return Err("Проверяем сохранённое подключение iCloud. Повторим автоматически.".into())}
    if session==Session::Unstored{return Err("Не удалось сохранить подключение iCloud.".into())}
    if session!=Session::Authenticated{return Err("Подключитесь к iCloud ещё раз".into())}
    let plan=schedule_plan(&selected,session).ok_or("Архив изменился")?;
    let scheduler=app.state::<CloudScheduler>();
    scheduler.register(schedule_now(),plan.clone()).map_err(|_|"Синхронизация недоступна")?;
    if !scheduler.request_manual(&plan.binding,plan.scope,plan.epoch){return Err("Включите или продолжите синхронизацию iCloud".into())}
    drop(scheduler);tick(app, false);Ok(())
}
fn tick(app:&AppHandle, check_now: bool){
    if crate::mini::automatic_paused() || !available(app){return}
    let scheduler=app.state::<CloudScheduler>();let state=app.state::<CloudSyncRuntime>();
    if state.busy(){return} // Active worker rechecks exact authority itself.
    let Ok(install) = commands::installation_data(app) else { return };
    let Ok(registry) = Registry::open_owner_readonly(&install.join("apple-archive-bindings.db")) else { return };
    let Ok(roots) = registry.active_cloud_archive_paths(32) else { return };
    let mut targets = std::collections::HashMap::new();
    let mut plans = Vec::new();
    for root in roots {
        let Ok(selected) = Selected::background(app, root, &install) else { continue };
        let session = state.status(&selected.scope).map(|p|p.session)
            .filter(|s| matches!(s, Session::Authenticated | Session::Expired))
            .unwrap_or_else(|| saved_session(&selected));
        if state.register(selected.target(), session, selected.enabled).is_err() { continue }
        state.reconcile(&selected.scope, session, selected.enabled, selected.paused);
        if let Some(plan) = schedule_plan(&selected, session) {
            targets.insert(plan.binding.clone(), Arc::new(selected));
            plans.push(plan);
        }
    }
    if scheduler.reconcile(schedule_now(), plans.clone()).is_err() || state.busy() { return }
    if check_now {
        for plan in plans.iter().filter(|p| p.enabled && !p.paused && p.readiness.session_available) {
            scheduler.request_manual(&plan.binding, plan.scope, plan.epoch);
        }
    }
    let Some(lease) = scheduler.start_due(schedule_now()) else { return };
    let Some(selected) = targets.remove(lease.binding())
        .filter(|target| target.scope.epoch == lease.epoch() && !lease.cancelled()) else {
            scheduler.finish(schedule_now(), &lease, Finish::Cancelled);
            return;
        };
    let Ok(permit)=state.begin(&selected.scope,StartKind::Sync,false)else{scheduler.finish(schedule_now(),&lease,Finish::Temporary{retry_after_seconds:None});return};
    state.set_scan_kind(&permit,if lease.kind()==Kind::Lightweight{ScanKind::Lightweight}else{ScanKind::Full});
    let a=app.clone();drop(scheduler);drop(state);
    tauri::async_runtime::spawn_blocking(move||run_owned(a,None,selected,permit,false,Some(lease)));
}
pub(crate) fn check_enabled_now(app: &AppHandle) { tick(app, true); }

pub(crate) fn start(app:AppHandle){
    tauri::async_runtime::spawn(async move{
        let mut interval=tokio::time::interval(Duration::from_secs(5));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop{interval.tick().await;let a=app.clone();let _=tauri::async_runtime::spawn_blocking(move||tick(&a, false)).await;}
    });
}

fn result_schedule(result:&Result<Progress,cloud_worker_factory::Error>,cancelled:bool,session:Session,lightweight:bool,previous_count:Option<u64>)->Finish{
    use cloud_worker_factory::Error::*;
    if cancelled{return Finish::Cancelled}
    if session==Session::Unknown{return Finish::Temporary{retry_after_seconds:None}}
    if session==Session::Unstored{return Finish::Temporary{retry_after_seconds:None}}
    if session!=Session::Authenticated{return Finish::Reauthenticate}
    match result{
        Ok(p) if p.closed&&p.reached_provider_end=>Finish::Checked{full_complete:p.enumeration_complete&&p.unavailable_assets==0&&p.deferred==0&&p.failed==0&&p.skipped_saved.checked_add(p.committed)==Some(p.planned_resources)},
        Ok(p) if lightweight&&previous_count.is_some()&&p.library_count==previous_count&&p.published_originals==0=>Finish::Checked{full_complete:false},
        Ok(p)=>Finish::More{advanced:p.next_rank>p.resumed_from},
        Err(SessionRequired)=>Finish::Reauthenticate,
        Err(SessionUnavailable)=>Finish::Temporary{retry_after_seconds:None},
        Err(ScratchBase|ScratchCopy|Cleanup)=>Finish::ArchiveUnavailable,
        Err(_)=>Finish::Temporary{retry_after_seconds:None},
    }
}
fn run_owned(app:AppHandle,window:Option<WebviewWindow>,selected:Arc<Selected>,permit:Permit,dark:bool,lease:Option<RunLease>){
    use std::cell::Cell;
    let state=app.state::<CloudSyncRuntime>();let last=Cell::new(None);
    let pulse=Cell::new(false);
    let connected=Cell::new(false);
    let archive=selected.root.to_string_lossy().into_owned();
    #[derive(Serialize,Clone)]struct Transfer{archive:String,active:bool}
    let interactive=window.is_some();
    let authorized=||permit.current()
        && !(lease.is_some() && crate::mini::automatic_paused())
        && !lease.as_ref().is_some_and(RunLease::cancelled)
        && selected.current(&app);
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||run_native(&app,window.as_ref(),&selected,&permit,dark,lease.as_ref().is_some_and(|l|l.kind()==Kind::Lightweight),authorized,|p|{
        last.set(Some(p));
        if !pulse.get()&&p.fetching{
            pulse.set(true);let _=app.emit("cloud:transfer",Transfer{archive:archive.clone(),active:true});
        }
        if interactive&&!connected.get()&&p.library_count.is_some(){
            // SOURCE has bound this owner. Read their durable preference once,
            // so a first transfer is pausable without turning auto-sync on.
            if let Ok(s)=Selected::resolve(&app){
                if s.scope==selected.scope&&s.owner==CloudOwnershipStatus::Active{
                    connected.set(true);
                    if s.enabled{let _=state.set_enabled(&s.scope,true);}
                }
            }
        }
        state.progress(&permit,p);
    }))).unwrap_or(Err(cloud_worker_factory::Error::Native));
    if pulse.get()||last.get().is_some_and(|p|p.skipped_saved>0||(selected.linked.is_some()&&p.resumed_from==0&&p.library_count.is_some()&&p.scanned_assets>0)){let _=app.emit("cloud:transfer",Transfer{archive,active:false});}
    if let Ok(store)=InstallationKeyStore::open_install_data(&selected.install){let _=store.append_cloud_journal(ipixly_core::cloud_journal::Entry::terminal(unix_now(),&result,last.get()));}
    let cancelled=!authorized();
    let fresh = if interactive {
        Selected::resolve(&app)
    } else {
        Selected::background(&app, selected.root.clone(), &selected.install)
    }.ok().filter(|s| s.scope == selected.scope && s.current(&app));
    let mut session=fresh.as_ref().map(saved_session).unwrap_or(Session::None);
    if !interactive&&matches!(result,Err(cloud_worker_factory::Error::SessionRequired))&&session!=Session::Unknown{session=Session::Expired;}
    if fresh.as_ref().is_some_and(|s|s.enabled){let _=state.set_enabled(&selected.scope,true);}
    let actual=result.as_ref().ok().copied().or(last.get());
    let phase=match &result{
        Err(_) if session==Session::None=>Phase::Disconnected,
        Err(_) if session==Session::Authenticated&&actual.is_some_and(|p|p.page_reason==14)=>Phase::NetworkUnavailable,
        Err(cloud_worker_factory::Error::WorkerRefused) if session==Session::Authenticated=>Phase::Retry,
        Ok(p) if p.closed&&p.reached_provider_end=>Phase::Completed,Ok(_)=>Phase::Partial,Err(e)=>terminal(*e)};
    let outcome=result_schedule(&result,cancelled,session,lease.as_ref().is_some_and(|l|l.kind()==Kind::Lightweight),permit.previous_count());
    state.finish(permit,session,phase,actual);
    let scheduler=app.state::<CloudScheduler>();
    if let Some(lease)=lease{scheduler.finish(schedule_now(),&lease,outcome);}
    else if let Some(fresh)=fresh.as_ref(){
        if let Some(mut plan)=schedule_plan(fresh,session){
            if matches!(outcome,Finish::Checked{full_complete:true}){plan.last_complete_age_seconds=Some(0)}
            if scheduler.register(schedule_now(),plan.clone()).is_ok()&&session==Session::Authenticated{
                scheduler.authenticated(&plan.binding,plan.scope,plan.epoch);
                if matches!(outcome,Finish::More{..}){scheduler.request_manual(&plan.binding,plan.scope,plan.epoch);}
            }
        }
    }
}

fn run_native(app:&AppHandle,window:Option<&WebviewWindow>,selected:&Arc<Selected>,permit:&Permit,dark:bool,lightweight:bool,
    authorized:impl Fn()->bool+Copy,progress:impl FnMut(Progress))->Result<Progress,cloud_worker_factory::Error>{
    use cloud_worker_factory::Error;
    if !authorized(){return Err(Error::Stale)}
    let interactive=window.is_some();
    let registry=Registry::open(&selected.install.join("apple-archive-bindings.db")).map_err(|_|Error::Native)?;
    let catalog=Catalog::open(&selected.meta.join("catalog.db")).map_err(|_|Error::Native)?;
    let jobs=JobManager::open(&selected.meta.join("queue.db")).map_err(|_|Error::Native)?;
    let store=InstallationKeyStore::open_install_data(&selected.install).map_err(|_|Error::Native)?;
    let key=prepare_key(&registry,&store,interactive)?;
    let operation=operation_id()?;
    let (scratch,_scratch_holds)=crate::cloud_owner_commands::local_provider_scratch(&selected.install).map_err(|_|Error::ScratchBase)?;
    let provider=provider(app).ok_or(Error::Package)?;
    let lender=AppLender{selected,app};
    let authority=match &selected.linked{
        Some(binding)=>BatchAuthority::for_linked_archive(&registry,binding,&selected.guard,&catalog,&jobs,&selected.install,operation,None),
        None=>BatchAuthority::for_standalone_archive(&registry,&selected.guard,&catalog,&jobs,&selected.install,operation),
    }.map_err(|_|Error::Stale)?.with_writer_lender(&lender);
    if !authorized(){return Err(Error::Stale)}
    let state=app.state::<CloudSyncRuntime>();state.phase(permit,if interactive{Phase::Authenticating}else{Phase::Checking});
    let collect=|mode,scope|{
        let window=window.ok_or(cloud_owner_wire::Error::Refused)?;
        collect_scoped(app,window,selected.clone(),permit.cancellation(),dark,mode,scope)
    };
    let load_roster=|ctx|{
        let Some(binding)=selected.linked.as_deref()else{return Ok(None)};
        if !authorized(){return Err(IngestError::Cancelled)}
        let record=registry.records().map_err(|_|IngestError::Authority)?.into_iter().find(|r|r.token==binding).ok_or(IngestError::Stale)?;
        let (expected_scope,expected_epoch)=registry.cloud_linked_scope(&record.device,&selected.guard,&catalog,&jobs).map_err(|_|IngestError::Stale)?;
        let roster=crate::apple_auto::acquire_cloud_phone_roster(app,binding,expected_scope,expected_epoch,&registry,&selected.guard,&catalog,&jobs,ctx,||!authorized());
        if !authorized(){return Err(IngestError::Cancelled)}
        // Phone unavailable does not forge its identity or imply absence. Core
        // only uses the explicitly authorized cloud provenance namespace.
        match roster{Ok(r)=>{let (roster,revision,scope,epoch)=r.into_parts();Ok(Some(TrustedCloudRoster::from_bound_acquisition(roster,revision,scope,epoch)?))},Err(_)=>Ok(None)}
    };
    authority.run_local_session_with_cancel(&provider,&scratch,&key,store.grant(),&store,interactive,lightweight,permit.cancellation(),authorized,collect,load_roster,progress)
}

#[cfg(test)]mod progress_tests{
 use super::*;
 #[test]fn temporary_session_errors_do_not_expire_account(){
  for e in [StorageError::Busy,StorageError::Io,StorageError::Protection,StorageError::UnsafePath,StorageError::OwnershipUnconfirmed]{assert_eq!(storage_session_error(e),Session::Unknown);}
  assert_eq!(storage_session_error(StorageError::Expired),Session::Expired);
  assert_eq!(storage_session_error(StorageError::Missing),Session::Unknown);
  assert_eq!(storage_session_error(StorageError::RecoveryRequired),Session::Unstored);
  assert_eq!(result_schedule(&Err(cloud_worker_factory::Error::WorkerTransport),false,Session::Unknown,false,None),Finish::Temporary{retry_after_seconds:None});
 }
}

#[cfg(test)]
mod availability_tests {
    use super::*;
    #[test]
    fn v4_unavailable_is_authoritative_and_distinguishes_package_failures(){
        assert_eq!(check_provider(false,None, |_|panic!("must not verify")),Err(AvailabilityReason::FeatureDisabled));
        assert_eq!(check_provider(true,None, |_|panic!("must not verify")),Err(AvailabilityReason::ProviderMissing));
        let d=tempfile::tempdir().unwrap();
        assert_eq!(check_provider(true,Some(d.path().join("missing")), |_|panic!("must not verify")),Err(AvailabilityReason::ProviderMissing));
        assert_eq!(check_provider(true,Some(d.path().into()), |_|false),Err(AvailabilityReason::ProviderInvalid));
        assert_eq!(check_provider(true,Some(d.path().into()), |_|true),Ok(()));
        let value=serde_json::to_value(unavailable(AvailabilityReason::ProviderInvalid)).unwrap();
        assert_eq!(value["feature_enabled"],true);
        assert_eq!(value["availability_reason"],"provider_invalid");
        assert!(value["target"].is_null()&&value["status"].is_null());
    }
}
