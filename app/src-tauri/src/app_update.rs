//! Anonymous public release checks and explicit, digest-verified installer acquisition.
use std::{fs::{self,File,OpenOptions},io::{Read,Write},path::Path,sync::{Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use std::os::windows::{fs::{MetadataExt,OpenOptionsExt},ffi::OsStrExt};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use tauri::{AppHandle,Manager,WebviewWindow};
use crate::state::AppState;
#[path="update_helper.rs"] mod helper;
pub(crate) use helper::run as run_update_helper;
const API:&str="https://api.github.com/repos/epossope/iPixly/releases";
const BASE:&str="https://github.com/epossope/iPixly/releases/download";
const MAX_JSON:usize=8*1024*1024;
const MAX_INSTALLER:u64=128*1024*1024;
type Result<T>=std::result::Result<T,String>;
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
pub struct UpdateInfo {version:String,tag:String,asset_name:String,size:u64,sha256:String}
#[derive(Clone,Deserialize)]
struct Release{tag_name:String,draft:bool,prerelease:bool,published_at:Option<String>,assets:Vec<Asset>}
#[derive(Clone,Deserialize)]
struct Asset{name:String,size:u64,digest:Option<String>,browser_download_url:String,state:String}
struct Ready {info:UpdateInfo,dir:tempfile::TempDir}
static CHECKED:Mutex<Option<UpdateInfo>>=Mutex::new(None);
const AUTO_TTL:Duration=Duration::from_secs(84*60*60);
const FORCE_MIN:Duration=Duration::from_secs(60);
#[derive(Clone)]
struct CachedPage{etag:Option<reqwest::header::HeaderValue>,releases:Vec<Release>}
struct CheckCache{last:Option<Instant>,pages:Vec<CachedPage>,error:Option<String>}
static CACHE:Mutex<CheckCache>=Mutex::new(CheckCache{last:None,pages:Vec::new(),error:None});
fn due(last:Option<Instant>,now:Instant,force:bool)->bool{
    last.is_none_or(|t|now.saturating_duration_since(t)>=if force{FORCE_MIN}else{AUTO_TTL})
}
static READY:Mutex<Option<Ready>>=Mutex::new(None);
static BUSY:AtomicBool=AtomicBool::new(false);
struct Busy;
impl Busy{fn enter()->Result<Self>{BUSY.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).map_err(|_|"Уже выполняется операция обновления".to_string())?;Ok(Self)}}
impl Drop for Busy{fn drop(&mut self){BUSY.store(false,Ordering::Release)}}
fn version(v:&str)->Option<[u32;3]>{
    let parts:Vec<_>=v.split('.').collect();
    if parts.len()!=3{return None}
    let mut out=[0;3];for(i,s)in parts.into_iter().enumerate(){if s.is_empty()||s.len()>10||!s.bytes().all(|b|b.is_ascii_digit())||(s.len()>1&&s.starts_with('0')){return None}out[i]=s.parse().ok()?;}Some(out)
}
fn exact_url(info:&UpdateInfo)->String{format!("{BASE}/{}/{}",info.tag,info.asset_name)}
fn select(releases:&[Release],current:&str)->Result<Option<UpdateInfo>>{
    let current=version(current).ok_or("Invalid current version")?;
    let mut top:Option<([u32;3],UpdateInfo)>=None;
    for r in releases {
        if r.draft || r.published_at.as_ref().is_none_or(|s|s.is_empty()){continue}
        // Current public channel includes GitHub preview releases with plain vX.Y.Z tags.
        let _preview=r.prerelease;
        let Some(v)=r.tag_name.strip_prefix('v') else{continue};
        let Some(parsed)=version(v) else{continue};
        if parsed<=current{continue}
        let name=format!("iPixly_{v}_x64-setup.exe");
        let mut matching=r.assets.iter().filter(|a|a.name==name);
        let Some(a)=matching.next() else{continue};
        if matching.next().is_some(){return Err("Ambiguous update installer".into())}
        let Some(d)=a.digest.as_deref().and_then(|s|s.strip_prefix("sha256:")) else{continue};
        if d.len()!=64 || !d.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)) || a.size==0 || a.size>MAX_INSTALLER || a.state!="uploaded"{continue}
        let info=UpdateInfo{version:v.into(),tag:r.tag_name.clone(),asset_name:name,size:a.size,sha256:d.into()};
        if a.browser_download_url!=exact_url(&info){continue}
        if top.as_ref().is_none_or(|(old,_)|parsed>*old){top=Some((parsed,info))}
    }
    Ok(top.map(|(_,info)|info))
}
fn asset_host(url:&reqwest::Url)->bool{
    url.scheme()=="https" && url.port_or_known_default()==Some(443)&& url.username().is_empty()&&url.password().is_none()&&matches!(url.host_str(),Some("github.com"|"release-assets.githubusercontent.com"|"objects.githubusercontent.com"))
}
fn client(download:bool)->Result<reqwest::Client>{
    let _=rustls::crypto::aws_lc_rs::default_provider().install_default();
    reqwest::Client::builder().https_only(true).connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(if download{900}else{20}))
    .user_agent("iPixly-update-check")
    .redirect(reqwest::redirect::Policy::custom(move|a|{if download&&a.previous().len()<4&&asset_host(a.url()){a.follow()}else{a.error("unapproved redirect")}}))
    .build().map_err(|_|"Не удалось подключиться для проверки обновления".into())
}
async fn fetch(previous:&[CachedPage])->Result<(Option<UpdateInfo>,Vec<CachedPage>)>{
    let c=client(false)?;let mut all=Vec::new();let mut pages=Vec::new();
    for page in 1..=3 {
        let prior=previous.get(page-1);
        let mut request=c.get(format!("{API}?per_page=100&page={page}")).header("Accept","application/vnd.github+json");
        if let Some(etag)=prior.and_then(|p|p.etag.as_ref()){request=request.header(reqwest::header::IF_NONE_MATCH,etag.clone());}
        let mut response=request.send().await.map_err(|_|"GitHub недоступен для проверки обновления")?;
        let cached=if response.status()==reqwest::StatusCode::NOT_MODIFIED{
            prior.cloned().ok_or("GitHub вернул ответ без локального снимка")?
        }else{
            if !response.status().is_success(){return Err("GitHub недоступен для проверки обновления".into())}
            let etag=response.headers().get(reqwest::header::ETAG).filter(|v|v.as_bytes().len()<=1024).cloned();
            let mut data=Vec::new();while let Some(chunk)=response.chunk().await.map_err(|_|"Проверка обновления прервана")?{
                if data.len().saturating_add(chunk.len())>MAX_JSON{return Err("Ответ GitHub слишком большой".into())}data.extend_from_slice(&chunk);
            }
            let releases:Vec<Release>=serde_json::from_slice(&data).map_err(|_|"Некорректный ответ GitHub")?;
            if releases.len()>100{return Err("Некорректный ответ GitHub".into())}
            CachedPage{etag,releases}
        };
        let last=cached.releases.len()<100;
        all.extend(cached.releases.iter().cloned());pages.push(cached);
        if last{return Ok((select(&all,env!("CARGO_PKG_VERSION"))?,pages))}
    }
    Err("Слишком много релизов для безопасной проверки".into())
}
/// Exact release revalidation for the one-shot post-exit helper. The downloaded
/// file remains locked and unchanged; this checks current official metadata,
/// never a caller-provided digest on its own.
async fn fetch_exact_release(info:&UpdateInfo)->Result<()> {
    let c=client(false)?;
    let mut response=c.get(format!("{API}/tags/{}",info.tag)).header("Accept","application/vnd.github+json").send().await.map_err(|_|"Не удалось подтвердить скачанный релиз на GitHub")?;
    if !response.status().is_success(){return Err("Релиз не удалось подтвердить на GitHub".into())}
    let mut data=Vec::new();
    while let Some(chunk)=response.chunk().await.map_err(|_|"Проверка релиза прервана")?{
        if data.len().saturating_add(chunk.len())>MAX_JSON{return Err("Некорректный ответ GitHub".into())}
        data.extend_from_slice(&chunk);
    }
    let release:Release=serde_json::from_slice(&data).map_err(|_|"Некорректный ответ GitHub")?;
    if select(&[release],env!("CARGO_PKG_VERSION"))?.as_ref()!=Some(info){
        return Err("Релиз или контрольная сумма изменились. Проверьте обновления заново.".into())
    }
    Ok(())
}
fn main_only(window:&WebviewWindow)->Result<()> {if window.label()!="main"{return Err("Main window required".into())}Ok(())}
fn ordinary(p:&Path,dir:bool)->Result<()> {let m=fs::symlink_metadata(p).map_err(|_|"Временная папка обновления недоступна")?;if m.file_attributes()&0x400!=0||m.is_dir()!=dir||(!dir&&!m.is_file()){return Err("Unexpected update staging path".into())}Ok(())}
fn hex(bytes:impl AsRef<[u8]>)->String{bytes.as_ref().iter().map(|b|format!("{b:02x}")).collect()}
fn verify(path:&Path,info:&UpdateInfo)->Result<File>{
    ordinary(path,false)?;
    let canonical=path.canonicalize().map_err(|_|"Установщик недоступен")?;
    let expected=path.parent().ok_or("Установщик недоступен")?.canonicalize().map_err(|_|"Установщик недоступен")?.join(path.file_name().ok_or("Установщик недоступен")?);
    if canonical!=expected{return Err("Некорректный путь установщика".into())}
    let mut f=crate::recovery_commands::checked_handle(&canonical,false).map_err(|_|"Установщик недоступен")?;
    let m=f.metadata().map_err(|_|"Установщик недоступен")?;
    if m.file_attributes()&0x400!=0||!m.is_file()||m.len()!=info.size{return Err("Размер установщика не совпадает".into())}
    let mut h=Sha256::new();let mut b=[0u8;65536];loop{let n=f.read(&mut b).map_err(|_|"Не удалось прочитать установщик")?;if n==0{break}h.update(&b[..n]);}
    if hex(h.finalize())!=info.sha256{return Err("Контрольная сумма установщика не совпадает".into())}Ok(f)
}
const MARK:&[u8]=b"[ZoneTransfer]\r\nZoneId=3\r\n";
const BROWSER_FALLBACK:&str="Не удалось безопасно открыть установщик. Скачайте официальный релиз в браузере: https://github.com/epossope/iPixly/releases";
fn zone_path(path:&Path)->std::ffi::OsString{let mut p=path.as_os_str().to_os_string();p.push(":Zone.Identifier");p}
fn mark_internet(path:&Path)->Result<()>{
    let mut stream=OpenOptions::new().write(true).create_new(true).open(zone_path(path)).map_err(|_|BROWSER_FALLBACK)?;
    stream.write_all(MARK).map_err(|_|BROWSER_FALLBACK)?;stream.sync_all().map_err(|_|BROWSER_FALLBACK)?;
    drop(stream);verify_mark(path).map(|_|())
}
fn verify_mark(path:&Path)->Result<File>{
    let mut stream=OpenOptions::new().read(true).share_mode(1).open(zone_path(path)).map_err(|_|BROWSER_FALLBACK)?;
    let mut bytes=Vec::new();(&mut stream).take(256).read_to_end(&mut bytes).map_err(|_|BROWSER_FALLBACK)?;
    if bytes!=MARK{return Err(BROWSER_FALLBACK.into())}Ok(stream)
}
fn shell_open(path:&Path,dir:&Path)->Result<()>{
    use windows::{core::{PCWSTR,w},Win32::{System::Com::{CoInitializeEx,CoUninitialize,COINIT_APARTMENTTHREADED,COINIT_DISABLE_OLE1DDE},UI::{Shell::ShellExecuteW,WindowsAndMessaging::SW_SHOWNORMAL}}};
    let file:Vec<u16>=path.as_os_str().encode_wide().chain(Some(0)).collect();
    let folder:Vec<u16>=dir.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        CoInitializeEx(None,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE).ok().map_err(|_|BROWSER_FALLBACK)?;
        let outcome=ShellExecuteW(None,w!("open"),PCWSTR(file.as_ptr()),PCWSTR::null(),PCWSTR(folder.as_ptr()),SW_SHOWNORMAL);
        CoUninitialize();
        if outcome.0 as isize<=32{return Err(BROWSER_FALLBACK.into())}
    }Ok(())
}
#[tauri::command]
pub async fn check_update(window:WebviewWindow,force:Option<bool>)->Result<Option<UpdateInfo>>{
    main_only(&window)?;let _busy=Busy::enter()?;
    let previous={
        let mut cache=CACHE.lock().map_err(|_|"Состояние обновления недоступно")?;
        let now=Instant::now();
        if !due(cache.last,now,force.unwrap_or(false)){
            let known=CHECKED.lock().map_err(|_|"Состояние обновления недоступно")?.clone();
            return if known.is_some(){Ok(known)}else if let Some(e)=&cache.error{Err(e.clone())}else{Ok(None)}
        }
        cache.last=Some(now);cache.pages.clone()
    };
    match fetch(&previous).await{
        Ok((info,pages))=>{
            let mut cache=CACHE.lock().map_err(|_|"Состояние обновления недоступно")?;
            cache.pages=pages;cache.error=None;
            *CHECKED.lock().map_err(|_|"Состояние обновления недоступно")?=info.clone();
            Ok(info)
        }
        Err(e)=>{
            CACHE.lock().map_err(|_|"Состояние обновления недоступно")?.error=Some(e.clone());
            // Keep the last verified release identity and any downloaded installer.
            Err(e)
        }
    }
}
#[tauri::command]
pub async fn download_update(window:WebviewWindow)->Result<UpdateInfo>{
    main_only(&window)?;let _busy=Busy::enter()?;
    let info=CHECKED.lock().map_err(|_|"Состояние обновления недоступно")?.clone().ok_or("Сначала проверьте обновления")?;
    let root=std::env::temp_dir();ordinary(&root,true)?;
    let root=root.canonicalize().map_err(|_|"Временная папка обновления недоступна")?;
    let _root_handles=crate::uninstall_data::hold_chain(&root).map_err(|_|"Временная папка обновления недоступна")?;
    let dir=tempfile::Builder::new().prefix("ipixly-update-").tempdir_in(&root).map_err(|_|"Не удалось создать временную папку обновления")?;
    ordinary(dir.path(),true)?;
    if dir.path().canonicalize().map_err(|_|"Временная папка обновления недоступна")?!=dir.path(){return Err("Некорректная временная папка обновления".into())}
    let _directory_handles=crate::uninstall_data::hold_chain(dir.path()).map_err(|_|"Временная папка обновления недоступна")?;
    let url=exact_url(&info);let mut response=client(true)?.get(url).send().await.map_err(|_|"Не удалось скачать официальный установщик")?;
    if !response.status().is_success()||!asset_host(response.url())||response.content_length().is_some_and(|n|n!=info.size){return Err("Некорректный ответ при скачивании установщика".into())}
    let path=dir.path().join(&info.asset_name);
    let mut f=OpenOptions::new().write(true).create_new(true).open(&path).map_err(|_|"Не удалось создать временный файл установщика")?;
    let mut n=0u64;let mut h=Sha256::new();while let Some(chunk)=response.chunk().await.map_err(|_|"Загрузка установщика прервана")?{
        n=n.saturating_add(chunk.len() as u64);if n>info.size{return Err("Размер установщика не совпадает".into())}h.update(&chunk);f.write_all(&chunk).map_err(|_|"Не удалось записать установщик")?;
    }
    if n!=info.size||hex(h.finalize())!=info.sha256{return Err("Контрольная сумма установщика не совпадает".into())}
    f.sync_all().map_err(|_|"Не удалось сохранить установщик")?;drop(f);
    mark_internet(&path)?;
    let _locked=verify(&path,&info)?;
    *READY.lock().map_err(|_|"Состояние обновления недоступно")?=Some(Ready{info:info.clone(),dir});
    Ok(info)
}
#[derive(Serialize)]
pub struct UpdateReadiness{ready:bool,reason:Option<String>}
fn blocked(reason:impl Into<String>)->UpdateReadiness{UpdateReadiness{ready:false,reason:Some(reason.into())}}
fn queue_reason(copying:u64,verifying:u64,pending:u32,paused:bool)->Result<()>{
    if copying>0||verifying>0{return Err("Дождитесь завершения текущего файла".into())}
    if pending>0&&!paused{return Err("Поставьте очередь на паузу".into())}
    Ok(())
}
#[tauri::command]
pub fn update_install_readiness(app:AppHandle,window:WebviewWindow)->Result<UpdateReadiness>{
    main_only(&window)?;
    if BUSY.load(Ordering::Acquire){return Ok(blocked("Выполняется проверка или скачивание обновления"))}
    let result=(||->Result<()>{
        helper::readiness()?;
        #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
        if app.state::<crate::cloud_sync_runtime::CloudSyncRuntime>().busy(){return Err("Дождитесь завершения синхронизации iCloud".into())}
        if app.state::<crate::apple_auto::AutoState>().busy(){return Err("Дождитесь завершения автоимпорта iPhone".into())}
        let slot=READY.try_lock().map_err(|_|"Состояние загрузки занято")?;
        let ready=slot.as_ref().ok_or("Сначала скачайте проверенное обновление")?;
        if !helper::supported_release(&ready.info){return Err("Релиз не подходит для безопасной установки. Используйте официальный установщик вручную.".into())}
        if CHECKED.try_lock().map_err(|_|"Состояние проверки занято")?.as_ref()!=Some(&ready.info){return Err("Обновление изменилось. Проверьте и скачайте заново".into())}
        let state=app.state::<Mutex<AppState>>();
        let guard=state.try_lock().map_err(|_|"Медиатека занята, подождите")?;
        let worker=guard.importer.clone();
        let _gate=if let Some(w)=&worker{Some(w.gate.try_lock().map_err(|_|"Дождитесь завершения текущего файла")?)}else{None};
        if worker.as_ref().is_some_and(|w|w.stop.load(Ordering::Acquire)||w.resetting.load(Ordering::Acquire)){return Err("Дождитесь завершения отмены очереди".into())}
        if let Some(a)=&guard.archive{
            if a.jobs.cancellation_requested().map_err(|_|"Очередь недоступна")?{return Err("Дождитесь завершения отмены очереди".into())}
            let s=a.jobs.queue_summary().map_err(|_|"Очередь недоступна")?;
            let pending=a.jobs.folder_pending().map_err(|_|"Очередь недоступна")?;
            let paused=worker.as_ref().is_none_or(|w|w.paused.load(Ordering::Acquire));
            queue_reason(s.copying,s.verifying,pending,paused)?;
        }
        Ok(())
    })();
    Ok(match result{Ok(())=>UpdateReadiness{ready:true,reason:None},Err(e)=>blocked(e)})
}
#[tauri::command]
pub async fn install_update(app:AppHandle,window:WebviewWindow)->Result<()>{
    main_only(&window)?;let _busy=Busy::enter()?;
    tauri::async_runtime::spawn_blocking(move||{let _busy=_busy;install_verified(&app)}).await.map_err(|_|"Установка обновления прервана")?
}
fn install_verified(app:&AppHandle)->Result<()>{
    #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
    let cloud=app.state::<crate::cloud_sync_runtime::CloudSyncRuntime>();
    #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
    let _cloud_inhibit=cloud.inhibit(false)?;
    let auto=app.state::<crate::apple_auto::AutoState>();let _auto=auto.inhibit_if_idle()?;
    let state=app.state::<Mutex<AppState>>();
    let (_registered_parent,_registered_holds)=crate::uninstall_data::registered_parent().map_err(|_|"Портативная или незарегистрированная версия. Закройте приложение и установите обновление вручную: https://github.com/epossope/iPixly/releases")?;
    let mut slot=READY.lock().map_err(|_|"Состояние обновления недоступно")?;
    let ready=slot.as_ref().ok_or("Сначала скачайте проверенное обновление")?;
    if CHECKED.lock().map_err(|_|"Состояние обновления недоступно")?.as_ref()!=Some(&ready.info){return Err("Обновление изменилось. Проверьте и скачайте заново".into())}
    ordinary(ready.dir.path(),true)?;
    if ready.dir.path().canonicalize().map_err(|_|"Временная папка обновления недоступна")?!=ready.dir.path(){return Err("Некорректная временная папка установщика".into())}
    let _stage_handles=crate::uninstall_data::hold_chain(ready.dir.path()).map_err(|_|"Временная папка обновления недоступна")?;
    let path=ready.dir.path().join(&ready.info.asset_name);
    let entries=fs::read_dir(ready.dir.path()).map_err(|_|"Временная папка обновления недоступна")?.collect::<std::io::Result<Vec<_>>>().map_err(|_|"Временная папка обновления недоступна")?;
    if entries.len()!=1||entries[0].path()!=path{return Err("Некорректная временная папка установщика".into())}
    let _locked=verify(&path,&ready.info)?;
    let _marker=verify_mark(&path)?;
    let guard=state.lock().map_err(|_|"Archive unavailable")?;
    let _background_gates = guard.background.iter().map(|archive| archive.worker.gate.try_lock())
        .collect::<std::result::Result<Vec<_>,_>>().map_err(|_| "Идёт запись в другом архиве")?;
    for archive in &guard.background {
        let jobs = archive.jobs(true)?;
        let summary = jobs.manual_queue_summary().map_err(|_| "Очередь недоступна")?;
        if jobs.folder_pending().map_err(|_| "Очередь недоступна")? > 0
            || summary.copying > 0 || summary.verifying > 0
            || archive.worker.resetting.load(Ordering::Acquire)
            || jobs.cancellation_requested().map_err(|_| "Очередь недоступна")?
        {
            return Err("Завершите или отмените фоновую ручную очередь перед обновлением.".into());
        }
    }
    let worker=guard.importer.clone();
    let _gate=if let Some(w)=&worker{Some(w.gate.try_lock().map_err(|_|"Дождитесь завершения текущего файла")?)}else{None};
    if let Some(w)=&worker {
        if w.stop.load(Ordering::Acquire)||w.resetting.load(Ordering::Acquire){return Err("Дождитесь завершения сброса очереди".into())}
    }
    if let Some(a)=&guard.archive{
        if a.jobs.cancellation_requested().map_err(|_|"Очередь недоступна")?{return Err("Дождитесь завершения сброса очереди".into())}
        let s=a.jobs.queue_summary().map_err(|_|"Очередь недоступна")?;
        let pending=a.jobs.folder_pending().map_err(|_|"Очередь недоступна")?;
        let paused=worker.as_ref().is_none_or(|w|w.paused.load(Ordering::Acquire));
        queue_reason(s.copying,s.verifying,pending,paused)?;
        if pending>0{a.jobs.park_folder().map_err(|_|"Очередь недоступна")?;}
    }
    // The verified local helper independently rechecks GitHub identity and
    // starts the downloaded installer through the normal Windows shell only
    // after this confirmed and safely parked process has actually exited.
    helper::spawn(ready.dir.path(),&ready.info)?;
    if let Some(w)=&worker{w.stop.store(true,Ordering::Release);w.wake();}
    for archive in &guard.background {
        archive.worker.stop.store(true, Ordering::Release);
        archive.worker.wake();
    }
    let ready=slot.take().unwrap();let _persisted=ready.dir.keep();
    auto.stop();app.exit(0);drop(_gate);drop(_background_gates);drop(guard);drop(slot);Ok(())
}
#[cfg(test)] fn queue_safe(copying:u64,verifying:u64,pending:u32,paused:bool)->bool{queue_reason(copying,verifying,pending,paused).is_ok()}
#[cfg(test)]
mod tests{
    use super::*;
    fn release(v:&str,draft:bool,hash:&str)->Release{let name=format!("iPixly_{v}_x64-setup.exe");Release{tag_name:format!("v{v}"),draft,prerelease:true,published_at:Some("2026-01-01".into()),assets:vec![Asset{browser_download_url:format!("{BASE}/v{v}/{name}"),name,size:100,digest:Some(hash.into()),state:"uploaded".into()}]}}
    #[test]fn selects_highest_valid_preview(){let digest=format!("sha256:{}","a".repeat(64));let r=vec![release("0.2.10",false,&digest),release("0.3.0",true,&digest),release("0.2.2",false,&digest),release("0.4.0",false,"wrong")];assert_eq!(select(&r,"0.2.1").unwrap().unwrap().version,"0.2.10");assert!(select(&r,"0.2.10").unwrap().is_none());}
    #[test]fn rejects_invalid_versions_urls(){assert!(version("01.2.3").is_none());assert!(version("1.2.3-preview").is_none());let mut r=release("1.0.0",false,&format!("sha256:{}","a".repeat(64)));r.assets[0].browser_download_url="https://evil.example/installer.exe".into();assert!(select(&[r],"0.2.1").unwrap().is_none());assert!(!asset_host(&reqwest::Url::parse("https://github.com.evil.example/").unwrap()));}
    #[test]fn internet_zone_marker(){let d=tempfile::tempdir().unwrap();let p=d.path().join("synthetic.exe");fs::write(&p,b"not executable").unwrap();assert!(verify_mark(&p).is_err());mark_internet(&p).unwrap();assert!(verify_mark(&p).is_ok());assert_eq!(fs::read(&p).unwrap(),b"not executable");}
    #[test]fn update_check_interval(){let t=Instant::now();assert!(due(None,t,false));assert!(!due(Some(t),t+Duration::from_secs(59),true));assert!(due(Some(t),t+FORCE_MIN,true));assert!(!due(Some(t),t+AUTO_TTL-Duration::from_secs(1),false));assert!(due(Some(t),t+AUTO_TTL,false));}
    #[test]fn paused_queue_preserved(){assert!(queue_safe(0,0,5,true));assert!(!queue_safe(0,0,5,false));assert!(!queue_safe(1,0,0,true));assert!(!queue_safe(0,1,0,true));assert!(queue_safe(0,0,0,false));}
    #[test]fn validates_exact_bytes(){let d=tempfile::tempdir().unwrap();let p=d.path().join("synthetic.exe");fs::write(&p,b"synthetic").unwrap();let mut i=UpdateInfo{version:"1.0.0".into(),tag:"v1.0.0".into(),asset_name:"synthetic.exe".into(),size:9,sha256:hex(Sha256::digest(b"synthetic"))};assert!(verify(&p,&i).is_ok());i.sha256="0".repeat(64);assert!(verify(&p,&i).is_err());}
}
